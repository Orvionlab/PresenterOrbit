use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use futures::channel::oneshot;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use super::lane::Lanes;
use super::slices::{Content, Source, Ui};
use super::view_state::ViewState;
use crate::collections::model::{Entry, EntryKind, Playlist};
use crate::collections::selection::{click_entry_row, select_library, select_playlist, Modifiers};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
enum Selection {
    Library {
        library: String,
        item: String,
    },
    Playlist {
        playlist: String,
        item: String,
        entry: Option<String>,
    },
}

fn playlist_rows<'a>(
    playlist: &'a Playlist,
    content: &'a Content,
) -> impl Iterator<Item = &'a Entry> {
    playlist.entries.iter().filter(|entry| {
        entry.kind != EntryKind::Presentation || content.items.contains(&entry.item_id)
    })
}

impl Selection {
    fn current(content: &Content, ui: &Ui) -> Option<Self> {
        let item = ui.selected_library_item_id.clone();
        if let Some(playlist) = content.playlist(&ui.selected_playlist_id) {
            let entry = ui
                .selected_documents
                .first()
                .filter(|_| {
                    ui.selected_document_source == Some(Source::Playlist)
                        && ui.selected_document_playlist_id == playlist.id
                })
                .and_then(|selected| {
                    let entry = playlist_rows(playlist, content).nth(selected.index?)?;
                    let matches = if entry.kind == EntryKind::Presentation {
                        entry.item_id == item && entry.item_id == selected.item_id
                    } else {
                        entry.id == selected.item_id
                    };
                    (matches && entry.raw["hidden"] != true).then_some(entry)
                })
                .map(|entry| entry.id.clone());
            Some(Self::Playlist {
                playlist: playlist.id.clone(),
                item,
                entry,
            })
        } else {
            let library = content.library(&ui.selected_library_id)?;
            Some(Self::Library {
                library: library.id.clone(),
                item: if library.item_ids.contains(&item) {
                    item
                } else {
                    String::new()
                },
            })
        }
    }

    fn restore(&self, content: &Content, ui: &mut Ui) {
        match self {
            Self::Library { library, item } => {
                let Some(library) = content.library(library) else {
                    return;
                };
                select_library(content, ui, &library.id, None, Modifiers::default());
                ui.selected_library_item_id =
                    if library.item_ids.contains(item) && content.items.contains(item) {
                        item.clone()
                    } else {
                        content
                            .sorted_document_ids(library)
                            .first()
                            .cloned()
                            .unwrap_or_default()
                    };
            }
            Self::Playlist {
                playlist,
                item,
                entry,
            } => {
                let Some(playlist) = content.playlist(playlist) else {
                    return;
                };
                ui.selected_library_item_id.clear();
                select_playlist(content, ui, &playlist.id, None, Modifiers::default());
                if let Some((index, entry)) = playlist_rows(playlist, content)
                    .enumerate()
                    .find(|(_, row)| entry.as_ref() == Some(&row.id) && row.raw["hidden"] != true)
                {
                    click_entry_row(content, ui, &entry.id, index, Modifiers::default());
                    ui.playlist_reveal = Some((playlist.id.clone(), entry.id.clone()));
                } else if playlist.entries.iter().any(|row| {
                    row.kind == EntryKind::Presentation
                        && row.raw["hidden"] != true
                        && &row.item_id == item
                        && content.items.contains(item)
                }) {
                    ui.selected_library_item_id = item.clone();
                }
            }
        }
    }
}

use crate::output::scene::PreviewPreferences;

type Entries = BTreeMap<String, Selection>;

#[derive(Default)]
pub(crate) struct Store {
    path: Option<PathBuf>,
    entries: Entries,
    previews: BTreeMap<String, PreviewPreferences>,
    preview_path: Option<PathBuf>,
    views: BTreeMap<String, ViewState>,
    view_path: Option<PathBuf>,
    pending: Option<oneshot::Receiver<Result<(), String>>>,
}

impl Store {
    pub fn load(path: PathBuf) -> Self {
        let entries = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| error.to_string()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Entries::new()),
            Err(error) => Err(error.to_string()),
        };
        let preview_path = path.with_file_name("workspace-previews.json");
        let (previews, preview_path) = read_preferences(preview_path, "preview preferences");
        let (views, view_path) =
            read_preferences(path.with_file_name("workspace-views.json"), "view state");
        match entries {
            Ok(entries) => Self {
                path: Some(path),
                entries,
                previews,
                preview_path,
                views,
                view_path,
                pending: None,
            },
            Err(error) => {
                eprintln!("Could not read the workspace selections: {error}");
                Self {
                    previews,
                    preview_path,
                    views,
                    view_path,
                    ..Self::default()
                }
            }
        }
    }

    pub fn restore(&self, content: &Content, ui: &mut Ui) {
        if let Some(selection) = self.entries.get(&content.workspace_path) {
            selection.restore(content, ui);
        }
    }

    pub fn remember(&mut self, lanes: &Lanes, content: &Content, ui: &Ui) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let Some(selection) = Selection::current(content, ui) else {
            return;
        };
        if self.entries.get(&content.workspace_path) == Some(&selection) {
            return;
        }
        self.entries
            .insert(content.workspace_path.clone(), selection);
        let entries = self.entries.clone();
        self.pending = Some(lanes.task("\0workspace-selection", move || {
            let result = save(&path, &entries);
            if let Err(error) = &result {
                eprintln!("Could not save the workspace selections: {error}");
            }
            result
        }));
    }

    pub fn preview(&self, workspace: &str) -> PreviewPreferences {
        self.previews.get(workspace).cloned().unwrap_or_default()
    }

    pub fn remember_preview(
        &mut self,
        lanes: &Lanes,
        workspace: String,
        preview: PreviewPreferences,
    ) {
        let Some(path) = self.preview_path.clone() else {
            return;
        };
        if workspace.is_empty() || self.previews.get(&workspace) == Some(&preview) {
            return;
        }
        self.previews.insert(workspace, preview);
        let entries = self.previews.clone();
        self.save_preferences(lanes, path, entries, "preview preferences");
    }

    pub fn view(&self, workspace: &str) -> Option<ViewState> {
        self.views.get(workspace).cloned()
    }

    pub fn remember_view(&mut self, lanes: &Lanes, workspace: &str, view: ViewState) {
        let Some(path) = self.view_path.clone() else {
            return;
        };
        if self.views.get(workspace) == Some(&view) {
            return;
        }
        self.views.insert(workspace.to_string(), view);
        let entries = self.views.clone();
        self.save_preferences(lanes, path, entries, "view state");
    }

    fn save_preferences(
        &mut self,
        lanes: &Lanes,
        path: PathBuf,
        entries: impl Serialize + Send + 'static,
        what: &'static str,
    ) {
        self.pending = Some(lanes.task("\0workspace-selection", move || {
            let result = save(&path, &entries);
            if let Err(error) = &result {
                eprintln!("Could not save {what}: {error}");
            }
            result
        }));
    }

    pub fn finish(&mut self) {
        if let Some(save) = self.pending.take() {
            if futures::executor::block_on(save).is_err() {
                eprintln!("The workspace selection worker stopped.");
            }
        }
    }
}

/// An unreadable file is left alone: without a path nothing overwrites it.
fn read_preferences<T: DeserializeOwned>(
    path: PathBuf,
    what: &str,
) -> (BTreeMap<String, T>, Option<PathBuf>) {
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| error.to_string()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error.to_string()),
    }
    .map(|values| (values, Some(path)))
    .unwrap_or_else(|error| {
        eprintln!("Could not read {what}: {error}");
        (BTreeMap::new(), None)
    })
}

fn save(path: &Path, entries: &impl Serialize) -> Result<(), String> {
    let bytes = serde_json::to_vec(entries).map_err(|error| error.to_string())?;
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = fs::write(&temporary, bytes).and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|error| error.to_string())
}
