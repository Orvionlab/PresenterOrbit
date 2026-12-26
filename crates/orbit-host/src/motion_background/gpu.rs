use std::{
    sync::{Mutex, OnceLock, PoisonError},
    thread::JoinHandle,
};

use super::{color_channels, presets, Blend, Design, Look};

const SCENE: &str = include_str!("scene.glsl");
const PATTERNS: &str = include_str!("patterns.glsl");
const FILTERS: &str = include_str!("filters.glsl");
const VERTEX_AND_DOWNSAMPLE: &str = r"
struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) index: u32,
}
@vertex
fn vertex(@builtin(vertex_index) index: u32, @builtin(instance_index) instance: u32) -> Vertex {
    let uv = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    return Vertex(vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0), uv, instance);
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

@fragment
fn layer(@location(0) uv: vec2f) -> @location(0) vec4f {
    return textureSample(source, linear_sampler, uv);
}

@fragment
fn layer_screen(@location(0) uv: vec2f) -> @location(0) vec4f {
    let color = textureSample(source, linear_sampler, uv);
    return vec4f(min(color.rgb, vec3f(1.0)) * color.a, 1.0);
}

@fragment
fn layer_multiply(@location(0) uv: vec2f) -> @location(0) vec4f {
    let color = textureSample(source, linear_sampler, uv);
    return vec4f(mix(vec3f(1.0), color.rgb, color.a), 1.0);
}

// These read the picture below the layer and draw the next one.
@group(0) @binding(2) var below: texture_2d<f32>;

@fragment
fn layer_lighten(@location(0) uv: vec2f) -> @location(0) vec4f {
    let color = textureSample(source, linear_sampler, uv);
    let base = textureSample(below, linear_sampler, uv).rgb;
    return vec4f(mix(base, max(base, color.rgb), color.a), 1.0);
}

@fragment
fn layer_overlay(@location(0) uv: vec2f) -> @location(0) vec4f {
    let color = textureSample(source, linear_sampler, uv);
    let light = min(color.rgb, vec3f(1.0));
    let base = min(textureSample(below, linear_sampler, uv).rgb, vec3f(1.0));
    let mixed = select(1.0 - 2.0 * (1.0 - base) * (1.0 - light), 2.0 * base * light, base < vec3f(0.5));
    return vec4f(mix(base, mixed, color.a), 1.0);
}

@fragment
fn layer_difference(@location(0) uv: vec2f) -> @location(0) vec4f {
    let color = textureSample(source, linear_sampler, uv);
    let base = textureSample(below, linear_sampler, uv).rgb;
    return vec4f(mix(base, abs(base - color.rgb), color.a), 1.0);
}
";
const OUTPUT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const LIGHT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Rows of the uniform block in `scene.glsl`: the design, then each layer, the sound and the filters.
const LAYER: usize = 17;
const LAYER_ROWS: usize = 12;
const BANDS: usize = LAYER + LAYER_ROWS * super::Studio::LAYER_CAPACITY;
const FILTER: usize = BANDS + 2;
const ROWS: usize = FILTER + super::Studio::MAX_FILTERS;
const UNIFORM_BYTES: u64 = ROWS as u64 * 16;
/// The patterns are split over several shaders, which the driver compiles side by side.
const GROUPS: usize = 7;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layers: [wgpu::RenderPipeline; GROUPS],
    /// The blend modes that the graphics card mixes, in the order of `Blend`.
    combine: [wgpu::RenderPipeline; 4],
    /// The blend modes after those, which read the picture below the layer.
    mix: [wgpu::RenderPipeline; 3],
    filter: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
    lens: wgpu::RenderPipeline,
    enlarge: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

static GPU: OnceLock<Result<Gpu, String>> = OnceLock::new();
static SETUP: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

fn context() -> Result<&'static Gpu, String> {
    GPU.get_or_init(|| pollster::block_on(Gpu::new()))
        .as_ref()
        .map_err(Clone::clone)
}

pub fn warm_up() {
    static START: OnceLock<()> = OnceLock::new();
    if GPU.get().is_none() {
        START.get_or_init(|| {
            let mut setup = SETUP.lock().unwrap_or_else(PoisonError::into_inner);
            match std::thread::Builder::new()
                .name("orbit-motion-shader-setup".into())
                .spawn(|| match context() {
                    Ok(gpu) => {
                        crate::native_media_effects::gpu::prepare(&gpu.device, &gpu.queue);
                    }
                    Err(error) => eprintln!("{error}"),
                }) {
                Ok(handle) => *setup = Some(handle),
                Err(error) => {
                    let _ = GPU.set(Err(format!("The motion shader could not start: {error}")));
                }
            }
        });
    }
}

/// Call last before the process exits. Unix unloads the graphics driver while threads still run,
/// so a shader that is still compiling would crash. Windows stops the threads first.
pub fn finish_warm_up() {
    if cfg!(windows) {
        return;
    }
    let setup = SETUP.lock().unwrap_or_else(PoisonError::into_inner).take();
    if setup.is_some_and(|setup| setup.join().is_err()) {
        eprintln!("The motion shader setup stopped unexpectedly.");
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
    target: wgpu::ColorTargetState,
    layout: Option<&wgpu::PipelineLayout>,
    label: &str,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout,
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
            targets: &[Some(target)],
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
        let shader = |label, source: String, group: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Glsl {
                    shader: source.into(),
                    stage: wgpu::naga::ShaderStage::Fragment,
                    defines: &[
                        ("LENS_COMPOSITE", if group == "lens" { "1" } else { "0" }),
                        ("GROUP", if group == "lens" { "0" } else { group }),
                    ],
                },
            })
        };
        let resources = |label, dimension| {
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: dimension,
                        multisampled: false,
                    },
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ]
                .into_iter()
                .enumerate()
                .map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
                    binding: binding as u32,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty,
                    count: None,
                })
                .collect::<Vec<_>>(),
            });
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[&layout],
                push_constant_ranges: &[],
            })
        };
        let layer_layout = resources("Motion layer", wgpu::TextureViewDimension::D2Array);
        let filter_layout = resources("Motion filter", wgpu::TextureViewDimension::D2);
        // wgpu panics when a thread waits over a second for the OpenGL context, so compile in turn there.
        let in_turn = adapter.get_info().backend == wgpu::Backend::Gl;
        let turn = Mutex::new(());
        let compile = |source: String, group: usize, layout, label| {
            let _turn = in_turn.then(|| turn.lock().unwrap_or_else(PoisonError::into_inner));
            let module = shader(label, source, &group.to_string());
            pipeline(
                &device,
                &vertex,
                &module,
                "main",
                LIGHT.into(),
                Some(layout),
                label,
            )
        };
        // The driver takes seconds over these shaders the first time.
        let (layers, filter) = std::thread::scope(|scope| {
            let (compile, layer_layout) = (&compile, &layer_layout);
            let layers: [_; GROUPS] = std::array::from_fn(|group| {
                scope.spawn(move || {
                    compile(
                        format!("{SCENE}{PATTERNS}"),
                        group,
                        layer_layout,
                        "Motion layer",
                    )
                })
            });
            let filter = compile(
                format!("{SCENE}{FILTERS}"),
                0,
                &filter_layout,
                "Motion filter",
            );
            (layers.map(std::thread::ScopedJoinHandle::join), filter)
        });
        let mut compiled = Vec::with_capacity(GROUPS);
        for layer in layers {
            compiled.push(layer.map_err(|_| "The motion shader could not compile.")?);
        }
        let layers = compiled
            .try_into()
            .map_err(|_| "The motion shader is incomplete.")?;
        let lens_shader = shader("Motion lens", SCENE.into(), "lens");
        let combine = [
            (
                "layer",
                wgpu::BlendFactor::SrcAlpha,
                wgpu::BlendFactor::OneMinusSrcAlpha,
            ),
            ("layer", wgpu::BlendFactor::SrcAlpha, wgpu::BlendFactor::One),
            (
                "layer_screen",
                wgpu::BlendFactor::One,
                wgpu::BlendFactor::OneMinusSrc,
            ),
            (
                "layer_multiply",
                wgpu::BlendFactor::Zero,
                wgpu::BlendFactor::Src,
            ),
        ]
        .map(|(entry, src_factor, dst_factor)| {
            pipeline(
                &device,
                &vertex,
                &vertex,
                entry,
                wgpu::ColorTargetState {
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor,
                            dst_factor,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    ..LIGHT.into()
                },
                None,
                "Motion layer blending",
            )
        });
        let mix = ["layer_lighten", "layer_overlay", "layer_difference"].map(|entry| {
            pipeline(
                &device,
                &vertex,
                &vertex,
                entry,
                LIGHT.into(),
                None,
                "Motion layer mixing",
            )
        });
        let downsample = pipeline(
            &device,
            &vertex,
            &vertex,
            "downsample",
            LIGHT.into(),
            None,
            "Motion lens downsample",
        );
        let lens = pipeline(
            &device,
            &vertex,
            &lens_shader,
            "main",
            OUTPUT.into(),
            None,
            "Motion lens composite",
        );
        let enlarge = pipeline(
            &device,
            &vertex,
            &vertex,
            "enlarge",
            OUTPUT.into(),
            None,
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
            layers,
            combine,
            mix,
            filter,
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

/// One layer over the ones before it.
struct Step {
    index: u32,
    pipeline: usize,
    blend: usize,
}

/// A full picture on the graphics card with the resources that read it.
struct Picture {
    target: Target,
    mix: [wgpu::BindGroup; 3],
    filter: wgpu::BindGroup,
    downsample: wgpu::BindGroup,
    composite: wgpu::BindGroup,
}

pub struct Renderer {
    gpu: &'static Gpu,
    target: Target,
    layer: Target,
    combine: [wgpu::BindGroup; 4],
    layers: Vec<Step>,
    filters: Vec<u32>,
    /// The filters and some blend modes read one picture and draw the other.
    pictures: Vec<Picture>,
    reduced: Target,
    optics: bool,
    clear: wgpu::Color,
    /// Where `paint` reads its pictures. Live backgrounds have a view for each output instead.
    view: Option<View>,
    scene_binding: wgpu::BindGroup,
    params: wgpu::Buffer,
    settings: [[f32; 4]; ROWS],
    duration_ratio: f32,
    pulse: (f32, f32),
    audio_source: super::AudioSource,
    bass_only: bool,
    render: Mutex<super::media::Media>,
}

/// The picture of a renderer at the size of one output.
pub(super) struct View {
    enlarged: Option<(Target, wgpu::BindGroup)>,
    pixels: wgpu::Buffer,
    caption: Option<super::studio::Caption>,
    width: u32,
    height: u32,
    pitch: u32,
}

impl View {
    /// The size of the pictures `Renderer::read` returns.
    pub(super) fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

fn check_size(gpu: &Gpu, (width, height): (u32, u32)) -> Result<(), String> {
    let limit = gpu.device.limits().max_texture_dimension_2d;
    if width == 0 || height == 0 || width > limit || height > limit {
        return Err(format!(
            "Motion shader size {width}x{height} exceeds the graphics device limit of {limit}."
        ));
    }
    Ok(())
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
    index: u32,
    load: wgpu::LoadOp<wgpu::Color>,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Motion shader pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        occlusion_query_set: None,
        timestamp_writes: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, binding, &[]);
    pass.draw(0..3, index..index + 1);
}

fn clear(encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, color: wgpu::Color) {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Motion background without layers"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(color),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        occlusion_query_set: None,
        timestamp_writes: None,
    });
}

/// The shader group that draws a look and its number there.
fn pattern(look: Look) -> (usize, u32) {
    match look {
        Look::Empty => (0, 99),
        Look::Aurora => (3, 37),
        Look::Flow => (0, 1),
        Look::Mesh => (0, 2),
        Look::Rays => (3, 39),
        Look::Lines => (0, 4),
        Look::Bokeh => (0, 5),
        Look::Smoke => (3, 36),
        Look::Orb => (0, 7),
        Look::Cross => (0, 8),
        Look::Bands => (0, 9),
        Look::Vortex => (0, 10),
        Look::Sphere => (0, 11),
        Look::Pools => (0, 12),
        Look::Beams => (3, 38),
        Look::Chrome => (0, 14),
        Look::Horizon => (0, 15),
        Look::Wave => (0, 16),
        Look::Ripple => (0, 17),
        Look::Grid => (0, 18),
        Look::Lava => (1, 19),
        Look::Velvet => (1, 20),
        Look::Candles => (1, 21),
        Look::Bethlehem => (1, 22),
        Look::Disco => (1, 23),
        Look::Mountains => (1, 24),
        Look::Ocean => (1, 25),
        Look::Window => (1, 26),
        Look::Silk => (3, 35),
        Look::Galaxy => (1, 28),
        Look::DanceFloor => (1, 29),
        Look::Pines => (1, 30),
        Look::Sunrise => (1, 31),
        Look::Clouds => (1, 32),
        Look::Cathedral => (1, 33),
        Look::Fireworks => (1, 34),
        Look::SnowVillage => (1, 35),
        Look::Drape => (3, 40),
        Look::FlareWall => (3, 41),
        Look::Glow => (3, 42),
        Look::Spots => (3, 43),
        Look::Haze => (3, 44),
        Look::Tubes => (3, 45),
        Look::Pass => (3, 46),
        Look::LensStreaks => (3, 47),
        Look::Water => (3, 48),
        Look::Ink => (3, 49),
        Look::Marble => (3, 50),
        Look::Flame => (3, 51),
        Look::Molten => (3, 52),
        Look::Cells => (3, 53),
        Look::Contours => (3, 54),
        Look::LavaRings => (3, 33),
        Look::WaveLines => (3, 34),
        Look::Ridges => (3, 55),
        Look::Ring => (4, 56),
        Look::Arches => (4, 57),
        Look::LineGrid => (4, 58),
        Look::Floor => (4, 59),
        Look::Chevrons => (4, 60),
        Look::Hex => (4, 61),
        Look::TileWall => (4, 62),
        Look::Facets => (4, 63),
        Look::Bars => (4, 64),
        Look::Stripes => (4, 65),
        Look::DotScreen => (4, 66),
        Look::Sunburst => (4, 67),
        Look::Weave => (4, 68),
        Look::Stained => (4, 69),
        Look::Wheel => (4, 70),
        Look::Spiral => (4, 71),
        Look::Slats => (4, 72),
        Look::Squares => (4, 73),
        Look::Mandala => (4, 74),
        Look::WordWall => (4, 75),
        Look::Marquee => (4, 76),
        Look::TitleWords => (4, 77),
        Look::WordRing => (4, 78),
        Look::WordVortex => (4, 79),
        Look::StoryCrawl => (4, 80),
        Look::VerseReveal => (4, 81),
        Look::Typewriter => (4, 82),
        Look::WordRain => (4, 83),
        Look::Fireflies => (5, 84),
        Look::LightStreaks => (5, 85),
        Look::Warp => (5, 86),
        Look::StarTravel => (5, 87),
        Look::MilkyWay => (5, 88),
        Look::Constellations => (5, 89),
        Look::Nebula => (5, 90),
        Look::ShootingStars => (5, 91),
        Look::StarTrails => (5, 92),
        Look::Leaves => (5, 93),
        Look::Petals => (5, 94),
        Look::Lanterns => (5, 95),
        Look::Flock => (5, 96),
        Look::SkyLight => (5, 97),
        Look::BethlehemStar => (6, 98),
        Look::AdventCandles => (6, 99),
        Look::CandleRow => (6, 100),
        Look::EmptyTomb => (6, 101),
        Look::Palms => (6, 102),
        Look::TonguesOfFire => (6, 103),
        Look::Crown => (6, 104),
        Look::TrinityKnot => (6, 105),
        Look::Tracery => (6, 106),
        Look::PulseRings => (6, 107),
        Look::WaveField => (6, 108),
        Look::Speaker => (6, 109),
    }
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
        let size = (width, height);
        let mut renderer = Self::without_view(design, size, items, wait)?;
        renderer.view = Some(renderer.view(design, size, size)?);
        Ok(renderer)
    }

    /// Lets the graphics card scale the picture to the output size.
    /// Only the middle of `visible` size is read back, unless a caption still has to be drawn over it all.
    pub(super) fn view(
        &self,
        design: &Design,
        output: (u32, u32),
        visible: (u32, u32),
    ) -> Result<View, String> {
        let design = &design.clone().chained();
        let gpu = self.gpu;
        let device = &gpu.device;
        check_size(gpu, output)?;
        let read = if design.studio.caption.trim().is_empty() {
            visible
        } else {
            output
        };
        let row_bytes = read.0 * 4;
        let pitch = row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let pixels = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Motion shader readback"),
            size: u64::from(pitch) * u64::from(read.1),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shader = (self.target.texture.width(), self.target.texture.height());
        let enlarged = (output != shader).then(|| {
            let binding = bind(
                device,
                &gpu.enlarge,
                &[
                    wgpu::BindingResource::TextureView(&self.target.view),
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
        Ok(View {
            enlarged,
            pixels,
            caption: super::studio::Caption::new(design, output.0 as usize, output.1 as usize)?,
            width: read.0,
            height: read.1,
            pitch,
        })
    }

    pub(super) fn without_view(
        design: &Design,
        (width, height): (u32, u32),
        items: &[serde_json::Value],
        wait: bool,
    ) -> Result<Self, String> {
        super::validate_design(design)?;
        let design = &design.clone().chained();
        let gpu = context()?;
        let device = &gpu.device;
        check_size(gpu, (width, height))?;
        let style = design.style();
        let effects = style.effects;
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Motion shader settings"),
            size: UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let target = Target::new(
            device,
            width,
            height,
            OUTPUT,
            wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let optics = effects.soften > 0.0 || style.glow > 0.0 || effects.streak > 0.0;
        let light = |width, height| {
            Target::new(
                device,
                width,
                height,
                LIGHT,
                wgpu::TextureUsages::TEXTURE_BINDING,
            )
        };
        let sampler = wgpu::BindingResource::Sampler(&gpu.sampler);
        let layer = light(width, height);
        let combine = std::array::from_fn(|blend| {
            bind(
                device,
                &gpu.combine[blend],
                &[
                    wgpu::BindingResource::TextureView(&layer.view),
                    sampler.clone(),
                ],
            )
        });
        let filters: Vec<u32> = (0..)
            .zip(&design.studio.filters)
            .filter_map(|(index, filter)| filter.visible.then_some(index))
            .collect();
        let reduced = if optics {
            light(width.div_ceil(4), height.div_ceil(4))
        } else {
            light(1, 1)
        };
        let mixes = design.studio.layers.iter().any(|layer| {
            matches!(
                layer.blend,
                Blend::Lighten | Blend::Overlay | Blend::Difference
            )
        });
        let pictures = (0..if filters.is_empty() && !mixes { 1 } else { 2 })
            .map(|_| {
                let target = light(width, height);
                let view = wgpu::BindingResource::TextureView(&target.view);
                let filter = bind(
                    device,
                    &gpu.filter,
                    &[params.as_entire_binding(), view.clone(), sampler.clone()],
                );
                let downsample = bind(device, &gpu.downsample, &[view.clone(), sampler.clone()]);
                let composite = bind(
                    device,
                    &gpu.lens,
                    &[
                        params.as_entire_binding(),
                        view,
                        wgpu::BindingResource::TextureView(&reduced.view),
                        sampler.clone(),
                    ],
                );
                let mix = std::array::from_fn(|blend| {
                    bind(
                        device,
                        &gpu.mix[blend],
                        &[
                            wgpu::BindingResource::TextureView(&layer.view),
                            sampler.clone(),
                            wgpu::BindingResource::TextureView(&target.view),
                        ],
                    )
                });
                Picture {
                    target,
                    mix,
                    filter,
                    downsample,
                    composite,
                }
            })
            .collect();
        let media =
            super::media::Media::new(device, &gpu.queue, design, (width, height), items, wait)?;
        let scene_binding = bind(
            device,
            &gpu.layers[0],
            &[
                params.as_entire_binding(),
                wgpu::BindingResource::TextureView(&media.view),
                sampler,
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
            [0, 0, u32::from(optics), 0].map(f32::from_bits),
            [
                effects.soften,
                style.glow,
                effects.glow_size,
                effects.streak,
            ],
        ];
        let mut settings = [[0.0; 4]; ROWS];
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
        let mut layers = Vec::new();
        for (i, l) in studio.layers.iter().enumerate() {
            let row = LAYER + i * LAYER_ROWS;
            settings[row] = [l.kind as u8 as f32, l.opacity, l.size, f32::from(l.speed)];
            settings[row + 1] = [l.x, l.y, 0., 0.];
            settings[row + 2] = color(&l.color)?;
            let (group, code) = l.look.map_or((2, 0), pattern);
            settings[row + 3] = [code as f32, l.shape, l.texture, l.lead];
            settings[row + 9] = [l.level, l.contrast, l.rotation.to_radians(), l.variation];
            settings[row + 10] = [
                if studio.sensitivity > 0. { l.react } else { 0. },
                l.react_to as u8 as f32,
                l.blend as u8 as f32,
                0.,
            ];
            settings[row + 11] = [
                l.warp as u8 as f32,
                l.warp_amount,
                l.filter as u8 as f32,
                l.filter_amount,
            ];
            let own = l.palette.as_ref();
            let shared = [
                &design.dark_color,
                &first,
                &second,
                &third,
                &design.light_color,
            ];
            for (stop, shared) in shared.into_iter().enumerate() {
                settings[row + 4 + stop] = color(own.map_or(shared, |colors| &colors[stop]))?;
            }
            if l.visible && l.opacity > 0. {
                layers.push(Step {
                    index: i as u32,
                    pipeline: group,
                    blend: match l.blend {
                        // The layer shader prepares these for the plain mix.
                        Blend::Over | Blend::Mask | Blend::Cut => Blend::Normal as usize,
                        blend => blend as usize,
                    },
                });
            }
        }
        for (i, f) in studio.filters.iter().enumerate() {
            settings[FILTER + i] = [f.kind as u8 as f32, f.amount, f.size, 0.];
        }
        for frame in &media.frames {
            let row = LAYER + frame.layer * LAYER_ROWS;
            settings[row + 1][2] = frame.rows;
            settings[row + 3][3] = frame.count;
        }
        let [red, green, blue, _] = settings[0].map(f64::from);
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
            gpu,
            target,
            layer,
            combine,
            layers,
            filters,
            pictures,
            reduced,
            optics,
            clear: wgpu::Color {
                r: red,
                g: green,
                b: blue,
                a: 1.,
            },
            view: None,
            scene_binding,
            params,
            settings,
            render: Mutex::new(media),
        })
    }

    pub fn paint(&self, turns: f32, pixels: &mut [u8]) -> Result<(), String> {
        self.paint_with_audio(turns, pixels, self.spectrum()?)
    }

    fn spectrum(&self) -> Result<[f32; 8], String> {
        if self.pulse.0 > 0. {
            crate::native_audio::motion_spectrum(&self.audio_source)
        } else {
            Ok([0.; 8])
        }
    }

    /// Draws the picture that every view reads next.
    pub(super) fn draw_live(&self, turns: f32) -> Result<(), String> {
        self.draw(turns, self.spectrum()?)
    }

    pub fn paint_with_audio(
        &self,
        turns: f32,
        pixels: &mut [u8],
        spectrum: [f32; 8],
    ) -> Result<(), String> {
        let view = self
            .view
            .as_ref()
            .ok_or("The motion shader has no picture to read.")?;
        self.draw(turns, spectrum)?;
        self.read(view, turns, pixels)
    }

    fn draw(&self, turns: f32, spectrum: [f32; 8]) -> Result<(), String> {
        if spectrum.iter().any(|v| !(0.0..=1.0).contains(v)) {
            return Err("Invalid audio spectrum.".into());
        }
        if !turns.is_finite() {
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
            if let Some(image) = frame.input.as_ref().map(super::media::Input::frame) {
                if let Some(image) = image?.filter(|image| {
                    frame
                        .shown
                        .as_ref()
                        .is_none_or(|shown| !std::sync::Arc::ptr_eq(shown, image))
                }) {
                    frame.upload(&self.gpu.queue, texture, index, &image);
                    frame.shown = Some(image);
                }
            }
            if let Some(video) = frame.video.as_mut() {
                if let Some(image) =
                    video.sample((elapsed * f64::from(frame.speed)).max(0.), *wait)?
                {
                    frame.upload(&self.gpu.queue, texture, index, &image);
                }
            }
            let row = LAYER + frame.layer * LAYER_ROWS;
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
                settings[BANDS + i / 4][i % 4] = level * sensitivity;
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
                label: Some("Motion shader render"),
            });
        let blank = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let mut shown = 0;
        clear(&mut command, &self.pictures[shown].target.view, self.clear);
        for step in &self.layers {
            draw(
                &mut command,
                &self.layer.view,
                &self.gpu.layers[step.pipeline],
                &self.scene_binding,
                step.index,
                blank,
            );
            if let Some(mix) = step.blend.checked_sub(self.combine.len()) {
                draw(
                    &mut command,
                    &self.pictures[1 - shown].target.view,
                    &self.gpu.mix[mix],
                    &self.pictures[shown].mix[mix],
                    0,
                    blank,
                );
                shown = 1 - shown;
            } else {
                draw(
                    &mut command,
                    &self.pictures[shown].target.view,
                    &self.gpu.combine[step.blend],
                    &self.combine[step.blend],
                    0,
                    wgpu::LoadOp::Load,
                );
            }
        }
        for index in &self.filters {
            draw(
                &mut command,
                &self.pictures[1 - shown].target.view,
                &self.gpu.filter,
                &self.pictures[shown].filter,
                *index,
                blank,
            );
            shown = 1 - shown;
        }
        let picture = &self.pictures[shown];
        if self.optics {
            draw(
                &mut command,
                &self.reduced.view,
                &self.gpu.downsample,
                &picture.downsample,
                0,
                blank,
            );
        }
        draw(
            &mut command,
            &self.target.view,
            &self.gpu.lens,
            &picture.composite,
            0,
            blank,
        );
        self.gpu.queue.submit([command.finish()]);
        Ok(())
    }

    /// Copies the last drawn picture at the size of the view.
    pub(super) fn read(&self, view: &View, turns: f32, pixels: &mut [u8]) -> Result<(), String> {
        let width_bytes = view.width as usize * 4;
        if pixels.len() != width_bytes * view.height as usize {
            return Err("The motion shader received an invalid frame.".into());
        }
        let mut command = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Motion shader readback"),
            });
        let blank = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let target = if let Some((enlarged, binding)) = &view.enlarged {
            draw(
                &mut command,
                &enlarged.view,
                &self.gpu.enlarge,
                binding,
                0,
                blank,
            );
            enlarged
        } else {
            &self.target
        };
        command.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d {
                    x: (target.texture.width() - view.width) / 2,
                    y: (target.texture.height() - view.height) / 2,
                    z: 0,
                },
                ..target.texture.as_image_copy()
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &view.pixels,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(view.pitch),
                    rows_per_image: Some(view.height),
                },
            },
            wgpu::Extent3d {
                width: view.width,
                height: view.height,
                depth_or_array_layers: 1,
            },
        );
        let submitted = self.gpu.queue.submit([command.finish()]);
        let slice = view.pixels.slice(..);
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
                .zip(data.chunks_exact(view.pitch as usize))
            {
                output.copy_from_slice(&input[..width_bytes]);
            }
        }
        view.pixels.unmap();
        if let Some(caption) = &view.caption {
            caption.draw(pixels, turns);
        }
        Ok(())
    }
}
