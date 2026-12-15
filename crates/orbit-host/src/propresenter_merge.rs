//! Adds an imported ProPresenter workspace to the active workspace instead of replacing its content.

use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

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

pub(super) fn merge(
    workspace: &Value,
    patch: &mut Value,
    wants_settings: bool,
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
    let mut remap = HashMap::new();
    drop_known(workspace, document, &mut remap)?;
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
    rename_collections(workspace, document)?;
    for key in APPENDED.iter().chain(PRESETS.iter().map(|(key, _)| key)) {
        let Some(imported) = document.remove(*key) else {
            continue;
        };
        let mut merged = existing_list(workspace, key)?.to_vec();
        merged.extend(
            imported
                .as_array()
                .ok_or_else(|| format!("Imported {key} must be an array."))?
                .iter()
                .cloned(),
        );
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
fn rename_collections(workspace: &Value, document: &mut Map<String, Value>) -> Result<(), String> {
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
        let Some(folder) = prop["folder"].as_str().filter(|folder| !folder.is_empty()) else {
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

fn unique(title: &str, taken: &HashSet<String>) -> String {
    crate::workspace_import::unique_import_title(title, |name| {
        taken.contains(&name.trim().to_lowercase())
    })
}

fn names<'a>(names: impl Iterator<Item = &'a str>) -> HashSet<String> {
    names.map(|name| name.trim().to_lowercase()).collect()
}

/// Rewrites references to renumbered entries. Only fields named `…Id`, `…Ids` and `macroOrder`
/// hold references; names and text can equal an id derived from them and stay as they are.
/// A `theme::layout` reference keeps its layout part.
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
