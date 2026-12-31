use super::MediaBin;
use gpui::{div, prelude::*, Context, Entity, Focusable, Window};
use orbit_ui::{
    controls::{
        input_state, ActionButton, CheckboxField, Dialog, Field, InputEvent, InputState, MenuEntry,
        MenuItem, NumberInput, Select, SelectOption,
    },
    ActiveTheme, Translator,
};
use serde_json::{json, Value};
use std::collections::HashMap;

pub(crate) const STOP: &str = "PLAYBACK_BEHAVIOR_STOP";
pub(crate) const LOOP: &str = "PLAYBACK_BEHAVIOR_LOOP";
pub(crate) const PLAYBACK: [(&str, &str); 2] =
    [(STOP, "media.playback.stop"), (LOOP, "media.playback.loop")];
pub(crate) const RETRIGGER: [(&str, &str); 3] = [
    ("automatic", "media.transport.automatic"),
    ("restart", "media.transport.restart"),
    ("continue", "media.transport.continue"),
];
pub(crate) const END: [(&str, &str); 5] = [
    ("END_BEHAVIOR_STOP", "media.end.hold"),
    ("END_BEHAVIOR_STOP_ON_BLACK", "media.end.black"),
    ("END_BEHAVIOR_STOP_ON_CLEAR", "media.end.clear"),
    ("END_BEHAVIOR_FADE_TO_BLACK", "media.end.fadeBlack"),
    ("END_BEHAVIOR_FADE_TO_CLEAR", "media.end.fadeClear"),
];
pub(crate) const BIN_END: [(&str, &str); 5] = [
    ("hold", "media.end.hold"),
    ("black", "media.end.black"),
    ("clear", "media.end.clear"),
    ("fade-black", "media.end.fadeBlack"),
    ("fade-clear", "media.end.fadeClear"),
];

pub(crate) fn bin_playback(item: &Value) -> &'static str {
    if item["backgroundPlayback"] != "loop" {
        return STOP;
    }
    let settings = &item["mediaTransport"]["loopOptions"];
    [LoopNumber::PlayCount, LoopNumber::LoopTime]
        .into_iter()
        .find(|field| !settings[field.transport_key()].is_null())
        .and_then(LoopNumber::playback)
        .unwrap_or(LOOP)
}

/// A video that repeats without end never gives way to its next cue. A picture has nothing to repeat.
pub(crate) fn never_ends(item: &Value) -> bool {
    item["type"] == "video" && bin_playback(item) == LOOP
}

#[derive(Clone, Copy)]
pub(crate) enum LoopNumber {
    PlayCount,
    LoopTime,
    SoftLoop,
}

impl LoopNumber {
    const ALL: [Self; 3] = [Self::PlayCount, Self::LoopTime, Self::SoftLoop];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::PlayCount => "timesToLoop",
            Self::LoopTime => "loopTime",
            Self::SoftLoop => "softLoopDuration",
        }
    }

    pub(crate) fn transport_key(self) -> &'static str {
        match self {
            Self::PlayCount => "count",
            Self::LoopTime => "seconds",
            Self::SoftLoop => "crossfadeSeconds",
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::PlayCount => "media.playback.forCount",
            Self::LoopTime => "media.playback.forTime",
            Self::SoftLoop => "media.loop.soft",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::PlayCount => "media.playback.loopCount",
            Self::LoopTime => "media.playback.loopTime",
            Self::SoftLoop => "media.loop.duration",
        }
    }

    pub(crate) fn playback(self) -> Option<&'static str> {
        match self {
            Self::PlayCount => Some("PLAYBACK_BEHAVIOR_LOOP_FOR_COUNT"),
            Self::LoopTime => Some("PLAYBACK_BEHAVIOR_LOOP_FOR_TIME"),
            Self::SoftLoop => None,
        }
    }

    pub(crate) fn initial(self) -> Value {
        match self {
            Self::PlayCount => json!(2),
            Self::LoopTime => json!(10),
            Self::SoftLoop => json!(1),
        }
    }

    fn parse(self, text: &str) -> Option<Value> {
        if matches!(self, Self::PlayCount) {
            let count = text.trim().parse::<u32>().ok().filter(|count| *count > 0)?;
            return Some(json!(count));
        }
        let seconds = text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|seconds| seconds.is_finite() && *seconds > 0.)?;
        Some(json!(seconds))
    }
}

/// The inspector's fields for a video that repeats a number of times or for some time.
pub(super) const LOOP_COUNT: &str = "loopCount";
pub(super) const LOOP_TIME: &str = "loopTime";
const SOFT_LOOP_SECONDS: [f64; 7] = [0.125, 0.25, 0.5, 0.75, 1., 1.5, 2.];

/// Loop settings that were last switched off, per owner and transport key.
pub(super) type LoopMemory = HashMap<String, HashMap<&'static str, Value>>;

pub(super) struct LoopDialog {
    ids: Vec<String>,
    field: LoopNumber,
    input: Entity<InputState>,
}

#[derive(Clone)]
pub(crate) enum LoopEdit {
    Playback(bool),
    Standard,
    Number(LoopNumber, Value),
}

impl LoopEdit {
    pub(crate) fn for_number(field: LoopNumber, item: &Value) -> Self {
        let value = &item["mediaTransport"]["loopOptions"][field.transport_key()];
        Self::Number(
            field,
            if value.is_null() {
                field.initial()
            } else {
                value.clone()
            },
        )
    }

    pub(crate) fn apply(self, item: &mut Value) {
        if item.is_null() {
            *item = json!({});
        }
        let mut options = item["mediaTransport"]["loopOptions"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        match self {
            LoopEdit::Playback(looping) => {
                options.remove("count");
                options.remove("seconds");
                item["backgroundPlayback"] = json!(if looping { "loop" } else { "stop" });
            }
            LoopEdit::Standard => {
                options.remove("crossfadeSeconds");
            }
            LoopEdit::Number(field, value) => {
                if field.playback().is_some() {
                    options.remove("count");
                    options.remove("seconds");
                    item["backgroundPlayback"] = json!("loop");
                }
                options.insert(field.transport_key().into(), value);
            }
        }
        if options.values().any(|value| !value.is_null()) {
            let Some(fields) = item.as_object_mut() else {
                return;
            };
            let transport = fields
                .entry("mediaTransport")
                .or_insert_with(orbit_host::default_media_transport);
            if transport.is_null() {
                *transport = orbit_host::default_media_transport();
            }
            transport["loopOptions"] = Value::Object(options);
        } else if let Some(transport) = item
            .get_mut("mediaTransport")
            .and_then(Value::as_object_mut)
        {
            transport.remove("loopOptions");
        }
    }
}

impl MediaBin {
    fn open_video_loop(
        &mut self,
        ids: Vec<String>,
        field: LoopNumber,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.inspector_asset() else {
            return;
        };
        let initial = item["mediaTransport"]["loopOptions"][field.transport_key()]
            .as_number()
            .map_or_else(|| field.initial().to_string(), ToString::to_string);
        let input = input_state(initial, window, cx);
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_video_loop(cx);
            }
        })
        .detach();
        self.loop_dialog = Some(LoopDialog { ids, field, input });
        cx.notify();
    }

    fn submit_video_loop(&mut self, cx: &mut Context<Self>) {
        if self.edits_blocked() {
            return;
        }
        let Some(LoopDialog { ids, field, input }) = &self.loop_dialog else {
            return;
        };
        let Some(value) = field.parse(input.read(cx).value().as_ref()) else {
            return;
        };
        let (ids, field) = (ids.clone(), *field);
        self.loop_dialog = None;
        self.edit_video_loop(&ids, LoopEdit::Number(field, value), cx);
        cx.notify();
    }

    fn edit_video_loop(&mut self, ids: &[String], edit: LoopEdit, cx: &mut Context<Self>) {
        if let Some(target) = &mut self.macro_media {
            if ids.iter().any(|id| target.asset["id"] == *id) {
                let before = target.asset.clone();
                edit.apply(&mut target.asset);
                if target.asset == before {
                    return;
                }
                for key in ["backgroundPlayback", "mediaTransport"] {
                    if let Some(value) = target.asset.get(key) {
                        target.action["details"][key] = value.clone();
                    }
                }
                cx.emit(target.clone());
                cx.notify();
            }
            return;
        }
        if let Some(target) = &mut self.slide_media {
            edit.apply(&mut target.asset);
            target.save(&self.runtime, cx);
            cx.notify();
            return;
        }
        let mut media = self.media.clone();
        for item in media
            .iter_mut()
            .filter(|item| item["type"] == "video" && ids.iter().any(|id| item["id"] == *id))
        {
            edit.clone().apply(item);
        }
        if media != self.media {
            self.mutate("saveMediaSettings", vec![json!(media)], cx);
        }
    }

    pub(super) fn video_loop_entries(&self, item: &Value, cx: &Context<Self>) -> [MenuEntry; 2] {
        let t = *cx.global::<Translator>();
        let ids = self.selected_ids();
        let settings = &item["mediaTransport"]["loopOptions"];
        let mode = bin_playback(item);
        let command = |label, checked, make_edit: fn() -> LoopEdit| {
            let (ids, owner) = (ids.clone(), cx.weak_entity());
            MenuItem::new(t.t(label))
                .checked(checked)
                .on_click(move |_, _, cx| {
                    let _ =
                        owner.update(cx, |this, cx| this.edit_video_loop(&ids, make_edit(), cx));
                })
                .into()
        };
        let prompt = |field: LoopNumber, checked| {
            let (ids, owner) = (ids.clone(), cx.weak_entity());
            MenuItem::new(t.t(field.title()))
                .checked(checked)
                .on_click(move |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.open_video_loop(ids.clone(), field, window, cx)
                    });
                })
                .into()
        };
        [
            MenuEntry::Submenu {
                label: t.t("media.playbackBehavior").into(),
                disabled: self.edits_blocked(),
                entries: vec![
                    command(PLAYBACK[0].1, mode == STOP, || LoopEdit::Playback(false)),
                    command(PLAYBACK[1].1, mode == LOOP, || LoopEdit::Playback(true)),
                    prompt(
                        LoopNumber::PlayCount,
                        LoopNumber::PlayCount.playback() == Some(mode),
                    ),
                    prompt(
                        LoopNumber::LoopTime,
                        LoopNumber::LoopTime.playback() == Some(mode),
                    ),
                ],
            },
            MenuEntry::Submenu {
                label: t.t("media.loopBehavior").into(),
                disabled: self.edits_blocked() || mode == STOP,
                entries: vec![
                    command(
                        "media.loop.standard",
                        settings["crossfadeSeconds"].is_null(),
                        || LoopEdit::Standard,
                    ),
                    prompt(
                        LoopNumber::SoftLoop,
                        !settings["crossfadeSeconds"].is_null(),
                    ),
                ],
            },
        ]
    }

    /// Identifies the inspected settings: the library asset, or the slide or action that has its own.
    fn loop_owner(&self) -> String {
        if let Some(edit) = &self.macro_media {
            let action = edit.action["id"].as_str().unwrap_or_default();
            return match &edit.owner {
                super::macro_inspector::ActionOwner::Macro(owner) => format!("{owner}:{action}"),
                super::macro_inspector::ActionOwner::Slide { slide, .. } => {
                    format!("{slide}:{action}")
                }
            };
        }
        self.slide_media
            .as_ref()
            .map_or_else(|| self.selected.clone(), |edit| edit.slide.clone())
    }

    /// Changes the inspected video. What the change switches off returns when it is switched on again.
    fn switch_video_loop(
        &mut self,
        edit: impl FnOnce(&dyn Fn(LoopNumber) -> LoopEdit) -> LoopEdit,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.inspector_asset() else {
            return;
        };
        let current = item["mediaTransport"]["loopOptions"].clone();
        let owner = self.loop_owner();
        let remembered = self.loop_memory.entry(owner).or_default();
        for field in LoopNumber::ALL {
            let value = &current[field.transport_key()];
            if !value.is_null() {
                remembered.insert(field.transport_key(), value.clone());
            }
        }
        let edit = edit(&|field| {
            LoopEdit::Number(
                field,
                remembered
                    .get(field.transport_key())
                    .cloned()
                    .unwrap_or_else(|| field.initial()),
            )
        });
        self.inputs.remove(LOOP_COUNT);
        self.inputs.remove(LOOP_TIME);
        let ids = [self.selected.clone()];
        self.edit_video_loop(&ids, edit, cx);
    }

    pub(super) fn set_loop_number(
        &mut self,
        field: LoopNumber,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        let ids = [self.selected.clone()];
        self.edit_video_loop(&ids, LoopEdit::Number(field, value), cx);
    }

    pub(super) fn video_loop_fields(
        &mut self,
        item: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let t = *cx.global::<Translator>();
        let m = cx.theme().metrics;
        let settings = &item["mediaTransport"]["loopOptions"];
        let mode = bin_playback(item);
        let mut playback = PLAYBACK
            .map(|(key, label)| SelectOption::new(key, t.t(label)))
            .to_vec();
        playback.extend(
            [LoopNumber::PlayCount, LoopNumber::LoopTime]
                .into_iter()
                .filter_map(|field| Some(SelectOption::new(field.playback()?, t.t(field.title())))),
        );
        let label_width = m.space_lg * 8.;
        let owner = cx.weak_entity();
        let mut fields = div().flex().flex_col().gap(m.space_xs).child(
            Field::new(
                t.t("media.playbackBehavior"),
                Select::new("media-video-playback", playback, mode)
                    .compact()
                    .disabled(self.edits_blocked())
                    .on_change(move |mode, _, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.switch_video_loop(
                                |restore| {
                                    [LoopNumber::PlayCount, LoopNumber::LoopTime]
                                        .into_iter()
                                        .find(|field| field.playback() == Some(mode))
                                        .map_or(LoopEdit::Playback(mode == LOOP), restore)
                                },
                                cx,
                            );
                        });
                    }),
            )
            .inline()
            .label_width(label_width),
        );
        if let Some(count) = settings["count"].as_f64().filter(|_| mode != STOP) {
            let label = t.t(LoopNumber::PlayCount.label());
            let owner = cx.weak_entity();
            let input = self
                .numeric_input(LOOP_COUNT, count, (1., f64::from(u32::MAX)), window, cx)
                .step(1.)
                .stepper()
                .label(label.clone())
                .on_step(move |value, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.set_loop_number(LoopNumber::PlayCount, json!(value as u64), cx)
                    });
                });
            fields = fields.child(Field::new(label, input).inline().label_width(label_width));
        }
        if let Some(seconds) = settings["seconds"].as_f64().filter(|_| mode != STOP) {
            fields = fields.child(self.property_time(
                (LOOP_TIME, "media.loop.time"),
                seconds,
                window,
                cx,
            ));
        }
        if mode != STOP {
            let crossfade = settings["crossfadeSeconds"].as_f64();
            let owner = cx.weak_entity();
            fields = fields.child(
                div()
                    .flex()
                    .items_center()
                    .gap(m.space_sm)
                    .pl(label_width + m.space_sm)
                    .child(
                        CheckboxField::new(
                            "media-soft-loop",
                            t.t("media.loop.softToggle"),
                            crossfade.is_some(),
                        )
                        .compact()
                        .disabled(self.edits_blocked())
                        .on_change(move |soft, _, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.switch_video_loop(
                                    |restore| {
                                        if soft {
                                            restore(LoopNumber::SoftLoop)
                                        } else {
                                            LoopEdit::Standard
                                        }
                                    },
                                    cx,
                                );
                            });
                        }),
                    )
                    .children(crossfade.map(|seconds| {
                        let mut durations = SOFT_LOOP_SECONDS.to_vec();
                        if !durations.contains(&seconds) {
                            durations.push(seconds);
                            durations.sort_by(f64::total_cmp);
                        }
                        let owner = cx.weak_entity();
                        div().flex_1().min_w_0().child(
                            Select::new(
                                "media-soft-loop-duration",
                                durations
                                    .into_iter()
                                    .map(|seconds| {
                                        SelectOption::new(
                                            seconds.to_string(),
                                            format!("{seconds} s"),
                                        )
                                    })
                                    .collect(),
                                seconds.to_string(),
                            )
                            .compact()
                            .disabled(self.edits_blocked())
                            .on_change(move |seconds, _, cx| {
                                let Some(seconds) = LoopNumber::SoftLoop.parse(&seconds) else {
                                    return;
                                };
                                let _ = owner.update(cx, |this, cx| {
                                    this.set_loop_number(LoopNumber::SoftLoop, seconds, cx)
                                });
                            }),
                        )
                    })),
            );
        }
        fields = fields.child(
            self.choice_with_disabled(
                "mediaTransport.retrigger",
                "media.transport.retrigger",
                item["mediaTransport"]["retrigger"]
                    .as_str()
                    .unwrap_or("restart"),
                &RETRIGGER,
                false,
                cx,
            ),
        );
        // A video that repeats without end never reaches its end behavior.
        if mode != LOOP {
            fields = fields.child(
                self.choice_with_disabled(
                    "backgroundEndBehavior",
                    "media.endBehavior",
                    item["backgroundEndBehavior"]
                        .as_str()
                        .unwrap_or(BIN_END[0].0),
                    &BIN_END,
                    false,
                    cx,
                ),
            );
        }
        fields
    }

    pub(super) fn render_video_loop_dialog(&self, cx: &Context<Self>) -> Option<Dialog> {
        let LoopDialog { field, input, .. } = self.loop_dialog.as_ref()?;
        let owner = cx.weak_entity();
        let field = *field;
        let value = field.parse(input.read(cx).value().as_ref());
        let t = *cx.global::<Translator>();
        Some(
            Dialog::new(
                "media-loop-dialog",
                t.t(field.title()),
                t.t("common.cancel"),
                move |_, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.loop_dialog = None;
                        cx.notify();
                    });
                },
            )
            .initial_focus(input.read(cx).focus_handle(cx))
            .close_on_enter(false)
            .child(Field::new(
                t.t(field.label()),
                NumberInput::new("media-loop-value", input).label(t.t(field.label())),
            ))
            .child(
                div().mt(cx.theme().metrics.space_sm).child(
                    ActionButton::new("media-loop-save", t.t("automation.macros.save"))
                        .disabled(self.edits_blocked() || value.is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.submit_video_loop(cx))),
                ),
            ),
        )
    }
}
