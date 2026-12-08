//! `VideoInputsPanel.tsx`, `VideoInputSourceFields.tsx`, `VideoInputCameraFields.tsx`, `video-input-controller.ts`,
//! `core/video-input.ts`, `shared/camera-source.ts`, and `shared/ndi-source.ts`.
//!
//! Program output owns any camera on air. The editor releases its preview lease when switching modes,
//! pausing, or hiding the panel so the capture does not retain an unused camera.

use std::sync::Arc;

use gpui::{AppContext, Context, Entity, RenderImage, Task};
use orbit_ui::controls::InputState;
use orbit_ui::frame::{bgra_image, FrameSize, FrameView};
use orbit_ui::Translator;
use serde_json::{json, Value};

use crate::collections::model::Snapshot;
use crate::state::runtime::Runtime;

/// `VIDEO_INPUT_PLAYLIST_ID`.
pub const VIDEO_INPUT_LIBRARY: &str = "orbit:video-inputs";

pub(super) fn open_video_input_settings(host: &orbit_host::Host) {
    host.emit_to(
        "main",
        "settings-panel-requested",
        crate::settings::VIDEO_INPUTS_PANEL,
    )
    .ok();
}

pub(super) use orbit_host::camera_devices::{CameraMode, CameraSource};

fn camera_valid(source: &Value) -> bool {
    serde_json::from_value::<CameraSource>(source.clone())
        .is_ok_and(|source| orbit_host::camera_devices::validate_source(&source).is_ok())
}

pub(super) fn camera_source(source: &Value) -> Option<CameraSource> {
    serde_json::from_value(source.clone()).ok()
}

fn ndi_valid(source: &Value) -> bool {
    ["name", "urlAddress"].iter().all(|key| {
        source[key]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty() && !text.contains('\0'))
    })
}

/// `validateVideoInput`: the error is a translation key, as in React.
pub fn validate_video_input(input: &Value) -> Result<(), String> {
    let text = |key: &str| input[key].as_str().unwrap_or("").trim().to_string();
    if text("id").is_empty() || !input["title"].is_string() {
        return Err("videoInputs.nameRequired".into());
    }
    let (ndi, camera) = (
        !input["ndiSource"].is_null(),
        !input["cameraSource"].is_null(),
    );
    if ndi && camera {
        return Err("videoInputs.sourceRequired".into());
    }
    if ndi && !ndi_valid(&input["ndiSource"]) {
        return Err(
            "An NDI source name and address are required and cannot contain NUL bytes.".into(),
        );
    }
    if camera && !camera_valid(&input["cameraSource"]) {
        return Err(
            "A camera device name and a supported width, height and frame rate are required."
                .into(),
        );
    }
    Ok(())
}

/// `videoInputSelection`: the id that may go on air, or the reason it may not.
pub fn selection(inputs: &[Value], id: &str) -> Result<String, String> {
    let input = inputs
        .iter()
        .find(|input| input["id"] == id)
        .ok_or("videoInputs.missing")?;
    validate_video_input(input)?;
    if input["cameraSource"].is_null() && input["ndiSource"].is_null() {
        return Err("videoInputs.sourceRequired".into());
    }
    Ok(id.to_string())
}

/// `ndiSourceOptions`: a saved source that discovery did not find stays selectable.
pub fn ndi_source_options(current: Option<&Value>, found: &[Value]) -> Vec<Value> {
    match current.filter(|current| {
        !found.iter().any(|source| {
            source["name"] == current["name"] && source["urlAddress"] == current["urlAddress"]
        })
    }) {
        Some(current) => std::iter::once(current.clone())
            .chain(found.iter().cloned())
            .collect(),
        None => found.to_vec(),
    }
}

pub(super) enum CameraFormats {
    Loading,
    Available(Vec<CameraMode>),
    Failed,
}

pub(super) struct CameraDevice {
    pub name: String,
    pub formats: CameraFormats,
}

/// Whether the UI process may open this input's device for a preview.
pub fn preview_allowed(input_id: &str, draft_id: Option<&str>, live_id: Option<&str>) -> bool {
    draft_id == Some(input_id) && live_id != Some(input_id)
}

/// The inputs after saving one: creating an existing id or editing a missing one is `videoInputs.missing`.
pub fn saved_inputs(inputs: &[Value], input: &Value, create: bool) -> Result<Vec<Value>, String> {
    let exists = inputs
        .iter()
        .any(|candidate| candidate["id"] == input["id"]);
    if create == exists {
        return Err("videoInputs.missing".into());
    }
    Ok(if create {
        inputs.iter().cloned().chain([input.clone()]).collect()
    } else {
        inputs
            .iter()
            .map(|candidate| {
                if candidate["id"] == input["id"] {
                    input.clone()
                } else {
                    candidate.clone()
                }
            })
            .collect()
    })
}

pub fn deleted_inputs(inputs: &[Value], id: &str) -> Result<Vec<Value>, String> {
    if !inputs.iter().any(|input| input["id"] == id) {
        return Err("videoInputs.missing".into());
    }
    Ok(inputs
        .iter()
        .filter(|input| input["id"] != id)
        .cloned()
        .collect())
}

/// A frame packet of the host (`PORF` header, RGBA8) as a GPUI bitmap.
pub fn frame_from_packet(packet: &[u8]) -> Result<(FrameSize, Arc<RenderImage>), String> {
    if packet.len() < 24 || &packet[..4] != b"PORF" {
        return Err("The preview frame is not a raw frame packet.".into());
    }
    let word = |at: usize| u32::from_le_bytes(packet[at..at + 4].try_into().expect("four bytes"));
    let (width, height) = (word(8), word(12));
    let mut pixels = packet[24..].to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let size = FrameSize { width, height };
    bgra_image(size, pixels).map(|image| (size, image))
}

pub(super) struct Preview {
    pub(super) input: String,
    pub(super) frames: Entity<FrameView>,
    pub(super) waiting: bool,
    pub(super) error: Option<String>,
    pub(super) packet: Option<Vec<u8>>,
    pub(super) task: Option<Task<()>>,
    pub(super) camera: Option<orbit_host::CameraPreview>,
}

impl Preview {
    pub(super) fn new(
        input: String,
        frames: Entity<FrameView>,
        task: Task<()>,
        camera: Option<orbit_host::CameraPreview>,
    ) -> Self {
        Self {
            input,
            frames,
            waiting: true,
            error: None,
            packet: None,
            task: Some(task),
            camera,
        }
    }
}

#[derive(Clone)]
pub(super) enum VideoMediaMenu {
    Add(gpui::Point<gpui::Pixels>),
    Item(gpui::Point<gpui::Pixels>, String),
}

pub(super) struct InspectVideoTile(pub String, pub bool);

impl gpui::EventEmitter<InspectVideoTile> for VideoInputs {}

#[derive(Clone)]
pub(super) enum AudioEdit {
    Set(Value),
    Remove(String),
    Capture(String, serde_json::Map<String, Value>),
}

impl AudioEdit {
    fn apply(&self, inputs: &mut Vec<Value>, video_inputs: &[Value]) -> Result<(), String> {
        match self {
            Self::Set(input) => {
                if let Some(current) = inputs
                    .iter_mut()
                    .find(|current| current["id"] == input["id"])
                {
                    *current = input.clone();
                } else {
                    inputs.push(input.clone());
                }
            }
            Self::Remove(id) => {
                if !video_inputs
                    .iter()
                    .any(|video| video["audioInputId"] == id.as_str())
                {
                    inputs.retain(|audio| audio["id"] != id.as_str() || audio["videoOnly"] != true);
                }
            }
            Self::Capture(id, fields) => {
                let capture = inputs
                    .iter_mut()
                    .find(|input| input["id"] == id.as_str())
                    .and_then(|input| input["capture"].as_object_mut())
                    .ok_or("audioInputs.sourceRequired")?;
                for (key, value) in fields {
                    if value.is_null() {
                        capture.remove(key);
                    } else {
                        capture.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        Ok(())
    }
}

struct PendingWrite {
    request: u64,
    path: String,
    inputs: Vec<Value>,
    audio: Option<AudioEdit>,
}

#[derive(Default)]
pub struct VideoInputWrites {
    request: u64,
    applied: u64,
    pending: Vec<PendingWrite>,
}

pub struct VideoInputs {
    pub(super) runtime: Runtime,
    pub(super) draft: Option<Value>,
    pub(super) sources: Vec<Value>,
    pub(super) cameras: Vec<CameraDevice>,
    pub(super) audio_devices: Result<Vec<Value>, String>,
    pub(super) audio_channels: Entity<super::audio_channels::AudioChannels>,
    pub(super) loading: bool,
    pub(super) busy: bool,
    /// Edits in flight; the panel is busy until the last one answered.
    pending: usize,
    pub(super) error: String,
    /// Rendered as the Inputs settings tab instead of the media bin panel.
    pub(super) settings_mode: bool,
    pub(super) settings_list: Entity<crate::settings::rows::InputListState>,
    pub(super) media_menu: Option<VideoMediaMenu>,
    pub(super) inspected_tile: Option<String>,
    pub(super) media_clipboard: Option<(String, Value)>,
    pub(super) media_drop: Option<(usize, bool)>,
    pub(super) media_columns: Option<usize>,
    pub(super) media_filter: String,
    pub(super) source_menu: Option<(gpui::Point<gpui::Pixels>, bool)>,
    pub(super) audio_source_menu: Option<gpui::Bounds<gpui::Pixels>>,
    pub(super) preview_updates: bool,
    pub(super) thumbnail_request: u64,
    discovery: Option<Task<()>>,
    pub(super) name: Option<(String, Entity<InputState>)>,
    pub(super) name_subscription: Option<gpui::Subscription>,
    pub(super) preview: Option<Preview>,
    pub(super) preview_source: Option<Value>,
    _observers: Vec<gpui::Subscription>,
    pub(super) shown: bool,
}

impl VideoInputs {
    pub fn new(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        let settings_list = cx.new(|_| crate::settings::rows::InputListState::default());
        let audio_channels = cx.new(|_| {
            super::audio_channels::AudioChannels::new(runtime.host.clone(), "video-input")
        });
        let observers = vec![
            cx.observe(&audio_channels, |_, _, cx| cx.notify()),
            cx.subscribe(
                &audio_channels,
                |view, _, edit: &super::audio_channels::AudioCaptureEdit, cx| {
                    view.apply_channel_edit(&edit.0, &edit.1, cx);
                },
            ),
            cx.observe(&settings_list, |_, _, cx| cx.notify()),
            cx.observe(&runtime.content, |this, _, cx| {
                if this.inspected_tile.is_some() {
                    this.sync_preview(cx);
                }
                cx.notify();
            }),
            cx.observe(&runtime.video_input_writes, |_, _, cx| cx.notify()),
            cx.observe(&runtime.output, |this, _, cx| {
                this.sync_preview(cx);
                cx.notify();
            }),
        ];

        Self {
            runtime,
            draft: None,
            sources: Vec::new(),
            cameras: Vec::new(),
            audio_devices: Ok(Vec::new()),
            audio_channels,
            loading: false,
            busy: false,
            pending: 0,
            error: String::new(),
            settings_mode: false,
            settings_list,
            media_menu: None,
            inspected_tile: None,
            media_clipboard: None,
            media_drop: None,
            media_columns: None,
            media_filter: String::new(),
            source_menu: None,
            audio_source_menu: None,
            preview_updates: true,
            thumbnail_request: 0,
            discovery: None,
            name: None,
            name_subscription: None,
            preview: None,
            preview_source: None,
            _observers: observers,
            shown: false,
        }
    }

    /// The Inputs settings tab: the same state and device discovery, rendered as rows that save at once.
    pub fn for_settings(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        let mut view = Self::new(runtime, cx);
        view.settings_mode = true;
        view
    }

    #[cfg(test)]
    pub(crate) fn for_settings_with_formats(
        runtime: Runtime,
        cameras: Vec<(String, Vec<CameraMode>)>,
        sources: Vec<Value>,
        audio_devices: Vec<Value>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::for_settings(runtime, cx);
        view.sources = sources;
        view.audio_devices = Ok(audio_devices);
        view.preview_updates = false;
        view.cameras = cameras
            .into_iter()
            .map(|(name, modes)| CameraDevice {
                name,
                formats: CameraFormats::Available(modes),
            })
            .collect();
        view
    }

    pub fn show(&mut self, cx: &mut Context<Self>) {
        if self.shown {
            return;
        }
        self.shown = true;
        self.sync_preview(cx);
        if self.settings_mode {
            self.poll_sources(cx);
        }
    }

    pub fn hide(&mut self, cx: &mut Context<Self>) {
        if self.shown {
            self.shown = false;
            self.source_menu = None;
            self.audio_source_menu = None;
            self.media_menu = None;
            self.inspected_tile = None;
            self.discovery = None;
            self.audio_channels
                .update(cx, |channels, cx| channels.reset(cx));
            self.sync_preview(cx);
        }
    }

    pub(super) fn inputs(&self, cx: &gpui::App) -> Vec<Value> {
        let content = self.runtime.content.read(cx);
        let writes = self.runtime.video_input_writes.read(cx);
        if let Some(write) =
            writes.pending.iter().rev().find(|write| {
                write.path == content.workspace_path && write.request > writes.applied
            })
        {
            return write.inputs.clone();
        }
        content.workspace["videoInputs"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn linked_audio_inputs(&self, cx: &gpui::App) -> Vec<Value> {
        let content = self.runtime.content.read(cx);
        let output = self.runtime.output.read(cx);
        let mut inputs =
            orbit_host::effective_workspace_audio_inputs(&content.workspace, &output.settings)
                .as_array()
                .cloned()
                .unwrap_or_default();
        let writes = self.runtime.video_input_writes.read(cx);
        for write in &writes.pending {
            if write.path == content.workspace_path && write.request > writes.applied {
                if let Some(audio) = &write.audio {
                    let _ = audio.apply(&mut inputs, &write.inputs);
                }
            }
        }
        inputs
    }

    pub(super) fn live_id(&self, cx: &gpui::App) -> Option<String> {
        self.runtime.output.read(cx).live["liveVideoInputId"]
            .as_str()
            .map(str::to_string)
    }

    fn poll_sources(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        let host = self.runtime.host.clone();
        let task = cx.spawn(async move |view, cx| loop {
            let discovery = host.clone();
            let ndi = cx.background_spawn(async move { discovery.list_ndi_sources() });
            let cameras = cx.background_spawn(async { orbit_host::camera_devices::list_devices() });
            let audio_host = host.clone();
            let audio = cx.background_spawn(async move {
                audio_host.list_audio_input_devices().and_then(|devices| {
                    serde_json::from_value(devices).map_err(|error| error.to_string())
                })
            });
            let (sources, cameras, audio) = futures::join!(ndi, cameras, audio);
            let Ok(names) = view.update(cx, |view, cx| {
                view.loading = false;
                view.audio_devices = audio;
                if let Ok(sources) = sources {
                    view.sources = sources.into_iter().map(|source| json!(source)).collect();
                }
                if let Ok(names) = cameras {
                    view.cameras.retain(|camera| names.contains(&camera.name));
                    for name in names {
                        if !view.cameras.iter().any(|camera| camera.name == name) {
                            view.cameras.push(CameraDevice {
                                name,
                                formats: CameraFormats::Loading,
                            });
                        }
                    }
                }
                cx.notify();
                view.cameras
                    .iter()
                    .filter(|camera| !matches!(camera.formats, CameraFormats::Available(_)))
                    .map(|camera| camera.name.clone())
                    .collect::<Vec<_>>()
            }) else {
                break;
            };
            for name in names {
                let device = name.clone();
                let formats = cx
                    .background_spawn(
                        async move { orbit_host::camera_devices::list_formats(&device) },
                    )
                    .await;
                if view
                    .update(cx, |view, cx| {
                        if let Some(camera) =
                            view.cameras.iter_mut().find(|camera| camera.name == name)
                        {
                            camera.formats = match formats {
                                Ok(modes) => CameraFormats::Available(modes),
                                Err(_) => CameraFormats::Failed,
                            };
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
        });
        self.discovery = Some(task);
        cx.notify();
    }

    pub(super) fn trigger(&mut self, id: &str, item: &str, cx: &mut Context<Self>) {
        match selection(&self.inputs(cx), id) {
            Ok(id) => {
                self.error.clear();
                self.runtime.output.update(cx, |output, cx| {
                    output.edit_live(|live| {
                        live["liveVideoInputId"] = json!(id);
                        live["liveVideoInputMediaId"] = json!(item);
                        live["liveVideoInputStartedAtMs"] =
                            json!(crate::automation::announcements::now_ms() as u64);
                    });
                    cx.notify();
                });
            }
            Err(error) => self.error = error,
        }
        cx.notify();
    }

    /// `mutateInputs`: reads the latest snapshot, writes the changed list with its revision, and adopts the
    /// canonical answer unless the workspace changed meanwhile.
    pub(super) fn mutate(
        &mut self,
        change: impl FnOnce(&[Value]) -> Result<Vec<Value>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.mutate_with_audio(change, None, cx);
    }

    pub(super) fn mutate_with_audio(
        &mut self,
        change: impl FnOnce(&[Value]) -> Result<Vec<Value>, String> + Send + 'static,
        audio: Option<AudioEdit>,
        cx: &mut Context<Self>,
    ) {
        let path = self.runtime.content.read(cx).workspace_path.clone();
        if path.is_empty() {
            self.error = "videoInputs.workspaceRequired".into();
            cx.notify();
            return;
        }
        let before = self.inputs(cx);
        let next = match change(&before) {
            Ok(next) => next,
            Err(error) => {
                self.error = error;
                cx.notify();
                return;
            }
        };
        let request = self.runtime.video_input_writes.update(cx, |writes, cx| {
            writes.request += 1;
            writes.pending.push(PendingWrite {
                request: writes.request,
                path: path.clone(),
                inputs: next.clone(),
                audio: audio.clone(),
            });
            cx.notify();
            writes.request
        });
        self.pending += 1;
        self.busy = true;
        self.error.clear();
        let (host, scope) = (self.runtime.host.clone(), path.clone());
        let answer = self.runtime.lanes.workspace(&path, move |_| {
            let snapshot = host.invoke("readWorkspaceSnapshot", vec![json!(scope)])?;
            let current = snapshot["workspace"]["videoInputs"]
                .as_array()
                .ok_or("videoInputs.missing")?
                .clone();
            let next = super::model::merge_media(&before, &next, &current)?;
            let mut patch = json!({"videoInputs": next});
            if let Some(audio) = audio {
                let mut inputs = snapshot["effectiveAudioInputs"]
                    .as_array()
                    .ok_or("audioInputs.invalid")?
                    .clone();
                audio.apply(&mut inputs, &next)?;
                patch["audioInputs"] = json!(inputs);
            }
            let result = host.invoke(
                "saveWorkspaceContent",
                vec![json!(scope), patch, snapshot["revision"].clone()],
            )?;
            if !result["workspace"]["videoInputs"].is_array() {
                return Err("videoInputs.missing".into());
            }
            // The save answers with the saved sections only; the canonical workspace comes from a fresh read.
            let fresh = host.invoke("readWorkspaceSnapshot", vec![json!(scope)])?;
            Ok(json!({"workspace": fresh["workspace"], "revision": result["revision"]}))
        });
        let runtime = self.runtime.clone();
        cx.spawn(async move |view, cx| {
            let result = answer
                .await
                .map_err(|_| "The workspace queue stopped.".to_string())
                .and_then(|result| result);
            let parsed = match result {
                Ok(done) => {
                    cx.background_spawn(async move { Snapshot::parse(&done["workspace"]) })
                        .await
                }
                Err(error) => Err(error),
            };
            let error = cx.update(|cx| {
                let current = runtime.content.read(cx).workspace_path == path;
                let apply = runtime.video_input_writes.update(cx, |writes, cx| {
                    writes.pending.retain(|write| write.request != request);
                    let apply = current && request > writes.applied;
                    if apply && parsed.is_ok() {
                        writes.applied = request;
                    }
                    cx.notify();
                    apply
                });
                if !apply {
                    return None;
                }
                match parsed {
                    Ok(snapshot) => {
                        let inputs = snapshot.raw["videoInputs"].as_array();
                        let live = runtime.output.read(cx).live.clone();
                        let input = inputs.and_then(|inputs| {
                            inputs
                                .iter()
                                .find(|input| input["id"] == live["liveVideoInputId"])
                        });
                        let clear = !live["liveVideoInputId"].is_null()
                            && input.is_none_or(|input| {
                                !live["liveVideoInputMediaId"].is_null()
                                    && !input["mediaItems"]
                                        .as_array()
                                        .into_iter()
                                        .flatten()
                                        .any(|item| item["id"] == live["liveVideoInputMediaId"])
                            });
                        if clear {
                            runtime.output.update(cx, |output, cx| {
                                output.edit_live(|live| {
                                    live["liveVideoInputId"] = Value::Null;
                                    live["liveVideoInputMediaId"] = Value::Null;
                                    live["liveVideoInputStartedAtMs"] = Value::Null;
                                });
                                cx.notify();
                            });
                        }
                        runtime.content.update(cx, |content, cx| {
                            content.apply_canonical(snapshot);
                            cx.notify();
                        });
                    }
                    Err(error) => return Some(error),
                }
                None
            });
            view.update(cx, |view, cx| {
                view.pending -= 1;
                view.busy = view.pending > 0;
                if let Some(error) = error {
                    view.error = error;
                }
                view.sync_preview(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn add_media_item(&mut self, source_id: &str, cx: &mut Context<Self>) {
        self.insert_media_item(source_id, json!({"scale":"fit"}), cx);
    }

    fn insert_media_item(&mut self, source_id: &str, mut item: Value, cx: &mut Context<Self>) {
        let source_id = source_id.to_string();
        item["id"] = json!(uuid::Uuid::new_v4().to_string());
        self.mutate(
            move |inputs| {
                let order = inputs
                    .iter()
                    .flat_map(|input| input["mediaItems"].as_array().into_iter().flatten())
                    .filter_map(|item| item["order"].as_u64())
                    .max()
                    .unwrap_or_default()
                    .checked_add(1)
                    .ok_or("Video input media order is exhausted.")?;
                let mut next = inputs.to_vec();
                let input = next
                    .iter_mut()
                    .find(|input| input["id"] == source_id)
                    .ok_or("videoInputs.missing")?;
                if !input["mediaItems"].is_array() {
                    input["mediaItems"] = json!([]);
                }
                item["order"] = json!(order);
                input["mediaItems"]
                    .as_array_mut()
                    .ok_or("Video input media items must be an array.")?
                    .push(item);
                Ok(next)
            },
            cx,
        );
    }

    pub(super) fn edit_media_item(
        &mut self,
        id: String,
        edit: impl FnOnce(&mut Vec<Value>, usize) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.mutate(
            move |inputs| {
                let mut next = inputs.to_vec();
                let Some((items, index)) = next
                    .iter_mut()
                    .filter_map(|input| input.get_mut("mediaItems")?.as_array_mut())
                    .find_map(|items| {
                        let index = items.iter().position(|item| item["id"] == id)?;
                        Some((items, index))
                    })
                else {
                    return Err("videoInputs.missing".into());
                };
                edit(items, index);
                Ok(next)
            },
            cx,
        );
    }

    pub(super) fn patch_media_item(
        &mut self,
        id: String,
        key: &'static str,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        self.edit_media_item(id, move |items, index| items[index][key] = value, cx);
    }

    pub(super) fn remove_media_item(&mut self, id: String, cx: &mut Context<Self>) {
        self.edit_media_item(
            id,
            |items, index| {
                items.remove(index);
            },
            cx,
        );
    }

    pub(super) fn change_media_source(
        &mut self,
        id: String,
        source: String,
        cx: &mut Context<Self>,
    ) {
        self.mutate(
            move |inputs| {
                let mut next = inputs.to_vec();
                let item = next
                    .iter_mut()
                    .filter_map(|input| input["mediaItems"].as_array_mut())
                    .find_map(|items| {
                        let index = items.iter().position(|item| item["id"] == id)?;
                        Some(items.remove(index))
                    })
                    .ok_or("videoInputs.missing")?;
                let target = next
                    .iter_mut()
                    .find(|input| input["id"] == source)
                    .ok_or("videoInputs.missing")?;
                if target["mediaItems"].is_null() {
                    target["mediaItems"] = json!([]);
                }
                target["mediaItems"]
                    .as_array_mut()
                    .ok_or("Video input media items must be an array.")?
                    .push(item);
                Ok(next)
            },
            cx,
        );
    }

    pub(super) fn duplicate_media_item(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some((source, item)) = media_item(&self.inputs(cx), id) {
            if let Some(source_id) = source["id"].as_str() {
                self.insert_media_item(source_id, item.clone(), cx);
            }
        }
    }

    pub(super) fn copy_media_item(&mut self, id: String, cut: bool, cx: &mut Context<Self>) {
        if let Some((source, item)) = media_item(&self.inputs(cx), &id) {
            if let Some(source_id) = source["id"].as_str() {
                self.media_clipboard = Some((source_id.to_owned(), item.clone()));
                if cut {
                    self.remove_media_item(id, cx);
                }
            }
        }
    }

    pub(super) fn paste_media_item(&mut self, cx: &mut Context<Self>) {
        if let Some((source, item)) = self.media_clipboard.clone() {
            self.insert_media_item(&source, item, cx);
        }
    }

    pub(super) fn move_media_item(
        &mut self,
        source: String,
        target: String,
        cx: &mut Context<Self>,
    ) {
        if source == target {
            return;
        }
        self.mutate(
            move |inputs| {
                let mut list: Vec<_> = inputs
                    .iter()
                    .flat_map(|input| input["mediaItems"].as_array().into_iter().flatten())
                    .collect();
                list.sort_by_key(|item| item["order"].as_u64());
                let from = list
                    .iter()
                    .position(|item| item["id"] == source)
                    .ok_or("videoInputs.missing")?;
                let to = list
                    .iter()
                    .position(|item| item["id"] == target)
                    .ok_or("videoInputs.missing")?;
                let item = list.remove(from);
                list.insert(to, item);
                let orders: std::collections::HashMap<_, _> = list
                    .into_iter()
                    .enumerate()
                    .filter_map(|(index, item)| Some((item["id"].as_str()?, index + 1)))
                    .collect();
                let mut next = inputs.to_vec();
                for item in next
                    .iter_mut()
                    .filter_map(|input| input.get_mut("mediaItems")?.as_array_mut())
                    .flatten()
                {
                    if let Some(order) = item["id"].as_str().and_then(|id| orders.get(id)) {
                        item["order"] = json!(order);
                    }
                }
                Ok(next)
            },
            cx,
        );
    }

    pub fn begin_new(&mut self, cx: &mut Context<Self>) {
        self.thumbnail_request += 1;
        self.draft = Some(json!({
            "id": format!("video-input-{}", uuid::Uuid::new_v4()),
            "title": "",
        }));
        self.name = None;
        self.sync_preview(cx);
        cx.notify();
    }

    pub fn begin_edit(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(input) = self.inputs(cx).into_iter().find(|input| input["id"] == id) else {
            return;
        };
        self.thumbnail_request += 1;
        self.draft = Some(input);
        self.name = None;
        self.sync_preview(cx);
        cx.notify();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.thumbnail_request += 1;
        self.draft = None;
        self.name = None;
        self.sync_preview(cx);
        cx.notify();
    }

    pub(super) fn edit_draft(&mut self, change: impl FnOnce(&mut Value), cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.as_mut() {
            change(draft);
            self.sync_preview(cx);
            cx.notify();
        }
    }

    pub(super) fn choose_source(
        &mut self,
        create: bool,
        source: Option<(&'static str, Value)>,
        cx: &mut Context<Self>,
    ) {
        self.error.clear();
        if create {
            self.begin_new(cx);
        }
        self.edit_draft(
            |draft| {
                if let Some(draft) = draft.as_object_mut() {
                    draft.remove("cameraSource");
                    draft.remove("ndiSource");
                    if let Some((key, value)) = source {
                        draft.insert(key.into(), value);
                    }
                }
            },
            cx,
        );
        if self.settings_mode {
            self.autosave(cx);
        }
    }

    /// Starts or stops the preview so that it follows the draft and never competes with program output.
    pub(super) fn sync_preview(&mut self, cx: &mut Context<Self>) {
        if !self.shown || (self.draft.is_none() && self.inspected_tile.is_none()) {
            self.preview = None;
            self.preview_source = None;
            return;
        }
        let live = self.live_id(cx);
        let inputs = self.inputs(cx);
        let draft = if self.settings_mode {
            self.draft.as_ref()
        } else {
            self.inspected_tile
                .as_deref()
                .and_then(|id| media_item(&inputs, id).map(|(input, _)| input))
        };
        let wanted = draft.and_then(|draft| {
            let id = draft["id"].as_str()?;
            let has_source = !draft["ndiSource"].is_null() || !draft["cameraSource"].is_null();
            let device = draft["cameraSource"]["deviceName"].as_str();
            let device_on_air = device.is_some_and(|device| {
                live.as_deref().is_some_and(|live| {
                    inputs.iter().any(|input| {
                        input["id"] == live && input["cameraSource"]["deviceName"] == device
                    })
                })
            });
            (!device_on_air
                && has_source
                && preview_allowed(id, Some(id), live.as_deref())
                && validate_source(draft))
            .then(|| draft.clone())
        });
        match wanted {
            None => {
                self.preview = None;
                self.preview_source = None;
            }
            Some(draft) => {
                let same = self.preview.as_ref().is_some_and(|preview| {
                    preview.input == draft["id"].as_str().unwrap_or("")
                        && self.preview_source.as_ref() == Some(&source_of(&draft))
                });
                if !self.preview_updates {
                    if same {
                        if let Some(preview) = &mut self.preview {
                            preview.task = None;
                            preview.camera = None;
                        }
                    } else {
                        self.preview = None;
                        self.preview_source = None;
                    }
                } else if !same
                    || self
                        .preview
                        .as_ref()
                        .is_some_and(|preview| preview.task.is_none())
                {
                    self.start_preview(draft, cx);
                }
            }
        }
    }
}

pub(super) fn validate_source(draft: &Value) -> bool {
    if draft["cameraSource"].is_null() {
        ndi_valid(&draft["ndiSource"])
    } else {
        camera_valid(&draft["cameraSource"])
    }
}

pub(crate) fn video_input_label(input: &Value, index: usize, t: &Translator) -> String {
    input["title"]
        .as_str()
        .filter(|title| !title.trim().is_empty())
        .map_or_else(
            || format!("{} {}", t.t("inputs.slot"), index + 1),
            str::to_owned,
        )
}

pub(crate) fn video_only_audio(input: &Value, video_inputs: &[Value]) -> bool {
    input["videoOnly"].as_bool().unwrap_or_else(|| {
        input["behaviorMode"] == "off"
            && input["title"].is_string()
            && input["title"] == input["capture"]["deviceName"]
            && input["linkedVideoInputIds"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && video_inputs
                .iter()
                .any(|video| video["audioInputId"] == input["id"])
    })
}

pub(super) fn source_of(draft: &Value) -> Value {
    if draft["cameraSource"].is_null() {
        draft["ndiSource"].clone()
    } else {
        draft["cameraSource"].clone()
    }
}

pub(super) fn media_item<'a>(inputs: &'a [Value], id: &str) -> Option<(&'a Value, &'a Value)> {
    inputs.iter().find_map(|input| {
        input["mediaItems"]
            .as_array()?
            .iter()
            .find(|item| item["id"] == id)
            .map(|item| (input, item))
    })
}
