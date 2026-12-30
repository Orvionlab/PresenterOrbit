//! Process-local, shared decoded media cache. Preparation never holds an output renderer lock.
use super::{
    decode_native_image_asset, image_file_stamp, prepare_video_frames, turned_size,
    DecodedVideoFrame, ImageFileStamp, NativeImageAsset, PreparedVideo, VideoDecoder,
    VIDEO_BUFFER_FRAMES,
};
use crate::native_audio::VideoAudio;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Condvar, Mutex, OnceLock,
    },
};

const CACHE_BYTES: usize = 256 * 1024 * 1024;
const ASSET_BYTES: usize = 128 * 1024 * 1024;
// The standby decoder stays alive with its own queue. Leave room for other cue layers.
const MAX_STANDBY_FRAMES: usize = VIDEO_BUFFER_FRAMES * 2;
const CACHE_ENTRIES: usize = 128;
const MAX_REQUESTS: usize = 4096;

static STANDBY_OUTPUT_SIZE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn set_standby_output_size((width, height): (u32, u32)) {
    STANDBY_OUTPUT_SIZE.store(
        (u64::from(width) << 32) | u64::from(height),
        Ordering::Relaxed,
    );
}

fn standby_output_size() -> Option<(u32, u32)> {
    let size = STANDBY_OUTPUT_SIZE.load(Ordering::Relaxed);
    (size != 0).then_some(((size >> 32) as u32, size as u32))
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StandbyOptions {
    pub loop_input: bool,
    pub hardware_disabled: bool,
    pub turned: bool,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    path: PathBuf,
    kind: String,
    start_seconds: f64,
    standby: Option<StandbyOptions>,
}

impl Request {
    fn key(&self) -> (&Path, &str, u64) {
        (&self.path, &self.kind, self.start_seconds.abs().to_bits())
    }

    fn same_asset(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

enum Asset {
    Image(NativeImageAsset),
    Video(Vec<DecodedVideoFrame>),
}

impl Asset {
    fn bytes(&self) -> usize {
        match self {
            Self::Image(image) => image.decoded_bytes,
            Self::Video(frames) => frames
                .iter()
                .map(|frame| frame.image.as_bytes().len())
                .sum(),
        }
    }
}

struct Entry {
    request: Request,
    stamp: ImageFileStamp,
    asset: Asset,
    used: u64,
    priority: usize,
}

struct Standby {
    request: Request,
    stamp: ImageFileStamp,
    max_size: Option<(u32, u32)>,
    decoder: VideoDecoder,
    audio: Vec<VideoAudio>,
}

/// The sound opens at zero before it seeks, so a later start point needs both positions.
fn prepare_audio(path: &Path, start: f64, options: StandbyOptions) -> Vec<VideoAudio> {
    let starts = [0., start];
    let starts = if start > 0. {
        &starts[..]
    } else {
        &starts[..1]
    };
    // The take opens the sound again and reports why it cannot play.
    starts
        .iter()
        .filter_map(|start| {
            VideoAudio::open_media(path, *start, options.loop_input)
                .ok()
                .flatten()
        })
        .collect()
}

/// The waiting sound of the standby video, for the take that starts it.
pub(crate) fn audio(path: &Path, start: f64, looping: bool) -> Option<VideoAudio> {
    let mut state = SERVICE.get()?.as_ref().ok()?.state.lock().ok()?;
    let standby = state.standby.as_mut().filter(|standby| {
        standby.request.path == path
            && image_file_stamp(path).is_ok_and(|stamp| stamp == standby.stamp)
    })?;
    let index = standby
        .audio
        .iter()
        .position(|audio| audio.starts_at(start, looping))?;
    Some(standby.audio.swap_remove(index))
}

#[derive(Default)]
struct State {
    generation: u64,
    requests: Vec<Request>,
    processed: usize,
    entries: Vec<Entry>,
    standby: Option<Standby>,
    errors: Vec<Value>,
    skipped: usize,
    image_hits: u64,
    video_hits: u64,
    standby_hits: u64,
    uses: u64,
}

impl State {
    fn bytes(&self) -> usize {
        self.entries.iter().map(|entry| entry.asset.bytes()).sum()
    }
    fn status(&self) -> Value {
        let (metadata_loads, metadata_hits) = crate::media_metadata::cache_counts();
        json!({"generation":self.generation,"pending":self.processed < self.requests.len(),
            "requested":self.requests.len(),"bytes":self.bytes(),"budgetBytes":CACHE_BYTES,
            "imageHits":self.image_hits,"videoHits":self.video_hits,"standbyHits":self.standby_hits,"skipped":self.skipped,
            "standbyPath":self.standby.as_ref().map(|standby| &standby.request.path),
            "metadataLoads":metadata_loads,"metadataHits":metadata_hits,
            "ready":self.entries.iter().map(|entry|json!({"path":entry.request.path,"kind":entry.request.kind,"startSeconds":entry.request.start_seconds})).collect::<Vec<_>>(),
            "errors":self.errors})
    }
}

struct Service {
    state: Mutex<State>,
    changed: Condvar,
}
static SERVICE: OnceLock<Result<Arc<Service>, String>> = OnceLock::new();

fn service() -> Result<&'static Arc<Service>, String> {
    SERVICE
        .get_or_init(|| {
            let service = Arc::new(Service {
                state: Mutex::new(State::default()),
                changed: Condvar::new(),
            });
            let worker = service.clone();
            std::thread::Builder::new()
                .name("orbit-media-preparation".into())
                .spawn(move || run(worker))
                .map_err(|error| format!("Media preparation could not start: {error}"))?;
            Ok(service)
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) fn prepare(value: Value) -> Result<Value, String> {
    let requests: Vec<Request> = serde_json::from_value(value)
        .map_err(|error| format!("Invalid media preparation request: {error}"))?;
    if requests.len() > MAX_REQUESTS {
        return Err(format!(
            "Media preparation accepts at most {MAX_REQUESTS} items."
        ));
    }
    for request in &requests {
        if !request.path.is_absolute()
            || !matches!(request.kind.as_str(), "image" | "video")
            || !request.start_seconds.is_finite()
            || request.start_seconds < 0.
            || request.kind == "image" && request.start_seconds != 0.
            || request.standby.is_some()
                && (request.kind != "video"
                    || request.standby.is_some_and(|options| options.loop_input)
                        && request.start_seconds != 0.)
        {
            return Err("Media preparation requires an absolute path, image/video kind and a non-negative start point (zero for images).".into());
        }
    }
    if requests
        .iter()
        .filter(|request| request.standby.is_some())
        .count()
        > 1
    {
        return Err("Media preparation accepts only one standby video.".into());
    }
    let mut priorities = std::collections::HashMap::with_capacity(requests.len());
    for (index, request) in requests.iter().enumerate() {
        priorities.entry(request.key()).or_insert(index);
    }
    let service = service()?;
    let mut state = service
        .state
        .lock()
        .map_err(|_| "Media preparation state is unavailable.")?;
    state.generation = state.generation.wrapping_add(1);
    if state.standby.as_ref().is_some_and(|standby| {
        !requests.iter().any(|request| {
            request.same_asset(&standby.request) && request.standby == standby.request.standby
        })
    }) {
        state.standby = None;
    }
    for entry in &mut state.entries {
        entry.priority = priorities
            .get(&entry.request.key())
            .copied()
            .unwrap_or(usize::MAX);
    }
    state.requests = requests;
    state.processed = 0;
    state.errors.clear();
    state.skipped = 0;
    if state.requests.is_empty() {
        state.entries.clear();
    }
    let status = state.status();
    service.changed.notify_one();
    Ok(status)
}

pub(crate) fn status() -> Result<Value, String> {
    let service = service()?;
    let state = service
        .state
        .lock()
        .map_err(|_| "Media preparation state is unavailable.")?;
    Ok(state.status())
}

fn run(service: Arc<Service>) {
    loop {
        let (generation, index, request) = {
            let Ok(mut state) = service.state.lock() else {
                return;
            };
            while state.processed == state.requests.len() {
                state = match service.changed.wait(state) {
                    Ok(state) => state,
                    Err(_) => return,
                };
            }
            (
                state.generation,
                state.processed,
                state.requests[state.processed].clone(),
            )
        };
        let result = (|| {
            let stamp = image_file_stamp(&request.path)?;
            let mut state = service
                .state
                .lock()
                .map_err(|_| "Media preparation state is unavailable.")?;
            if state.generation != generation {
                return Ok((stamp, None));
            }
            let cached = state
                .entries
                .iter()
                .any(|entry| entry.request.same_asset(&request) && entry.stamp == stamp);
            let standby_ready = request.standby.is_none()
                || state.standby.as_ref().is_some_and(|standby| {
                    standby.request.same_asset(&request)
                        && standby.request.standby == request.standby
                        && standby.stamp == stamp
                });
            if !cached {
                state
                    .entries
                    .retain(|entry| !entry.request.same_asset(&request));
            }
            if cached && standby_ready {
                return Ok((stamp, None));
            }
            let protected = state.entries.iter().filter(|entry| entry.priority < index);
            let remaining = CACHE_BYTES
                - protected
                    .clone()
                    .map(|entry| entry.asset.bytes())
                    .sum::<usize>();
            if !cached && (remaining == 0 || protected.count() == CACHE_ENTRIES) {
                state.skipped += 1;
                return Ok((stamp, None));
            }
            drop(state);
            let (asset, standby) = if request.kind == "image" {
                let mut image =
                    decode_native_image_asset(&request.path, stamp, 0, Some(ASSET_BYTES))?;
                image.prepare_reductions(ASSET_BYTES);
                (Asset::Image(image), None)
            } else {
                let metadata = crate::media_metadata::probe(&json!(request.path))?;
                let width = metadata["width"]
                    .as_f64()
                    .ok_or("Video width is unavailable.")?;
                let height = metadata["height"]
                    .as_f64()
                    .ok_or("Video height is unavailable.")?;
                let max_size = request
                    .standby
                    .and_then(|options| {
                        standby_output_size().map(|size| turned_size(size, options.turned))
                    })
                    .filter(|&(w, h)| width > f64::from(w) || height > f64::from(h));
                let frame_pixels = max_size.map_or(width * height, |(w, h)| {
                    (width * height).min(f64::from(w) * f64::from(h))
                });
                if frame_pixels * 4. > ASSET_BYTES as f64 {
                    return Err("Video exceeds the media preparation budget.".into());
                }
                if metadata["durationSeconds"]
                    .as_f64()
                    .is_some_and(|duration| request.start_seconds >= duration)
                {
                    return Err("Video preparation must start before the end of the video.".into());
                }
                // Do not launch FFmpeg for videos whose first frame cannot be retained.
                let available_frames =
                    (remaining.min(ASSET_BYTES) as f64 / (frame_pixels * 3.)) as usize;
                if available_frames == 0 {
                    let mut state = service
                        .state
                        .lock()
                        .map_err(|_| "Media preparation state is unavailable.")?;
                    if state.generation == generation {
                        state.skipped += 1;
                    }
                    return Ok((stamp, None));
                }
                let count = request
                    .standby
                    .map_or(VIDEO_BUFFER_FRAMES, |_| MAX_STANDBY_FRAMES)
                    .min(available_frames);
                let (frames, standby) = prepare_video_frames(
                    &request.path,
                    request.start_seconds,
                    count,
                    request.standby,
                    max_size,
                )?;
                (
                    Asset::Video(frames),
                    standby.map(|decoder| (decoder, max_size)),
                )
            };
            if image_file_stamp(&request.path)? != stamp {
                return Err("Media changed during preparation.".into());
            }
            let standby = standby.map(|(decoder, max_size)| {
                let audio = request.standby.map_or_else(Vec::new, |options| {
                    prepare_audio(&request.path, request.start_seconds, options)
                });
                (decoder, max_size, audio)
            });
            Ok::<_, String>((stamp, Some((asset, standby))))
        })();
        let Ok(mut state) = service.state.lock() else {
            return;
        };
        if state.generation != generation {
            continue;
        }
        state.processed += 1;
        match result {
            Ok((stamp, Some((asset, standby)))) => {
                state
                    .entries
                    .retain(|entry| !entry.request.same_asset(&request));
                while state.bytes() + asset.bytes() > CACHE_BYTES
                    || state.entries.len() >= CACHE_ENTRIES
                {
                    let victim = state
                        .entries
                        .iter()
                        .enumerate()
                        .filter_map(|(entry_index, entry)| {
                            let priority = entry.priority;
                            (priority > index).then_some((entry_index, priority, entry.used))
                        })
                        .max_by_key(|(_, priority, used)| (*priority, std::cmp::Reverse(*used)))
                        .map(|(index, ..)| index);
                    let Some(victim) = victim else {
                        break;
                    };
                    state.entries.remove(victim);
                }
                if state.bytes() + asset.bytes() <= CACHE_BYTES
                    && state.entries.len() < CACHE_ENTRIES
                {
                    if let Some((decoder, max_size, audio)) = standby {
                        state.standby = Some(Standby {
                            request: request.clone(),
                            stamp,
                            max_size,
                            decoder,
                            audio,
                        });
                    }
                    state.uses += 1;
                    let used = state.uses;
                    state.entries.push(Entry {
                        request,
                        stamp,
                        asset,
                        used,
                        priority: index,
                    });
                } else {
                    state.skipped += 1;
                }
            }
            Ok((_, None)) => {}
            Err(error) => state
                .errors
                .push(json!({"path":request.path,"error":error})),
        }
    }
}

pub(super) fn image(
    path: &Path,
    stamp: ImageFileStamp,
) -> Result<Option<NativeImageAsset>, String> {
    let Some(service) = SERVICE.get() else {
        return Ok(None);
    };
    let service = service.as_ref().map_err(Clone::clone)?;
    let mut state = service
        .state
        .lock()
        .map_err(|_| "Media preparation state is unavailable.")?;
    let Some(index) = state.entries.iter().position(|entry| {
        entry.request.path == path && entry.stamp == stamp && matches!(entry.asset, Asset::Image(_))
    }) else {
        return Ok(None);
    };
    state.uses += 1;
    state.entries[index].used = state.uses;
    state.image_hits += 1;
    Ok(match &state.entries[index].asset {
        Asset::Image(asset) => Some(asset.clone()),
        Asset::Video(_) => None,
    })
}

pub(super) fn video(
    path: &Path,
    start_seconds: f64,
    options: StandbyOptions,
    max_size: Option<(u32, u32)>,
) -> Result<Option<PreparedVideo>, String> {
    let Some(service) = SERVICE.get() else {
        return Ok(None);
    };
    let service = service.as_ref().map_err(Clone::clone)?;
    let stamp = image_file_stamp(path)?;
    let mut state = service
        .state
        .lock()
        .map_err(|_| "Media preparation state is unavailable.")?;
    let Some(index) = state.entries.iter().position(|entry| {
        entry.request.path == path
            && entry.stamp == stamp
            && entry.request.start_seconds == start_seconds
            && matches!(entry.asset, Asset::Video(_))
    }) else {
        return Ok(None);
    };
    state.uses += 1;
    state.entries[index].used = state.uses;
    state.video_hits += 1;
    let fits_output = match &state.entries[index].asset {
        Asset::Video(frames) => max_size.is_none_or(|(width, height)| {
            frames
                .first()
                .is_some_and(|frame| frame.image.width() <= width && frame.image.height() <= height)
        }),
        Asset::Image(_) => false,
    };
    let standby = if state.standby.as_ref().is_some_and(|standby| {
        standby.request.path == path
            && standby.request.start_seconds == start_seconds
            && standby.request.standby == Some(options)
            && standby.stamp == stamp
            && (standby.max_size == max_size || (standby.max_size.is_none() && fits_output))
    }) {
        state.standby_hits += 1;
        state.standby.take().map(|standby| {
            // Closing sound that was not used waits for its process.
            if !standby.audio.is_empty() {
                std::thread::spawn(move || drop(standby.audio));
            }
            standby.decoder
        })
    } else {
        None
    };
    Ok(match &state.entries[index].asset {
        Asset::Video(image) => Some((image.clone(), standby)),
        Asset::Image(_) => None,
    })
}
