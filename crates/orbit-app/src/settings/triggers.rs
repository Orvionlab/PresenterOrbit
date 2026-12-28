//! `TriggerBindingsPanelBridge.tsx` and `trigger-binding-controller.ts`. Bindings are one `triggerBindings`
//! workspace section. A shortcut conflicts with another binding or a key mapping; a MIDI note conflicts with another
//! binding's channel and pitch, an OSC address with the same address.

use super::ui::Field;
use gpui::{div, prelude::*, AnyElement, Context, SharedString, Window};
use orbit_ui::controls::{
    ActionButton, ButtonVariant, Disclosure, Select, SelectOption, ToggleSwitch,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::groups::normalize_group_settings;
use super::ui::{action_row, heading, muted, stack};
use super::view::SettingsView;
use crate::automation::inputs::{Inputs, Received};
use crate::keys::PRESENTATION_MENU_ITEMS;

pub const TYPES: [&str; 7] = [
    "cue",
    "group",
    "prop",
    "timer",
    "macro",
    "clear-group",
    "command",
];

/// `bindingTargetOptions`: the ids and titles a binding of this type can target.
pub fn target_options(
    workspace: &impl orbit_host::WorkspaceRead,
    group_settings: &Value,
    binding_type: &str,
) -> Vec<(String, String)> {
    let slides = || {
        workspace
            .presentation_records()
            .into_iter()
            .flatten()
            .flat_map(|item| {
                item["slides"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(move |slide| (item, slide))
            })
    };
    match binding_type {
        "command" => PRESENTATION_MENU_ITEMS
            .iter()
            .flatten()
            .map(|c| (c.to_string(), c.to_string()))
            .collect(),
        "cue" => slides()
            .map(|(item, slide)| {
                let id = slide["sourceCueId"]
                    .as_str()
                    .or_else(|| slide["id"].as_str())
                    .unwrap_or("")
                    .to_string();
                (
                    id,
                    format!(
                        "{} - {}",
                        item["title"].as_str().unwrap_or(""),
                        slide["id"].as_str().unwrap_or("")
                    ),
                )
            })
            .collect(),
        "group" | "clear-group" => {
            let mut options: Vec<(String, String)> = if binding_type == "group" {
                normalize_group_settings(group_settings)
                    .into_iter()
                    .map(|g| (g.id, g.name))
                    .collect()
            } else {
                workspace["clearGroups"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|g| {
                        (
                            g["id"].as_str().unwrap_or("").to_string(),
                            g["title"].as_str().unwrap_or("").to_string(),
                        )
                    })
                    .collect()
            };
            for (_, slide) in slides() {
                if let Some(id) = slide["sourceGroupId"].as_str() {
                    if !options.iter().any(|(known, _)| known == id) {
                        options.push((
                            id.to_string(),
                            slide["groupName"].as_str().unwrap_or(id).to_string(),
                        ));
                    }
                }
            }
            options
        }
        "prop" => workspace["props"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                (
                    p["id"].as_str().unwrap_or("").to_string(),
                    p["title"]
                        .as_str()
                        .or(p["name"].as_str())
                        .unwrap_or("")
                        .to_string(),
                )
            })
            .collect(),
        "timer" => workspace["countdownTimers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| {
                (
                    t["id"].as_str().unwrap_or("").to_string(),
                    t["name"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect(),
        "macro" => workspace["macros"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| {
                (
                    m["id"].as_str().unwrap_or("").to_string(),
                    m["title"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `bindingValidationError`: a translation key.
pub fn validation_error(
    workspace: &impl orbit_host::WorkspaceRead,
    group_settings: &Value,
    key_mappings: &Value,
    binding: &Value,
) -> Option<&'static str> {
    let target = binding["targetId"].as_str().unwrap_or("");
    if target.is_empty() {
        return Some("automation.bindings.chooseTarget");
    }
    if !target_options(
        workspace,
        group_settings,
        binding["type"].as_str().unwrap_or(""),
    )
    .iter()
    .any(|(id, _)| id == target)
    {
        return Some("automation.bindings.invalid");
    }
    if binding["type"] == "cue" {
        let usable = workspace
            .presentation_records()
            .into_iter()
            .flatten()
            .any(|item| {
                item["slides"].as_array().into_iter().flatten().any(|s| {
                    s["sourceCueId"].as_str().or(s["id"].as_str()) == Some(target)
                        && s["disabled"] != json!(true)
                })
            });
        if !usable {
            return Some("automation.bindings.invalid");
        }
    }
    if binding["shortcut"].as_str().is_none_or(str::is_empty)
        && binding["midi"].is_null()
        && binding["osc"].is_null()
    {
        return Some("automation.bindings.noInput");
    }
    let others: Vec<&Value> = workspace["triggerBindings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["id"] != binding["id"])
        .collect();
    if let Some(shortcut) = binding["shortcut"].as_str().filter(|s| !s.is_empty()) {
        let taken = others.iter().any(|b| b["shortcut"] == shortcut)
            || key_mappings
                .as_object()
                .is_some_and(|m| m.values().any(|v| v == shortcut));
        if taken {
            return Some("automation.bindings.conflict");
        }
    }
    if !binding["midi"].is_null() {
        let (channel, pitch, velocity) = (
            &binding["midi"]["channel"],
            &binding["midi"]["pitch"],
            &binding["midi"]["velocity"],
        );
        let within =
            |v: &Value, min: u64, max: u64| v.as_u64().is_some_and(|n| (min..=max).contains(&n));
        if !within(channel, 1, 16) || !within(pitch, 0, 127) || !within(velocity, 1, 127) {
            return Some("automation.bindings.invalid");
        }
        if others
            .iter()
            .any(|b| b["midi"]["channel"] == *channel && b["midi"]["pitch"] == *pitch)
        {
            return Some("automation.bindings.conflict");
        }
    }
    if !binding["osc"].is_null() {
        if !binding["osc"]
            .as_str()
            .is_some_and(orbit_host::trigger_bindings::valid_osc_address)
        {
            return Some("automation.bindings.oscInvalid");
        }
        if others.iter().any(|b| b["osc"] == binding["osc"]) {
            return Some("automation.bindings.conflict");
        }
    }
    None
}

/// What arrived last from a device, or nothing before the first input.
fn received_line(
    id: &'static str,
    last: impl Fn(&Inputs) -> &Option<Received>,
    cx: &gpui::App,
) -> Option<AnyElement> {
    let received = last(cx.try_global::<Inputs>()?).as_ref()?;
    let text = received.text(cx.global::<Translator>());
    Some(div().id(id).child(text).into_any_element())
}

#[derive(Default)]
pub struct Triggers {
    /// The expanded binding, including an edit that is not valid yet and therefore not saved.
    pub draft: Option<Value>,
    pub query: String,
    pub conflicts_only: bool,
    pub error: Option<String>,
    /// The workspace path and list of the last save that has no answer yet; the next edit builds on it.
    pending: Option<(String, Vec<Value>)>,
    saves: usize,
    /// The id of the draft that waits for a MIDI note or OSC message.
    pub learning: Option<String>,
    pub midi_status: Option<Value>,
    #[cfg_attr(test, allow(dead_code))]
    pub midi_requested: bool,
}

impl SettingsView {
    fn trigger_context(
        &self,
        cx: &gpui::App,
    ) -> (crate::state::workspace::Workspace, Value, Value) {
        let workspace = self.runtime.content.read(cx).workspace.clone();
        let settings = self.settings(cx);
        let groups = workspace["groupSettings"].clone();
        (workspace, groups, settings["keyMappings"].clone())
    }

    /// Changes one binding. A field can commit after another binding was expanded, so the id decides which one.
    fn trigger_edit(&mut self, id: &str, change: impl FnOnce(&mut Value), cx: &mut Context<Self>) {
        let expanded = self.triggers.draft.as_mut().filter(|d| d["id"] == id);
        let binding = match expanded {
            Some(draft) => {
                change(draft);
                draft.clone()
            }
            None => {
                let saved = self.trigger_bindings(cx);
                let Some(mut binding) = saved.into_iter().find(|b| b["id"] == id) else {
                    return;
                };
                change(&mut binding);
                binding
            }
        };
        self.trigger_save(binding, cx);
    }

    /// Expands one binding, or none. A valid edit is already saved.
    fn trigger_open(&mut self, draft: Option<Value>, cx: &mut Context<Self>) {
        self.triggers.draft = draft;
        self.triggers.error = None;
        self.trigger_learn(false, cx);
    }

    fn trigger_bindings(&self, cx: &gpui::App) -> Vec<Value> {
        let content = self.runtime.content.read(cx);
        match &self.triggers.pending {
            Some((path, list)) if *path == content.workspace_path => list.clone(),
            _ => content.workspace["triggerBindings"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        }
    }

    fn trigger_learn(&mut self, on: bool, cx: &mut Context<Self>) {
        self.triggers.learning = self
            .triggers
            .draft
            .as_ref()
            .filter(|_| on)
            .and_then(|draft| draft["id"].as_str().map(str::to_string));
        let learner = self.triggers.learning.is_some().then(|| cx.weak_entity());
        crate::automation::inputs::set_learner(&self.runtime, learner, cx);
        cx.notify();
    }

    /// Fills the draft with a received input. False when the draft that asked for it is no longer on screen.
    pub(crate) fn trigger_learned(
        &mut self,
        event: &str,
        payload: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let learning = self.triggers.learning.take();
        cx.notify();
        let visible = self.inputs_visible && self.panel == "remote" && self.show_triggers;
        let Some(draft) = self.triggers.draft.as_mut().filter(|draft| {
            visible && learning.is_some() && draft["id"].as_str() == learning.as_deref()
        }) else {
            return false;
        };
        if event == "midi-note" {
            draft["midi"] = payload.clone();
        } else {
            draft["osc"] = payload["address"].clone();
        }
        let binding = draft.clone();
        self.trigger_save(binding, cx);
        true
    }

    pub(super) fn triggers_persist(&mut self, list: Vec<Value>, cx: &mut Context<Self>) {
        let path = self.runtime.content.read(cx).workspace_path.clone();
        if path.is_empty() {
            self.triggers.error = Some(
                cx.global::<Translator>()
                    .t("automation.macros.workspaceRequired"),
            );
            cx.notify();
            return;
        }
        self.triggers.pending = Some((path.clone(), list.clone()));
        self.triggers.saves += 1;
        self.triggers.error = None;
        let (host, scope) = (self.runtime.host.clone(), path.clone());
        let answer = self.runtime.lanes.workspace(&path, move |revision| {
            host.invoke(
                "saveWorkspaceContent",
                vec![
                    json!(scope),
                    json!({"triggerBindings": list}),
                    json!(revision),
                ],
            )
        });
        let runtime = self.runtime.clone();
        cx.spawn(async move |view, cx| {
            let result = answer
                .await
                .map_err(|_| "The workspace queue stopped.".to_string())
                .and_then(|r| r);
            let parsed = match result {
                Ok(done) => runtime.answered_snapshot(cx, &path, done).await,
                Err(error) => Err(error),
            };
            view.update(cx, |view, cx| {
                view.triggers.saves -= 1;
                if view.triggers.saves == 0 {
                    view.triggers.pending = None;
                }
                match parsed {
                    Ok(snapshot) if runtime.content.read(cx).workspace_path == path => {
                        runtime.content.update(cx, |content, cx| {
                            content.apply_canonical(snapshot);
                            cx.notify();
                        });
                    }
                    Ok(_) => {}
                    Err(error) => view.triggers.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn load_midi_status(&mut self, cx: &mut Context<Self>) {
        if self.triggers.midi_requested {
            return;
        }
        self.triggers.midi_requested = true;
        self.host_call("getMidiInputStatus", Vec::new(), cx, |view, result, cx| {
            match result {
                Ok(status) => view.triggers.midi_status = Some(status),
                Err(error) => view.triggers.error = Some(error),
            }
            cx.notify();
        });
    }

    /// Saves a binding once it is valid; until then its row shows what is missing.
    fn trigger_save(&mut self, binding: Value, cx: &mut Context<Self>) {
        self.triggers.error = None;
        cx.notify();
        let (workspace, groups, keys) = self.trigger_context(cx);
        if validation_error(&workspace, &groups, &keys, &binding).is_some() {
            return;
        }
        let mut list = self.trigger_bindings(cx);
        match list.iter_mut().find(|b| b["id"] == binding["id"]) {
            Some(slot) if *slot == binding => return,
            Some(slot) => *slot = binding,
            None => list.insert(0, binding),
        }
        self.triggers_persist(list, cx);
    }

    pub(super) fn trigger_delete(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.triggers.draft.as_ref().is_some_and(|d| d["id"] == id) {
            self.trigger_open(None, cx);
        }
        let mut list = self.trigger_bindings(cx);
        let count = list.len();
        list.retain(|b| b["id"] != id);
        if list.len() != count {
            self.triggers_persist(list, cx);
        }
    }

    /// `testTriggerBinding`: runs the binding's action once; an invalid binding is never sent.
    pub(super) fn trigger_test(&mut self, binding: &Value, cx: &mut Context<Self>) {
        let (workspace, groups, keys) = self.trigger_context(cx);
        if let Some(error) = validation_error(&workspace, &groups, &keys, binding) {
            self.triggers.error = Some(cx.global::<Translator>().t(error));
            cx.notify();
            return;
        }
        let path = self.runtime.content.read(cx).workspace_path.clone();
        self.host_call(
            "testTriggerBinding",
            vec![json!(path), binding["id"].clone()],
            cx,
            |view, result, cx| {
                if let Err(error) = result {
                    view.triggers.error = Some(error);
                }
                cx.notify();
            },
        );
    }

    pub(super) fn triggers_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let osc = self.osc_section(window, cx);
        let bindings = self.triggers_section(window, cx);
        div()
            .flex()
            .flex_col()
            .gap(cx.theme().metrics.panel_gap)
            .child(osc)
            .child(bindings)
            .into_any_element()
    }

    fn osc_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(not(test))]
        self.load_network_adapters(cx);
        let t = *cx.global::<Translator>();
        let settings = self.settings(cx);
        let remote = &settings["remoteSettings"];
        let network = remote["enabled"] == json!(true);
        let osc = remote["oscEnabled"] == json!(true);
        let status = if !network || !osc {
            t.t("automation.bindings.oscOff")
        } else if let Some(error) = settings["oscError"].as_str() {
            error.to_string()
        } else {
            let port = &remote["oscPort"];
            match &self.remote.adapters {
                Some(Ok(adapters)) => adapters
                    .iter()
                    .map(|(name, address)| format!("\n{name}: {address}, UDP {port}"))
                    .collect(),
                Some(Err(_)) => {
                    format!("{}, UDP {port}", t.t("settings.remote.addressUnavailable"))
                }
                None => t.t("settings.remote.addressLoading"),
            }
        };
        let failed = network && osc && settings["oscError"].is_string();
        let warning = cx.theme().colors.warning;
        stack(cx)
            .id("settings-osc")
            .child(heading(t.t("settings.remote.osc.title"), cx))
            .child(self.remote_toggle(
                "osc-network-enabled",
                t.t("settings.remote.networkEnabled"),
                network,
                "enabled",
                cx,
            ))
            .child(
                self.remote_toggle(
                    "osc-enabled",
                    t.t("settings.remote.osc.enabled"),
                    osc,
                    "oscEnabled",
                    cx,
                )
                .disabled(!network),
            )
            .child(self.number_field(
                "osc-port",
                t.t("settings.remote.port"),
                &remote["oscPort"].to_string(),
                (1024., 65535.),
                1.,
                window,
                cx,
                |view, text, cx| {
                    if let Some(port) = super::remote::valid_port(&text) {
                        view.patch_remote(json!({ "oscPort": port }), cx);
                    }
                },
            ))
            .child(
                div()
                    .id("osc-status")
                    .when(failed, |this| this.text_color(warning))
                    .child(format!("{}: {status}", t.t("automation.bindings.oscInput"))),
            )
            .children(received_line("osc-received", |inputs| &inputs.last_osc, cx))
            .child(muted(t.t("settings.remote.osc.help"), cx))
            .into_any_element()
    }

    /// The fields of the expanded binding. Every change saves the binding when it is valid.
    fn trigger_editor(
        &mut self,
        draft: &Value,
        targets: Vec<(String, String)>,
        invalid: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let id = draft["id"].as_str().unwrap_or("").to_string();
        let set_text = |key: &'static str| {
            let id = id.clone();
            move |view: &mut Self, text: String, cx: &mut Context<Self>| {
                view.trigger_edit(
                    &id,
                    |draft| {
                        if !text.trim().is_empty() {
                            draft[key] = json!(text.trim());
                        } else if let Some(draft) = draft.as_object_mut() {
                            draft.remove(key);
                        }
                    },
                    cx,
                )
            }
        };
        let (type_id, target_id, midi_id) = (id.clone(), id.clone(), id.clone());
        let (type_weak, target_weak, midi_weak) =
            (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let mut editor = stack(cx)
            .pl(cx.theme().metrics.space_md)
            .child(Field::new(
                t.t("automation.macros.type"),
                Select::new(
                    "trigger-type",
                    TYPES
                        .iter()
                        .map(|x| SelectOption::new(x.to_string(), x.to_string()))
                        .collect(),
                    draft["type"].as_str().unwrap_or("cue").to_string(),
                )
                .on_change(move |value, _, cx| {
                    type_weak
                        .update(cx, |v, cx| {
                            v.trigger_learn(false, cx);
                            v.trigger_edit(
                                &type_id,
                                |d| {
                                    d["type"] = json!(value);
                                    if let Some(o) = d.as_object_mut() {
                                        o.remove("targetId");
                                        o.remove("menuItem");
                                    }
                                },
                                cx,
                            )
                        })
                        .ok();
                }),
            ))
            .child(Field::new(
                t.t("automation.macros.target"),
                Select::new(
                    "trigger-target",
                    targets
                        .into_iter()
                        .map(|(i, l)| SelectOption::new(i, l))
                        .collect(),
                    draft["targetId"].as_str().map(str::to_string),
                )
                .on_change(move |value, _, cx| {
                    target_weak
                        .update(cx, |v, cx| {
                            v.trigger_edit(&target_id, |d| d["targetId"] = json!(value), cx)
                        })
                        .ok();
                }),
            ));
        let remove_id = id.clone();
        let remove = ActionButton::new("trigger-remove", t.t("automation.macros.remove"))
            .variant(ButtonVariant::Danger)
            .on_click(cx.listener(move |v, _, _, cx| v.trigger_delete(&remove_id, cx)));
        // A binding without a target is not saved, so its inputs follow once there is one.
        if draft["targetId"].as_str().is_none_or(str::is_empty) {
            return editor
                .child(action_row(cx).child(remove))
                .into_any_element();
        }
        let learning = self.triggers.learning.as_ref() == Some(&id);
        editor = editor
            .child(
                action_row(cx)
                    .child(
                        ActionButton::new(
                            "trigger-learn",
                            t.t(if learning {
                                "automation.bindings.learnStop"
                            } else {
                                "automation.bindings.learn"
                            }),
                        )
                        .variant(ButtonVariant::Secondary)
                        .on_click(cx.listener(move |v, _, _, cx| v.trigger_learn(!learning, cx))),
                    )
                    .children(learning.then(|| muted(t.t("automation.bindings.learning"), cx))),
            )
            .child(self.text_field(
                &format!("trigger-shortcut-{id}"),
                t.t("settings.keys.shortcut"),
                draft["shortcut"].as_str().unwrap_or(""),
                window,
                cx,
                set_text("shortcut"),
            ))
            .child(self.text_field(
                &format!("trigger-osc-{id}"),
                t.t("automation.bindings.osc"),
                draft["osc"].as_str().unwrap_or(""),
                window,
                cx,
                set_text("osc"),
            ))
            .child(
                ToggleSwitch::new(
                    "trigger-midi",
                    t.t("automation.bindings.midi"),
                    draft["midi"].is_object(),
                )
                .on_change(move |on, _, cx| {
                    midi_weak
                        .update(cx, |v, cx| {
                            v.trigger_edit(
                                &midi_id,
                                |d| {
                                    if on {
                                        d["midi"] =
                                            json!({"channel": 1, "pitch": 60, "velocity": 1});
                                    } else if let Some(o) = d.as_object_mut() {
                                        o.remove("midi");
                                    }
                                },
                                cx,
                            )
                        })
                        .ok();
                }),
            );
        if draft["midi"].is_object() {
            for (key, label, min, max) in [
                ("channel", "automation.bindings.channel", 1., 16.),
                ("pitch", "automation.bindings.pitch", 0., 127.),
            ] {
                let field_id = id.clone();
                editor = editor.child(self.number_field(
                    &format!("trigger-{key}-{id}"),
                    t.t(label),
                    &draft["midi"][key].to_string(),
                    (min, max),
                    1.,
                    window,
                    cx,
                    move |v, text, cx| {
                        if let Ok(n) = text.trim().parse::<u64>() {
                            v.trigger_edit(&field_id, |d| d["midi"][key] = json!(n), cx)
                        }
                    },
                ));
            }
        }
        let test = draft.clone();
        editor
            .child(
                action_row(cx)
                    .child(
                        ActionButton::new("trigger-test", t.t("automation.bindings.test"))
                            .variant(ButtonVariant::Secondary)
                            .disabled(invalid)
                            .on_click(cx.listener(move |v, _, _, cx| v.trigger_test(&test, cx))),
                    )
                    .child(remove),
            )
            .into_any_element()
    }

    fn triggers_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        #[cfg(not(test))]
        self.load_midi_status(cx);
        if let Some(status) = cx
            .try_global::<crate::automation::inputs::Inputs>()
            .map(|s| s.midi_status.clone())
            .filter(Value::is_object)
        {
            self.triggers.midi_status = Some(status);
        }
        let (workspace, groups, keys) = self.trigger_context(cx);
        let weak = cx.weak_entity();
        let query = self.triggers.query.to_lowercase();
        let mut panel = stack(cx)
            .id("settings-triggers")
            .child(heading(t.t("automation.bindings.title"), cx))
            .children(self.triggers.midi_status.clone().map(|status| {
                let devices: Vec<&str> = status["devices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| d.as_str())
                    .collect();
                let state = if status["enabled"] != json!(true) {
                    t.t("automation.bindings.midiOff")
                } else if devices.is_empty() {
                    t.t("automation.bindings.midiNoDevices")
                } else {
                    devices.join(", ")
                };
                div().id("trigger-midi-status").child(format!(
                    "{}: {state} {}",
                    t.t("automation.bindings.midiInputs"),
                    status["error"].as_str().unwrap_or("")
                ))
            }))
            .children(received_line(
                "midi-received",
                |inputs| &inputs.last_midi,
                cx,
            ))
            .child(self.text_field(
                "trigger-filter",
                t.t("automation.bindings.filter"),
                &self.triggers.query.clone(),
                window,
                cx,
                |v, q, cx| {
                    v.triggers.query = q;
                    cx.notify();
                },
            ))
            .child(
                div()
                    .flex()
                    .gap(cx.theme().metrics.control_gap)
                    .child(
                        ActionButton::new("trigger-new", t.t("automation.bindings.new"))
                            .variant(ButtonVariant::Primary)
                            .on_click(cx.listener(|v, _, _, cx| {
                                let id = uuid::Uuid::new_v4().to_string();
                                v.trigger_open(Some(json!({"id": id, "type": "macro"})), cx);
                            })),
                    )
                    .child(
                        ActionButton::new(
                            "trigger-conflicts",
                            t.t("automation.bindings.conflictsOnly"),
                        )
                        .variant(if self.triggers.conflicts_only {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Secondary
                        })
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.triggers.conflicts_only = !v.triggers.conflicts_only;
                            cx.notify();
                        })),
                    ),
            );
        let mut bindings = self.trigger_bindings(cx);
        let draft = self.triggers.draft.clone();
        if let Some(draft) = &draft {
            match bindings.iter_mut().find(|b| b["id"] == draft["id"]) {
                Some(slot) => *slot = draft.clone(),
                None => bindings.insert(0, draft.clone()),
            }
        }
        for binding in bindings {
            let id = binding["id"].as_str().unwrap_or("").to_string();
            let open = draft.as_ref().is_some_and(|d| d["id"] == binding["id"]);
            let error = validation_error(&workspace, &groups, &keys, &binding);
            let kind = binding["type"].as_str().unwrap_or("").to_string();
            let targets = target_options(&workspace, &groups, &kind);
            let line = match binding["targetId"].as_str() {
                None => t.t("automation.bindings.new"),
                Some(target) => {
                    let title = targets
                        .iter()
                        .find(|(id, _)| id == target)
                        .map_or(target, |(_, title)| title);
                    let midi = binding["midi"]
                        .as_object()
                        .map(|m| format!("MIDI {} / {}", m["channel"], m["pitch"]));
                    [
                        Some(format!("{kind}: {title}")),
                        binding["shortcut"].as_str().map(str::to_string),
                        midi,
                        binding["osc"].as_str().map(str::to_string),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("   ")
                }
            };
            if !open
                && ((!query.is_empty() && !line.to_lowercase().contains(&query))
                    || (self.triggers.conflicts_only
                        && error != Some("automation.bindings.conflict")))
            {
                continue;
            }
            let (toggle_weak, toggled) = (weak.clone(), binding.clone());
            let mut row = Disclosure::new(
                SharedString::from(format!("trigger-binding-{id}")),
                line,
                open,
            )
            .on_toggle(move |open, _, cx| {
                let draft = open.then(|| toggled.clone());
                toggle_weak
                    .update(cx, |view, cx| view.trigger_open(draft, cx))
                    .ok();
            });
            if open {
                row =
                    row.child(self.trigger_editor(&binding, targets, error.is_some(), window, cx));
            }
            panel = panel
                .child(row)
                .children(error.map(|error| muted(t.t(error), cx)));
        }
        let warning = cx.theme().colors.warning;
        panel
            .children(
                self.triggers
                    .error
                    .clone()
                    .map(|e| div().id("trigger-error").text_color(warning).child(e)),
            )
            .into_any_element()
    }
}
