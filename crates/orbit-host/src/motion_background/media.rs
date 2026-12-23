use super::{words::Words, Design, Overlay};
use crate::native_render::{decode_image, MotionVideo};
use crate::{camera_devices::CameraSource, ndi_input::NdiSource};
use image::DynamicImage;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

pub(super) struct Media {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub frames: Vec<Frame>,
    pub wait: bool,
    pub seconds: f32,
}
pub(super) struct Frame {
    pub layer: usize,
    pub video: Option<MotionVideo>,
    pub scale: [f32; 2],
    pub speed: i8,
    pub input: Option<Input>,
    pub shown: Option<Arc<DynamicImage>>,
    /// How a word layer divides its picture.
    pub rows: f32,
    pub count: f32,
}
pub(super) enum Input {
    Camera(CameraSource),
    Ndi(NdiSource),
}
impl Input {
    fn new(item: &Value) -> Result<Self, String> {
        let parsed = if item["cameraSource"].is_object() {
            serde_json::from_value(item["cameraSource"].clone()).map(Self::Camera)
        } else {
            serde_json::from_value(item["ndiSource"].clone()).map(Self::Ndi)
        };
        parsed.map_err(|_| "The video input has no source.".into())
    }
    pub fn frame(&self) -> Result<Option<Arc<DynamicImage>>, String> {
        match self {
            Self::Camera(source) => crate::camera_input::frame(source),
            Self::Ndi(source) => crate::ndi_input::frame(source),
        }
    }
}
impl Media {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        design: &Design,
        size: (u32, u32),
        items: &[Value],
        wait: bool,
    ) -> Result<Self, String> {
        let layers = design
            .studio
            .layers
            .iter()
            .enumerate()
            .filter(|(_, l)| l.kind == Overlay::Media || l.look.is_some_and(|look| look.is_words()))
            .collect::<Vec<_>>();
        let (w, h) = if layers.is_empty() {
            (1, 1)
        } else {
            (size.0.min(1920), size.1.min(1920))
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Motion media layers"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: layers.len().max(1) as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let mut frames = Vec::new();
        for (index, (layer, settings)) in layers.into_iter().enumerate() {
            let mut frame = Frame {
                layer,
                video: None,
                scale: [0.; 2],
                speed: settings.speed,
                input: None,
                shown: None,
                rows: 0.,
                count: 0.,
            };
            let Some(id) = &settings.media_id else {
                if let Some(words) = Words::new(settings, (w, h)) {
                    frame.rows = words.rows;
                    frame.count = words.count;
                    frame.upload(queue, &texture, index, &words.image);
                }
                frames.push(frame);
                continue;
            };
            let item = items
                .iter()
                .find(|item| item["id"] == id.as_str())
                .ok_or("Referenced background media is missing.")?;
            if item["type"] == "video-input" {
                frame.input = Some(Input::new(item)?);
                frames.push(frame);
                continue;
            }
            let path = Path::new(
                item["sourcePath"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("Background media has no path.")?,
            );
            match item["type"].as_str() {
                Some("image") => frame.upload(queue, &texture, index, &decode_image(path)?),
                Some("video") => {
                    frame.video = Some(MotionVideo::new(path.to_path_buf(), (w, h), 0.)?)
                }
                _ => return Err("Expected an image or video layer.".into()),
            }
            frames.push(frame);
        }
        Ok(Self {
            texture,
            view,
            frames,
            wait,
            seconds: design.style().loop_seconds,
        })
    }
}
impl Frame {
    pub fn upload(
        &mut self,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        index: usize,
        image: &DynamicImage,
    ) {
        let size = texture.size();
        let data = if image.width() > size.width || image.height() > size.height {
            image
                .resize(
                    size.width,
                    size.height,
                    image::imageops::FilterType::Triangle,
                )
                .into_rgba8()
        } else {
            image.to_rgba8()
        };
        let (width, height) = data.dimensions();
        self.scale = [
            width as f32 / size.width as f32,
            height as f32 / size.height as f32,
        ];
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: index as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            data.as_raw(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }
}
