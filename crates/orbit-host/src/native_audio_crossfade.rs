use super::*;

pub(super) struct AudioCrossfade {
    pub(super) native: Option<NativeAudioTrack>,
    pub(super) decoder: Option<NdiDecoderTrack>,
    routing: Option<Value>,
    pcm_gain: f32,
    elapsed: Duration,
    duration: Duration,
    last_tick: Instant,
    paused: bool,
    waiting: bool,
}

impl AudioCrossfade {
    pub(super) fn fraction(&self) -> f32 {
        (self.elapsed.as_secs_f64() / self.duration.as_secs_f64()).clamp(0., 1.) as f32
    }
    fn scale(&self, blocks: &mut VecDeque<NativePcmBlock>, outgoing: bool) {
        for block in blocks {
            let delta = if self.paused || self.waiting {
                0.
            } else if block.timestamp >= self.last_tick {
                block.timestamp.duration_since(self.last_tick).as_secs_f64()
            } else {
                -self.last_tick.duration_since(block.timestamp).as_secs_f64()
            };
            let start = self.elapsed.as_secs_f64() + delta;
            for (index, sample) in block.samples.iter_mut().enumerate() {
                let time =
                    start + (index / block.channels.max(1)) as f64 / f64::from(block.sample_rate);
                let ratio = if self.waiting {
                    0.0
                } else {
                    (time / self.duration.as_secs_f64()).clamp(0., 1.) as f32
                };
                *sample *= if outgoing {
                    (1. - ratio) * self.pcm_gain
                } else {
                    ratio
                };
            }
        }
    }

    fn stage(&mut self, incoming: &VecDeque<NativePcmBlock>, now: Instant) -> FadePcm {
        let outgoing_raw = if let Some(track) = &mut self.native {
            fill_ndi_pending(track);
            std::mem::take(&mut track.ndi_pending)
        } else if let Some(track) = &mut self.decoder {
            fill_ndi_decoder_pending(track, now);
            std::mem::take(&mut track.pending)
        } else {
            VecDeque::new()
        };
        let mut incoming = incoming.clone();
        let mut outgoing = outgoing_raw.clone();
        self.scale(&mut incoming, false);
        if let Some((routing, gain)) = self
            .routing
            .as_ref()
            .filter(|value| !value.is_null())
            .and_then(|value| asset_audio_routing(value).ok())
        {
            apply_asset_routing(&mut outgoing, &routing, gain);
        }
        self.scale(&mut outgoing, true);
        FadePcm {
            incoming,
            outgoing,
            outgoing_raw,
        }
    }

    fn restore(&mut self, incoming: &mut VecDeque<NativePcmBlock>, mut pcm: FadePcm) {
        restore_unscaled_queue(incoming, &pcm.incoming);
        restore_unscaled_queue(&mut pcm.outgoing_raw, &pcm.outgoing);
        if let Some(track) = &mut self.native {
            track.ndi_pending = pcm.outgoing_raw;
        } else if let Some(track) = &mut self.decoder {
            track.pending = pcm.outgoing_raw;
        }
    }
}

struct FadePcm {
    incoming: VecDeque<NativePcmBlock>,
    outgoing: VecDeque<NativePcmBlock>,
    outgoing_raw: VecDeque<NativePcmBlock>,
}

fn media_fade_seconds(previous: &Value, incoming: &Value) -> Option<f64> {
    use crate::native_transitions::{resolve, TransitionKind};

    if crate::test_pattern::plays_sync_beep(incoming) {
        return None;
    }
    let before = &previous["layerTransitions"]["media"];
    let after = &incoming["layerTransitions"]["media"];
    let previous_slide = &previous["slideTransition"];
    let next_slide = &incoming["slideTransition"];
    let slide_takes_media = previous_slide["key"] != next_slide["key"]
        && (next_slide["includesMedia"] == true
            || (previous_slide["includesMedia"] == true && after["key"].is_null()));
    let transition = if slide_takes_media {
        next_slide
            .get("transition")
            .filter(|value| !value.is_null())
            .or_else(|| {
                next_slide["key"]
                    .is_null()
                    .then(|| &previous_slide["transition"])
            })
    } else if after.is_null() {
        None
    } else {
        after
            .get("transition")
            .filter(|value| !value.is_null())
            .or_else(|| after["key"].is_null().then(|| &before["transition"]))
    }?;
    let spec = resolve(transition).ok().flatten()?;
    matches!(
        spec.kind,
        TransitionKind::Fade
            | TransitionKind::Dissolve
            | TransitionKind::FadeThrough(_)
            | TransitionKind::FadeGray
    )
    .then_some(spec.duration_seconds)
}

impl NativeAudioRegistry {
    pub(crate) fn tick_crossfades(&mut self, now: Instant) {
        self.inputs.tick(now);
        if self.crossfades.is_empty() {
            return;
        }
        let sources: Vec<_> = self
            .ndi_content
            .keys()
            .filter(|source| {
                [PlaybackLayer::Media, PlaybackLayer::Music]
                    .into_iter()
                    .any(|layer| self.crossfades.contains_key(&track_key(source, layer)))
            })
            .cloned()
            .collect();
        for source in sources {
            if let Some(content) = self.ndi_content.get(&source).cloned() {
                self.update_crossfades(&source, &content, now);
            }
        }
    }

    pub(super) fn prepare_crossfade(
        &mut self,
        source: &str,
        layer: PlaybackLayer,
        content: &Value,
        now: Instant,
    ) {
        let Some(previous) = self.ndi_content.get(source) else {
            return;
        };
        let key = track_key(source, layer);
        let seconds = match layer {
            PlaybackLayer::Music => {
                let seconds = content["musicCrossfadeSeconds"].as_f64().unwrap_or(0.);
                if seconds <= 0. || local_music_path(content).is_none() {
                    self.crossfades.remove(&key);
                    return;
                }
                if previous["audioSelectionId"] == content["audioSelectionId"]
                    && previous["audioId"] == content["audioId"]
                {
                    return;
                }
                seconds
            }
            PlaybackLayer::Media => {
                if [
                    "backgroundSelectionId",
                    "backgroundMediaPath",
                    "backgroundMediaUrl",
                    "backgroundMediaType",
                ]
                .iter()
                .all(|field| previous[*field] == content[*field])
                {
                    return;
                }
                let Some(seconds) = media_fade_seconds(previous, content) else {
                    self.crossfades.remove(&key);
                    return;
                };
                seconds
            }
        };
        if playback_state(previous, layer).status == PlaybackStatus::Paused {
            self.crossfades.remove(&key);
            return;
        }
        let native = self.tracks.remove(&key);
        let decoder = self.ndi_decoders.remove(&key);
        if native.is_none() && decoder.is_none() {
            return;
        }
        let remaining = native
            .as_ref()
            .and_then(|track| {
                track
                    .loop_limit
                    .or(if track.looping { None } else { track.duration })
                    .map(|duration| {
                        (
                            duration,
                            track
                                .player
                                .get_pos()
                                .saturating_sub(track.delay)
                                .as_secs_f64()
                                * f64::from(track.rate),
                        )
                    })
            })
            .or_else(|| {
                decoder.as_ref().and_then(|track| {
                    track
                        .loop_limit
                        .or(if track.looping { None } else { track.duration })
                        .map(|duration| (duration, track.position_seconds()))
                })
            })
            .map(|(duration, position)| (duration - position).max(0.))
            .unwrap_or(seconds);
        let duration = if layer == PlaybackLayer::Music {
            seconds.min(remaining)
        } else {
            seconds
        };
        if duration <= 0. {
            return;
        }
        let pcm_gain = self
            .crossfades
            .get(&key)
            .map(AudioCrossfade::fraction)
            .unwrap_or(1.);
        self.crossfades.insert(
            key,
            AudioCrossfade {
                native,
                decoder,
                routing: previous
                    .get(match layer {
                        PlaybackLayer::Media => "backgroundAudioRouting",
                        PlaybackLayer::Music => "musicAudioRouting",
                    })
                    .cloned(),
                pcm_gain,
                elapsed: Duration::ZERO,
                duration: Duration::from_secs_f64(duration),
                last_tick: now,
                paused: false,
                waiting: layer == PlaybackLayer::Media
                    && content["backgroundPlaybackState"]["delayed"] == true,
            },
        );
    }

    pub(super) fn update_crossfades(&mut self, source: &str, content: &Value, now: Instant) {
        for layer in [PlaybackLayer::Media, PlaybackLayer::Music] {
            self.update_crossfade(source, layer, content, now);
        }
    }

    fn update_crossfade(
        &mut self,
        source: &str,
        layer: PlaybackLayer,
        content: &Value,
        now: Instant,
    ) {
        let key = track_key(source, layer);
        let Some(fade) = self.crossfades.get_mut(&key) else {
            return;
        };
        if !fade.paused && !fade.waiting {
            fade.elapsed += now.saturating_duration_since(fade.last_tick);
        }
        fade.last_tick = now;
        fade.waiting =
            layer == PlaybackLayer::Media && content["backgroundPlaybackState"]["delayed"] == true;
        let paused = layer == PlaybackLayer::Music
            && playback_state(content, layer).status == PlaybackStatus::Paused;
        let fraction = fade.fraction();
        let settings = normalize_audio_settings_value(&content["audioSettings"]);
        if let Some(track) = &mut fade.native {
            track.player.set_volume(
                gain_from_settings(&settings["main"]) * fade.pcm_gain * (1. - fraction),
            );
            if paused {
                track.player.pause();
            } else {
                track.player.play();
            }
        }
        if let Some(track) = &mut fade.decoder {
            track.status = if paused {
                PlaybackStatus::Paused
            } else {
                PlaybackStatus::Playing
            };
            if fade.paused != paused {
                track.next_block_at = Some(now);
            }
        }
        fade.paused = paused;
        if let Some(track) = self.tracks.get_mut(&key) {
            track
                .player
                .set_volume(gain_from_settings(&settings["main"]) * fraction);
        }
        if fade.elapsed >= fade.duration {
            self.crossfades.remove(&key);
        }
    }

    pub(super) fn mix_crossfade_audio(
        &mut self,
        source: &str,
        media: &mut VecDeque<NativePcmBlock>,
        music: &mut VecDeque<NativePcmBlock>,
        now: Instant,
    ) -> Option<Vec<NativePcmBlock>> {
        if self.crossfades.is_empty() {
            return None;
        }
        let [media_key, music_key] =
            [PlaybackLayer::Media, PlaybackLayer::Music].map(|layer| track_key(source, layer));
        let mut media_pcm = self
            .crossfades
            .get_mut(&media_key)
            .map(|fade| fade.stage(media, now));
        let mut music_pcm = self
            .crossfades
            .get_mut(&music_key)
            .map(|fade| fade.stage(music, now));
        if media_pcm.is_none() && music_pcm.is_none() {
            return None;
        }
        let mut empty_media = VecDeque::new();
        let mut empty_music = VecDeque::new();
        let (media_in, media_out) = match &mut media_pcm {
            Some(pcm) => (&mut pcm.incoming, &mut pcm.outgoing),
            None => (&mut *media, &mut empty_media),
        };
        let (music_in, music_out) = match &mut music_pcm {
            Some(pcm) => (&mut pcm.incoming, &mut pcm.outgoing),
            None => (&mut *music, &mut empty_music),
        };
        let mut mixed = Vec::new();
        for _ in 0..NDI_MAX_BLOCKS_PER_DRAIN {
            let Some(block) =
                mix_ndi_window_layers(&mut [media_in, music_in, media_out, music_out])
            else {
                break;
            };
            mixed.push(block);
        }
        for (key, incoming, pcm) in [(media_key, media, media_pcm), (music_key, music, music_pcm)] {
            if let Some(pcm) = pcm {
                if let Some(fade) = self.crossfades.get_mut(&key) {
                    fade.restore(incoming, pcm);
                }
            }
        }
        Some(mixed)
    }
}

// Keep queued samples unscaled so repeated drains and routing changes never apply a fade twice.
fn restore_unscaled_queue(raw: &mut VecDeque<NativePcmBlock>, consumed: &VecDeque<NativePcmBlock>) {
    raw.drain(..raw.len().saturating_sub(consumed.len()));
    for (raw, consumed) in raw.iter_mut().zip(consumed) {
        raw.offset_frames = consumed.offset_frames;
    }
}
