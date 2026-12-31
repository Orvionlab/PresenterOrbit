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
    pub ndi_mode: AtomicU64,
    stop: AtomicBool,
}

pub(super) struct Capture {
    pub shared: Arc<Shared>,
    pub ndi: PcmTapReader,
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
        let ring_frames = ((config.delay_ms + config.latency_ms + main_delay_ms) as usize
            + SLACK_MS)
            * FRAMES_PER_MS;
        let shared = Arc::new(Shared {
            input_id,
            samples: SampleRing::new(ring_frames, bus_channels),
            error: Mutex::new(None),
            running: AtomicBool::new(false),
            peak: AtomicU32::new(0),
            channel_peaks: std::array::from_fn(|_| AtomicU32::new(0)),
            ndi_mode: AtomicU64::new(1),
            stop: AtomicBool::new(false),
        });
        let (writer, ndi) = PcmTap::new_input(bus_channels, 48_000);
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("orbit-audio-input".into())
            .spawn(move || {
                if config.ndi_source.is_some() {
                    run_ndi(config, worker, writer);
                    return;
                }
                let mut writer = Some(writer);
                while !worker.stop.load(Ordering::Acquire) {
                    match open(
                        &config,
                        worker.clone(),
                        writer.take().expect("capture writer"),
                    ) {
                        Ok((stream, returned)) => {
                            // The stream owns the writer until it is dropped; reconnect creates a new producer
                            // for the same bounded ring after the old callback has stopped.
                            while !worker.stop.load(Ordering::Acquire)
                                && worker.error.lock().unwrap().is_none()
                            {
                                std::thread::sleep(Duration::from_millis(100));
                            }
                            worker.running.store(false, Ordering::Release);
                            drop(stream);
                            writer = Some(returned());
                        }
                        Err((error, returned)) => {
                            *worker.error.lock().unwrap() = Some(error);
                            writer = Some(returned);
                        }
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
            ndi,
            bus_channels,
        })
    }
}

fn run_ndi(
    config: crate::audio_input_config::CaptureConfig,
    shared: Arc<Shared>,
    writer: PcmTapWriter,
) {
    let source = config
        .ndi_source
        .as_ref()
        .expect("validated NDI source")
        .clone();
    let mut processor = Processor {
        spectrum: shared.spectrum(config.routing_plan().bus_channels),
        writer,
        phase: 0,
        ndi_mode: 1,
        routing: Arc::new(config.routing_plan()),
        config,
        shared: shared.clone(),
    };
    while !shared.stop.load(Ordering::Acquire) {
        let result = (|| -> Result<(), String> {
            let mut receiver = crate::ndi_input::AudioReceiver::new(&source)?;
            let mut received = Instant::now();
            let mut rate = 0;
            let mut clock = CaptureClock {
                start: Instant::now(),
                frames: 0,
            };
            while !shared.stop.load(Ordering::Acquire) {
                match receiver.poll_routed(&processor.routing)? {
                    Some(frame) => {
                        let next_rate = frame.rate;
                        if !shared.running.swap(true, Ordering::AcqRel) || rate != next_rate {
                            processor.writer.reset(Duration::ZERO);
                            processor.phase = 0;
                            clock = CaptureClock {
                                start: Instant::now(),
                                frames: 0,
                            };
                        }
                        rate = next_rate;
                        *shared.error.lock().unwrap() = None;
                        processor.push_interleaved(&frame.samples, rate, Some(&mut clock));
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
        processor.writer.reset(Duration::ZERO);
        processor.phase = 0;
        if let Err(error) = result {
            *shared.error.lock().unwrap() = Some(error);
        }
        if !shared.stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

// The callback state can only be recovered once CPAL has stopped the stream.
type ReturnWriter = Box<dyn FnOnce() -> PcmTapWriter>;
type OpenResult = Result<(rodio::cpal::Stream, ReturnWriter), (String, PcmTapWriter)>;

fn open(
    config: &crate::audio_input_config::CaptureConfig,
    shared: Arc<Shared>,
    mut writer: PcmTapWriter,
) -> OpenResult {
    writer.reset(Duration::ZERO);
    let routing = Arc::new(config.routing_plan());
    let prepare = || -> Result<_, String> {
        crate::microphone::require_access()?;
        let host = rodio::cpal::default_host();
        let device = host
            .input_devices()
            .map_err(|e| e.to_string())?
            .find(|device| {
                device.description().is_ok_and(|description| {
                    config.device_name.as_deref().is_some_and(|name| {
                        super::inputs::device_name(&description) == name
                            || description.name() == name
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
        Ok((device, format))
    };
    let (device, format) = match prepare() {
        Ok(value) => value,
        Err(error) => return Err((error, writer)),
    };
    let state = Arc::new(Mutex::new(Some(Processor {
        spectrum: shared.spectrum(routing.bus_channels),
        writer,
        phase: 0,
        ndi_mode: 1,
        routing: routing.clone(),
        config: config.clone(),
        shared: shared.clone(),
    })));
    let callback = state.clone();
    let error_shared = shared.clone();
    let on_error = move |error| {
        error_shared.running.store(false, Ordering::Release);
        *error_shared.error.lock().unwrap() = Some(format!("Audio capture failed: {error}"));
    };
    let channels = format.channels() as usize;
    let rate = format.sample_rate();
    macro_rules! build {
        ($sample:ty) => {
            device.build_input_stream(
                &format.config(),
                move |data: &[$sample], _| {
                    if let Ok(mut state) = callback.try_lock() {
                        if let Some(processor) = state.as_mut() {
                            let routing = processor.routing.clone();
                            let mut peaks = [0.0f32; MAX_AUDIO_SOURCE_CHANNELS];
                            processor.push_frames(
                                data.chunks_exact(channels).map(|frame| {
                                    for (peak, sample) in peaks.iter_mut().zip(frame) {
                                        *peak = peak.max(
                                            rodio::cpal::Sample::to_sample::<f32>(*sample).abs(),
                                        );
                                    }
                                    let mut buses =
                                        [0.0; crate::audio_input_config::MAX_AUDIO_INPUT_BUSES];
                                    routing.map_channel_frame(
                                        |input| rodio::cpal::Sample::to_sample::<f32>(frame[input]),
                                        &mut buses,
                                    );
                                    buses
                                }),
                                rate,
                                None,
                            );
                            processor.shared.publish_channel_peaks(&peaks);
                        }
                    }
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
    let recover = move || {
        state
            .lock()
            .unwrap()
            .take()
            .expect("stopped capture callback")
            .writer
    };
    let stream = match stream {
        Ok(stream) => stream,
        Err(error) => return Err((error.to_string(), recover())),
    };
    *shared.error.lock().unwrap() = None;
    shared.running.store(true, Ordering::Release);
    if let Err(error) = stream.play() {
        shared.running.store(false, Ordering::Release);
        drop(stream);
        return Err((error.to_string(), recover()));
    }
    Ok((stream, Box::new(recover)))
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
    writer: PcmTapWriter,
    phase: u64,
    ndi_mode: u64,
    config: crate::audio_input_config::CaptureConfig,
    routing: Arc<crate::audio_input_config::InputRoutingPlan>,
    shared: Arc<Shared>,
}

struct CaptureClock {
    start: Instant,
    frames: u64,
}

impl CaptureClock {
    fn timestamp(&self) -> Instant {
        self.start + Duration::from_secs_f64(self.frames as f64 / 48_000.0)
    }
}

impl Processor {
    fn push_interleaved(&mut self, samples: &[f32], rate: u32, clock: Option<&mut CaptureClock>) {
        let channels = self.routing.bus_channels;
        let frames = samples.chunks_exact(channels).map(|frame| {
            let mut buses = [0.0; crate::audio_input_config::MAX_AUDIO_INPUT_BUSES];
            buses[..channels].copy_from_slice(frame);
            buses
        });
        self.push_frames(frames, rate, clock);
    }

    fn push_frames(
        &mut self,
        frames: impl Iterator<Item = [f32; crate::audio_input_config::MAX_AUDIO_INPUT_BUSES]>,
        rate: u32,
        mut clock: Option<&mut CaptureClock>,
    ) {
        let mode = self.shared.ndi_mode.load(Ordering::Acquire);
        if mode != self.ndi_mode {
            self.writer.reset(Duration::ZERO);
            self.ndi_mode = mode;
        }
        let gain = 10.0f32.powf(self.config.level_db / 20.0);
        let channels = self.routing.bus_channels;
        let ring = &self.shared.samples;
        let mut written = ring.written.load(Ordering::Relaxed);
        let mut peak = 0.0f32;
        for frame in frames {
            self.phase += 48_000;
            while self.phase >= u64::from(rate) {
                self.phase -= u64::from(rate);
                if let Some(tap) = &mut self.spectrum {
                    tap.push(&frame[..channels]);
                }
                for (channel, sample) in frame.iter().take(channels).enumerate() {
                    let sample = if sample.is_finite() {
                        *sample * gain
                    } else {
                        0.0
                    };
                    peak = peak.max(sample.abs());
                    if mode & 1 == 1 {
                        if let Some(clock) = clock.as_ref() {
                            self.writer.push_at(sample, clock.timestamp());
                        } else {
                            self.writer.push(sample);
                        }
                    }
                    ring.slot(written, channel)
                        .store(sample.to_bits(), Ordering::Relaxed);
                }
                written += 1;
                if let Some(clock) = clock.as_mut() {
                    clock.frames += 1;
                }
            }
        }
        ring.written.store(written, Ordering::Release);
        self.shared.peak.store(peak.to_bits(), Ordering::Relaxed);
    }
}

/// One capture thread writes and every player keeps its own read position, so neither side ever waits. The
/// oldest frames are overwritten; `InputSource` jumps ahead before it could read those.
pub(super) struct SampleRing {
    slots: Box<[AtomicU32]>,
    channels: usize,
    frames: usize,
    written: AtomicU64,
}

impl SampleRing {
    fn new(frames: usize, channels: usize) -> Self {
        Self {
            slots: (0..frames * channels).map(|_| AtomicU32::new(0)).collect(),
            channels,
            frames,
            written: AtomicU64::new(0),
        }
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
        if level > ring.frames - 100 * FRAMES_PER_MS {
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
