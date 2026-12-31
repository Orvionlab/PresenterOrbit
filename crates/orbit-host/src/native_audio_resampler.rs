//! Windowed-sinc conversion of live input frames to 48 kHz.
use crate::audio_input_config::MAX_AUDIO_INPUT_BUSES;

const TARGET_RATE: u32 = 48_000;
const TAPS: usize = 64;
/// Kaiser window shape for roughly 80 dB of image and alias rejection.
const KAISER_BETA: f64 = 8.0;
/// Just below the lowest Nyquist frequency, so the filter's slope stays mostly outside the audible band.
const CUTOFF: f64 = 0.96;

pub(super) struct Resampler {
    pub rate: u32,
    channels: usize,
    taps: usize,
    /// The greatest common divisor of both rates: `phase` only takes multiples of it.
    divisor: u32,
    phase: u32,
    /// One filter of `taps` coefficients per phase, oldest sample first. Empty at 48 kHz.
    filters: Vec<f32>,
    /// Every sample is stored twice per channel, so the last `taps` samples are always contiguous.
    history: Vec<f32>,
    cursor: usize,
}

impl Resampler {
    /// Computes the filters, so create it outside the audio callback.
    pub fn new(rate: u32, channels: usize) -> Self {
        let taps = TAPS * rate.div_ceil(TARGET_RATE) as usize;
        let divisor = gcd(rate, TARGET_RATE);
        let mut filters = Vec::new();
        if rate != TARGET_RATE {
            let cutoff = CUTOFF * (f64::from(TARGET_RATE) / f64::from(rate)).min(1.0);
            let half = taps as f64 / 2.0;
            for phase in 0..TARGET_RATE / divisor {
                let offset = f64::from(phase * divisor) / f64::from(TARGET_RATE);
                let filter = (0..taps)
                    .map(|index| {
                        let x = index as f64 - half + offset;
                        let window =
                            bessel_i0(KAISER_BETA * (1.0 - (x / half).powi(2)).max(0.0).sqrt());
                        sinc(cutoff * x) * window
                    })
                    .collect::<Vec<_>>();
                let sum = filter.iter().sum::<f64>();
                filters.extend(filter.iter().map(|value| (value / sum) as f32));
            }
        }
        Self {
            rate,
            channels,
            taps,
            divisor,
            phase: 0,
            filters,
            history: vec![0.0; taps * 2 * channels],
            cursor: 0,
        }
    }

    pub fn push(&mut self, frame: &[f32], mut emit: impl FnMut(&[f32])) {
        if self.rate == TARGET_RATE {
            emit(frame);
            return;
        }
        for (history, sample) in self.history.chunks_exact_mut(self.taps * 2).zip(frame) {
            history[self.cursor] = *sample;
            history[self.cursor + self.taps] = *sample;
        }
        self.cursor = (self.cursor + 1) % self.taps;
        self.phase += TARGET_RATE;
        while self.phase >= self.rate {
            self.phase -= self.rate;
            let filter = (self.phase / self.divisor) as usize * self.taps;
            let filter = &self.filters[filter..filter + self.taps];
            let mut output = [0.0; MAX_AUDIO_INPUT_BUSES];
            for (history, sample) in self.history.chunks_exact(self.taps * 2).zip(&mut output) {
                *sample = history[self.cursor..self.cursor + self.taps]
                    .iter()
                    .zip(filter)
                    .map(|(sample, coefficient)| sample * coefficient)
                    .sum();
            }
            emit(&output[..self.channels]);
        }
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

fn sinc(x: f64) -> f64 {
    let x = x * std::f64::consts::PI;
    if x == 0.0 {
        1.0
    } else {
        x.sin() / x
    }
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..32 {
        term *= (x / (2.0 * f64::from(k))).powi(2);
        sum += term;
    }
    sum
}
