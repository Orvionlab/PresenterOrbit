//! The test tones of the main and inspector routing. They have their own sinks in the UI process, so a tone sounds
//! without an open output or any playing audio. The NDI tone is mixed into the NDI audio instead.
use super::*;

#[derive(Default)]
pub(crate) struct TestTones {
    pending: Option<Value>,
    main: Tone,
    inspector: Tone,
}

#[derive(Default)]
struct Tone {
    player: Option<(String, Player)>,
    sink: Option<(String, MixerDeviceSink)>,
}

impl TestTones {
    /// Takes the normalized audio settings; the next `sync` opens or closes the devices.
    pub(crate) fn set(&mut self, audio: &Value) {
        self.pending = Some(audio.clone());
    }

    pub(crate) fn stop(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn sync(&mut self) {
        let Some(audio) = self.pending.take() else {
            return;
        };
        for (group, tone) in [("main", &mut self.main), ("inspector", &mut self.inspector)] {
            if let Err(error) = tone.apply(&audio[group]) {
                *tone = Tone::default();
                eprintln!("Test tone ({group}): {error}");
            }
        }
    }
}

impl Tone {
    fn apply(&mut self, section: &Value) -> Result<(), String> {
        let routing = tone_routing(section);
        let Some((device, channels)) = main_audio_target(section).filter(|_| routing.has_tone())
        else {
            *self = Self::default();
            return Ok(());
        };
        let key = main_audio_sink_key(&device, channels);
        if self.sink.as_ref().is_none_or(|(open, _)| *open != key) {
            *self = Self::default();
            self.sink = Some((key, open_main_audio_sink(&device, channels)?));
        }
        let sink = &self.sink.as_ref().expect("sink was opened").1;
        let signature = routing.signature();
        if self
            .player
            .as_ref()
            .is_none_or(|(current, _)| *current != signature)
        {
            let player = Player::connect_new(sink.mixer());
            player.set_volume(gain_from_settings(section));
            player.append(RoutedSource::new(silence(), routing));
            self.player = Some((signature, player));
        } else if let Some((_, player)) = &self.player {
            player.set_volume(gain_from_settings(section));
        }
        Ok(())
    }
}

fn silence() -> impl Source + Send + 'static {
    rodio::source::Zero::new(
        ChannelCount::new(2).expect("stereo has two channels"),
        rodio::SampleRate::new(NDI_MIX_SAMPLE_RATE).expect("non-zero sample rate"),
    )
}
