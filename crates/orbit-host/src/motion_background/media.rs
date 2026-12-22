use super::Design;
use crate::native_render::{decode_image, MotionVideo};
use serde_json::Value;
use std::path::Path;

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
            .filter_map(|(i, l)| l.media_id.as_ref().map(|id| (i, id, l.speed)))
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
        for (index, (layer, id, speed)) in layers.into_iter().enumerate() {
            let item = items
                .iter()
                .find(|item| item["id"] == id.as_str())
                .ok_or("Referenced background media is missing.")?;
            let path = Path::new(
                item["sourcePath"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("Background media has no path.")?,
            );
            let mut frame = Frame {
                layer,
                video: None,
                scale: [0.; 2],
                speed,
            };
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
        image: &image::DynamicImage,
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
