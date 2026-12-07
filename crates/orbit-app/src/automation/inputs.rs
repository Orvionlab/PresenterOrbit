//! MIDI trigger events are consumed by the controller. MIDI I/O stays in the host.
use crate::state::runtime::Runtime;
use gpui::{App, AppContext, Global};
use serde_json::{json, Value};
#[derive(Default)]
pub struct Inputs {
    midi: bool,
    pub midi_status: Value,
}
impl Global for Inputs {}
pub struct Commands {
    pub window: gpui::AnyWindowHandle,
    pub commands: crate::keys::Commands,
}
impl Global for Commands {}
pub fn start(runtime: &Runtime, cx: &mut App) {
    cx.set_global(Inputs::default());
    let runtime = runtime.clone();
    cx.observe(&runtime.content.clone(), move |_, cx| {
        synchronize(&runtime, cx)
    })
    .detach();
}
fn synchronize(runtime: &Runtime, cx: &mut App) {
    let required = runtime.content.read(cx).workspace["triggerBindings"]
        .as_array()
        .is_some_and(|list| {
            list.iter()
                .any(|b| b["midi"].is_object() && b["targetId"].is_string())
        });
    let state = cx.global_mut::<Inputs>();
    if state.midi == required {
        return;
    }
    state.midi = required;
    let (host, runtime) = (runtime.host.clone(), runtime.clone());
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(
                async move { host.invoke("setMidiInputEnabled", vec![json!(required)]) },
            )
            .await;
        if let Err(error) = result {
            cx.update(|cx| crate::cues::actions::error(&runtime, cx, error));
        }
    })
    .detach();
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
pub fn binding_action(workspace: &Value, selected: &str, binding: &Value) -> Result<Value, String> {
    let kind = binding["type"]
        .as_str()
        .ok_or("The binding target or input is invalid.")?;
    let target = binding["targetId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("The binding target or input is invalid.")?;
    if matches!(kind, "cue" | "group") {
        let items = workspace["library"]
            .as_array()
            .ok_or("The binding target or input is invalid.")?;
        let item = items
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
    super::run(runtime, vec![action], 0, cx);
    Ok(())
}
pub fn dispatch_note(
    workspace: &Value,
    note: &Value,
    mut run: impl FnMut(&Value) -> Result<(), String>,
) -> Result<(), String> {
    if let Some(binding) = workspace["triggerBindings"].as_array().and_then(|list| {
        list.iter().find(|b| {
            b["midi"].is_object()
                && b["midi"]["channel"] == note["channel"]
                && b["midi"]["pitch"] == note["pitch"]
        })
    }) {
        run(binding)?;
    }
    Ok(())
}
pub fn event(runtime: &Runtime, name: &str, payload: &Value, cx: &mut App) {
    let path = runtime.content.read(cx).workspace_path.clone();
    if name == "midi-input-status" {
        cx.global_mut::<Inputs>().midi_status = payload.clone();
        runtime.output.update(cx, |_, cx| cx.notify());
        return;
    }
    let result = match name {
        "midi-note" => {
            let workspace = runtime.content.read(cx).workspace.clone();
            dispatch_note(&workspace, payload, |binding| {
                run_binding(runtime, binding, cx)
            })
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
                runtime.content.update(cx, |content, cx| {
                    std::sync::Arc::make_mut(&mut content.workspace)["triggerBindings"] =
                        payload["bindings"].clone();
                    cx.notify();
                });
                Ok(())
            }
        }
        _ => Ok(()),
    };
    if let Err(error) = result {
        crate::cues::actions::error(runtime, cx, error);
    }
}
