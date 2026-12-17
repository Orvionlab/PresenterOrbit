//! The state slices of `runtime-state-slices.ts` that the collection panels need. Each is one `Entity`, so a change
//! only notifies the views that observe that slice.

use orbit_host::workspace_ops::{self, Op};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::collections::model::{
    sorted_library_items, Entry, Items, Library, Playlist, Snapshot, Theme,
};

pub type ContentPreview = Rc<dyn Fn(&mut Content)>;

/// The documents of one library in display order, kept while neither the presentations nor the library's
/// membership change.
struct SortedCache {
    generation: u64,
    library: String,
    membership: Vec<String>,
    ids: Arc<Vec<String>>,
}

/// The workspace content: what the host owns and the panels show.
#[derive(Default)]
pub struct Content {
    pub workspace: super::workspace::Workspace,
    pub workspace_path: String,
    pub libraries: Vec<Library>,
    pub items: Items,
    canonical_items: Items,
    content_previews: Vec<(u64, ContentPreview, bool)>,
    next_content_preview: u64,
    pub playlists: Vec<Playlist>,
    pub themes: Vec<Theme>,
    /// Theme save snapshots can finish background parsing out of order.
    pub theme_revision: u64,
    pub last_used_theme: Option<String>,
    pub recent_themes: Vec<String>,
    /// Counts replacements of `items`, so the search index and derived rows know when to rebuild.
    pub items_generation: u64,
    pub load_generation: u64,
    pub pending_slide_transition: Option<Arc<Value>>,
    /// Stage assignment saves still running; an earlier answer must not overwrite a newer optimistic pick.
    pub pending_stage_assignments: usize,
    sorted: RefCell<Option<SortedCache>>,
    /// Record operations sent to the host and not answered yet, oldest first. `workspace` shows them.
    pending_ops: Vec<(u64, Vec<Op>)>,
    /// The confirmed value of each key that pending operations change.
    confirmed_keys: HashMap<String, Value>,
    next_ops_token: u64,
    /// Counts changes of the confirmed workspace, so an answer built on an older one is not applied.
    pub confirmed_generation: u64,
}

impl Content {
    /// `applyAcceptedCollectionMutationState`: the canonical libraries, presentations, and playlists replace the
    /// optimistic ones. The theme list is not part of a collection mutation response.
    pub fn apply_canonical(&mut self, snapshot: Snapshot) {
        self.confirmed_generation += 1;
        let retired = std::mem::replace(&mut self.workspace, snapshot.raw);
        self.workspace.adopt();
        // Freeing a whole workspace tree on the UI thread stalls every preview. The presentations share its library.
        let retired = (
            retired,
            std::mem::take(&mut self.items),
            std::mem::take(&mut self.canonical_items),
        );
        std::thread::spawn(move || drop(retired));
        if let Some(transition) = &self.pending_slide_transition {
            self.workspace
                .set("slideTransition", (**transition).clone());
        }
        self.last_used_theme = snapshot.last_used_theme;
        self.recent_themes = snapshot.recent_themes;
        self.libraries = snapshot.libraries;
        self.items = snapshot.items;
        self.canonical_items = self.items.clone();
        self.items_generation += 1;
        self.playlists = snapshot.playlists;
        self.workspace_path = snapshot.workspace_path;
        for (key, confirmed) in &mut self.confirmed_keys {
            *confirmed = self.workspace[key.as_str()].clone();
        }
        self.show_pending_ops();
        for (_, preview, _) in self.content_previews.clone() {
            preview(self);
        }
    }

    /// One presentation the host saved. `library` is the confirmed library with that presentation replaced, built
    /// from the library of `version`; when the library changed since, this answers `false` and changes nothing.
    pub fn apply_record(
        &mut self,
        version: u64,
        library: orbit_host::workspace_document::Presentations,
        id: &str,
        keys: serde_json::Map<String, Value>,
    ) -> Result<bool, String> {
        if self.workspace.version("library") != version {
            return Ok(false);
        }
        let canonical = &self.canonical_items;
        let items = crate::collections::model::Items::in_library(&library, |other| {
            (other != id)
                .then(|| canonical.get(other).cloned())
                .flatten()
        })?;
        self.confirmed_generation += 1;
        let retired = self.workspace.replace_presentations(library);
        for (key, value) in keys {
            self.workspace.set(&key, value);
        }
        self.workspace.adopt();
        self.last_used_theme =
            crate::collections::model::last_used_theme(&self.workspace, &self.themes);
        self.recent_themes = crate::collections::model::recent_themes(&self.workspace);
        // Freeing a whole library on the UI thread stalls every preview. The presentations share it.
        let retired = (
            retired,
            std::mem::replace(&mut self.canonical_items, items),
            std::mem::take(&mut self.items),
        );
        std::thread::spawn(move || drop(retired));
        for (key, confirmed) in &mut self.confirmed_keys {
            *confirmed = self.workspace[key.as_str()].clone();
        }
        self.show_pending_ops();
        self.restore_canonical_items();
        Ok(true)
    }

    /// Shows the confirmed presentations again, with the previews still waiting for the host on top.
    pub fn restore_canonical_items(&mut self) {
        self.items = self.canonical_items.clone();
        self.items_generation += 1;
        for (_, preview, _) in self.content_previews.clone() {
            preview(self);
        }
    }

    /// Accept a full document mutation without resetting workspace-scoped output state.
    pub fn apply_document(&mut self, snapshot: Snapshot) {
        self.themes = snapshot.themes.clone();
        self.apply_canonical(snapshot);
    }

    /// A workspace switch or the first load also resets workspace-scoped state.
    pub fn load(&mut self, snapshot: Snapshot) {
        self.load_generation += 1;
        self.theme_revision = 0;
        self.content_previews.clear();
        self.pending_slide_transition = None;
        self.pending_ops.clear();
        self.confirmed_keys.clear();
        self.apply_document(snapshot);
    }

    /// Shows `ops` at once and keeps them until the host answers with the returned token.
    pub fn push_ops(&mut self, ops: Vec<Op>) -> Result<u64, String> {
        for op in &ops {
            let key = op.collection();
            if !self.confirmed_keys.contains_key(key) {
                self.confirmed_keys
                    .insert(key.into(), self.workspace[key].clone());
            }
        }
        let applied = ops
            .iter()
            .try_for_each(|op| workspace_ops::apply(self.workspace.slot_mut(op.collection()), op));
        if applied.is_err() {
            self.show_pending_ops();
            return applied.map(|_| 0);
        }
        self.next_ops_token += 1;
        self.pending_ops.push((self.next_ops_token, ops));
        Ok(self.next_ops_token)
    }

    /// The host saved the operations of `token`; `confirmed` is what it changed.
    pub fn confirm_ops(&mut self, token: u64, confirmed: &[Op]) -> Result<(), String> {
        self.confirmed_generation += 1;
        if !self.take_ops(token) {
            return Ok(());
        }
        let applied = confirmed.iter().try_for_each(|op| {
            match self.confirmed_keys.get_mut(op.collection()) {
                Some(value) => workspace_ops::apply(value, op),
                None => workspace_ops::apply(self.workspace.slot_mut(op.collection()), op),
            }
        });
        self.show_pending_ops();
        applied
    }

    /// The host refused the operations of `token`, so they are no longer shown.
    pub fn reject_ops(&mut self, token: u64) {
        if self.take_ops(token) {
            self.show_pending_ops();
        }
    }

    fn take_ops(&mut self, token: u64) -> bool {
        let before = self.pending_ops.len();
        self.pending_ops.retain(|(pending, _)| *pending != token);
        self.pending_ops.len() != before
    }

    /// A confirmed value from the host. A key with pending operations keeps showing them on top.
    pub fn set_confirmed_key(&mut self, key: &str, value: Value) {
        self.confirmed_generation += 1;
        if let Some(confirmed) = self.confirmed_keys.get_mut(key) {
            *confirmed = value;
            self.show_pending_ops();
        } else if self.workspace[key] != value {
            self.workspace.set(key, value);
        }
    }

    /// Shows every confirmed key with the pending operations applied on top.
    // shortcut: copies each changed collection whole; record maps (layer 2) make this per record.
    fn show_pending_ops(&mut self) {
        for (key, confirmed) in &self.confirmed_keys {
            let mut shown = confirmed.clone();
            let ops = self.pending_ops.iter().flat_map(|(_, ops)| ops);
            // An operation that does not apply to the confirmed value was refused by the host too.
            for op in ops.filter(|op| op.collection() == key) {
                let _ = workspace_ops::apply(&mut shown, op);
            }
            if self.workspace[key.as_str()] != shown {
                self.workspace.set(key, shown);
            }
        }
        if self.pending_ops.is_empty() {
            self.confirmed_keys.clear();
        }
    }

    pub fn preview_content(&mut self, preview: ContentPreview, edits_presentation: bool) -> u64 {
        self.next_content_preview += 1;
        let id = self.next_content_preview;
        preview(self);
        self.content_previews
            .push((id, preview, edits_presentation));
        id
    }

    pub fn finish_content_preview(&mut self, id: u64) {
        self.content_previews
            .retain(|(pending, _, _)| *pending != id);
    }

    pub fn presentation_edit_pending(&self) -> bool {
        self.content_previews
            .iter()
            .any(|(_, _, edits_presentation)| *edits_presentation)
    }

    /// The workspace as the host confirmed it: what is shown without the pending operations.
    pub fn confirmed_workspace(&self) -> super::workspace::Workspace {
        let mut workspace = self.workspace.clone();
        for (key, confirmed) in &self.confirmed_keys {
            workspace.replace(key, confirmed.clone());
        }
        workspace
    }

    /// The presentations as the host confirmed them.
    pub fn committed_items(&self) -> crate::collections::model::Items {
        self.canonical_items.clone()
    }

    pub fn committed_item(&self, id: &str) -> Option<&crate::collections::model::Item> {
        self.canonical_items.get(id)
    }

    pub fn library(&self, id: &str) -> Option<&Library> {
        self.libraries.iter().find(|library| library.id == id)
    }

    /// A direct take can use committed cue identities while destination or enabled flags are being saved.
    pub fn cue_flags_pending(&self, id: &str) -> bool {
        let Some((current, canonical)) = self.items.get(id).zip(self.canonical_items.get(id))
        else {
            return false;
        };
        let same_fields = |left: &Value, right: &Value, ignored: &[&str]| {
            left.as_object()
                .zip(right.as_object())
                .is_some_and(|(left, right)| {
                    left.iter()
                        .filter(|(key, _)| !ignored.contains(&key.as_str()))
                        .eq(right
                            .iter()
                            .filter(|(key, _)| !ignored.contains(&key.as_str())))
                })
        };
        current.value != canonical.value
            && same_fields(&current.value, &canonical.value, &["destination", "slides"])
            && current.value["slides"]
                .as_array()
                .zip(canonical.value["slides"].as_array())
                .is_some_and(|(current, canonical)| {
                    current.len() == canonical.len()
                        && current.iter().zip(canonical).all(|(current, canonical)| {
                            same_fields(current, canonical, &["disabled"])
                        })
                })
    }

    pub fn playlist(&self, id: &str) -> Option<&Playlist> {
        self.playlists.iter().find(|playlist| playlist.id == id)
    }

    /// The ids of a library's documents sorted by title. Sorting 10,000 titles is not something to repeat on every
    /// click or arrow key, so the order is kept until the presentations or the membership change.
    pub fn sorted_document_ids(&self, library: &Library) -> Arc<Vec<String>> {
        if let Some(cache) = self.sorted.borrow().as_ref() {
            if cache.generation == self.items_generation
                && cache.library == library.id
                && cache.membership == library.item_ids
            {
                return cache.ids.clone();
            }
        }
        let ids: Arc<Vec<String>> = Arc::new(
            sorted_library_items(&self.items, library)
                .into_iter()
                .map(|item| item.id.clone())
                .collect(),
        );
        *self.sorted.borrow_mut() = Some(SortedCache {
            generation: self.items_generation,
            library: library.id.clone(),
            membership: library.item_ids.clone(),
            ids: ids.clone(),
        });
        ids
    }

    pub fn library_id_for_item(&self, item_id: &str) -> &str {
        self.libraries
            .iter()
            .find(|library| library.item_ids.iter().any(|id| id == item_id))
            .map_or("", |library| library.id.as_str())
    }

    pub fn replace_items(&mut self, items: Items) {
        self.items = items;
        self.items_generation += 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Library,
    Playlist,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selected {
    pub item_id: String,
    pub index: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    pub source: Source,
    pub playlist_id: String,
    pub index: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TreeMenu {
    pub id: String,
    pub ids: Vec<String>,
    pub position: (f32, f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DocumentMenu {
    /// The item id for a library row, the entry id for a playlist row.
    pub id: String,
    pub source: Source,
    pub index: usize,
    pub position: (f32, f32),
}

/// Which "+" menu is open: the library tree's, the playlist tree's, or the document list's in a library or a
/// playlist.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CreateMenuKind {
    LibraryTree,
    PlaylistTree,
    Library,
    Playlist,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CreateMenu {
    pub kind: CreateMenuKind,
    pub position: (f32, f32),
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct NewPresentation {
    pub lyrics: Vec<(String, Option<String>)>,
    pub lyric_arrangements: Vec<Value>,
    pub lyric_labels: Vec<Value>,
    pub lyric_options: Vec<Value>,
    pub lyric_metadata: Value,
    pub title: String,
    pub library_id: String,
    pub playlist_id: String,
    pub placeholder_id: Option<String>,
    pub theme_id: String,
    pub size: (u32, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ArrangementEditor {
    pub item_id: String,
}

/// The new presentation dialog (`newPresentationDraft`, `newPresentationSaving`, `newPresentationError`).
#[derive(Clone, Debug, PartialEq)]
pub struct NewPresentationState {
    pub draft: NewPresentation,
    pub saving: bool,
    pub error: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Clipboard {
    /// Full snapshots of the copied presentations.
    pub items: Vec<serde_json::Value>,
    pub entry: Option<Entry>,
}

/// The transient selection, rename, menu, and clipboard state of the collection panels.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Ui {
    pub hovered_cue_media: Vec<Value>,
    pub selected_library_id: String,
    pub selected_library_ids: Vec<String>,
    pub selected_library_item_id: String,
    pub library_anchor: Option<usize>,
    pub selected_playlist_id: String,
    pub selected_playlist_ids: Vec<String>,
    pub playlist_anchor: Option<usize>,
    pub selected_documents: Vec<Selected>,
    pub playlist_reveal: Option<(String, String)>,
    pub selected_document_source: Option<Source>,
    pub selected_document_playlist_id: String,
    pub document_anchor: Option<Anchor>,
    pub name_error: Option<&'static str>,
    pub rename_library_id: String,
    pub rename_playlist_id: String,
    pub rename_item_id: String,
    pub rename_entry_id: String,
    pub library_menu: Option<TreeMenu>,
    pub playlist_menu: Option<TreeMenu>,
    pub document_menu: Option<DocumentMenu>,
    pub header_editor: Option<crate::collections::headers::Request>,
    pub create_menu: Option<CreateMenu>,
    pub clipboard: Clipboard,
    pub new_presentation: Option<NewPresentationState>,
    /// `arrangementEditor`: the presentation and arrangement the arrangement editor shows.
    pub arrangement_editor: Option<ArrangementEditor>,
}

impl Ui {
    /// `restoreUnchangedTransientWorkspaceState`: every field that still holds the value the optimistic update
    /// gave it goes back to its value before the update. A field the user changed since stays.
    pub fn restore_unchanged(&mut self, before: &Ui, requested: &Ui) {
        macro_rules! restore {
            ($($field:ident),* $(,)?) => {
                $(if self.$field == requested.$field { self.$field = before.$field.clone(); })*
            };
        }
        restore!(
            selected_library_id,
            selected_library_ids,
            selected_library_item_id,
            library_anchor,
            selected_playlist_id,
            selected_playlist_ids,
            playlist_anchor,
            selected_documents,
            selected_document_source,
            selected_document_playlist_id,
            document_anchor,
            rename_library_id,
            rename_playlist_id,
            rename_item_id,
            rename_entry_id,
            library_menu,
            playlist_menu,
            document_menu,
            create_menu,
            clipboard,
            new_presentation,
            arrangement_editor,
        );
    }

    /// `getLoadedWorkspaceSelection`: the first library that has documents, and its first document.
    pub fn select_loaded(&mut self, content: &Content) {
        self.hovered_cue_media.clear();
        self.header_editor = None;
        self.playlist_reveal = None;
        let first = content
            .libraries
            .iter()
            .find(|library| !library.item_ids.is_empty())
            .or_else(|| content.libraries.first());
        let first_item = first.and_then(|library| {
            content
                .items
                .iter()
                .find(|item| library.item_ids.contains(&item.id))
        });
        self.selected_library_id = first.map(|library| library.id.clone()).unwrap_or_default();
        self.selected_library_ids = first
            .map(|library| vec![library.id.clone()])
            .unwrap_or_default();
        self.library_anchor = None;
        self.selected_playlist_id.clear();
        self.selected_playlist_ids.clear();
        self.playlist_anchor = None;
        self.selected_library_item_id = first_item.map(|item| item.id.clone()).unwrap_or_default();
        self.selected_documents.clear();
        self.selected_document_source = None;
        self.selected_document_playlist_id.clear();
        self.document_anchor = None;
    }

    pub fn close_menus(&mut self) {
        self.library_menu = None;
        self.playlist_menu = None;
        self.document_menu = None;
        self.create_menu = None;
    }
}

/// The status line text (`importStatus`).
#[derive(Default)]
pub struct Status {
    pub message: String,
    pub import_progress: Option<ImportProgress>,
}

/// The running ProPresenter import step; a total of 0 has no count.
pub struct ImportProgress {
    pub phase: String,
    pub done: usize,
    pub total: usize,
    /// When this phase began, to advance the bar through the uncounted save.
    pub since: std::time::Instant,
}
