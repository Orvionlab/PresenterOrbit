use std::sync::{Mutex, OnceLock};

use super::{color_channels, presets, Design, Finish, Look};

const SCENE: &str = include_str!("scene.glsl");
const VERTEX_AND_DOWNSAMPLE: &str = r"
struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}
@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    return Vertex(vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0), uv);
}
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;

@fragment
fn downsample(@location(0) uv: vec2f) -> @location(0) vec4f {
    let offset = 1.0 / vec2f(textureDimensions(source));
    return 0.25 * (
        textureSample(source, linear_sampler, uv + vec2f(-offset.x, -offset.y)) +
        textureSample(source, linear_sampler, uv + vec2f(-offset.x, offset.y)) +
        textureSample(source, linear_sampler, uv + vec2f(offset.x, -offset.y)) +
        textureSample(source, linear_sampler, uv + vec2f(offset.x, offset.y)));
}
";
const OUTPUT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const LIGHT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const UNIFORM_BYTES: u64 = 13 * 16;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    scene: wgpu::RenderPipeline,
    linear_scene: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
    lens: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

static GPU: OnceLock<Result<Gpu, String>> = OnceLock::new();

fn context() -> Result<&'static Gpu, String> {
    GPU.get_or_init(|| pollster::block_on(Gpu::new()))
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) fn warm_up() {
    static START: OnceLock<()> = OnceLock::new();
    if GPU.get().is_none() {
        START.get_or_init(|| {
            if let Err(error) = std::thread::Builder::new()
                .name("orbit-motion-shader-setup".into())
                .spawn(|| {
                    if let Err(error) = context() {
                        eprintln!("{error}");
                    }
                })
            {
                let _ = GPU.set(Err(format!("The motion shader could not start: {error}")));
            }
        });
    }
}

pub(super) fn ready() -> bool {
    GPU.get().is_some()
}

fn pipeline(
    device: &wgpu::Device,
    vertex: &wgpu::ShaderModule,
    fragment: &wgpu::ShaderModule,
    entry: &str,
    format: wgpu::TextureFormat,
    label: &str,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex: wgpu::VertexState {
            module: vertex,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: fragment,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview: None,
        cache: None,
    })
}

impl Gpu {
    async fn new() -> Result<Self, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            #[cfg(windows)]
            backends: wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await
            .map_err(|error| format!("Motion backgrounds require a graphics adapter: {error}"))?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Orbit motion shader"),
                ..Default::default()
            })
            .await
            .map_err(|error| format!("The motion shader device could not start: {error}"))?;
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let vertex = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Motion fullscreen triangle and downsample"),
            source: wgpu::ShaderSource::Wgsl(VERTEX_AND_DOWNSAMPLE.into()),
        });
        let shader = |lens: bool| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(if lens { "Motion lens" } else { "Motion scene" }),
                source: wgpu::ShaderSource::Glsl {
                    shader: SCENE.into(),
                    stage: wgpu::naga::ShaderStage::Fragment,
                    defines: &[("LENS_COMPOSITE", if lens { "1" } else { "0" })],
                },
            })
        };
        let scene_shader = shader(false);
        let lens_shader = shader(true);
        let scene = pipeline(
            &device,
            &vertex,
            &scene_shader,
            "main",
            OUTPUT,
            "Motion scene",
        );
        let linear_scene = pipeline(
            &device,
            &vertex,
            &scene_shader,
            "main",
            LIGHT,
            "Motion scene with lens",
        );
        let downsample = pipeline(
            &device,
            &vertex,
            &vertex,
            "downsample",
            LIGHT,
            "Motion lens downsample",
        );
        let lens = pipeline(
            &device,
            &vertex,
            &lens_shader,
            "main",
            OUTPUT,
            "Motion lens composite",
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        if let Some(error) = device.pop_error_scope().await {
            return Err(format!("The motion shader could not compile: {error}"));
        }
        Ok(Self {
            device,
            queue,
            scene,
            linear_scene,
            downsample,
            lens,
            sampler,
        })
    }
}

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Target {
    fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Motion shader target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Self { texture, view }
    }
}

struct Lens {
    raw: Target,
    reduced: Target,
    downsample: wgpu::BindGroup,
    composite: wgpu::BindGroup,
}

pub struct Renderer {
    gpu: &'static Gpu,
    target: Target,
    lens: Option<Lens>,
    scene_binding: wgpu::BindGroup,
    params: wgpu::Buffer,
    pixels: wgpu::Buffer,
    settings: [[f32; 4]; 13],
    width: u32,
    height: u32,
    pitch: u32,
    render: Mutex<()>,
}

fn bind(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    resources: &[wgpu::BindingResource<'_>],
) -> wgpu::BindGroup {
    let entries: Vec<_> = resources
        .iter()
        .cloned()
        .enumerate()
        .map(|(binding, resource)| wgpu::BindGroupEntry {
            binding: binding as u32,
            resource,
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Motion shader resources"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    })
}

fn draw(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    binding: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Motion shader pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        occlusion_query_set: None,
        timestamp_writes: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, binding, &[]);
    pass.draw(0..3, 0..1);
}

impl Renderer {
    pub fn new(design: &Design, width: u32, height: u32) -> Result<Self, String> {
        super::validate_design(design)?;
        let gpu = context()?;
        let device = &gpu.device;
        let limit = device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > limit || height > limit {
            return Err(format!(
                "Motion shader size {width}x{height} exceeds the graphics device limit of {limit}."
            ));
        }
        let style = design.style();
        let effects = style.effects;
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Motion shader settings"),
            size: UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let row_bytes = width * 4;
        let pitch = row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let pixels = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Motion shader readback"),
            size: u64::from(pitch) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let target = Target::new(device, width, height, OUTPUT, wgpu::TextureUsages::COPY_SRC);
        let lens = (effects.soften > 0.0 || style.glow > 0.0 || effects.streak > 0.0).then(|| {
            let raw = Target::new(
                device,
                width,
                height,
                LIGHT,
                wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let reduced = Target::new(
                device,
                width.div_ceil(4),
                height.div_ceil(4),
                LIGHT,
                wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let downsample = bind(
                device,
                &gpu.downsample,
                &[
                    wgpu::BindingResource::TextureView(&raw.view),
                    wgpu::BindingResource::Sampler(&gpu.sampler),
                ],
            );
            let composite = bind(
                device,
                &gpu.lens,
                &[
                    params.as_entire_binding(),
                    wgpu::BindingResource::TextureView(&raw.view),
                    wgpu::BindingResource::TextureView(&reduced.view),
                    wgpu::BindingResource::Sampler(&gpu.sampler),
                ],
            );
            Lens {
                raw,
                reduced,
                downsample,
                composite,
            }
        });
        let scene = if lens.is_some() {
            &gpu.linear_scene
        } else {
            &gpu.scene
        };
        let scene_binding = bind(device, scene, &[params.as_entire_binding()]);
        let mut stops = design.clone();
        presets::enable_color_stops(&mut stops);
        let [first, second, third] = stops
            .mid_colors
            .ok_or("Motion shader palette stops are invalid.")?;
        let color = |hex: &str| {
            color_channels(hex)
                .map(|[b, g, r]| [r, g, b, 0].map(|channel| f32::from(channel) / 255.0))
        };
        let look = match style.look {
            Look::Aurora => 0,
            Look::Flow => 1,
            Look::Mesh => 2,
            Look::Rays => 3,
            Look::Lines => 4,
            Look::Bokeh => 5,
            Look::Smoke => 6,
            Look::Orb => 7,
            Look::Cross => 8,
            Look::Bands => 9,
            Look::Vortex => 10,
            Look::Sphere => 11,
            Look::Pools => 12,
            Look::Beams => 13,
            Look::Chrome => 14,
            Look::Horizon => 15,
            Look::Wave => 16,
            Look::Ripple => 17,
            Look::Grid => 18,
        };
        let finish = match effects.finish {
            Finish::None => 0,
            Finish::Reeded => 1,
            Finish::Halftone => 2,
            Finish::Mosaic => 3,
            Finish::Prism => 4,
            Finish::Ripple => 5,
            Finish::Blinds => 6,
            Finish::Frosted => 7,
            Finish::Bloom => 8,
            Finish::Mirror => 9,
            Finish::Panels => 10,
        };
        let settings = [
            color(&design.dark_color)?,
            color(&first)?,
            color(&second)?,
            color(&third)?,
            color(&design.light_color)?,
            [width as f32, height as f32, 0.0, 0.0],
            [style.scale, style.detail, style.warp, style.movement],
            [
                style.cycles,
                design.intensity,
                style.softness,
                effects.shape,
            ],
            [
                effects.texture,
                style.angle.to_radians(),
                style.variation,
                effects.finish_amount,
            ],
            [
                effects.finish_size,
                style.grain,
                style.vignette,
                style.contrast,
            ],
            [
                style.saturation,
                style.brightness,
                effects.space,
                effects.space_size,
            ],
            [look, finish, u32::from(lens.is_some()), 0].map(f32::from_bits),
            [
                effects.soften,
                style.glow,
                effects.glow_size,
                effects.streak,
            ],
        ];
        Ok(Self {
            gpu,
            target,
            lens,
            scene_binding,
            params,
            pixels,
            settings,
            width,
            height,
            pitch,
            render: Mutex::new(()),
        })
    }

    pub fn paint(&self, turns: f32, pixels: &mut [u8]) -> Result<(), String> {
        let width_bytes = self.width as usize * 4;
        if pixels.len() != width_bytes * self.height as usize || !turns.is_finite() {
            return Err("The motion shader received an invalid frame.".into());
        }
        let _render = self
            .render
            .lock()
            .map_err(|_| "The motion shader frame lock is unavailable.")?;
        let mut settings = self.settings;
        let turns = turns.rem_euclid(1.0);
        settings[5][2] = turns;
        // Anchor grain to the loop so the first frame and its repeat are identical.
        settings[5][3] = (turns * 240.0).floor();
        let bytes = settings.map(|row| row.map(f32::to_le_bytes));
        self.gpu
            .queue
            .write_buffer(&self.params, 0, bytes.as_flattened().as_flattened());
        let mut command = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Motion shader render and readback"),
            });
        if let Some(lens) = &self.lens {
            draw(
                &mut command,
                &lens.raw.view,
                &self.gpu.linear_scene,
                &self.scene_binding,
            );
            draw(
                &mut command,
                &lens.reduced.view,
                &self.gpu.downsample,
                &lens.downsample,
            );
            draw(
                &mut command,
                &self.target.view,
                &self.gpu.lens,
                &lens.composite,
            );
        } else {
            draw(
                &mut command,
                &self.target.view,
                &self.gpu.scene,
                &self.scene_binding,
            );
        }
        command.copy_texture_to_buffer(
            self.target.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.pixels,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.pitch),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        let submitted = self.gpu.queue.submit([command.finish()]);
        let slice = self.pixels.slice(..);
        let (send, received) = std::sync::mpsc::sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
        self.gpu
            .device
            .poll(wgpu::PollType::wait_for(submitted))
            .map_err(|error| error.to_string())?;
        received
            .recv()
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        {
            let data = slice.get_mapped_range();
            for (output, input) in pixels
                .chunks_exact_mut(width_bytes)
                .zip(data.chunks_exact(self.pitch as usize))
            {
                output.copy_from_slice(&input[..width_bytes]);
            }
        }
        self.pixels.unmap();
        Ok(())
    }
}
