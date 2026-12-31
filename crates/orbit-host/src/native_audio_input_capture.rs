use super::resampler::Resampler;
use super::*;
use crate::audio_input_config::MAX_AUDIO_SOURCE_CHANNELS;
use rodio::cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    SampleFormat,
};
use std::sync::{
    atomic::{AtomicBool, AtomicU32},
    Mutex,
};

pub(super) struct Shared {
    input_id: Option<String>,
    samples: SampleRing,
    pub error: Mutex<Option<String>>,
    pub running: AtomicBool,
    pub peak: AtomicU32,
    pub channel_peaks: [AtomicU32; MAX_AUDIO_SOURCE_CHANNELS],
    stop: AtomicBool,
}

pub(super) struct Capture {
    pub shared: Arc<Shared>,
    pub bus_channels: usize,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
    }
}

impl Capture {
    pub fn start(
        config: crate::audio_input_config::CaptureConfig,
        main_delay_ms: u32,
        input_id: Option<String>,
    ) -> Result<Self, String> {
        config.validate()?;
        if main_delay_ms > 10_000 {
            return Err("Live audio output delay must not exceed 10000 ms.".into());
        }
        let routing = config.routing_plan();
        let bus_channels = routing.bus_channels;
        let shared = Arc::new(Shared {
            input_id,
            samples: SampleRing::new(ring_frames(&config, main_delay_ms), bus_channels),
            error: Mutex::new(None),
            running: AtomicBool::new(false),
            peak: AtomicU32::new(0),
            channel_peaks: std::array::from_fn(|_| AtomicU32::new(0)),
            stop: AtomicBool::new(false),
        });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("orbit-audio-input".into())
            .spawn(move || {
                if config.ndi_source.is_some() {
                    run_ndi(config, worker);
                    return;
                }
                while !worker.stop.load(Ordering::Acquire) {
                    match open(&config, worker.clone()) {
                        Ok(stream) => {
                            while !worker.stop.load(Ordering::Acquire)
                                && worker.error.lock().unwrap().is_none()
                            {
                                std::thread::sleep(Duration::from_millis(100));
                            }
                            worker.running.store(false, Ordering::Release);
                            drop(stream);
                        }
                        Err(error) => *worker.error.lock().unwrap() = Some(error),
                    }
                    worker.peak.store(0, Ordering::Relaxed);
                    if !worker.stop.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            shared,
            bus_channels,
        })
    }

    /// Whether another player with this output delay can read from this capture.
    pub fn fits(
        &self,
        config: &crate::audio_input_config::CaptureConfig,
        main_delay_ms: u32,
    ) -> bool {
        self.shared.samples.frames >= ring_frames(config, main_delay_ms)
    }

    /// Reads the next block for one NDI or recording consumer once its delayed start time has come.
    pub fn pop_block(
        &self,
        position: &mut Option<u64>,
        delay: Duration,
        now: Instant,
    ) -> Option<NativePcmBlock> {
        if !self.shared.running.load(Ordering::Acquire) {
            *position = None;
            return None;
        }
        let ring = &self.shared.samples;
        let written = ring.written.load(Ordering::Acquire);
        let at = *position.insert(
            position
                .filter(|at| written.saturating_sub(*at) <= ring.readable_frames())
                .unwrap_or_else(|| written.next_multiple_of(BLOCK_FRAMES as u64)),
        );
        if written < at + BLOCK_FRAMES as u64 {
            return None;
        }
        let timestamp = ring.stamped(at) + delay;
        if timestamp > now {
            return None;
        }
        *position = Some(at + BLOCK_FRAMES as u64);
        Some(NativePcmBlock {
            asset_routed: false,
            preserve_channel_count: true,
            samples: (at..at + BLOCK_FRAMES as u64)
                .flat_map(|frame| (0..ring.channels).map(move |channel| ring.get(frame, channel)))
                .collect(),
            sample_rate: 48_000,
            channels: ring.channels,
            timestamp,
            offset_frames: 0,
        })
    }
}

fn run_ndi(config: crate::audio_input_config::CaptureConfig, shared: Arc<Shared>) {
    let source = config
        .ndi_source
        .as_ref()
        .expect("validated NDI source")
        .clone();
    let mut processor = Processor::new(config, shared.clone(), 48_000);
    while !shared.stop.load(Ordering::Acquire) {
        let result = (|| -> Result<(), String> {
            let mut receiver = crate::ndi_input::AudioReceiver::new(&source)?;
            let mut received = Instant::now();
            while !shared.stop.load(Ordering::Acquire) {
                match receiver.poll_routed(&processor.routing)? {
                    Some(frame) => {
                        if !shared.running.swap(true, Ordering::AcqRel)
                            || processor.resampler.rate != frame.rate
                        {
                            processor.resampler =
                                Resampler::new(frame.rate, processor.routing.bus_channels);
                        }
                        *shared.error.lock().unwrap() = None;
                        processor.push_interleaved(&frame.samples);
                        shared.publish_channel_peaks(&frame.peaks);
                        received = Instant::now();
                    }
                    None if received.elapsed() > Duration::from_secs(2) => {
                        return Err("NDI audio source is not delivering audio.".into());
                    }
                    None => {}
                }
            }
            Ok(())
        })();
        shared.running.store(false, Ordering::Release);
        shared.peak.store(0, Ordering::Relaxed);
        if let Err(error) = result {
            *shared.error.lock().unwrap() = Some(error);
        }
        if !shared.stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

fn open(
    config: &crate::audio_input_config::CaptureConfig,
    shared: Arc<Shared>,
) -> Result<rodio::cpal::Stream, String> {
    let routing = Arc::new(config.routing_plan());
    crate::microphone::require_access()?;
    let host = rodio::cpal::default_host();
    let device = host
        .input_devices()
        .map_err(|e| e.to_string())?
        .find(|device| {
            device.description().is_ok_and(|description| {
                config.device_name.as_deref().is_some_and(|name| {
                    super::inputs::device_name(&description) == name || description.name() == name
                })
            })
        })
        .ok_or_else(|| {
            format!(
                "Audio input '{}' is unavailable.",
                config
                    .device_name
                    .as_deref()
                    .expect("validated local device")
            )
        })?;
    let format = device.default_input_config().map_err(|e| e.to_string())?;
    if routing.source_channels > format.channels() as usize {
        return Err("Selected audio input channel is unavailable.".into());
    }
    let mut processor = Processor::new(config.clone(), shared.clone(), format.sample_rate());
    let error_shared = shared.clone();
    let on_error = move |error| {
        error_shared.running.store(false, Ordering::Release);
        *error_shared.error.lock().unwrap() = Some(format!("Audio capture failed: {error}"));
    };
    let channels = format.channels() as usize;
    macro_rules! build {
        ($sample:ty) => {
            device.build_input_stream(
                &format.config(),
                move |data: &[$sample], _| {
                    let routing = processor.routing.clone();
                    let mut peaks = [0.0f32; MAX_AUDIO_SOURCE_CHANNELS];
                    processor.push_frames(data.chunks_exact(channels).map(|frame| {
                        for (peak, sample) in peaks.iter_mut().zip(frame) {
                            *peak = peak.max(rodio::cpal::Sample::to_sample::<f32>(*sample).abs());
                        }
                        let mut buses = [0.0; crate::audio_input_config::MAX_AUDIO_INPUT_BUSES];
                        routing.map_channel_frame(
                            |input| rodio::cpal::Sample::to_sample::<f32>(frame[input]),
                            &mut buses,
                        );
                        buses
                    }));
                    processor.shared.publish_channel_peaks(&peaks);
                },
                on_error,
                None,
            )
        };
    }
    let stream = match format.sample_format() {
        SampleFormat::I8 => build!(i8),
        SampleFormat::U8 => build!(u8),
        SampleFormat::F32 => build!(f32),
        SampleFormat::F64 => build!(f64),
        SampleFormat::I16 => build!(i16),
        SampleFormat::U16 => build!(u16),
        SampleFormat::I24 => build!(rodio::cpal::I24),
        SampleFormat::U24 => build!(rodio::cpal::U24),
        SampleFormat::I32 => build!(i32),
        SampleFormat::U32 => build!(u32),
        SampleFormat::I64 => build!(i64),
        SampleFormat::U64 => build!(u64),
        _ => Err(rodio::cpal::BuildStreamError::StreamConfigNotSupported),
    };
    let stream = stream.map_err(|error| error.to_string())?;
    *shared.error.lock().unwrap() = None;
    shared.running.store(true, Ordering::Release);
    if let Err(error) = stream.play() {
        shared.running.store(false, Ordering::Release);
        return Err(error.to_string());
    }
    Ok(stream)
}

impl Shared {
    fn spectrum(&self, channels: usize) -> Option<program_levels::Tap> {
        self.input_id.as_ref().map(|id| {
            program_levels::Tap::new(
                Some(crate::motion_background::AudioSource::Input(id.clone())),
                channels,
                48000,
            )
        })
    }
    fn publish_channel_peaks(&self, peaks: &[f32; MAX_AUDIO_SOURCE_CHANNELS]) {
        for (slot, peak) in self.channel_peaks.iter().zip(peaks) {
            slot.store(peak.to_bits(), Ordering::Relaxed);
        }
    }
}

struct Processor {
    spectrum: Option<program_levels::Tap>,
    resampler: Resampler,
    /// When the next frame was captured.
    clock: Instant,
    config: crate::audio_input_config::CaptureConfig,
    routing: Arc<crate::audio_input_config::InputRoutingPlan>,
    shared: Arc<Shared>,
}

impl Processor {
    fn new(
        config: crate::audio_input_config::CaptureConfig,
        shared: Arc<Shared>,
        rate: u32,
    ) -> Self {
        let routing = Arc::new(config.routing_plan());
        Self {
            spectrum: shared.spectrum(routing.bus_channels),
            resampler: Resampler::new(rate, routing.bus_channels),
            clock: Instant::now(),
            config,
            routing,
            shared,
        }
    }

    fn push_interleaved(&mut self, samples: &[f32]) {
        let channels = self.routing.bus_channels;
        let frames = samples.chunks_exact(channels).map(|frame| {
            let mut buses = [0.0; crate::audio_input_config::MAX_AUDIO_INPUT_BUSES];
            buses[..channels].copy_from_slice(frame);
            buses
        });
        self.push_frames(frames);
    }

    fn push_frames(
        &mut self,
        frames: impl Iterator<Item = [f32; crate::audio_input_config::MAX_AUDIO_INPUT_BUSES]>,
    ) {
        let now = Instant::now();
        if now.saturating_duration_since(self.clock) > CLOCK_JUMP
            || self.clock.saturating_duration_since(now) > CLOCK_JUMP
        {
            self.clock = now;
        }
        let gain = 10.0f32.powf(self.config.level_db / 20.0);
        let channels = self.routing.bus_channels;
        let ring = &self.shared.samples;
        let first = ring.written.load(Ordering::Relaxed);
        let mut written = first;
        let mut peak = 0.0f32;
        for mut frame in frames {
            for sample in &mut frame[..channels] {
                if !sample.is_finite() {
                    *sample = 0.0;
                }
            }
            self.resampler.push(&frame[..channels], |frame| {
                if let Some(tap) = &mut self.spectrum {
                    tap.push(frame);
                }
                if written.is_multiple_of(BLOCK_FRAMES as u64) {
                    ring.stamp(written, self.clock + frames_duration(written - first));
                }
                for (channel, sample) in frame.iter().enumerate() {
                    let sample = *sample * gain;
                    peak = peak.max(sample.abs());
                    ring.slot(written, channel)
                        .store(sample.to_bits(), Ordering::Relaxed);
                }
                written += 1;
            });
        }
        ring.written.store(written, Ordering::Release);
        self.shared.peak.store(peak.to_bits(), Ordering::Relaxed);
        // Blocks arrive in bursts, so timestamps count frames and only lean slowly towards the real time.
        let elapsed = frames_duration(written - first);
        let lean = elapsed / 1000;
        self.clock += elapsed;
        if now > self.clock - elapsed + CLOCK_TOLERANCE {
            self.clock += lean;
        } else if now + CLOCK_TOLERANCE < self.clock - elapsed {
            self.clock -= lean;
        }
    }
}

const CLOCK_JUMP: Duration = Duration::from_millis(100);
const CLOCK_TOLERANCE: Duration = Duration::from_millis(5);

fn frames_duration(frames: u64) -> Duration {
    Duration::from_nanos(frames * 1_000_000_000 / 48_000)
}

/// One capture thread writes and every player keeps its own read position, so neither side ever waits. The
/// oldest frames are overwritten; `InputSource` jumps ahead before it could read those.
pub(super) struct SampleRing {
    slots: Box<[AtomicU32]>,
    channels: usize,
    frames: usize,
    written: AtomicU64,
    /// The capture time of every block's first frame, in nanoseconds after `epoch`.
    stamps: Box<[AtomicU64]>,
    epoch: Instant,
}

fn ring_frames(config: &crate::audio_input_config::CaptureConfig, main_delay_ms: u32) -> usize {
    (((config.delay_ms + config.latency_ms + main_delay_ms) as usize + SLACK_MS) * FRAMES_PER_MS)
        .next_multiple_of(BLOCK_FRAMES)
}

impl SampleRing {
    fn new(frames: usize, channels: usize) -> Self {
        Self {
            slots: (0..frames * channels).map(|_| AtomicU32::new(0)).collect(),
            channels,
            frames,
            written: AtomicU64::new(0),
            stamps: (0..frames / BLOCK_FRAMES)
                .map(|_| AtomicU64::new(0))
                .collect(),
            epoch: Instant::now(),
        }
    }

    /// Older frames may be overwritten while they are read.
    fn readable_frames(&self) -> u64 {
        (self.frames - 100 * FRAMES_PER_MS) as u64
    }

    fn stamp_slot(&self, frame: u64) -> &AtomicU64 {
        &self.stamps[(frame / BLOCK_FRAMES as u64) as usize % self.stamps.len()]
    }

    fn stamp(&self, frame: u64, time: Instant) {
        let nanos = time.saturating_duration_since(self.epoch).as_nanos() as u64;
        self.stamp_slot(frame).store(nanos, Ordering::Relaxed);
    }

    fn stamped(&self, frame: u64) -> Instant {
        self.epoch + Duration::from_nanos(self.stamp_slot(frame).load(Ordering::Relaxed))
    }

    fn slot(&self, frame: u64, channel: usize) -> &AtomicU32 {
        &self.slots[(frame % self.frames as u64) as usize * self.channels + channel]
    }

    fn get(&self, frame: u64, channel: usize) -> f32 {
        f32::from_bits(self.slot(frame, channel).load(Ordering::Relaxed))
    }
}

const FRAMES_PER_MS: usize = 48;
/// How far the ring reaches beyond the configured delay and latency.
const SLACK_MS: usize = 500;
const BLOCK_FRAMES: usize = 256;
/// About one second, long enough to average out the bursts of both devices.
const DRIFT_WINDOW_BLOCKS: u32 = 188;
const DRIFT_TOLERANCE_FRAMES: i64 = 48;

pub(super) struct InputSource {
    shared: Arc<Shared>,
    channels: usize,
    /// The number of buffered frames to hold on average.
    target: usize,
    max_target: usize,
    position: u64,
    playing: bool,
    level_sum: u64,
    level_blocks: u32,
    /// Frames still to skip (positive) or repeat (negative) to follow the capture clock.
    drift: i64,
    frame: Vec<f32>,
    cursor: usize,
}

impl InputSource {
    /// Starts at the newest captured sample and holds back `reserve_ms` of audio.
    pub fn new(capture: &Capture, reserve_ms: u32) -> Self {
        let channels = capture.bus_channels.max(2);
        let target = reserve_ms as usize * FRAMES_PER_MS + BLOCK_FRAMES;
        Self {
            position: capture.shared.samples.written.load(Ordering::Acquire),
            shared: capture.shared.clone(),
            channels,
            target,
            max_target: target + 200 * FRAMES_PER_MS,
            playing: false,
            level_sum: 0,
            level_blocks: 0,
            drift: 0,
            frame: vec![0.0; BLOCK_FRAMES * channels],
            cursor: BLOCK_FRAMES * channels,
        }
    }

    fn rebuffer(&mut self) {
        self.playing = false;
        self.level_sum = 0;
        self.level_blocks = 0;
        self.drift = 0;
    }

    fn fill(&mut self) {
        self.frame.fill(0.0);
        let shared = self.shared.clone();
        let ring = &shared.samples;
        let written = ring.written.load(Ordering::Acquire);
        if !shared.running.load(Ordering::Acquire) {
            self.position = written;
            self.rebuffer();
            return;
        }
        let mut level = written.saturating_sub(self.position) as usize;
        if level as u64 > ring.readable_frames() {
            self.position = written - self.target as u64;
            level = self.target;
            self.rebuffer();
        }
        if !self.playing {
            if level < self.target {
                return;
            }
            self.playing = true;
        } else if level <= BLOCK_FRAMES {
            // The devices deliver in larger bursts than the buffer covers, so hold more from here on.
            self.target = (self.target + BLOCK_FRAMES).min(self.max_target);
            self.rebuffer();
            return;
        }
        self.level_sum += level as u64;
        self.level_blocks += 1;
        if self.level_blocks == DRIFT_WINDOW_BLOCKS {
            let error =
                (self.level_sum / u64::from(DRIFT_WINDOW_BLOCKS)) as i64 - self.target as i64;
            self.drift = error - error.clamp(-DRIFT_TOLERANCE_FRAMES, DRIFT_TOLERANCE_FRAMES);
            self.level_sum = 0;
            self.level_blocks = 0;
        }
        // Sliding over to the neighbouring frame within a block corrects one frame without a click.
        let step = self.drift.signum();
        self.drift -= step;
        for (index, frame) in self.frame.chunks_exact_mut(self.channels).enumerate() {
            let at = self.position + index as u64;
            for (channel, sample) in frame.iter_mut().take(ring.channels).enumerate() {
                *sample = ring.get(at, channel);
                if step != 0 {
                    let next = ring.get(at.saturating_add_signed(step), channel);
                    *sample += (next - *sample) * (index + 1) as f32 / BLOCK_FRAMES as f32;
                }
            }
        }
        self.position = (self.position + BLOCK_FRAMES as u64).saturating_add_signed(step);
    }
}

impl Iterator for InputSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.cursor == self.frame.len() {
            self.fill();
            self.cursor = 0;
        }
        let sample = self.frame[self.cursor];
        self.cursor += 1;
        Some(sample)
    }
}

impl Source for InputSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(self.channels as u16).unwrap()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        rodio::SampleRate::new(48_000).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}
