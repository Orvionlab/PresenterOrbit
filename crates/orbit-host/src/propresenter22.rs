//! Read-only adapter for ProPresenter 22's SQLite/Loro document store. The import
//! converters consume protobuf, so the projection lives in a private temporary directory.

#[path = "propresenter22/protobuf.rs"]
mod protobuf;

use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

use loro::LoroDoc;
use rusqlite::{Connection, OpenFlags, Row};
use serde::Serialize;
use serde_json::{json, Value};
use tempfile::TempDir;

use super::ImportSelection;

const DATABASE: &str = "DocumentStore/workspace-v1.sqlite3";
const MARKER: &str = "DocumentStore/workspace-storage-v1";
const MAX_SNAPSHOT_BYTES: i64 = 64 * 1024 * 1024;
const MAX_WARNINGS: usize = 64;

#[derive(Serialize)]
pub(super) struct WorkspaceEntry {
    title: String,
    path: PathBuf,
}

pub(super) fn workspaces(root: &Path) -> Result<Vec<WorkspaceEntry>, String> {
    let registry = root.join("registry-v1.sqlite3");
    if !registry.try_exists().map_err(error)? {
        return Ok(Vec::new());
    }
    let db = open_database(&registry)?;
    let mut query = db
        .prepare("SELECT local_uuid, display_name FROM workspaces ORDER BY display_name COLLATE NOCASE, local_uuid")
        .map_err(error)?;
    let mut rows = query.query([]).map_err(error)?;
    let mut workspaces = Vec::new();
    while let Some(row) = rows.next().map_err(error)? {
        let id: String = row.get(0).map_err(error)?;
        uuid::Uuid::parse_str(&id).map_err(error)?;
        let path = root.join(id);
        if !path.join(DATABASE).try_exists().map_err(error)? {
            continue;
        }
        let title: String = row.get(1).map_err(error)?;
        if title.trim().is_empty() {
            return Err(format!(
                "ProPresenter workspace '{}' has no title.",
                path.display()
            ));
        }
        workspaces.push(WorkspaceEntry { title, path });
    }
    Ok(workspaces)
}

fn open_database(path: &Path) -> Result<Connection, String> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(error)?;
    db.pragma_update(None, "trusted_schema", false)
        .map_err(error)?;
    Ok(db)
}

pub(super) struct Projection {
    directory: TempDir,
    warnings: Vec<String>,
    pub(super) empty_masks: bool,
}

impl Projection {
    pub(super) fn path(&self) -> &Path {
        self.directory.path()
    }

    pub(super) fn attach_report(self, source: &Path, content: &mut Value) -> Result<(), String> {
        let staged = self.path();
        let staged_text = staged.to_string_lossy();
        let path_text = source.to_string_lossy();
        for category in ["library", "themes", "stageLayouts", "props", "masks"] {
            for record in content[category].as_array_mut().into_iter().flatten() {
                for key in ["sourcePath", "importSourcePath"] {
                    if let Some(relative) = record[key]
                        .as_str()
                        .and_then(|path| Path::new(path).strip_prefix(staged).ok())
                    {
                        record[key] = json!(source.join(relative));
                    }
                }
            }
        }
        let warnings = content["importWarnings"]
            .as_array_mut()
            .ok_or("Import warnings are required.")?;
        for warning in warnings.iter_mut() {
            if let Some(value) = warning.as_str() {
                if let Some(suffix) = value.strip_prefix(staged_text.as_ref()) {
                    *warning = json!(format!("{path_text}{suffix}"));
                }
            }
        }
        warnings.extend(self.warnings.iter().map(|message| {
            json!(source.join("DocumentStore").display().to_string() + ": " + message)
        }));
        content["stats"]["proPresenterStorage"] = json!("sqlite-v1");
        Ok(())
    }

    pub(super) fn open(
        source: &Path,
        selection: Option<&ImportSelection>,
    ) -> Result<Option<Self>, String> {
        let database = source.join(DATABASE);
        let marker = source.join(MARKER);
        if !database.try_exists().map_err(error)? && !marker.try_exists().map_err(error)? {
            return Ok(None);
        }
        if marker.try_exists().map_err(error)?
            && fs::read_to_string(marker).map_err(error)?.trim() != "sqlite-v1"
        {
            return Err("Unsupported ProPresenter workspace storage version.".into());
        }
        let db = open_database(&database)?;
        let mut query = db
            .prepare(
                "SELECT shared.kind, shared.core_path, shared.availability,
                    length(shared.snapshot), length(local.snapshot),
                    CASE WHEN length(shared.snapshot) <= ?1
                         AND (NOT ?2 OR shared.kind <> 'Presentation') THEN shared.snapshot END,
                    CASE WHEN length(local.snapshot) <= ?1
                         AND (NOT ?2 OR shared.kind <> 'Presentation') THEN local.snapshot END
             FROM workspace_streams AS shared
             LEFT JOIN workspace_streams AS local
                 ON local.document_id = shared.document_id AND local.scope = 1
                 AND local.kind = shared.kind AND local.availability = 0
             WHERE shared.scope = 0
             ORDER BY shared.kind, shared.core_path, shared.document_id",
            )
            .map_err(error)?;
        let mut rows = query
            .query((MAX_SNAPSHOT_BYTES, selection.is_none()))
            .map_err(error)?;
        let mut projection = Self {
            directory: tempfile::Builder::new()
                .prefix("orbit-propresenter-")
                .tempdir()
                .map_err(error)?,
            warnings: Vec::new(),
            empty_masks: false,
        };
        fs::create_dir(projection.path().join("Libraries")).map_err(error)?;
        while let Some(row) = rows.next().map_err(error)? {
            projection.project(row, source, selection)?;
        }
        Ok(Some(projection))
    }

    fn project(
        &mut self,
        row: &Row<'_>,
        source: &Path,
        selection: Option<&ImportSelection>,
    ) -> Result<(), String> {
        let kind: String = row.get(0).map_err(error)?;
        if selection.is_some_and(|selection| !selected(selection, &kind)) {
            return Ok(());
        }
        let path: Option<String> = row.get(1).map_err(error)?;
        let label = path.as_deref().unwrap_or(&kind);
        let availability: i64 = row.get(2).map_err(error)?;
        if availability != 0 {
            self.warn(
                label,
                "ProPresenter document is not downloaded on this computer",
            );
            return Ok(());
        }
        let (file, message) = match kind.as_str() {
            "LibraryData" => (PathBuf::new(), ""),
            "Presentation" => (
                document_path("Libraries", path.as_deref(), Some("pro"))?,
                "Presentation",
            ),
            "Theme" => (
                document_path("Themes", path.as_deref(), None)?,
                "Template.Document",
            ),
            "Effect" => {
                let mut path = path
                    .as_deref()
                    .and_then(relative_path)
                    .ok_or("ProPresenter effect preset has an invalid core path.")?
                    .into_os_string();
                path.push(".effectpreset");
                (Path::new("Presets/Effect").join(path), "Effect.Preset")
            }
            "PlaylistLibrary" => ("Playlists/Library".into(), "PlaylistDocument"),
            "PlaylistMedia" => ("Playlists/Media".into(), "PlaylistDocument"),
            "PlaylistAudio" => ("Playlists/Audio".into(), "PlaylistDocument"),
            "Workspace" => ("Workspace".into(), "ProPresenterWorkspace"),
            "Stage" => ("Stage".into(), "Stage.Document"),
            "Props" => ("Configuration/Props".into(), "PropDocument"),
            "Groups" => ("Configuration/Groups".into(), "ProGroupsDocument"),
            "Timers" => ("Configuration/Timers".into(), "TimersDocument"),
            "Macros" => ("Configuration/Macros".into(), "MacrosDocument"),
            "Messages" => ("Configuration/Messages".into(), "MessageDocument"),
            "ClearGroups" => ("Configuration/ClearGroups".into(), "ClearGroupsDocument"),
            "CommunicationDevices" => {
                ("Configuration/Communications".into(), "CommunicationDevice")
            }
            "KeyMappings" => ("Configuration/KeyMappings".into(), "KeyMappingDocument"),
            "Labels" => ("Configuration/Labels".into(), "Action.Label"),
            "TestPatterns" | "Ccli" | "Calendar" | "PlaylistTemplates" => return Ok(()),
            _ => {
                self.warn(label, "ProPresenter 22 document type is unsupported");
                return Ok(());
            }
        };
        if kind == "Presentation" {
            // The folder importer inventories IDs by path, including presentations the operator
            // deselected. It never opens the placeholder files for those IDs.
            let Some(selection) = selection else {
                return self.write(&file, &[]);
            };
            let library = file
                .iter()
                .nth(1)
                .and_then(|part| part.to_str())
                .ok_or("ProPresenter presentation has no library.")?;
            if !selection.wants_library(library) {
                return Ok(());
            }
            let id =
                super::presentation_id(&self.path().join("Libraries"), &self.path().join(&file));
            if !selection.wants_presentation(&id) {
                return self.write(&file, &[]);
            }
        }
        let mut data = snapshot(row, 3, 5).map_err(|error| format!("{label}: {error}"))?;
        if kind == "LibraryData" {
            return self.create_libraries(&data);
        }
        let local = if row.get::<_, Option<i64>>(4).map_err(error)?.is_some() {
            snapshot(row, 4, 6).map_err(|error| format!("{label}: {error}"))?
        } else {
            Value::Null
        };
        if empty_document(&kind, &data, &local) {
            return Ok(());
        }
        match kind.as_str() {
            "Presentation" => presentation(&mut data)?,
            "PlaylistLibrary" | "PlaylistMedia" | "PlaylistAudio" => {
                data = playlist_document(&data, &local, &kind)?;
            }
            "Workspace" => {
                merge(&mut data, &local);
                if let Some(settings) = data.get_mut("record_settings") {
                    merge_active_recording_preset(settings);
                }
                self.empty_masks = empty_list(&data["masks"]);
            }
            "Timers" => merge_rows(&mut data["timers"], &local["timers"], "uuid"),
            "Messages" => merge_rows(&mut data["messages"], &local["messages"], "uuid"),
            "CommunicationDevices" => merge_rows(&mut data["devices"], &local["devices"], "id"),
            _ => {}
        }
        let (bytes, omitted) = if kind == "Labels" {
            protobuf::encode_rows(
                message,
                data["labels"]
                    .as_array()
                    .ok_or("ProPresenter labels are invalid.")?,
                source,
            )?
        } else if kind == "CommunicationDevices" {
            protobuf::encode_rows(
                message,
                data["devices"]
                    .as_array()
                    .ok_or("ProPresenter communication devices are invalid.")?,
                source,
            )?
        } else {
            protobuf::encode(message, &data, source)?
        };
        if !omitted.is_empty() {
            let fields = omitted.into_iter().collect::<Vec<_>>().join(", ");
            self.warn(
                label,
                &format!("ProPresenter fields could not be read: {fields}"),
            );
        }
        self.write(&file, &bytes)
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> Result<(), String> {
        let file = self.path().join(path);
        fs::create_dir_all(
            file.parent()
                .ok_or("ProPresenter projection path has no parent.")?,
        )
        .map_err(error)?;
        File::create_new(&file)
            .and_then(|mut output| output.write_all(bytes))
            .map_err(error)
    }

    fn create_libraries(&self, data: &Value) -> Result<(), String> {
        let libraries = data["rootLibrary"]["ChildType"]["libraryChildren"]["libraries"]
            .as_array()
            .ok_or("ProPresenter library catalog is invalid.")?;
        for library in libraries {
            let path = library["url"]["RelativeFilePath"]["local"]["path"]
                .as_str()
                .and_then(relative_path)
                .filter(|path| path.starts_with("Libraries") && path.components().count() > 1)
                .ok_or("ProPresenter library catalog contains an invalid path.")?;
            fs::create_dir_all(self.path().join(path)).map_err(error)?;
        }
        Ok(())
    }

    fn warn(&mut self, label: &str, message: &str) {
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(format!("{label}: {message}"));
        }
    }
}

fn empty_list(value: &Value) -> bool {
    value.as_array().is_some_and(Vec::is_empty)
}

fn empty_document(kind: &str, shared: &Value, local: &Value) -> bool {
    let empty_or_absent = |value: &Value| value.is_null() || empty_list(value);
    match kind {
        "CommunicationDevices" | "Messages" => {
            let key = if kind == "Messages" {
                "messages"
            } else {
                "devices"
            };
            empty_list(&shared[key]) && empty_or_absent(&local[key])
        }
        "Props" => {
            shared["transition"].is_null()
                && empty_or_absent(&shared["cues"])
                && shared["prop_collections"]
                    .as_array()
                    .is_some_and(|collections| {
                        collections.iter().all(|collection| {
                            empty_list(&collection["cues"])
                                && empty_or_absent(&collection["items"])
                                && collection["single_prop_enabled"] != true
                        })
                    })
        }
        _ => false,
    }
}

fn selected(selection: &ImportSelection, kind: &str) -> bool {
    let category = match kind {
        "Theme" => "themes",
        "Effect" => "presets",
        "PlaylistLibrary" => "playlists",
        "PlaylistMedia" | "PlaylistAudio" => "media",
        "Stage" => "stageLayouts",
        "Props" => "props",
        "Groups" => "groups",
        "Timers" => "timers",
        "Macros" => "macros",
        "Messages" => "messages",
        "Labels" | "ClearGroups" | "CommunicationDevices" | "KeyMappings" => "settings",
        "Workspace" => return selection.wants("masks") || selection.wants("settings"),
        _ => return true,
    };
    selection.wants(category)
}

fn error(error: impl std::fmt::Display) -> String {
    format!("ProPresenter 22 workspace could not be read: {error}")
}

fn snapshot(row: &Row<'_>, length: usize, column: usize) -> Result<Value, String> {
    let length: i64 = row.get(length).map_err(error)?;
    if !(1..=MAX_SNAPSHOT_BYTES).contains(&length) {
        return Err("ProPresenter document has an unsupported snapshot size.".into());
    }
    let bytes = row
        .get_ref(column)
        .map_err(error)?
        .as_blob()
        .map_err(error)?;
    let doc = LoroDoc::new();
    let imported = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let status = doc.import(bytes).map_err(error)?;
        if status.pending.is_some() {
            return Err("ProPresenter document is missing snapshot dependencies.".into());
        }
        serde_json::to_value(doc.get_deep_value()).map_err(error)
    }))
    .map_err(|_| "ProPresenter document contains an invalid Loro snapshot.".to_string())??;
    imported
        .get("root")
        .filter(|root| root.is_object())
        .cloned()
        .ok_or_else(|| "ProPresenter document has no root map.".into())
}

fn relative_path(input: &str) -> Option<PathBuf> {
    // Core paths are slash-delimited even on Windows. Reject device paths and
    // traversal before joining anything from a workspace to the projection.
    let mut path = PathBuf::new();
    for part in input.split('/') {
        if part.is_empty()
            || matches!(part, "." | "..")
            || part.ends_with(['.', ' '])
            || part
                .chars()
                .any(|c| c.is_control() || r#"\:<>"|?*"#.contains(c))
        {
            return None;
        }
        path.push(part);
    }
    Some(path)
}

fn document_path(
    base: &str,
    core: Option<&str>,
    extension: Option<&str>,
) -> Result<PathBuf, String> {
    let core = core
        .and_then(|core| {
            let Some(extension) = extension else {
                return relative_path(core);
            };
            let (folder, stem) = core.rsplit_once('/')?;
            if matches!(stem, "" | "." | "..") {
                return None;
            }
            // ProPresenter stores presentation paths without the extension. A space or dot
            // at the end of the stem is valid once it is followed by the extension.
            relative_path(&format!("{folder}/{stem}.{extension}"))
        })
        .filter(|path| path.components().count() >= 2)
        .ok_or_else(|| format!("ProPresenter {base} document has an invalid core path."))?;
    Ok(Path::new(base).join(core))
}

fn merge(value: &mut Value, fields: &Value) {
    if let (Some(value), Some(fields)) = (value.as_object_mut(), fields.as_object()) {
        value.extend(fields.clone());
    }
}

fn merge_active_recording_preset(settings: &mut Value) {
    let local = &settings["active_local_preset"];
    if local["id"].as_str().is_none() || local["id"] != settings["active_preset"]["id"] {
        return;
    }
    let local_streams = local["streams"].clone();
    let Some(streams) = settings["active_preset"]["streams"].as_array_mut() else {
        return;
    };
    for stream in streams {
        let Some(id) = stream["id"].as_str() else {
            continue;
        };
        let Some(mut local) = local_streams
            .as_array()
            .into_iter()
            .flatten()
            .find(|local| local["id"] == id)
            .and_then(Value::as_object)
            .cloned()
        else {
            continue;
        };
        if let Some(Value::Array(destinations)) = local.remove("destinations") {
            for (shared, local) in stream["destinations"]
                .as_array_mut()
                .into_iter()
                .flatten()
                .zip(destinations)
            {
                let local = &local["Destination"];
                let Some(tag) = local["__tag"]
                    .as_str()
                    .filter(|tag| shared["Destination"]["__tag"] == *tag)
                else {
                    continue;
                };
                if let Some(fields) = shared
                    .get_mut("Destination")
                    .and_then(|value| value.get_mut(tag))
                {
                    merge(fields, &local[tag]);
                }
            }
        }
        merge(stream, &Value::Object(local));
    }
}

fn merge_rows(shared: &mut Value, local: &Value, id: &str) {
    if let (Some(rows), Some(supplements)) = (shared.as_array_mut(), local.as_array()) {
        for row in rows {
            if let Some(uuid) = row[id].as_str() {
                if let Some(supplement) = supplements.iter().find(|other| other[id] == uuid) {
                    merge(row, supplement);
                }
            }
        }
    }
}

fn presentation(data: &mut Value) -> Result<(), String> {
    let mut groups = Vec::new();
    let mut cues = Vec::new();
    let records = data["cues"]
        .as_object()
        .ok_or("ProPresenter presentation has no cue map.")?;
    for node in list(&data["cue_group_placements"])? {
        let meta = &node["meta"];
        let mut group = meta["Kind"]["group"].clone();
        if !group.is_object() {
            return Err("ProPresenter presentation has an unsupported cue group placement.".into());
        }
        group["uuid"] = meta["uuid"].clone();
        let mut cue_ids = Vec::new();
        for child in list(&node["children"])? {
            let id = child["meta"]["uuid"]
                .as_str()
                .ok_or("ProPresenter cue placement has no identity.")?;
            let cue = records
                .get(id)
                .ok_or("ProPresenter cue placement has no matching cue.")?;
            cue_ids.push(Value::String(id.to_string()));
            cues.push(cue.clone());
        }
        groups.push(json!({"group": group, "cue_identifiers": cue_ids}));
    }
    data["cue_groups"] = json!(groups);
    data["cues"] = json!(cues);
    Ok(())
}

fn list(value: &Value) -> Result<&[Value], String> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "ProPresenter 22 document has an invalid ordered list.".into())
}

fn playlist_document(data: &Value, local: &Value, kind: &str) -> Result<Value, String> {
    let (category, root_id) = match kind {
        "PlaylistLibrary" => (1, "93DB59CF-FECE-5A79-A81C-1E408059AC7A"),
        "PlaylistMedia" => (2, "2539CE3F-3888-5FF0-9951-E15E34091759"),
        _ => (3, "D13ABFDA-8F24-50EB-A457-55974BAB2AF6"),
    };
    let mut nodes = list(&data["playlists"])?;
    if let [node] = nodes {
        let meta = &node["meta"];
        // The category group is hidden in ProPresenter. Migrated workspaces can use an unnamed root.
        if meta["Kind"]["__tag"] == "group"
            && (meta["name"] == ""
                || meta["uuid"]
                    .as_str()
                    .is_some_and(|id| id.eq_ignore_ascii_case(root_id)))
        {
            nodes = list(&node["children"])?;
        }
    }
    let children = nodes
        .iter()
        .map(|node| playlist_node(node, &local["node_states"], 0))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"type": category, "root_node": {"type": 4, "children": children}}))
}

fn playlist_node(node: &Value, local: &Value, depth: usize) -> Result<Value, String> {
    if depth >= 64 {
        return Err("ProPresenter playlist nesting exceeds the supported depth.".into());
    }
    let meta = &node["meta"];
    let uuid = meta["uuid"]
        .as_str()
        .ok_or("ProPresenter playlist node has no identity.")?;
    let kind = meta["Kind"]["__tag"]
        .as_str()
        .ok_or("ProPresenter playlist node has no type.")?;
    let mut result = meta["Kind"][kind].clone();
    if !result.is_object() {
        return Err(format!(
            "Unsupported ProPresenter playlist node type: {kind}."
        ));
    }
    result["uuid"] = json!(uuid);
    result["name"] = meta["name"].clone();
    merge(&mut result, &local[uuid]);
    let children = list(&node["children"])?;
    match kind {
        "group" => {
            result["type"] = json!(2);
            result["children"] = json!(children
                .iter()
                .map(|node| playlist_node(node, local, depth + 1))
                .collect::<Result<Vec<_>, _>>()?);
        }
        "playlist" => {
            result["type"] = json!(if result["LinkData"]["__tag"] == "smart_directory" {
                3
            } else {
                1
            });
            let items = children
                .iter()
                .map(|node| playlist_node(node, local, depth + 1))
                .collect::<Result<Vec<_>, _>>()?;
            result["items"] = json!({"items": items});
        }
        "item" => {}
        _ => {
            return Err(format!(
                "Unsupported ProPresenter playlist node type: {kind}."
            ))
        }
    }
    Ok(result)
}
