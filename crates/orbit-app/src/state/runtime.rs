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

/// One presentation the host saved, built into the confirmed library of `version` off the UI thread.
struct SavedRecord {
    version: u64,
    library: orbit_host::workspace_document::Presentations,
    id: String,
    keys: serde_json::Map<String, Value>,
}

/// What a mutation answer changes in the content.
enum Canonical {
    Workspace(Snapshot),
    Record(SavedRecord),
    /// The confirmed workspace of `generation` with the keys the host changed.
    Keys {
        generation: u64,
        snapshot: Snapshot,
    },
    Unchanged,
}

struct Answer {
    response: Value,
    canonical: Canonical,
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

    /// Sets top-level workspace keys that differ from what is shown. Copies only the changed keys.
    pub fn set_workspace_keys(&self, entries: Vec<(String, Value)>, cx: &mut App) {
        self.set_workspace_keys_then(entries, |_| {}, cx);
    }

    /// Like [`Self::set_workspace_keys`]; `then` runs with the keys set.
    pub fn set_workspace_keys_then(
        &self,
        entries: Vec<(String, Value)>,
        then: impl FnOnce(&mut Content),
        cx: &mut App,
    ) {
        self.content.update(cx, |content, cx| {
            for (key, value) in entries {
                content.set_confirmed_key(&key, value);
            }
            then(content);
            cx.notify();
        });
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

    /// Runs one host call on a lane thread and parses its answer on a background thread. An edit of one
    /// presentation answers with the saved presentation only.
    async fn run(
        &self,
        cx: &AsyncApp,
        kind: Kind,
        path: &str,
        mutation: &Value,
    ) -> Result<Answer, String> {
        #[cfg(test)]
        self.sent
            .borrow_mut()
            .push((kind.method(), mutation.clone()));
        let (host, path_for_call, mutation_for_call) =
            (self.host.clone(), path.to_string(), mutation.clone());
        let answer = self.lanes.workspace(path, move |revision| {
            host.invoke(
                kind.method(),
                vec![
                    json!(path_for_call),
                    mutation_for_call,
                    json!(revision),
                    json!("records"),
                ],
            )
        });
        let mut response = answer
            .await
            .map_err(|_| "The workspace queue stopped.".to_string())??;
        if response.get("workspace").is_some() {
            let accepted = parse_response(cx, response).await?;
            return Ok(Answer {
                response: accepted.response,
                canonical: Canonical::Workspace(accepted.snapshot),
            });
        }
        if response.get("keys").is_some() {
            let (keys, library) = (response["keys"].take(), response["library"].take());
            let (base, items, generation) = cx.update(|cx| {
                let content = self.content.read(cx);
                (
                    content.confirmed_workspace(),
                    content.committed_items(),
                    content.confirmed_generation,
                )
            });
            let snapshot = cx
                .background_spawn(async move { changed_snapshot(base, items, keys, library) })
                .await?;
            return Ok(Answer {
                response,
                canonical: Canonical::Keys {
                    generation,
                    snapshot,
                },
            });
        }
        let record = response["record"].take();
        if record.is_null() {
            return Ok(Answer {
                response,
                canonical: Canonical::Unchanged,
            });
        }
        let (library, version) = cx.update(|cx| {
            let workspace = &self.content.read(cx).workspace;
            (
                workspace.presentations().cloned(),
                workspace.version("library"),
            )
        });
        let keys = response["keys"].take();
        let path = path.to_string();
        let saved = cx
            .background_spawn(async move {
                let index = record["index"]
                    .as_u64()
                    .ok_or("The saved presentation has no position.")?
                    as usize;
                let mut record = record;
                let item = record["item"].take();
                let id = item["id"]
                    .as_str()
                    .ok_or("The saved presentation has no id.")?
                    .to_string();
                let library = library
                    .and_then(|library| super::workspace::put_record(&library, index, item, &path))
                    .ok_or("The saved presentation is not where the library has it.")?;
                let keys = match keys {
                    Value::Object(keys) => keys,
                    _ => return Err("The saved presentation has no keys.".to_string()),
                };
                Ok::<_, String>(SavedRecord {
                    version,
                    library,
                    id,
                    keys,
                })
            })
            .await?;
        Ok(Answer {
            response,
            canonical: Canonical::Record(saved),
        })
    }

    /// Shows what the host confirmed. A record built on a library that changed meanwhile reads the workspace instead.
    async fn apply_answer(&self, cx: &AsyncApp, path: &str, canonical: Canonical) {
        match canonical {
            Canonical::Workspace(snapshot) => self.apply_canonical(cx, snapshot),
            Canonical::Keys {
                generation,
                snapshot,
            } => {
                let current = cx.update(|cx| self.content.read(cx).confirmed_generation);
                if current == generation {
                    self.apply_canonical(cx, snapshot);
                } else {
                    self.refresh_after_answer(cx, path).await;
                }
            }
            Canonical::Unchanged => cx.update(|cx| {
                self.content.update(cx, |content, cx| {
                    content.restore_canonical_items();
                    cx.notify();
                })
            }),
            Canonical::Record(saved) => {
                let applied = cx.update(|cx| {
                    self.content.update(cx, |content, cx| {
                        cx.notify();
                        content.apply_record(saved.version, saved.library, &saved.id, saved.keys)
                    })
                });
                match applied {
                    Ok(true) => {}
                    Ok(false) => self.refresh_after_answer(cx, path).await,
                    Err(error) => {
                        self.set_status(cx, "status.workspace.saveFailed", &[("error", &error)]);
                        self.refresh_after_answer(cx, path).await;
                    }
                }
            }
        }
    }

    /// The workspace a write answer leaves, for views that apply it themselves: its whole `workspace`, or the confirmed
    /// workspace with what the answer carries (`keys` and `library`, or some `workspace` keys). Read again when the
    /// confirmed workspace changes while this is built.
    pub async fn answered_snapshot(
        &self,
        cx: &AsyncApp,
        path: &str,
        mut response: Value,
    ) -> Result<Snapshot, String> {
        if response["workspace"]["library"].is_array() {
            return parse_response(cx, response)
                .await
                .map(|accepted| accepted.snapshot);
        }
        let (mut keys, library) = match response.get("keys") {
            Some(_) if response.get("record").is_some() => (
                response["keys"].take(),
                json!({ "put": [response["record"]["item"].take()] }),
            ),
            Some(_) => (response["keys"].take(), response["library"].take()),
            None if response["workspace"].is_object() => {
                (response["workspace"].take(), Value::Null)
            }
            None => (json!({}), Value::Null),
        };
        // The host spells the path its own way; the view keeps the one it opened.
        if let Some(keys) = keys.as_object_mut() {
            keys.remove("workspacePath");
        }
        let (base, items, generation) = cx.update(|cx| {
            let content = self.content.read(cx);
            (
                content.confirmed_workspace(),
                content.committed_items(),
                content.confirmed_generation,
            )
        });
        let snapshot = cx
            .background_spawn(async move { changed_snapshot(base, items, keys, library) })
            .await?;
        if cx.update(|cx| self.content.read(cx).confirmed_generation) == generation {
            Ok(snapshot)
        } else {
            self.read_snapshot(cx, path).await
        }
    }

    /// Shows a write answer that carries only the `keys` and `library` the host changed: applied to the confirmed
    /// workspace, or the workspace read again when that changed while the answer was built.
    pub async fn apply_changed_keys(
        &self,
        cx: &AsyncApp,
        path: &str,
        response: &Value,
    ) -> Result<(), String> {
        let (keys, library) = (response["keys"].clone(), response["library"].clone());
        let (base, items, generation) = cx.update(|cx| {
            let content = self.content.read(cx);
            (
                content.confirmed_workspace(),
                content.committed_items(),
                content.confirmed_generation,
            )
        });
        let snapshot = cx
            .background_spawn(async move { changed_snapshot(base, items, keys, library) })
            .await?;
        self.apply_answer(
            cx,
            path,
            Canonical::Keys {
                generation,
                snapshot,
            },
        )
        .await;
        Ok(())
    }

    /// Reads the workspace when an answer was built on content that changed meanwhile.
    async fn refresh_after_answer(&self, cx: &AsyncApp, path: &str) {
        match self.read_snapshot(cx, path).await {
            Ok(snapshot) if self.current_path(cx) == path => self.apply_canonical(cx, snapshot),
            Ok(_) => {}
            Err(error) => self.set_status(cx, "status.workspace.saveFailed", &[("error", &error)]),
        }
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
                    self.apply_answer(cx, &path, accepted.canonical).await;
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
    ) -> Result<Option<Answer>, String> {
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

/// The confirmed workspace `base` with the changed `keys` and the library answer (`order` and `put`), parsing only
/// the presentations that changed.
fn changed_snapshot(
    mut base: super::workspace::Workspace,
    items: crate::collections::model::Items,
    keys: Value,
    library: Value,
) -> Result<Snapshot, String> {
    let Value::Object(keys) = keys else {
        return Err("The saved keys are not an object.".into());
    };
    for (key, value) in keys {
        base.replace(&key, value);
    }
    let mut changed = std::collections::HashSet::new();
    if !library.is_null() {
        let mut library = library;
        let Value::Array(put) = library["put"].take() else {
            return Err("The saved presentations are not a list.".into());
        };
        let path = base["workspacePath"]
            .as_str()
            .ok_or("The workspace has no path.")?
            .to_string();
        let mut put = put
            .into_iter()
            .map(|item| {
                let id = item["id"]
                    .as_str()
                    .ok_or("A saved presentation has no id.")?
                    .to_string();
                Ok((id, super::workspace::shared_record(item, &path)))
            })
            .collect::<Result<std::collections::HashMap<_, _>, String>>()?;
        let current: std::collections::HashMap<&str, &std::sync::Arc<Value>> = base
            .presentations()
            .ok_or("The workspace library is not a list.")?
            .iter()
            .filter_map(|record| Some((record["id"].as_str()?, record)))
            .collect();
        changed.extend(put.keys().cloned());
        // A record answer keeps the order.
        let order = match library["order"].take() {
            Value::Null => base
                .presentations()
                .ok_or("The workspace library is not a list.")?
                .iter()
                .map(|record| record["id"].clone())
                .collect(),
            Value::Array(order) => order,
            _ => return Err("The saved library order is not a list.".into()),
        };
        let next = order
            .iter()
            .map(|id| {
                let id = id.as_str().ok_or("A saved library id is not text.")?;
                put.remove(id)
                    .or_else(|| current.get(id).map(|record| std::sync::Arc::clone(record)))
                    .ok_or_else(|| format!("The saved library lost presentation '{id}'."))
            })
            .collect::<Result<Vec<_>, String>>()?;
        base.replace_presentations(std::sync::Arc::new(next));
    }
    Snapshot::from_workspace_reusing(base, |id| {
        (!changed.contains(id))
            .then(|| items.get(id).cloned())
            .flatten()
    })
}

async fn parse_response(cx: &AsyncApp, mut response: Value) -> Result<Accepted, String> {
    cx.background_spawn(async move {
        let workspace = response["workspace"].take();
        let snapshot = Snapshot::parse(&workspace)?;
        Ok(Accepted { response, snapshot })
    })
    .await
}
