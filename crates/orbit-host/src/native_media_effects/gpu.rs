//! Runs effect chains on the graphics card, with the shader in `effects.wgsl`.

use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use image::RgbaImage;

use super::{blur_radius, for_each_row, moment, ResolvedEffect, MAX_CHAIN};

const VALUES: usize = 6;
const MOMENTS: usize = 8;
const WEIGHTS: usize = 24;
const STEP_FLOATS: usize = 8 + VALUES * 4 + MOMENTS * 4 + WEIGHTS;
const STEP_BYTES: u64 = STEP_FLOATS as u64 * 4;
/// Offsets into the uniform buffer are multiples of this.
const STRIDE: u64 = 512;
/// A blur takes a reduction and two directions before the effect; the last step packs the bytes.
const MAX_STEPS: usize = MAX_CHAIN * 4 + 1;
/// Below this many pixels the processor is done before the transfers would be.
const MIN_PIXELS: u32 = 480 * 480;
const UNUSED: Duration = Duration::from_secs(1);

struct Gpu {
    device: &'static wgpu::Device,
    queue: &'static wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    effect: wgpu::ComputePipeline,
    reduce: wgpu::ComputePipeline,
    blur: wgpu::ComputePipeline,
    pack: wgpu::ComputePipeline,
    sampler: wgpu::Sampler,
    /// Kept between pictures, because outputs process the same sizes many times per second.
    /// Each output thread takes one out while it uses it.
    pictures: Mutex<Vec<Pictures>>,
}

/// Textures for one picture size.
struct Pictures {
    size: (u32, u32),
    last_used: Instant,
    steps: wgpu::Buffer,
    input: wgpu::Texture,
    /// The source, two alternating results and two for the blur.
    views: [wgpu::TextureView; 5],
    unused: wgpu::TextureView,
    bytes: wgpu::Buffer,
    /// Mapped between pictures, so that all threads can fill it at once.
    upload: wgpu::Buffer,
    download: wgpu::Buffer,
}

const INPUT: usize = 0;
const BLUR: [usize; 2] = [3, 4];

static GPU: OnceLock<Result<Gpu, String>> = OnceLock::new();
static FAILED: AtomicBool = AtomicBool::new(false);

/// Compiles the shader. Until that is done the processor computes the effects.
pub(crate) fn prepare(device: &'static wgpu::Device, queue: &'static wgpu::Queue) {
    if let Err(error) = GPU.get_or_init(|| Gpu::new(device, queue)) {
        eprintln!("{error}");
    }
}

/// `None` leaves the chain to the processor.
pub(super) fn apply_chain(
    image: &RgbaImage,
    chain: &[ResolvedEffect],
    seconds: f32,
) -> Option<RgbaImage> {
    if image.width() * image.height() < MIN_PIXELS {
        return None;
    }
    let Some(gpu) = GPU.get() else {
        crate::motion_background::warm_up();
        return None;
    };
    let gpu = gpu.as_ref().ok()?;
    let limit = gpu.device.limits().max_texture_dimension_2d;
    if image.width().max(image.height()) > limit
        || chain.len() > MAX_CHAIN
        || FAILED.load(Ordering::Relaxed)
    {
        return None;
    }
    match gpu.apply_chain(image, chain, seconds) {
        Ok(affected) => Some(affected),
        Err(error) => {
            FAILED.store(true, Ordering::Relaxed);
            eprintln!("The graphics card could not apply media effects: {error}");
            None
        }
    }
}

/// Frees the textures once no picture has needed them for a while.
pub(crate) fn release_unused() {
    if let Some(Ok(gpu)) = GPU.get() {
        gpu.pictures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|pictures| pictures.last_used.elapsed() < UNUSED);
    }
}

/// The bytes per row that a copy from a buffer into a texture requires.
fn upload_stride(width: u32) -> u32 {
    (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

/// Half of the kernel that three box filters of this radius make together.
fn blur_weights(radius: f32) -> [f32; WEIGHTS] {
    let reach = radius.ceil() as usize;
    let whole = radius.floor();
    let side = |index: usize| {
        let distance = index.abs_diff(reach) as f32;
        if distance <= whole {
            1.0
        } else {
            radius - whole
        }
    };
    let window: Vec<f32> = (0..=reach * 2).map(side).collect();
    let mut kernel = vec![1.0];
    for _ in 0..3 {
        let mut wider = vec![0.0; kernel.len() + reach * 2];
        for (start, value) in kernel.iter().enumerate() {
            for (offset, weight) in window.iter().enumerate() {
                wider[start + offset] += value * weight;
            }
        }
        kernel = wider;
    }
    let middle = kernel.len() / 2;
    std::array::from_fn(|index| {
        kernel
            .get(middle + index)
            .map_or(0.0, |value| value / kernel[middle])
    })
}

struct Step<'a> {
    pipeline: &'a wgpu::ComputePipeline,
    source: usize,
    /// `None` packs the source into bytes.
    result: Option<usize>,
    size: (u32, u32),
}

impl Gpu {
    fn new(device: &'static wgpu::Device, queue: &'static wgpu::Queue) -> Result<Self, String> {
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let texture = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let entries = [
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: NonZeroU64::new(STEP_BYTES),
            },
            texture,
            texture,
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: wgpu::TextureFormat::Rgba16Float,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: false },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        ];
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Media effect"),
            entries: &std::array::from_fn::<_, 6, _>(|binding| wgpu::BindGroupLayoutEntry {
                binding: binding as u32,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: entries[binding],
                count: None,
            }),
        });
        let pipelines = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Media effect"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Media effects"),
            source: wgpu::ShaderSource::Wgsl(include_str!("effects.wgsl").into()),
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipelines),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let gpu = Self {
            device,
            queue,
            effect: pipeline("effect"),
            reduce: pipeline("reduce"),
            blur: pipeline("blur"),
            pack: pipeline("pack"),
            layout,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            pictures: Mutex::default(),
        };
        match pollster::block_on(device.pop_error_scope()) {
            Some(error) => Err(format!("The media effect shader is invalid: {error}")),
            None => Ok(gpu),
        }
    }

    fn pictures(&self, (width, height): (u32, u32)) -> Pictures {
        let texture = |format, usage, (width, height)| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Media effect picture"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | usage,
                view_formats: &[],
            })
        };
        let result = |size| {
            texture(
                wgpu::TextureFormat::Rgba16Float,
                wgpu::TextureUsages::STORAGE_BINDING,
                size,
            )
            .create_view(&Default::default())
        };
        let buffer = |usage| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Media effect bytes"),
                size: u64::from(width) * u64::from(height) * 4,
                usage,
                mapped_at_creation: false,
            })
        };
        let input = texture(
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::COPY_DST,
            (width, height),
        );
        Pictures {
            size: (width, height),
            last_used: Instant::now(),
            steps: self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Media effect steps"),
                size: STRIDE * MAX_STEPS as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            views: [
                input.create_view(&Default::default()),
                result((width, height)),
                result((width, height)),
                result((width, height)),
                result((width, height)),
            ],
            input,
            unused: result((1, 1)),
            upload: self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Media effect upload"),
                size: u64::from(upload_stride(width)) * u64::from(height),
                usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: true,
            }),
            bytes: buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC),
            download: buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
        }
    }

    fn apply_chain(
        &self,
        image: &RgbaImage,
        chain: &[ResolvedEffect],
        seconds: f32,
    ) -> Result<RgbaImage, String> {
        let size = image.dimensions();
        let kept = {
            let mut pictures = self.pictures.lock().unwrap_or_else(PoisonError::into_inner);
            let index = pictures.iter().position(|pictures| pictures.size == size);
            index.map(|index| pictures.swap_remove(index))
        };
        let mut pictures = kept.unwrap_or_else(|| self.pictures(size));
        let full = wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        };
        let row_length = size.0 as usize * 4;
        let stride = upload_stride(size.0);
        for_each_row(
            &mut pictures.upload.slice(..).get_mapped_range_mut(),
            stride as usize,
            |y, row| {
                row[..row_length].copy_from_slice(&image.as_raw()[y * row_length..][..row_length])
            },
        );
        pictures.upload.unmap();

        let mut uniforms = Vec::new();
        let steps = self.steps(chain, size, seconds, &mut uniforms);
        self.queue.write_buffer(&pictures.steps, 0, &uniforms);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &pictures.upload,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            pictures.input.as_image_copy(),
            full,
        );
        for (index, step) in steps.iter().enumerate() {
            let result = step
                .result
                .map_or(&pictures.unused, |result| &pictures.views[result]);
            // Only the effect after a blur reads this one; a step cannot read what it writes.
            let blurred = if step.result.is_some_and(|result| BLUR.contains(&result)) {
                &pictures.views[INPUT]
            } else {
                &pictures.views[BLUR[0]]
            };
            let resources = [
                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &pictures.steps,
                    offset: 0,
                    size: NonZeroU64::new(STEP_BYTES),
                }),
                wgpu::BindingResource::TextureView(&pictures.views[step.source]),
                wgpu::BindingResource::TextureView(blurred),
                wgpu::BindingResource::Sampler(&self.sampler),
                wgpu::BindingResource::TextureView(result),
                pictures.bytes.as_entire_binding(),
            ];
            let mut binding = 0;
            let entries = resources.map(|resource| {
                binding += 1;
                wgpu::BindGroupEntry {
                    binding: binding - 1,
                    resource,
                }
            });
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Media effect"),
                layout: &self.layout,
                entries: &entries,
            });
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(step.pipeline);
            pass.set_bind_group(0, &group, &[index as u32 * STRIDE as u32]);
            pass.dispatch_workgroups(step.size.0.div_ceil(8), step.size.1.div_ceil(8), 1);
        }
        encoder.copy_buffer_to_buffer(
            &pictures.bytes,
            0,
            &pictures.download,
            0,
            pictures.bytes.size(),
        );
        let submitted = self.queue.submit([encoder.finish()]);
        let (send, received) = std::sync::mpsc::channel();
        for (buffer, mode) in [
            (&pictures.download, wgpu::MapMode::Read),
            (&pictures.upload, wgpu::MapMode::Write),
        ] {
            let send = send.clone();
            buffer.slice(..).map_async(mode, move |result| {
                let _ = send.send(result);
            });
        }
        self.device
            .poll(wgpu::PollType::wait_for(submitted))
            .map_err(|error| error.to_string())?;
        for _ in 0..2 {
            received
                .recv()
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
        }
        let mut bytes = vec![0; size.0 as usize * size.1 as usize * 4];
        {
            let mapped = pictures.download.slice(..).get_mapped_range();
            for_each_row(&mut bytes, row_length, |y, row| {
                row.copy_from_slice(&mapped[y * row_length..][..row_length]);
            });
        }
        pictures.download.unmap();
        pictures.last_used = Instant::now();
        self.pictures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(pictures);
        RgbaImage::from_raw(size.0, size.1, bytes)
            .ok_or_else(|| "The effect result has the wrong size.".into())
    }

    fn steps(
        &self,
        chain: &[ResolvedEffect],
        size: (u32, u32),
        seconds: f32,
        uniforms: &mut Vec<u8>,
    ) -> Vec<Step<'_>> {
        let mut steps = Vec::new();
        let mut source = INPUT;
        for effect in chain {
            let mut uniform = [0.0; STEP_FLOATS];
            uniform[0] = size.0 as f32;
            uniform[1] = size.1 as f32;
            uniform[2] = effect.kind as u32 as f32;
            for (target, value) in uniform[8..]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(&effect.values)
            {
                for (target, value) in target.iter_mut().zip(value) {
                    *target = *value as f32;
                }
            }
            let moments = 8 + VALUES * 4;
            uniform[moments..moments + MOMENTS * 4].copy_from_slice(
                moment(effect, seconds, size.0 as f32, size.1 as f32).as_flattened(),
            );
            let mut push = |uniform: &[f32; STEP_FLOATS]| {
                uniforms.extend(uniform.iter().flat_map(|value| value.to_le_bytes()));
                uniforms.resize(uniforms.len().next_multiple_of(STRIDE as usize), 0);
            };
            if let Some(radius) = blur_radius(effect, size.0.max(size.1) as f32) {
                let factor = ((radius / 3.0).floor() as u32).max(1);
                let reduced = (size.0.div_ceil(factor), size.1.div_ceil(factor));
                uniform[3] = factor as f32;
                uniform[4] = reduced.0 as f32;
                uniform[5] = reduced.1 as f32;
                uniform[STEP_FLOATS - WEIGHTS..]
                    .copy_from_slice(&blur_weights(radius / factor as f32));
                let mut blur = |pipeline, source, result, direction: [f32; 2]| {
                    uniform[6..8].copy_from_slice(&direction);
                    push(&uniform);
                    steps.push(Step {
                        pipeline,
                        source,
                        result: Some(result),
                        size: reduced,
                    });
                };
                blur(&self.reduce, source, BLUR[0], [0.0; 2]);
                blur(&self.blur, BLUR[0], BLUR[1], [1.0, 0.0]);
                blur(&self.blur, BLUR[1], BLUR[0], [0.0, 1.0]);
            }
            let result = if source == 1 { 2 } else { 1 };
            push(&uniform);
            steps.push(Step {
                pipeline: &self.effect,
                source,
                result: Some(result),
                size,
            });
            source = result;
        }
        let mut uniform = [0.0f32; STEP_FLOATS];
        uniform[0] = size.0 as f32;
        uniform[1] = size.1 as f32;
        uniforms.extend(uniform.iter().flat_map(|value| value.to_le_bytes()));
        steps.push(Step {
            pipeline: &self.pack,
            source,
            result: None,
            size,
        });
        steps
    }
}
