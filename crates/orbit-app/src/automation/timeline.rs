//! Timeline authoring and controller transport. Native scheduling and soundtrack decoding stay in the host.
use super::{form::Form, runner::Facts};
use crate::services::{choices, entries};
use crate::state::runtime::{Kind as Collection, Persist, Runtime};
use gpui::{
    div, prelude::*, px, App, Context, DragMoveEvent, Entity, FocusHandle, MouseButton, Pixels,
    Point, ScrollHandle, Window,
};
use orbit_ui::{
    controls::{range_state, SliderState},
    ActiveTheme,
};
use serde_json::{json, Value};
mod view;

const MAX_PIXELS_PER_SECOND: f64 = 200.;
/// Positions are `f32` pixels, which stay exact up to this width.
const MAX_TRACK_WIDTH: f64 = 1_000_000.;
/// The time between cues that are dropped together.
const DROP_SPACING_SECONDS: f64 = 5.;

/// Pixels per second at a zoom of `0..=1`, where 0 fits the whole timeline in the viewport.
fn scale_at(zoom: f64, viewport: f64, duration: f64) -> f64 {
    let fit = viewport / duration;
    let max = MAX_PIXELS_PER_SECOND
        .max(fit * 8.)
        .min(MAX_TRACK_WIDTH / duration)
        .max(fit);
    fit * (max / fit).powf(zoom)
}
pub fn position(transport: &Value, now: f64) -> f64 {
    transport["positionSeconds"].as_f64().unwrap_or(0.)
        + transport["startedAtMs"].as_f64().map_or(0., |at| {
            (now - at).max(0.) / 1000. * transport["playbackRate"].as_f64().unwrap_or(1.)
        })
}
fn playhead(transport: &Value, timeline: &Value, now: f64) -> f64 {
    let seconds = position(transport, now);
    if transport["mode"] == "recording" {
        return seconds;
    }
    let Some(duration) = timeline["durationSeconds"].as_f64().filter(|d| *d > 0.) else {
        return seconds;
    };
    if timeline["loop"] == true {
        seconds.rem_euclid(duration)
    } else {
        seconds.clamp(0., duration)
    }
}
pub fn validate(facts: &Facts, item: &Value, timeline: &Value) -> Result<(), String> {
    let invalid = || "automation.timeline.invalid".to_string();
    let duration = timeline["durationSeconds"]
        .as_f64()
        .filter(|d| *d > 0. && *d <= 86400.)
        .ok_or_else(invalid)?;
    if !timeline["loop"].is_boolean() {
        return Err(invalid());
    }
    if timeline
        .get("timecodeEnabled")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(invalid());
    }
    let offset = timeline.get("timecodeOffsetSeconds");
    if (timeline["timecodeEnabled"] == true && offset.is_none())
        || offset.is_some_and(|v| v.as_f64().is_none_or(|v| !(0. ..86400.).contains(&v)))
    {
        return Err(invalid());
    }
    if let Some(id) = timeline.get("soundtrackMediaId") {
        if !entries(&facts.workspace["media"])
            .iter()
            .any(|m| m["id"] == *id && m["type"] == "audio")
        {
            return Err(invalid());
        }
    }
    let cues = timeline["cues"]
        .as_array()
        .filter(|c| c.len() <= 4096)
        .ok_or_else(invalid)?;
    let resolved = orbit_host::Host::presentation_cues(
        item,
        crate::cues::model::selected_arrangement_id(item),
        None,
    )?;
    let mut ids = std::collections::HashSet::new();
    for cue in cues {
        let id = cue["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)?;
        if !ids.insert(id)
            || cue["timeSeconds"]
                .as_f64()
                .is_none_or(|t| t < 0. || t >= duration)
        {
            return Err(invalid());
        }
        if cue
            .get("cueInstanceId")
            .is_some_and(|v| v.as_str().is_none_or(str::is_empty))
        {
            return Err(invalid());
        }
        if cue["action"].is_object() {
            if super::validate::action_error(&cue["action"], facts, "").is_some() {
                return Err(invalid());
            }
        } else {
            let cue_id = cue["cueId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(invalid)?;
            if !resolved.iter().any(|s| {
                (s["id"] == cue_id || s["sourceCueId"] == cue_id)
                    && (cue.get("cueInstanceId").is_none()
                        || s["arrangementInstanceId"] == cue["cueInstanceId"])
            }) {
                return Err(invalid());
            }
        }
    }
    Ok(())
}
pub fn transport_patch(
    item: &Value,
    timeline: &Value,
    seconds: f64,
    playing: bool,
    at: f64,
    rate: f64,
    generation: &str,
) -> Result<Value, String> {
    let duration = timeline["durationSeconds"]
        .as_f64()
        .ok_or("automation.timeline.invalid")?;
    if !seconds.is_finite()
        || seconds < 0.
        || seconds > duration
        || !rate.is_finite()
        || rate == 0.
        || rate.abs() > 16.
    {
        return Err("automation.timeline.invalid".into());
    }
    let cues = orbit_host::Host::presentation_cues(
        item,
        crate::cues::model::selected_arrangement_id(item),
        None,
    )?;
    let target = entries(&timeline["cues"])
        .into_iter()
        .filter(|c| {
            c["cueId"].is_string() && c["timeSeconds"].as_f64().is_some_and(|t| t <= seconds)
        })
        .max_by(|a, b| {
            a["timeSeconds"]
                .as_f64()
                .partial_cmp(&b["timeSeconds"].as_f64())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    let slide = target
        .and_then(|target| {
            cues.iter().find(|s| {
                s["disabled"] != true
                    && (s["id"] == target["cueId"] || s["sourceCueId"] == target["cueId"])
                    && (target.get("cueInstanceId").is_none()
                        || s["arrangementInstanceId"] == target["cueInstanceId"])
            })
        })
        .or_else(|| cues.iter().find(|s| s["disabled"] != true))
        .ok_or("automation.timeline.invalid")?;
    let mut live_item = item.clone();
    live_item["timeline"] = timeline.clone();
    Ok(
        json!({"liveItemId":item["id"],"liveSlideId":slide["id"],"liveCueInstanceId":slide["arrangementInstanceId"],"livePlaylistId":null,"livePlaylistEntryId":null,
        "liveItem":live_item,"liveSlide":slide,"timelineStartedAtMs":at as i64,"liveBuildStep":0,"liveBuildStepStartedAtMsByStep":{"0":at as i64},
        "timelineTransport":{"mode":"playback","itemId":item["id"],"generation":generation,"positionSeconds":seconds,"playbackRate":rate,"startedAtMs":if playing{json!(at as i64)}else{Value::Null}}}),
    )
}
pub fn apply(runtime: &Runtime, mut patch: Value, cx: &mut App) {
    let live = &runtime.output.read(cx).live;
    if patch["liveSlide"].is_object()
        && ["liveItemId", "liveSlideId", "liveCueInstanceId"]
            .iter()
            .any(|key| live[*key] != patch[*key])
    {
        let media = orbit_host::slide_media_patch(
            &runtime.content.read(cx).workspace["media"],
            &live["backgroundSelectionId"],
            &patch["liveSlide"],
        );
        if let (Some(patch), Some(Value::Object(media))) = (patch.as_object_mut(), media) {
            patch.extend(media);
        }
    }
    if let Some(fields) = patch.as_object() {
        runtime.output.update(cx, |output, cx| {
            output.edit_live(|live| {
                if let Some(live) = live.as_object_mut() {
                    live.extend(fields.clone());
                }
            });
            cx.notify();
        });
    }
    let takes_slide = patch["liveSlide"].is_object();
    crate::cues::actions::edit_native(runtime, cx, move |live| {
        live.as_object_mut()
            .ok_or("Live state must be an object.")?
            .extend(
                patch
                    .as_object()
                    .ok_or("Timeline patch must be an object.")?
                    .clone(),
            );
        Ok(())
    });
    if takes_slide {
        crate::cues::actions::share_live_slide(runtime, cx);
    }
}
struct Recorder(gpui::WeakEntity<Timeline>);
impl gpui::Global for Recorder {}
pub fn record_operator(runtime: &Runtime, actions: &[Value], cx: &mut App) {
    let Some(recorder) = cx.try_global::<Recorder>().map(|r| r.0.clone()) else {
        return;
    };
    let facts = super::facts(runtime, cx);
    let actions = actions
        .iter()
        .filter(|a| a["enabled"] != false && super::validate::action_error(a, &facts, "").is_none())
        .cloned()
        .collect::<Vec<_>>();
    let _=recorder.update(cx,|this,cx| {
        let live=this.runtime.output.read(cx).live.clone();let transport=&live["timelineTransport"];
        if this.retired || transport["mode"]!="recording" || transport["generation"]!=this.generation || transport["startedAtMs"].is_null(){return;}
        let seconds=position(transport,super::announcements::now_ms());
        for action in actions {if let Some(cues)=this.form.draft["timeline"]["cues"].as_array_mut(){cues.push(json!({"id":uuid::Uuid::new_v4().to_string(),"title":action["title"].as_str().unwrap_or(action["type"].as_str().unwrap_or("")),"timeSeconds":rounded_time(seconds),"action":action}));}}
        let duration=this.form.draft["timeline"]["durationSeconds"].as_f64().unwrap_or(0.);
        this.form.set("timeline.durationSeconds",json!(duration.max(seconds+0.001)));this.form.refresh();cx.notify();
    });
}
fn rounded_time(seconds: f64) -> f64 {
    (seconds * 1000.).round() / 1000.
}
pub fn suppress_operator(active: bool, cx: &mut App) {
    let Some(recorder) = cx.try_global::<Recorder>().map(|r| r.0.clone()) else {
        return;
    };
    let _ = recorder.update(cx, |this, _| {
        if active {
            this.suppress += 1;
        } else {
            this.suppress = this.suppress.saturating_sub(1);
        }
    });
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub item: String,
    pub playlist: String,
    pub entry: String,
}

impl From<&crate::cues::model::Document> for Target {
    fn from(document: &crate::cues::model::Document) -> Self {
        Self {
            item: document.item.id.clone(),
            playlist: document.playlist.clone(),
            entry: document.entry.clone(),
        }
    }
}

enum Drag {
    Cue {
        index: usize,
        /// Seconds between the start of the cue and the pointer.
        grab: f64,
        origin: Pixels,
        moved: bool,
    },
    Playhead,
}

/// Where a dragged item lands.
struct Drop {
    seconds: f64,
    /// Slides are dragged by the cue grid, outside the drag support of GPUI.
    slides: bool,
}

struct Menu {
    position: Point<Pixels>,
    seconds: f64,
    cue: Option<usize>,
}

enum AfterSave {
    Control(&'static str),
    Close(Option<Target>),
}

type OnClose = std::rc::Rc<dyn Fn(Option<Target>, &mut App)>;

pub struct Timeline {
    runtime: Runtime,
    pub(crate) target: Target,
    item: Value,
    path: String,
    form: Form,
    zoom: Entity<SliderState>,
    close: OnClose,
    status: String,
    generation: String,
    retired: bool,
    last_cue: String,
    suppress: usize,
    scroll: ScrollHandle,
    focus: FocusHandle,
    /// Pixels per second and scroll offset of the last render.
    scale: f64,
    scrolled: Pixels,
    playhead_visible: bool,
    /// The window position that keeps its time during the next zoom.
    zoom_anchor: Option<Pixels>,
    drag: Option<Drag>,
    drop_at: Option<Drop>,
    menu: Option<Menu>,
    fit_soundtrack: bool,
    waveform: Value,
    waveform_key: String,
    saving: bool,
    settings_open: bool,
    selected: Option<usize>,
    /// Whether the fields of the selected cue are shown.
    fields_open: bool,
}
fn default_timeline() -> Value {
    json!({"durationSeconds":60,"loop":false,"cues":[]})
}
fn form(this: &mut Timeline) -> &mut Form {
    &mut this.form
}
impl Timeline {
    pub fn new(
        runtime: Runtime,
        target: Target,
        close: impl Fn(Option<Target>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.set_global(Recorder(cx.weak_entity()));
        let mut item = runtime
            .content
            .read(cx)
            .items
            .get(&target.item)
            .map(|i| (*i.value).clone())
            .unwrap_or(Value::Null);
        let path = runtime.content.read(cx).workspace_path.clone();
        let timeline = if item["timeline"].is_object() {
            item["timeline"].clone()
        } else {
            default_timeline()
        };
        item["timeline"] = timeline.clone();
        let mut form = Form::default();
        form.reset(json!({"timeline":timeline,"position":0}));
        let zoom = range_state(0., 1., 0.001, 0., cx);
        cx.observe(&zoom, |_, _, cx| cx.notify()).detach();
        cx.observe(&runtime.output, |this, _, cx| {
            this.record_cue(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&runtime.content, |this, _, cx| {
            if this.runtime.content.read(cx).workspace_path != this.path
                || !this
                    .runtime
                    .content
                    .read(cx)
                    .items
                    .contains(this.item["id"].as_str().unwrap_or(""))
            {
                this.retired = true;
            } else {
                this.refresh_item(cx);
            }
            cx.notify();
        })
        .detach();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(50))
                .await;
            let tick = this.update(cx, |this, cx| {
                let transport = &this.runtime.output.read(cx).live["timelineTransport"];
                if transport["itemId"] == this.item["id"] && transport["startedAtMs"].is_number() {
                    cx.notify();
                }
            });
            if tick.is_err() {
                break;
            }
        })
        .detach();
        Self {
            runtime,
            target,
            item,
            path,
            form,
            zoom,
            close: std::rc::Rc::new(close),
            status: String::new(),
            generation: String::new(),
            retired: false,
            last_cue: String::new(),
            suppress: 0,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            scale: 0.,
            scrolled: px(0.),
            playhead_visible: false,
            zoom_anchor: None,
            drag: None,
            drop_at: None,
            menu: None,
            fit_soundtrack: false,
            waveform: Value::Null,
            waveform_key: String::new(),
            saving: false,
            settings_open: false,
            selected: None,
            fields_open: false,
        }
    }
    pub(crate) fn close(&mut self, next: Option<Target>, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let transport = &self.runtime.output.read(cx).live["timelineTransport"];
        if transport["generation"] == self.generation && transport["mode"] == "recording" {
            self.stop(cx);
        }
        if !self.retired && self.form.draft["timeline"] != self.item["timeline"] {
            self.save(Some(AfterSave::Close(next)), cx);
            return;
        }
        (self.close.clone())(next, cx);
    }

    /// Takes over edits of the presentation made elsewhere, so new slides can be placed and played.
    fn refresh_item(&mut self, cx: &mut Context<Self>) {
        let mut next = match self.runtime.content.read(cx).items.get(&self.target.item) {
            Some(item) => (*item.value).clone(),
            None => return,
        };
        if !next["timeline"].is_object() {
            next["timeline"] = default_timeline();
        }
        if next == self.item {
            return;
        }
        if self.form.draft["timeline"] == self.item["timeline"]
            && next["timeline"] != self.item["timeline"]
        {
            self.form.set("timeline", next["timeline"].clone());
            self.form.refresh();
            self.selected = None;
            self.drag = None;
            self.menu = None;
        }
        self.item = next;
    }

    fn recording(&self, cx: &App) -> bool {
        let transport = &self.runtime.output.read(cx).live["timelineTransport"];
        transport["itemId"] == self.item["id"] && transport["mode"] == "recording"
    }

    fn editable(&self, cx: &App) -> bool {
        !self.saving && !self.retired && !self.recording(cx)
    }

    fn duration(&self) -> f64 {
        self.form.draft["timeline"]["durationSeconds"]
            .as_f64()
            .filter(|seconds| *seconds > 0. && *seconds <= 86400.)
            .unwrap_or(60.)
    }

    fn time_at(&self, x: Pixels) -> f64 {
        let left = self.scroll.bounds().left() + self.scroll.offset().x;
        rounded_time((f64::from(f32::from(x - left)) / self.scale).clamp(0., self.duration()))
    }

    /// Scrolls when a drag reaches the left or right edge.
    fn scroll_at_edge(&mut self, x: Pixels, cx: &App) {
        let (bounds, edge) = (self.scroll.bounds(), cx.theme().metrics.control_height);
        let past = (x - bounds.right() + edge).max(px(0.)) - (bounds.left() + edge - x).max(px(0.));
        let mut offset = self.scroll.offset();
        let end = bounds.size.width - px((self.duration() * self.scale) as f32);
        offset.x = (offset.x - past.clamp(-edge, edge)).clamp(end.min(px(0.)), px(0.));
        self.scroll.set_offset(offset);
    }

    /// Places new cues from `seconds` on and extends the timeline when they do not fit.
    fn add_cues(&mut self, seconds: f64, added: Vec<Value>, cx: &mut Context<Self>) {
        if !self.editable(cx) || added.is_empty() {
            return;
        }
        let duration = self.duration();
        let Some(cues) = self.form.draft["timeline"]["cues"].as_array_mut() else {
            return;
        };
        self.selected = Some(cues.len());
        let mut last = seconds;
        for (index, mut cue) in added.into_iter().enumerate() {
            last = rounded_time(seconds + index as f64 * DROP_SPACING_SECONDS);
            cue["id"] = json!(uuid::Uuid::new_v4().to_string());
            cue["title"] = json!("");
            cue["timeSeconds"] = json!(last);
            cues.push(cue);
        }
        if last >= duration {
            self.form.set(
                "timeline.durationSeconds",
                json!(last + DROP_SPACING_SECONDS),
            );
        }
        self.form.refresh();
        cx.notify();
    }

    fn remove_cue(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        if let Some(cues) = self.form.draft["timeline"]["cues"]
            .as_array_mut()
            .filter(|cues| index < cues.len())
        {
            cues.remove(index);
        }
        self.selected = None;
        self.drag = None;
        self.form.refresh();
        cx.notify();
    }

    fn drop_media(&mut self, drag: &crate::media::AssetDrag, x: Pixels, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        let content = self.runtime.content.read(cx);
        let Some(asset) = super::media_drop::asset(drag, &self.path, &content.workspace, true)
        else {
            return;
        };
        if asset["type"] == "audio" {
            self.form.set("timeline.soundtrackMediaId", json!(drag.id));
            self.fit_soundtrack = true;
            self.waveform_key.clear();
            self.form.refresh();
            cx.notify();
            return;
        }
        let mut action = super::action_palette::Choice::Action("media").draft();
        action["targetId"] = json!(drag.id);
        if let Some(settings) = &drag.video_settings {
            action["details"] = settings.clone();
        }
        self.add_cues(self.time_at(x), vec![json!({"action": action})], cx);
    }

    fn drag_over<T: 'static>(&mut self, event: &DragMoveEvent<T>, cx: &mut Context<Self>) {
        let x = event.event.position.x;
        if event.bounds.contains(&event.event.position) && self.editable(cx) {
            self.scroll_at_edge(x, cx);
            self.drop_at = Some(Drop {
                seconds: self.time_at(x),
                slides: false,
            });
            cx.notify();
        } else if self.drop_at.take().is_some() {
            cx.notify();
        }
    }

    /// Follows slides dragged from the cue grid. True while they are over the tracks.
    pub(crate) fn drag_slides(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let over = self.scroll.bounds().contains(&position) && self.editable(cx);
        if over {
            self.scroll_at_edge(position.x, cx);
        }
        self.drop_at = over.then(|| Drop {
            seconds: self.time_at(position.x),
            slides: true,
        });
        cx.notify();
        over
    }

    pub(crate) fn end_slide_drag(&mut self, cx: &mut Context<Self>) {
        self.drop_at = None;
        cx.notify();
    }

    /// True when the slides landed on the tracks.
    pub(crate) fn drop_slides(
        &mut self,
        position: Point<Pixels>,
        ids: &[Value],
        cx: &mut Context<Self>,
    ) -> bool {
        self.end_slide_drag(cx);
        let over = self.scroll.bounds().contains(&position);
        if over {
            let cues = ids.iter().map(|id| json!({"cueId": id})).collect();
            self.add_cues(self.time_at(position.x), cues, cx);
        }
        over
    }

    fn drag_move(&mut self, x: Pixels, cx: &mut Context<Self>) {
        if self.drag.is_none() {
            return;
        }
        if !self.editable(cx) {
            self.drag = None;
            cx.notify();
            return;
        }
        if let Some(Drag::Cue { origin, moved, .. }) = &mut self.drag {
            if !*moved && (x - *origin).abs() < cx.theme().metrics.space_2xs {
                return;
            }
            *moved = true;
        }
        self.scroll_at_edge(x, cx);
        let seconds = self.time_at(x);
        match self.drag {
            Some(Drag::Cue { index, grab, .. }) => {
                let end = (self.duration() - 0.001).max(0.);
                self.form.set(
                    &format!("timeline.cues.{index}.timeSeconds"),
                    json!(rounded_time((seconds - grab).clamp(0., end))),
                );
                self.form.refresh();
            }
            Some(Drag::Playhead) => self.form.set("position", json!(seconds)),
            None => {}
        }
        cx.notify();
    }

    fn drag_end(&mut self, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Playhead) => {
                let seconds = self.form.draft["position"].as_f64().unwrap_or(0.);
                self.seek(seconds, cx);
            }
            Some(Drag::Cue {
                index,
                moved: false,
                ..
            }) if self.runtime.output.read(cx).live["timelineTransport"]["itemId"]
                != self.item["id"] =>
            {
                let seconds = self.form.draft["timeline"]["cues"][index]["timeSeconds"].clone();
                self.form.set("position", seconds);
            }
            _ => {}
        }
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let transport = &self.runtime.output.read(cx).live["timelineTransport"];
        if transport["itemId"] == self.item["id"] {
            apply(&self.runtime, json!({"timelineTransport":null}), cx);
        }
        self.form.set("position", json!(0));
        self.form.refresh();
        cx.notify();
    }

    fn seek(&mut self, seconds: f64, cx: &mut Context<Self>) {
        self.form.set("position", json!(seconds));
        if self.runtime.output.read(cx).live["timelineTransport"]["itemId"] == self.item["id"] {
            self.control("seek", cx);
        }
        cx.notify();
    }
    fn waveform(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.form.draft["timeline"]["soundtrackMediaId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            self.waveform_key.clear();
            self.waveform = Value::Null;
            return;
        };
        if self.waveform_key == id {
            return;
        }
        self.waveform_key = id.clone();
        self.waveform = Value::Null;
        let source = self.runtime.content.read(cx).workspace["media"]
            .as_array()
            .and_then(|media| media.iter().find(|asset| asset["id"] == id))
            .map_or(Value::Null, |asset| asset["sourcePath"].clone());
        let (host, path) = (self.runtime.host.clone(), self.path.clone());
        cx.spawn(async move |this, cx| {
            // Decoding hours of audio takes a while; its length is known at once.
            for (method, args) in [
                ("probeMediaMetadata", vec![source]),
                (
                    "getTimelineWaveform",
                    vec![json!(path), json!(id), json!(4096)],
                ),
            ] {
                let host = host.clone();
                let result = cx
                    .background_spawn(async move { host.invoke(method, args) })
                    .await;
                let current = this.update(cx, |this, cx| {
                    let current = !this.retired && this.waveform_key == id;
                    if current {
                        match result {
                            Ok(value) => this.soundtrack_read(value),
                            Err(error) => this.status = error,
                        }
                        cx.notify();
                    }
                    current
                });
                if !matches!(current, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }
    fn soundtrack_read(&mut self, value: Value) {
        if let Some(length) = value["durationSeconds"].as_f64() {
            if std::mem::take(&mut self.fit_soundtrack)
                && length > self.duration()
                && length <= 86400.
            {
                self.form.set("timeline.durationSeconds", json!(length));
                self.form.refresh();
            }
        }
        self.waveform = value;
    }
    fn record_cue(&mut self, cx: &mut Context<Self>) {
        let live = &self.runtime.output.read(cx).live;
        let transport = &live["timelineTransport"];
        if self.suppress > 0
            || self.retired
            || transport["mode"] != "recording"
            || transport["generation"] != self.generation
            || transport["startedAtMs"].is_null()
            || live["liveItemId"] != self.item["id"]
        {
            return;
        }
        let key = json!([
            live["liveSlideId"],
            live["liveCueInstanceId"],
            live["timelineStartedAtMs"]
        ])
        .to_string();
        if key == self.last_cue {
            return;
        }
        self.last_cue = key;
        let seconds = position(transport, super::announcements::now_ms());
        let cue_id = live["liveSlide"]["sourceCueId"]
            .as_str()
            .or_else(|| live["liveSlideId"].as_str());
        let Some(cue_id) = cue_id else { return };
        let seconds = rounded_time(seconds);
        let title = live["liveSlide"]["label"]
            .as_str()
            .filter(|label| !label.is_empty())
            .or_else(|| {
                live["liveSlide"]["content"]
                    .as_str()
                    .and_then(|text| text.lines().next())
            })
            .unwrap_or(cue_id);
        let mut cue = json!({"id":uuid::Uuid::new_v4().to_string(),"title":title,"cueId":cue_id,"timeSeconds":seconds});
        if live["liveCueInstanceId"].is_string() {
            cue["cueInstanceId"] = live["liveCueInstanceId"].clone();
        }
        if let Some(c) = self.form.draft["timeline"]["cues"].as_array_mut() {
            c.push(cue)
        }
        let duration = self.form.draft["timeline"]["durationSeconds"]
            .as_f64()
            .unwrap_or(0.);
        self.form.set(
            "timeline.durationSeconds",
            json!(duration.max(seconds + 0.001)),
        );
        self.form.refresh();
        cx.notify();
    }
    fn control(&mut self, action: &str, cx: &mut Context<Self>) {
        if action == "stop" {
            self.stop(cx);
            return;
        }
        if self.retired {
            self.status = "automation.timeline.retired".into();
            cx.notify();
            return;
        }
        let now = super::announcements::now_ms();
        let live = self.runtime.output.read(cx).live.clone();
        let current = &live["timelineTransport"];
        if self.saving {
            return;
        }
        if (action == "record" || (action == "play" && current["mode"] != "recording"))
            && self.form.draft["timeline"] != self.item["timeline"]
        {
            self.save(
                Some(AfterSave::Control(if action == "record" {
                    "record"
                } else {
                    "play"
                })),
                cx,
            );
            return;
        }
        self.status.clear();
        if (matches!(action, "pause" | "resume")
            || (action == "play" && current["mode"] == "recording"))
            && current["itemId"] == self.item["id"]
        {
            if current["mode"] == "recording" && action != "pause" {
                self.last_cue = json!([
                    live["liveSlideId"],
                    live["liveCueInstanceId"],
                    live["timelineStartedAtMs"]
                ])
                .to_string();
            }
            let mut next = current.clone();
            next["positionSeconds"] = json!(playhead(current, &self.item["timeline"], now));
            next["startedAtMs"] = if action != "pause" {
                json!(now as i64)
            } else {
                Value::Null
            };
            apply(&self.runtime, json!({"timelineTransport":next}), cx);
            return;
        }
        // Moving the playhead of a running timeline keeps it running.
        let playing = action == "play"
            || (action == "seek"
                && current["itemId"] == self.item["id"]
                && current["startedAtMs"].is_number());
        self.generation = uuid::Uuid::new_v4().to_string();
        let timeline = &self.form.draft["timeline"];
        let authored_position = if action == "play"
            && current["itemId"] == self.item["id"]
            && current["mode"] == "playback"
            && timeline["loop"] != true
            && timeline["durationSeconds"]
                .as_f64()
                .is_some_and(|end| position(current, now) >= end)
        {
            0.
        } else {
            self.form.draft["position"].as_f64().unwrap_or(0.)
        };
        let result =
            validate(&super::facts(&self.runtime, cx), &self.item, timeline).and_then(|_| {
                transport_patch(
                    &self.item,
                    timeline,
                    authored_position,
                    playing,
                    now,
                    1.,
                    &self.generation,
                )
            });
        match result {
            Ok(mut patch) => {
                if action == "record" {
                    patch["timelineTransport"]["mode"] = json!("recording");
                }
                apply(&self.runtime, patch, cx);
            }
            Err(e) => self.status = e,
        }
        cx.notify();
    }
    fn save(&mut self, next: Option<AfterSave>, cx: &mut Context<Self>) {
        if self.saving || self.retired {
            self.status = "automation.timeline.retired".into();
            return;
        }
        let timeline = self.form.draft["timeline"].clone();
        if let Err(e) = validate(&super::facts(&self.runtime, cx), &self.item, &timeline) {
            self.status = e;
            cx.notify();
            return;
        }
        let position = self.form.draft["position"].clone();
        self.stop(cx);
        if next.is_some() {
            self.form.set("position", position);
            self.form.refresh();
        }
        self.status.clear();
        self.saving = true;
        let mutation = json!({"type":"mutateItem","itemId":self.item["id"],"operation":{"type":"setTimeline","timeline":timeline}});
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let saved = runtime
                .persist(cx, Persist::new(Collection::Library, mutation, |_, _| {}))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                if saved.is_none() {
                    this.status = this.runtime.status.read(cx).message.clone();
                } else {
                    this.item["timeline"] = timeline;
                    if let Some(next) =
                        next.filter(|_| this.form.draft["timeline"] == this.item["timeline"])
                    {
                        match next {
                            AfterSave::Close(item) => (this.close.clone())(item, cx),
                            AfterSave::Control(action) => this.control(action, cx),
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
