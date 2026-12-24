//! One latest-frame slot per physical output. Presentation never waits for scaling or IPC.
use crate::native_compositor::{NativeLayerFrame, NativeLayeredFrame};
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
        // A resent picture is not a new one.
        if slot
            .1
            .as_ref()
            .is_some_and(|shown| shown.shows_same_picture(&frame))
        {
            return;
        }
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
        pixels: Arc<Vec<u8>>,
        dynamic_media: bool,
    ) {
        self.publish(NativeLayeredFrame {
            width,
            height,
            dynamic_media,
            layers: vec![NativeLayerFrame {
                id: String::new(),
                visual_key: 0,
                pixels,
                bounds: None,
                dynamic_media,
                replace: true,
            }],
        });
    }

    pub(crate) fn disconnect(&self) {
        let mut slot = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        slot.0 = slot.0.wrapping_add(1);
        slot.1 = None;
        self.changed.notify_all();
    }

    pub fn presented(&self) -> bool {
        self.latest.lock().is_ok_and(|slot| slot.1.is_some())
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
            let Some(frame) = slot.1.clone() else {
                return Ok(None);
            };
            (slot.0, frame)
        };
        let pixels = frame.flatten().preview_thumbnail(width, height)?.pixels;
        Ok(Some((serial, pixels)))
    }
}

impl Host {
    /// Keep the decoder and text layout at program resolution while the display is hidden. `None` lets the
    /// controller render the scene itself.
    pub fn standby_video_frame(
        &self,
        id: &str,
        width: u32,
        height: u32,
    ) -> Result<Option<Vec<u8>>, String> {
        crate::validate_native_frame_request(id, width, height)?;
        let state = self.state::<AppState>();
        let content = {
            let outputs = state
                .output_content
                .lock()
                .map_err(|_| "Output state unavailable.")?;
            let Some(content) = outputs.get(id).filter(|scene| {
                // Program audio plays in the output process, so a design that follows it moves only here.
                let follows_sound = scene["backgroundMotionDesign"]["studio"]["sensitivity"]
                    .as_f64()
                    .is_some_and(|sensitivity| sensitivity > 0.);
                (scene["backgroundMediaType"] == "video" || follows_sound)
                    && scene["testPattern"].is_null()
            }) else {
                return Ok(None);
            };
            content.clone()
        };
        let size = {
            let snapshot = crate::lock_output_snapshot_state(&state.output_snapshot)?;
            let Some(cache) = &snapshot.cache else {
                return Ok(None);
            };
            let Some(screen) =
                crate::output_layout::logical_screen_id(&cache.snapshot["screenConfig"], id)
            else {
                return Ok(None);
            };
            crate::output_canvas::parse_output_size(
                cache.snapshot["outputCanvasSizes"].get(screen),
            )?
        };
        let frozen = state
            .output_freeze
            .read()
            .map_err(|_| "Output freeze state unavailable.")?;
        if *frozen {
            return Ok(Some(vec![0]));
        }
        let content = crate::canonical_output_content(state, id, content)?;
        let mut compositor = state
            .native_compositor
            .lock()
            .map_err(|_| "Native compositor unavailable.")?;
        compositor.set_program_video_size((size.width as u32, size.height as u32));
        let frame = compositor.try_render_layered_for(id, &content, size.width, size.height)?;
        if compositor.first_frame_pending() {
            return Ok(Some(vec![0]));
        }
        drop(compositor);
        Ok(Some(
            frame.flatten().preview_thumbnail(width, height)?.pixels,
        ))
    }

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
