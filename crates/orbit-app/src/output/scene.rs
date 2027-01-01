//! Collect authoring state for the native scene builder; never build per-screen scenes here.

use std::sync::{Arc, Mutex};

use gpui::{App, AppContext};
use serde_json::{json, Map, Value};

use super::protocol::{self, Protocol, Snapshot};
use crate::collections::model::{Items, Library, Playlist, ThemeAssignment};
use crate::state::runtime::Runtime;

type SyncKey = (u64, u64, u64, String, String, Option<usize>);

#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PreviewPreferences {
    pub single: String,
    pub multiple: bool,
    pub screens: Vec<String>,
    pub hide_meters: bool,
    /// The undo button beside Freeze also switches Freeze off. Absent in files saved before this choice existed;
    /// failing to read those would drop every saved preview preference.
    #[serde(default)]
    pub reset_releases_freeze: bool,
}

impl PreviewPreferences {
    pub fn primary(&self) -> &str {
        if self.multiple {
            if let Some(first) = self.screens.first() {
                return first;
            }
        }
        &self.single
    }
}

/// The program at the moment Freeze was switched on. An interface that adopts a frozen output has none.
#[derive(Clone)]
pub struct Held {
    live: Arc<Value>,
    snapshot: Arc<Value>,
    audience_look: Option<super::looks::LiveLook>,
}

pub struct Output {
    pub settings: Arc<Value>,
    pub live: Arc<Value>,
    pub held: Option<Held>,
    pub(crate) announcement_clock_running: bool,
    /// Where the announcement on air was taken from, as Network Link names it.
    pub(crate) announcement_origin: Value,
    pub audience_look: Option<super::looks::LiveLook>,
    pub snapshot: Option<Arc<Value>>,
    pub preview: PreviewPreferences,
    /// Calibration is a session overlay. A workspace change or a new process starts with no target.
    pub pattern_target: String,
    pub pattern_draft: Option<Value>,
    pub committed_revision: u64,
    pub media_preparation_epoch: u64,
    pub error: Option<String>,
    pub link_error: Option<String>,
    pub displays: Arc<Value>,
    pub device_error: Option<String>,
    pub display_request: u64,
    displays_loaded: bool,
    routing_started: bool,
    /// The launch policy for screen activation has run in this process.
    startup_applied: bool,
    generation: u64,
    busy: bool,
    key: Option<SyncKey>,
    protocol: Arc<Mutex<Protocol>>,
    /// The protocol toward the output process. A new link connection gets a new one, so its first send is a full.
    remote: Arc<Mutex<Protocol>>,
    remote_transport_revision: u64,
    native_patches: NativePatches,
    workspace_path: String,
    workspace_load: u64,
}

type NativePatches = Arc<Mutex<Vec<(u64, Map<String, Value>)>>>;

impl Default for Output {
    fn default() -> Self {
        // The cleared runtime state, independent of the selected authoring document.
        Self {
            settings: Arc::new(Value::Null),
            audience_look: None,
            live: Arc::new(json!({
                "outputFrozen": false, "freezeReset": 0,
                "liveItemId": null, "liveSlideId": null, "liveItem": null, "liveSlide": null,
                "livePlaylistId": null, "livePlaylistEntryId": null, "liveCueInstanceId": null,
                "presentationNextAnchor": null,
                "liveBuildStep": 0, "liveBuildStepStartedAtMsByStep": {}, "timelineStartedAtMs": null,
                "timelineTransport": null, "livePropIds": [], "liveVideoInputId": null,"liveVideoInputSettings": null, "liveVideoInputMediaId": null,
                "announcements": null, "activeActionSlide": null, "activeAudienceLookId": null,
                "backgroundId": null, "backgroundScale": "fit", "backgroundBehavior": "foreground",
                "backgroundPlayback": "stop", "backgroundEndBehavior": "hold", "backgroundTransition": "none",
                "backgroundSelectionId": null, "backgroundPlaybackState": null,
                "backgroundEffectsOverride": null, "backgroundTransportOverride": null,
                "audioId": null, "audioSelectionId": 0, "selectedAudio": null,
                "activeMessageId": null, "activeMessageInstanceId": null, "activeMessageText": "",
                "activeMessageDefinition": null, "stageMessage": { "text": "", "state": "cleared" },
                "countdownTimerRuns": {}, "transportPlaybackPaused": { "media": false, "music": false },
            })),
            held: None,
            announcement_clock_running: false,
            announcement_origin: Value::Null,
            snapshot: None,
            preview: PreviewPreferences::default(),
            pattern_target: String::new(),
            pattern_draft: None,
            committed_revision: 0,
            media_preparation_epoch: 0,
            error: None,
            link_error: None,
            displays: Arc::new(json!([])),
            device_error: None,
            display_request: 0,
            displays_loaded: false,
            routing_started: false,
            startup_applied: false,
            generation: 0,
            busy: false,
            key: None,
            protocol: Arc::new(Mutex::new(Protocol::default())),
            remote: Arc::new(Mutex::new(Protocol::default())),
            remote_transport_revision: 0,
            native_patches: Arc::default(),
            workspace_path: String::new(),
            workspace_load: 0,
        }
    }
}

/// An answer of the output process that puts a slide on air while this process has none: the interface
/// restarted and the output kept its slide.
pub fn is_takeover(live: &Value, patch: &Map<String, Value>) -> bool {
    live["liveSlideId"].is_null() && patch.get("liveSlideId").is_some_and(|id| !id.is_null())
}

impl Output {
    pub fn preview_selection(&self, entries: &[(String, Value)]) -> Vec<String> {
        if self.preview.multiple && !self.preview.screens.is_empty() {
            return self.preview.screens.clone();
        }
        super::view::selected_screen(entries, &self.preview.single)
            .map(|(id, _)| id.clone())
            .into_iter()
            .collect()
    }

    pub fn choose_preview(&mut self, id: String) {
        if !self.preview.multiple {
            self.preview.single = id;
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let mut ids = self.preview_selection(&super::view::screens(snapshot));
        if ids.contains(&id) {
            if ids.len() == 1 {
                return;
            }
            ids.retain(|key| key != &id);
        } else {
            ids.push(id);
        }
        self.preview.screens = ids;
    }

    pub fn invalidate_scene(&mut self) {
        self.generation += 1;
    }

    pub fn set_displays(&mut self, displays: Value) {
        self.displays = Arc::new(displays);
        self.displays_loaded = true;
        self.generation += 1;
    }
    /// The output process connected, disconnected, or restarted: the next sync resends everything to it.
    pub fn link_changed(&mut self) {
        self.media_preparation_epoch += 1;
        self.remote = Arc::new(Mutex::new(Protocol::default()));
        self.remote_transport_revision = 0;
        self.generation += 1;
    }

    pub fn set_settings(&mut self, settings: Value) {
        self.settings = Arc::new(settings);
        self.generation += 1;
    }

    /// The cue editor and other feature controllers edit the live slice through this boundary.
    pub fn edit_live(&mut self, change: impl FnOnce(&mut Value)) {
        change(Arc::make_mut(&mut self.live));
        self.generation += 1;
    }

    pub fn accept_transport_patch(&mut self, payload: &Value, remote: bool) -> Result<(), String> {
        if !remote {
            return self.accept_native_patch(payload);
        }
        // The output process has its own revision sequence. Mirror its transport change as a live edit.
        let (revision, patch) = native_patch(payload)?;
        if revision >= self.remote_transport_revision {
            self.remote_transport_revision = revision;
            self.edit_live(|live| protocol::merge_patch(live, patch));
        }
        Ok(())
    }

    pub fn accept_native_patch(&mut self, payload: &Value) -> Result<(), String> {
        let (revision, patch) = native_patch(payload)?;
        if revision < self.committed_revision {
            return Ok(());
        }
        {
            let mut pending = self
                .native_patches
                .lock()
                .map_err(|_| "The native output patch queue is unavailable.")?;
            if let Some((queued_revision, queued)) = pending.first_mut() {
                let mut value = Value::Object(std::mem::take(queued));
                protocol::merge_patch(&mut value, patch);
                *queued = value
                    .as_object()
                    .expect("merged output patch is an object")
                    .clone();
                *queued_revision = revision;
            } else {
                pending.push((revision, patch.clone()));
            }
        }
        protocol::merge_patch(Arc::make_mut(&mut self.live), patch);
        if patch.get("liveSlideId").is_some_and(|id| !id.is_null()) {
            Arc::make_mut(&mut self.live)["presentationNextAnchor"] = Value::Null;
        }
        if let Some(id) = payload["propAutoClear"]["id"].as_str() {
            let live = Arc::make_mut(&mut self.live);
            if !live["remotePropDeadlines"].is_object() {
                live["remotePropDeadlines"] = json!({});
            }
            live["remotePropDeadlines"][id] = payload["propAutoClear"]["deadline"].clone();
        }
        self.committed_revision = revision;
        self.generation += 1;
        Ok(())
    }
}

fn native_patch(payload: &Value) -> Result<(u64, &Map<String, Value>), String> {
    let revision = payload["revision"]
        .as_u64()
        .filter(|revision| *revision > 0)
        .ok_or("A native output patch has no positive revision.")?;
    let patch = payload["patch"]
        .as_object()
        .ok_or("A native output patch has no patch object.")?;
    Ok((revision, patch))
}

struct SceneInput {
    workspace: crate::state::workspace::Workspace,
    /// The last scene the outputs accepted.
    previous: Option<Arc<Value>>,
    settings: Arc<Value>,
    live: Arc<Value>,
    displays: Arc<Value>,
    items: Items,
    libraries: Vec<Library>,
    playlists: Vec<Playlist>,
    focused: String,
    focused_playlist: String,
    focused_index: Option<usize>,
    pattern_target: String,
    pattern_draft: Option<Value>,
    audio_input_overrides: std::collections::HashMap<String, Value>,
}

/// What decides which file plays. Relinking or applying a motion design reaches media that is on air.
const MEDIA_SOURCE_KEYS: [&str; 6] = [
    "type",
    "sourcePath",
    "sourceUrl",
    "libraryId",
    "motionBackground",
    "motionBackgroundLive",
];

/// The media on air with the settings it had when it was taken. Edits wait for the next take.
fn held_media(scene: &Map<String, Value>, before: [Option<&Value>; 2]) -> Value {
    let field = |key: &str| scene.get(key).unwrap_or(&Value::Null);
    let find = |list: &Value, id: &Value| {
        list.as_array()
            .and_then(|entries| entries.iter().find(|entry| entry["id"] == *id))
            .cloned()
    };
    let video_input = find(field("videoInputs"), field("liveVideoInputId"))
        .and_then(|input| find(&input["mediaItems"], field("liveVideoInputMediaId")));
    let mut held = Map::new();
    for (layer, selection, current) in [
        (
            "media",
            "backgroundSelectionId",
            find(field("media"), field("backgroundId")),
        ),
        (
            "music",
            "audioSelectionId",
            find(field("media"), field("audioId")),
        ),
        ("videoInput", "liveVideoInputStartedAtMs", video_input),
    ] {
        let Some(current) = current else { continue };
        let selection = field(selection);
        let taken = before
            .into_iter()
            .flatten()
            .map(|before| &before[layer])
            .find(|taken| {
                taken["selectionId"] == *selection && taken["asset"]["id"] == current["id"]
            })
            .and_then(|taken| taken["asset"].as_object());
        let asset = match taken {
            Some(taken) => {
                let mut asset = taken.clone();
                for key in MEDIA_SOURCE_KEYS {
                    match current.get(key) {
                        Some(value) => asset.insert(key.into(), value.clone()),
                        None => asset.remove(key),
                    };
                }
                Value::Object(asset)
            }
            None => current,
        };
        held.insert(
            layer.into(),
            json!({ "selectionId": selection, "asset": asset }),
        );
    }
    Value::Object(held)
}

fn assignment(value: &mut Value, theme: &ThemeAssignment) {
    match theme {
        ThemeAssignment::Inherit => {
            value
                .as_object_mut()
                .expect("collection is an object")
                .remove("presentationThemeId");
        }
        ThemeAssignment::NoTheme => value["presentationThemeId"] = Value::Null,
        ThemeAssignment::Theme(id) => value["presentationThemeId"] = json!(id),
    }
}

impl SceneInput {
    fn snapshot(self) -> Result<Snapshot, String> {
        let themes = match self.live.get("themes") {
            Some(themes) => Some(Arc::new(themes.clone())),
            None => self.workspace.shared("themes"),
        };
        let mut scene: Map<String, Value> = self
            .live
            .as_object()
            .ok_or("The live output state is not an object.")?
            .iter()
            .filter(|(key, _)| key.as_str() != "themes")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        for key in [
            "props",
            "masks",
            "ccliTemplate",
            "stageLayouts",
            "stageScreenAssignments",
            "media",
            "mediaLibraries",
            "backgrounds",
            "countdownTimers",
            "videoInputs",
            "slideTransition",
            "layerTransitions",
        ] {
            if !scene.contains_key(key) {
                if let Some(value) = self.workspace.get(key) {
                    scene.insert(key.into(), value.clone());
                }
            }
        }
        // Media deleted while on air stays on air until it is cleared or replaced.
        let on_air: Vec<String> = ["backgroundId", "audioId"]
            .into_iter()
            .filter_map(|field| scene.get(field)?.as_str())
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect();
        if let (Some(previous), Some(Value::Array(media))) =
            (self.previous.as_deref(), scene.get_mut("media"))
        {
            for id in on_air {
                if !media.iter().any(|asset| asset["id"] == id.as_str()) {
                    if let Some(asset) = previous["media"]
                        .as_array()
                        .and_then(|assets| assets.iter().find(|asset| asset["id"] == id.as_str()))
                    {
                        media.push(asset.clone());
                    }
                }
            }
        }
        let held = held_media(
            &scene,
            [
                self.live.get("heldMedia"),
                self.previous
                    .as_deref()
                    .and_then(|previous| previous.get("heldMedia")),
            ],
        );
        scene.insert(
            "audioInputs".into(),
            orbit_host::effective_workspace_audio_inputs(&self.workspace, &self.settings),
        );
        if let Some(inputs) = scene.get_mut("audioInputs").and_then(Value::as_array_mut) {
            for input in inputs {
                if let Some(overrides) = input["id"]
                    .as_str()
                    .and_then(|id| self.audio_input_overrides.get(id))
                {
                    if let Some(mode) = overrides.get("behaviorMode") {
                        input["behaviorMode"] = mode.clone();
                    }
                    if let Some(level) = overrides.get("levelDb") {
                        if let Some(capture) =
                            input.get_mut("capture").and_then(Value::as_object_mut)
                        {
                            capture.insert("levelDb".into(), level.clone());
                        }
                    }
                }
            }
        }
        let group = self.workspace["clearGroups"]
            .as_array()
            .and_then(|groups| orbit_host::clear_groups::builtin(groups))
            .unwrap_or(&Value::Null);
        scene.insert(
            "clearAll".into(),
            json!({
                "layers": group["layers"].as_array().map(Vec::as_slice).unwrap_or_default(),
                "stopPresentationTimeline": group["stopPresentationTimeline"] != false,
                "stopAnnouncementsTimeline": group["stopAnnouncementsTimeline"] != false,
                "clearPresentationNext": group["clearPresentationNext"] == true,
            }),
        );
        scene.insert(
            "playbackWorkspacePath".into(),
            self.workspace["workspacePath"].clone(),
        );
        let mut selected_audio = Some(&held["music"]["asset"])
            .filter(|asset| asset["type"] == "audio")
            .cloned()
            .unwrap_or(Value::Null);
        if self.live["selectedAudio"]["id"] == scene["audioId"]
            && self.live["selectedAudio"]["selectionId"] == scene["audioSelectionId"]
            && selected_audio.is_object()
        {
            if let Some(playlist) = self.live["selectedAudio"].get("playlistId") {
                selected_audio["playlistId"] = playlist.clone();
            }
        }
        scene.insert("selectedAudio".into(), selected_audio);
        scene.insert("heldMedia".into(), held);
        // The host reads entry titles and arrangement names from `library` (the "Playlist Item" linked text
        // with its arrangement).
        scene.insert(
            "library".into(),
            Value::Array(
                self.items
                    .iter()
                    .map(|item| {
                        let arrangements: Vec<Value> = item.value["arrangements"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|arrangement| {
                                json!({ "id": arrangement["id"], "name": arrangement["name"] })
                            })
                            .collect();
                        json!({
                            "id": item.id,
                            "title": item.title,
                            "selectedArrangementId": item.value["selectedArrangementId"],
                            "arrangements": arrangements,
                        })
                    })
                    .collect(),
            ),
        );
        let originals = |key: &str, id: &str| {
            self.workspace[key]
                .as_array()
                .and_then(|values| values.iter().find(|value| value["id"] == id))
                .cloned()
                .unwrap_or_else(|| json!({ "id": id }))
        };
        scene.insert(
            "libraries".into(),
            Value::Array(
                self.libraries
                    .iter()
                    .map(|library| {
                        let mut value = originals("libraries", &library.id);
                        value["title"] = json!(library.title);
                        value["itemIds"] = json!(library.item_ids);
                        assignment(&mut value, &library.theme);
                        value
                    })
                    .collect(),
            ),
        );
        scene.insert(
            "playlist".into(),
            Value::Array(
                self.playlists
                    .iter()
                    .map(|playlist| {
                        let mut value = originals("playlist", &playlist.id);
                        value["title"] = json!(playlist.title);
                        value["parentId"] = json!(playlist.parent_id);
                        value["type"] = json!(playlist.kind);
                        value["collapsed"] = json!(playlist.collapsed);
                        value["items"] = Value::Array(
                            playlist
                                .entries
                                .iter()
                                .map(|entry| entry.raw.clone())
                                .collect(),
                        );
                        assignment(&mut value, &playlist.theme);
                        value
                    })
                    .collect(),
            ),
        );
        if !scene.contains_key("screenConfig") {
            let mut effective =
                orbit_host::effective_workspace_screens(&self.workspace, &self.settings);
            let config = effective
                .as_object_mut()
                .ok_or("Output screen configuration must be an object.")?;
            for screen in config.values_mut() {
                if let Some(screen) = screen.as_object_mut() {
                    screen.remove("settingsExpanded");
                    screen.remove("settingsTab");
                }
            }
            scene.insert("screenConfig".into(), effective);
        }
        let screens = scene
            .get_mut("screenConfig")
            .and_then(Value::as_object_mut)
            .ok_or("Output screen configuration is not an object.")?;
        for (id, config) in screens.iter_mut() {
            let selected = !self.pattern_target.is_empty()
                && (self.pattern_target == "all"
                    || *id == self.pattern_target
                    || config["type"] == self.pattern_target);
            if let Some(pattern) = self.pattern_draft.as_ref().filter(|_| selected) {
                config["testPattern"] = pattern.clone();
            } else if let Some(screen) = config.as_object_mut() {
                screen.remove("testPattern");
            }
        }
        let sizes = scene["screenConfig"]
            .as_object()
            .ok_or("Output screen configuration is not an object.")?
            .iter()
            .map(|(id, config)| {
                let size = super::view::screen_size_for_displays(config, &self.displays);
                (
                    id.clone(),
                    json!({ "width": size.width, "height": size.height }),
                )
            })
            .collect::<Map<_, _>>();
        scene.insert("outputCanvasSizes".into(), Value::Object(sizes));
        scene.insert(
            "audioSettings".into(),
            self.settings
                .get("audioSettings")
                .ok_or("Output settings have no audio settings.")?
                .clone(),
        );
        if let Some(duration) = self.settings["generalSettings"].get("inputAudioTransitionMs") {
            scene.insert("inputAudioTransitionMs".into(), duration.clone());
        }
        let groups = self.workspace["groupSettings"]
            .as_object()
            .ok_or("The workspace has no group settings.")?;
        scene.insert("groupSettings".into(), Value::Object(groups.clone()));
        scene.insert(
            "ignoreBackgroundColors".into(),
            self.settings["generalSettings"]
                .get("ignoreBackgroundColors")
                .ok_or("Output settings have no ignoreBackgroundColors.")?
                .clone(),
        );
        for key in [
            "ccliDisplayEnabled",
            "ccliDisplayLocation",
            "ccliLicenseNumber",
        ] {
            if let Some(value) = self.settings["generalSettings"].get(key) {
                scene.insert(key.into(), value.clone());
            }
        }
        let playlist = self
            .playlists
            .iter()
            .find(|playlist| playlist.id == self.focused_playlist);
        let entry = playlist
            .and_then(|playlist| {
                self.focused_index
                    .and_then(|index| playlist.entries.get(index))
            })
            .filter(|entry| entry.linked_document() == Some(self.focused.as_str()));
        scene.insert(
            "focusedPlaylistId".into(),
            if self.focused_playlist.is_empty() {
                Value::Null
            } else {
                json!(self.focused_playlist)
            },
        );
        scene.insert("focusedPresentation".into(), if self.items.contains(&self.focused) {
            json!({ "id": self.focused, "playlistId": playlist.map(|playlist| &playlist.id),
                "playlistEntryId": entry.map(|entry| &entry.id), "arrangementId": entry.map(|entry| &entry.arrangement_id) })
        } else { Value::Null });
        // A program snapshot is pinned only while both of its IDs still match the live pointers.
        let pinned = scene
            .get("liveItemId")
            .is_some_and(|id| scene["liveItem"].get("id") == Some(id))
            && scene
                .get("liveSlideId")
                .is_some_and(|id| scene["liveSlide"].get("id") == Some(id));
        if !pinned {
            let item = scene
                .get("liveItemId")
                .and_then(Value::as_str)
                .and_then(|id| self.items.get(id));
            scene.insert(
                "liveItem".into(),
                item.map_or(Value::Null, |item| (*item.value).clone()),
            );
            let slide = item
                .and_then(|item| item.value["slides"].as_array())
                .and_then(|slides| {
                    slides
                        .iter()
                        .find(|slide| scene.get("liveSlideId") == slide.get("id"))
                })
                .cloned();
            scene.insert("liveSlide".into(), slide.unwrap_or(Value::Null));
        }
        Ok(Snapshot {
            state: Arc::new(Value::Object(scene)),
            theme_source: themes,
        })
    }
}

/// Applies the launch policy of screen activation once the first workspace has loaded.
fn apply_launch_policy(runtime: &Runtime, cx: &mut App) {
    let content = runtime.content.read(cx);
    let output = runtime.output.read(cx);
    if output.startup_applied
        || content.workspace_path.is_empty()
        || !output.settings.is_object()
        || output.busy
    {
        return;
    }
    let disabled = super::windows::launch_starts_disabled(&output.settings);
    runtime
        .output
        .update(cx, |output, _| output.startup_applied = true);
    if disabled {
        super::windows::start_disabled(runtime, cx);
    }
}

pub fn toggle_freeze(runtime: &Runtime, cx: &mut App) {
    runtime.output.update(cx, |output, cx| {
        let freeze = output.live["outputFrozen"] != true;
        output.held = output
            .snapshot
            .clone()
            .filter(|_| freeze)
            .map(|snapshot| Held {
                live: output.live.clone(),
                snapshot,
                audience_look: output.audience_look.clone(),
            });
        output.edit_live(|live| live["outputFrozen"] = json!(freeze));
        cx.notify();
    });
}

/// Puts the held program and its clocks back in the preview. `release` then switches Freeze off, which leaves
/// the program as it is.
pub fn reset_freeze(runtime: &Runtime, release: bool, cx: &mut App) {
    let output = runtime.output.read(cx);
    let (Some(held), Some(current)) = (output.held.clone(), output.snapshot.clone()) else {
        return;
    };
    runtime.lanes.cancel_pending_cues();
    let initial = Output::default().live;
    runtime.output.update(cx, |output, cx| {
        output.audience_look = held.audience_look.clone();
        output.edit_live(|live| {
            for key in initial
                .as_object()
                .expect("the initial live state is an object")
                .keys()
                .filter(|key| !["outputFrozen", "freezeReset"].contains(&key.as_str()))
            {
                live[key] = held.live[key].clone();
            }
            live["freezeReset"] = json!(live["freezeReset"].as_u64().unwrap_or(0) + 1);
            live["liveVideoInputStartedAtMs"] = held.live["liveVideoInputStartedAtMs"].clone();
            live["remotePropDeadlines"] = held
                .live
                .get("remotePropDeadlines")
                .cloned()
                .unwrap_or_else(|| json!({}));
            live["heldMedia"] = held.snapshot["heldMedia"].clone();
            if live.get("stageScreenAssignments").is_some() {
                live["stageScreenAssignments"] = held.snapshot["stageScreenAssignments"].clone();
            }
        });
        cx.notify();
    });
    // Looks and layer switches are saved per screen; other screen settings keep their changes.
    let mut saves = Vec::new();
    for (screen, config) in current["screenConfig"].as_object().into_iter().flatten() {
        let Some(before) = held.snapshot["screenConfig"].get(screen) else {
            continue;
        };
        if ["lookLayers", "lookThemes"]
            .iter()
            .any(|key| before[key] != config[key])
        {
            saves.push(super::windows::apply_config(
                runtime,
                json!({"type": "update", "screenId": screen, "patch": {
                    "lookLayers": before["lookLayers"],
                    "lookThemes": before["lookThemes"],
                    "lookTransition": before["lookTransition"],
                }}),
                cx,
            ));
        }
    }
    let runtime = runtime.clone();
    cx.spawn(async move |cx| {
        for save in saves {
            save.await;
        }
        cx.update(|cx| {
            if release && runtime.output.read(cx).live["outputFrozen"] == true {
                toggle_freeze(&runtime, cx);
            }
        });
    })
    .detach();
}

pub fn sync(runtime: &Runtime, cx: &mut App) {
    let content = runtime.content.read(cx);
    let ui = runtime.ui.read(cx);
    let output = runtime.output.read(cx);
    if content.workspace_path.is_empty() || !output.settings.is_object() || output.busy {
        return;
    }
    if output.workspace_path != content.workspace_path
        || output.workspace_load != content.load_generation
    {
        let path = content.workspace_path.clone();
        let load = content.load_generation;
        runtime.text_files.update(cx, |files, cx| {
            *files = Default::default();
            cx.notify();
        });
        runtime.output.update(cx, |output, _| {
            let replacing_workspace = !output.workspace_path.is_empty();
            let settings = output.settings.clone();
            let displays = output.displays.clone();
            let displays_loaded = output.displays_loaded;
            let display_request = output.display_request;
            let device_error = output.device_error.clone();
            let link_error = output.link_error.clone();
            let startup_applied = output.startup_applied;
            *output = Output::default();
            output.settings = settings;
            output.displays = displays;
            output.displays_loaded = displays_loaded;
            output.display_request = display_request;
            output.device_error = device_error;
            output.link_error = link_error;
            output.startup_applied = startup_applied;
            output.preview = runtime.preview_preferences(&path);
            output.workspace_path = path;
            output.workspace_load = load;
            if replacing_workspace {
                // A reload can keep the same path while replacing the entire media catalog.
                output.protocol = Arc::new(Mutex::new(Protocol::replacing_scene()));
                output.remote = Arc::new(Mutex::new(Protocol::replacing_scene()));
            }
        });
        return sync(runtime, cx);
    }
    if !output.startup_applied {
        apply_launch_policy(runtime, cx);
        return sync(runtime, cx);
    }
    let index = ui.selected_documents.first().and_then(|entry| entry.index);
    let key = (
        content.workspace.revision(),
        content.items_generation,
        output.generation,
        ui.selected_library_item_id.clone(),
        ui.selected_playlist_id.clone(),
        index,
    );
    if output.key.as_ref() == Some(&key) {
        return;
    }
    let input = SceneInput {
        workspace: content.workspace.clone(),
        previous: output.snapshot.clone(),
        settings: output.settings.clone(),
        live: output.live.clone(),
        displays: output.displays.clone(),
        items: content.items.clone(),
        libraries: content.libraries.clone(),
        playlists: content.playlists.clone(),
        focused: ui.selected_library_item_id.clone(),
        focused_playlist: ui.selected_playlist_id.clone(),
        focused_index: index,
        pattern_target: output.pattern_target.clone(),
        pattern_draft: output.pattern_draft.clone(),
        audio_input_overrides: cx
            .try_global::<crate::settings::audio_routing::AudioInputState>()
            .filter(|state| state.workspace == content.workspace_path)
            .map(|state| state.overrides.clone())
            .unwrap_or_default(),
    };
    let link = runtime
        .host
        .try_state::<crate::output_process::OutputRoute>()
        .map(|route| route.0.get().cloned());
    let (protocol, remote, patches, captured_live, workspace) = (
        output.protocol.clone(),
        output.remote.clone(),
        output.native_patches.clone(),
        output.live.clone(),
        content.workspace_path.clone(),
    );
    let workspace_load = content.load_generation;
    // With an output process, routing follows the scene there; only an in-process host is told here.
    let restore_routing = link.is_none() && !output.routing_started && output.displays_loaded;
    runtime.output.update(cx, |output, _| {
        output.busy = true;
        output.key = Some(key);
    });
    let files = runtime.text_files.read(cx).entries.clone();
    let runtime = runtime.clone();
    // Submit before the foreground processes redraws caused by this same edit.
    let host = runtime.host.clone();
    let delivery = cx.background_spawn(async move {
        let mut snapshot = input.snapshot()?;
        crate::state::text_files::overlay(Arc::make_mut(&mut snapshot.state), &files);
        if files.as_array().is_some_and(|entries| !entries.is_empty()) {
            if let Some(themes) = &snapshot.theme_source {
                let mut themes = (**themes).clone();
                crate::state::text_files::overlay(&mut themes, &files);
                snapshot.theme_source = Some(Arc::new(themes));
            }
        }
        let mut protocol = protocol
            .lock()
            .map_err(|_| "The output scene protocol is unavailable.")?;
        let pending = std::mem::take(
            &mut *patches
                .lock()
                .map_err(|_| "The output patch queue is unavailable.")?,
        );
        for (revision, patch) in pending {
            protocol.accept_native_patch(revision, &patch);
        }
        // The output process takes the scene first. Its answer carries what is on air there, and the
        // local host, which feeds the previews and the model, then follows it.
        let mut program_video_clocks = None;
        let (snapshot, mut adopted, link_error) = match &link {
            // Reattaching invalidates the scene and sends the latest snapshot again.
            Some(Some(link)) if link.attached() => {
                let mut remote = remote
                    .lock()
                    .map_err(|_| "The output link protocol is unavailable.")?;
                match remote.send(&**link, snapshot.clone()) {
                    Ok(protocol::Delivery::Accepted(accepted)) => {
                        program_video_clocks = accepted.program_video_clocks;
                        (accepted.snapshot, accepted.native_patch, None)
                    }
                    Ok(protocol::Delivery::Contended(patch)) => return Ok((None, patch)),
                    Err(error) => {
                        orbit_host::record_diagnostic(
                            &host,
                            "output-scene-sync-failed",
                            orbit_host::diagnostics::LogLevel::Error,
                            "output",
                            Some(&error),
                        );
                        (snapshot, Map::new(), Some(error))
                    }
                }
            }
            _ => (snapshot, Map::new(), None),
        };
        let delivery = protocol.send(&host, snapshot).inspect_err(|error| {
            orbit_host::record_diagnostic(
                &host,
                "output-scene-sync-failed",
                orbit_host::diagnostics::LogLevel::Error,
                "output",
                Some(error),
            );
        })?;
        let mut accepted = match delivery {
            protocol::Delivery::Accepted(accepted) => accepted,
            protocol::Delivery::Contended(patch) => {
                adopted.extend(patch);
                return Ok((None, adopted));
            }
        };
        if let Some(clocks) = program_video_clocks {
            host.align_preview_video(clocks)?;
        }
        adopted.extend(std::mem::take(&mut accepted.native_patch));
        if restore_routing {
            host.invoke(
                "setDisplayOutputVisibility",
                vec![
                    json!([]),
                    json!(true),
                    accepted.snapshot.state["screenConfig"].clone(),
                ],
            )?;
        }
        let snapshot = Arc::new(accepted.snapshot.materialize());
        Ok::<_, String>((Some((accepted, snapshot, link_error)), adopted))
    });
    cx.spawn(async move |cx| {
        let answer = delivery.await;
        cx.update(|cx| {
            let content = runtime.content.read(cx);
            let current =
                content.workspace_path == workspace && content.load_generation == workspace_load;
            let mut taken_over = false;
            runtime.output.update(cx, |output, cx| {
                output.busy = false;
                if current {
                    match answer {
                        Ok((accepted, native_patch)) => {
                            if let Some((accepted, snapshot, link_error)) = accepted {
                                output.routing_started |= restore_routing;
                                if accepted.revision >= output.committed_revision {
                                    output.committed_revision = accepted.revision;
                                    output
                                        .preview
                                        .screens
                                        .retain(|id| snapshot["screenConfig"].get(id).is_some());
                                    output.snapshot = Some(snapshot);
                                }
                                output.error = link_error;
                            } else {
                                output.key = None;
                            }
                            let patch = native_patch
                                .into_iter()
                                .filter(|(key, _)| output.live.get(key) == captured_live.get(key))
                                .collect::<Map<_, _>>();
                            if !patch.is_empty() {
                                // A slide on air that this process did not put there: the interface restarted.
                                taken_over = is_takeover(&output.live, &patch);
                                protocol::merge_patch(Arc::make_mut(&mut output.live), &patch);
                            }
                        }
                        Err(error) => output.error = Some(error),
                    }
                }
                cx.notify();
            });
            if taken_over {
                crate::automation::adopted(&runtime, cx);
            }
            sync(&runtime, cx);
        });
    })
    .detach();
}
