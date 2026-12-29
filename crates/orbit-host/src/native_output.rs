use std::sync::Arc;

use crate::Window;

use crate::native_compositor::NativeLayeredFrame;

use crate::native_hdr::{HdrStatus, OutputFormat};
use crate::native_hdr_gpu::{HdrPresenter, HDR_SURFACE_FORMAT, INTERMEDIATE_FORMAT};

/// GPU resources shared by every native output surface in the app.
///
/// Surfaces remain per-window because swapchain configuration, size and
/// frame textures are window-specific. The adapter/device/queue are not.
pub struct NativeGpuContext {
    instance: Arc<wgpu::Instance>,
    adapter: wgpu::Adapter,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) max_texture_dimension_2d: u32,
}

struct LayerTexture {
    id: String,
    visual_key: u64,
    /// Size of the output this layer was rendered for.
    canvas: (u32, u32),
    /// Holds the layer at its origin and may be larger than `draw_bounds`.
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    replace: bool,
    draw_bounds: LayerBounds,
    was_dynamic_media: bool,
    pixels: Arc<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LayerBounds {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// Presents compositor-owned BGRA layers directly to a native Tauri window.
/// Static layer textures persist across presentations, and changes upload only
/// the affected pixel rectangle before the GPU composites the layers.
pub struct NativeOutputSurface {
    surface: wgpu::Surface<'static>,
    window: Window,
    hdr: Option<HdrPresenter>,
    gpu: Arc<NativeGpuContext>,
    config: wgpu::SurfaceConfiguration,
    layer_bind_group_layout: wgpu::BindGroupLayout,
    layer_pipeline: wgpu::RenderPipeline,
    replace_layer_pipeline: wgpu::RenderPipeline,
    layer_sampler: wgpu::Sampler,
    layer_textures: Vec<LayerTexture>,
    pub(crate) monitor: Arc<crate::ProgramMonitor>,
    dynamic_media: bool,
    suspended: bool,
    video_delay: crate::output_delay::OutputDelay,
    delay_frames: usize,
    delayed_pixels: Option<Arc<Vec<u8>>>,
}

impl NativeOutputSurface {
    pub fn coordinated_window(&self) -> Window {
        self.window.clone()
    }

    pub fn new_with_contexts(
        window: Window,
        width: u32,
        height: u32,
        shared_gpus: &[Arc<NativeGpuContext>],
        output_format: OutputFormat,
    ) -> Result<Self, String> {
        pollster::block_on(Self::new_async(
            window,
            width,
            height,
            shared_gpus,
            output_format,
        ))
    }

    pub fn output_format(&self) -> OutputFormat {
        self.hdr
            .as_ref()
            .map_or(OutputFormat::Sdr, HdrPresenter::format)
    }

    pub fn hdr_status(&self) -> Option<&HdrStatus> {
        self.hdr.as_ref().map(HdrPresenter::status)
    }

    pub fn gpu_context(&self) -> Arc<NativeGpuContext> {
        Arc::clone(&self.gpu)
    }

    async fn new_async(
        window: Window,
        width: u32,
        height: u32,
        shared_gpus: &[Arc<NativeGpuContext>],
        output_format: OutputFormat,
    ) -> Result<Self, String> {
        let width = valid_dimension(width)?;
        let height = valid_dimension(height)?;
        crate::native_hdr::validate_output_format(
            output_format,
            "display",
            crate::native_hdr::applied_bit_depth(),
            crate::native_hdr::Platform::current(),
        )
        .map_err(|error| {
            format!("{error} The rendering bit depth applies after restarting Presenter Orbit.")
        })?;
        let instance = shared_gpus
            .first()
            .map(|gpu| Arc::clone(&gpu.instance))
            .unwrap_or_else(|| {
                // Windows HDR color spaces are applied to the DXGI swapchain.
                let descriptor = wgpu::InstanceDescriptor {
                    #[cfg(windows)]
                    backends: wgpu::Backends::DX12,
                    ..Default::default()
                };
                Arc::new(wgpu::Instance::new(&descriptor))
            });
        let surface = instance
            .create_surface(window.clone())
            .map_err(|error| format!("Native output surface creation failed: {error}"))?;
        let gpu = match shared_gpus.iter().find(|gpu| {
            surface
                .get_default_config(&gpu.adapter, width, height)
                .is_some()
        }) {
            Some(gpu) => Arc::clone(gpu),
            None => Arc::new(NativeGpuContext::create(Arc::clone(&instance), &surface).await?),
        };
        validate_texture_dimensions(width, height, gpu.max_texture_dimension_2d)?;
        let mut config = surface
            .get_default_config(&gpu.adapter, width, height)
            .ok_or_else(|| {
                "The graphics adapter cannot present to this output window.".to_string()
            })?;
        let capabilities = surface.get_capabilities(&gpu.adapter);
        config.format = linear_surface_format(config.format, &capabilities.formats);
        if output_format.is_hdr() {
            if !capabilities.formats.contains(&HDR_SURFACE_FORMAT) {
                return Err(format!(
                    "The graphics adapter cannot present a 10-bit surface required for {} output.",
                    output_format.as_str().to_uppercase()
                ));
            }
            config.format = HDR_SURFACE_FORMAT;
        }
        config.usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        if capabilities
            .present_modes
            .contains(&wgpu::PresentMode::Mailbox)
        {
            config.present_mode = wgpu::PresentMode::Mailbox;
        }
        // Metal has no mailbox mode: with two drawables a late frame blocks the output ticker until the next refresh.
        config.desired_maximum_frame_latency = if cfg!(target_os = "macos") { 2 } else { 1 };
        surface.configure(&gpu.device, &config);
        let hdr = if output_format.is_hdr() {
            let report =
                crate::native_hdr_platform::apply_color_space(&surface, &window, output_format)?;
            Some(HdrPresenter::new(
                &gpu.device,
                &gpu.queue,
                config.format,
                output_format,
                config.width,
                config.height,
                HdrStatus {
                    format: output_format,
                    surface_format: format!("{:?}", config.format),
                    color_space: report.color_space,
                    monitor_hdr: report.monitor_hdr,
                    monitor_max_nits: report.monitor_max_nits,
                },
            ))
        } else {
            None
        };
        let layer_target_format = if hdr.is_some() {
            INTERMEDIATE_FORMAT
        } else {
            config.format
        };
        let layer_bind_group_layout = create_layer_bind_group_layout(&gpu.device);
        let layer_pipeline = create_layer_pipeline(
            &gpu.device,
            layer_target_format,
            &layer_bind_group_layout,
            true,
        );
        let replace_layer_pipeline = create_layer_pipeline(
            &gpu.device,
            layer_target_format,
            &layer_bind_group_layout,
            false,
        );
        let layer_sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Presenter Orbit native layer sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        Ok(Self {
            surface,
            window,
            hdr,
            gpu,
            config,
            layer_bind_group_layout,
            layer_pipeline,
            replace_layer_pipeline,
            layer_sampler,
            layer_textures: Vec::new(),
            monitor: Default::default(),
            dynamic_media: false,
            suspended: false,
            video_delay: Default::default(),
            delay_frames: 0,
            delayed_pixels: None,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        if width == 0 || height == 0 {
            self.suspended = true;
            return Ok(());
        }
        validate_texture_dimensions(width, height, self.gpu.max_texture_dimension_2d)?;
        self.suspended = false;
        self.video_delay.clear();
        self.delayed_pixels = None;
        self.config.width = width;
        self.config.height = height;
        self.configure_surface()?;
        if let Some(hdr) = self.hdr.as_mut() {
            hdr.resize(&self.gpu.device, width, height);
        }
        Ok(())
    }

    /// Configures the swapchain and re-applies the HDR color space, which a
    /// reconfigure can reset.
    fn configure_surface(&mut self) -> Result<(), String> {
        self.surface.configure(&self.gpu.device, &self.config);
        if let Some(hdr) = self.hdr.as_mut() {
            let report = crate::native_hdr_platform::apply_color_space(
                &self.surface,
                &self.window,
                hdr.format(),
            )?;
            let mut status = hdr.status().clone();
            status.color_space = report.color_space;
            status.monitor_hdr = report.monitor_hdr;
            status.monitor_max_nits = report.monitor_max_nits;
            hdr.set_status(status);
        }
        Ok(())
    }

    pub fn present_layered(
        &mut self,
        frame: &NativeLayeredFrame,
        delay_frames: usize,
    ) -> Result<(), String> {
        // The window can resize or rotate while a frame renders. The resize handler presents a new frame.
        let (width, height) = self.dimensions();
        if (frame.width, frame.height) != (width as usize, height as usize) {
            return Ok(());
        }
        if self.delay_frames != delay_frames {
            self.video_delay.clear();
            self.delayed_pixels = None;
            self.delay_frames = delay_frames;
        }
        let delayed;
        let frame = if delay_frames > 0 {
            if let Some(ready) = self.video_delay.push(
                frame.flatten(),
                delay_frames,
                std::time::Duration::from_secs_f64(1.0 / 60.0),
                std::time::Instant::now(),
            )? {
                self.delayed_pixels = Some(Arc::new(ready.pixels));
            }
            let pixels = self.delayed_pixels.clone().unwrap_or_else(|| {
                let mut pixels = vec![0; frame.width * frame.height * 4];
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
                Arc::new(pixels)
            });
            delayed = NativeLayeredFrame {
                width: frame.width,
                height: frame.height,
                dynamic_media: true,
                layers: vec![crate::native_compositor::NativeLayerFrame {
                    id: "delayed-output".into(),
                    visual_key: 0,
                    pixels,
                    bounds: Some(crate::native_compositor::NativeLayerBounds {
                        x: 0,
                        y: 0,
                        width: frame.width,
                        height: frame.height,
                    }),
                    dynamic_media: true,
                    replace: true,
                }],
            };
            &delayed
        } else {
            frame
        };
        self.dynamic_media = frame.dynamic_media;
        if self.suspended {
            return Ok(());
        }

        let mut previous = std::mem::take(&mut self.layer_textures);
        let mut textures = Vec::with_capacity(frame.layers.len());
        for layer in &frame.layers {
            let Some(draw_bounds) = layer_draw_bounds(layer, width, height)? else {
                continue;
            };
            let known = previous
                .iter()
                .position(|texture| {
                    texture.id == layer.id && texture.visual_key == layer.visual_key
                })
                .or_else(|| previous.iter().position(|texture| texture.id == layer.id))
                .map(|index| previous.swap_remove(index));
            if known.as_ref().is_some_and(|texture| {
                (can_reuse_static_layer_texture(layer.dynamic_media, texture.was_dynamic_media)
                    && texture.visual_key == layer.visual_key
                    || Arc::ptr_eq(&texture.pixels, &layer.pixels)
                        && texture.draw_bounds == draw_bounds)
                    && texture.canvas == (width, height)
                    && texture.replace == layer.replace
            }) {
                textures.extend(known);
                continue;
            }
            // An animated layer may change size every frame, so its texture grows to the whole output at once.
            let size = if layer.dynamic_media && known.is_some() {
                (width, height)
            } else {
                (draw_bounds.width, draw_bounds.height)
            };
            let reusable = known.filter(|known| {
                let (texture_width, texture_height) =
                    (known.texture.width(), known.texture.height());
                if layer.dynamic_media {
                    texture_width >= draw_bounds.width && texture_height >= draw_bounds.height
                } else {
                    (texture_width, texture_height) == size
                }
            });
            let (texture, bind_group) = match reusable {
                Some(known) => (known.texture, known.bind_group),
                None => self.create_layer_texture(size),
            };
            write_layer(
                &self.gpu.queue,
                &texture,
                layer.pixels.as_slice(),
                draw_bounds,
            );
            textures.push(LayerTexture {
                id: layer.id.clone(),
                visual_key: layer.visual_key,
                canvas: (width, height),
                texture,
                bind_group,
                replace: layer.replace,
                draw_bounds,
                was_dynamic_media: layer.dynamic_media,
                pixels: Arc::clone(&layer.pixels),
            });
        }
        self.layer_textures = textures;
        self.present_uploaded_layers(Some(frame))
    }

    fn create_layer_texture(
        &self,
        (width, height): (u32, u32),
    ) -> (wgpu::Texture, wgpu::BindGroup) {
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Presenter Orbit native visual layer"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: source_texture_format(self.config.format),
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self
            .gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Presenter Orbit native visual layer binding"),
                layout: &self.layer_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.layer_sampler),
                    },
                ],
            });
        (texture, bind_group)
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    pub fn has_dynamic_media(&self) -> bool {
        self.dynamic_media && !self.suspended
    }

    pub fn redraw(&mut self) -> Result<(), String> {
        if self.suspended {
            return Ok(());
        }
        self.present_uploaded_layers(None)
    }

    fn present_uploaded_layers(
        &mut self,
        submitted: Option<&NativeLayeredFrame>,
    ) -> Result<(), String> {
        let surface_frame = match self.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.configure_surface()?;
                self.surface.get_current_texture().map_err(surface_error)?
            }
            Err(wgpu::SurfaceError::Timeout) => return Ok(()),
            Err(error) => return Err(surface_error(error)),
        };
        // Scale the monitor in parallel with encoding and submitting this frame,
        // but only once the surface has accepted a drawable.
        if let Some(frame) = submitted {
            self.monitor.publish(frame.clone());
        }
        let target = surface_frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Presenter Orbit native layered output"),
            });
        {
            let compose_target = self
                .hdr
                .as_ref()
                .map_or(&target, HdrPresenter::intermediate_view);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Presenter Orbit native layered composition pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: compose_target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            for layer in &self.layer_textures {
                let bounds = layer.draw_bounds;
                // A redraw after a resize still holds layers of the old size; wgpu panics on a scissor outside the target.
                let visible_width = bounds.width.min(self.config.width.saturating_sub(bounds.x));
                let visible_height = bounds
                    .height
                    .min(self.config.height.saturating_sub(bounds.y));
                if visible_width == 0 || visible_height == 0 {
                    continue;
                }
                // One texel per output pixel; the scissor hides the unused rest of the texture.
                pass.set_viewport(
                    bounds.x as f32,
                    bounds.y as f32,
                    layer.texture.width() as f32,
                    layer.texture.height() as f32,
                    0.0,
                    1.0,
                );
                pass.set_scissor_rect(bounds.x, bounds.y, visible_width, visible_height);
                pass.set_pipeline(if layer.replace {
                    &self.replace_layer_pipeline
                } else {
                    &self.layer_pipeline
                });
                pass.set_bind_group(0, &layer.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        if let Some(hdr) = &self.hdr {
            hdr.encode(&mut encoder, &target);
        }
        self.gpu.queue.submit([encoder.finish()]);
        surface_frame.present();
        Ok(())
    }
}

const LAYER_SHADER: &str = r#"
@group(0) @binding(0) var layer_texture: texture_2d<f32>;
@group(0) @binding(1) var layer_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vertex_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(3.0, 1.0)
    );
    var output: VertexOutput;
    output.position = vec4<f32>(positions[vertex_index], 0.0, 1.0);
    output.uv = vec2<f32>((output.position.x + 1.0) * 0.5, (1.0 - output.position.y) * 0.5);
    return output;
}

@fragment
fn fragment_main(input: VertexOutput) -> @location(0) vec4<f32> {
    return textureSample(layer_texture, layer_sampler, input.uv);
}
"#;

fn create_layer_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Presenter Orbit native layer bind group layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

fn create_layer_pipeline(
    device: &wgpu::Device,
    target_format: wgpu::TextureFormat,
    bind_group_layout: &wgpu::BindGroupLayout,
    blend: bool,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Presenter Orbit native layer shader"),
        source: wgpu::ShaderSource::Wgsl(LAYER_SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Presenter Orbit native layer pipeline layout"),
        bind_group_layouts: &[bind_group_layout],
        push_constant_ranges: &[],
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Presenter Orbit native layer pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex_main"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fragment_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: target_format,
                blend: blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        multiview: None,
        cache: None,
    })
}

impl NativeGpuContext {
    async fn create(
        instance: Arc<wgpu::Instance>,
        surface: &wgpu::Surface<'_>,
    ) -> Result<Self, String> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(surface),
                force_fallback_adapter: false,
            })
            .await
            .map_err(|error| format!("No compatible graphics adapter is available: {error}"))?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Presenter Orbit shared native output device"),
                ..Default::default()
            })
            .await
            .map_err(|error| format!("Native output GPU device creation failed: {error}"))?;
        let max_texture_dimension_2d = device.limits().max_texture_dimension_2d;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            max_texture_dimension_2d,
        })
    }
}

fn valid_dimension(value: u32) -> Result<u32, String> {
    if value == 0 {
        Err("Native output surface dimensions must be non-zero.".to_string())
    } else {
        Ok(value)
    }
}

fn validate_texture_dimensions(width: u32, height: u32, limit: u32) -> Result<(), String> {
    valid_dimension(width)?;
    valid_dimension(height)?;
    if width > limit || height > limit {
        return Err(format!(
            "Native output dimensions {width}x{height} exceed the GPU texture limit of {limit}."
        ));
    }
    Ok(())
}

fn source_texture_format(surface_format: wgpu::TextureFormat) -> wgpu::TextureFormat {
    if surface_format.is_srgb() {
        wgpu::TextureFormat::Bgra8UnormSrgb
    } else {
        wgpu::TextureFormat::Bgra8Unorm
    }
}

fn linear_surface_format(
    default: wgpu::TextureFormat,
    supported: &[wgpu::TextureFormat],
) -> wgpu::TextureFormat {
    let linear = match default {
        wgpu::TextureFormat::Bgra8UnormSrgb => wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb => wgpu::TextureFormat::Rgba8Unorm,
        format => format,
    };
    if supported.contains(&linear) {
        linear
    } else {
        default
    }
}

fn surface_error(error: wgpu::SurfaceError) -> String {
    format!("Native output GPU presentation failed: {error}")
}

fn layer_draw_bounds(
    layer: &crate::native_compositor::NativeLayerFrame,
    width: u32,
    height: u32,
) -> Result<Option<LayerBounds>, String> {
    let Some(bounds) = layer.bounds else {
        return Ok(None);
    };
    let x = u32::try_from(bounds.x)
        .map_err(|_| format!("Native layer '{}' bounds exceed the GPU limit.", layer.id))?;
    let y = u32::try_from(bounds.y)
        .map_err(|_| format!("Native layer '{}' bounds exceed the GPU limit.", layer.id))?;
    let bounds_width = u32::try_from(bounds.width)
        .map_err(|_| format!("Native layer '{}' bounds exceed the GPU limit.", layer.id))?;
    let bounds_height = u32::try_from(bounds.height)
        .map_err(|_| format!("Native layer '{}' bounds exceed the GPU limit.", layer.id))?;
    if bounds_width == 0
        || bounds_height == 0
        || x.checked_add(bounds_width)
            .is_none_or(|right| right > width)
        || y.checked_add(bounds_height)
            .is_none_or(|bottom| bottom > height)
    {
        return Err(format!(
            "Native layer '{}' has bounds outside the {width}x{height} target.",
            layer.id
        ));
    }
    let expected = u64::from(bounds_width) * u64::from(bounds_height) * 4;
    if layer.pixels.len() as u64 != expected {
        return Err(format!(
            "Native layer '{}' has {} bytes; expected {expected} for {bounds_width}x{bounds_height} BGRA.",
            layer.id,
            layer.pixels.len()
        ));
    }
    Ok(Some(LayerBounds {
        x,
        y,
        width: bounds_width,
        height: bounds_height,
    }))
}

fn can_reuse_static_layer_texture(current_dynamic: bool, previous_dynamic: bool) -> bool {
    !current_dynamic && !previous_dynamic
}

fn write_layer(queue: &wgpu::Queue, texture: &wgpu::Texture, pixels: &[u8], bounds: LayerBounds) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bounds.width * 4),
            rows_per_image: Some(bounds.height),
        },
        wgpu::Extent3d {
            width: bounds.width,
            height: bounds.height,
            depth_or_array_layers: 1,
        },
    );
}
