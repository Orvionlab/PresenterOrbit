//! Bounded, cached peak overview of an audio asset for the timeline soundtrack lane.

use rodio::{Decoder, Source};
use serde_json::{json, Value};
use std::{
    fs::File,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, OnceLock},
    time::SystemTime,
};

/// Peak resolution kept per cached file: one value per 20 ms.
const BINS_PER_SECOND: u64 = 50;
/// Longest audio the overview decodes; a timeline is limited to 24 hours but
/// a soundtrack of more than four hours is rejected rather than truncated.
const MAX_SECONDS: u64 = 4 * 3600;
const MAX_BUCKETS: usize = 4096;
const CACHE_ENTRIES: usize = 8;

#[derive(Clone, PartialEq)]
struct CacheKey {
    path: PathBuf,
    modified: Option<SystemTime>,
    length: u64,
}

struct Overview {
    duration: f64,
    peaks: Vec<f32>,
}

type WaveformCache = Vec<(CacheKey, Arc<Overview>)>;

static CACHE: OnceLock<Mutex<WaveformCache>> = OnceLock::new();

fn decode(path: &Path) -> Result<Overview, String> {
    let file = File::open(path)
        .map_err(|error| format!("Cannot open soundtrack '{}': {error}", path.display()))?;
    let decoder = Decoder::try_from(file)
        .map_err(|error| format!("Cannot decode soundtrack '{}': {error}", path.display()))?;
    let channels = usize::from(decoder.channels().get());
    let rate = u64::from(decoder.sample_rate().get());
    let mut peaks: Vec<f32> = Vec::new();
    let mut frames = 0_u64;
    let mut frame_peak = 0.0_f32;
    for (index, sample) in decoder.enumerate() {
        frame_peak = frame_peak.max(sample.abs());
        if (index + 1) % channels != 0 {
            continue;
        }
        let bin = (frames * BINS_PER_SECOND / rate) as usize;
        if bin as u64 >= MAX_SECONDS * BINS_PER_SECOND {
            return Err("The soundtrack is longer than four hours.".into());
        }
        if peaks.len() <= bin {
            peaks.resize(bin + 1, 0.0);
        }
        peaks[bin] = peaks[bin].max(frame_peak.min(1.0));
        frame_peak = 0.0;
        frames += 1;
    }
    if frames == 0 {
        return Err("The soundtrack contains no audio.".into());
    }
    Ok(Overview {
        duration: frames as f64 / rate as f64,
        peaks,
    })
}

fn overview(path: &Path) -> Result<Arc<Overview>, String> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("Soundtrack '{}' is unavailable: {error}", path.display()))?;
    let key = CacheKey {
        path: path.to_path_buf(),
        modified: metadata.modified().ok(),
        length: metadata.len(),
    };
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    if let Some((_, found)) = cache
        .lock()
        .map_err(|_| "The waveform cache is unavailable.")?
        .iter()
        .find(|(cached, _)| *cached == key)
    {
        return Ok(found.clone());
    }
    let computed = Arc::new(decode(path)?);
    let mut cache = cache
        .lock()
        .map_err(|_| "The waveform cache is unavailable.")?;
    cache.retain(|(cached, _)| *cached != key);
    cache.push((key, computed.clone()));
    if cache.len() > CACHE_ENTRIES {
        cache.remove(0);
    }
    Ok(computed)
}

/// Peaks in 0..1 reduced to at most `buckets` values, plus the audio duration.
pub fn waveform(path: &Path, buckets: usize) -> Result<Value, String> {
    if buckets == 0 || buckets > MAX_BUCKETS {
        return Err(format!(
            "Waveform buckets must be between 1 and {MAX_BUCKETS}."
        ));
    }
    let overview = overview(path)?;
    let peaks: Vec<f32> = if overview.peaks.len() <= buckets {
        overview.peaks.clone()
    } else {
        (0..buckets)
            .map(|bucket| {
                let start = bucket * overview.peaks.len() / buckets;
                let end = ((bucket + 1) * overview.peaks.len() / buckets).max(start + 1);
                overview.peaks[start..end]
                    .iter()
                    .fold(0.0_f32, |peak, value| peak.max(*value))
            })
            .collect()
    };
    Ok(json!({ "durationSeconds": overview.duration, "peaks": peaks }))
}

/// Decode a small interval with an input seek, even when the file is several hours long.
pub fn window(path: &Path, start: f64) -> Result<Value, String> {
    const WINDOW_SECONDS: &str = "6";
    const BUCKETS_PER_SECOND: usize = 120;
    if !start.is_finite() || start < 0. {
        return Err("The waveform start must be finite and non-negative.".into());
    }
    let metadata = crate::media_metadata::probe(&json!(path))?;
    let rate = metadata["audioSampleRate"]
        .as_u64()
        .and_then(|rate| u32::try_from(rate).ok())
        .filter(|rate| *rate > 0)
        .ok_or("The audio waveform requires a valid sample rate.")? as usize;
    let channels = metadata["audioChannels"]
        .as_u64()
        .filter(|count| (1..=64).contains(count))
        .ok_or("The audio waveform requires between 1 and 64 channels.")?
        as usize;
    let mut command = Command::new(ffmpeg_sidecar::paths::ffmpeg_path());
    command
        .args([
            "-v",
            "error",
            "-nostdin",
            "-protocol_whitelist",
            "file",
            "-ss",
        ])
        .arg(start.to_string())
        .arg("-i")
        .arg(path)
        .args([
            "-map",
            "0:a:0",
            "-t",
            WINDOW_SECONDS,
            "-f",
            "f32le",
            "pipe:1",
        ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let result = command
        .output()
        .map_err(|error| format!("Cannot start the audio waveform decoder: {error}"))?;
    if !result.status.success() {
        return Err(format!(
            "Cannot decode the audio waveform: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }
    let frame_bytes = channels * size_of::<f32>();
    if !result.stdout.len().is_multiple_of(frame_bytes) {
        return Err("The audio waveform contains an incomplete frame.".into());
    }
    let frames_per_bucket = rate.div_ceil(BUCKETS_PER_SECOND);
    let mut peaks = vec![Vec::new(); channels];
    for bucket in result.stdout.chunks(frames_per_bucket * frame_bytes) {
        let mut maximum = [0.0_f32; 64];
        for frame in bucket.chunks_exact(frame_bytes) {
            for (peak, sample) in maximum.iter_mut().zip(frame.as_chunks::<4>().0) {
                *peak = peak.max(f32::from_le_bytes(*sample).abs().min(1.));
            }
        }
        for (peaks, peak) in peaks.iter_mut().zip(maximum) {
            peaks.push(peak);
        }
    }
    Ok(json!({"bucketSeconds": frames_per_bucket as f64 / rate as f64, "channels": peaks}))
}
