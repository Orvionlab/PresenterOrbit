//! HTTP stays in the UI host. Deferred remote commands join the same action runner as local controls.
use crate::services::entries;
use crate::state::runtime::Runtime;
use gpui::{App, AppContext};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
fn report(runtime: &Runtime, request: &Value, result: Result<(), String>, cx: &mut App) {
    if !request["requestId"].is_string() {
        if let Err(error) = result {
            crate::cues::actions::error(runtime, cx, error);
        }
        return;
    }
    let status = match (&result, request["command"].as_str()) {
        (Err(_), _) => "error",
        (
            Ok(()),
            Some(
                "audienceLook"
                | "stageLayout"
                | "timerDefinition"
                | "messageDefinition"
                | "presentationDefinition"
                | "libraryCue"
                | "playlistCue"
                | "announcement",
            ),
        ) => "applied",
        (Ok(()), _) if request["completion"] == true => "completed",
        (Ok(()), _) => "dispatched",
    };
    let mut answer = json!({"requestId":request["requestId"],"workspacePath":request["workspacePath"],"status":status});
    if let Err(error) = result {
        answer["error"] = json!(error);
    }
    let (host, runtime) = (runtime.host.clone(), runtime.clone());
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move { host.invoke("reportRemoteCommandResult", vec![answer]) })
            .await;
        if let Err(error) = result {
            cx.update(|cx| crate::cues::actions::error(&runtime, cx, error));
        }
    })
    .detach();
}
pub fn action(
    workspace: &impl orbit_host::WorkspaceRead,
    request: &Value,
) -> Result<Value, String> {
    let command = request["command"]
        .as_str()
        .ok_or("Unsupported remote command.")?;
    if request["action"] == "clear" {
        let layer = match command {
            "message" => Some("messages"),
            "videoInput" => Some("video-input"),
            _ => None,
        };
        if let Some(layer) = layer {
            return Ok(
                json!({"id":uuid::Uuid::new_v4().to_string(),"type":"clear","targetLayer":layer}),
            );
        }
    }
    let id = request["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("A target id is required.")?;
    let (kind, field) = match command {
        "macro" => ("macro", "macros"),
        "prop" => ("prop", "props"),
        "message" => ("message", "messages"),
        "stageLayout" => ("stage", "stageLayouts"),
        "clearGroup" => ("clear-group", "clearGroups"),
        "audienceLook" => ("audience-look", "audienceLooks"),
        "audioInput" => ("audio-input", "audioInputs"),
        "videoInput" => ("video-input", "videoInputs"),
        _ => return Err("Unsupported remote command.".into()),
    };
    if !entries(&workspace[field]).iter().any(|v| v["id"] == id) {
        return Err("Target is unavailable in the active workspace.".into());
    }
    let mut action = json!({"id":uuid::Uuid::new_v4().to_string(),"type":kind,"targetId":id});
    if command == "audioInput" {
        let details = ["behaviorMode", "levelDb"]
            .into_iter()
            .filter_map(|key| {
                request
                    .get(key)
                    .map(|value| (key.to_string(), value.clone()))
            })
            .collect::<serde_json::Map<_, _>>();
        action["details"] = Value::Object(details);
    }
    if command == "stageLayout" {
        let screen = request["screenId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Stage screen is unavailable in the active workspace.")?;
        action["details"] = json!({"assignments":[{"screen":screen,"layout":id}]});
    }
    if matches!(command, "prop" | "message") {
        let operation = request["action"]
            .as_str()
            .ok_or("Show or clear is required.")?;
        if !matches!(operation, "show" | "clear") {
            return Err("Show or clear is required.".into());
        }
        action["value"] = json!(operation);
        if command == "prop" {
            action["details"] = request["values"].clone();
        } else {
            action["details"] = json!({"tokenValues":request["tokenValues"]});
        }
    }
    Ok(action)
}
/// Set while a command of a linked computer runs, which must not be sent back.
#[derive(Default)]
pub struct Suppressed(pub bool);
impl gpui::Global for Suppressed {}
pub fn event(runtime: &Runtime, request: &Value, cx: &mut App) {
    cx.default_global::<Suppressed>().0 = request["linked"] == true;
    dispatch(runtime, request, cx);
    cx.default_global::<Suppressed>().0 = false;
}
fn dispatch(runtime: &Runtime, request: &Value, cx: &mut App) {
    let command = request["command"].as_str().unwrap_or("");
    if matches!(
        command,
        "nextSlide" | "previousSlide" | "nextItem" | "previousItem" | "clearAll"
    ) {
        let result = super::inputs::command(runtime, command, cx);
        report(runtime, request, result, cx);
        return;
    }
    if command == "clearLayer" {
        let result = request["layer"]
            .as_str()
            .filter(|s| {
                [
                    "slide",
                    "media",
                    "music",
                    "props",
                    "messages",
                    "announcements",
                    "videoInput",
                ]
                .contains(s)
            })
            .ok_or_else(|| "A valid layer is required.".to_string())
            .map(|layer| crate::cues::actions::clear(runtime, layer, cx));
        report(runtime, request, result, cx);
        return;
    }
    let path = runtime.content.read(cx).workspace_path.clone();
    if matches!(command, "announcement" | "focus" | "screens") {
        let result = if path.is_empty() || request["workspacePath"] != path {
            Err("The remote command belongs to a different workspace.".into())
        } else {
            match command {
                "announcement" => super::announcements::remote(runtime, request, cx),
                "focus" => {
                    let mut result = Ok(());
                    runtime.edit_ui(cx, |content, ui| {
                        result = crate::collections::selection::focus(content, ui, request);
                    });
                    result
                }
                _ => {
                    crate::output::windows::mutate_config(
                        runtime,
                        json!({"type": "setGroupEnabled", "screenType": request["screenType"], "enabled": request["enabled"]}),
                        cx,
                    );
                    Ok(())
                }
            }
        };
        report(runtime, request, result, cx);
        return;
    }
    if request["workspacePath"] != path || path.is_empty() || !request["requestId"].is_string() {
        report(
            runtime,
            request,
            Err("A remote request and current workspace identity are required.".into()),
            cx,
        );
        return;
    }
    if command == "macro" {
        macro_run(runtime, request, cx);
        return;
    }
    if command == "timelineAction" {
        super::run(runtime, vec![request["action"].clone()], 0, cx);
        report(runtime, request, Ok(()), cx);
        return;
    }
    if command == "playlistHeader" {
        let actions = entries(&runtime.content.read(cx).workspace["playlist"])
            .into_iter()
            .find(|playlist| playlist["id"] == request["playlistId"])
            .and_then(|playlist| {
                entries(&playlist["items"])
                    .into_iter()
                    .find(|entry| entry["id"] == request["playlistEntryId"])
            })
            .map(|entry| entries(&entry["actions"]));
        let result = actions
            .map(|actions| super::run(runtime, actions, 0, cx))
            .ok_or_else(|| "The playlist header is unavailable in the active workspace.".into());
        report(runtime, request, result, cx);
        return;
    }
    if command == "audienceLook" {
        let look = entries(&runtime.content.read(cx).workspace["audienceLooks"])
            .into_iter()
            .find(|look| look["id"] == request["id"]);
        let result = look
            .ok_or_else(|| "Audience Look is unavailable in the active workspace.".to_string())
            .and_then(|look| {
                let configs = crate::output::looks::screen_configs(runtime, cx)?;
                crate::output::looks::activate(runtime, &configs, &look, cx)
            });
        report(runtime, request, result, cx);
        return;
    }
    if matches!(command, "timerDefinition" | "messageDefinition") {
        definitions(runtime, request, cx);
        return;
    }
    if command == "presentationDefinition" {
        presentation(runtime, request, cx);
        return;
    }
    if matches!(command, "libraryCue" | "playlistCue") {
        let result = announcement_cue(runtime, request, cx);
        report(runtime, request, result, cx);
        return;
    }
    if command == "stageLayout" {
        let screen = request["screenId"].as_str().unwrap_or("");
        let output = runtime.output.read(cx);
        if output
            .snapshot
            .as_ref()
            .is_none_or(|s| s["screenConfig"][screen]["type"] != "stage")
        {
            report(
                runtime,
                request,
                Err("Stage screen is unavailable in the active workspace.".into()),
                cx,
            );
            return;
        }
    }
    match action(&runtime.content.read(cx).workspace, request) {
        Ok(action) => {
            let (runtime, request) = (runtime.clone(), request.clone());
            super::run_reporting(&runtime.clone(), vec![action], 0, cx, move |result, cx| {
                report(&runtime, &request, result, cx)
            });
        }
        Err(error) => report(runtime, request, Err(error), cx),
    }
}
pub fn macro_plan(
    workspace: &impl orbit_host::WorkspaceRead,
    id: &str,
) -> Result<Vec<(Duration, Value)>, String> {
    fn expand(
        workspace: &impl orbit_host::WorkspaceRead,
        actions: &[Value],
        base: Duration,
        depth: u32,
        plan: &mut Vec<(Duration, Value)>,
    ) -> Result<(), String> {
        if depth > super::runner::MAX_DEPTH {
            return Err("Automation nesting depth limit of 8 was exceeded.".into());
        }
        for action in actions.iter().filter(|a| a["enabled"] != false) {
            let delay = match &action["delaySeconds"] {
                Value::Null => Some(Duration::ZERO),
                seconds => seconds
                    .as_f64()
                    .and_then(|v| Duration::try_from_secs_f64(v).ok()),
            }
            .and_then(|delay| base.checked_add(delay))
            .filter(|total| Instant::now().checked_add(*total).is_some())
            .ok_or("automation.macros.delayInvalid")?;
            if action["type"] == "macro" {
                let macros = entries(&workspace["macros"]);
                let target = macros
                    .iter()
                    .find(|m| m["id"] == action["targetId"])
                    .ok_or("Macro is unavailable in the active workspace.")?;
                expand(
                    workspace,
                    &entries(&target["actions"]),
                    delay,
                    depth + 1,
                    plan,
                )?;
            } else {
                let mut action = action.clone();
                action["delaySeconds"] = json!(0);
                plan.push((delay, action));
            }
        }
        Ok(())
    }
    let macros = entries(&workspace["macros"]);
    let target = macros
        .iter()
        .find(|m| m["id"] == id)
        .ok_or("Macro is unavailable in the active workspace.")?;
    let mut plan = Vec::new();
    expand(
        workspace,
        &entries(&target["actions"]),
        Duration::ZERO,
        0,
        &mut plan,
    )?;
    if plan.is_empty() {
        return Err("Macro has no enabled actions.".into());
    }
    Ok(plan)
}
fn macro_run(runtime: &Runtime, request: &Value, cx: &mut App) {
    let plan = match macro_plan(
        &runtime.content.read(cx).workspace,
        request["id"].as_str().unwrap_or(""),
    ) {
        Ok(p) => p,
        Err(e) => {
            report(runtime, request, Err(e), cx);
            return;
        }
    };
    report(runtime, request, Ok(()), cx);
    let (runtime, mut request) = (runtime.clone(), request.clone());
    let path = runtime.content.read(cx).workspace_path.clone();
    let load = runtime.content.read(cx).load_generation;
    cx.spawn(async move |cx| {
        // Actions that fall due together run as one list, so they keep their order.
        let mut batches: Vec<(Duration, Vec<Value>)> = Vec::new();
        for (delay, action) in plan {
            match batches.iter_mut().find(|(at, _)| *at == delay) {
                Some((_, actions)) => actions.push(action),
                None => batches.push((delay, vec![action])),
            }
        }
        let jobs = batches.into_iter().map(|(delay, actions)| {
            let (runtime, cx, path) = (runtime.clone(), cx.clone(), path.clone());
            async move {
                if !delay.is_zero() {
                    cx.background_executor().timer(delay).await;
                }
                let (sender, answer) = futures::channel::oneshot::channel();
                cx.update(|cx| {
                    if runtime.content.read(cx).workspace_path != path
                        || runtime.content.read(cx).load_generation != load
                    {
                        let _ = sender.send(Err(
                            "Workspace changed before the delayed action ran.".to_string(),
                        ));
                        return;
                    }
                    super::run_reporting(&runtime, actions, 0, cx, move |result, _| {
                        let _ = sender.send(result);
                    });
                });
                answer
                    .await
                    .map_err(|_| "The automation completion worker stopped.".to_string())?
            }
        });
        let results = futures::future::join_all(jobs).await;
        let errors = results
            .into_iter()
            .filter_map(Result::err)
            .collect::<Vec<_>>();
        request["completion"] = json!(true);
        let result = if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        };
        cx.update(|cx| report(&runtime, &request, result, cx));
    })
    .detach();
}
/// The host sends the cues of presentations that play on the announcements layer.
fn announcement_cue(runtime: &Runtime, request: &Value, cx: &mut App) -> Result<(), String> {
    use crate::cues::model;
    if runtime.output.read(cx).committed_revision == 0 {
        return Err("The output is not ready.".into());
    }
    let content = runtime.content.read(cx);
    let text = |field: &str| request[field].as_str().unwrap_or_default();
    let item = content
        .items
        .get(text("presentationId"))
        .cloned()
        .ok_or("Presentation is unavailable.")?;
    let (playlist, entry, arrangement) = if request["command"] == "playlistCue" {
        let entry = content
            .playlist(text("playlistId"))
            .and_then(|playlist| {
                playlist.entries.iter().find(|entry| {
                    entry.id == text("playlistEntryId")
                        && (entry.item_id == item.id || entry.linked_item_id == item.id)
                })
            })
            .ok_or("Playlist occurrence is unavailable.")?;
        (
            text("playlistId").to_string(),
            entry.id.clone(),
            model::existing_arrangement_id(&item.value, &entry.arrangement_id).to_string(),
        )
    } else {
        let arrangement = request["arrangementId"]
            .as_str()
            .unwrap_or_else(|| model::selected_arrangement_id(&item.value));
        (String::new(), String::new(), arrangement.to_string())
    };
    let document = model::DocumentSeed {
        item,
        playlist,
        entry,
        arrangement,
    }
    .resolve()?;
    let index = document
        .cues
        .iter()
        .position(|cue| {
            cue["id"] == request["slideId"]
                && cue["arrangementInstanceId"] == request["cueInstanceId"]
                && cue["disabled"] != true
        })
        .ok_or("The requested cue is unavailable. Refresh the remote.")?;
    if request["linked"] == true
        && super::announcements::follow(runtime, &document, &document.cues[index], cx)
    {
        return Ok(());
    }
    crate::cues::actions::take(runtime, &document, index, false, false, cx);
    Ok(())
}
fn presentation(runtime: &Runtime, request: &Value, cx: &mut App) {
    let operation = match request["destination"].as_str() {
        Some(destination) => crate::cues::flow::set_destination(destination),
        None => json!({"type":"setOperatorNotes","operatorNotes":request["operatorNotes"]}),
    };
    let id = request["id"].as_str().unwrap_or_default();
    let saved = crate::cues::actions::mutate_checked(runtime, id, operation, cx);
    let (runtime, request) = (runtime.clone(), request.clone());
    cx.spawn(async move |cx| {
        let result = saved
            .await
            .map(|_| ())
            .ok_or_else(|| "The presentation could not be saved.".to_string());
        cx.update(|cx| report(&runtime, &request, result, cx));
    })
    .detach();
}
fn definitions(runtime: &Runtime, request: &Value, cx: &mut App) {
    let (runtime, request) = (runtime.clone(), request.clone());
    let path = runtime.content.read(cx).workspace_path.clone();
    let original = runtime.content.read(cx).workspace.clone();
    cx.spawn(async move |cx| {
        let result = if request["command"] == "timerDefinition" {
            super::save::mutation(
                &runtime,
                cx,
                "mutateCountdownTimers",
                json!({"type":"update","timerId":request["id"],"patch":request["patch"]}),
            )
            .await
            .map(|_| ())
        } else {
            let mut messages = entries(&original["messages"]);
            match messages.iter_mut().find(|m| m["id"] == request["id"]) {
                Some(message) => {
                    if let Some(text) = request["text"].as_str() {
                        message["text"] = json!(text);
                    }
                    if let Some(values) = request.get("tokenValues") {
                        if !values
                            .as_object()
                            .is_some_and(|values| values.values().all(Value::is_string))
                        {
                            return cx.update(|cx| {
                                report(
                                    &runtime,
                                    &request,
                                    Err("Message token values must be a string map.".into()),
                                    cx,
                                )
                            });
                        }
                        let mut tokens = message["tokenValues"]
                            .as_object()
                            .cloned()
                            .unwrap_or_default();
                        tokens.extend(values.as_object().cloned().unwrap_or_default());
                        message["tokenValues"] = Value::Object(tokens);
                    }
                    let patch = json!({"messages":messages});
                    super::save::content(&runtime, cx, patch).await.map(|_| ())
                }
                None => Err("Message is unavailable in the active workspace.".into()),
            }
        };
        cx.update(|cx| {
            let result = if runtime.content.read(cx).workspace_path != path {
                Err("The workspace changed during the remote command.".into())
            } else {
                result
            };
            if result.is_ok() && request["linked"] != true {
                let kind = if request["command"] == "timerDefinition" {
                    "timer-definition"
                } else {
                    "message-definition"
                };
                let action = json!({"type":kind,"targetId":request["id"]});
                crate::cues::actions::share_action(&runtime, action, cx);
            }
            report(&runtime, &request, result, cx);
        });
    })
    .detach();
}
