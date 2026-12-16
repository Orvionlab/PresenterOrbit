//! The composition root of the state runtime: the slice entities, the persistence lanes, and the optimistic then
//! canonical persistence flow of `workspace-content-persistence.ts`.
//!
//! Every semantic mutation goes through [`Runtime::persist`]. It applies the optimistic change to the slices, sends
//! the mutation through the workspace lane with the revision accepted so far, and replaces the optimistic data
//! with the canonical workspace the host returns. A stale revision refreshes the slices from
//! `readWorkspaceSnapshot`, never `loadWorkspace`, and replays the mutation once only if it addresses stable ids.

use gpui::{App, AppContext, AsyncApp, Entity};
use orbit_host::Host;
use orbit_ui::Translator;
use serde_json::{json, Value};
use std::{cell::RefCell, rc::Rc, sync::atomic::Ordering};

use super::lane::Lanes;
use super::slices::{Content, ContentPreview, Status, Ui};
use crate::collections::model::Snapshot;
use crate::collections::search::Search;

/// The host's message for a revision conflict. A conflict is the only error that is refreshed and replayed.
const STALE_REVISION: &str = "Workspace changed since revision";

type PreviewWrites = Rc<RefCell<Option<futures::channel::oneshot::Receiver<()>>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Library,
    Playlist,
}

impl Kind {
    fn method(self) -> &'static str {
        match self {
            Self::Library => "mutatePresentationLibrary",
            Self::Playlist => "mutatePresentationPlaylist",
        }
    }
}

/// The optimistic change of one mutation, applied to the content and the transient state before the host answers.
pub type Optimistic = Box<dyn FnOnce(&mut Content, &mut Ui)>;

pub struct Persist {
    pub kind: Kind,
    pub mutation: Value,
    pub optimistic: Optimistic,
    pub content_preview: Option<u64>,
    preview: Option<ContentPreview>,
}

impl Persist {
    pub fn new(
        kind: Kind,
        mutation: Value,
        optimistic: impl FnOnce(&mut Content, &mut Ui) + 'static,
    ) -> Self {
        Self {
            kind,
            mutation,
            optimistic: Box::new(optimistic),
            content_preview: None,
            preview: None,
        }
    }

    pub fn with_content_preview(mut self, change: impl Fn(&mut Content) + 'static) -> Self {
        self.preview = Some(Rc::new(change));
        self
    }
}

/// A host call that belongs to the output: on the output process when the host routes there, otherwise on the
/// host itself. Blocks.
pub fn output_call(host: &Host, method: &str, args: Vec<Value>) -> Result<Value, String> {
    match host.try_state::<crate::output_process::OutputRoute>() {
        None => host.invoke(method, args),
        Some(route) => route
            .0
            .get()
            .ok_or("The output process has not started yet.")?
            .invoke(method, args),
    }
}

pub fn control_playback(host: &Host, command: Value) -> Result<Value, String> {
    let route = host.try_state::<crate::output_process::OutputRoute>();
    let mirror = route.filter(|_| {
        command.get("mediaSelectionId").is_some()
            || command.get("announcementSelectionId").is_some()
    });
    if let Some(route) = mirror {
        let prepare_seek = command["action"] == "seek" && command.get("mediaSelectionId").is_some();
        let ticket = prepare_seek.then(|| route.3.fetch_add(1, Ordering::Relaxed) + 1);
        let superseded = || ticket.is_some_and(|ticket| route.3.load(Ordering::Relaxed) != ticket);
        let _seek = route
            .2
            .lock()
            .map_err(|_| "The preview seek queue is unavailable.")?;
        if superseded() {
            return Ok(json!({"ok": true}));
        }
        let mut prepare = command.clone();
        prepare["prepareSeek"] = json!(true);
        return std::thread::scope(|scope| {
            // The program takes the seek as soon as its own decoder is ready. The local
            // preview prepares in parallel and only holds back its own clock.
            let preview = prepare_seek
                .then(|| scope.spawn(|| host.invoke("controlPlayback", vec![prepare.clone()])));
            let program = (|| {
                if prepare_seek {
                    output_call(host, "controlPlayback", vec![prepare.clone()])?;
                    // Dragging the transport can issue another seek while FFmpeg prepares this one.
                    if superseded() {
                        return Ok(None);
                    }
                }
                output_call(host, "controlPlayback", vec![command.clone()]).map(Some)
            })();
            let prepared = preview.map_or(Ok(()), |preview| {
                preview
                    .join()
                    .map_err(|_| "Preview seek preparation stopped.".to_string())?
                    .map(drop)
            });
            let Some(result) = program? else {
                return Ok(json!({"ok": true}));
            };
            // The live preview renders from the UI host's own playback clock.
            if result["revision"].is_u64() {
                host.invoke("controlPlayback", vec![command])?;
                host.align_preview_video(
                    result
                        .get("programVideoClocks")
                        .ok_or("Missing program video clocks.")?
                        .clone(),
                )?;
            }
            // The program already moved, so the preview clock follows it even when its preparation failed.
            prepared?;
            Ok(result)
        });
    }
    output_call(host, "controlPlayback", vec![command])
}

#[derive(Clone)]
pub struct Runtime {
    pub host: Host,
    pub lanes: Lanes,
    preview_writes: PreviewWrites,
    selection: Rc<RefCell<super::selection::Store>>,
    pub content: Entity<Content>,
    pub ui: Entity<Ui>,
    pub status: Entity<Status>,
    pub search: Entity<Search>,
    pub output: Entity<crate::output::scene::Output>,
    pub capture: Entity<crate::output::capture::CaptureState>,
    pub frames: crate::output::preview::Frames,
    pub theme_previews: Entity<crate::theme_picker::ThemePreviews>,
    pub text_files: Entity<super::text_files::TextFiles>,
    pub video_input_writes: Entity<crate::media::video_inputs::VideoInputWrites>,
    /// Every mutation sent to the host, in order, for the tests that replay them.
    #[cfg(test)]
    pub sent: std::rc::Rc<std::cell::RefCell<Vec<(&'static str, Value)>>>,
}

/// `isReplaySafePresentationLibraryMutation`: intents addressed by stable ids can run again on a refreshed
/// workspace. Content, structural, and position-based intents cannot.
pub fn replay_safe_library_mutation(mutation: &Value) -> bool {
    const SAFE: [&str; 16] = [
        "create",
        "createPresentation",
        "rename",
        "setTheme",
        "reorder",
        "delete",
        "copyItems",
        "addItems",
        "moveItems",
        "deleteItems",
        "createArrangement",
        "duplicateArrangement",
        "renameArrangement",
        "setSelectedArrangement",
        "deleteArrangement",
        "addArrangementSection",
    ];
    const SAFE_ITEM_OPERATIONS: [&str; 7] = [
        "setTitle",
        "setOperatorNotes",
        "setSlideEnabled",
        "setSlidesEnabled",
        "setSlideGroup",
        "setSlideTheme",
        "setSlideMedia",
    ];
    match mutation["type"].as_str() {
        Some("createPresentation") if is_set(mutation, "placeholderId") => false,
        Some("mutateItem") if mutation["operation"]["type"] == "insertMediaSlides" => {
            non_empty_array(&mutation["operation"], "newSlideIds")
        }
        Some("mutateItem") if mutation["operation"]["type"] == "insertBlankSlide" => mutation
            ["operation"]["newSlideId"]
            .as_str()
            .is_some_and(|id| !id.trim().is_empty()),
        Some("mutateItem") => mutation["operation"]["type"]
            .as_str()
            .is_some_and(|operation| SAFE_ITEM_OPERATIONS.contains(&operation)),
        Some(kind) => SAFE.contains(&kind),
        None => false,
    }
}

fn is_set(mutation: &Value, field: &str) -> bool {
    !mutation[field].is_null()
}

fn non_empty_array(mutation: &Value, field: &str) -> bool {
    mutation[field]
        .as_array()
        .is_some_and(|list| !list.is_empty())
}

/// `isReplaySafePresentationPlaylistMutation`: entry mutations that address an occurrence by position replay only
/// when they carry complete anchors, because a refreshed list could put another entry at that index.
pub fn replay_safe_playlist_mutation(mutation: &Value) -> bool {
    match mutation["type"].as_str() {
        Some("deleteEntry") => non_empty_array(mutation, "entryAnchors"),
        Some("setPlaceholderLink") => {
            is_set(mutation, "entryIndex") && is_set(mutation, "expectedEntry")
        }
        Some("reorderEntries") => {
            mutation["entryAnchors"].as_array().map(Vec::len)
                == mutation["entryIds"].as_array().map(Vec::len)
                && is_set(mutation, "targetEntryIndex")
                && is_set(mutation, "targetExpectedEntry")
        }
        Some("copyEntry") => {
            let has_target_anchor =
                is_set(mutation, "targetEntryIndex") || is_set(mutation, "expectedTargetEntry");
            let complete_target_anchor =
                is_set(mutation, "targetEntryIndex") && is_set(mutation, "expectedTargetEntry");
            let has_target_id = mutation["targetEntryId"]
                .as_str()
                .is_some_and(|id| !id.is_empty());
            if (has_target_anchor || has_target_id) && !complete_target_anchor {
                return false;
            }
            if mutation.get("sourcePlaylistId").is_none() {
                return true;
            }
            is_set(mutation, "sourceEntryIndex") && is_set(mutation, "expectedSourceEntry")
        }
        Some(_) => true,
        None => false,
    }
}

impl Kind {
    fn replay_safe(self, mutation: &Value) -> bool {
        match self {
            Self::Library => replay_safe_library_mutation(mutation),
            Self::Playlist => replay_safe_playlist_mutation(mutation),
        }
    }
}

/// What the lane's answer carries: the response without its workspace, and the workspace parsed off the UI thread.
struct Accepted {
    response: Value,
    snapshot: Snapshot,
}

impl Runtime {
    /// Keep an edit visible over earlier workspace snapshots while its write is queued.
    pub fn save_preview(
        &self,
        cx: &mut App,
        kind: Kind,
        mutation: Value,
        change: impl Fn(&mut Content) + 'static,
    ) -> gpui::Task<()> {
        let task = self.save_preview_checked(cx, kind, mutation, change);
        cx.spawn(async move |_| {
            task.await;
        })
    }

    pub fn save_preview_checked(
        &self,
        cx: &mut App,
        kind: Kind,
        mutation: Value,
        change: impl Fn(&mut Content) + 'static,
    ) -> gpui::Task<bool> {
        let (id, load) = self.content.update(cx, |content, cx| {
            let id = content.preview_content(
                Rc::new(change),
                kind == Kind::Library && mutation["type"] == "mutateItem",
            );
            cx.notify();
            (id, content.load_generation)
        });
        let mut request = Persist::new(kind, mutation, |_, _| {});
        request.content_preview = Some(id);
        self.queue_preview_write(cx, request, load)
    }

    fn queue_preview_write(&self, cx: &mut App, request: Persist, load: u64) -> gpui::Task<bool> {
        let (finished, next) = futures::channel::oneshot::channel();
        let previous = self.preview_writes.replace(Some(next));
        let runtime = self.clone();
        cx.spawn(async move |cx| {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            let saved = cx.update(|cx| runtime.content.read(cx).load_generation) == load
                && runtime.persist(cx, request).await.is_some();
            let _ = finished.send(());
            saved
        })
    }

    pub fn new(host: Host, lanes: Lanes, cx: &mut App) -> Self {
        let content = cx.new(|_| Content::default());
        let theme_previews = cx.new(|cx| crate::theme_picker::ThemePreviews::new(&content, cx));
        let runtime = Self {
            host,
            lanes,
            preview_writes: Default::default(),
            selection: Default::default(),
            content,
            theme_previews,
            ui: cx.new(|_| Ui::default()),
            status: cx.new(|_| Status::default()),
            search: cx.new(|_| Search::new()),
            output: cx.new(|_| crate::output::scene::Output::default()),
            capture: cx.new(|_| crate::output::capture::CaptureState::default()),
            frames: Default::default(),
            text_files: cx.new(|_| super::text_files::TextFiles::default()),
            video_input_writes: cx.new(|_| Default::default()),
            #[cfg(test)]
            sent: Default::default(),
        };
        super::text_files::start(&runtime, cx);
        crate::output::capture::CaptureState::poll(&runtime.capture, runtime.host.clone(), cx);
        runtime
    }

    pub fn load_selection(&self, store: super::selection::Store) {
        *self.selection.borrow_mut() = store;
    }

    pub fn load_workspace(&self, snapshot: Snapshot, cx: &mut App) {
        self.content.update(cx, |content, cx| {
            content.load(snapshot);
            cx.notify();
        });
        self.edit_ui(cx, |content, ui| {
            ui.select_loaded(content);
            self.selection.borrow().restore(content, ui);
        });
    }

    pub fn remember_selection(&self, cx: &App) {
        self.selection
            .borrow_mut()
            .remember(&self.lanes, self.content.read(cx), self.ui.read(cx));
    }

    pub fn preview_preferences(&self, path: &str) -> crate::output::scene::PreviewPreferences {
        self.selection.borrow().preview(path)
    }

    /// Sets top-level workspace keys. Many views share the workspace, so editing it
    /// copies the whole tree: that copy, and freeing the old tree, run off the UI thread.
    pub fn set_workspace_keys(&self, entries: Vec<(String, Value)>, cx: &mut App) {
        self.set_workspace_keys_then(entries, |_| {}, cx);
    }

    /// Like [`Self::set_workspace_keys`]; `then` runs once the keys are shown.
    pub fn set_workspace_keys_then(
        &self,
        entries: Vec<(String, Value)>,
        then: impl FnOnce(&mut Content) + 'static,
        cx: &mut App,
    ) {
        let content = self.content.read(cx);
        let entries = entries
            .into_iter()
            .filter(|(key, value)| content.workspace_key(key) != value)
            .collect::<Vec<_>>();
        if entries.is_empty() {
            return self.content.update(cx, |content, cx| {
                then(content);
                cx.notify();
            });
        }
        let (base, token) = self.content.update(cx, |content, _| {
            content.next_key_edit += 1;
            for (key, value) in &entries {
                content
                    .key_edits
                    .insert(key.clone(), (content.next_key_edit, value.clone()));
            }
            (content.workspace.clone(), content.next_key_edit)
        });
        let content = self.content.clone();
        cx.spawn(async move |cx| {
            let (base, edited, entries) = cx
                .background_spawn(async move {
                    let mut workspace = (*base).clone();
                    for (key, value) in &entries {
                        workspace[key.as_str()] = value.clone();
                    }
                    (base, std::sync::Arc::new(workspace), entries)
                })
                .await;
            let replaced = cx.update(|cx| {
                content.update(cx, |content, cx| {
                    // A newer edit of the same key, made after this one, wins whichever copy finishes first.
                    let current = entries
                        .into_iter()
                        .filter(|(key, _)| {
                            content.key_edits.get(key).map(|(edit, _)| *edit) == Some(token)
                        })
                        .collect::<Vec<_>>();
                    for (key, _) in &current {
                        content.key_edits.remove(key);
                    }
                    if current.is_empty() {
                        return None;
                    }
                    let replaced = if std::sync::Arc::ptr_eq(&content.workspace, &base) {
                        Some(std::mem::replace(&mut content.workspace, edited))
                    } else {
                        let workspace = std::sync::Arc::make_mut(&mut content.workspace);
                        for (key, value) in current {
                            workspace[key.as_str()] = value;
                        }
                        None
                    };
                    then(content);
                    cx.notify();
                    replaced
                })
            });
            cx.background_spawn(async move { drop((base, replaced)) })
                .detach();
        })
        .detach();
    }

    pub fn edit_preview(&self, cx: &mut App, edit: impl FnOnce(&mut crate::output::scene::Output)) {
        let preview = self.output.update(cx, |output, cx| {
            edit(output);
            cx.notify();
            output.preview.clone()
        });
        self.selection.borrow_mut().remember_preview(
            &self.lanes,
            self.content.read(cx).workspace_path.clone(),
            preview,
        );
    }

    pub fn finish_selection_save(&self) {
        self.selection.borrow_mut().finish();
    }

    /// Changes the transient state with the content at hand, and notifies the observers.
    pub fn edit_ui(&self, cx: &mut App, change: impl FnOnce(&Content, &mut Ui)) {
        self.ui.update(cx, |ui, cx| {
            change(self.content.read(cx), ui);
            cx.notify();
        });
    }

    pub fn translator(cx: &App) -> Translator {
        *cx.global::<Translator>()
    }

    /// Runs one host call on a lane thread and parses its workspace on a background thread.
    async fn run(
        &self,
        cx: &AsyncApp,
        kind: Kind,
        path: &str,
        mutation: &Value,
    ) -> Result<Accepted, String> {
        #[cfg(test)]
        self.sent
            .borrow_mut()
            .push((kind.method(), mutation.clone()));
        let (host, path_for_call, mutation_for_call) =
            (self.host.clone(), path.to_string(), mutation.clone());
        let answer = self.lanes.workspace(path, move |revision| {
            host.invoke(
                kind.method(),
                vec![json!(path_for_call), mutation_for_call, json!(revision)],
            )
        });
        let response = answer
            .await
            .map_err(|_| "The workspace queue stopped.".to_string())??;
        parse_response(cx, response).await
    }

    /// `readWorkspaceSnapshot` outside the queue: it reads, it never activates a workspace.
    pub async fn read_snapshot(&self, cx: &AsyncApp, path: &str) -> Result<Snapshot, String> {
        let (host, lanes_revisions, path) = (
            self.host.clone(),
            self.lanes.revisions().clone(),
            path.to_string(),
        );
        let loaded = cx
            .background_spawn(async move {
                let response = host.invoke("readWorkspaceSnapshot", vec![json!(path)])?;
                lanes_revisions.remember_workspace(&path, &response);
                Ok::<_, String>(response)
            })
            .await?;
        parse_response(cx, loaded)
            .await
            .map(|accepted| accepted.snapshot)
    }

    fn current_path(&self, cx: &AsyncApp) -> String {
        cx.update(|cx| self.content.read(cx).workspace_path.clone())
    }

    fn apply_canonical(&self, cx: &AsyncApp, snapshot: Snapshot) {
        cx.update(|cx| {
            self.content.update(cx, |content, cx| {
                content.apply_canonical(snapshot);
                cx.notify();
            });
            if self.output.read(cx).live["liveItemId"]
                .as_str()
                .is_some_and(|id| !self.content.read(cx).items.contains(id))
            {
                crate::cues::actions::clear(self, "slide", cx);
            }
        });
    }

    pub fn accept_mcp_mutation(&self, payload: &Value, cx: &mut App) {
        let runtime = self.clone();
        let response = payload.clone();
        cx.spawn(async move |cx| {
            let response = if let Some(path) = response["workspacePath"].as_str() {
                if runtime.current_path(cx) != path {
                    return;
                }
                let path = response["workspacePath"].clone();
                let host = runtime.host.clone();
                let Ok(snapshot) = cx
                    .background_spawn(
                        async move { host.invoke("readWorkspaceSnapshot", vec![path]) },
                    )
                    .await
                else {
                    return;
                };
                snapshot
            } else {
                response
            };
            let Ok(accepted) = parse_response(cx, response).await else {
                return;
            };
            let path = &accepted.snapshot.workspace_path;
            let revisions = runtime.lanes.revisions();
            if runtime.current_path(cx) == *path
                && accepted.response["revision"]
                    .as_u64()
                    .is_some_and(|revision| revision >= revisions.workspace(path))
            {
                revisions.remember_workspace(path, &accepted.response);
                cx.update(|cx| {
                    runtime.output.update(cx, |output, cx| {
                        let missing = |field: &str, collection: &str| {
                            output.live[field].as_str().is_some_and(|id| {
                                !accepted.snapshot.raw[collection]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .any(|entry| {
                                        entry["id"] == id
                                            && (collection != "videoInputs"
                                                || entry["cameraSource"].is_object()
                                                || entry["ndiSource"].is_object())
                                    })
                            })
                        };
                        let video = missing("liveVideoInputId", "videoInputs");
                        let look = missing("activeAudienceLookId", "audienceLooks");
                        if video || look {
                            output.edit_live(|live| {
                                if video {
                                    live["liveVideoInputSettings"] = Value::Null;
                                    live["liveVideoInputId"] = Value::Null;
                                    live["liveVideoInputMediaId"] = Value::Null;
                                    live["liveVideoInputStartedAtMs"] = Value::Null;
                                }
                                if look {
                                    live["activeAudienceLookId"] = Value::Null;
                                }
                            });
                            if look {
                                output.audience_look = None;
                            }
                            cx.notify();
                        }
                    });
                });
                runtime.apply_canonical(cx, accepted.snapshot);
                if let Some(deleted) = accepted.response["deletedPlaylistIds"].as_array() {
                    cx.update(|cx| {
                        runtime.ui.update(cx, |ui, cx| {
                            if deleted.iter().any(|id| *id == ui.selected_playlist_id) {
                                ui.selected_playlist_id.clear();
                                ui.selected_documents.clear();
                                ui.document_anchor = None;
                            }
                            ui.selected_playlist_ids.retain(|selected| {
                                !deleted.iter().any(|id| id == selected.as_str())
                            });
                            ui.playlist_anchor = None;
                            ui.playlist_menu = None;
                            cx.notify();
                        });
                    });
                }
            }
        })
        .detach();
    }

    fn set_status(&self, cx: &AsyncApp, key: &str, values: &[(&str, &str)]) {
        cx.update(|cx| {
            let message = Self::translator(cx).format(key, values);
            self.status.update(cx, |status, cx| {
                status.message = message;
                cx.notify();
            });
        });
    }

    /// The optimistic then canonical flow. Returns the host's response (without its workspace) when it accepted
    /// the mutation, and `None` when there is no workspace, the workspace changed meanwhile, or the host rejected
    /// the mutation; a rejection is reported in the status line.
    pub async fn persist(&self, cx: &AsyncApp, request: Persist) -> Option<Value> {
        let Persist {
            kind,
            mutation,
            optimistic,
            mut content_preview,
            preview,
        } = request;
        let (path, before, requested) = cx.update(|cx| {
            let before = self.ui.read(cx).clone();
            self.content.update(cx, |content, cx| {
                if let Some(preview) = preview {
                    content_preview = Some(content.preview_content(preview, false));
                }
                self.ui.update(cx, |ui, cx| {
                    optimistic(content, ui);
                    // `applyRequestedWorkspaceState` closes the context menu and the item rename on every request.
                    ui.document_menu = None;
                    ui.rename_item_id.clear();
                    cx.notify();
                });
                cx.notify();
            });
            let requested = self.ui.read(cx).clone();
            (
                self.content.read(cx).workspace_path.clone(),
                before,
                requested,
            )
        });
        if path.is_empty() {
            return None;
        }

        let result = self.run_with_replay(cx, kind, &path, &mutation).await;
        match result {
            Ok(None) => None,
            Ok(Some(accepted)) => {
                if self.current_path(cx) != path {
                    return None;
                }
                if let Some(id) = content_preview {
                    cx.update(|cx| {
                        self.content
                            .update(cx, |content, _| content.finish_content_preview(id))
                    });
                }
                if accepted.response["revision"]
                    .as_u64()
                    .is_none_or(|revision| revision >= self.lanes.revisions().workspace(&path))
                {
                    self.apply_canonical(cx, accepted.snapshot);
                }
                Some(accepted.response)
            }
            Err(error) => {
                if self.current_path(cx) == path {
                    if let Some(id) = content_preview {
                        cx.update(|cx| {
                            self.content
                                .update(cx, |content, _| content.finish_content_preview(id))
                        });
                        if let Ok(snapshot) = self.read_snapshot(cx, &path).await {
                            if self.current_path(cx) == path {
                                self.apply_canonical(cx, snapshot);
                            }
                        }
                    }
                    if kind == Kind::Playlist || mutation["type"] == "createPresentation" {
                        cx.update(|cx| {
                            self.ui.update(cx, |ui, cx| {
                                ui.restore_unchanged(&before, &requested);
                                cx.notify();
                            });
                        });
                    }
                    self.set_status(cx, "status.workspace.saveFailed", &[("error", &error)]);
                }
                None
            }
        }
    }

    /// `Ok(None)` means the active workspace changed while the mutation ran.
    async fn run_with_replay(
        &self,
        cx: &AsyncApp,
        kind: Kind,
        path: &str,
        mutation: &Value,
    ) -> Result<Option<Accepted>, String> {
        match self.run(cx, kind, path, mutation).await {
            Ok(accepted) => Ok(Some(accepted)),
            Err(error) if error.contains(STALE_REVISION) => {
                let snapshot = self.read_snapshot(cx, path).await?;
                if self.current_path(cx) != path {
                    return Ok(None);
                }
                self.apply_canonical(cx, snapshot);
                if !kind.replay_safe(mutation) {
                    return Err(error);
                }
                self.run(cx, kind, path, mutation).await.map(Some)
            }
            Err(error) => Err(error),
        }
    }
}

async fn parse_response(cx: &AsyncApp, mut response: Value) -> Result<Accepted, String> {
    cx.background_spawn(async move {
        let workspace = response["workspace"].take();
        let snapshot = Snapshot::parse(&workspace)?;
        Ok(Accepted { response, snapshot })
    })
    .await
}
