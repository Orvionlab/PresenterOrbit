use crate::Host;
use crate::{output_playback::PlaybackLayer, AppState};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Instant;

fn matching_source(content: &Value, payload: &Value, layer: PlaybackLayer, asset: &Value) -> bool {
    let (matches_asset, selection) = match layer {
        PlaybackLayer::Music => (content["audioId"] == payload["id"], "audioSelectionId"),
        PlaybackLayer::Media => (
            asset["sourcePath"]
                .as_str()
                .is_some_and(|path| !path.is_empty() && content["backgroundMediaPath"] == path),
            "backgroundSelectionId",
        ),
    };
    crate::is_main_transport_content(content)
        && matches_asset
        && content[selection].as_f64() == payload["selectionId"].as_f64()
        && payload["selectionId"].as_f64().is_some()
}

fn require_duration(content: &Value, layer: PlaybackLayer) -> Result<(), String> {
    let key = match layer {
        PlaybackLayer::Music => "musicPlaybackState",
        PlaybackLayer::Media => "backgroundPlaybackState",
    };
    if let Some(error) = content[key]["error"].as_str() {
        return Err(error.into());
    }
    if !content[key]["duration"]
        .as_f64()
        .is_some_and(|value| value.is_finite() && value > 0.0)
    {
        return Err("Native media duration is not available for seeking.".into());
    }
    Ok(())
}

/// Moves the clock of the live video or audio. The program runs in the output process, so its clock is the one
/// that counts here.
pub(crate) fn seek(app: &Host, state: &AppState, payload: &Value) -> Result<Value, String> {
    let command = match seek_command(app, state, payload) {
        Ok(command) => command,
        Err(error) => {
            return Ok(json!({"ok":false,"status":"invalid-target","changed":false,"error":error}))
        }
    };
    let position = command["position"].clone();
    if let Err(error) = (app.state::<crate::ProgramPlayback>().control)(app, command) {
        return Ok(json!({"ok":false,"status":"error","error":error}));
    }
    if payload["action"] == "restart" {
        let mut resume = payload.clone();
        resume["action"] = json!("play");
        let mut result = play(app, state, &resume)?;
        result["position"] = position;
        return Ok(result);
    }
    let revision = crate::lock_output_snapshot_state(&state.output_snapshot)?.revision;
    let _ = app.emit_to(
        "main",
        "native-output-state-patch",
        json!({"source":"remote","revision":revision,"patch":{}}),
    );
    Ok(
        json!({"ok":true,"status":"applied","changed":true,"revision":revision,"patch":{},"position":position}),
    )
}

/// Resumes the live video or audio. The program is told as well: only a command, not the output scene, starts a
/// clock that has reached its end.
pub(crate) fn play(app: &Host, state: &AppState, payload: &Value) -> Result<Value, String> {
    let result = crate::remote_controls::execute(app, state, "media", payload)?;
    if result["ok"] != true {
        return Ok(result);
    }
    let music = crate::lock_output_snapshot_state(&state.output_snapshot)?
        .cache
        .as_ref()
        .is_some_and(|cached| cached.snapshot["audioId"] == payload["id"]);
    let command = json!({"layer": if music { "music" } else { "media" }, "action": "play"});
    if let Err(error) = (app.state::<crate::ProgramPlayback>().control)(app, command) {
        return Ok(json!({"ok":false,"status":"error","error":error}));
    }
    Ok(result)
}

fn seek_command(app: &Host, state: &AppState, payload: &Value) -> Result<Value, String> {
    let path = crate::active_workspace(state, payload["workspacePath"].clone())?;
    let workspace = {
        let io = crate::lock_workspace_io(state)?;
        io.require_active(&path)?;
        crate::workspace::read_workspace(&path)?
    };
    let snapshot = crate::lock_output_snapshot_state(&state.output_snapshot)?
        .cache
        .as_ref()
        .ok_or("Native output has not accepted a snapshot yet.")?
        .snapshot
        .clone();
    let mut request = payload.clone();
    if payload.get("sourceSeconds").is_some() {
        request["position"] = json!(0);
    }
    let command = crate::remote_media::clock_command(&snapshot, &workspace, &request)?;
    let music = command.layer == PlaybackLayer::Music;
    let clock = (app.state::<crate::ProgramPlayback>().read)(app, &snapshot, music)?;
    if clock.is_null() {
        return Err("No native playback target matches this occurrence.".into());
    }
    if let Some(error) = clock["error"].as_str() {
        return Err(error.into());
    }
    let end = clock["outSeconds"]
        .as_f64()
        .or_else(|| clock["duration"].as_f64())
        .ok_or("Native media duration is not available for seeking.")?;
    let mut position = command.position;
    if let Some(seconds) = payload.get("sourceSeconds") {
        let start = clock["inSeconds"]
            .as_f64()
            .filter(|_| !music)
            .unwrap_or(0.0);
        position = seconds
            .as_f64()
            .filter(|seconds| end > start && (start..=end).contains(seconds))
            .map(|seconds| (seconds - start) / (end - start))
            .ok_or("The position is outside the playable media range.")?;
    }
    let mut command =
        json!({"layer": command.layer.as_str(), "action": "seek", "position": position});
    if !music {
        command["mediaSelectionId"] = clock["selectionId"].clone();
    }
    Ok(command)
}

/// Jumps to a marker of the live video or audio.
pub(crate) fn execute(app: &Host, state: &AppState, payload: &Value) -> Result<Value, String> {
    let mut mutation_started = false;
    let result = apply(app, state, payload, &mut mutation_started);
    match result {
        Ok(value) => Ok(value),
        Err(error) if mutation_started => Ok(json!({"ok":false,"status":"error","error":error})),
        Err(error) => {
            Ok(json!({"ok":false,"status":"invalid-target","changed":false,"error":error}))
        }
    }
}

fn apply(
    app: &Host,
    state: &AppState,
    payload: &Value,
    mutation_started: &mut bool,
) -> Result<Value, String> {
    let path = crate::active_workspace(state, payload["workspacePath"].clone())?;
    let io = crate::lock_workspace_io(state)?;
    io.require_active(&path)?;
    let workspace = crate::workspace::read_workspace(&path)?;
    let mut coordinator = crate::lock_output_snapshot_state(&state.output_snapshot)?;
    let previous_revision = coordinator.revision;
    let snapshot = coordinator
        .cache
        .as_ref()
        .ok_or("Native output has not accepted a snapshot yet.")?
        .snapshot
        .clone();
    let mut request = payload.clone();
    request["action"] = json!("seek");
    request["position"] = json!(0);
    let mut command = crate::remote_media::clock_command(&snapshot, &workspace, &request)?;
    let asset = snapshot["media"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == payload["id"]))
        .ok_or("Playback media is unavailable in the accepted snapshot.")?;
    let ids = crate::main_transport_source_ids(state)?;
    let sources: HashMap<String, Value> = {
        let content = state
            .output_content
            .lock()
            .map_err(|_| "Output state is unavailable.")?;
        ids.into_iter()
            .filter_map(|id| {
                content
                    .get(&id)
                    .filter(|scene| matching_source(scene, payload, command.layer, asset))
                    .map(|scene| (id, scene.clone()))
            })
            .collect()
    };
    if sources.is_empty() {
        return Err("No native playback target matches this occurrence.".into());
    }
    let duration = source_duration(&crate::media_metadata::probe(&asset["sourcePath"])?)?;
    let mut automation = state
        .native_automation
        .lock()
        .map_err(|_| "Native automation state is unavailable.")?;
    let marker = if payload["action"] == "marker" {
        let id = payload["markerId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Playback marker id is required.")?;
        let path = asset["sourcePath"]
            .as_str()
            .ok_or("Playback marker path is required.")?;
        Some(automation.marker_jump_target(
            path,
            &payload["selectionId"],
            command.layer.as_str(),
            id,
        )?)
    } else {
        None
    };
    let mut marker_iteration = 0;
    {
        let mut playback = state
            .output_playback
            .lock()
            .map_err(|_| "Output playback state is unavailable.")?;
        let now = Instant::now();
        for (id, content) in &sources {
            playback.set_duration(id, command.layer, duration, now);
            let canonical = playback.canonical_content(id, content, now);
            require_duration(&canonical, command.layer)?;
            if let Some((_, seconds)) = marker {
                let (position, iteration) = marker_position(&canonical, command.layer, seconds)?;
                command.position = position;
                marker_iteration = iteration;
            }
        }
    }
    let targets = sources.keys().cloned().collect::<Vec<_>>();
    *mutation_started = true;
    let mut mutation =
        crate::apply_playback_command_to_target_sources(state, command, &targets, None)?;
    let changed = mutation.changed;
    let revision =
        crate::anchor_native_playback_revision(&mut coordinator, mutation.targeted, changed);
    crate::propagate_playback_source_mutation(state, command, changed, &mut mutation.payloads)?;
    crate::mark_native_playback_propagated(&mut coordinator, revision);
    let marker_event = marker.map(|(index, _)| automation.jump_marker(index, marker_iteration));
    drop(automation);
    let revision = coordinator.revision;
    drop(coordinator);
    if let Some(event) = marker_event {
        app.emit_to("main", "automation-due", event)
            .map_err(|error| error.to_string())?;
    }
    let _ = app.emit_to(
        "main",
        "native-output-state-patch",
        json!({"source":"remote","revision":revision,"patch":{}}),
    );
    let mut response = json!({"ok":true,"status":"applied","changed":revision != previous_revision,"revision":revision,"patch":{}});
    if let Some((_, seconds)) = marker {
        response["markerTimeSeconds"] = json!(seconds);
    }
    Ok(response)
}

fn source_duration(metadata: &Value) -> Result<f64, String> {
    metadata["durationSeconds"]
        .as_f64()
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .ok_or_else(|| "Native media metadata has no measured duration for seeking.".into())
}

fn marker_position(
    content: &Value,
    layer: PlaybackLayer,
    seconds: f64,
) -> Result<(f64, u64), String> {
    let key = if layer == PlaybackLayer::Music {
        "musicPlaybackState"
    } else {
        "backgroundPlaybackState"
    };
    let clock = &content[key];
    let start = if layer == PlaybackLayer::Media {
        content["backgroundTransport"]["inSeconds"]
            .as_f64()
            .unwrap_or(0.0)
    } else {
        0.0
    };
    let end = clock["outSeconds"]
        .as_f64()
        .or_else(|| clock["duration"].as_f64())
        .ok_or("Native media duration is unavailable.")?;
    if !seconds.is_finite() || seconds < start || seconds > end || seconds == end || end <= start {
        return Err("Playback marker is outside the playable media range.".into());
    }
    Ok((
        (seconds - start) / (end - start),
        clock["loopIteration"]
            .as_u64()
            .ok_or("Native media loop iteration is unavailable.")?,
    ))
}
