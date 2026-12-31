//! `ActionListEditor.tsx`: the ordered actions of a macro or a slide, edited in the JSON draft
//! of a [`Form`]. The fields an action type shows come from [`specs`], which is pure; [`render`] lays them out with
//! the enable, order, and remove buttons.

use crate::media::video_loop::{
    bin_playback, LoopEdit, LoopNumber, BIN_END, LOOP, PLAYBACK, RETRIGGER, STOP,
};
use gpui::{div, prelude::*, Context, SharedString, Window};
use orbit_ui::controls::{ActionButton, ButtonVariant};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::form::{get, Form, Kind, Spec};
use super::validate::{target_options, ACTION_TYPES, CLEAR_LAYERS};

pub const MENU_CATEGORIES: [(&str, &str); 11] = [
    ("clear", "automation.macros.addActionCategory.clear"),
    (
        "audience-look",
        "automation.macros.addActionCategory.audience-look",
    ),
    ("stage", "automation.macros.addActionCategory.stage"),
    ("timer", "automation.macros.addActionCategory.timer"),
    ("prop", "automation.macros.addActionCategory.prop"),
    ("message", "automation.macros.addActionCategory.message"),
    ("playlist", "cue.menu.playlistAction"),
    (
        "audio-input",
        "automation.macros.addActionCategory.audio-input",
    ),
    (
        "video-input",
        "automation.macros.addActionCategory.video-input",
    ),
    ("macro", "automation.macros.addActionCategory.macro"),
    ("capture", "automation.macros.addActionCategory.capture"),
];

pub const SLIDE_DESTINATIONS: [(&str, &str); 2] = [
    ("STAGE_ONLY", "automation.macros.addActionCategory.stage"),
    ("STAGE_AND_AUDIENCE", "automation.macros.stageAndAudience"),
];

const TIMER_COMMANDS: [&str; 6] = [
    "start",
    "stop",
    "reset",
    "reset-and-start",
    "stop-and-reset",
    "increment",
];

/// `addAction` of the editor: a new action clears the slide layer until the operator chooses another type.
pub fn new_action(id: String) -> Value {
    json!({"id": id, "type": "clear", "targetLayer": "slide", "enabled": true, "delaySeconds": 0})
}

fn choices(values: &[&str]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|value| (value.to_string(), value.to_string()))
        .collect()
}

fn collection_target(kind: &str) -> bool {
    matches!(
        kind,
        "clear-group"
            | "macro"
            | "media"
            | "audio-playlist"
            | "video-input"
            | "audio-input"
            | "message"
            | "presentation"
            | "playlist"
            | "prop"
            | "stage"
            | "audience-look"
            | "mask"
            | "timer"
    )
}

/// Replaces an action by one of another type, keeping its identity, enabled flag, and delay.
fn change_type(form: &mut Form, path: &str, kind: &str) {
    let action_path = path.trim_end_matches(".type");
    let current = get(&form.draft, action_path).clone();
    let mut next = json!({"id": current["id"], "type": kind});
    for key in ["enabled", "delaySeconds"] {
        if let Some(value) = current.get(key) {
            next[key] = value.clone();
        }
    }
    if kind == "capture" {
        next["details"] = json!({"start": {"presetIdentification": ""}});
    }
    form.set(action_path, next);
}

fn capture_command(form: &mut Form, path: &str, command: &str) {
    form.set(
        path,
        if command == "stop" {
            json!({"stop": {"showsAlertBeforeStopping": false}})
        } else {
            json!({"start": {"presetIdentification": ""}})
        },
    );
}

fn destination(form: &mut Form, path: &str, chosen: &str) {
    form.set(path, json!(chosen.parse::<u64>().unwrap_or(0)));
}

/// The fields of the action at `path` (`actions.0`), in order.
pub fn specs(
    path: &str,
    action: &Value,
    source: &impl orbit_host::WorkspaceRead,
    excluded_macro: &str,
    t: Translator,
) -> Vec<Spec> {
    let kind = action["type"].as_str().unwrap_or("");
    let at = |field: &str| format!("{path}.{field}");
    let label = |key: &str| t.t(key);
    let mut specs = vec![Spec::new(
        at("type"),
        label("automation.macros.type"),
        Kind::Hook(choices(&ACTION_TYPES), change_type, kind.to_string()),
    )];
    if collection_target(kind) {
        let mut options = vec![(String::new(), label("automation.macros.chooseTarget"))];
        let entries = target_options(source, kind, excluded_macro);
        options.extend(entries.iter().map(|entry| {
            let id = entry["id"].as_str().unwrap_or("");
            (
                id.to_string(),
                entry["title"]
                    .as_str()
                    .or_else(|| entry["name"].as_str())
                    .unwrap_or(id)
                    .to_string(),
            )
        }));
        let target = action["targetId"].as_str().unwrap_or("");
        if !target.is_empty() && !entries.iter().any(|entry| entry["id"] == target) {
            options.push((
                target.to_string(),
                format!("{target} ({})", label("automation.macros.targetInvalid")),
            ));
        }
        specs.push(Spec::new(
            at("targetId"),
            label("automation.macros.target"),
            Kind::Choice(options),
        ));
    }
    match kind {
        "clear" => specs.push(Spec::new(
            at("targetLayer"),
            label("automation.macros.target"),
            Kind::Choice(choices(&CLEAR_LAYERS)),
        )),
        "slide-destination" => specs.push(Spec::new(
            at("value"),
            label("automation.macros.slideDestination"),
            Kind::Choice(
                SLIDE_DESTINATIONS
                    .into_iter()
                    .map(|(value, key)| (value.to_owned(), label(key)))
                    .collect(),
            ),
        )),
        "timer" | "prop" => {
            let options: &[&str] = if kind == "timer" {
                &TIMER_COMMANDS
            } else {
                &["show", "clear"]
            };
            specs.push(Spec::new(
                at("value"),
                label("automation.macros.command"),
                Kind::Choice(choices(options)),
            ));
            if kind == "timer" && action["value"] == "increment" {
                specs.push(Spec::new(
                    at("details.incrementSeconds"),
                    label("automation.macros.increment"),
                    Kind::Number,
                ));
            }
        }
        "transport" => specs.extend([
            Spec::new(
                at("details.play"),
                label("automation.macros.play"),
                Kind::Check,
            ),
            Spec::new(
                at("details.pause"),
                label("automation.macros.pause"),
                Kind::Check,
            ),
            Spec::new(
                at("details.jumpToTime.time"),
                label("media.markers.time"),
                Kind::Number,
            ),
        ]),
        "audio-input" => specs.extend([
            Spec::new(
                at("details.behaviorMode"),
                label("audioInputs.mode"),
                Kind::Choice(choices(&["", "off", "on", "auto-off", "auto-on"])),
            ),
            Spec::new(
                at("details.levelDb"),
                label("audioInputs.level"),
                Kind::Number,
            ),
        ]),
        "capture" => {
            let stop = action["details"].get("stop").is_some();
            specs.push(Spec::new(
                at("details"),
                label("automation.macros.command"),
                Kind::Hook(
                    choices(&["start", "stop"]),
                    capture_command,
                    if stop { "stop" } else { "start" }.to_string(),
                ),
            ));
            if stop {
                specs.push(Spec::new(
                    at("details.stop.showsAlertBeforeStopping"),
                    label("capture.confirmBeforeStop"),
                    Kind::Check,
                ));
            } else {
                let mut options = vec![(String::new(), label("capture.activeSettings"))];
                options.extend(
                    source["recordingPresets"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|preset| {
                            (
                                preset["id"].as_str().unwrap_or("").to_string(),
                                preset["title"].as_str().unwrap_or("").to_string(),
                            )
                        }),
                );
                specs.push(Spec::new(
                    at("details.start.presetIdentification"),
                    label("capture.preset"),
                    Kind::Choice(options),
                ));
            }
        }
        "media" => {
            let asset = action["targetId"].as_str().and_then(|id| {
                source["media"]
                    .as_array()?
                    .iter()
                    .find(|asset| super::runner::source_matches(asset, id))
            });
            let video = asset.map_or(action["details"]["mediaType"] == "video", |asset| {
                asset["type"] == "video"
            });
            if video {
                let details = &action["details"];
                let playback = bin_playback(details);
                let soft = !details["mediaTransport"]["loopOptions"]["crossfadeSeconds"].is_null();
                let finite = [LoopNumber::PlayCount, LoopNumber::LoopTime];
                let options =
                    PLAYBACK
                        .into_iter()
                        .map(|(value, key)| (value.to_owned(), label(key)))
                        .chain(finite.into_iter().filter_map(|field| {
                            Some((field.playback()?.into(), label(field.title())))
                        }))
                        .collect();
                specs.push(Spec::new(
                    at("details.backgroundPlayback"),
                    label("media.playbackBehavior"),
                    Kind::Hook(options, set_video_playback, playback.into()),
                ));
                for field in finite {
                    if field.playback() == Some(playback) {
                        specs.push(Spec::new(
                            at(&format!(
                                "details.mediaTransport.loopOptions.{}",
                                field.transport_key()
                            )),
                            label(field.label()),
                            Kind::Number,
                        ));
                    }
                }
                let mut loop_style = Spec::new(
                    at("details.loopStyle"),
                    label("media.loopBehavior"),
                    Kind::Hook(
                        vec![
                            ("standard".into(), label("media.loop.standard")),
                            ("soft".into(), label("media.loop.soft")),
                        ],
                        set_video_loop_style,
                        if soft { "soft" } else { "standard" }.into(),
                    ),
                );
                loop_style.disabled = playback == STOP;
                specs.push(loop_style);
                if soft && playback != STOP {
                    let field = LoopNumber::SoftLoop;
                    specs.push(Spec::new(
                        at(&format!(
                            "details.mediaTransport.loopOptions.{}",
                            field.transport_key()
                        )),
                        label(field.label()),
                        Kind::Number,
                    ));
                }
                let end = details["backgroundEndBehavior"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .unwrap_or(BIN_END[0].0);
                let mut end_behavior = Spec::new(
                    at("details.backgroundEndBehavior"),
                    label("media.endBehavior"),
                    Kind::Hook(
                        BIN_END
                            .map(|(value, key)| (value.to_owned(), label(key)))
                            .to_vec(),
                        |form, path, value| form.set(path, json!(value)),
                        end.to_owned(),
                    ),
                );
                end_behavior.disabled = playback == LOOP;
                specs.push(end_behavior);
                let seed = orbit_host::default_media_transport();
                let field = |name: &str, key: &str, kind: Kind| {
                    let spec = Spec::new(
                        at(&format!("details.mediaTransport.{name}")),
                        label(key),
                        kind,
                    )
                    .seed(at("details.mediaTransport"), seed.clone());
                    if name == "outSeconds" {
                        spec.keep_null()
                    } else {
                        spec
                    }
                };
                specs.extend([
                    field("inSeconds", "media.transport.inSeconds", Kind::Number),
                    field("outSeconds", "media.transport.outSeconds", Kind::Number),
                    field("rate", "media.transport.rate", Kind::Number),
                    field("delaySeconds", "media.transport.delaySeconds", Kind::Number),
                    field(
                        "retrigger",
                        "media.transport.retrigger",
                        Kind::Choice(
                            RETRIGGER
                                .map(|(value, key)| (value.to_owned(), label(key)))
                                .to_vec(),
                        ),
                    ),
                ]);
            }
        }
        "presentation" | "playlist" => {
            for (field, key) in [
                ("details.itemId", "automation.targets.occurrence"),
                ("details.arrangementId", "automation.targets.arrangement"),
                ("details.slideId", "automation.targets.slide"),
                ("details.cueInstanceId", "automation.targets.slide"),
            ] {
                specs.push(Spec::new(at(field), label(key), Kind::Text));
            }
            if kind == "playlist" {
                specs.extend([
                    Spec::new(
                        at("details.selectPlaylist"),
                        label("automation.targets.selectPlaylist"),
                        Kind::On,
                    ),
                    Spec::new(
                        at("details.alwaysRetrigger"),
                        label("automation.targets.alwaysRetrigger"),
                        Kind::On,
                    ),
                ]);
            } else {
                specs.push(Spec::new(
                    at("details.contentDestination"),
                    label("automation.targets.destination"),
                    Kind::Hook(
                        vec![
                            ("0".into(), label("automation.targets.destinationAudience")),
                            (
                                "1".into(),
                                label("automation.targets.destinationAnnouncements"),
                            ),
                        ],
                        destination,
                        action["details"]["contentDestination"]
                            .as_u64()
                            .unwrap_or(0)
                            .to_string(),
                    ),
                ));
            }
        }
        _ => {}
    }
    specs.push(Spec::new(
        at("delaySeconds"),
        label("automation.macros.delay"),
        Kind::Number,
    ));
    specs.push(Spec::new(
        at("enabled"),
        label("automation.macros.enabled"),
        Kind::On,
    ));
    specs
}

fn set_video_playback(form: &mut Form, path: &str, value: &str) {
    let Some((path, _)) = path.rsplit_once('.') else {
        return;
    };
    let mut details = get(&form.draft, path).clone();
    let edit = [LoopNumber::PlayCount, LoopNumber::LoopTime]
        .into_iter()
        .find(|field| field.playback() == Some(value))
        .map_or_else(
            || LoopEdit::Playback(value == LOOP),
            |field| LoopEdit::for_number(field, &details),
        );
    edit.apply(&mut details);
    form.set(path, details);
}

fn set_video_loop_style(form: &mut Form, path: &str, value: &str) {
    let Some((path, _)) = path.rsplit_once('.') else {
        return;
    };
    let mut details = get(&form.draft, path).clone();
    let edit = if value == "soft" {
        LoopEdit::for_number(LoopNumber::SoftLoop, &details)
    } else {
        LoopEdit::Standard
    };
    edit.apply(&mut details);
    form.set(path, details);
}

/// Moves the action at `index` of the array at `prefix` by `offset`; a move past either end does nothing.
pub fn move_action(form: &mut Form, prefix: &str, index: usize, offset: isize) {
    let mut actions = get(&form.draft, prefix)
        .as_array()
        .cloned()
        .unwrap_or_default();
    if let Some(target) = index
        .checked_add_signed(offset)
        .filter(|target| *target < actions.len())
    {
        actions.swap(index, target);
        form.set(prefix, Value::Array(actions));
        form.refresh();
    }
}

pub fn remove_action(form: &mut Form, prefix: &str, index: usize) {
    let mut actions = get(&form.draft, prefix)
        .as_array()
        .cloned()
        .unwrap_or_default();
    if index < actions.len() {
        actions.remove(index);
        form.set(prefix, Value::Array(actions));
        form.refresh();
    }
}

pub fn add_action(form: &mut Form, prefix: &str, id: String) {
    let mut actions = get(&form.draft, prefix)
        .as_array()
        .cloned()
        .unwrap_or_default();
    actions.push(new_action(id));
    form.set(prefix, Value::Array(actions));
    form.refresh();
}

/// The editor for the actions at `prefix` of the form's draft.
#[allow(clippy::too_many_arguments)]
pub fn render<T: 'static>(
    form: &mut Form,
    id: &str,
    prefix: &str,
    source: &impl orbit_host::WorkspaceRead,
    excluded_macro: &str,
    owner: fn(&mut T) -> &mut Form,
    window: &mut Window,
    cx: &mut Context<T>,
) -> gpui::Div {
    let t = *cx.global::<Translator>();
    let gap = cx.theme().metrics.space_xs;
    let actions = get(&form.draft, prefix)
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut column = div().flex().flex_col().gap(gap);
    for (index, action) in actions.iter().enumerate() {
        let path = format!("{prefix}.{index}");
        let mut block = div()
            .flex()
            .flex_col()
            .gap(gap)
            .pb(gap)
            .border_b_1()
            .border_color(cx.theme().colors.border_soft);
        for spec in specs(&path, action, source, excluded_macro, t) {
            block = block.child(form.field(id, &spec, owner, window, cx));
        }
        let row_id = format!("{id}-{prefix}-{index}");
        let mut buttons = div().flex().gap(gap);
        for (name, label, offset) in [
            ("up", "automation.macros.up", -1isize),
            ("down", "automation.macros.down", 1),
            ("remove", "automation.macros.removeAction", 0),
        ] {
            let prefix = prefix.to_string();
            buttons = buttons.child(
                ActionButton::new(SharedString::from(format!("{row_id}-{name}")), t.t(label))
                    .variant(if offset == 0 {
                        ButtonVariant::Danger
                    } else {
                        ButtonVariant::Secondary
                    })
                    .on_click(cx.listener(move |this: &mut T, _, _, cx| {
                        let form = owner(this);
                        if offset == 0 {
                            remove_action(form, &prefix, index);
                        } else {
                            move_action(form, &prefix, index, offset);
                        }
                        cx.notify();
                    })),
            );
        }
        column = column.child(block.child(buttons));
    }
    let prefix = prefix.to_string();
    column.child(
        ActionButton::new(
            SharedString::from(format!("{id}-{prefix}-add")),
            t.t("automation.macros.addAction"),
        )
        .variant(ButtonVariant::Secondary)
        .on_click(cx.listener(move |this: &mut T, _, _, cx| {
            add_action(owner(this), &prefix, uuid::Uuid::new_v4().to_string());
            cx.notify();
        })),
    )
}
