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

@fragment
fn enlarge(@location(0) uv: vec2f) -> @location(0) vec4f {
    return textureSample(source, linear_sampler, uv);
}
";
const OUTPUT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const LIGHT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const UNIFORM_BYTES: u64 = 43 * 16;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    scene: wgpu::RenderPipeline,
    linear_scene: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
    lens: wgpu::RenderPipeline,
    enlarge: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

static GPU: OnceLock<Result<Gpu, String>> = OnceLock::new();

fn context() -> Result<&'static Gpu, String> {
    GPU.get_or_init(|| pollster::block_on(Gpu::new()))
        .as_ref()
        .map_err(Clone::clone)
}

pub fn warm_up() {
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

/// Lets the driver free the buffers and textures of dropped renderers.
pub(super) fn reclaim() {
    if let Some(Ok(gpu)) = GPU.get() {
        if let Err(error) = gpu.device.poll(wgpu::PollType::Poll) {
            eprintln!("The motion shader memory could not be released: {error}");
        }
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
                memory_hints: wgpu::MemoryHints::MemoryUsage,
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
        // The driver takes seconds over this shader the first time, so both variants compile side by side.
        let compile =
            |format, label| pipeline(&device, &vertex, &scene_shader, "main", format, label);
        let (scene, linear_scene) = std::thread::scope(|scope| {
            let plain = scope.spawn(|| compile(OUTPUT, "Motion scene"));
            let linear = compile(LIGHT, "Motion scene with lens");
            (plain.join(), linear)
        });
        let scene = scene.map_err(|_| "The motion shader could not compile.")?;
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
        let enlarge = pipeline(
            &device,
            &vertex,
            &vertex,
            "enlarge",
            OUTPUT,
            "Motion output scaling",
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
            enlarge,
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
    enlarged: Option<(Target, wgpu::BindGroup)>,
    scene_binding: wgpu::BindGroup,
    params: wgpu::Buffer,
    pixels: wgpu::Buffer,
    settings: [[f32; 4]; 43],
    duration_ratio: f32,
    pulse: (f32, f32),
    audio_source: super::AudioSource,
    bass_only: bool,
    caption: Option<super::studio::Caption>,
    width: u32,
    height: u32,
    pitch: u32,
    render: Mutex<super::media::Media>,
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
        Self::with_media(design, width, height, &[], true)
    }
    pub fn with_media(
        design: &Design,
        width: u32,
        height: u32,
        items: &[serde_json::Value],
        wait: bool,
    ) -> Result<Self, String> {
        Self::enlarged(design, (width, height), (width, height), items, wait)
    }

    /// Runs the shader at one size and lets the graphics card scale the picture to the output size.
    pub(super) fn enlarged(
        design: &Design,
        (width, height): (u32, u32),
        output: (u32, u32),
        items: &[serde_json::Value],
        wait: bool,
    ) -> Result<Self, String> {
        super::validate_design(design)?;
        let gpu = context()?;
        let device = &gpu.device;
        let limit = device.limits().max_texture_dimension_2d;
        for (width, height) in [(width, height), output] {
            if width == 0 || height == 0 || width > limit || height > limit {
                return Err(format!(
                    "Motion shader size {width}x{height} exceeds the graphics device limit of {limit}."
                ));
            }
        }
        let style = design.style();
        let effects = style.effects;
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Motion shader settings"),
            size: UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let row_bytes = output.0 * 4;
        let pitch = row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let pixels = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Motion shader readback"),
            size: u64::from(pitch) * u64::from(output.1),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let target = Target::new(
            device,
            width,
            height,
            OUTPUT,
            wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let enlarged = (output != (width, height)).then(|| {
            let binding = bind(
                device,
                &gpu.enlarge,
                &[
                    wgpu::BindingResource::TextureView(&target.view),
                    wgpu::BindingResource::Sampler(&gpu.sampler),
                ],
            );
            let target = Target::new(
                device,
                output.0,
                output.1,
                OUTPUT,
                wgpu::TextureUsages::COPY_SRC,
            );
            (target, binding)
        });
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
        let media =
            super::media::Media::new(device, &gpu.queue, design, (width, height), items, wait)?;
        let scene_binding = bind(
            device,
            scene,
            &[
                params.as_entire_binding(),
                wgpu::BindingResource::TextureView(&media.view),
                wgpu::BindingResource::Sampler(&gpu.sampler),
            ],
        );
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
            Look::Lava => 19,
            Look::Velvet => 20,
            Look::Candles => 21,
            Look::Bethlehem => 22,
            Look::Disco => 23,
            Look::Mountains => 24,
            Look::Ocean => 25,
            Look::Window => 26,
            Look::Silk => 27,
            Look::Galaxy => 28,
            Look::DanceFloor => 29,
            Look::Pines => 30,
            Look::Sunrise => 31,
            Look::Clouds => 32,
            Look::Cathedral => 33,
            Look::Fireworks => 34,
            Look::SnowVillage => 35,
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
        let base = [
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
        let mut settings = [[0.0; 4]; 43];
        settings[..13].copy_from_slice(&base);
        let studio = &design.studio;
        let [lx, ly] = studio.light.unwrap_or([0.24, 0.18]);
        let [sx, sy] = studio.subject.unwrap_or([0.5, 0.38]);
        settings[13] = [lx, ly, sx, sy];
        settings[14] = [
            studio.readability,
            f32::from(studio.reflections_only),
            f32::from(studio.reverse),
            studio.layers.len() as f32,
        ];
        let mut duration_ratio = 1.0;
        if let Some(t) = &studio.timer {
            duration_ratio = t.seconds as f32 / style.loop_seconds;
            settings[15] = [t.seconds as f32, t.dial as u8 as f32, t.size, t.height];
            settings[16] = [
                0.,
                f32::from(t.hide_at_end),
                f32::from(t.react),
                f32::from(t.count_up),
            ];
        }
        for (i, l) in studio.layers.iter().enumerate() {
            let row = 17 + i * 3;
            settings[row] = [
                l.kind as u8 as f32,
                if l.visible { l.opacity } else { 0. },
                l.size,
                f32::from(l.speed),
            ];
            settings[row + 1] = [l.x, l.y, l.blend as u8 as f32, 0.];
            settings[row + 2] = color(&l.color)?;
        }
        Ok(Self {
            duration_ratio,
            audio_source: studio.audio_source.clone(),
            bass_only: studio.bass_only,
            pulse: (
                studio.sensitivity,
                studio.bpm.map_or(0., |bpm| {
                    (f32::from(bpm) * style.loop_seconds / 60.).round()
                }),
            ),
            caption: super::studio::Caption::new(design, output.0 as usize, output.1 as usize)?,
            gpu,
            target,
            lens,
            enlarged,
            scene_binding,
            params,
            pixels,
            settings,
            width: output.0,
            height: output.1,
            pitch,
            render: Mutex::new(media),
        })
    }

    pub fn paint(&self, turns: f32, pixels: &mut [u8]) -> Result<(), String> {
        let spectrum = if self.pulse.0 > 0. {
            crate::native_audio::motion_spectrum(&self.audio_source)?
        } else {
            [0.; 8]
        };
        self.paint_with_audio(turns, pixels, spectrum)
    }

    pub fn paint_with_audio(
        &self,
        turns: f32,
        pixels: &mut [u8],
        spectrum: [f32; 8],
    ) -> Result<(), String> {
        if spectrum.iter().any(|v| !(0.0..=1.0).contains(v)) {
            return Err("Invalid audio spectrum.".into());
        }
        let width_bytes = self.width as usize * 4;
        if pixels.len() != width_bytes * self.height as usize || !turns.is_finite() {
            return Err("The motion shader received an invalid frame.".into());
        }
        let mut media = self
            .render
            .lock()
            .map_err(|_| "The motion shader frame lock is unavailable.")?;
        let mut settings = self.settings;
        let super::media::Media {
            texture,
            frames,
            wait,
            seconds,
            ..
        } = &mut *media;
        let elapsed = f64::from(turns * self.duration_ratio * *seconds);
        for (index, frame) in frames.iter_mut().enumerate() {
            if let Some(video) = frame.video.as_mut() {
                if let Some(image) =
                    video.sample((elapsed * f64::from(frame.speed)).max(0.), *wait)?
                {
                    frame.upload(&self.gpu.queue, texture, index, &image);
                }
            }
            let row = 17 + frame.layer * 3;
            settings[row + 1][3] = index as f32;
            settings[row + 2][0] = frame.scale[0];
            settings[row + 2][1] = frame.scale[1];
            settings[row + 2][2] = texture.width() as f32 / texture.height() as f32;
        }
        settings[16][0] = turns;
        let direction = if settings[14][2] > 0.5 { -1.0 } else { 1.0 };
        let turns = (direction * turns * self.duration_ratio).rem_euclid(1.0);
        settings[5][2] = turns;
        let (sensitivity, beats) = self.pulse;
        let mut pulse = 0.0_f32;
        if sensitivity > 0. {
            let bass = spectrum[0].max(spectrum[1]);
            for (i, value) in spectrum.into_iter().enumerate() {
                let level = if self.bass_only { bass } else { value };
                settings[41 + i / 4][i % 4] = level * sensitivity;
                pulse = pulse.max(level * sensitivity);
            }
        }
        if beats > 0. {
            pulse += 0.35 * (1. - (turns * beats).fract()).powi(4);
        }
        // Sound only lifts the light. Scaling the picture with it reads as a glitch.
        settings[10][1] *= 1. + pulse.min(1.) * 0.3;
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
        let target = if let Some((enlarged, binding)) = &self.enlarged {
            draw(&mut command, &enlarged.view, &self.gpu.enlarge, binding);
            enlarged
        } else {
            &self.target
        };
        command.copy_texture_to_buffer(
            target.texture.as_image_copy(),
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
        if let Some(caption) = &self.caption {
            caption.draw(pixels, settings[16][0]);
        }
        Ok(())
    }
}
