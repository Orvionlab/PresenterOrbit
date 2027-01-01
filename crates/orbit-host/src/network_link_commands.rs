use crate::Host;
use std::{fs, io::Write, path::PathBuf};

use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::{network_link, AppState};

const SETTINGS_FILE: &str = "network-link.json";
const MAX_SETTINGS_BYTES: u64 = 64 * 1024;
const METHODS: [&str; 4] = [
    "getNetworkLinkSettings",
    "saveNetworkLinkSettings",
    "getNetworkLinkStatus",
    "sendNetworkLinkCue",
];

pub fn handles(method: &str) -> bool {
    METHODS.contains(&method)
}

pub(crate) fn save(
    app: &Host,
    state: &crate::AppState,
    settings: network_link::NetworkLinkSettings,
) -> Result<network_link::NetworkLinkSettings, String> {
    update_settings(app, state, |_| Ok(settings))
}

pub(crate) fn update_settings(
    app: &Host,
    state: &crate::AppState,
    update: impl FnOnce(
        network_link::NetworkLinkSettings,
    ) -> Result<network_link::NetworkLinkSettings, String>,
) -> Result<network_link::NetworkLinkSettings, String> {
    let mut link = state
        .network_link
        .lock()
        .map_err(|_| "Network Link state is unavailable.")?;
    let settings = network_link::validate_settings(update(link.settings())?)?;
    write_settings_file(&settings_path(app)?, &settings)?;
    link.configure(settings.clone())?;
    Ok(settings)
}

pub fn load(app: &Host, state: &AppState) -> Result<(), String> {
    let settings = read_settings_file(&settings_path(app)?)?;
    state
        .network_link
        .lock()
        .map_err(|_| "Network Link state is unavailable.")?
        .configure(settings)
}

pub fn run(app: &Host, state: &AppState, method: &str, args: &[Value]) -> Result<Value, String> {
    match method {
        "getNetworkLinkSettings" => encode(
            state
                .network_link
                .lock()
                .map_err(|_| "Network Link state is unavailable.")?
                .settings(),
        ),
        "saveNetworkLinkSettings" => {
            let settings = decode::<network_link::NetworkLinkSettings>(argument(args, 0)?)?;
            let settings = save(app, state, settings)?;
            encode(settings)
        }
        "getNetworkLinkStatus" => encode(
            state
                .network_link
                .lock()
                .map_err(|_| "Network Link state is unavailable.")?
                .status()?,
        ),
        "sendNetworkLinkCue" => {
            let link_enabled = state
                .network_link
                .lock()
                .map_err(|_| "Network Link state is unavailable.")?
                .can_send();
            if !link_enabled {
                return Ok(json!({"queued": false}));
            }
            let requested_path = argument(args, 0)?.clone();
            let cue = decode::<network_link::NetworkLinkCue>(argument(args, 1)?)?;
            let path = crate::active_workspace(state, requested_path)?;
            let workspace_io = crate::lock_workspace_io(state)?;
            workspace_io.require_active(&path)?;
            let workspace = crate::workspace::read_workspace(&path)?;
            network_link::map_cue(&workspace, &path, cue.clone())?;
            let mut link = state
                .network_link
                .lock()
                .map_err(|_| "Network Link state is unavailable.")?;
            if !link.can_send() {
                return Ok(json!({"queued": false}));
            }
            link.send(cue)
        }
        _ => Err("Unknown Network Link operation.".into()),
    }
}

/// Repeats the slide on air and its builds on the linked computers.
pub(crate) fn share_live_slide(app: &Host) -> Result<(), String> {
    share(app, |_, _| Ok(()))
}

/// Runs the action of this cue, on the timeline on air, on the linked computers.
pub(crate) fn share_timeline_action(app: &Host, cue_id: &str) -> Result<(), String> {
    share(app, |snapshot, cue| {
        let index = snapshot["liveItem"]["timeline"]["cues"]
            .as_array()
            .and_then(|cues| cues.iter().position(|cue| cue["id"] == cue_id))
            .ok_or("The timeline changed before its action reached the linked computers.")?;
        if let Some(cue) = cue.as_object_mut() {
            cue.remove("buildStep");
            cue.insert("timelineAction".into(), json!(index));
        }
        Ok(())
    })
}

/// Repeats an operator's action, such as a macro or media, on the linked computers.
pub(crate) fn share_action(app: &Host, workspace: &str, action: &Value) -> Result<(), String> {
    let state = app.state::<AppState>();
    if !can_send(state)? {
        return Ok(());
    }
    let path = json!(workspace);
    send_action(app, state, &path, &read(state, &path)?, action)
}

fn send_action(
    app: &Host,
    state: &AppState,
    path: &Value,
    workspace: &crate::workspace_document::WorkspaceDocument,
    action: &Value,
) -> Result<(), String> {
    let mut action = std::borrow::Cow::Borrowed(action);
    if action["type"] == "stage-layout" {
        let output = crate::lock_output_snapshot_state(&state.output_snapshot)?;
        let screens = output
            .cache
            .as_ref()
            .map(|cached| crate::network_link_controls::stage_screen_ids(&cached.snapshot))
            .transpose()?
            .unwrap_or_default();
        let index = screens
            .iter()
            .position(|id| action["screenId"] == id.as_str())
            .ok_or("Network Link stage screen position is unavailable.")?;
        action.to_mut()["screenIndex"] = json!(index);
    }
    if let Some(cue) = crate::network_link_cue::action(workspace, &action)? {
        run(app, state, "sendNetworkLinkCue", &[path.clone(), cue])?;
    }
    Ok(())
}

/// Repeats a command of the web remote or the HTTP API on the linked computers. `result` is the answer of a
/// native command.
pub(crate) fn share_command(app: &Host, payload: &Value, result: &Value) -> Result<(), String> {
    let state = app.state::<AppState>();
    if !can_send(state)? {
        return Ok(());
    }
    let path = state
        .active_workspace
        .lock()
        .map_err(|_| "Workspace state is unavailable.")?
        .clone()
        .ok_or("An active workspace is required.")?;
    let path = json!(path
        .to_str()
        .ok_or("Workspace path must be valid Unicode for Network Link.")?);
    let workspace = read(state, &path)?;
    let (id, operation) = (&payload["id"], payload["action"].as_str());
    let action = match (payload["command"].as_str(), operation) {
        (Some("macro"), _) => json!({"type":"macro","targetId":id}),
        (Some("clearAll"), _) => json!({"type":"clear","targetLayer":"all"}),
        (Some("clearLayer"), _) => json!({"type":"clear","targetLayer":payload["layer"]}),
        (Some("clearGroup"), _) => json!({"type":"clear-group","targetId":id}),
        (Some("message"), Some("clear")) => json!({"type":"clear","targetLayer":"messages"}),
        (Some("message"), _) => json!({
            "type":"message","targetId":id,"details":{"tokenValues":payload["tokenValues"]},
        }),
        (Some("timer"), _) => json!({
            "type":"timer","targetId":id,"value":operation,
            "details":{"incrementSeconds":payload["seconds"]},
        }),
        (Some("prop"), _) => {
            // A remote prop joins the live ones and follows its own auto-clear time.
            let seconds = workspace["props"]
                .as_array()
                .and_then(|props| props.iter().find(|prop| prop["id"] == *id))
                .map_or(&Value::Null, |prop| &prop["autoClearSeconds"]);
            json!({
                "type":"prop","targetId":id,"value":operation,
                "details":{"autoClearEnabled":seconds.is_number(),"autoClearSeconds":seconds},
            })
        }
        (Some("media"), Some("trigger" | "play" | "pause" | "stop")) => {
            json!({"type":"media","targetId":id,"value":operation})
        }
        (Some("media"), Some("seek" | "restart" | "inPoint" | "outPoint")) => {
            json!({"type":"media","targetId":id,"value":"seek","position":result["position"]})
        }
        (Some("stageLayout"), _) => {
            json!({"type":"stage-layout","targetId":id,"screenId":payload["screenId"]})
        }
        (Some("stageMessage"), _) => {
            json!({"type":"stage-message","value":operation,"text":payload["text"]})
        }
        (Some("ticker"), _) => json!({
            "type":"ticker","targetId":id,"value":payload["type"],"seconds":payload["seconds"],
        }),
        (Some("capture"), Some("start")) => {
            json!({"type":"capture","targetId":id,"value":"start"})
        }
        (Some("capture"), _) => {
            let preset = &result["captureStatus"]["presetId"];
            if preset.as_str().is_none_or(str::is_empty) {
                return Ok(());
            }
            json!({"type":"capture","targetId":preset,"value":"stop"})
        }
        (Some("media"), Some("previous" | "next")) => json!({
            "type":"media","targetId":result["patch"]["audioId"],"libraryId":payload["playlistId"],"value":"trigger",
        }),
        _ => return Ok(()),
    };
    send_action(app, state, &path, &workspace, &action)?;
    if payload["command"] == "media" && payload["action"] == "restart" {
        let play = json!({"type":"media","targetId":id,"value":"play"});
        send_action(app, state, &path, &workspace, &play)?;
    }
    Ok(())
}

fn can_send(state: &AppState) -> Result<bool, String> {
    Ok(state
        .network_link
        .lock()
        .map_err(|_| "Network Link state is unavailable.")?
        .can_send())
}

fn read(
    state: &AppState,
    path: &Value,
) -> Result<crate::workspace_document::WorkspaceDocument, String> {
    let path = crate::active_workspace(state, path.clone())?;
    let mut workspace_io = crate::lock_workspace_io(state)?;
    workspace_io.require_active(&path)?;
    crate::remote_controls::cached_workspace(&path, workspace_io.revision(&path))
}

fn share(
    app: &Host,
    edit: impl FnOnce(&Value, &mut Value) -> Result<(), String>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    if !can_send(state)? {
        return Ok(());
    }
    let snapshot = crate::lock_output_snapshot_state(&state.output_snapshot)?
        .cache
        .as_ref()
        .map(|cached| cached.snapshot.clone())
        .ok_or("Native output has not accepted a snapshot yet.")?;
    let path = snapshot["playbackWorkspacePath"].clone();
    let workspace = read(state, &path)?;
    if let Some(mut cue) = crate::network_link_cue::cue(&workspace, &snapshot)? {
        edit(&snapshot, &mut cue)?;
        run(app, state, "sendNetworkLinkCue", &[path, cue])?;
    }
    Ok(())
}

fn settings_path(app: &Host) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|path| path.join(SETTINGS_FILE))
        .map_err(|error| error.to_string())
}

fn read_settings_file(path: &std::path::Path) -> Result<network_link::NetworkLinkSettings, String> {
    let contents = match fs::read(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(network_link::NetworkLinkSettings::default())
        }
        Err(error) => return Err(format!("Network Link settings could not be read: {error}")),
    };
    if contents.len() as u64 > MAX_SETTINGS_BYTES {
        return Err("Network Link settings exceed the 64 KiB size limit.".into());
    }
    let settings: network_link::NetworkLinkSettings = serde_json::from_slice(&contents)
        .map_err(|error| format!("Network Link settings are invalid: {error}"))?;
    network_link::validate_settings(settings)
}

fn write_settings_file(
    path: &std::path::Path,
    settings: &network_link::NetworkLinkSettings,
) -> Result<(), String> {
    let folder = path
        .parent()
        .ok_or("Network Link settings path has no parent folder.")?;
    fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec_pretty(settings).map_err(|error| error.to_string())?;
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or("Network Link settings path must have a file name.")?;
    let temporary = folder.join(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        drop(file);
        crate::workspace_sync::replace_file_atomically(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|error| format!("Network Link settings could not be saved: {error}"))
}

fn argument(args: &[Value], index: usize) -> Result<&Value, String> {
    args.get(index)
        .ok_or_else(|| format!("Network Link argument {} is required.", index + 1))
}

fn decode<T: DeserializeOwned>(value: &Value) -> Result<T, String> {
    serde_json::from_value(value.clone())
        .map_err(|error| format!("Invalid Network Link request: {error}"))
}

fn encode(value: impl serde::Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}
