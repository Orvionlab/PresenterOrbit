//! Timeline authoring and controller transport. Native scheduling and soundtrack decoding stay in the host.
use super::{
    form::{Form, Kind, Spec},
    runner::Facts,
};
use crate::services::{choices, entries};
use crate::state::runtime::{Kind as Collection, Persist, Runtime};
use gpui::{div, prelude::*, App, Context, Entity, Window};
use orbit_ui::{
    controls::{
        range_state, tooltip_text, ActionButton, ButtonVariant, IconButton, RangeInput, SliderState,
    },
    ActiveTheme,
};
use serde_json::{json, Value};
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
        } else if !resolved.iter().any(|s| {
            (s["id"] == cue["cueId"] || s["sourceCueId"] == cue["cueId"])
                && (cue.get("cueInstanceId").is_none()
                    || s["arrangementInstanceId"] == cue["cueInstanceId"])
        }) {
            return Err(invalid());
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
pub fn apply(runtime: &Runtime, patch: Value, cx: &mut App) {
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
    dragging: Option<(usize, f64, f32, f64)>,
    dragged: bool,
    waveform: Value,
    waveform_key: String,
    saving: bool,
    settings_open: bool,
    editing_cue: Option<usize>,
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
            json!({"durationSeconds":60,"loop":false,"cues":[]})
        };
        item["timeline"] = timeline.clone();
        let mut form = Form::default();
        form.reset(json!({"timeline":timeline,"position":0}));
        let zoom = range_state(1., 20., 0.25, 1., cx);
        cx.observe(&zoom, |_, _, cx| cx.notify()).detach();
        cx.observe(&runtime.output, |this, _, cx| this.record_cue(cx))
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
            }
        })
        .detach();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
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
            dragging: None,
            dragged: false,
            waveform: Value::Null,
            waveform_key: String::new(),
            saving: false,
            settings_open: false,
            editing_cue: None,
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

    fn set_soundtrack(&mut self, drag: &crate::media::AssetDrag, cx: &mut Context<Self>) {
        if self.saving || self.retired || drag.workspace != self.path {
            return;
        }
        let workspace = &self.runtime.content.read(cx).workspace;
        if entries(&workspace["media"])
            .iter()
            .any(|item| item["id"] == drag.id && item["type"] == "audio")
        {
            self.form.set("timeline.soundtrackMediaId", json!(drag.id));
            self.form.refresh();
            cx.notify();
        }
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
        let (host, path) = (self.runtime.host.clone(), self.path.clone());
        cx.spawn(async move |this, cx| {
            let key = id.clone();
            let result = cx
                .background_spawn(async move {
                    host.invoke(
                        "getTimelineWaveform",
                        vec![json!(path), json!(id), json!(256)],
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.retired && this.waveform_key == key {
                    match result {
                        Ok(v) => this.waveform = v,
                        Err(e) => this.status = e,
                    }
                    cx.notify();
                }
            });
        })
        .detach();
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
                    action == "play",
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
                    this.status = "automation.timeline.invalid".into();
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
impl Render for Timeline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Runtime::translator(cx);
        let theme = *cx.theme();
        let gap = theme.metrics.space_xs;
        let source = (*self.runtime.content.read(cx).workspace).clone();
        let transport = self.runtime.output.read(cx).live["timelineTransport"].clone();
        let active = transport["itemId"] == self.item["id"];
        let recording = active && transport["mode"] == "recording";
        let now = super::announcements::now_ms();
        let duration = self.form.draft["timeline"]["durationSeconds"]
            .as_f64()
            .filter(|seconds| *seconds > 0. && *seconds <= 86400.)
            .unwrap_or(60.);
        let finished = active
            && !recording
            && self.item["timeline"]["loop"] != true
            && self.item["timeline"]["durationSeconds"]
                .as_f64()
                .is_some_and(|end| position(&transport, now) >= end);
        let running = active && !finished && transport["startedAtMs"].is_number();
        let blocked = self.saving || self.retired;
        let mut body = div()
            .id("timeline-body")
            .debug_selector(|| "timeline-body".into())
            .flex()
            .flex_col()
            .gap(gap)
            .flex_none()
            .min_w_0()
            .max_h(window.viewport_size().height * 0.41)
            .overflow_y_scroll()
            .p(gap)
            .border_b_1()
            .border_color(theme.colors.border)
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if let Some((index, start, x, scale)) = this.dragging {
                    let delta = f32::from(event.position.x) - x;
                    if delta.abs() < 3. && !this.dragged {
                        return;
                    }
                    let duration = this.form.draft["timeline"]["durationSeconds"]
                        .as_f64()
                        .unwrap_or(0.);
                    let seconds = rounded_time(
                        (start + f64::from(delta) / scale).clamp(0., (duration - 0.001).max(0.)),
                    );
                    this.form.set(
                        &format!("timeline.cues.{index}.timeSeconds"),
                        json!(seconds),
                    );
                    this.form.refresh();
                    this.dragged = true;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.dragging = None;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.dragging = None;
                    cx.notify();
                }),
            );
        let settings = self.settings_open.then(|| {
            let soundtrack = Spec::new(
                "timeline.soundtrackMediaId",
                t.t("automation.timeline.soundtrack"),
                Kind::Choice(choices(
                    &json!(entries(&source["media"])
                        .into_iter()
                        .filter(|m| m["type"] == "audio")
                        .collect::<Vec<_>>()),
                    "title",
                )),
            );
            div()
                .px(gap)
                .child(self.form.field("timeline", &soundtrack, form, window, cx))
        });
        let mut controls = div()
            .debug_selector(|| "timeline-transport".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme.metrics.space_sm)
            .px(gap)
            .py(theme.metrics.space_2xs)
            .bg(theme.colors.panel_bg_soft);
        let mut transport_buttons = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(theme.metrics.space_2xs)
            .child(
                IconButton::new(
                    "timeline-rewind",
                    "player-skip-back",
                    t.t("automation.timeline.rewind"),
                )
                .variant(ButtonVariant::Soft)
                .disabled(blocked || recording)
                .on_click(cx.listener(|this, _, _, cx| this.seek(0., cx))),
            );
        for (name, icon, disabled) in [
            (
                if running {
                    "pause"
                } else if active
                    && !finished
                    && !recording
                    && self.form.draft["timeline"] == self.item["timeline"]
                {
                    "resume"
                } else {
                    "play"
                },
                if running {
                    "player-pause"
                } else {
                    "player-play"
                },
                false,
            ),
            ("record", "player-record", recording || running),
            ("stop", "player-stop", !active),
        ] {
            transport_buttons = transport_buttons.child(
                IconButton::new(
                    format!("timeline-{name}"),
                    icon,
                    t.t(&format!("automation.timeline.{name}")),
                )
                .variant(if name == "record" && recording {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Soft
                })
                .disabled(disabled || (blocked && name != "stop"))
                .on_click(cx.listener(move |this, _, _, cx| this.control(name, cx))),
            );
        }
        let repeat = self.form.draft["timeline"]["loop"] == true;
        controls = controls.child(
            transport_buttons.child(
                IconButton::new(
                    "timeline-repeat",
                    "rotate-clockwise",
                    t.t("automation.timeline.repeat"),
                )
                .variant(ButtonVariant::Soft)
                .selected(repeat)
                .disabled(blocked || recording || running)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.form.set("timeline.loop", json!(!repeat));
                    cx.notify();
                })),
            ),
        );
        let head = if active {
            playhead(&transport, &self.item["timeline"], now)
        } else {
            self.form.draft["position"].as_f64().unwrap_or(0.)
        };
        controls = controls.child(
            div()
                .debug_selector(|| "timeline-playhead".into())
                .text_color(if recording {
                    theme.colors.live
                } else {
                    theme.colors.text
                })
                .text_size(theme.metrics.font_sm)
                .child(super::form::format_time(head)),
        );
        let follow = Spec::new(
            "timeline.timecodeEnabled",
            t.t("automation.timecode.title"),
            Kind::Check,
        );
        controls = controls.child(self.form.field("timeline", &follow, form, window, cx));
        if self.form.draft["timeline"]["timecodeEnabled"] == true {
            let mut offset = Spec::new(
                "timeline.timecodeOffsetSeconds",
                t.t("automation.timecode.start"),
                Kind::Number,
            );
            offset.bare = true;
            controls = controls.child(
                div()
                    .w(theme.metrics.control_height * 2.5)
                    .child(self.form.field("timeline", &offset, form, window, cx)),
            );
            let status = cx
                .try_global::<super::timecode::Chase>()
                .map_or(&Value::Null, |chase| &chase.status);
            controls = controls.child(
                div()
                    .text_color(theme.colors.text_muted)
                    .text_size(theme.metrics.font_xs)
                    .child(super::timecode::status_text(status, t)),
            );
        }
        let duration_control = Spec::new(
            "timeline.durationSeconds",
            t.t("automation.timeline.duration"),
            Kind::Number,
        );
        controls = controls.child(
            div()
                .w(theme.metrics.control_height * 5.5)
                .child(
                    self.form
                        .field("timeline", &duration_control, form, window, cx),
                ),
        );
        controls = controls.child(
            div()
                .ml_auto()
                .flex()
                .items_center()
                .gap(gap)
                .child(
                    div()
                        .w(theme.metrics.control_height * 3.)
                        .debug_selector(|| "timeline-zoom".into())
                        .child(RangeInput::new(&self.zoom).label(t.t("automation.timeline.zoom"))),
                )
                .child(
                    IconButton::new(
                        "timeline-timecode-input",
                        "clock",
                        t.t("automation.timecode.settings"),
                    )
                    .on_click(|_, window, cx| {
                        let commands = cx.global::<super::inputs::Commands>().commands.clone();
                        commands.run("open-timecode", false, window, cx);
                    }),
                )
                .child(
                    IconButton::new("timeline-settings", "settings", t.t("settings.title"))
                        .selected(self.settings_open)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_open = !this.settings_open;
                            cx.notify();
                        })),
                )
                .when(self.form.draft["timeline"] != self.item["timeline"], |el| {
                    el.child(
                        ActionButton::new("timeline-save", t.t("automation.macros.save"))
                            .compact()
                            .disabled(blocked)
                            .on_click(cx.listener(|this, _, _, cx| this.save(None, cx))),
                    )
                }),
        );
        self.waveform(cx);
        let zoom = f64::from(self.zoom.read(cx).value().end());
        let pixels_per_second = f64::from(f32::from(theme.metrics.space_md)) * zoom;
        let width = gpui::px((duration * pixels_per_second) as f32);
        let ruler_step = [1., 5., 10., 30., 60., 300., 900., 3600.]
            .into_iter()
            .find(|step| {
                step * pixels_per_second >= f64::from(f32::from(theme.metrics.control_height * 2.))
                    && duration / step <= 200.
            })
            .unwrap_or(3600.);
        let mut tracks = div().relative().flex().flex_col().w(width);
        let ruler_origin = std::rc::Rc::new(std::cell::Cell::new(gpui::px(0.)));
        let measure = ruler_origin.clone();
        tracks = tracks.child(
            div()
                .id("timeline-ruler")
                .debug_selector(|| "timeline-ruler".into())
                .relative()
                .w_full()
                .h(theme.metrics.row_height)
                .overflow_hidden()
                .bg(theme.colors.panel_bg_strong)
                .child(
                    gpui::canvas(
                        move |bounds, _, _| measure.set(bounds.left()),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    if blocked || recording {
                        return;
                    }
                    let seconds = f64::from(f32::from(event.position().x - ruler_origin.get()))
                        / pixels_per_second;
                    this.seek(rounded_time(seconds.clamp(0., duration)), cx);
                }))
                .children((0..=(duration / ruler_step * 4.) as usize).map(|tick| {
                    let seconds = tick as f64 * ruler_step / 4.;
                    let major = tick % 4 == 0;
                    div()
                        .absolute()
                        .left(gpui::px((seconds * pixels_per_second) as f32))
                        .bottom_0()
                        .h(if major {
                            theme.metrics.space_md
                        } else {
                            theme.metrics.space_xs
                        })
                        .border_l_1()
                        .border_color(theme.colors.border_strong)
                        .when(major, |mark| {
                            mark.h_full()
                                .pl(gap)
                                .text_size(theme.metrics.font_xs)
                                .text_color(theme.colors.text_muted)
                                .child(super::transport::clock(seconds))
                        })
                })),
        );
        let mut details = div().flex().flex_col().gap(gap).px(theme.metrics.space_sm);
        let cues = entries(&self.form.draft["timeline"]["cues"]);
        let mut action_track = None;
        for lane in ["slides", "actions"] {
            let mut lane_view = div()
                .id(format!("timeline-lane-{lane}"))
                .relative()
                .w_full()
                .h(theme.metrics.control_height)
                .border_t_1()
                .border_color(theme.colors.border)
                .bg(if lane == "slides" {
                    theme.colors.accent_soft
                } else {
                    theme.colors.field_bg
                });
            for (index, cue) in cues
                .iter()
                .enumerate()
                .filter(|(_, c)| c["action"].is_object() == (lane == "actions"))
            {
                let seconds = cue["timeSeconds"].as_f64().unwrap_or(0.);
                lane_view = lane_view.child(
                    div()
                        .id(format!("timeline-marker-hit-{index}"))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                                if blocked || recording {
                                    return;
                                }
                                this.dragging = Some((
                                    index,
                                    seconds,
                                    f32::from(event.position.x),
                                    pixels_per_second,
                                ));
                                this.dragged = false;
                            }),
                        )
                        .absolute()
                        .left(gpui::px((seconds * pixels_per_second) as f32))
                        .child(
                            ActionButton::new(
                                format!("timeline-marker-{index}"),
                                cue["title"].as_str().unwrap_or("").to_string(),
                            )
                            .compact()
                            .variant(if lane == "slides" {
                                ButtonVariant::Secondary
                            } else {
                                ButtonVariant::Soft
                            })
                            .disabled(blocked || recording)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if this.dragged {
                                        this.dragged = false;
                                        return;
                                    }
                                    this.editing_cue = Some(index);
                                    this.seek(seconds, cx);
                                },
                            )),
                        ),
                );
            }
            if lane == "slides" {
                tracks = tracks.child(lane_view);
            } else {
                action_track = Some(lane_view);
            }
            for (index, cue) in cues.iter().enumerate().filter(|(index, c)| {
                self.editing_cue == Some(*index) && c["action"].is_object() == (lane == "actions")
            }) {
                let path = format!("timeline.cues.{index}");
                for spec in [
                    Spec::new(
                        format!("{path}.timeSeconds"),
                        t.t("automation.timeline.time"),
                        Kind::Number,
                    ),
                    Spec::new(
                        format!("{path}.title"),
                        t.t("automation.macros.name"),
                        Kind::Text,
                    ),
                ] {
                    details =
                        details.child(self.form.field("timeline-cue", &spec, form, window, cx));
                }
                if lane == "slides" {
                    details = details.child(self.form.field(
                        "timeline-target",
                        &Spec::new(
                            format!("{path}.cueId"),
                            t.t("automation.timeline.cue"),
                            Kind::Choice(super::slide_authoring::targets(&self.item)),
                        ),
                        form,
                        window,
                        cx,
                    ));
                } else {
                    for spec in super::action_list::specs(
                        &format!("{path}.action"),
                        &cue["action"],
                        &source,
                        "",
                        t,
                    ) {
                        details = details.child(self.form.field(
                            "timeline-action",
                            &spec,
                            form,
                            window,
                            cx,
                        ));
                    }
                }
                details = details.child(
                    ActionButton::new(format!("timeline-remove-{index}"), t.t("common.delete"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(cues) = this.form.draft["timeline"]["cues"].as_array_mut() {
                                cues.remove(index);
                            }
                            this.editing_cue = None;
                            this.form.refresh();
                            cx.notify();
                        })),
                );
            }
            let action = lane == "actions";
            details=details.when(self.settings_open, |el| el.child(ActionButton::new(format!("timeline-add-{lane}"),t.t(&format!("automation.timeline.add.{lane}"))).compact().disabled(blocked || recording).on_click(cx.listener(move|this,_,_,cx|{
                let mut cue=json!({"id":uuid::Uuid::new_v4().to_string(),"timeSeconds":this.form.draft["position"],"title":""});
                if action{cue["action"]=super::action_list::new_action(uuid::Uuid::new_v4().to_string());}
                else {cue["cueId"]=this.item["slides"][0]["id"].clone();}
                if let Some(cues)=this.form.draft["timeline"]["cues"].as_array_mut(){this.editing_cue=Some(cues.len());cues.push(cue);}this.form.refresh();cx.notify();
            }))));
        }
        let soundtrack = entries(&source["media"]).into_iter().find(|asset| {
            asset["id"].is_string()
                && asset["id"] == self.form.draft["timeline"]["soundtrackMediaId"]
        });
        let soundtrack_duration = self.waveform["durationSeconds"].as_f64();
        let peaks = entries(&self.waveform["peaks"]);
        let drop_allowed = !blocked && !recording && !running;
        tracks = tracks
            .child(
                div()
                    .id("timeline-soundtrack-lane")
                    .debug_selector(|| "timeline-soundtrack-lane".into())
                    .relative()
                    .h(theme.metrics.control_height)
                    .bg(theme.colors.panel_bg_strong)
                    .overflow_hidden()
                    .border_t_1()
                    .border_color(theme.colors.border)
                    .when(drop_allowed, |el| {
                        el.drag_over::<crate::media::AssetDrag>(move |style, _, _, _| {
                            style.border_color(theme.colors.accent)
                        })
                        .on_drop::<crate::media::AssetDrag>(
                            cx.listener(|this, drag, _, cx| this.set_soundtrack(drag, cx)),
                        )
                    })
                    .when_some(soundtrack_duration, |el, duration| {
                        el.child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(gpui::px((duration * pixels_per_second) as f32))
                                .flex()
                                .items_center()
                                .children(peaks.iter().map(|peak| {
                                    div()
                                        .flex_1()
                                        .h(theme.metrics.control_height
                                            * peak.as_f64().unwrap_or(0.).abs() as f32)
                                        .bg(theme.colors.accent_soft)
                                })),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .pl(gap)
                            .text_color(theme.colors.text)
                            .child(
                                soundtrack
                                    .as_ref()
                                    .and_then(|asset| asset["title"].as_str())
                                    .map_or_else(
                                        || t.t("automation.timeline.dropSoundtrack"),
                                        str::to_owned,
                                    ),
                            ),
                    ),
            )
            .children(action_track)
            .child(
                div()
                    .debug_selector(|| "timeline-playhead-marker".into())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(gpui::px(1.))
                    .left(gpui::px(
                        (head.clamp(0., duration) * pixels_per_second) as f32,
                    ))
                    .bg(if recording {
                        theme.colors.live
                    } else {
                        theme.colors.text_strong
                    }),
            );
        let gutter = div()
            .flex_none()
            .w(theme.metrics.control_height)
            .bg(theme.colors.panel_bg_strong)
            .border_r_1()
            .border_color(theme.colors.border)
            .child(div().h(theme.metrics.row_height))
            .children(
                [
                    ("slides", "layout-grid"),
                    ("soundtrack", "music"),
                    ("actions", "bolt"),
                ]
                .into_iter()
                .map(|(lane, icon)| {
                    let label = t.t(&format!("automation.timeline.lane.{lane}"));
                    div()
                        .id(format!("timeline-track-label-{lane}"))
                        .h(theme.metrics.control_height)
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_t_1()
                        .border_color(theme.colors.border)
                        .aria_label(label.clone())
                        .tooltip(tooltip_text(label))
                        .child(orbit_ui::icon(icon).text_color(theme.colors.text_muted))
                }),
            );
        body = body
            .child(
                div()
                    .debug_selector(|| "timeline-surface".into())
                    .flex()
                    .min_w_0()
                    .border_1()
                    .border_color(theme.colors.border_strong)
                    .bg(theme.colors.field_bg)
                    .child(gutter)
                    .child(
                        div()
                            .id("timeline-tracks")
                            .flex_1()
                            .min_w_0()
                            .overflow_x_scroll()
                            .child(tracks),
                    ),
            )
            .child(controls)
            .children(settings);
        if self.settings_open && soundtrack.is_some() {
            details = details.child(
                ActionButton::new(
                    "timeline-remove-soundtrack",
                    t.t("automation.timeline.soundtrackNone"),
                )
                .compact()
                .disabled(!drop_allowed)
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(timeline) = this.form.draft["timeline"].as_object_mut() {
                        timeline.remove("soundtrackMediaId");
                    }
                    this.form.refresh();
                    cx.notify();
                })),
            );
        }
        if let Some(length) =
            soundtrack_duration.filter(|length| *length > duration && *length <= 86400.)
        {
            details = details.child(
                ActionButton::new(
                    "timeline-fit-soundtrack",
                    t.t("automation.timeline.fitSoundtrack"),
                )
                .compact()
                .disabled(!drop_allowed)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.form.set("timeline.durationSeconds", json!(length));
                    this.form.refresh();
                    cx.notify();
                })),
            );
        }
        body.child(details).when(!self.status.is_empty(), |el| {
            el.child(
                div()
                    .id("timeline-status")
                    .role(gpui::Role::Alert)
                    .child(t.t(&self.status)),
            )
        })
    }
}
