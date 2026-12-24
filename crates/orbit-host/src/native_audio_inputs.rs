use super::input_capture::{Capture, InputSource};
use super::*;

struct GainTransition {
    start: Instant,
    duration: Duration,
    from: f32,
    to: f32,
}

impl GainTransition {
    fn at(&self, now: Instant) -> f32 {
        if self.duration.is_zero() {
            return self.to;
        }
        let progress = (now.saturating_duration_since(self.start).as_secs_f32()
            / self.duration.as_secs_f32())
        .min(1.0);
        self.from + (self.to - self.from) * progress
    }
}

struct Track {
    config: crate::audio_input_config::CaptureConfig,
    main_delay_ms: u32,
    capture: Capture,
    player: Option<Player>,
    sink_key: String,
    pending: VecDeque<NativePcmBlock>,
    gain: GainTransition,
    main_gain: f32,
}

#[derive(Default)]
pub(super) struct Inputs {
    tracks: HashMap<String, Track>,
    errors: HashMap<String, String>,
    /// Silent captures that only drive a live motion background.
    meters: HashMap<String, (crate::audio_input_config::CaptureConfig, Capture)>,
}

impl Inputs {
    pub fn requested(content: &Value) -> bool {
        content["audioInputs"].as_array().is_some_and(|inputs| {
            inputs
                .iter()
                .any(|input| crate::audio_input_config::enabled(input, content))
        })
    }

    pub fn sync(
        &mut self,
        source: &str,
        content: &Value,
        sink: Option<&MixerDeviceSink>,
        sink_key: &str,
        now: Instant,
    ) -> Result<(), String> {
        let inputs = content
            .get("audioInputs")
            .cloned()
            .unwrap_or_else(|| json!([]));
        if let Err(error) = crate::audio_input_config::validate_collection(&inputs) {
            self.clear(source);
            return Err(error);
        }
        let prefix = format!("{source}\0");
        let mut active = std::collections::HashSet::new();
        let settings =
            normalize_audio_settings_value(content.get("audioSettings").unwrap_or(&Value::Null));
        let main = &settings["main"];
        let main_enabled = main_audio_target(main).is_some();
        let main_delay_ms = u32::try_from(delay_from_settings(main).as_millis())
            .map_err(|_| "Live audio output delay is out of range.")?;
        let ndi_enabled = ndi_audio_enabled(&settings);
        let transition = Duration::from_millis(
            content["audioInputContext"]["transitionMs"]
                .as_u64()
                .unwrap_or_default()
                .min(10_000),
        );
        let main_gain = gain_from_settings(main);
        let studio = &content["backgroundMotionDesign"]["studio"];
        let metered = studio["audioSource"]["input"]
            .as_str()
            .filter(|_| studio["sensitivity"].as_f64().is_some_and(|v| v > 0.0));
        let mut meters = std::collections::HashSet::new();
        for input in inputs.as_array().unwrap() {
            let id = input["id"].as_str().unwrap();
            let key = format!("{prefix}{id}");
            if !crate::audio_input_config::enabled(input, content)
                || (!main_enabled && !ndi_enabled)
            {
                if metered == Some(id) && input.get("capture").is_some() {
                    meters.insert(key.clone());
                    match self.meter(&key, id, &input["capture"]) {
                        Ok(()) => self.errors.remove(&key),
                        Err(error) => self.errors.insert(key, error),
                    };
                }
                continue;
            }
            active.insert(key.clone());
            let result = (|| -> Result<(), String> {
                let config: crate::audio_input_config::CaptureConfig =
                    serde_json::from_value(input.get("capture").cloned().ok_or(
                        "Configure the audio input device and channels before enabling it.",
                    )?)
                    .map_err(|e| e.to_string())?;
                if self.tracks.get(&key).is_some_and(|track| {
                    track.config != config || track.main_delay_ms != main_delay_ms
                }) {
                    self.tracks.remove(&key);
                }
                if !self.tracks.contains_key(&key) {
                    let capture =
                        Capture::start(config.clone(), main_delay_ms, Some(id.to_owned()))?;
                    self.tracks.insert(
                        key.clone(),
                        Track {
                            config,
                            main_delay_ms,
                            capture,
                            player: None,
                            sink_key: String::new(),
                            pending: VecDeque::new(),
                            gain: GainTransition {
                                start: now,
                                duration: transition,
                                from: 0.0,
                                to: 1.0,
                            },
                            main_gain,
                        },
                    );
                }
                let track = self.tracks.get_mut(&key).unwrap();
                track.main_gain = main_gain;
                if track.gain.to == 0.0 {
                    track.gain = GainTransition {
                        start: now,
                        duration: transition,
                        from: track.gain.at(now),
                        to: 1.0,
                    };
                }
                let mode = track.capture.shared.ndi_mode.load(Ordering::Acquire);
                if mode & 1 != u64::from(ndi_enabled) {
                    track.capture.shared.ndi_mode.store(
                        (mode.wrapping_add(2) & !1) | u64::from(ndi_enabled),
                        Ordering::Release,
                    );
                    track.capture.ndi.reset();
                    track.pending.clear();
                }
                let route_key = format!("{sink_key}:{}:{}", main["routing"], main["delay"]);
                if !main_enabled || track.sink_key != route_key {
                    track.player = None;
                }
                if main_enabled && track.player.is_none() {
                    let sink = sink.ok_or("Audio input output device is unavailable.")?;
                    let player = Player::connect_new(sink.mixer());
                    player.set_volume(main_gain * track.gain.at(now));
                    track
                        .capture
                        .shared
                        .samples
                        .lock()
                        .map_err(|_| "Audio input buffer is unavailable.")?
                        .clear();
                    let source = InputSource {
                        shared: track.capture.shared.clone(),
                        reserve: (track.config.delay_ms + track.config.latency_ms + main_delay_ms)
                            as usize
                            * 48
                            * track.capture.bus_channels,
                        channels: track.capture.bus_channels.max(2),
                        capture_channels: track.capture.bus_channels,
                        frame: vec![0.0; 256 * track.capture.bus_channels.max(2)],
                        cursor: 256 * track.capture.bus_channels.max(2),
                    };
                    player.append(
                        RoutedSource::new(source, audio_routing(main))
                            .metered(crate::motion_background::AudioSource::Program),
                    );
                    track.player = Some(player);
                    track.sink_key = route_key;
                }
                if let Some(player) = &track.player {
                    player.set_volume(main_gain * track.gain.at(now));
                }
                Ok(())
            })();
            match result {
                Ok(()) => {
                    self.errors.remove(&key);
                }
                Err(error) => {
                    self.errors.insert(key, error);
                }
            }
        }
        self.tracks.retain(|key, track| {
            if !key.starts_with(&prefix) || active.contains(key) {
                return true;
            }
            if transition.is_zero() || (!main_enabled && !ndi_enabled) {
                return false;
            }
            if track.gain.to != 0.0 {
                track.gain = GainTransition {
                    start: now,
                    duration: transition,
                    from: track.gain.at(now),
                    to: 0.0,
                };
            }
            if !main_enabled {
                track.player = None;
            }
            if !ndi_enabled {
                track
                    .capture
                    .shared
                    .ndi_mode
                    .fetch_and(!1, Ordering::Release);
                track.capture.ndi.reset();
                track.pending.clear();
            }
            track.gain.at(now) > 0.0
        });
        self.errors.retain(|key, _| {
            !key.starts_with(&prefix) || active.contains(key) || meters.contains(key)
        });
        self.meters
            .retain(|key, _| !key.starts_with(&prefix) || meters.contains(key));
        match self.errors.iter().find(|(key, _)| key.starts_with(&prefix)) {
            Some((_, error)) => Err(error.clone()),
            None => match self
                .tracks
                .iter()
                .filter(|(key, _)| key.starts_with(&prefix))
                .find_map(|(_, track)| {
                    track
                        .capture
                        .shared
                        .error
                        .lock()
                        .ok()
                        .and_then(|error| error.clone())
                }) {
                Some(error) => Err(error),
                None => Ok(()),
            },
        }
    }

    fn meter(&mut self, key: &str, id: &str, capture: &Value) -> Result<(), String> {
        let config: crate::audio_input_config::CaptureConfig =
            serde_json::from_value(capture.clone()).map_err(|error| error.to_string())?;
        if self
            .meters
            .get(key)
            .is_none_or(|(running, _)| *running != config)
        {
            self.meters.remove(key);
            let capture = Capture::start(config.clone(), 0, Some(id.to_owned()))?;
            capture.shared.ndi_mode.store(0, Ordering::Release);
            self.meters.insert(key.to_owned(), (config, capture));
        }
        Ok(())
    }

    pub fn tick(&mut self, now: Instant) {
        self.tracks.retain(|_, track| {
            let gain = track.gain.at(now);
            if let Some(player) = &track.player {
                player.set_volume(track.main_gain * gain);
            }
            track.gain.to != 0.0 || gain > 0.0
        });
    }

    pub fn clear(&mut self, source: &str) {
        let prefix = format!("{source}\0");
        self.tracks.retain(|key, _| !key.starts_with(&prefix));
        self.meters.retain(|key, _| !key.starts_with(&prefix));
        self.errors.retain(|key, _| !key.starts_with(&prefix));
    }

    pub fn drain(&mut self, source: &str, now: Instant) -> VecDeque<NativePcmBlock> {
        let prefix = format!("{source}\0");
        let mut mixed = VecDeque::new();
        for (key, track) in &mut self.tracks {
            if !key.starts_with(&prefix) {
                continue;
            }
            if !track.capture.shared.running.load(Ordering::Acquire)
                || track.capture.shared.ndi_mode.load(Ordering::Acquire) & 1 == 0
            {
                track.pending.clear();
                track.capture.ndi.reset();
                continue;
            }
            while let Some(mut block) = track.capture.ndi.try_pop() {
                block.timestamp += Duration::from_millis(u64::from(
                    track.config.delay_ms + track.config.latency_ms,
                ));
                track.pending.push_back(block);
                if track.pending.len() > 512 {
                    track.pending.pop_front();
                }
            }
            let mut due = VecDeque::new();
            while track
                .pending
                .front()
                .is_some_and(|block| block.start_time() <= now)
            {
                let mut block = track.pending.pop_front().unwrap();
                let gain = track.gain.at(block.start_time());
                for sample in &mut block.samples {
                    *sample *= gain;
                }
                due.push_back(block);
            }
            mixed = mix_ndi_pending(&mut mixed, &mut due, 512).into();
        }
        mixed
    }

    pub fn status(&self) -> Value {
        let mut status = serde_json::Map::new();
        for (key, track) in &self.tracks {
            let shared = &track.capture.shared;
            let peaks = shared
                .channel_peaks
                .iter()
                .map(|peak| f32::from_bits(peak.load(Ordering::Relaxed)))
                .collect::<Vec<_>>();
            status.insert(key.clone(), json!({"running":shared.running.load(Ordering::Acquire),"peak":f32::from_bits(shared.peak.load(Ordering::Relaxed)),"channelPeaks":peaks,"error":shared.error.lock().ok().and_then(|error| error.clone())}));
        }
        for (key, error) in &self.errors {
            status.insert(key.clone(), json!({"running":false,"error":error}));
        }
        Value::Object(status)
    }
}

pub(crate) fn device_name(description: &cpal::DeviceDescription) -> String {
    // WASAPI exposes the endpoint's full friendly name in the first extended line.
    if cfg!(windows) {
        if let Some(name) = description.extended().first() {
            return name.clone();
        }
    }
    // ALSA lists one card under several PCMs with the same name; only the PCM ID in `driver` tells them apart.
    if cfg!(target_os = "linux") {
        if let Some(pcm) = description.driver() {
            return format!("{} ({pcm})", description.name());
        }
    }
    description.name().to_owned()
}

pub(crate) fn list_devices() -> Result<Value, String> {
    let devices = cpal::default_host()
        .input_devices()
        .map_err(|error| error.to_string())?;
    let mut available = Vec::new();
    let mut first_error = None;
    for device in devices {
        match (device.description(), device.default_input_config()) {
            (Ok(description), Ok(config)) => {
                available.push(
                    json!({"name": device_name(&description), "channels": config.channels()}),
                );
            }
            (Err(error), _) => {
                first_error.get_or_insert_with(|| error.to_string());
            }
            (_, Err(error)) => {
                first_error.get_or_insert_with(|| error.to_string());
            }
        }
    }
    if available.is_empty() {
        if let Some(error) = first_error {
            return Err(error);
        }
    }
    Ok(json!(available))
}
