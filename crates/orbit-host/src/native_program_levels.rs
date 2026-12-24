//! Per-channel RMS of the routed main-output audio, for the operator's program meters. Sources opt in with
//! `RoutedSource::metered`; the audio thread only does atomic stores.
use super::*;
use crate::motion_background::AudioSource;
use std::sync::atomic::AtomicU32;
use std::sync::{LazyLock, Weak};

/// The range a band starts from, in decibels. Its loud end never drops lower, so hiss stays at rest.
const QUIET: (f32, f32) = (-80., -54.);
/// A paused or stopped source stops pulling samples, so its last reading is older than this when it is silent.
const STALE: Duration = Duration::from_millis(250);
static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);
static TRACKS: Mutex<Vec<Weak<TrackLevels>>> = Mutex::new(Vec::new());

struct TrackLevels {
    /// `None` for an operator audition, which stays out of the program meters.
    source: Option<AudioSource>,
    bands: [AtomicU32; 8],
    channels: usize,
    levels: [AtomicU32; MAX_OUTPUT_CHANNELS as usize],
    updated_ms: AtomicU64,
}

pub(super) struct Tap {
    shared: Arc<TrackLevels>,
    sums: Vec<f64>,
    filters: [f32; 7],
    coefficients: [f32; 7],
    energy: [f32; 8],
    envelope: [f32; 8],
    /// The quietest and loudest recent level per band, in decibels.
    range: [(f32, f32); 8],
    frames: usize,
    window: usize,
}

/// The web-audio analyser scale of `getAnalyserLevel`: -60 dB is 0 and 0 dB is 100.
pub fn rms_percent(rms: f64) -> f32 {
    (((20. * rms.max(0.001).log10() + 60.) / 60.) * 100.)
        .round()
        .clamp(0., 100.) as f32
}

/// Where a band sits between its own recent quiet and loud moments. Mastered music hardly changes in absolute
/// level above the bass, so a fixed scale would leave those bands still.
fn relative_level(rms: f32, (floor, peak): &mut (f32, f32)) -> f32 {
    let level = 20. * rms.max(1e-4).log10();
    let span = *peak - *floor;
    // Per window of 10 ms: the range follows the music within a few seconds.
    *floor = level.min(*floor + span * 0.003);
    *peak = level.max(*peak - span * 0.0015).max(QUIET.1);
    let bottom = floor.max(*peak - 24.).min(*peak - 9.);
    // Squared, so a beat stands out from the sustained sound around it.
    ((level - bottom) / (*peak - bottom)).clamp(0., 1.).powi(2)
}

impl Tap {
    pub(super) fn new(source: Option<AudioSource>, channels: usize, sample_rate: u32) -> Self {
        let shared = Arc::new(TrackLevels {
            source,
            bands: Default::default(),
            channels: channels.min(MAX_OUTPUT_CHANNELS as usize),
            levels: Default::default(),
            updated_ms: AtomicU64::new(0),
        });
        if let Ok(mut tracks) = TRACKS.lock() {
            tracks.retain(|track| track.strong_count() > 0);
            tracks.push(Arc::downgrade(&shared));
        }
        Self {
            filters: [0.; 7],
            coefficients: [100., 200., 400., 800., 1600., 3200., 6400.]
                .map(|hz| 1. - (-std::f32::consts::TAU * hz / sample_rate as f32).exp()),
            energy: [0.; 8],
            envelope: [0.; 8],
            range: [QUIET; 8],
            sums: vec![0.; shared.channels],
            shared,
            frames: 0,
            window: (sample_rate as usize / 100).max(1),
        }
    }

    pub(super) fn push(&mut self, frame: &[f32]) {
        for (sum, sample) in self.sums.iter_mut().zip(frame) {
            *sum += f64::from(*sample) * f64::from(*sample);
        }
        // Adjacent low-pass differences form octave bands without allocating in the audio callback.
        let mono = frame.iter().copied().filter(|v| v.is_finite()).sum::<f32>()
            / frame.len().max(1) as f32;
        let mut previous = 0.;
        for ((state, coefficient), sum) in self
            .filters
            .iter_mut()
            .zip(self.coefficients)
            .zip(&mut self.energy)
        {
            *state += coefficient * (mono - *state);
            *sum += (*state - previous).powi(2);
            previous = *state;
        }
        self.energy[7] += (mono - previous).powi(2);
        self.frames += 1;
        if self.frames < self.window {
            return;
        }
        for (sum, level) in self.sums.iter_mut().zip(&self.shared.levels) {
            level.store(
                rms_percent((*sum / self.frames as f64).sqrt()).to_bits(),
                Ordering::Relaxed,
            );
            *sum = 0.;
        }
        for (((sum, level), range), slot) in self
            .energy
            .iter_mut()
            .zip(&mut self.envelope)
            .zip(&mut self.range)
            .zip(&self.shared.bands)
        {
            let target = relative_level((*sum / self.frames as f32).sqrt(), range);
            *level = target.max(*level * 0.775);
            slot.store(level.to_bits(), Ordering::Relaxed);
            *sum = 0.;
        }
        self.frames = 0;
        self.shared
            .updated_ms
            .store(CLOCK.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
    }

    pub(super) fn reset(&mut self) {
        self.sums.fill(0.);
        self.energy.fill(0.);
        self.filters.fill(0.);
        self.envelope.fill(0.);
        self.range.fill(QUIET);
        self.frames = 0;
        self.shared.updated_ms.store(0, Ordering::Relaxed);
    }
}

/// The loudest fresh reading per channel across the playing main-output sources; empty when none plays.
pub fn program_audio_levels() -> Vec<f32> {
    let now = CLOCK.elapsed().as_millis() as u64;
    let Ok(tracks) = TRACKS.lock() else {
        return Vec::new();
    };
    let mut levels: Vec<f32> = Vec::new();
    for track in tracks.iter().filter_map(Weak::upgrade) {
        if matches!(track.source, None | Some(AudioSource::Input(_))) {
            continue;
        }
        let updated = track.updated_ms.load(Ordering::Relaxed);
        if updated == 0 || now.saturating_sub(updated - 1) > STALE.as_millis() as u64 {
            continue;
        }
        levels.resize(levels.len().max(track.channels), 0.);
        for (level, stored) in levels.iter_mut().zip(&track.levels[..track.channels]) {
            *level = level.max(f32::from_bits(stored.load(Ordering::Relaxed)));
        }
    }
    levels
}

pub fn motion_spectrum(source: &AudioSource) -> Result<[f32; 8], String> {
    let now = CLOCK.elapsed().as_millis() as u64;
    let tracks = TRACKS
        .lock()
        .map_err(|_| "Program spectrum is unavailable.")?;
    let mut result = [0.0_f32; 8];
    for track in tracks.iter().filter_map(Weak::upgrade) {
        let selected = match (source, &track.source) {
            (AudioSource::Input(_), None) => false,
            (_, None) => true,
            (AudioSource::Program, Some(played)) => !matches!(played, AudioSource::Input(_)),
            (AudioSource::Music, Some(played)) => {
                matches!(played, AudioSource::Music | AudioSource::Track(_))
            }
            (_, Some(played)) => source == played,
        };
        if !selected {
            continue;
        }
        let updated = track.updated_ms.load(Ordering::Relaxed);
        if updated == 0 || now.saturating_sub(updated - 1) > STALE.as_millis() as u64 {
            continue;
        }
        for (value, slot) in result.iter_mut().zip(&track.bands) {
            *value = value.max(f32::from_bits(slot.load(Ordering::Relaxed)));
        }
    }
    Ok(result)
}
