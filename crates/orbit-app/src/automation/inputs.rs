//! MIDI and OSC trigger events are consumed by the controller. Their I/O stays in the host.
use crate::settings::SettingsView;
use crate::state::runtime::Runtime;
use gpui::{App, AppContext, Global, WeakEntity};
use serde_json::{json, Value};
#[derive(Default)]
pub struct Inputs {
    midi: bool,
    synchronizing: bool,
    /// The binding editor that takes the next MIDI note or OSC message instead of the bindings.
    learner: Option<WeakEntity<SettingsView>>,
    pub midi_status: Value,
    pub last_osc: Option<Received>,
    pub last_midi: Option<Received>,
}
/// The last input of one kind, shown in the settings so an operator sees whether a device gets through.
pub struct Received {
    input: String,
    from: Option<String>,
    at: String,
    outcome: &'static str,
}
impl Received {
    pub fn text(&self, t: &orbit_ui::Translator) -> String {
        let input = match &self.from {
            Some(from) => format!("{} ({from})", self.input),
            None => self.input.clone(),
        };
        t.format(
            "automation.bindings.received",
            &[
                ("input", input.trim()),
                ("time", &self.at),
                ("outcome", &t.t(self.outcome)),
            ],
        )
    }
}
impl Global for Inputs {}
pub struct Commands {
    pub window: gpui::AnyWindowHandle,
    pub commands: crate::keys::Commands,
}
impl Global for Commands {}
pub fn start(runtime: &Runtime, cx: &mut App) {
    cx.set_global(Inputs::default());
    let content_runtime = runtime.clone();
    cx.observe(&runtime.content, move |_, cx| {
        synchronize(&content_runtime, cx)
    })
    .detach();
    let output_runtime = runtime.clone();
    cx.observe(&runtime.output, move |_, cx| {
        synchronize(&output_runtime, cx)
    })
    .detach();
}
fn synchronize(runtime: &Runtime, cx: &mut App) {
    let enabled = runtime.output.read(cx).settings["remoteSettings"]["midiEnabled"] == json!(true);
    let required = runtime.content.read(cx).workspace["triggerBindings"]
        .as_array()
        .is_some_and(|list| {
            list.iter()
                .any(|b| b["midi"].is_object() && b["targetId"].is_string())
        });
    let state = cx.global_mut::<Inputs>();
    let mut required = enabled && (required || state.learner.is_some());
    if state.midi == required {
        return;
    }
    state.midi = required;
    // One call at a time, so a quick off and on cannot arrive in the wrong order.
    if std::mem::replace(&mut state.synchronizing, true) {
        return;
    }
    let runtime = runtime.clone();
    cx.spawn(async move |cx| loop {
        let host = runtime.host.clone();
        let result = cx
            .background_spawn(
                async move { host.invoke("setMidiInputEnabled", vec![json!(required)]) },
            )
            .await;
        let done = cx.update(|cx| {
            if let Err(error) = result {
                crate::cues::actions::error(&runtime, cx, error);
            }
            let state = cx.global_mut::<Inputs>();
            state.synchronizing = state.midi != required;
            required = state.midi;
            !state.synchronizing
        });
        if done {
            break;
        }
    })
    .detach();
}
pub fn set_learner(runtime: &Runtime, learner: Option<WeakEntity<SettingsView>>, cx: &mut App) {
    cx.global_mut::<Inputs>().learner = learner;
    synchronize(runtime, cx);
}
/// Whether the binding editor took the input. An editor that is no longer open leaves it to the bindings.
fn learn(runtime: &Runtime, name: &str, payload: &Value, cx: &mut App) -> bool {
    let Some(learner) = cx.global_mut::<Inputs>().learner.take() else {
        return false;
    };
    synchronize(runtime, cx);
    learner
        .update(cx, |view, cx| view.trigger_learned(name, payload, cx))
        .unwrap_or(false)
}
pub fn command(runtime: &Runtime, name: &str, cx: &mut App) -> Result<(), String> {
    match name {
        "nextItem" | "previousItem" => {
            let mut moved = None;
            runtime.edit_ui(cx, |content, ui| {
                moved = crate::collections::selection::navigate_document_item(
                    content,
                    ui,
                    if name == "nextItem" { 1 } else { -1 },
                )
            });
            if moved.is_none() {
                return Err("The selected playlist has no navigable presentation.".into());
            }
        }
        "nextSlide" => crate::cues::actions::navigate(runtime, 1, cx),
        "previousSlide" => crate::cues::actions::navigate(runtime, -1, cx),
        "clearAll" => crate::cues::actions::clear(runtime, "all", cx),
        "clearSlide" => crate::cues::actions::clear(runtime, "slide", cx),
        "clearMedia" => crate::cues::actions::clear(runtime, "media", cx),
        "clearProps" => crate::cues::actions::clear(runtime, "props", cx),
        "clearAudio" => crate::cues::actions::clear(runtime, "music", cx),
        "clearMessages" => crate::cues::actions::clear(runtime, "messages", cx),
        "clearAnnouncements" => crate::cues::actions::clear(runtime, "announcements", cx),
        _ => {
            let route = cx
                .try_global::<Commands>()
                .map(|r| (r.window, r.commands.clone()));
            let Some((window, commands)) =
                route.filter(|(_, commands)| commands.is_registered(name))
            else {
                return Err(format!("Unsupported input command: {name}"));
            };
            let name = name.to_string();
            let runtime = runtime.clone();
            cx.defer(move |cx| {
                if let Err(error) = cx.update_window(window, |_, window, cx| {
                    commands.run(&name, false, window, cx)
                }) {
                    crate::cues::actions::error(&runtime, cx, error.to_string());
                }
            });
        }
    }
    Ok(())
}
pub fn binding_action(
    workspace: &impl orbit_host::WorkspaceRead,
    selected: &str,
    binding: &Value,
) -> Result<Value, String> {
    let kind = binding["type"]
        .as_str()
        .ok_or("The binding target or input is invalid.")?;
    let target = binding["targetId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("The binding target or input is invalid.")?;
    if matches!(kind, "cue" | "group") {
        let items = workspace
            .presentation_records()
            .ok_or("The binding target or input is invalid.")?;
        let item = *items
            .iter()
            .find(|item| {
                if kind == "group" {
                    item["id"] == selected
                } else {
                    item["slides"].as_array().is_some_and(|slides| {
                        slides.iter().any(|s| {
                            s["sourceCueId"].as_str().or_else(|| s["id"].as_str()) == Some(target)
                        })
                    })
                }
            })
            .ok_or("The binding target or input is invalid.")?;
        let cues = orbit_host::Host::presentation_cues(
            item,
            crate::cues::model::selected_arrangement_id(item),
            None,
        )?;
        let slide = cues
            .iter()
            .find(|s| {
                s["disabled"] != true
                    && if kind == "cue" {
                        s["sourceCueId"].as_str().or_else(|| s["id"].as_str()) == Some(target)
                    } else {
                        s["sourceGroupId"] == target || s["groupId"] == target
                    }
            })
            .ok_or("The binding target or input is invalid.")?;
        return Ok(
            json!({"id":binding["id"],"type":"presentation","targetId":item["id"],"details":{"slideId":slide["id"],"cueInstanceId":slide["arrangementInstanceId"]}}),
        );
    }
    let field = match kind {
        "macro" => "macros",
        "prop" => "props",
        "timer" => "countdownTimers",
        "clear-group" => "clearGroups",
        _ => return Err("The binding target or input is invalid.".into()),
    };
    if !workspace[field]
        .as_array()
        .is_some_and(|list| list.iter().any(|v| v["id"] == target))
    {
        return Err("The binding target or input is invalid.".into());
    }
    Ok(json!({"id":binding["id"],"type":kind,"targetId":target}))
}
pub(super) fn run_binding(runtime: &Runtime, binding: &Value, cx: &mut App) -> Result<(), String> {
    if binding["type"] == "command" {
        return command(
            runtime,
            binding["targetId"]
                .as_str()
                .ok_or("The binding target or input is invalid.")?,
            cx,
        );
    }
    let action = binding_action(
        &runtime.content.read(cx).workspace,
        &runtime.ui.read(cx).selected_library_item_id,
        binding,
    )?;
    crate::cues::actions::share_action(runtime, action.clone(), cx);
    super::run(runtime, vec![action], 0, cx);
    Ok(())
}
/// The binding of a received MIDI note or OSC message.
fn bound<'a>(
    workspace: &'a impl orbit_host::WorkspaceRead,
    name: &str,
    payload: &Value,
) -> Option<&'a Value> {
    workspace["triggerBindings"].as_array()?.iter().find(|b| {
        if name == "midi-note" {
            b["midi"].is_object()
                && b["midi"]["channel"] == payload["channel"]
                && b["midi"]["pitch"] == payload["pitch"]
        } else {
            b["osc"].is_string() && b["osc"] == payload["address"]
        }
    })
}
fn received(
    runtime: &Runtime,
    midi: bool,
    input: &str,
    from: Option<&str>,
    outcome: &'static str,
    cx: &mut App,
) {
    // An address comes from the network and can fill a whole datagram.
    let input: String = input.chars().take(120).collect();
    let state = cx.global_mut::<Inputs>();
    let last = if midi {
        &mut state.last_midi
    } else {
        &mut state.last_osc
    };
    // The release that follows a press must not hide what the press did.
    if outcome == RELEASED
        && last
            .as_ref()
            .is_some_and(|last| last.input == input && last.outcome != RELEASED)
    {
        return;
    }
    *last = Some(Received {
        input,
        from: from.map(str::to_string),
        at: chrono::Local::now().format("%H:%M:%S").to_string(),
        outcome,
    });
    runtime.status.update(cx, |_, cx| cx.notify());
}
const RELEASED: &str = "automation.bindings.outcome.released";
/// The label and sender of a note or OSC message.
fn describe(name: &str, payload: &Value) -> (String, Option<String>) {
    if name == "midi-note" {
        let label = format!("MIDI {} / {}", payload["channel"], payload["pitch"]);
        (label, None)
    } else {
        (
            payload["address"].as_str().unwrap_or("").to_string(),
            payload["from"].as_str().map(str::to_string),
        )
    }
}
pub fn event(runtime: &Runtime, name: &str, payload: &Value, cx: &mut App) {
    let path = runtime.content.read(cx).workspace_path.clone();
    if name == "midi-input-status" {
        cx.global_mut::<Inputs>().midi_status = payload.clone();
        runtime.output.update(cx, |_, cx| cx.notify());
        return;
    }
    if name == "trigger-input-ignored" {
        let outcome = match payload["reason"].as_str() {
            Some("released") => RELEASED,
            Some("notNote") => "automation.bindings.outcome.notNote",
            _ => "automation.bindings.outcome.malformed",
        };
        let input = payload["input"].as_str().unwrap_or("");
        let midi = payload["source"] == "midi";
        received(runtime, midi, input, payload["from"].as_str(), outcome, cx);
        return;
    }
    if matches!(name, "midi-note" | "osc-message") {
        let learned = learn(runtime, name, payload, cx);
        let outcome = if learned {
            "automation.bindings.outcome.learned"
        } else if bound(&runtime.content.read(cx).workspace, name, payload).is_some() {
            "automation.bindings.outcome.bound"
        } else {
            "automation.bindings.outcome.unbound"
        };
        let (input, from) = describe(name, payload);
        let midi = name == "midi-note";
        received(runtime, midi, &input, from.as_deref(), outcome, cx);
        if learned {
            return;
        }
    }
    let result = match name {
        "midi-note" | "osc-message" => {
            let binding = bound(&runtime.content.read(cx).workspace, name, payload).cloned();
            binding.map_or(Ok(()), |b| run_binding(runtime, &b, cx))
        }
        "trigger-binding-test" if payload["workspacePath"] == path => {
            let binding = runtime.content.read(cx).workspace["triggerBindings"]
                .as_array()
                .and_then(|list| list.iter().find(|b| b["id"] == payload["bindingId"]))
                .cloned();
            binding
                .ok_or_else(|| "The binding target or input is invalid.".to_string())
                .and_then(|b| run_binding(runtime, &b, cx))
        }
        "trigger-bindings-changed" if payload["workspacePath"] == path => {
            if !payload["bindings"].is_array() {
                Err("Invalid trigger bindings event.".into())
            } else {
                runtime.set_workspace_keys(
                    vec![("triggerBindings".into(), payload["bindings"].clone())],
                    cx,
                );
                Ok(())
            }
        }
        _ => Ok(()),
    };
    if let Err(error) = result {
        crate::cues::actions::error(runtime, cx, error);
    }
}
