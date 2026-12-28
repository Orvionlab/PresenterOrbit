//! Adds an imported ProPresenter workspace to the active workspace instead of replacing its content.

use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::workspace_import_selection::{key, Conflicts};

/// Lists whose imported entries are added after the existing ones.
const APPENDED: [&str; 13] = [
    "libraries",
    "library",
    "playlist",
    "mediaLibraries",
    "media",
    "themes",
    "countdownTimers",
    "masks",
    "stageLayouts",
    "props",
    "messages",
    "macros",
    "macroCollections",
];

/// Favorites that are the same favorite when their names match.
const PRESETS: [(&str, &str); 2] = [
    ("mediaEffectPresets", "title"),
    ("transitionPresets", "name"),
];

/// Machine and output setup, taken over only when the Settings category is imported.
const SETTINGS: [&str; 9] = [
    "clearGroups",
    "triggerBindings",
    "communicationDevices",
    "screenConfig",
    "stageScreenAssignments",
    "audienceLooks",
    "videoInputs",
    "audioInputs",
    "recordingPresets",
];

/// Media bins every workspace has; imported media for them join the existing bins.
const DEFAULT_BINS: [&str; 2] = ["default-graphics", "default-audio"];

/// Changes to existing entries that a merge or replace choice asks for.
#[derive(Default)]
struct Plan {
    /// Existing playlists an imported playlist replaces.
    replaced_playlists: HashSet<String>,
    /// Imported presentation ids added to an existing library.
    library_items: HashMap<String, Vec<Value>>,
    /// Imported macro ids added to an existing macro collection.
    collection_macros: HashMap<String, Vec<Value>>,
    /// Imported slides added to an existing theme.
    theme_slides: HashMap<String, Vec<Value>>,
    /// Folders of imported props that join the existing prop collection of the same name.
    merged_folders: HashSet<String>,
    /// Imported entries that were left out and have no existing entry to point at instead.
    gone: HashSet<String>,
}

pub(super) fn merge(
    workspace: &Value,
    patch: &mut Value,
    wants_settings: bool,
    resolutions: &Conflicts,
) -> Result<(), String> {
    let document = patch
        .as_object_mut()
        .ok_or("Import patch must be an object.")?;
    // The active workspace keeps its own name, and the import has no tickers.
    document.remove("title");
    document.remove("tickers");
    if !wants_settings {
        for key in SETTINGS {
            document.remove(key);
        }
    }
    link_timers(workspace, document)?;
    let mut remap = HashMap::new();
    let mut plan = Plan::default();
    drop_known(workspace, document, &mut remap)?;
    resolve_libraries(workspace, document, resolutions, &mut remap, &mut plan)?;
    resolve_playlists(workspace, document, resolutions, &mut plan)?;
    resolve_macro_collections(workspace, document, resolutions, &mut remap, &mut plan)?;
    resolve_props(workspace, document, resolutions, &mut remap, &mut plan)?;
    resolve_themes(workspace, document, resolutions, &mut remap, &mut plan)?;
    drop_gone_references(document, &plan.gone)?;
    for key in APPENDED {
        let existing = ids(workspace, key)?;
        for item in list(document, key)? {
            if let Some(id) = item["id"].as_str().filter(|id| existing.contains(*id)) {
                remap
                    .entry(id.to_string())
                    .or_insert_with(|| Uuid::new_v4().to_string());
            }
        }
    }
    for (key, _) in PRESETS {
        let existing = ids(workspace, key)?;
        for item in list(document, key)? {
            if let Some(id) = item["id"].as_str().filter(|id| existing.contains(*id)) {
                remap
                    .entry(id.to_string())
                    .or_insert_with(|| Uuid::new_v4().to_string());
            }
        }
    }
    for key in APPENDED.iter().chain(PRESETS.iter().map(|(key, _)| key)) {
        for item in list(document, key)? {
            if let Some(new) = item["id"].as_str().and_then(|id| remap.get(id)) {
                item["id"] = Value::String(new.clone());
            }
        }
    }
    for value in document.values_mut() {
        rewrite_references(value, "", &remap);
    }
    rewrite_plan(&mut plan, &remap);
    rename_collections(workspace, document, &plan.merged_folders)?;
    count_imported(document);
    for key in APPENDED.iter().chain(PRESETS.iter().map(|(key, _)| key)) {
        let Some(imported) = document.remove(*key) else {
            continue;
        };
        let mut merged = existing_list(workspace, key)?
            .iter()
            .filter(|item| {
                *key != "playlist"
                    || item["id"]
                        .as_str()
                        .is_none_or(|id| !plan.replaced_playlists.contains(id))
            })
            .cloned()
            .collect::<Vec<_>>();
        for item in &mut merged {
            let Some(id) = item["id"].as_str().map(str::to_string) else {
                continue;
            };
            let (field, added) = match *key {
                "libraries" => ("itemIds", plan.library_items.get(&id)),
                "macroCollections" => ("macroOrder", plan.collection_macros.get(&id)),
                "themes" => ("slides", plan.theme_slides.get(&id)),
                _ => continue,
            };
            if let (Some(added), Some(values)) = (added, item[field].as_array_mut()) {
                for value in added {
                    if !values.contains(value) {
                        values.push(value.clone());
                    }
                }
            }
        }
        for item in imported
            .as_array()
            .ok_or_else(|| format!("Imported {key} must be an array."))?
        {
            // Only a replace or merge choice gives an imported entry the id of an existing one.
            match merged
                .iter_mut()
                .find(|existing| existing["id"] == item["id"])
            {
                Some(existing) => *existing = item.clone(),
                None => merged.push(item.clone()),
            }
        }
        document.insert((*key).into(), Value::Array(merged));
    }
    if let Some(imported) = document.remove("groups") {
        let mut groups = existing_list(workspace, "groups")?.to_vec();
        let known = ids(workspace, "groups")?;
        groups.extend(
            imported
                .as_array()
                .ok_or("Imported groups must be an array.")?
                .iter()
                .filter(|group| group["id"].as_str().is_none_or(|id| !known.contains(id)))
                .cloned(),
        );
        document.insert("groups".into(), Value::Array(groups));
    }
    if let Some(imported) = document.remove("layerTransitions") {
        let mut transitions = workspace["layerTransitions"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        transitions.extend(
            imported
                .as_object()
                .ok_or("Imported layer transitions must be an object.")?
                .clone(),
        );
        document.insert("layerTransitions".into(), Value::Object(transitions));
    }
    Ok(())
}

/// ProPresenter keeps outdated timer ids next to the timer name in layouts, themes and actions.
/// A reference to an unknown timer id points at the one timer with that name, imported timers first.
fn link_timers(workspace: &Value, document: &mut Map<String, Value>) -> Result<(), String> {
    let imported = list(document, "countdownTimers")?.to_vec();
    let existing = existing_list(workspace, "countdownTimers")?;
    for value in document.values_mut() {
        relink_timers(value, &imported, existing);
    }
    Ok(())
}

fn relink_timers(value: &mut Value, imported: &[Value], existing: &[Value]) {
    if value.is_object() {
        let mut references = vec![
            ("timerId", "timerName"),
            ("linkedTextTimerId", "linkedTextTimerName"),
        ];
        if value["type"] == "timer" {
            references.push(("targetId", "title"));
        }
        for (id_field, name_field) in references {
            let (Some(id), Some(name)) = (value[id_field].as_str(), value[name_field].as_str())
            else {
                continue;
            };
            if id.is_empty()
                || imported
                    .iter()
                    .chain(existing)
                    .any(|timer| timer["id"] == id)
            {
                continue;
            }
            let found = [imported, existing].into_iter().find_map(|timers| {
                let same = timers
                    .iter()
                    .filter(|timer| timer["name"].as_str().map(key) == Some(key(name)))
                    .collect::<Vec<_>>();
                (!same.is_empty()).then_some(same)
            });
            if let Some([timer]) = found.as_deref() {
                value[id_field] = timer["id"].clone();
            }
        }
    }
    match value {
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|value| relink_timers(value, imported, existing)),
        Value::Array(values) => values
            .iter_mut()
            .for_each(|value| relink_timers(value, imported, existing)),
        _ => {}
    }
}

/// Leaves out imported entries the workspace already has: favorites with the same name, the
/// default media bins, and the sample themes and timers added when ProPresenter had none.
/// References to them point at the existing entry.
fn drop_known(
    workspace: &Value,
    document: &mut Map<String, Value>,
    remap: &mut HashMap<String, String>,
) -> Result<(), String> {
    for (key, field) in PRESETS {
        let existing = existing_list(workspace, key)?;
        retain(document, key, |preset| {
            let name = preset[field]
                .as_str()
                .map(|name| name.trim().to_lowercase());
            let Some(same) = existing.iter().find(|known| {
                name.is_some()
                    && known[field].as_str().map(|name| name.trim().to_lowercase()) == name
            }) else {
                return true;
            };
            if let (Some(id), Some(known)) = (preset["id"].as_str(), same["id"].as_str()) {
                if id != known {
                    remap.insert(id.to_string(), known.to_string());
                }
            }
            false
        })?;
    }
    let bins = ids(workspace, "mediaLibraries")?;
    retain(document, "mediaLibraries", |bin| {
        !bin["id"]
            .as_str()
            .is_some_and(|id| DEFAULT_BINS.contains(&id) && bins.contains(id))
    })?;
    let sample_themes = crate::sample_content::theme_ids()?;
    let themes = ids(workspace, "themes")?;
    retain(document, "themes", |theme| {
        !theme["id"].as_str().is_some_and(|id| {
            sample_themes.iter().any(|sample| sample == id) && themes.contains(id)
        })
    })?;
    let sample_timers = crate::sample_content::countdown_timers()?;
    let timers = ids(workspace, "countdownTimers")?;
    retain(document, "countdownTimers", |timer| {
        !timer["id"].as_str().is_some_and(|id| {
            timers.contains(id) && sample_timers.iter().any(|sample| sample["id"] == id)
        })
    })?;
    Ok(())
}

/// Collections the operator tells apart by name get a numbered name when the workspace already
/// has one: libraries, top-level playlists, macro collections, themes, and prop collections.
fn rename_collections(
    workspace: &Value,
    document: &mut Map<String, Value>,
    merged_folders: &HashSet<String>,
) -> Result<(), String> {
    let top_level = |item: &Value| item["parentId"].as_str().is_none_or(str::is_empty);
    for (key, reusable) in [
        ("libraries", (|_: &Value| true) as fn(&Value) -> bool),
        ("playlist", top_level as fn(&Value) -> bool),
        ("macroCollections", |_| true),
        ("themes", |theme| {
            !crate::authoring::is_imported_layout_theme(theme)
        }),
    ] {
        let mut taken = names(
            existing_list(workspace, key)?
                .iter()
                .filter(|item| reusable(item))
                .filter_map(|item| item["title"].as_str()),
        );
        for item in list(document, key)?
            .iter_mut()
            .filter(|item| reusable(item))
        {
            let Some(title) = item["title"].as_str() else {
                continue;
            };
            let unique = unique(title, &taken);
            taken.insert(unique.to_lowercase());
            item["title"] = Value::String(unique);
        }
    }
    let existing = existing_list(workspace, "props")?;
    let mut taken = names(
        workspace["propFolders"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .chain(existing.iter().filter_map(|prop| prop["folder"].as_str()))
            .filter(|folder| !folder.is_empty()),
    );
    let mut renamed = HashMap::new();
    for prop in list(document, "props")? {
        let Some(folder) = prop["folder"]
            .as_str()
            .filter(|folder| !folder.is_empty() && !merged_folders.contains(&key(folder)))
        else {
            continue;
        };
        let folder = renamed
            .entry(folder.to_string())
            .or_insert_with(|| {
                let unique = unique(folder, &taken);
                taken.insert(unique.to_lowercase());
                unique
            })
            .clone();
        prop["folder"] = Value::String(folder);
    }
    Ok(())
}

fn resolve_libraries(
    workspace: &Value,
    document: &mut Map<String, Value>,
    resolutions: &Conflicts,
    remap: &mut HashMap<String, String>,
    plan: &mut Plan,
) -> Result<(), String> {
    let existing_items = existing_list(workspace, "library")?;
    let existing_libraries = existing_list(workspace, "libraries")?;
    let mut imported_titles = HashMap::new();
    for item in list(document, "library")? {
        if let (Some(id), Some(title)) = (item["id"].as_str(), item["title"].as_str()) {
            imported_titles.insert(id.to_string(), title.to_string());
        }
    }
    let mut dropped = HashSet::new();
    let mut retitled = HashMap::new();
    let mut kept = Vec::new();
    for library in list(document, "libraries")?.iter() {
        let title = library["title"].as_str().unwrap_or_default();
        let target = existing_libraries
            .iter()
            .find(|existing| existing["title"].as_str().map(key) == Some(key(title)));
        let item_ids = library["itemIds"]
            .as_array()
            .ok_or("Imported library item ids must be an array.")?
            .iter()
            .filter_map(Value::as_str);
        match (target, resolutions.choice("libraries", title)) {
            (Some(_), "skip") => {
                for id in item_ids {
                    dropped.insert(id.to_string());
                    let title = imported_titles.get(id).map(|title| key(title));
                    match existing_items
                        .iter()
                        .find(|item| item["title"].as_str().map(key) == title)
                        .and_then(|item| item["id"].as_str())
                    {
                        Some(existing) => {
                            remap.insert(id.to_string(), existing.to_string());
                        }
                        None => {
                            plan.gone.insert(id.to_string());
                        }
                    }
                }
            }
            (Some(target), "merge") => {
                let target_id = target["id"]
                    .as_str()
                    .ok_or("Workspace libraries require IDs.")?;
                let mut taken = HashMap::new();
                for id in target["itemIds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if let Some(item) = existing_items.iter().find(|item| item["id"] == id) {
                        if let Some(title) = item["title"].as_str() {
                            taken.entry(key(title)).or_insert_with(|| id.to_string());
                        }
                    }
                }
                let added = plan.library_items.entry(target_id.to_string()).or_default();
                for id in item_ids {
                    let Some(title) = imported_titles.get(id) else {
                        continue;
                    };
                    let Some(existing) = taken.get(&key(title)).cloned() else {
                        taken.insert(key(title), id.to_string());
                        added.push(Value::String(id.to_string()));
                        continue;
                    };
                    match resolutions
                        .presentation(library["title"].as_str().unwrap_or_default(), title)
                    {
                        "replace" => {
                            remap.insert(id.to_string(), existing);
                        }
                        "useExisting" => {
                            remap.insert(id.to_string(), existing);
                            dropped.insert(id.to_string());
                        }
                        _ => {
                            let names = taken.keys().cloned().collect();
                            let unique = unique(title, &names);
                            taken.insert(key(&unique), id.to_string());
                            retitled.insert(id.to_string(), unique);
                            added.push(Value::String(id.to_string()));
                        }
                    }
                }
            }
            _ => kept.push(library.clone()),
        }
    }
    document.insert("libraries".into(), Value::Array(kept));
    retain(document, "library", |item| {
        item["id"].as_str().is_none_or(|id| !dropped.contains(id))
    })?;
    for item in list(document, "library")? {
        if let Some(title) = item["id"].as_str().and_then(|id| retitled.get(id)) {
            item["title"] = Value::String(title.clone());
        }
    }
    Ok(())
}

fn resolve_playlists(
    workspace: &Value,
    document: &mut Map<String, Value>,
    resolutions: &Conflicts,
    plan: &mut Plan,
) -> Result<(), String> {
    let top_level = |playlist: &&Value| playlist["parentId"].as_str().is_none_or(str::is_empty);
    let existing = existing_list(workspace, "playlist")?;
    let mut skipped = HashSet::new();
    for playlist in list(document, "playlist")?.iter().filter(top_level) {
        let title = playlist["title"].as_str().unwrap_or_default();
        let Some(target) = existing
            .iter()
            .filter(top_level)
            .find(|existing| existing["title"].as_str().map(key) == Some(key(title)))
        else {
            continue;
        };
        let id = playlist["id"]
            .as_str()
            .ok_or("Imported playlists require IDs.")?;
        match resolutions.choice("playlists", title) {
            "skip" => {
                skipped.insert(id.to_string());
            }
            "replace" => {
                let target = target["id"]
                    .as_str()
                    .ok_or("Workspace playlists require IDs.")?;
                plan.replaced_playlists
                    .extend(with_descendants(existing, target));
            }
            _ => {}
        }
    }
    let mut gone = HashSet::new();
    for id in &skipped {
        gone.extend(with_descendants(list(document, "playlist")?, id));
    }
    retain(document, "playlist", |playlist| {
        playlist["id"].as_str().is_none_or(|id| !gone.contains(id))
    })?;
    plan.gone.extend(gone);
    Ok(())
}

/// `id` and every playlist inside it.
fn with_descendants(playlists: &[Value], id: &str) -> HashSet<String> {
    let mut found = HashSet::from([id.to_string()]);
    loop {
        let before = found.len();
        for playlist in playlists {
            if let (Some(child), Some(parent)) =
                (playlist["id"].as_str(), playlist["parentId"].as_str())
            {
                if found.contains(parent) {
                    found.insert(child.to_string());
                }
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

fn resolve_macro_collections(
    workspace: &Value,
    document: &mut Map<String, Value>,
    resolutions: &Conflicts,
    remap: &mut HashMap<String, String>,
    plan: &mut Plan,
) -> Result<(), String> {
    let existing = existing_list(workspace, "macroCollections")?;
    let mut removed = HashSet::new();
    let mut skipped = HashSet::new();
    for collection in list(document, "macroCollections")?.iter() {
        let title = collection["title"].as_str().unwrap_or_default();
        let Some(target) = existing
            .iter()
            .find(|existing| existing["title"].as_str().map(key) == Some(key(title)))
        else {
            continue;
        };
        let id = collection["id"]
            .as_str()
            .ok_or("Imported macro collections require IDs.")?;
        let target = target["id"]
            .as_str()
            .ok_or("Workspace macro collections require IDs.")?;
        match resolutions.choice("macroCollections", title) {
            "skip" => {
                removed.insert(id.to_string());
                skipped.insert(id.to_string());
            }
            "merge" => {
                removed.insert(id.to_string());
                remap.insert(id.to_string(), target.to_string());
                plan.collection_macros
                    .entry(target.to_string())
                    .or_default()
                    .extend(
                        collection["macroOrder"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .cloned(),
                    );
            }
            _ => {}
        }
    }
    retain(document, "macroCollections", |collection| {
        collection["id"]
            .as_str()
            .is_none_or(|id| !removed.contains(id))
    })?;
    // A macro that only belonged to skipped collections is skipped with them.
    let dropped = list(document, "macros")?
        .iter()
        .filter(|macro_| {
            macro_["collectionIds"].as_array().is_some_and(|ids| {
                !ids.is_empty()
                    && ids
                        .iter()
                        .all(|id| id.as_str().is_some_and(|id| skipped.contains(id)))
            })
        })
        .filter_map(|macro_| {
            let name = macro_["name"]
                .as_str()
                .or(macro_["title"].as_str())
                .map(key);
            Some((macro_["id"].as_str()?.to_string(), name))
        })
        .collect::<Vec<_>>();
    let dropped_ids = dropped
        .iter()
        .map(|(id, _)| id.clone())
        .collect::<HashSet<_>>();
    point_at_existing(
        existing_list(workspace, "macros")?,
        &["name", "title"],
        dropped,
        remap,
        plan,
    );
    retain(document, "macros", |macro_| {
        macro_["id"]
            .as_str()
            .is_none_or(|id| !dropped_ids.contains(id))
    })
}

fn resolve_props(
    workspace: &Value,
    document: &mut Map<String, Value>,
    resolutions: &Conflicts,
    remap: &mut HashMap<String, String>,
    plan: &mut Plan,
) -> Result<(), String> {
    let existing = existing_list(workspace, "props")?;
    let folders = names(
        workspace["propFolders"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .chain(existing.iter().filter_map(|prop| prop["folder"].as_str()))
            .filter(|folder| !folder.is_empty()),
    );
    let mut skipped = HashSet::new();
    for prop in list(document, "props")?.iter() {
        let Some(folder) = prop["folder"]
            .as_str()
            .filter(|folder| folders.contains(&key(folder)))
        else {
            continue;
        };
        match resolutions.choice("propFolders", folder) {
            "merge" => {
                plan.merged_folders.insert(key(folder));
            }
            "skip" => {
                skipped.insert(key(folder));
            }
            _ => {}
        }
    }
    let in_skipped = |prop: &Value| {
        prop["folder"]
            .as_str()
            .is_some_and(|folder| skipped.contains(&key(folder)))
    };
    let dropped = list(document, "props")?
        .iter()
        .filter(|prop| in_skipped(prop))
        .filter_map(|prop| {
            Some((
                prop["id"].as_str()?.to_string(),
                prop["title"].as_str().map(key),
            ))
        })
        .collect();
    point_at_existing(existing, &["title"], dropped, remap, plan);
    retain(document, "props", |prop| !in_skipped(prop))
}

fn resolve_themes(
    workspace: &Value,
    document: &mut Map<String, Value>,
    resolutions: &Conflicts,
    remap: &mut HashMap<String, String>,
    plan: &mut Plan,
) -> Result<(), String> {
    let existing = existing_list(workspace, "themes")?;
    let mut removed = HashSet::new();
    for theme in list(document, "themes")?.iter() {
        if crate::authoring::is_imported_layout_theme(theme) {
            continue;
        }
        let title = theme["title"].as_str().unwrap_or_default();
        let Some(target) = existing.iter().find(|existing| {
            !crate::authoring::is_imported_layout_theme(existing)
                && existing["title"].as_str().map(key) == Some(key(title))
        }) else {
            continue;
        };
        let id = theme["id"].as_str().ok_or("Imported themes require IDs.")?;
        let target_id = target["id"]
            .as_str()
            .ok_or("Workspace themes require IDs.")?;
        match resolutions.choice("themes", title) {
            // Slides keep pointing at a layout of the same id in the existing theme.
            "skip" => {
                removed.insert(id.to_string());
                remap.insert(id.to_string(), target_id.to_string());
            }
            "merge" => {
                removed.insert(id.to_string());
                remap.insert(id.to_string(), target_id.to_string());
                let taken = target["slides"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|slide| slide["id"].as_str())
                    .collect::<HashSet<_>>();
                let mut slides = theme["slides"].as_array().cloned().unwrap_or_default();
                for slide in &mut slides {
                    let Some(slide_id) = slide["id"].as_str().map(str::to_string) else {
                        continue;
                    };
                    if taken.contains(slide_id.as_str()) {
                        let new = Uuid::new_v4().to_string();
                        remap.insert(format!("{id}::{slide_id}"), format!("{target_id}::{new}"));
                        slide["id"] = Value::String(new);
                    }
                }
                plan.theme_slides
                    .entry(target_id.to_string())
                    .or_default()
                    .extend(slides);
            }
            _ => {}
        }
    }
    retain(document, "themes", |theme| {
        theme["id"].as_str().is_none_or(|id| !removed.contains(id))
    })
}

/// Left-out entries point at the existing entry with the same name; without one they are gone.
fn point_at_existing(
    existing: &[Value],
    fields: &[&str],
    dropped: Vec<(String, Option<String>)>,
    remap: &mut HashMap<String, String>,
    plan: &mut Plan,
) {
    for (id, name) in dropped {
        let same = existing.iter().find(|item| {
            name.is_some()
                && fields
                    .iter()
                    .find_map(|field| item[*field].as_str())
                    .map(key)
                    == name
        });
        match same.and_then(|item| item["id"].as_str()) {
            Some(existing) => {
                remap.insert(id, existing.to_string());
            }
            None => {
                plan.gone.insert(id);
            }
        }
    }
}

/// Playlists lose entries for presentations that were left out without an existing one to use;
/// the import report names each playlist that lost one.
fn drop_gone_references(
    document: &mut Map<String, Value>,
    gone: &HashSet<String>,
) -> Result<(), String> {
    let mut warnings = Vec::new();
    for playlist in list(document, "playlist")? {
        if let Some(ids) = playlist["itemIds"].as_array_mut() {
            ids.retain(|id| id.as_str().is_none_or(|id| !gone.contains(id)));
        }
        let Some(items) = playlist["items"].as_array_mut() else {
            continue;
        };
        let before = items.len();
        items.retain(|item| item["itemId"].as_str().is_none_or(|id| !gone.contains(id)));
        if items.len() < before {
            warnings.push(Value::String(format!(
                "{}: entries for presentations that were skipped were removed",
                playlist["title"].as_str().unwrap_or_default()
            )));
        }
    }
    if !warnings.is_empty() {
        document
            .entry("importWarnings")
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or("Import warnings must be an array.")?
            .extend(warnings);
    }
    Ok(())
}

fn rewrite_plan(plan: &mut Plan, remap: &HashMap<String, String>) {
    for values in plan.library_items.values_mut() {
        for value in values.iter_mut() {
            rewrite_references(value, "itemIds", remap);
        }
    }
    for values in plan.collection_macros.values_mut() {
        for value in values.iter_mut() {
            rewrite_references(value, "macroOrder", remap);
        }
    }
    for slides in plan.theme_slides.values_mut() {
        for slide in slides.iter_mut() {
            rewrite_references(slide, "", remap);
        }
    }
}

/// What this import added, for the report; the lists themselves also hold the existing entries.
fn count_imported(document: &mut Map<String, Value>) {
    let mut counts = Map::new();
    for key in APPENDED
        .iter()
        .chain(PRESETS.iter().map(|(key, _)| key))
        .chain(["groups"].iter())
    {
        if let Some(Value::Array(values)) = document.get(*key) {
            counts.insert((*key).into(), values.len().into());
        }
    }
    if let Some(stats) = document.get_mut("stats").and_then(Value::as_object_mut) {
        stats.insert("imported".into(), Value::Object(counts));
    }
}

fn unique(title: &str, taken: &HashSet<String>) -> String {
    crate::workspace_import::unique_import_title(title, |name| {
        taken.contains(&name.trim().to_lowercase())
    })
}

fn names<'a>(names: impl Iterator<Item = &'a str>) -> HashSet<String> {
    names.map(key).collect()
}

/// Rewrites references to renumbered entries. Only fields named `…Id`, `…Ids` and `macroOrder`
/// hold references; names and text can equal an id derived from them and stay as they are.
/// A `theme::layout` reference keeps its layout part unless that pair itself was renumbered.
fn rewrite_references(value: &mut Value, key: &str, remap: &HashMap<String, String>) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields.iter_mut() {
                rewrite_references(value, key, remap);
            }
        }
        Value::Array(values) => {
            for value in values {
                rewrite_references(value, key, remap);
            }
        }
        Value::String(text)
            if key.ends_with("Id") || key.ends_with("Ids") || key == "macroOrder" =>
        {
            if let Some(new) = remap.get(text.as_str()) {
                *text = new.clone();
                return;
            }
            let (id, rest) = text
                .split_once("::")
                .map_or((text.as_str(), None), |(id, rest)| (id, Some(rest)));
            if let Some(new) = remap.get(id) {
                *text = rest.map_or_else(|| new.clone(), |rest| format!("{new}::{rest}"));
            }
        }
        _ => {}
    }
}

/// The imported entries of `key`; a category that was not imported has none.
fn list<'a>(document: &'a mut Map<String, Value>, key: &str) -> Result<&'a mut [Value], String> {
    match document.get_mut(key) {
        Some(Value::Array(values)) => Ok(values),
        Some(_) => Err(format!("Imported {key} must be an array.")),
        None => Ok(&mut []),
    }
}

fn retain(
    document: &mut Map<String, Value>,
    key: &str,
    keep: impl FnMut(&Value) -> bool,
) -> Result<(), String> {
    match document.get_mut(key) {
        Some(Value::Array(values)) => {
            values.retain(keep);
            Ok(())
        }
        Some(_) => Err(format!("Imported {key} must be an array.")),
        None => Ok(()),
    }
}

fn existing_list<'a>(workspace: &'a Value, key: &str) -> Result<&'a [Value], String> {
    match workspace.get(key) {
        Some(Value::Array(values)) => Ok(values),
        None => Ok(&[]),
        Some(_) => Err(format!("Workspace {key} must be an array.")),
    }
}

fn ids<'a>(workspace: &'a Value, key: &str) -> Result<HashSet<&'a str>, String> {
    Ok(existing_list(workspace, key)?
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect())
}
