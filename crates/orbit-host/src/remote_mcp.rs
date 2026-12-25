use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use super::{
    command_result, current_status, execute_command, remote_pro7::password_matches, Host,
    HttpRequest, SharedState,
};
use crate::mcp_actions::{actions, Access, COLLECTIONS};
use crate::mcp_setup::Client;

#[path = "remote_mcp_edit.rs"]
mod edit;
#[path = "remote_mcp_motion.rs"]
mod motion;
#[path = "remote_mcp_lyrics.rs"]
mod songs;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Settings {
    pub enabled: bool,
    pub permissions: ClientPermissions,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ClientPermissions {
    claude: Permissions,
    codex: Permissions,
    antigravity: Permissions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Permissions {
    read_status: bool,
    read_catalog: bool,
    create_presentations: bool,
    manage_playlists: bool,
    edit_content: bool,
    control_live: bool,
    configure_outputs: bool,
}

impl ClientPermissions {
    fn read_only() -> Self {
        let read = Permissions {
            read_status: true,
            read_catalog: true,
            ..Permissions::default()
        };
        Self {
            claude: read,
            codex: read,
            antigravity: read,
        }
    }
}

impl Settings {
    pub(super) fn from_value(value: &Value) -> Result<Self, String> {
        let enabled = match value.get("mcpEnabled") {
            Some(flag) => flag.as_bool().ok_or("mcpEnabled must be a boolean.")?,
            None => false,
        };
        let permissions = match value.get("mcpPermissions") {
            // An already active listener must never gain access when switching to per-client grants.
            None if enabled => ClientPermissions::default(),
            None => ClientPermissions::read_only(),
            Some(Value::Object(map)) if map.values().all(Value::is_object) => {
                serde_json::from_value(value["mcpPermissions"].clone())
                    .map_err(|error| format!("Invalid MCP permissions: {error}"))?
            }
            Some(_) => {
                return Err("MCP permissions must be an object of client permissions.".into())
            }
        };
        Ok(Self {
            enabled,
            permissions,
        })
    }
}

pub(super) fn handle(
    app: &Host,
    shared: &Arc<Mutex<SharedState>>,
    request: &HttpRequest,
    address: std::net::SocketAddr,
    session: Uuid,
) -> (u16, Value) {
    let error = |code, message| (code, json!({"error":message}));
    let Ok(keys) = crate::mcp_setup::Keys::read(app) else {
        return error(503, "Local MCP access keys are unavailable.");
    };
    let Ok(state) = shared.lock() else {
        return error(503, "Local MCP settings are unavailable.");
    };
    if !state.settings.mcp.enabled {
        return error(403, "Enable Local MCP in Presenter Orbit.");
    }
    if request.has_origin || request.host != address.to_string() {
        return error(
            403,
            "Local MCP requires a direct connection on this computer.",
        );
    }
    let Some(client) = [Client::Claude, Client::Codex, Client::Antigravity]
        .into_iter()
        .find(|client| {
            let expected = crate::mcp_endpoint::authorization(session, &keys.key(*client));
            password_matches(&request.authorization, &expected)
        })
    else {
        return error(
            401,
            "Presenter Orbit rejected the MCP access key. Reconnect this client.",
        );
    };
    let permissions = &state.settings.mcp.permissions;
    let settings = match client {
        Client::Claude => permissions.claude,
        Client::Codex => permissions.codex,
        Client::Antigravity => permissions.antigravity,
    };
    let activity = Arc::clone(&state.mcp_activity);
    drop(state);
    if let Err(error) = activity.record(app, client) {
        eprintln!("[mcp-activity] {error}");
    }
    if request.method == "POST" && request.path == "/api/v1/mcp/action" {
        return handle_action(app, shared, &settings, &request.body);
    }
    if request.method == "POST"
        && matches!(
            request.path.as_str(),
            "/api/v1/mcp/lyrics/search" | "/api/v1/mcp/lyrics/get"
        )
    {
        if !settings.read_catalog {
            return error(
                403,
                "Reading the workspace catalog is disabled in Local MCP settings.",
            );
        }
        let result = if request.path.ends_with("/search") {
            songs::search(app, shared, &request.body)
        } else {
            songs::get(app, shared, &request.body)
        };
        return match result {
            Ok(value) => (200, value),
            Err(message) => error(400, &message),
        };
    }
    if request.path == "/api/v1/mcp/presentations" && request.method == "POST" {
        if !settings.create_presentations {
            return error(
                403,
                "Creating presentations is disabled in Local MCP settings.",
            );
        }
        return match create_presentation(app, shared, settings.read_catalog, &request.body) {
            Ok(result) => (201, result),
            Err(message) => error(400, &message),
        };
    }
    if request.method == "POST"
        && matches!(
            request.path.as_str(),
            "/api/v1/mcp/playlists" | "/api/v1/mcp/playlists/delete"
        )
    {
        if !settings.manage_playlists {
            return error(403, "Managing playlists is disabled in Local MCP settings.");
        }
        let create = request.path == "/api/v1/mcp/playlists";
        return match mutate_playlist(app, &request.body, create) {
            Ok(result) => (if create { 201 } else { 200 }, result),
            Err(message) => error(400, &message),
        };
    }
    if request.method != "GET" {
        return error(405, "Local MCP accepts read requests only.");
    }
    let field = match request.path.as_str() {
        "/api/v1/mcp/status" => {
            if !settings.read_status {
                return error(
                    403,
                    "Reading live status is disabled in Local MCP settings.",
                );
            }
            let status = current_status(app, shared);
            return (
                200,
                json!({
                    "workspaceOpen":status["workspacePath"].is_string(),
                    "updatedAt":status["updatedAt"], "presentation":status["presentation"],
                    "livePlaylistId":status["livePlaylistId"], "currentSlide":status["currentSlide"],
                    "outputs":status["outputs"], "layers":status["layers"],
                    "livePropIds":status["livePropIds"], "activeMessage":status["activeMessage"],
                    "activeAudienceLookId":status["activeAudienceLookId"], "liveVideoInputId":status["liveVideoInputId"],
                    "background":status["background"], "audio":status["audio"]
                }),
            );
        }
        "/api/v1/mcp/libraries" => "libraries",
        "/api/v1/mcp/playlists" => "playlists",
        "/api/v1/mcp/themes" => "themes",
        _ => return error(404, "Local MCP route not found."),
    };
    if !settings.read_catalog {
        return error(
            403,
            "Reading the workspace catalog is disabled in Local MCP settings.",
        );
    }
    if field == "themes" {
        return match themes(app) {
            Ok(value) => (200, value),
            Err(message) => error(503, &message),
        };
    }
    match catalog(&current_status(app, shared), field) {
        Ok(value) => (200, value),
        Err(message) => error(503, &message),
    }
}

fn catalog(status: &Value, field: &str) -> Result<Value, String> {
    if let Some(error) = status["controlsError"].as_str() {
        return Err(format!("The workspace catalog is unavailable: {error}"));
    }
    let items = entries(status, field)?
        .iter()
        .map(|item| {
            if field == "libraries" {
                let presentations = entries(item, "presentations")?
                    .iter()
                    .map(|item| {
                        json!({
                            "id":item["id"],"title":item["title"],
                            "arrangementId":item["arrangementId"],
                            "arrangements":item["modern"]["arrangements"]
                        })
                    })
                    .collect::<Vec<_>>();
                return Ok(
                    json!({"id":item["id"],"title":item["title"],"presentations":presentations}),
                );
            }
            let metadata = &item["modern"];
            Ok(json!({
                "id":item["id"], "title":item["title"], "type":metadata["type"],
                "parentId":metadata["parentId"], "entries":entries(metadata, "items")?
            }))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(json!({field: items, "workspaceId": status["workspacePath"].as_str().map(workspace_id)}))
}

fn workspace_id(path: &str) -> String {
    Uuid::new_v5(&Uuid::NAMESPACE_OID, path.as_bytes()).to_string()
}

fn themes(app: &Host) -> Result<Value, String> {
    let state = app.state::<crate::AppState>();
    let path = crate::active_workspace(state, Value::Null)?;
    let path = path.to_str().ok_or("Workspace path is not text.")?;
    let snapshot = app.invoke("readWorkspaceSnapshot", vec![json!(path)])?;
    let themes = entries(&snapshot["workspace"], "themes")?
        .iter()
        .map(|theme| {
            let theme_id = theme["id"].as_str().ok_or("Theme ID is required.")?;
            let layouts = entries(theme, "slides")?
                .iter()
                .map(|layout| {
                    let layout_id = layout["id"]
                        .as_str()
                        .ok_or("Theme layout ID is required.")?;
                    Ok(json!({"id":format!("{theme_id}::{layout_id}"),"name":layout["name"]}))
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(json!({"id":theme_id,"title":theme["title"],"layouts":layouts}))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(json!({"themes":themes,"workspaceId":workspace_id(path)}))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Presentation {
    workspace_id: String,
    title: String,
    library_id: String,
    theme_layout_id: String,
    width: u32,
    height: u32,
    slides: Option<Vec<Slide>>,
    lyric_result_id: Option<String>,
    playlist_id: Option<String>,
    operator_notes: Option<String>,
    arrangement: Option<Value>,
    layer: Option<Layer>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Slide {
    text: String,
    notes: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum Layer {
    Slides,
    Announcements,
}

fn create_presentation(
    app: &Host,
    shared: &Arc<Mutex<SharedState>>,
    read_catalog: bool,
    body: &[u8],
) -> Result<Value, String> {
    let input: Presentation =
        serde_json::from_slice(body).map_err(|error| format!("Invalid presentation: {error}"))?;
    let (path, revision) = workspace_target(app, &input.workspace_id)?;
    let mut mutation = json!({
        "type":"createPresentation", "title":input.title, "libraryId":input.library_id,
        "presentationThemeId":input.theme_layout_id,
        "size":{"width":input.width,"height":input.height},
        "content":"", "splitMode":"line", "splitMarker":"", "splitUnits":1,
    });
    match (input.slides, input.lyric_result_id) {
        (Some(slides), None) => {
            mutation["slideContents"] =
                json!(slides.iter().map(|slide| &slide.text).collect::<Vec<_>>());
            mutation["slideNotes"] =
                json!(slides.iter().map(|slide| &slide.notes).collect::<Vec<_>>());
        }
        (None, Some(id)) => {
            if !read_catalog {
                return Err("Online lyrics require Read workspace catalog.".into());
            }
            if input.arrangement.is_some() {
                return Err("A lyric result generates its own arrangement.".into());
            }
            songs::prepare(app, shared, &id, &mut mutation)?;
        }
        _ => return Err("Supply exactly one of slides or lyricResultId.".into()),
    }
    if let Some(playlist_id) = &input.playlist_id {
        mutation["playlistId"] = json!(playlist_id);
    }
    if let Some(notes) = input.operator_notes {
        mutation["operatorNotes"] = json!(notes);
    }
    if let Some(arrangement) = input.arrangement {
        mutation["arrangement"] = arrangement;
    }
    if matches!(input.layer, Some(Layer::Announcements)) {
        mutation["destination"] = json!("announcements");
    }
    let accepted = app.invoke(
        "mutatePresentationLibrary",
        vec![json!(path), mutation, json!(revision)],
    )?;
    let id = &accepted["createdItemId"];
    let item = entries(&accepted["workspace"], "library")?
        .iter()
        .find(|item| item["id"] == *id)
        .ok_or("The saved presentation is missing from the workspace.")?;
    let result = json!({
        "id": id, "title": item["title"], "libraryId":input.library_id,
        "playlistId": input.playlist_id, "arrangementId":accepted["createdArrangementId"],
        "revision":accepted["revision"]
    });
    let _ = app.emit_to("main", "workspace-mcp-mutated", accepted);
    Ok(result)
}

fn entries<'a>(value: &'a Value, field: &str) -> Result<&'a [Value], String> {
    value[field]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("Presenter Orbit status is missing the {field} catalog."))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreatePlaylist {
    workspace_id: String,
    title: String,
    #[serde(default)]
    entries: Vec<Value>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeletePlaylist {
    workspace_id: String,
    playlist_id: String,
}

fn mutate_playlist(app: &Host, body: &[u8], create: bool) -> Result<Value, String> {
    let (expected_id, mutation) = if create {
        let input: CreatePlaylist = serde_json::from_slice(body)
            .map_err(|error| format!("Invalid playlist creation: {error}"))?;
        (
            input.workspace_id,
            json!({"type":"createWithEntries","baseTitle":input.title,"entries":input.entries}),
        )
    } else {
        let input: DeletePlaylist = serde_json::from_slice(body)
            .map_err(|error| format!("Invalid playlist deletion: {error}"))?;
        (
            input.workspace_id,
            json!({"type":"deletePlaylist","playlistId":input.playlist_id}),
        )
    };
    let (path, revision) = workspace_target(app, &expected_id)?;
    let accepted = app.invoke(
        "mutatePresentationPlaylist",
        vec![json!(path), mutation, json!(revision)],
    )?;
    let result = if create {
        let id = &accepted["createdPlaylistIds"][0];
        let playlist = entries(&accepted["workspace"], "playlist")?
            .iter()
            .find(|playlist| playlist["id"] == *id)
            .ok_or("The saved playlist is missing from the workspace.")?;
        json!({"id":id,"title":playlist["title"],"entries":playlist["items"],"revision":accepted["revision"]})
    } else {
        json!({"id":accepted["deletedPlaylistIds"][0],"revision":accepted["revision"]})
    };
    let _ = app.emit_to("main", "workspace-mcp-mutated", accepted);
    Ok(result)
}

fn workspace_target(app: &Host, expected_id: &str) -> Result<(std::path::PathBuf, u64), String> {
    let state = app.state::<crate::AppState>();
    let path = crate::active_workspace(state, Value::Null)?;
    let path_text = path.to_str().ok_or("Workspace path is not text.")?;
    if expected_id != workspace_id(path_text) {
        return Err("The workspace has changed. Read the current workspace catalog.".into());
    }
    let revision = {
        let mut io = crate::lock_workspace_io(state)?;
        io.require_active(&path)?;
        io.revision(&path)
    };
    Ok((path, revision))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionRequest {
    action: String,
    parameters: Value,
}

fn handle_action(
    app: &Host,
    shared: &Mutex<SharedState>,
    settings: &Permissions,
    body: &[u8],
) -> (u16, Value) {
    let error = |code, message: &str| (code, json!({"error":message}));
    let Ok(request) = serde_json::from_slice::<ActionRequest>(body) else {
        return error(400, "Invalid indexed MCP request.");
    };
    let Some(action) = actions()
        .into_iter()
        .find(|action| action.name == request.action)
    else {
        return error(404, "Unknown indexed MCP action. Use orbit_index.");
    };
    let allowed = match action.access {
        Access::Catalog => settings.read_catalog,
        Access::Status => settings.read_status,
        Access::Edit => settings.edit_content,
        Access::Configure => settings.configure_outputs,
        Access::Live | Access::LiveResult => settings.control_live,
    };
    if !allowed {
        return error(
            403,
            "The required permission is disabled in Local MCP settings.",
        );
    }
    if let Err(message) = action.validate(&request.parameters) {
        return error(400, &message);
    }
    let result = match action.access {
        Access::Catalog | Access::Status => read_action(app, &request.action, &request.parameters),
        Access::LiveResult => {
            let Some(id) = request.parameters["requestId"].as_str() else {
                return error(400, "A request ID is required.");
            };
            return match command_result(app, shared, id) {
                Some(result)
                    if matches!(
                        result["command"].as_str(),
                        Some(
                            "macro"
                                | "message"
                                | "audienceLook"
                                | "audioInput"
                                | "videoInput"
                                | "clearGroup"
                        )
                    ) =>
                {
                    (200, public_command_result(result))
                }
                _ => error(404, "The queued command result is unavailable."),
            };
        }
        Access::Edit | Access::Configure => edit::run(app, &request.action, &request.parameters),
        Access::Live => {
            return live_action(app, shared, &request.action, &request.parameters)
                .unwrap_or_else(|message| error(400, &message))
        }
    };
    match result {
        Ok(value) => (200, value),
        Err(message) => error(400, &message),
    }
}

fn snapshot(app: &Host) -> Result<Value, String> {
    let state = app.state::<crate::AppState>();
    let path = crate::active_workspace(state, Value::Null)?;
    let path = json!(path);
    app.invoke("readWorkspaceSnapshot", vec![path])
}

fn read_action(app: &Host, action: &str, parameters: &Value) -> Result<Value, String> {
    if matches!(
        action,
        "recording.status"
            | "ticker.status"
            | "timer.status"
            | "stage_message.status"
            | "timeline.status"
    ) {
        return show_status(app, action);
    }
    let device_method = match action {
        "audio_input.devices" => Some("listAudioInputDevices"),
        "audio_output.devices" => Some("listAudioOutputDevices"),
        "video_input.cameras" => Some("listCameraDevices"),
        "video_input.ndi_sources" => Some("listNdiSources"),
        _ => None,
    };
    if let Some(method) = device_method {
        return Ok(json!({"items":app.invoke(method, vec![])?}));
    }
    if action == "audio_input.status" {
        return Ok(json!({"inputs":app.invoke("getAudioInputStatus", vec![])?}));
    }
    if action == "screen.displays" {
        let options = app.invoke("getOutputOptions", vec![])?;
        return Ok(json!({"items":entries(&options, "displays")?}));
    }
    let snapshot = snapshot(app)?;
    let workspace = &snapshot["workspace"];
    let path = workspace["workspacePath"]
        .as_str()
        .ok_or("Workspace path is required.")?;
    let mut result = json!({"workspaceId":workspace_id(path),"revision":snapshot["revision"]});
    if action == "motion_background.catalog" {
        result["catalog"] = motion::catalog();
        return Ok(result);
    }
    if action == "motion_background.preset" {
        result["design"] = motion::preset(&parameters["preset"])?;
        return Ok(result);
    }
    if matches!(action, "presentation.cues" | "playlist.cues") {
        let mut cues = read_cues(workspace, action, parameters)?;
        cues["workspaceId"] = result["workspaceId"].take();
        cues["revision"] = result["revision"].take();
        return Ok(cues);
    }
    if matches!(action, "screen.list" | "audio_output.get") {
        let settings = app.invoke("getSettings", vec![])?;
        result["settingsRevision"] = settings["settingsRevision"].clone();
        if action == "screen.list" {
            result["screens"] = crate::effective_workspace_screens(workspace, &settings);
        } else {
            result["audioSettings"] = settings["audioSettings"].clone();
        }
        return Ok(result);
    }
    if action == "workspace.details" {
        result["propFolders"] = json!(entries(workspace, "propFolders")?);
        return Ok(result);
    }
    if action == "media_library.tracks" {
        let bins = crate::remote_media::catalog(workspace)?;
        let playlist = find(
            bins.as_array().ok_or("Media catalog must be an array.")?,
            &parameters["id"],
        )?;
        if playlist["audioPlaylist"] != true {
            return Err("An audio playlist is required.".into());
        }
        result["tracks"] = playlist["items"].clone();
        return Ok(result);
    }
    let (domain, method) = action.split_once('.').ok_or("Invalid catalog action.")?;
    let (_, field, _) = COLLECTIONS
        .iter()
        .find(|(name, _, _)| *name == domain)
        .ok_or("Unknown workspace collection.")?;
    let items = entries(workspace, field)?;
    let backgrounds = domain == "motion_background";
    if method == "list" {
        let offset = parameters["offset"].as_u64().unwrap_or(0);
        let limit = parameters["limit"].as_u64().unwrap_or(25);
        let query = parameters["query"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let title = |item: &Value| {
            item.get("title")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let matching = items
            .iter()
            .filter(|item| !backgrounds || crate::motion_background::is_native_design(item))
            .filter(|item| {
                query.is_empty()
                    || title(item).to_lowercase().contains(&query)
                    || item["id"]
                        .as_str()
                        .is_some_and(|id| id.to_lowercase().contains(&query))
            })
            .collect::<Vec<_>>();
        let total = matching.len() as u64;
        let summaries = matching
            .into_iter()
            .skip(offset.min(total) as usize)
            .take(limit as usize)
            .map(|item| {
                let mut summary = json!({"id":item["id"],"title":title(item)});
                for key in [
                    "type",
                    "folder",
                    "mediaType",
                    "parentId",
                    "libraryId",
                    "motionBackgroundLive",
                ] {
                    if let Some(value) = item.get(key) {
                        summary[key] = value.clone();
                    }
                }
                summary
            })
            .collect::<Vec<_>>();
        result["items"] = json!(summaries);
        result["total"] = json!(total);
        result["nextOffset"] = json!(offset.checked_add(limit).filter(|next| *next < total));
    } else {
        let item = find(items, &parameters["id"])?;
        if backgrounds && !crate::motion_background::is_native_design(item) {
            return Err("Select a native moving background.".into());
        }
        result["item"] = if method == "layout" {
            find(entries(item, "slides")?, &parameters["layoutId"])?.clone()
        } else {
            item.clone()
        };
    }
    Ok(result)
}

fn show_status(app: &Host, action: &str) -> Result<Value, String> {
    let state = app.state::<crate::AppState>();
    let path = crate::active_workspace(state, Value::Null)?;
    let path_text = path.to_str().ok_or("Workspace path is not text.")?;
    let mut result = json!({"workspaceId":workspace_id(path_text)});
    if action == "recording.status" {
        result["captureStatus"] = crate::capture_commands::capture_status(state)?;
    } else if action == "ticker.status" {
        result["ticker"] = app.invoke("getTickerStatus", vec![json!(path)])?;
    } else {
        let output = crate::lock_output_snapshot_state(&state.output_snapshot)?;
        let snapshot = &output
            .cache
            .as_ref()
            .ok_or("Native output has not accepted a snapshot yet.")?
            .snapshot;
        if snapshot["playbackWorkspacePath"].as_str() != Some(path_text) {
            return Err("The output is switching workspaces.".into());
        }
        match action {
            "timeline.status" => {
                let expected = json!({
                    "itemId":snapshot["liveItem"]["id"],"playlistId":snapshot["livePlaylistId"],
                    "playlistEntryId":snapshot["livePlaylistEntryId"],"generation":snapshot["timelineTransport"]["generation"]
                });
                let automation = state
                    .native_automation
                    .lock()
                    .map_err(|_| "Native automation state is unavailable.")?;
                result["expected"] = expected;
                result["timeline"] = snapshot["timelineTransport"].clone();
                result["playhead"] = json!(automation.current_timeline_playhead());
            }
            "stage_message.status" => result["message"] = snapshot["stageMessage"].clone(),
            "timer.status" => {
                result["runs"] = snapshot["countdownTimerRuns"].clone();
                result["serverTimeMs"] = json!(chrono::Utc::now().timestamp_millis());
            }
            _ => return Err("Unknown live status query.".into()),
        }
    }
    Ok(result)
}

fn read_cues(workspace: &Value, action: &str, parameters: &Value) -> Result<Value, String> {
    use crate::remote_cues::{arrangement_slides, cue_summaries, entry_cues};
    let offset = usize::try_from(parameters["offset"].as_u64().unwrap_or(0)).unwrap_or(usize::MAX);
    let limit = parameters["limit"].as_u64().unwrap_or(25) as usize;
    let library_items = entries(workspace, "library")?;
    if action == "playlist.cues" {
        let playlist = find(entries(workspace, "playlist")?, &parameters["playlistId"])?;
        let entry = find(entries(playlist, "items")?, &parameters["playlistEntryId"])?;
        let item_id = match entry["type"].as_str() {
            Some("placeholder") => &entry["linkedItemId"],
            Some("presentation") => &entry["itemId"],
            _ => return Err("The selected entry does not contain a presentation.".into()),
        };
        let item = find(library_items, item_id)?;
        let mut result = entry_cues(item, entry, offset, limit)?;
        result["target"] = json!({"playlistId":playlist["id"],"playlistEntryId":entry["id"],"presentationId":item["id"]});
        return Ok(result);
    }
    let library = find(entries(workspace, "libraries")?, &parameters["libraryId"])?;
    if !entries(library, "itemIds")?.contains(&parameters["presentationId"]) {
        return Err("Presentation is unavailable in the selected library.".into());
    }
    let item = find(library_items, &parameters["presentationId"])?;
    let slides = arrangement_slides(item, parameters["arrangementId"].as_str())?;
    let end = offset.saturating_add(limit).min(slides.len());
    let items = cue_summaries(&slides);
    let mut target = json!({"libraryId":library["id"],"presentationId":item["id"]});
    if let Some(arrangement) = parameters.get("arrangementId") {
        target["arrangementId"] = arrangement.clone();
    }
    Ok(json!({
        "target":target,"items":items.get(offset..end).unwrap_or_default(),"total":slides.len(),
        "nextOffset":(end < slides.len()).then_some(end)
    }))
}

fn find<'a>(items: &'a [Value], id: &Value) -> Result<&'a Value, String> {
    items
        .iter()
        .find(|item| item["id"] == *id)
        .ok_or_else(|| format!("Target {id} is unavailable in the active workspace."))
}

fn public_command_result(result: Value) -> Value {
    let mut result = result;
    if let Some(object) = result.as_object_mut() {
        object.remove("workspacePath");
        object.remove("workspace");
    }
    result
}

fn live_action(
    app: &Host,
    shared: &Mutex<SharedState>,
    name: &str,
    parameters: &Value,
) -> Result<(u16, Value), String> {
    let (path, _) = workspace_target(
        app,
        parameters["workspaceId"]
            .as_str()
            .ok_or("Workspace ID is required.")?,
    )?;
    let (domain, action) = name.split_once('.').ok_or("Invalid live action.")?;
    let command = match name {
        "cue.next" => "nextSlide",
        "cue.previous" => "previousSlide",
        "cue.take" => match (
            parameters.get("libraryId"),
            parameters.get("playlistId"),
            parameters.get("playlistEntryId"),
        ) {
            (Some(_), None, None) => "libraryCue",
            (None, Some(_), Some(_)) if parameters.get("arrangementId").is_none() => "playlistCue",
            _ => return Err("Choose a library presentation or an exact playlist entry.".into()),
        },
        "clear.all" => "clearAll",
        "clear.layer" => "clearLayer",
        _ => match domain {
            "look" => "audienceLook",
            "audio_input" => "audioInput",
            "video_input" => "videoInput",
            "stage_message" => "stageMessage",
            "clear_group" => "clearGroup",
            "recording" => "capture",
            "timeline" => "timelineTransport",
            _ => domain,
        },
    };
    let mut payload = json!({"command":command,"workspacePath":path});
    if let Some(id) = parameters.get("id") {
        payload["id"] = id.clone();
    }
    if command != "macro" {
        payload["action"] = json!(action);
    }
    if name == "media.transport" {
        payload["action"] = parameters["mode"].clone();
        payload["selectionId"] = parameters["selectionId"].clone();
        for key in ["position", "playlistId", "playlistOrder"] {
            if let Some(value) = parameters.get(key) {
                payload[key] = value.clone();
            }
        }
    }
    if name == "audio_input.control" {
        if let Some(mode) = parameters.get("mode") {
            payload["behaviorMode"] = mode.clone();
        }
        if let Some(level) = parameters.get("levelDb") {
            payload["levelDb"] = level.clone();
        }
    }
    match name {
        "cue.take" => {
            for key in [
                "presentationId",
                "slideId",
                "playlistEntryId",
                "cueInstanceId",
            ] {
                payload[key] = parameters[key].clone();
            }
            for key in ["libraryId", "playlistId", "arrangementId"] {
                if let Some(value) = parameters.get(key) {
                    payload[key] = value.clone();
                }
            }
        }
        "clear.layer" => payload["layer"] = parameters["layer"].clone(),
        "timer.control" | "stage_message.control" => {
            payload["action"] = parameters["mode"].clone();
            for key in ["seconds", "text"] {
                if let Some(value) = parameters.get(key) {
                    payload[key] = value.clone();
                }
            }
        }
        "ticker.control" => {
            if let Some(fields) = payload.as_object_mut() {
                fields.remove("action");
            }
            payload["type"] = parameters["mode"].clone();
            for key in ["generation", "seconds"] {
                if let Some(value) = parameters.get(key) {
                    payload[key] = value.clone();
                }
            }
        }
        "timeline.control" => {
            payload["action"] = parameters["mode"].clone();
            for key in [
                "presentationId",
                "libraryId",
                "playlistId",
                "playlistEntryId",
                "arrangementId",
            ] {
                payload[key] = parameters[key].clone();
            }
            let expected = parameters["expected"]
                .as_object()
                .ok_or("Expected timeline state is required.")?;
            if expected.len() != 4 {
                return Err("Copy the four expected fields from timeline.status.".into());
            }
            for (key, field) in [
                ("itemId", "expectedItemId"),
                ("playlistId", "expectedPlaylistId"),
                ("playlistEntryId", "expectedPlaylistEntryId"),
                ("generation", "expectedGeneration"),
            ] {
                payload[field] = expected
                    .get(key)
                    .ok_or("Copy the expected fields from timeline.status.")?
                    .clone();
            }
            if let Some(seconds) = parameters.get("seconds") {
                payload["seconds"] = seconds.clone();
            }
        }
        _ => {}
    }
    let (outcome, mut result) = execute_command(app, shared, payload, true);
    if matches!(
        domain,
        "cue" | "timeline" | "timer" | "clear" | "stage_message"
    ) {
        if domain == "timer" {
            if let Some(id) = parameters["id"].as_str() {
                if let Some(run) = result["patch"]["countdownTimerRuns"].get(id).cloned() {
                    result["run"] = run;
                }
            }
        }
        if let Some(patch) = result.get_mut("patch").and_then(Value::as_object_mut) {
            patch.retain(|field, _| {
                matches!(
                    field.as_str(),
                    "liveItemId"
                        | "liveSlideId"
                        | "livePlaylistId"
                        | "livePlaylistEntryId"
                        | "liveCueInstanceId"
                        | "timelineTransport"
                        | "stageMessage"
                )
            });
        }
    }
    Ok((outcome.http_status(), public_command_result(result)))
}
