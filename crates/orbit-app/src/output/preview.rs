//! Native frames, latest-wins delivery, first-frame readiness, and bounded still caching.

use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{div, prelude::*, Context, Entity, Render, RenderImage, Subscription, Window};
use orbit_host::{native_compositor::NativeFrame, Host};
use orbit_ui::controls::EmptyState;
use orbit_ui::{bgra_image, ActiveTheme, FrameSize, FrameView, Presented, Translator};
use serde_json::Value;

use crate::collections::model::Item;
use crate::locked::Locked;
use crate::startup::first_page::{self, Asset};

const CACHE_BYTES: usize = 64 * 1024 * 1024;
const CACHE_ENTRIES: usize = 128;
// Sample faster than a 30 fps source so timer and presentation jitter do not skip source frames.
const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);
// Timers and clocks in editor stills show whole seconds.
const LINKED_INTERVAL: Duration = Duration::from_secs(1);
// A stalled UI thread paints nothing either. Only a preview unpainted for this
// long is hidden; a shorter stall must not tear down and reconnect the stream.
const MONITOR_HIDDEN_AFTER: Duration = Duration::from_secs(2);
// The program picture stays this long while the local decoder prepares its first frame.
const HANDOFF_LIMIT: Duration = Duration::from_secs(3);
// Check that a still monitor is mounted without repainting on every route probe or heartbeat.
const MONITOR_VISIBILITY_CHECK: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub enum Source {
    Still {
        key: String,
        slide: Arc<Value>,
        transparent: bool,
    },
    MediaSlide {
        key: String,
        slide: Arc<Value>,
        media: Arc<Value>,
    },
    /// A stage layout over sample current and next slide text.
    StageLayout {
        key: String,
        slide: Arc<Value>,
    },
    /// A still that follows the live state; see [`Source::linked`].
    Linked {
        key: String,
        slide: Arc<Value>,
        /// Scene fields behind a slide, or `None` for a stage layout.
        background: Option<Arc<Value>>,
        snapshot: Arc<Value>,
    },
    Pattern {
        key: String,
        draft: Arc<Value>,
        label: String,
        animate: bool,
    },
    Mask {
        key: String,
        slide: Arc<Value>,
    },
    Output(String),
    Calibration(String),
    Cue {
        key: String,
        snapshot: Arc<Value>,
        item: Item,
        index: usize,
        edited_text: Option<String>,
        playlist_id: String,
        transparent: bool,
    },
}

impl Source {
    /// Lets a still that shows timers or live slides follow the output state, as the open editor canvas does.
    pub fn linked(self, snapshot: Option<&Arc<Value>>) -> Self {
        let Some(snapshot) = snapshot else {
            return self;
        };
        let (key, slide, background) = match &self {
            Self::StageLayout { key, slide } => (key, slide, None),
            Self::Still {
                key,
                slide,
                transparent: true,
            } => (
                key,
                slide,
                Some(Arc::new(serde_json::json!({"backgroundCss":"transparent"}))),
            ),
            // A camera still keeps its own path, which never takes a camera that is on air.
            Self::MediaSlide { key, slide, media } if !media["videoInputSlide"].is_object() => {
                (key, slide, Some(media.clone()))
            }
            _ => return self,
        };
        if !orbit_host::native_compositor::content_uses_live_state(slide) {
            return self;
        }
        Self::Linked {
            // The source keeps its snapshot alive, so no other snapshot can have this address meanwhile.
            key: format!("{key}:{:p}", Arc::as_ptr(snapshot)),
            slide: slide.clone(),
            background,
            snapshot: snapshot.clone(),
        }
    }

    pub fn output(id: &str, output: &super::scene::Output) -> Self {
        // Use the committed scene so switching calibration on or off also invalidates in-flight frames.
        if output
            .snapshot
            .as_ref()
            .is_some_and(|scene| scene["screenConfig"][id]["testPattern"].is_object())
        {
            Self::Calibration(id.to_owned())
        } else {
            Self::Output(id.to_owned())
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct CacheKey {
    source: String,
    width: u32,
    height: u32,
}

struct Cached {
    key: CacheKey,
    image: Arc<RenderImage>,
    visual: u64,
    bytes: usize,
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<Cached>,
    bytes: usize,
}

impl Cache {
    fn get(&mut self, key: &CacheKey) -> Option<(Arc<RenderImage>, u64)> {
        let index = self.entries.iter().position(|entry| &entry.key == key)?;
        let entry = self.entries.remove(index)?;
        let answer = (entry.image.clone(), entry.visual);
        self.entries.push_back(entry);
        Some(answer)
    }

    fn insert(&mut self, entry: Cached) {
        if entry.bytes > CACHE_BYTES {
            return;
        }
        if let Some(index) = self
            .entries
            .iter()
            .position(|cached| cached.key == entry.key)
        {
            self.bytes -= self
                .entries
                .remove(index)
                .expect("cache entry exists")
                .bytes;
        }
        while self.bytes + entry.bytes > CACHE_BYTES || self.entries.len() >= CACHE_ENTRIES {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= old.bytes;
        }
        self.bytes += entry.bytes;
        self.entries.push_back(entry);
    }
}

#[derive(Clone, Default)]
pub struct Frames {
    cache: Arc<Mutex<Cache>>,
    still_lane: Arc<futures::lock::Mutex<()>>,
    cue_lanes: Arc<[futures::lock::Mutex<()>; 2]>,
}

enum Delivery {
    Cancelled,
    Offline,
    Local(Rendered, Instant),
}

#[derive(Clone, Copy)]
struct Sampling {
    paint_delay: Duration,
    /// The local compositor takes over from the program monitor.
    handoff: bool,
}

struct Rendered {
    image: Option<Arc<RenderImage>>,
    visual: u64,
    dynamic: bool,
    /// A video or input in this frame has no picture yet.
    pending: bool,
}

pub struct Preview {
    host: Host,
    frames: Frames,
    pub frame: Entity<FrameView>,
    source: Option<Source>,
    source_size: Option<FrameSize>,
    size: Option<FrameSize>,
    generation: Arc<AtomicU64>,
    revision: u64,
    rendered_revision: Option<u64>,
    busy: bool,
    visual: Option<u64>,
    pub ready: bool,
    error: Option<String>,
    failures: usize,
    dynamic: bool,
    pub(super) monitor: Option<String>,
    /// When the monitor last delivered, until a local frame replaces its picture.
    monitored_at: Option<Instant>,
    monitor_stream: Option<Arc<Mutex<crate::output_process::client::MonitorStream>>>,
    scheduled: Option<gpui::Task<()>>,
    pub(super) canvas_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    pending_sample: Option<Instant>,
    paint_delay: Duration,
    _frame_subscription: Subscription,
}

impl Preview {
    pub fn new(host: Host, frames: Frames, cx: &mut Context<Self>) -> Self {
        Self::with_sampling(host, frames, false, cx)
    }

    pub fn search_thumbnail(host: Host, frames: Frames, cx: &mut Context<Self>) -> Self {
        Self::with_sampling(host, frames, true, cx)
    }

    fn with_sampling(
        host: Host,
        frames: Frames,
        supersample: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let owner = cx.weak_entity();
        let frame = cx.new(|cx| {
            FrameView::new(
                move |size, cx| {
                    // Render small glyphs at twice the device resolution. The atlas samples
                    // each 2x2 block at its centre when drawing the thumbnail.
                    let size = if supersample && size.width.max(size.height) <= 960 {
                        FrameSize {
                            width: size.width * 2,
                            height: size.height * 2,
                        }
                    } else {
                        size
                    };
                    let _ = owner.update(cx, |view: &mut Preview, cx| {
                        let resized = view.size != Some(size);
                        if resized {
                            view.generation.fetch_add(1, Ordering::Relaxed);
                            view.ready = false;
                            first_page::changed(Asset::Preview(cx.entity_id()), false, cx);
                        }
                        view.size = Some(size);
                        // Visibility can expire during a slow render. A painted still does not need
                        // another frame merely because its next paint arrives after that interval.
                        if resized || view.needs_frame() || view.dynamic || view.monitor.is_some() {
                            view.start_request(cx);
                        }
                    });
                },
                cx,
            )
        });
        let generation = Arc::new(AtomicU64::new(0));
        let subscription = cx.subscribe(&frame, |view, _, _: &Presented, cx| {
            if let Some(sample) = view.pending_sample.take() {
                // Smooth the render-to-paint interval. A stalled UI must never push the
                // preview more than one refresh ahead of the actual playback clock.
                let elapsed = sample.elapsed().min(FRAME_INTERVAL);
                view.paint_delay = (view.paint_delay * 7 + elapsed) / 8;
            }
            if !view.ready {
                view.ready = true;
                first_page::changed(Asset::Preview(cx.entity_id()), true, cx);
                cx.notify();
            }
        });
        let release = generation.clone();
        let startup_asset = Asset::Preview(cx.entity_id());
        cx.on_release(move |_, cx| {
            first_page::forget(startup_asset, cx);
            release.fetch_add(1, Ordering::Relaxed);
        })
        .detach();
        Self {
            host,
            frames,
            frame,
            source: None,
            source_size: None,
            size: None,
            generation,
            revision: 0,
            rendered_revision: None,
            busy: false,
            visual: None,
            ready: false,
            error: None,
            failures: 0,
            dynamic: false,
            monitor: None,
            monitored_at: None,
            monitor_stream: None,
            scheduled: None,
            canvas_bounds: Default::default(),
            pending_sample: None,
            paint_delay: Duration::ZERO,
            _frame_subscription: subscription,
        }
    }

    pub fn suspend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_source(None, None, self.revision, cx);
        self.frame
            .update(cx, |frame, cx| frame.release_after_present(window, cx));
    }

    pub fn show_checkerboard(&mut self, cx: &mut Context<Self>) {
        self.frame
            .update(cx, |frame, _| frame.show_checkerboard(true));
    }

    pub fn set_source(
        &mut self,
        mut source: Option<Source>,
        resolution: Option<FrameSize>,
        revision: u64,
        cx: &mut Context<Self>,
    ) {
        // Copyright settings change without a content revision, so they belong to the image key.
        if let Some(Source::Cue { key, snapshot, .. }) = &mut source {
            let mut digest = DefaultHasher::new();
            for field in [
                "ccliTemplate",
                "ccliDisplayEnabled",
                "ccliDisplayLocation",
                "ccliLicenseNumber",
            ] {
                snapshot.get(field).hash(&mut digest);
            }
            key.push_str(&format!(":{:x}", digest.finish()));
        }
        // The owner increments revision for content changes; unchanged views keep their image and request state.
        if self.source_size == resolution
            && ((self.revision == revision
                && source_id(self.source.as_ref()) == source_id(source.as_ref()))
                || same_cue_image(self.source.as_ref(), source.as_ref()))
        {
            return;
        }
        if matches!((&self.source, &source),
            (Some(Source::Output(current)), Some(Source::Output(next)))
            | (Some(Source::Calibration(current)), Some(Source::Calibration(next))) if current == next)
            && self.source_size == resolution
        {
            // A new scene on the same output can still present its in-flight frame.
            self.revision = revision;
            self.error = None;
            self.failures = 0;
            // A still preview may have stopped painting before this scene arrived.
            self.frame.update(cx, |_, cx| cx.notify());
            self.request(cx);
            return;
        }
        // Keep presenting the in-flight frame during a speed drag. The next tick reads the new phase.
        if self.dynamic
            && self.source_size == resolution
            && matches!((&self.source,&source),
            (Some(Source::Pattern{draft:old,animate:true,..}),Some(Source::Pattern{draft:new,animate:true,..}))
            if old["kind"]==new["kind"] && old["speed"]!=new["speed"])
        {
            self.source = source;
            self.request(cx);
            return;
        }
        if self.source.is_none() || source.is_none() {
            self.visual = None;
        }
        self.pending_sample = None;
        self.paint_delay = Duration::ZERO;
        self.source = source;
        self.source_size = resolution;
        self.revision = revision;
        self.rendered_revision = None;
        self.monitored_at = None;
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.ready = false;
        first_page::changed(Asset::Preview(cx.entity_id()), self.source.is_none(), cx);
        self.error = None;
        self.failures = 0;
        self.dynamic = false;
        self.frame.update(cx, |frame, cx| {
            frame.reset_presentation(cx);
            frame.set_source(resolution, cx);
            if self.source.is_none() {
                frame.clear(cx);
            }
        });
        self.request(cx);
        cx.notify();
    }

    fn needs_frame(&self) -> bool {
        self.failures < 3 && (!self.ready || self.rendered_revision != Some(self.revision))
    }

    fn request(&mut self, cx: &mut Context<Self>) {
        if self.frame.read(cx).is_visible() {
            self.start_request(cx);
        }
    }

    fn start_request(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.scheduled = None;
        let (Some(source), Some(size)) = (self.source.clone(), self.size) else {
            return;
        };
        let resolution = self.source_size;
        let version = self.generation.load(Ordering::Relaxed);
        let revision = self.revision;
        let cancellation = self.generation.clone();
        let (host, frames, previous) = (self.host.clone(), self.frames.clone(), self.visual);
        let monitor = self.monitor.clone().map(|id| {
            let stream = self
                .monitor_stream
                .get_or_insert_with(Default::default)
                .clone();
            (id, stream)
        });
        let monitored_screen = self.monitor.clone();
        let mut probe_only = monitor.is_some()
            && self.ready
            && !self.dynamic
            && !self.needs_frame()
            && self.error.is_none();
        let sampling = Sampling {
            paint_delay: self.paint_delay,
            handoff: self.monitored_at.is_some(),
        };
        let started = Instant::now();
        self.busy = true;
        // Transfer the next picture while GPUI paints. A delayed window consumes
        // only the newest frame, never a queue of frames at catch-up speed.
        let (mut wake, mut updates) = futures::channel::mpsc::channel(0);
        let latest = Arc::new(Mutex::new(None));
        let incoming = latest.clone();
        let executor = cx.background_executor().clone();
        let request = cx.background_spawn(async move {
            let _still_guard = match &source {
                Source::Cue { index, .. } => {
                    let available = frames.cue_lanes.iter().find_map(|lane| lane.try_lock());
                    Some(match available {
                        Some(lane) => lane,
                        None => {
                            frames.cue_lanes[index % frames.cue_lanes.len()]
                                .lock()
                                .await
                        }
                    })
                }
                Source::Still { .. }
                | Source::MediaSlide { .. }
                | Source::StageLayout { .. }
                | Source::Linked { .. }
                | Source::Mask { .. } => Some(frames.still_lane.lock().await),
                Source::Output(_) | Source::Calibration(_) | Source::Pattern { .. } => None,
            };
            if cancellation.load(Ordering::Relaxed) != version {
                return Ok(Delivery::Cancelled);
            }
            if let Some(((id, stream), link)) = monitor.as_ref().zip(
                host.try_state::<crate::output_process::OutputRoute>()
                    .and_then(|route| route.0.get()),
            ) {
                loop {
                    if cancellation.load(Ordering::Relaxed) != version || wake.is_closed() {
                        return Ok(Delivery::Cancelled);
                    }
                    let (link, stream, id) = (link.clone(), stream.clone(), id.clone());
                    let pixels = executor
                        .spawn(async move {
                            link.monitor_frame(
                                &mut stream.locked(),
                                &id,
                                version,
                                size.width,
                                size.height,
                            )
                        })
                        .await?;
                    let Some(pixels) = pixels else { break };
                    probe_only = false;
                    if pixels != [0] {
                        *incoming.locked() = Some(bgra_image(size, pixels)?);
                    }
                    if wake
                        .try_send(())
                        .is_err_and(|error| error.is_disconnected())
                    {
                        return Ok(Delivery::Cancelled);
                    }
                }
            }
            if probe_only {
                return Ok(Delivery::Offline);
            }
            let sampled = Instant::now();
            render(
                &host, &frames, &source, size, resolution, previous, sampling,
            )
            .map(|frame| Delivery::Local(frame, sampled))
        });
        cx.spawn(async move |owner, cx| {
            while updates.next().await.is_some() {
                let keep = owner.update(cx, |view, cx| {
                    if view.generation.load(Ordering::Relaxed) != version
                        || view.monitor != monitored_screen
                        || !view.frame.read(cx).painted_within(MONITOR_HIDDEN_AFTER)
                    {
                        return false;
                    }
                    view.pending_sample = None;
                    view.dynamic = true;
                    view.monitored_at = Some(Instant::now());
                    view.failures = 0;
                    view.visual = None;
                    if view.error.take().is_some() {
                        cx.notify();
                    }
                    if let Some(image) = latest.locked().take() {
                        view.rendered_revision = Some(view.revision);
                        view.frame
                            .update(cx, |frame, cx| frame.set_image(image, cx));
                    } else if !view.frame.read(cx).painted_within(MONITOR_VISIBILITY_CHECK) {
                        view.frame.update(cx, |_, cx| cx.notify());
                    }
                    true
                });
                if !matches!(keep, Ok(true)) {
                    updates.close();
                    break;
                }
            }
            let rendered = request.await;
            let _ = owner.update(cx, |view, cx| {
                view.busy = false;
                if view.generation.load(Ordering::Relaxed) != version {
                    view.request(cx);
                    return;
                }
                let changed = view.revision != revision;
                match rendered {
                    Ok(Delivery::Local(_, _)) if changed && monitored_screen.is_some() => {}
                    Ok(Delivery::Local(rendered, _))
                        if rendered.pending
                            && view
                                .monitored_at
                                .is_some_and(|at| at.elapsed() < HANDOFF_LIMIT) =>
                    {
                        if !changed {
                            view.schedule(started + FRAME_INTERVAL, version, revision, cx);
                        }
                    }
                    Ok(Delivery::Local(rendered, sampled)) => {
                        // Moving content is sampled faster than it changes. Repainting the window
                        // for a picture that is already on screen only costs time.
                        let repaint = rendered.image.is_some() || !view.ready || !rendered.dynamic;
                        let notify = view.error.is_some() || view.visual.is_none();
                        view.pending_sample = (repaint
                            && rendered.dynamic
                            && !changed
                            && matches!(view.source, Some(Source::Output(_))))
                        .then_some(sampled);
                        view.monitored_at = None;
                        view.rendered_revision = Some(revision);
                        view.visual = Some(rendered.visual);
                        view.dynamic = rendered.dynamic;
                        view.failures = 0;
                        if let Some(image) = rendered.image {
                            view.frame
                                .update(cx, |frame, cx| frame.set_image(image, cx));
                        } else if repaint {
                            view.frame
                                .update(cx, |frame, cx| frame.present_current_image(cx));
                        }
                        view.error = None;
                        if notify {
                            cx.notify();
                        }
                        if rendered.dynamic && !changed {
                            let interval = match view.source {
                                Some(Source::Linked { .. }) => LINKED_INTERVAL,
                                _ => FRAME_INTERVAL,
                            };
                            view.schedule(started + interval, version, revision, cx);
                        }
                    }
                    Ok(Delivery::Offline) => {}
                    Ok(Delivery::Cancelled) => {
                        view.monitor_stream = None;
                        view.frame.update(cx, |_, cx| cx.notify());
                        if !changed {
                            view.request(cx);
                        }
                    }
                    Err(_) if changed => {}
                    Err(error) => {
                        view.failures += 1;
                        view.error = Some(error);
                        if view.failures >= 3 {
                            first_page::changed(Asset::Preview(cx.entity_id()), true, cx);
                        }
                        if view.dynamic || view.needs_frame() {
                            view.schedule(
                                Instant::now()
                                    + if view.dynamic {
                                        FRAME_INTERVAL
                                    } else {
                                        Duration::from_millis(100)
                                    },
                                version,
                                revision,
                                cx,
                            );
                        }
                        cx.notify();
                    }
                }
                if changed {
                    view.request(cx);
                } else if view.monitor.is_some()
                    && !view.dynamic
                    && view.error.is_none()
                    && view
                        .host
                        .try_state::<crate::output_process::OutputRoute>()
                        .is_some()
                {
                    // A display window can open while the local scene is still. Poll only
                    // for the handoff, without repeatedly composing that scene.
                    view.schedule(started + Duration::from_millis(150), version, revision, cx);
                }
            });
        })
        .detach();
    }

    fn schedule(&mut self, deadline: Instant, version: u64, revision: u64, cx: &mut Context<Self>) {
        self.scheduled = Some(cx.spawn(async move |owner, cx| {
            if deadline.saturating_duration_since(Instant::now()) > FRAME_INTERVAL {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now()))
                    .await;
            }
            // Short waits limit timer rounding on Windows.
            while Instant::now() < deadline {
                cx.background_executor()
                    .timer(
                        Duration::from_millis(4)
                            .min(deadline.saturating_duration_since(Instant::now())),
                    )
                    .await;
            }
            let _ = owner.update(cx, |view, cx| {
                if view.generation.load(Ordering::Relaxed) == version && view.revision == revision {
                    // A visible frame repaints on delivery. Invalidating it now can present the old
                    // bitmap again while the next video frame is being composed.
                    let frame = view.frame.read(cx);
                    let probing = view.monitor.is_some() && !view.dynamic && view.error.is_none();
                    if frame.is_visible()
                        || (probing && frame.painted_within(MONITOR_VISIBILITY_CHECK))
                    {
                        view.start_request(cx);
                    } else {
                        view.frame.update(cx, |_, cx| cx.notify());
                    }
                }
            });
        }));
    }
}

// Global collection revisions can change while this cue and its rendering inputs stay the same.
fn same_cue_image(current: Option<&Source>, next: Option<&Source>) -> bool {
    let (
        Some(Source::Cue {
            snapshot,
            item,
            index,
            edited_text,
            playlist_id,
            transparent,
            ..
        }),
        Some(Source::Cue {
            snapshot: next_snapshot,
            item: next_item,
            index: next_index,
            edited_text: next_text,
            playlist_id: next_playlist,
            transparent: next_transparent,
            ..
        }),
    ) = (current, next)
    else {
        return false;
    };
    index == next_index
        && playlist_id == next_playlist
        && transparent == next_transparent
        && edited_text == next_text
        && item.id == next_item.id
        && item.value == next_item.value
        && (Arc::ptr_eq(snapshot, next_snapshot)
            || (snapshot["playbackWorkspacePath"] == next_snapshot["playbackWorkspacePath"]
                && Host::CUE_PREVIEW_SCENE_FIELDS
                    .iter()
                    .all(|&key| snapshot.get(key) == next_snapshot.get(key))))
}

fn source_id(source: Option<&Source>) -> Option<(u8, &str)> {
    match source? {
        Source::Output(id) => Some((0, id)),
        Source::Calibration(id) => Some((1, id)),
        Source::Pattern { key, .. } => Some((7, key)),
        Source::Cue { key, .. } => Some((2, key)),
        Source::Still { key, .. } => Some((3, key)),
        Source::StageLayout { key, .. } => Some((4, key)),
        Source::Mask { key, .. } => Some((5, key)),
        Source::MediaSlide { key, .. } => Some((6, key)),
        Source::Linked { key, .. } => Some((8, key)),
    }
}

fn render(
    host: &Host,
    frames: &Frames,
    source: &Source,
    viewport: FrameSize,
    resolution: Option<FrameSize>,
    previous: Option<u64>,
    sampling: Sampling,
) -> Result<Rendered, String> {
    // Keep glyph layout and rasterization at the same resolution as the live monitor.
    let size = match source {
        Source::Pattern { .. } | Source::Calibration(_) | Source::Output(_) => {
            resolution.ok_or("Missing output resolution.")?
        }
        _ => viewport,
    };
    let cache_key = match source {
        Source::MediaSlide { media, .. } if media["videoInputSlide"].is_object() => None,
        Source::Cue { item, index, .. }
            if item.value["slides"][*index]["actions"]
                .as_array()
                .is_some_and(|actions| {
                    actions
                        .iter()
                        .any(|action| action["type"] == "video-input" && action["enabled"] != false)
                }) =>
        {
            None
        }
        Source::Cue { key, .. }
        | Source::MediaSlide { key, .. }
        | Source::Still { key, .. }
        | Source::StageLayout { key, .. }
        | Source::Mask { key, .. } => Some(CacheKey {
            source: key.clone(),
            width: size.width,
            height: size.height,
        }),
        _ => None,
    };
    if let Some(key) = &cache_key {
        if let Some((image, visual)) = frames
            .cache
            .lock()
            .map_err(|_| "The thumbnail cache is unavailable.")?
            .get(key)
        {
            return Ok(Rendered {
                image: (previous != Some(visual)).then_some(image),
                visual,
                dynamic: false,
                pending: false,
            });
        }
    }
    let mut pending = false;
    let frame: NativeFrame = match source {
        Source::MediaSlide { slide, media, .. } => {
            orbit_host::native_compositor::render_slide_still_over(
                slide,
                media,
                size.width as usize,
                size.height as usize,
            )?
        }
        Source::Still {
            slide,
            transparent: true,
            ..
        } => orbit_host::native_compositor::render_slide_still_over(
            slide,
            &serde_json::json!({"backgroundCss":"transparent"}),
            size.width as usize,
            size.height as usize,
        )?,
        Source::Still {
            slide,
            transparent: false,
            ..
        } => orbit_host::native_compositor::render_slide_still(
            slide,
            size.width as usize,
            size.height as usize,
        )?,
        Source::StageLayout { slide, .. } => {
            orbit_host::native_compositor::render_stage_layout_still(
                slide,
                size.width as usize,
                size.height as usize,
            )?
        }
        Source::Linked {
            slide,
            background,
            snapshot,
            ..
        } => orbit_host::native_compositor::render_linked_still(
            slide,
            background.as_deref(),
            snapshot,
            size.width as usize,
            size.height as usize,
        )?,
        Source::Pattern {
            draft,
            label,
            animate,
            ..
        } => orbit_host::native_compositor::render_pattern_preview(
            draft,
            label,
            size.width as usize,
            size.height as usize,
            *animate,
        )?,
        Source::Mask { slide, .. } => orbit_host::native_compositor::render_mask_still(
            slide,
            size.width as usize,
            size.height as usize,
        )?,
        Source::Output(id) | Source::Calibration(id) => {
            let (frame, waiting) = host.render_output_bgra_frame(
                id,
                size.width,
                size.height,
                sampling.paint_delay,
                sampling.handoff,
            )?;
            pending = waiting;
            Arc::try_unwrap(frame).unwrap_or_else(|frame| (*frame).clone())
        }
        Source::Cue {
            snapshot,
            item,
            index,
            edited_text,
            playlist_id,
            transparent,
            ..
        } => {
            let slide = item.value["slides"]
                .as_array()
                .and_then(|slides| slides.get(*index))
                .ok_or("The cue thumbnail slide is no longer present.")?;
            let edited_slide = edited_text
                .as_deref()
                .map(|text| orbit_host::authoring::with_raw_content(slide, text))
                .transpose()?;
            host.render_cue_still_with_background(
                snapshot,
                &item.value,
                edited_slide.as_ref().unwrap_or(slide),
                playlist_id,
                (size.width, size.height),
                transparent.then_some("transparent"),
            )?
        }
    };
    let (frame, size) = if size != viewport {
        (
            frame.preview_thumbnail(viewport.width, viewport.height)?,
            viewport,
        )
    } else {
        (frame, size)
    };
    let mut hasher = DefaultHasher::new();
    frame.width.hash(&mut hasher);
    frame.height.hash(&mut hasher);
    frame.pixels.hash(&mut hasher);
    let visual = hasher.finish();
    let dynamic =
        frame.dynamic_media && cache_key.is_none() && !matches!(source, Source::Cue { .. });
    let bytes = frame.pixels.len();
    let image = if previous == Some(visual) {
        None
    } else {
        Some(bgra_image(size, frame.pixels)?)
    };
    if let (Some(key), Some(image)) = (cache_key, image.as_ref()) {
        frames
            .cache
            .lock()
            .map_err(|_| "The thumbnail cache is unavailable.")?
            .insert(Cached {
                key,
                image: image.clone(),
                visual,
                bytes,
            });
    }
    Ok(Rendered {
        image,
        visual,
        dynamic,
        pending,
    })
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let program = matches!(
            self.source,
            None | Some(Source::Output(_) | Source::Calibration(_))
        );
        let transparent = matches!(
            self.source,
            Some(
                Source::Mask { .. }
                    | Source::StageLayout { .. }
                    | Source::Linked { .. }
                    | Source::Still {
                        transparent: true,
                        ..
                    }
                    | Source::Cue {
                        transparent: true,
                        ..
                    }
            )
        );
        let screen_size = self.source_size;
        let canvas_bounds = self.canvas_bounds.clone();
        let asset = Asset::Preview(cx.entity_id());
        let ready = self.source.is_none() || self.ready || self.failures >= 3;
        div()
            .when(program && self.ready, |element| {
                element.debug_selector(|| "program-preview-ready".into())
            })
            .relative()
            .size_full()
            .when(!transparent, |element| {
                element.bg(if program {
                    theme.colors.canvas_bg
                } else {
                    theme.colors.preview_matte_bg
                })
            })
            .when(program, |element| {
                element.child(
                    gpui::canvas(
                        move |mut bounds, _, _| {
                            let source = screen_size?;
                            let scale = (f32::from(bounds.size.width) / source.width as f32)
                                .min(f32::from(bounds.size.height) / source.height as f32);
                            let size = gpui::size(
                                gpui::px(source.width as f32 * scale),
                                gpui::px(source.height as f32 * scale),
                            );
                            bounds.origin += ((bounds.size - size) / 2.).into();
                            bounds.size = size;
                            canvas_bounds.set(bounds);
                            Some(bounds)
                        },
                        |_, bounds, window, _| {
                            if let Some(bounds) = bounds {
                                window.paint_quad(gpui::fill(
                                    bounds,
                                    orbit_ui::theme::PROGRAM_PREVIEW_BG,
                                ));
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .child(div().absolute().size_full().child(self.frame.clone()))
            .when(cx.has_global::<first_page::FirstPage>(), |element| {
                element.child(
                    gpui::canvas(
                        move |bounds, window, cx| {
                            if !bounds.intersect(&window.content_mask().bounds).is_empty() {
                                first_page::visible(asset.clone(), ready, window, cx);
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .when(
                self.error.is_some() && !self.ready && self.failures >= 3,
                |element| {
                    element.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .bg(theme.colors.panel_bg)
                            .child(EmptyState::new(
                                self.error.clone().expect("preview error exists"),
                            )),
                    )
                },
            )
            .when(
                !program
                    && !transparent
                    && !matches!(
                        self.source,
                        Some(Source::Cue { .. } | Source::StageLayout { .. } | Source::Linked { .. } | Source::Pattern { .. })
                    )
                    && self.visual.is_none()
                    && !matches!(&self.source, Some(Source::Still { key, .. } | Source::MediaSlide { key, .. }) if key.starts_with("editor-thumb:") || key.starts_with("video-action:"))
                    && !self.ready
                    && self.failures < 3,
                |element| {
                    element.child(
                        div()
                            .debug_selector(|| "preview-placeholder".into())
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(EmptyState::new(
                                cx.global::<Translator>().t("search.preview.empty"),
                            )),
                    )
                },
            )
    }
}
