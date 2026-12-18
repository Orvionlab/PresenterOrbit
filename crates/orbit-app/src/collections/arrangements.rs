//! Arrangements of a presentation and their ordered sections: `arrangement-controller.ts`,
//! `arrangement-section-controller.ts`, and the section and title helpers of `arrangement-utils.ts`.
//!
//! Confirmed edits refresh the pinned live presentation.

use gpui::{App, Task};
use orbit_host::authoring::{effective_slide_group_id, NO_GROUP};
use serde_json::{json, Value};

use super::document_actions::set_entry_arrangement;
use super::model::Item;
use crate::state::runtime::{Kind, Runtime};
use crate::state::slices::ArrangementEditor;

/// One section of a presentation: a run of slides with one group, or one slide without a group.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub id: String,
    pub name: String,
    pub slide_count: usize,
}

/// `getPresentationSections`.
pub fn presentation_sections(item: &Item) -> Vec<Section> {
    let slides: Vec<Value> = item.value["slides"].as_array().cloned().unwrap_or_default();
    let mut sections: Vec<Section> = Vec::new();
    for (index, slide) in slides.iter().enumerate() {
        let group = effective_slide_group_id(&slides, index).unwrap_or_else(|| NO_GROUP.to_owned());
        let id = if group == NO_GROUP {
            format!("section-{}", index + 1)
        } else {
            format!("section-{group}")
        };
        if let Some(existing) = sections.iter_mut().find(|section| section.id == id) {
            existing.slide_count += 1;
            continue;
        }
        let name = if group == NO_GROUP {
            ["label", "name", "title"]
                .iter()
                .find_map(|key| slide[*key].as_str().filter(|text| !text.is_empty()))
                .unwrap_or("Section")
                .to_string()
        } else {
            group
        };
        sections.push(Section {
            id,
            name,
            slide_count: 1,
        });
    }
    sections
}

pub(crate) fn unique_arrangement_name(item: &Item, base: &str) -> String {
    let names: Vec<String> = item
        .arrangements
        .iter()
        .map(|a| a.name.to_lowercase())
        .collect();
    if !names.contains(&base.to_lowercase()) {
        return base.to_string();
    }
    let mut suffix = 2;
    while names.contains(&format!("{base} {suffix}").to_lowercase()) {
        suffix += 1;
    }
    format!("{base} {suffix}")
}

/// `openArrangementEditor`.
pub fn open_arrangement_editor(runtime: &Runtime, cx: &mut App, item_id: &str) {
    runtime.edit_ui(cx, |content, ui| {
        if content.items.get(item_id).is_some() {
            ui.arrangement_editor = Some(ArrangementEditor {
                item_id: item_id.to_string(),
            });
        }
    });
}

pub fn close_arrangement_editor(runtime: &Runtime, cx: &mut App) {
    runtime.edit_ui(cx, |_, ui| ui.arrangement_editor = None);
}

/// `createArrangement`: a new arrangement with every section in order. An empty name creates nothing.
pub fn create_arrangement(
    runtime: &Runtime,
    cx: &mut App,
    item_id: &str,
    raw_name: &str,
) -> Option<(String, Task<()>)> {
    let name = raw_name.trim();
    if name.is_empty() {
        return None;
    }
    let (unique, sections) = {
        let item = runtime.content.read(cx).items.get(item_id)?;
        (
            unique_arrangement_name(item, name),
            presentation_sections(item)
                .into_iter()
                .map(|s| s.id)
                .collect::<Vec<_>>(),
        )
    };
    let id = uuid::Uuid::new_v4().to_string();
    let mutation = json!({ "type": "createArrangement", "itemId": item_id, "name": unique, "sectionIds": sections, "newArrangementId": id });
    let task = runtime.save_mutation(cx, Kind::Library, mutation);
    Some((id, task))
}

/// `duplicateArrangement`.
pub fn duplicate_arrangement(
    runtime: &Runtime,
    cx: &mut App,
    item_id: &str,
    arrangement_id: &str,
) -> Option<(String, Task<()>)> {
    let item = runtime.content.read(cx).items.get(item_id)?;
    item.arrangements.iter().find(|a| a.id == arrangement_id)?;
    let id = uuid::Uuid::new_v4().to_string();
    let mutation = json!({ "type": "duplicateArrangement", "itemId": item_id, "arrangementId": arrangement_id, "newArrangementId": id });
    let task = runtime.save_mutation(cx, Kind::Library, mutation);
    Some((id, task))
}

/// `moveArrangement`: a position-based intent.
pub fn move_arrangement(
    runtime: &Runtime,
    cx: &mut App,
    item_id: &str,
    from: usize,
    to: usize,
) -> Option<Task<()>> {
    let count = runtime
        .content
        .read(cx)
        .items
        .get(item_id)?
        .arrangements
        .len();
    if from == to || from >= count {
        return None;
    }
    let mutation =
        json!({ "type": "moveArrangement", "itemId": item_id, "fromIndex": from, "toIndex": to });
    Some(runtime.save_mutation(cx, Kind::Library, mutation))
}

/// `renameArrangement`.
pub fn rename_arrangement(
    runtime: &Runtime,
    cx: &mut App,
    item_id: &str,
    arrangement_id: &str,
    raw_name: &str,
) -> Option<Task<()>> {
    let name = raw_name.trim().to_string();
    if name.is_empty() || runtime.content.read(cx).items.get(item_id).is_none() {
        return None;
    }
    let mutation = json!({ "type": "renameArrangement", "itemId": item_id, "arrangementId": arrangement_id, "name": name });
    Some(runtime.save_mutation(cx, Kind::Library, mutation))
}

/// `selectActiveArrangement` for a presentation outside a playlist entry: the document's default. For a playlist
/// entry, `set_entry_arrangement` carries the anchored mutation.
pub fn select_arrangement(
    runtime: &Runtime,
    cx: &mut App,
    item_id: &str,
    arrangement_id: &str,
    playlist_entry: Option<(&str, &str)>,
) -> Option<Task<()>> {
    if let Some((playlist_id, entry_id)) = playlist_entry {
        let entry_exists = runtime
            .content
            .read(cx)
            .playlist(playlist_id)
            .is_some_and(|p| {
                p.entries
                    .iter()
                    .any(|e| e.id == entry_id && e.linked_document() == Some(item_id))
            });
        return entry_exists
            .then(|| {
                set_entry_arrangement(runtime, cx, playlist_id, entry_id, None, arrangement_id)
            })
            .flatten();
    }
    runtime.content.read(cx).items.get(item_id)?;
    let mutation = json!({ "type": "setSelectedArrangement", "itemId": item_id, "arrangementId": arrangement_id });
    Some(runtime.save_mutation(cx, Kind::Library, mutation))
}

/// `deleteArrangement`: also clears the default and every playlist entry that chose it.
pub fn delete_arrangement(
    runtime: &Runtime,
    cx: &mut App,
    item_id: &str,
    arrangement_id: &str,
) -> Option<Task<()>> {
    runtime.content.read(cx).items.get(item_id)?;
    let mutation =
        json!({ "type": "deleteArrangement", "itemId": item_id, "arrangementId": arrangement_id });
    Some(runtime.save_mutation(cx, Kind::Library, mutation))
}

/// One edit of an arrangement's section list.
#[derive(Clone, Debug, PartialEq)]
pub enum SectionEdit {
    Add(String),
    Insert { section: String, index: usize },
    Remove(usize),
    Move { from: usize, to: usize },
}

impl SectionEdit {
    fn mutation(&self, item_id: &str, arrangement_id: &str) -> Value {
        let base = json!({ "itemId": item_id, "arrangementId": arrangement_id });
        let mut mutation = match self {
            Self::Add(section) => json!({ "type": "addArrangementSection", "sectionId": section }),
            Self::Insert { section, index } => {
                json!({ "type": "insertArrangementSection", "sectionId": section, "index": index })
            }
            Self::Remove(index) => json!({ "type": "removeArrangementSection", "index": index }),
            Self::Move { from, to } => {
                json!({ "type": "moveArrangementSection", "fromIndex": from, "toIndex": to })
            }
        };
        mutation
            .as_object_mut()
            .expect("an object")
            .extend(base.as_object().expect("an object").clone());
        mutation
    }

    /// The section list after the edit; an edit that does not apply leaves it as it is.
    pub fn apply(&self, sections: &[String]) -> Vec<String> {
        let mut next = sections.to_vec();
        match self {
            Self::Add(section) => next.push(section.clone()),
            Self::Insert { section, index } => {
                next.insert((*index).min(next.len()), section.clone())
            }
            Self::Remove(index) => {
                if *index < next.len() {
                    next.remove(*index);
                }
            }
            Self::Move { from, to } => {
                if from != to && *from < next.len() {
                    let moved = next.remove(*from);
                    next.insert((*to).min(next.len()), moved);
                }
            }
        }
        next
    }
}

/// The edit that dropping a chip in `gap` of the order bar asks for: a move for a chip of the bar, an insert for
/// a group. `None` when a chip would land where it already is.
pub fn drop_edit(from: Option<usize>, section: &str, gap: usize) -> Option<SectionEdit> {
    match from {
        None => Some(SectionEdit::Insert {
            section: section.to_string(),
            index: gap,
        }),
        Some(from) => {
            let to = if gap > from { gap - 1 } else { gap };
            (to != from).then_some(SectionEdit::Move { from, to })
        }
    }
}

/// `addArrangementSection`, `insertArrangementSection`, `removeArrangementSection`, and
/// `moveArrangementSection`. Only adding replays after a stale revision: the others address a position.
pub fn edit_sections(
    runtime: &Runtime,
    cx: &mut App,
    item_id: &str,
    arrangement_id: &str,
    edit: SectionEdit,
) -> Option<Task<()>> {
    let item = runtime.content.read(cx).items.get(item_id)?;
    let arrangement = item
        .arrangements
        .iter()
        .find(|arrangement| arrangement.id == arrangement_id)?;
    let mut mutation = edit.mutation(item_id, arrangement_id);
    if !matches!(edit, SectionEdit::Add(_)) {
        mutation["expectedSectionIds"] = json!(arrangement.section_ids);
    }
    Some(runtime.save_mutation(cx, Kind::Library, mutation))
}
