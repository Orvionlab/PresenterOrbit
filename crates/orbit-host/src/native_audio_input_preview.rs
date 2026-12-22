use super::{
    input_capture::{Capture, InputSource},
    *,
};
use crate::audio_input_config::CaptureConfig;

pub(super) struct InputPreview {
    capture: Capture,
    config: CaptureConfig,
    input_id: Option<String>,
    inspector: Option<Value>,
    playback: Option<Result<(MixerDeviceSink, Player), String>>,
    expires: Instant,
}

impl NativeAudioRegistry {
    pub(crate) fn preview_audio_input(
        &mut self,
        config: Option<CaptureConfig>,
        inspector: Option<Value>,
        input_id: Option<String>,
    ) -> Result<Value, String> {
        let Some(config) = config else {
            self.input_preview = None;
            return Ok(Value::Null);
        };
        config.validate()?;
        let now = Instant::now();
        let expires = now + Duration::from_secs(2);
        if self
            .input_preview
            .as_ref()
            .is_none_or(|preview| preview.config != config || preview.input_id != input_id)
        {
            self.input_preview = None;
            let capture = Capture::start(config.clone(), 0, input_id.clone())?;
            capture.shared.ndi_mode.store(0, Ordering::Release);
            self.input_preview = Some(InputPreview {
                capture,
                config,
                input_id,
                playback: None,
                inspector: None,
                expires,
            });
        }
        let preview = self
            .input_preview
            .as_mut()
            .ok_or("Input preview is unavailable.")?;
        preview.expires = expires;
        if preview.inspector != inspector {
            preview.playback = None;
            preview.inspector = inspector;
            if let Some(inspector) = &preview.inspector {
                preview.playback = Some(preview.listen(inspector));
            }
        }
        let shared = &preview.capture.shared;
        let running = shared.running.load(Ordering::Acquire);
        let peaks = running.then(|| {
            shared
                .channel_peaks
                .iter()
                .map(|peak| f32::from_bits(peak.load(Ordering::Relaxed)))
                .collect::<Vec<_>>()
        });
        let monitor_error = preview
            .playback
            .as_ref()
            .and_then(|playback| playback.as_ref().err());
        Ok(json!({
            "running": running,
            "channelPeaks": peaks,
            "error": shared.error.lock().ok().and_then(|error| error.clone()),
            "monitorError": monitor_error,
        }))
    }

    pub(crate) fn expire_audio_input_preview(&mut self, now: Instant) {
        if self
            .input_preview
            .as_ref()
            .is_some_and(|preview| now >= preview.expires)
        {
            self.input_preview = None;
        }
    }
}

impl InputPreview {
    fn listen(&self, inspector: &Value) -> Result<(MixerDeviceSink, Player), String> {
        let (device, channels) =
            main_audio_target(inspector).ok_or("Choose an Inspector audio output.")?;
        let sink = open_main_audio_sink(&device, channels)?;
        let capture_channels = self.capture.bus_channels;
        let source_channels = capture_channels.max(2);
        self.capture
            .shared
            .samples
            .lock()
            .map_err(|_| "Audio input buffer is unavailable.")?
            .clear();
        let source = InputSource {
            shared: self.capture.shared.clone(),
            reserve: (self.config.delay_ms + self.config.latency_ms) as usize
                * 48
                * capture_channels,
            channels: source_channels,
            capture_channels,
            frame: vec![0.0; source_channels * 256],
            cursor: source_channels * 256,
        };
        let player = Player::connect_new(sink.mixer());
        player.set_volume(gain_from_settings(inspector));
        player.append(RoutedSource::new(source, audio_routing(inspector)));
        Ok((sink, player))
    }
}
