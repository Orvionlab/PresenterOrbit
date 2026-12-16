//! One latest-frame slot per physical output. Presentation never waits for scaling or IPC.
use crate::native_compositor::{blend_pixel, NativeLayerFrame, NativeLayeredFrame};
use crate::{AppState, Host};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Debug, Default)]
pub struct ProgramMonitor {
    latest: Mutex<(u64, Option<NativeLayeredFrame>)>,
    changed: Condvar,
}

impl ProgramMonitor {
    pub(crate) fn publish(&self, frame: NativeLayeredFrame) {
        let mut slot = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        slot.0 = slot.0.wrapping_add(1);
        let old = slot.1.replace(frame);
        drop(slot);
        self.changed.notify_all();
        drop(old);
    }

    pub(crate) fn publish_pixels(
        &self,
        width: usize,
        height: usize,
        pixels: Vec<u8>,
        dynamic_media: bool,
    ) {
        self.publish(NativeLayeredFrame {
            width,
            height,
            dynamic_media,
            layers: vec![NativeLayerFrame {
                id: String::new(),
                visual_key: 0,
                pixels: Arc::new(pixels),
                bounds: None,
                dynamic_media,
                replace: true,
            }],
        });
    }

    pub fn next(
        &self,
        after: u64,
        width: u32,
        height: u32,
    ) -> Result<Option<(u64, Vec<u8>)>, String> {
        if !crate::native_compositor::frame_dimensions_allowed(width.into(), height.into()) {
            return Err("Invalid program monitor size.".into());
        }
        let (serial, frame) = {
            let slot = self
                .latest
                .lock()
                .map_err(|_| "Program monitor unavailable.")?;
            let (slot, _) = self
                .changed
                .wait_timeout_while(slot, Duration::from_millis(80), |slot| slot.0 == after)
                .map_err(|_| "Program monitor unavailable.")?;
            if slot.0 == after {
                return Ok(None);
            }
            (slot.0, slot.1.clone().ok_or("Missing program frame.")?)
        };
        let pixels = if frame.dynamic_media {
            sample_layers(&frame, width as usize, height as usize)
        } else {
            frame.flatten().preview_thumbnail(width, height)?.pixels
        };
        Ok(Some((serial, pixels)))
    }
}

// Read only pixels needed by the monitor, directly from the planes submitted to the GPU.
fn sample_layers(frame: &NativeLayeredFrame, width: usize, height: usize) -> Vec<u8> {
    let mut pixels = vec![0; width * height * 4];
    let columns = (0..width)
        .map(|x| (2 * x + 1) * frame.width / (2 * width))
        .collect::<Vec<_>>();
    for layer in &frame.layers {
        if !layer.replace && layer.bounds.is_none() {
            continue;
        }
        for y in 0..height {
            let sy = (2 * y + 1) * frame.height / (2 * height);
            for (x, &sx) in columns.iter().enumerate() {
                let offset = (sy * frame.width + sx) * 4;
                let p = &layer.pixels[offset..offset + 4];
                if layer.replace || p[3] == 255 {
                    let dest = (y * width + x) * 4;
                    pixels[dest..dest + 4].copy_from_slice(p);
                } else if p[3] != 0 {
                    blend_pixel(&mut pixels, width, x, y, [p[0], p[1], p[2], p[3]], 1.);
                }
            }
        }
    }
    pixels
}

impl Host {
    pub fn program_monitor(&self, id: &str) -> Result<Option<Arc<ProgramMonitor>>, String> {
        let state = self.state::<AppState>();
        for outputs in [&state.display_outputs, &state.windowed_outputs] {
            let label = outputs
                .lock()
                .map_err(|_| "Output state unavailable.")?
                .values()
                .find(|o| o.active && o.source_screen_id == id)
                .map(|o| o.window_label.clone());
            if let Some(label) = label {
                if let Some(surface) = state
                    .native_output_surfaces
                    .lock()
                    .map_err(|_| "Output surface unavailable.")?
                    .get(&label)
                {
                    return Ok(Some(surface.monitor.clone()));
                }
            }
        }
        Ok(state
            .ndi
            .lock()
            .map_err(|_| "NDI state unavailable.")?
            .monitor(id))
    }
}
