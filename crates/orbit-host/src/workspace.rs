use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs::{self, File},
    io::{BufReader, Read},
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::SystemTime,
};

#[cfg(windows)]
use std::fs::OpenOptions;

use chrono::Utc;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::workspace_document::WorkspaceDocument;
pub use crate::workspace_import_selection::ImportSelection;
use crate::{
    output_arrangement::{effective_slide_group_id, slide_group_id, NO_GROUP},
    settings,
};

#[path = "propresenter_proto.rs"]
pub(crate) mod propresenter_proto;

#[path = "propresenter22.rs"]
mod propresenter22;

#[path = "import_export_report.rs"]
mod import_export_report;

#[path = "content_themes.rs"]
pub(crate) mod content_themes;

#[path = "slide_text_edit.rs"]
pub(crate) mod slide_text_edit;

#[path = "propresenter_archive.rs"]
pub(crate) mod propresenter_archive;
pub use propresenter_archive::archive_titles as pro_presenter_archive_titles;
pub use propresenter_archive::import_archive as import_pro_presenter_archive;

#[path = "propresenter_legacy.rs"]
mod propresenter_legacy;

#[path = "presentation_files.rs"]
pub(crate) mod presentation_files;

#[path = "pptx_import.rs"]
mod pptx_import;
pub use pptx_import::import as import_pptx;
pub use pptx_import::title as pptx_title;

#[path = "pptx_fonts.rs"]
mod pptx_fonts;

#[path = "pptx_package.rs"]
mod pptx_package;

#[path = "pptx_slide.rs"]
mod pptx_slide;

#[path = "pptx_text.rs"]
mod pptx_text;

#[path = "propresenter_assets.rs"]
pub(crate) mod propresenter_assets;

#[path = "propresenter_charts.rs"]
mod propresenter_charts;

#[path = "propresenter_merge.rs"]
mod propresenter_merge;

#[path = "screen_preview_import.rs"]
mod screen_preview_import;

#[path = "timeline_soundtrack_import.rs"]
mod timeline_soundtrack_import;

#[path = "workspace_storage.rs"]
mod storage;
pub(crate) use storage::{initial_uuid, record_ids, record_key};

pub(crate) const WORKSPACE_FILE_NAME: &str = "workspace.sqlite3";
pub(crate) const WORKSPACE_TRANSACTION_DIRECTORY: &str = ".presenter-orbit-write";
const MAX_IMPORT_WARNINGS: usize = 64;

#[derive(Default)]
struct ImportStats {
    scanned_file_count: u64,
    skipped_file_count: u64,
    warnings: Vec<String>,
    application_versions: BTreeSet<String>,
}

impl ImportStats {
    fn findings(&mut self, path: &Path, value: &Value) {
        import_export_report::import_findings(
            value,
            &path.display().to_string(),
            &mut self.warnings,
        );
    }

    fn scanned(&mut self) {
        self.scanned_file_count = self.scanned_file_count.saturating_add(1);
    }

    /// Records each release and reports versions ahead of the importer's reference schemas.
    fn source_version(&mut self, path: &Path, bytes: &[u8]) {
        let Some((version, newer)) = propresenter_proto::application_version(bytes) else {
            return;
        };
        if self.application_versions.insert(version.clone()) && newer {
            self.warn(
                path,
                &format!(
                    "written by ProPresenter {version}, newer than the importer's reference schemas; unknown fields are skipped"
                ),
            );
        }
    }

    fn warn(&mut self, path: &Path, finding: &str) {
        if self.warnings.len() < MAX_IMPORT_WARNINGS {
            self.warnings.push(format!("{}: {finding}", path.display()));
        }
    }

    fn skipped(&mut self, path: &Path, reason: &str) {
        self.skipped_file_count = self.skipped_file_count.saturating_add(1);
        if self.warnings.len() < MAX_IMPORT_WARNINGS {
            self.warnings.push(format!("{}: {reason}", path.display()));
        }
    }
}

pub fn workspace_path(folder: &Path) -> PathBuf {
    folder.join(WORKSPACE_FILE_NAME)
}

pub fn ensure_workspace(path: &Path) -> Result<(), String> {
    ensure_workspace_with_id(path, Uuid::new_v4())
}

pub(crate) fn ensure_workspace_with_id(path: &Path, id: Uuid) -> Result<(), String> {
    let folder = workspace_folder(path)?;
    if path.try_exists().map_err(|error| error.to_string())? {
        storage::open(path, false)?;
        return Ok(());
    }

    fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let assets = Path::new("Media/Assets");
    let assets = workspace_target_path(folder, assets)?;
    fs::create_dir_all(&assets).map_err(|error| error.to_string())?;
    sync_directory_chain(&assets, folder)?;

    let mut workspace = json!({
        "schema": "presenter-orbit.workspace", "version": WORKSPACE_VERSION, "id": id.to_string(),
        "title": "Presenter Orbit Workspace", "createdAt": "1970-01-01T00:00:00.000Z",
        "updatedAt": "1970-01-01T00:00:00.000Z", "importedFrom": null,
        "storage": { "layout": "sqlite" },
        "stats": { "scannedFileCount": 0, "skippedFileCount": 0 },
        "importWarnings": [], "mediaEffectPresets": [], "transitionPresets": [],
        "triggerBindings": [], "communicationDevices": [], "clearGroups": [crate::clear_groups::default_group()],
        "lastUsedPresentationThemeId": "basic-black::general-text-slide", "ccliTemplate": crate::ccli_template::default_slide(),
        "libraries": [{ "id": "default", "title": "Default", "itemIds": [] }], "library": [],
        "playlist": [{ "id": "default", "title": "Default", "itemIds": [], "items": [] }],
        "mediaIndex": { "libraries": [default_audio_playlist(), default_graphics_playlist()], "media": [], "settings": {} },
        "themes": crate::sample_content::themes(folder)?,
        "masks": [new_mask_document("mask", "Mask")],
    });
    let content = json!({
        "props": [], "propFolders": [], "countdownTimers": crate::sample_content::countdown_timers()?,
        "macros": [], "macroCollections": [], "messages": [], "plans": [], "scheduledEvents": [],
        "stageLayouts": crate::sample_content::stage_layouts()?, "stageScreenAssignments": [],
        "stageMessage": { "text": "", "state": "cleared" },
        "audienceLooks": [{ "id": "default-look", "title": "Default", "screenLooks": [] }],
        "videoInputs": [], "audioInputs": [], "recordingPresets": [], "tickers": [],
        "screenConfig": {}, "groupSettings": settings::default_group_settings(), "groups": [],
        "slideLabels": settings::default_slide_labels(), "keyMappings": {}
    });
    workspace
        .as_object_mut()
        .ok_or("Workspace must be an object.")?
        .append(&mut serde_json::from_value(content).map_err(|error| error.to_string())?);
    let staged = folder.join(format!(".workspace-{}.sqlite3", Uuid::new_v4()));
    let result =
        storage::create(&staged, &workspace).and_then(|()| publish_database(&staged, path));
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}

fn workspace_folder(path: &Path) -> Result<&Path, String> {
    if path.file_name().and_then(|name| name.to_str()) != Some(WORKSPACE_FILE_NAME) {
        return Err(format!(
            "Workspace path must point to {WORKSPACE_FILE_NAME}."
        ));
    }
    path.parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .ok_or_else(|| "Workspace path has no parent folder.".to_string())
}

fn publish_database(staged: &Path, path: &Path) -> Result<(), String> {
    sync_file(staged)?;
    if path.try_exists().map_err(|error| error.to_string())? {
        return Err("Workspace database already exists.".into());
    }
    crate::workspace_sync::replace_file_atomically(staged, path)?;
    sync_parent_directory(path)
}

pub(crate) fn duplicate_workspace(source: &Path, target: &Path, id: Uuid) -> Result<(), String> {
    let source_folder = workspace_folder(source)?;
    let target_folder = workspace_folder(target)?;
    fs::create_dir_all(
        target_folder
            .parent()
            .ok_or("Workspace destination has no parent.")?,
    )
    .map_err(|error| error.to_string())?;
    fs::create_dir(target_folder).map_err(|error| error.to_string())?;
    let staged = target_folder.join(format!(".workspace-{}.sqlite3", Uuid::new_v4()));
    let result = (|| {
        let source_media = workspace_target_path(source_folder, Path::new("Media"))?;
        let target_media = target_folder.join("Media");
        copy_workspace_assets(&source_media, &target_media, target_folder)?;
        storage::duplicate(source, &staged, &id.to_string())?;
        read_workspace_from(&staged, target)?;
        publish_database(&staged, target)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(target_folder);
    }
    result
}

fn copy_workspace_assets(source: &Path, target: &Path, root: &Path) -> Result<(), String> {
    fs::create_dir(target).map_err(|error| error.to_string())?;
    for entry in fs::read_dir(source).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        let destination = target.join(entry.file_name());
        if kind.is_dir() {
            copy_workspace_assets(&entry.path(), &destination, root)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &destination).map_err(|error| error.to_string())?;
            sync_file(&destination)?;
        } else {
            return Err("Workspace media must be regular files or directories.".into());
        }
    }
    sync_directory_chain(target, root)
}

fn default_audio_playlist() -> Value {
    json!({ "id": "default-audio", "title": "Default", "type": "playlist", "mediaType": "audio", "itemFiles": [] })
}

fn default_graphics_playlist() -> Value {
    json!({ "id": "default-graphics", "title": "Default", "type": "playlist", "mediaType": "graphics", "itemFiles": [] })
}

pub fn read_workspace(path: &Path) -> Result<Value, String> {
    Ok(shared_workspace(path)?.to_value())
}

/// The current workspace document without copying it. Hold it only while reading.
pub fn shared_workspace(path: &Path) -> Result<WorkspaceDocument, String> {
    let stamp = DatabaseStamp::read(path)?;
    if let Some(document) = cached_document(path, &stamp) {
        return Ok(document);
    }
    let document = WorkspaceDocument::from_value(read_workspace_from(path, path)?)?;
    remember_document(path, stamp, document.clone());
    Ok(document)
}

/// The presentations of the document kept in memory for `path`, without reading the workspace when there is none.
pub fn cached_presentations(path: &Path) -> Option<crate::workspace_document::Presentations> {
    DOCUMENT_CACHE
        .lock()
        .ok()?
        .as_ref()
        .filter(|(cached, _, _)| cached == path)
        .map(|(_, _, document)| document.presentations().clone())
}

/// The last workspace document read or saved, by database file, so an edit does not read and resolve the whole
/// workspace again. The stamp includes SQLite's file change counter, which every commit raises in rollback
/// journal mode, so a write by anyone else makes the entry stale.
static DOCUMENT_CACHE: Mutex<Option<(PathBuf, DatabaseStamp, WorkspaceDocument)>> =
    Mutex::new(None);

#[derive(Clone, PartialEq)]
struct DatabaseStamp {
    counter: u32,
    length: u64,
    modified: SystemTime,
}

impl DatabaseStamp {
    fn read(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path).map_err(|error| error.to_string())?;
        let mut header = [0; 28];
        file.read_exact(&mut header)
            .map_err(|error| error.to_string())?;
        let metadata = file.metadata().map_err(|error| error.to_string())?;
        Ok(Self {
            counter: u32::from_be_bytes([header[24], header[25], header[26], header[27]]),
            length: metadata.len(),
            modified: metadata.modified().map_err(|error| error.to_string())?,
        })
    }

    /// The stamp after a commit that started at `self`, when no other commit came in between.
    fn after_own_commit(&self, path: &Path) -> Result<Option<Self>, String> {
        let after = Self::read(path)?;
        Ok((after.counter == self.counter.wrapping_add(1)).then_some(after))
    }
}

fn cached_document(path: &Path, stamp: &DatabaseStamp) -> Option<WorkspaceDocument> {
    DOCUMENT_CACHE
        .lock()
        .ok()?
        .as_ref()
        .filter(|(cached, cached_stamp, _)| cached == path && cached_stamp == stamp)
        .map(|(_, _, document)| document.clone())
}

fn remember_document(path: &Path, stamp: DatabaseStamp, document: WorkspaceDocument) {
    if let Ok(mut cache) = DOCUMENT_CACHE.lock() {
        *cache = Some((path.to_path_buf(), stamp, document));
    }
}

/// Moves the cached document from `before` to the commit that followed it, with `update` applied, or forgets it.
fn advance_cached_document(
    path: &Path,
    before: &DatabaseStamp,
    after: Option<DatabaseStamp>,
    update: impl FnOnce(&mut WorkspaceDocument) -> Result<(), String>,
) {
    // Before taking the document lock: the Remote cache takes its own lock first and then the document's.
    crate::remote_controls::release_workspace_cache();
    let Ok(mut cache) = DOCUMENT_CACHE.lock() else {
        return;
    };
    match (cache.take(), after) {
        (Some((cached, stamp, mut document)), Some(after))
            if cached == path && stamp == *before =>
        {
            // A document the update cannot apply to is dropped: the next read loads it from storage.
            if update(&mut document).is_ok() {
                *cache = Some((cached, after, document));
            }
        }
        _ => {}
    }
}

pub(crate) fn export_snapshot(path: &Path) -> Result<(Value, HashMap<String, String>), String> {
    let (document, ids) = storage::export_snapshot(path)?;
    Ok((resolve_workspace(path, document)?, ids))
}

fn read_workspace_from(database: &Path, path: &Path) -> Result<Value, String> {
    resolve_workspace(path, storage::read(database)?)
}

fn resolve_workspace(path: &Path, mut workspace: Value) -> Result<Value, String> {
    let folder = workspace_folder(path)?;
    let root = workspace
        .as_object_mut()
        .ok_or("Workspace metadata must be an object.")?;
    validate_manifest(root)?;
    validate_clear_groups(root.get("clearGroups"))?;
    if let Some(template) = root.get("ccliTemplate") {
        crate::ccli_template::validate(template)?;
    }
    root.insert("workspacePath".into(), json!(path));
    let media_index = root
        .remove("mediaIndex")
        .ok_or("Workspace media index is required.")?;
    let media_index = resolve_media_index_paths(folder, media_index)?;
    let (media_libraries, media) = read_media(folder, &media_index)?;
    root.insert("mediaLibraries".into(), Value::Array(media_libraries));
    root.insert("media".into(), Value::Array(media));
    let playlists = normalize_playlists_value(
        root.get("playlist")
            .ok_or("Workspace playlists are required.")?,
    );
    root.insert("playlist".into(), playlists);
    validate_library_membership(root, &presentations_in(root)?)?;
    for theme in root
        .get_mut("themes")
        .and_then(Value::as_array_mut)
        .ok_or("Workspace themes must be an array.")?
    {
        normalize_propresentation_theme_opacity(theme);
    }
    for (field, label) in [("stageLayouts", "Stage layouts"), ("masks", "masks")] {
        let documents = root
            .get_mut(field)
            .and_then(Value::as_array_mut)
            .ok_or_else(|| format!("Workspace {label} must be an array."))?;
        normalize_imported_canvas_documents(documents)?;
    }
    if root
        .get("macroCollections")
        .is_some_and(|values| !values.is_array())
    {
        return Err("macroCollections must be an array.".into());
    }
    resolve_managed_references(folder, &mut workspace)?;
    let root = workspace
        .as_object_mut()
        .ok_or("Workspace metadata must be an object.")?;
    let screen_config = settings::normalize_workspace_screen_config_value(
        root.get("screenConfig").unwrap_or(&Value::Null),
    );
    crate::output_canvas::validate_screen_config_map(&screen_config)?;
    root.insert("screenConfig".to_string(), screen_config);
    let group_settings = settings::normalize_workspace_group_settings_value(
        root.get("groupSettings").unwrap_or(&Value::Null),
    );
    root.insert("groupSettings".to_string(), group_settings);
    if let Some(labels) = root.get("slideLabels") {
        validate_slide_labels(labels)?;
    }
    let key_mappings = settings::normalize_workspace_key_mappings_value(
        root.get("keyMappings").unwrap_or(&Value::Null),
    );
    root.insert("keyMappings".to_string(), key_mappings);
    crate::native_ticker::validate_collection(
        root.get("tickers")
            .ok_or("Workspace tickers are required.")?,
    )?;
    validate_capture_presets(root.get("recordingPresets"))?;
    crate::video_input::validate_collection(
        root.get("videoInputs")
            .ok_or("Workspace videoInputs are required.")?,
    )?;
    crate::audio_input_config::validate_collection(
        root.get("audioInputs")
            .ok_or("Workspace audioInputs are required.")?,
    )?;
    validate_media_effect_presets(root.get("mediaEffectPresets"))?;
    validate_transition_presets(root.get("transitionPresets"))?;
    validate_layer_transitions(root, &listed(root, "media"))?;
    // Three independent walks over every slide; run them together and report errors in this order.
    let (links, stage_previews, charts) = std::thread::scope(|scope| {
        let stage_previews =
            scope.spawn(|| crate::native_compositor::validate_stage_preview_fields(&workspace));
        let charts = scope.spawn(|| validate_workspace_charts(path, &workspace));
        (
            crate::native_compositor::validate_object_links(&workspace),
            stage_previews
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            charts
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        )
    });
    links?;
    stage_previews?;
    charts?;
    let root = workspace
        .as_object()
        .ok_or("Workspace must be an object.")?;
    crate::macro_collections::validate_orders(root)?;
    validate_audio_marker_dependencies(root, &presentations_in(root)?, &listed(root, "media"))?;
    Ok(workspace)
}

/// Assign a presentation slide to a newly-created group in the supplied
/// workspace snapshot.
///
/// The caller persists the assignment and the group settings in one transaction.
pub fn assign_group_reference(
    workspace: &mut Value,
    item_id: &str,
    slide_id: &str,
    group_id: &str,
) -> Result<bool, String> {
    let mut next_workspace = workspace.clone();
    let changed =
        assign_group_reference_in_place(&mut next_workspace, item_id, slide_id, group_id)?;
    *workspace = next_workspace;
    Ok(changed)
}

fn assign_group_reference_in_place(
    workspace: &mut Value,
    item_id: &str,
    slide_id: &str,
    group_id: &str,
) -> Result<bool, String> {
    let item_id = item_id.trim();
    let slide_id = slide_id.trim();
    let group_id = group_id.trim();
    if item_id.is_empty() {
        return Err("Group assignment item id is required.".to_string());
    }
    if slide_id.is_empty() {
        return Err("Group assignment slide id is required.".to_string());
    }
    if group_id.is_empty() {
        return Err("Group assignment group id is required.".to_string());
    }

    let document = workspace
        .as_object_mut()
        .ok_or_else(|| "Workspace must be an object.".to_string())?;
    let library = document
        .get_mut("library")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| "Workspace library must be an array.".to_string())?;
    let item = library
        .iter_mut()
        .find(|item| item.get("id").and_then(Value::as_str) == Some(item_id))
        .ok_or_else(|| format!("Presentation item '{item_id}' was not found."))?;
    let original_item = item.clone();
    let operation = Map::from_iter([
        ("type".into(), json!("setSlideGroup")),
        ("slideId".into(), json!(slide_id)),
        ("groupId".into(), json!(group_id)),
    ]);
    apply_presentation_slide_group(item, &operation)?;
    Ok(*item != original_item)
}

pub(crate) fn validate_slide_labels(value: &Value) -> Result<(), String> {
    let labels = value
        .as_array()
        .ok_or("Workspace slide labels must be an array.")?;
    let mut ids = HashSet::new();
    for label in labels {
        let label = label.as_object().ok_or("Slide label must be an object.")?;
        validate_mutation_keys(label, &["id", "name", "color"], "slide label")?;
        let id = required_mutation_string(label, "id", "Slide label id is required.")?;
        required_mutation_string(label, "name", "Slide label name is required.")?;
        if !ids.insert(id) {
            return Err("Workspace slide label IDs must be unique.".into());
        }
        validate_group_color(required_mutation_string(
            label,
            "color",
            "Slide label color is required.",
        )?)?;
    }
    Ok(())
}

pub(crate) fn reset_group_references(
    workspace: &mut Value,
    ids: &HashSet<String>,
) -> Result<(), String> {
    let matches = |value: &Value| {
        !value
            .as_str()
            .is_some_and(crate::output_arrangement::is_local_group)
            && group_reference_slug(value).is_some_and(|id| ids.contains(&id))
    };
    let remove_groups = |groups: &mut Value, imported: bool| -> Result<(), String> {
        groups
            .as_array_mut()
            .ok_or("Group entries must be an array.")?
            .retain(|group| !matches(&group["id"]) && !(imported && matches(&group["name"])));
        Ok(())
    };
    remove_groups(&mut workspace["groups"], true)?;
    workspace["triggerBindings"]
        .as_array_mut()
        .ok_or("Trigger bindings must be an array.")?
        .retain(|binding| {
            binding["type"] != "group"
                || !binding["targetId"]
                    .as_str()
                    .is_some_and(|id| ids.contains(id))
        });
    for item in workspace["library"]
        .as_array_mut()
        .ok_or("Workspace library must be an array.")?
    {
        if let Some(groups) = item.get_mut("groups") {
            remove_groups(groups, false)?;
        }
        for slide in item
            .get_mut("slides")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if matches(slide.get("groupId").unwrap_or(&slide["groupName"])) {
                let slide = slide.as_object_mut().ok_or("Slide must be an object.")?;
                for field in [
                    "groupId",
                    "groupName",
                    "groupColor",
                    "sourceGroupId",
                    "sectionId",
                ] {
                    slide.remove(field);
                }
            }
        }
    }
    Ok(())
}

fn group_reference_slug(value: &Value) -> Option<String> {
    let source = match value {
        Value::String(value) => value.clone(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::Null | Value::Array(_) | Value::Object(_) => return None,
    };
    let source = source.trim();
    if source.is_empty() || is_generated_slide_metadata_label(source) {
        return None;
    }
    let mut slug = String::new();
    let mut separator = false;
    for character in source.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            separator = false;
        } else if !separator && !slug.is_empty() {
            slug.push('-');
            separator = true;
        }
    }
    let slug = slug.trim_matches('-');
    (!slug.is_empty()).then(|| slug.to_string())
}

fn validate_clear_groups(value: Option<&Value>) -> Result<(), String> {
    let Some(value) = value else {
        return Ok(());
    };
    let groups = value.as_array().ok_or("Clear groups must be an array.")?;
    let mut ids = HashSet::new();
    for group in groups {
        let id = group
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or("Clear group id is required.")?;
        if !ids.insert(id) {
            return Err("Clear group ids must be unique.".to_string());
        }
        validate_clear_group_icon(group)?;
        group
            .get("title")
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .ok_or("Clear group title is required.")?;
        let layers = group
            .get("layers")
            .and_then(Value::as_array)
            .ok_or("Clear group layers are required.")?;
        for layer in layers {
            if !matches!(
                layer.as_str(),
                Some(
                    "slide"
                        | "background"
                        | "prop"
                        | "audio"
                        | "audio-effects"
                        | "video-input"
                        | "messages"
                        | "stage-messages"
                        | "announcements"
                )
            ) {
                return Err("Unsupported clear group layer.".to_string());
            }
        }
        for key in [
            "hiddenInPreview",
            "isClearAll",
            "stopPresentationTimeline",
            "stopAnnouncementsTimeline",
            "clearPresentationNext",
            "iconTinted",
        ] {
            if group.get(key).is_some_and(|value| !value.is_boolean()) {
                return Err(format!("Clear group {key} must be a boolean."));
            }
        }
    }
    Ok(())
}

fn validate_clear_group_icon(group: &Value) -> Result<(), String> {
    if let Some(tint) = group.get("iconTint") {
        let tint = tint
            .as_str()
            .and_then(|tint| tint.strip_prefix('#'))
            .ok_or("Clear group icon tint must be a hex color.")?;
        if !matches!(tint.len(), 6 | 8) || !tint.chars().all(|value| value.is_ascii_hexdigit()) {
            return Err("Clear group icon tint must be a hex color.".to_string());
        }
    } else if group.get("iconTinted").and_then(Value::as_bool) == Some(true) {
        return Err("Tinted clear group icons require a tint color.".to_string());
    }
    let image_type = match group.get("imageType") {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or("Clear group icon type must be a string.")?,
        ),
    };
    match (image_type, group.get("imageData")) {
        (Some("ImageTypeCustom"), Some(data)) => data
            .as_str()
            .filter(|data| !data.is_empty())
            .map(|_| ())
            .ok_or_else(|| "Custom clear group icon data must be a string.".to_string()),
        (Some("ImageTypeCustom"), None) => {
            Err("Custom clear group icon data is required.".to_string())
        }
        (_, Some(_)) => Err("Clear group icon data requires a custom icon type.".to_string()),
        (Some(name), None) if !propresenter_proto::is_clear_group_image_type(name) => {
            Err("Unsupported clear group icon type.".to_string())
        }
        _ => Ok(()),
    }
}

pub fn save_workspace(path: &Path, patch: &Value) -> Result<WorkspaceDocument, String> {
    save_document(
        path,
        shared_workspace(path)?,
        patch,
        &[],
        None,
        &Value::Null,
    )
}

/// [`save_workspace`] answering with the saved document, whose presentations are shared with the stored one.
pub fn save_workspace_document(path: &Path, patch: &Value) -> Result<WorkspaceDocument, String> {
    save_read_document(path, shared_workspace(path)?, patch)
}

pub(crate) struct SyncWorkspaceAsset {
    pub relative_path: PathBuf,
    pub source_path: PathBuf,
    pub expected_fingerprint: String,
}

/// Saves `patch` over `workspace`, which the caller has just read from `path` under the workspace I/O lock.
pub(crate) fn save_read_workspace(
    path: &Path,
    workspace: Value,
    patch: &Value,
    additional_assets: &[SyncWorkspaceAsset],
) -> Result<Value, String> {
    save_read_workspace_with_routing(
        path,
        workspace,
        patch,
        additional_assets,
        None,
        &Value::Null,
    )
}

pub(crate) fn save_workspace_with_routing(
    path: &Path,
    workspace: WorkspaceDocument,
    patch: &Value,
    token: &str,
) -> Result<WorkspaceDocument, String> {
    save_document(path, workspace, patch, &[], Some(token), &Value::Null)
}

/// A workspace value the caller has just read and changed, sharing the stored records it did not change.
pub(crate) fn read_document(path: &Path, workspace: Value) -> Result<WorkspaceDocument, String> {
    Ok(WorkspaceDocument::from_value(workspace)?.rebased(&shared_workspace(path)?))
}

pub(crate) fn has_routing_commit(path: &Path, token: &str) -> Result<bool, String> {
    storage::has_routing_commit(path, token)
}

pub(crate) fn save_read_workspace_with_routing(
    path: &Path,
    workspace: Value,
    patch: &Value,
    additional_assets: &[SyncWorkspaceAsset],
    routing_token: Option<&str>,
    identities: &Value,
) -> Result<Value, String> {
    let workspace = WorkspaceDocument::from_value(workspace)?.rebased(&shared_workspace(path)?);
    Ok(save_document(
        path,
        workspace,
        patch,
        additional_assets,
        routing_token,
        identities,
    )?
    .to_value())
}

/// Saves `patch` over `workspace`, a document of the stored workspace that may already carry changes, such as
/// replaced presentations. Unchanged presentations stay shared with the stored document.
/// Saves `patch` over `workspace` with each of `records`, a record key and a record, in place of the record with
/// its id or appended. Only the put records are compared and written.
pub(crate) fn save_with_records(
    path: &Path,
    mut workspace: WorkspaceDocument,
    records: Vec<(&str, Value)>,
    patch: &Value,
) -> Result<WorkspaceDocument, String> {
    put_records(&mut workspace, records);
    save_read_document(path, workspace, patch)
}

/// Puts each record in place of the record with its id or appends it.
pub(crate) fn put_records(workspace: &mut WorkspaceDocument, records: Vec<(&str, Value)>) {
    for (key, record) in records {
        let list = workspace.collection_mut(key);
        match list.iter().position(|entry| entry["id"] == record["id"]) {
            Some(index) => list[index] = Arc::new(record),
            None => list.push(Arc::new(record)),
        }
    }
}

/// The media and media libraries of the stored workspace as one small value, for edits that read only those.
pub(crate) fn read_media_value(path: &Path) -> Result<Value, String> {
    Ok(media_value(&shared_workspace(path)?))
}

/// The media and media libraries of a workspace, which media edits answer with.
pub(crate) fn media_value(workspace: &WorkspaceDocument) -> Value {
    json!({ "media": workspace["media"], "mediaLibraries": workspace["mediaLibraries"] })
}

pub(crate) fn save_read_document(
    path: &Path,
    workspace: WorkspaceDocument,
    patch: &Value,
) -> Result<WorkspaceDocument, String> {
    save_document(path, workspace, patch, &[], None, &Value::Null)
}

fn save_document(
    path: &Path,
    mut workspace: WorkspaceDocument,
    patch: &Value,
    additional_assets: &[SyncWorkspaceAsset],
    routing_token: Option<&str>,
    identities: &Value,
) -> Result<WorkspaceDocument, String> {
    // The stored workspace, which the caller has just read: kept in memory, so it needs no copy.
    let previous = shared_workspace(path)?;
    let patch = patch
        .as_object()
        .ok_or_else(|| "Workspace content must be an object.".to_string())?;
    for (key, value) in patch {
        if crate::workspace_document::is_record_key(key) {
            let items = value
                .as_array()
                .ok_or_else(|| format!("Workspace {key} must be an array."))?;
            workspace.set_list(key, items, &previous);
        } else {
            workspace.set_key(key, value.clone())?;
        }
    }
    let presentations = workspace.presentations().clone();
    let items: Vec<&Value> = presentations.iter().map(|item| &**item).collect();
    let themes = workspace.collection("themes").clone();
    let media_records = workspace.collection("media").clone();
    let media: Vec<&Value> = media_records.iter().map(|item| &**item).collect();
    let document = workspace.fields();
    if let Some(recent) = patch
        .get("recentPresentationThemeIds")
        .filter(|recent| previous.get("recentPresentationThemeIds") != Some(*recent))
    {
        let entries = recent.as_array().ok_or("Recent themes must be an array.")?;
        let mut folders = HashSet::new();
        if entries.len() > content_themes::RECENT_LIMIT
            || entries.iter().any(|entry| {
                let Some(id) = entry.as_str() else {
                    return true;
                };
                let Some((theme, _)) = id.split_once("::") else {
                    return true;
                };
                !folders.insert(theme) || content_themes::layout_in(&*themes, id).is_none()
            })
        {
            return Err("Recent themes must reference distinct available theme folders.".into());
        }
    }
    if let Some(template) = patch.get("ccliTemplate") {
        crate::ccli_template::validate(template)?;
    }
    validate_clear_groups(document.get("clearGroups"))?;
    crate::native_ticker::validate_collection(
        document
            .get("tickers")
            .ok_or("Workspace tickers are required.")?,
    )?;
    validate_capture_presets(document.get("recordingPresets"))?;
    crate::audience_looks::validate_transitions(document.get("audienceLooks"))?;
    crate::video_input::validate_collection(
        document
            .get("videoInputs")
            .ok_or("Workspace videoInputs are required.")?,
    )?;
    crate::audio_input_config::validate_collection(
        document
            .get("audioInputs")
            .ok_or("Workspace audioInputs are required.")?,
    )?;
    validate_media_effect_presets(document.get("mediaEffectPresets"))?;
    validate_transition_presets(document.get("transitionPresets"))?;
    validate_slide_transitions(document, &items)?;
    validate_layer_transitions(document, &media)?;
    crate::native_transitions::validate_recents(document.get("recentTransitionEffectIds"))?;
    validate_changed_macro_images(&previous, document)?;
    validate_changed_clear_group_icons(&previous, document)?;
    crate::communication::validate_changed(
        previous.get("communicationDevices"),
        document.get("communicationDevices"),
    )?;
    crate::trigger_bindings::validate_changed(&previous, document, &items)?;
    validate_audio_marker_dependencies(document, &items, &media)?;
    drop((items, media));
    let screen_config = settings::normalize_workspace_screen_config_value(
        document.get("screenConfig").unwrap_or(&Value::Null),
    );
    crate::output_canvas::validate_screen_config_map(&screen_config)?;
    let group_settings = settings::normalize_workspace_group_settings_value(
        document.get("groupSettings").unwrap_or(&Value::Null),
    );
    if let Some(labels) = document.get("slideLabels") {
        validate_slide_labels(labels)?;
    }
    let key_mappings = settings::normalize_workspace_key_mappings_value(
        document.get("keyMappings").unwrap_or(&Value::Null),
    );
    let playlists = normalize_playlists_value(document.get("playlist").unwrap_or(&Value::Null));
    let document = workspace.fields_mut();
    document.insert("screenConfig".to_string(), screen_config);
    document.insert("groupSettings".to_string(), group_settings);
    document.insert("keyMappings".to_string(), key_mappings);
    document.insert("playlist".to_string(), playlists);
    document.insert("workspacePath".to_string(), json!(path));
    document.insert("updatedAt".to_string(), json!(Utc::now().to_rfc3339()));
    if !Arc::ptr_eq(&presentations, previous.presentations()) || patch.contains_key("themes") {
        content_themes::refresh_document(&previous, &mut workspace)?;
    }
    if let Some(choice) = patch.get("lastUsedPresentationThemeId") {
        let document = workspace.fields_mut();
        document.insert("lastUsedPresentationThemeId".into(), choice.clone());
        if let Some(id) = choice.as_str() {
            if content_themes::layout_in(&*themes, id).is_some() {
                content_themes::remember_recent(document, id);
            }
        }
    }
    write_workspace_files_with_assets(
        path,
        workspace,
        additional_assets,
        &previous,
        routing_token,
        identities,
    )
}

/// Set or clear one stage-screen assignment in a workspace snapshot.
///
/// Stage assignments are stored in the stage document, independently from
/// the screen hardware/look configuration in the workspace settings document.
/// The helper operates on a cloned snapshot so malformed requests never leave
/// a partially-mutated workspace value behind.
pub fn mutate_stage_screen_assignment(
    workspace: &mut Value,
    screen_id: &str,
    layout_id: Option<&str>,
) -> Result<bool, String> {
    let mut next_workspace = workspace.clone();
    let changed =
        mutate_stage_screen_assignment_in_place(&mut next_workspace, screen_id, layout_id)?;
    *workspace = next_workspace;
    Ok(changed)
}

fn mutate_stage_screen_assignment_in_place(
    workspace: &mut Value,
    screen_id: &str,
    layout_id: Option<&str>,
) -> Result<bool, String> {
    let screen_id = screen_id.trim();
    if screen_id.is_empty() {
        return Err("Stage screen assignment screen id is required.".to_string());
    }
    let layout_id = layout_id.map(str::trim);
    if layout_id.is_some_and(str::is_empty) {
        return Err("Stage screen assignment layout id must not be empty.".to_string());
    }

    let document = workspace
        .as_object_mut()
        .ok_or_else(|| "Workspace must be an object.".to_string())?;
    let assignments = document
        .get("stageScreenAssignments")
        .and_then(Value::as_array)
        .ok_or_else(|| "Workspace stage screen assignments must be an array.".to_string())?;
    let matching = assignments
        .iter()
        .filter(|assignment| {
            assignment
                .get("screenId")
                .and_then(Value::as_str)
                .map(str::trim)
                == Some(screen_id)
        })
        .collect::<Vec<_>>();
    if layout_id.is_none() && matching.is_empty() {
        return Ok(false);
    }
    if layout_id.is_some_and(|layout_id| {
        matching.len() == 1
            && matching[0].get("layoutId").and_then(Value::as_str) == Some(layout_id)
    }) {
        return Ok(false);
    }
    let mut next_assignments =
        Vec::with_capacity(assignments.len() + usize::from(layout_id.is_some()));
    let mut changed = false;
    for assignment in assignments {
        let assignment_screen_id = assignment
            .get("screenId")
            .and_then(Value::as_str)
            .map(str::trim);
        if assignment_screen_id == Some(screen_id) {
            changed = true;
            continue;
        }
        next_assignments.push(assignment.clone());
    }
    if let Some(layout_id) = layout_id {
        next_assignments.push(json!({ "screenId": screen_id, "layoutId": layout_id }));
        changed = true;
    }
    if changed {
        document.insert(
            "stageScreenAssignments".to_string(),
            Value::Array(next_assignments),
        );
    }
    Ok(changed)
}

pub fn remove_audience_look_screen(workspace: &mut Value, screen_id: &str) -> Result<bool, String> {
    if screen_id.trim().is_empty() {
        return Err("Audience Look screen id is required.".to_string());
    }
    let mut looks = workspace
        .get("audienceLooks")
        .and_then(Value::as_array)
        .cloned()
        .ok_or("Workspace audience looks must be an array.")?;
    let mut changed = false;
    for look in &mut looks {
        let screens = look
            .get_mut("screenLooks")
            .and_then(Value::as_array_mut)
            .ok_or("Audience Look screens must be an array.")?;
        for screen in screens.iter() {
            screen
                .get("screenId")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .ok_or("Audience Look screen id is required.")?;
        }
        let previous = screens.len();
        screens.retain(|screen| screen["screenId"] != screen_id);
        changed |= screens.len() != previous;
    }
    if changed {
        workspace["audienceLooks"] = Value::Array(looks);
    }
    Ok(changed)
}

pub struct MediaLibraryMutationResult {
    /// Planned: the keys to save. Saved: those keys as stored.
    pub workspace: Value,
    pub changed: bool,
    pub selected_library_id: Option<String>,
}

pub struct PropsMutationResult {
    /// Planned: the keys to save. Saved: those keys as stored.
    pub workspace: Value,
    pub changed: bool,
    pub created_prop_id: Option<String>,
    pub created_folder: Option<String>,
    pub deleted_prop_id: Option<String>,
}

pub struct MaskMutationResult {
    pub workspace: WorkspaceDocument,
    pub changed: bool,
    pub created_mask_id: Option<String>,
    pub created_layer_id: Option<String>,
}

pub struct CountdownTimerMutationResult {
    pub workspace: WorkspaceDocument,
    pub changed: bool,
    pub created_timer_id: Option<String>,
    pub deleted_timer_id: Option<String>,
    pub removed_timer_ids: Vec<String>,
}

pub struct PresentationLibraryMutationResult {
    pub workspace: WorkspaceDocument,
    pub changed: bool,
    pub created_library_id: Option<String>,
    pub created_item_id: Option<String>,
    pub created_playlist_id: Option<String>,
    pub created_slide_id: Option<String>,
    pub selected_slide_id: Option<String>,
    pub created_arrangement_id: Option<String>,
    pub copied_arrangement_id: Option<String>,
    pub deleted_library_ids: Vec<String>,
    pub deleted_item_ids: Vec<String>,
    pub copied_item_ids: Vec<String>,
    pub moved_item_ids: Vec<String>,
}

/// One saved presentation: its position in the library, its document and the metadata keys saved with it.
pub struct PresentationRecord {
    pub index: usize,
    pub item: Value,
    pub keys: Map<String, Value>,
}

/// The answer of a mutation of one presentation: the saved presentation, or the whole saved workspace when the
/// change reached beyond it, or neither when nothing changed.
#[derive(Default)]
pub struct PresentationItemMutation {
    pub record: Option<PresentationRecord>,
    pub workspace: Option<WorkspaceDocument>,
    pub created_slide_id: Option<String>,
    pub selected_slide_id: Option<String>,
    pub created_arrangement_id: Option<String>,
    pub copied_arrangement_id: Option<String>,
}

impl PresentationItemMutation {
    pub fn changed(&self) -> bool {
        self.record.is_some() || self.workspace.is_some()
    }
}

const ARRANGEMENT_OPERATIONS: [&str; 10] = [
    "createArrangement",
    "duplicateArrangement",
    "renameArrangement",
    "moveArrangement",
    "setSelectedArrangement",
    "deleteArrangement",
    "addArrangementSection",
    "insertArrangementSection",
    "removeArrangementSection",
    "moveArrangementSection",
];

/// Library mutations of one presentation, which can answer with only that presentation.
pub fn answers_with_record(operation: &str) -> bool {
    operation == "mutateItem" || ARRANGEMENT_OPERATIONS.contains(&operation)
}

fn item_mutation_result(
    path: &Path,
    result: PresentationItemMutation,
) -> Result<PresentationLibraryMutationResult, String> {
    let changed = result.changed();
    let workspace = match result.workspace {
        Some(workspace) => workspace,
        None => shared_workspace(path)?,
    };
    let mut answer = unchanged_presentation_library_result(workspace);
    answer.changed = changed;
    answer.created_slide_id = result.created_slide_id;
    answer.selected_slide_id = result.selected_slide_id;
    answer.created_arrangement_id = result.created_arrangement_id;
    answer.copied_arrangement_id = result.copied_arrangement_id;
    Ok(answer)
}

pub struct StageContentMutationResult {
    pub workspace: WorkspaceDocument,
    pub changed: bool,
    pub created_layout_id: Option<String>,
}

/// Apply one semantic stage-layout or stage-message mutation.
///
/// The caller owns the workspace revision lock. This function validates the
/// complete affected document before handing one patch to the staged workspace
/// transaction, so unrelated stage assignments cannot be replaced by a stale
/// renderer snapshot.
pub fn mutate_stage_content(
    path: &Path,
    mutation: &Value,
) -> Result<StageContentMutationResult, String> {
    let mutation = mutation
        .as_object()
        .ok_or_else(|| "Stage content mutation must be an object.".to_string())?;
    let operation = mutation
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "Stage content mutation type is required.".to_string())?;
    validate_stage_content_mutation_keys(mutation, operation)?;

    let workspace = shared_workspace(path)?;
    let document = workspace.fields();
    let mut layouts = value_array(document, "stageLayouts")?;
    let mut message = document
        .get("stageMessage")
        .cloned()
        .ok_or_else(|| "Workspace stage message is required.".to_string())?;
    validate_stage_message(&message)?;
    let original_layouts = layouts.clone();
    let original_message = message.clone();
    let mut assignments = value_array(document, "stageScreenAssignments")?;
    let original_assignments = assignments.clone();
    let mut created_layout_id = None;

    match operation {
        "createLayout" => {
            let title =
                required_mutation_string(mutation, "title", "Stage layout title is required.")?
                    .trim();
            if title.is_empty() {
                return Err("Stage layout title must not be empty.".to_string());
            }
            let id = unique_collection_id("stage-layout", title, &layouts);
            let slide_id = format!("{id}-slide");
            let mut slide = mutation.get("slide").cloned().unwrap_or_else(|| {
                json!({
                    "id": slide_id,
                    "name": title,
                    "width": 1920,
                    "height": 1080,
                    "background": "#000000",
                    "layers": []
                })
            });
            let slide_object = slide
                .as_object_mut()
                .ok_or_else(|| "Stage layout slide must be an object.".to_string())?;
            slide_object.insert("id".to_string(), json!(slide_id));
            let layout = json!({
                "id": id,
                "title": title,
                "slide": slide
            });
            validate_stage_layout(&layout)?;
            let index = match optional_mutation_string(
                mutation,
                "afterLayoutId",
                "Stage layout anchor must be a string",
            )? {
                Some(after) => {
                    layouts
                        .iter()
                        .position(|layout| layout["id"] == after.as_str())
                        .ok_or("Stage layout was not found.")?
                        + 1
                }
                None => layouts.len(),
            };
            layouts.insert(index, layout);
            created_layout_id = Some(id);
        }
        "replaceLayout" => {
            let layout_id =
                required_mutation_string(mutation, "layoutId", "Stage layout id is required.")?;
            let mut layout = mutation
                .get("layout")
                .cloned()
                .ok_or_else(|| "Stage layout snapshot is required.".to_string())?;
            let layout_object = layout
                .as_object_mut()
                .ok_or_else(|| "Stage layout must be an object.".to_string())?;
            if layout_object.get("id").and_then(Value::as_str) != Some(layout_id) {
                return Err("Stage layout snapshot id does not match the target id.".to_string());
            }
            let title = layout_object
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "Stage layout title is required.".to_string())?;
            layout_object.insert("title".to_string(), json!(title));
            validate_stage_layout(&layout)?;
            let index = layouts
                .iter()
                .position(|item| item.get("id").and_then(Value::as_str) == Some(layout_id))
                .ok_or_else(|| "Stage layout was not found.".to_string())?;
            let current_slide_id = layouts[index]
                .get("slide")
                .and_then(|slide| slide.get("id"))
                .and_then(Value::as_str);
            let next_slide_id = layout
                .get("slide")
                .and_then(|slide| slide.get("id"))
                .and_then(Value::as_str)
                .expect("validated stage layout must have a slide id");
            if current_slide_id.is_some_and(|current| current != next_slide_id) {
                return Err("Stage layout replacement cannot change the slide id.".to_string());
            }
            layouts[index] = layout;
        }
        "deleteLayout" => {
            let layout_id =
                required_mutation_string(mutation, "layoutId", "Stage layout id is required.")?;
            let index = layouts
                .iter()
                .position(|item| item["id"] == layout_id)
                .ok_or_else(|| "Stage layout was not found.".to_string())?;
            layouts.remove(index);
            // A later layout can receive the same id, so no screen may keep pointing at it.
            assignments.retain(|assignment| assignment["layoutId"] != layout_id);
        }
        "setMessageText" => {
            let text = mutation
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "Stage message text must be a string.".to_string())?;
            message
                .as_object_mut()
                .expect("validated stage message must be an object")
                .insert("text".to_string(), json!(text));
        }
        "setMessageState" => {
            let state = mutation
                .get("state")
                .and_then(Value::as_str)
                .filter(|value| matches!(*value, "visible" | "hidden" | "cleared"))
                .ok_or_else(|| "Stage message state is unsupported.".to_string())?;
            message
                .as_object_mut()
                .expect("validated stage message must be an object")
                .insert("state".to_string(), json!(state));
        }
        "clearMessage" => {
            message = json!({ "text": "", "state": "cleared" });
        }
        _ => return Err("Unsupported stage content mutation type.".to_string()),
    }

    validate_stage_message(&message)?;
    let changed = layouts != original_layouts || message != original_message;
    let workspace = if changed {
        let mut patch = json!({ "stageLayouts": layouts, "stageMessage": message });
        if assignments != original_assignments {
            patch["stageScreenAssignments"] = json!(assignments);
        }
        save_read_document(path, workspace, &patch)?
    } else {
        workspace
    };
    Ok(StageContentMutationResult {
        workspace,
        changed,
        created_layout_id,
    })
}

fn validate_stage_content_mutation_keys(
    mutation: &Map<String, Value>,
    operation: &str,
) -> Result<(), String> {
    let allowed = match operation {
        "createLayout" => &["type", "title", "slide", "afterLayoutId"][..],
        "replaceLayout" => &["type", "layoutId", "layout"][..],
        "deleteLayout" => &["type", "layoutId"][..],
        "setMessageText" => &["type", "text"][..],
        "setMessageState" => &["type", "state"][..],
        "clearMessage" => &["type"][..],
        _ => return Err("Unsupported stage content mutation type.".to_string()),
    };
    validate_mutation_keys(mutation, allowed, "stage content mutation")
}

fn validate_stage_layout(layout: &Value) -> Result<(), String> {
    let layout = layout
        .as_object()
        .ok_or_else(|| "Stage layout must be an object.".to_string())?;
    layout
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Stage layout id is required.".to_string())?;
    layout
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Stage layout title is required.".to_string())?;
    let slide = layout
        .get("slide")
        .and_then(Value::as_object)
        .ok_or_else(|| "Stage layout slide is required.".to_string())?;
    slide
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Stage layout slide id is required.".to_string())?;
    for key in ["width", "height"] {
        slide
            .get(key)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && *value > 0.0)
            .ok_or_else(|| format!("Stage layout slide {key} must be a positive number."))?;
    }
    if slide.get("layers").and_then(Value::as_array).is_none() {
        return Err("Stage layout slide layers must be an array.".to_string());
    }
    Ok(())
}

fn validate_stage_message(message: &Value) -> Result<(), String> {
    let message = message
        .as_object()
        .ok_or_else(|| "Stage message must be an object.".to_string())?;
    if message.get("text").and_then(Value::as_str).is_none() {
        return Err("Stage message text must be a string.".to_string());
    }
    if !message
        .get("state")
        .and_then(Value::as_str)
        .is_some_and(|value| matches!(value, "visible" | "hidden" | "cleared"))
    {
        return Err("Stage message state is unsupported.".to_string());
    }
    Ok(())
}

/// Apply one semantic mask-document mutation against the accepted workspace.
///
/// The renderer owns interactive editing, while Rust owns stable document
/// identity and the persisted collection. Updating a mask replaces only its
/// authored title, size, and slide so imported metadata remains intact.
pub fn mutate_masks(path: &Path, mutation: &Value) -> Result<MaskMutationResult, String> {
    let workspace = shared_workspace(path)?;
    let document = workspace.fields();
    let mut masks = value_array(document, "masks")?;
    let original_masks = masks.clone();
    let ids = apply_mask_mutation(&mut masks, mutation)?;
    let changed = masks != original_masks;
    let workspace = if changed {
        let mut patch = json!({ "masks": masks });
        if mutation["type"] == "delete" {
            let removed = &mutation["maskId"];
            let mut looks = value_array(document, "audienceLooks")?;
            for look in &mut looks {
                if let Some(screens) = look["screenLooks"].as_array_mut() {
                    for screen in screens
                        .iter_mut()
                        .filter(|screen| &screen["maskId"] == removed)
                    {
                        screen["maskId"] = json!("");
                    }
                }
            }
            patch["audienceLooks"] = json!(looks);
            let mut screens = workspace["screenConfig"].clone();
            if let Some(screens) = screens.as_object_mut() {
                for screen in screens
                    .values_mut()
                    .filter(|screen| &screen["lookThemes"]["maskId"] == removed)
                {
                    screen["lookThemes"]["maskId"] = json!("");
                }
            }
            patch["screenConfig"] = screens;
        }
        save_read_document(path, workspace, &patch)?
    } else {
        workspace
    };
    Ok(MaskMutationResult {
        workspace,
        changed,
        created_mask_id: ids.mask,
        created_layer_id: ids.layer,
    })
}

pub fn preview_mask_collection(
    masks: &mut Vec<Value>,
    mutation: &Value,
) -> Result<Option<String>, String> {
    apply_mask_mutation(masks, mutation).map(|ids| ids.mask)
}

#[derive(Default)]
struct CreatedMaskIds {
    mask: Option<String>,
    layer: Option<String>,
}

fn apply_mask_mutation(masks: &mut Vec<Value>, mutation: &Value) -> Result<CreatedMaskIds, String> {
    let mutation = mutation
        .as_object()
        .ok_or_else(|| "Mask mutation must be an object.".to_string())?;
    let operation = mutation
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "Mask mutation type is required.".to_string())?;
    validate_mask_mutation_keys(mutation, operation)?;

    let mut ids = CreatedMaskIds::default();
    let find_mask = |masks: &[Value], id: &str| {
        masks
            .iter()
            .position(|mask| mask["id"] == id)
            .ok_or("Mask was not found.")
    };

    match operation {
        "create" => {
            let title =
                required_mutation_string(mutation, "baseTitle", "Mask base title is required.")?
                    .trim();
            if title.is_empty() {
                return Err("Mask base title must not be empty.".to_string());
            }
            let id = unique_collection_id("mask", title, masks);
            masks.push(new_mask_document(&id, title));
            ids.mask = Some(id);
        }
        "reorder" => {
            let id = required_mutation_string(mutation, "maskId", "Mask id is required.")?;
            let target =
                required_mutation_string(mutation, "targetMaskId", "Target mask id is required.")?;
            let before = mutation
                .get("before")
                .and_then(Value::as_bool)
                .ok_or("Mask drop position is required.")?;
            let from = find_mask(masks, id)?;
            let target = find_mask(masks, target)?;
            if from != target {
                let gap = target + usize::from(!before);
                let moved = masks.remove(from);
                masks.insert(gap - usize::from(from < gap), moved);
            }
        }
        "duplicate" | "paste" => {
            let id = required_mutation_string(mutation, "maskId", "Mask id is required.")?;
            let index = find_mask(masks, id)?;
            let source = if operation == "duplicate" {
                &masks[index]
            } else {
                mutation.get("mask").ok_or("Copied mask is required.")?
            };
            let title = source["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty())
                .ok_or("Mask title is required.")?;
            let title = unique_copy_title(title, masks);
            let id = format!("mask-{}", Uuid::new_v4());
            let mut copy = new_mask_document(&id, &title);
            validate_mask_size(&source["size"])?;
            copy["size"] = source["size"].clone();
            let mut slide = source["slide"]
                .as_object()
                .cloned()
                .ok_or("Copied mask slide is required.")?;
            // Older imported empty masks omit the layer list.
            slide.entry("layers").or_insert_with(|| json!([]));
            slide.insert("id".into(), copy["slide"]["id"].clone());
            slide.insert("name".into(), json!(title));
            copy["slide"] = Value::Object(slide);
            validate_mask_slide(&copy["slide"])?;
            masks.insert(index + 1, copy);
            ids.mask = Some(id);
        }
        "delete" => {
            let id = required_mutation_string(mutation, "maskId", "Mask id is required.")?;
            masks.remove(find_mask(masks, id)?);
        }
        "updateDocument" => {
            let mask_id = required_mutation_string(mutation, "maskId", "Mask id is required.")?;
            if !mutation.contains_key("title")
                && !mutation.contains_key("size")
                && !mutation.contains_key("slide")
            {
                return Err("Mask document update requires a field patch.".to_string());
            }
            let index = masks
                .iter()
                .position(|mask| mask.get("id").and_then(Value::as_str) == Some(mask_id))
                .ok_or_else(|| "Mask was not found.".to_string())?;
            let mask = masks[index]
                .as_object_mut()
                .ok_or_else(|| "Mask must be an object.".to_string())?;
            if let Some(title) = mutation.get("title") {
                let title = title
                    .as_str()
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .ok_or("Mask title must not be empty.")?;
                mask.insert("title".to_string(), json!(title));
            }
            if let Some(size) = mutation.get("size") {
                validate_mask_size(size)?;
                mask.insert("size".to_string(), size.clone());
            }
            if let Some(slide) = mutation.get("slide") {
                validate_mask_slide(slide)?;
                let replacement_slide_id = slide
                    .get("id")
                    .and_then(Value::as_str)
                    .expect("validated mask slide must have an id");
                let current_slide_id = mask
                    .get("slide")
                    .and_then(|value| value.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Persisted mask slide id is required.".to_string())?;
                if current_slide_id != replacement_slide_id {
                    return Err("Mask document update cannot change the slide id.".to_string());
                }
                mask.insert("slide".to_string(), slide.clone());
            }
        }
        "addLayer" => {
            let mask_id = required_mutation_string(mutation, "maskId", "Mask id is required.")?;
            let mut layer = mutation
                .get("layer")
                .and_then(Value::as_object)
                .cloned()
                .ok_or_else(|| "Mask layer snapshot must be an object.".to_string())?;
            if layer.contains_key("id") {
                return Err("Mask layer identity is allocated natively.".to_string());
            }
            let layer_type = layer
                .get("type")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "Mask layer type is required.".to_string())?;
            let index = masks
                .iter()
                .position(|mask| mask.get("id").and_then(Value::as_str) == Some(mask_id))
                .ok_or_else(|| "Mask was not found.".to_string())?;
            let slide = masks[index]
                .get_mut("slide")
                .and_then(Value::as_object_mut)
                .ok_or_else(|| "Persisted mask slide is required.".to_string())?;
            slide
                .entry("layers".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            let layers = slide
                .get_mut("layers")
                .and_then(Value::as_array_mut)
                .ok_or_else(|| "Persisted mask layers must be an array.".to_string())?;
            let layer_kind = if layer_type.eq_ignore_ascii_case("text") {
                "text"
            } else if layer.get("mediaFillEnabled").and_then(Value::as_bool) == Some(true) {
                "media"
            } else {
                "shape"
            };
            let base_id = format!("mask-{layer_kind}");
            let id = unique_id(
                &base_id,
                layers
                    .iter()
                    .filter_map(|value| value.get("id").and_then(Value::as_str)),
            );
            layer.insert("id".to_string(), json!(id));
            layers.push(Value::Object(layer));
            validate_mask_slide(&Value::Object(slide.clone()))?;
            ids.layer = Some(id);
        }
        _ => return Err("Unsupported mask mutation type.".to_string()),
    }

    Ok(ids)
}

fn new_mask_document(id: &str, title: &str) -> Value {
    json!({
        "id": id,
        "title": title,
        "schemaVersion": 1,
        "sourceType": "presenter-orbit",
        "sourcePath": "",
        "editable": true,
        "size": { "width": 1920, "height": 1080 },
        "slide": {
            "id": format!("{id}-slide"),
            "name": title,
            "width": 1920,
            "height": 1080,
            "background": "transparent",
            "backgroundEnabled": false,
            "text": "",
            "layers": []
        }
    })
}

fn validate_mask_mutation_keys(
    mutation: &Map<String, Value>,
    operation: &str,
) -> Result<(), String> {
    let allowed = match operation {
        "create" => &["type", "baseTitle"][..],
        "reorder" => &["type", "maskId", "targetMaskId", "before"][..],
        "duplicate" | "delete" => &["type", "maskId"][..],
        "paste" => &["type", "maskId", "mask"][..],
        "updateDocument" => &["type", "maskId", "title", "size", "slide"][..],
        "addLayer" => &["type", "maskId", "layer"][..],
        _ => return Err("Unsupported mask mutation type.".to_string()),
    };
    validate_mutation_keys(mutation, allowed, "mask mutation")
}

fn validate_mask_slide(slide: &Value) -> Result<(), String> {
    let slide = slide
        .as_object()
        .ok_or_else(|| "Mask slide snapshot must be an object.".to_string())?;
    slide
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Mask slide snapshot id is required.".to_string())?;
    let layers = slide
        .get("layers")
        .and_then(Value::as_array)
        .ok_or_else(|| "Mask slide layers must be an array.".to_string())?;
    let mut ids = HashSet::new();
    for layer in layers {
        let id = layer
            .as_object()
            .and_then(|value| value.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "Mask layer id is required.".to_string())?;
        if !ids.insert(id) {
            return Err(format!("Duplicate mask layer id '{id}'."));
        }
    }
    Ok(())
}

fn validate_mask_size(size: &Value) -> Result<(), String> {
    let size = size
        .as_object()
        .ok_or_else(|| "Mask size must be an object.".to_string())?;
    for key in ["width", "height"] {
        size.get(key)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && *value > 0.0)
            .ok_or_else(|| format!("Mask {key} must be a positive number."))?;
    }
    Ok(())
}

pub fn mutate_props(path: &Path, mutation: &Value) -> Result<PropsMutationResult, String> {
    let workspace = shared_workspace(path)?;
    let mut result = plan_props_mutation(&workspace, mutation)?;
    let saved = if result.changed {
        save_read_document(path, workspace, &result.workspace)?
    } else {
        workspace
    };
    result.workspace = json!({ "props": saved["props"], "propFolders": saved["propFolders"] });
    Ok(result)
}

/// Validates and prepares prop edits without storage, so the UI can display the exact pending result.
pub fn plan_props_mutation(
    workspace: &impl crate::WorkspaceRead,
    mutation: &Value,
) -> Result<PropsMutationResult, String> {
    let mutation = mutation
        .as_object()
        .ok_or_else(|| "Props mutation must be an object.".to_string())?;
    let operation = mutation
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "Props mutation type is required.".to_string())?;
    validate_props_mutation_keys(mutation, operation)?;
    let mut props = workspace_array(workspace, "props")?;
    let original_props = props.clone();
    let mut prop_folders = workspace_array(workspace, "propFolders")?
        .into_iter()
        .map(|folder| {
            folder
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| "Prop folder must be a string.".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let original_prop_folders = prop_folders.clone();
    let mut created_prop_id = None;
    let mut created_folder = None;
    let mut deleted_prop_id = None;

    match operation {
        "create" => {
            let base_title =
                required_mutation_string(mutation, "baseTitle", "Prop base title is required.")?;
            let folder =
                optional_mutation_string(mutation, "folder", "Prop folder must be a string")?
                    .unwrap_or_default();
            let title = unique_prop_title(base_title, &props, None);
            let id = unique_prop_id(&title, &props);
            let slide_id = unique_prop_slide_id(&id, &props);
            props.push(json!({
                "id": id,
                "title": title,
                "folder": folder,
                "slide": default_prop_slide(&slide_id),
            }));
            created_prop_id = Some(id);
        }
        "addMedia" => {
            created_prop_id = add_prop_media(workspace, mutation, &mut props, &prop_folders)?;
        }
        "createFolder" => {
            let base_title = required_mutation_string(
                mutation,
                "baseTitle",
                "Prop folder base title is required.",
            )?;
            let title = unique_prop_folder_title(base_title, &prop_folders);
            prop_folders.push(title.clone());
            created_folder = Some(title);
        }
        "renameFolder" | "duplicateFolder" | "deleteFolder" => {
            let folder =
                optional_mutation_string(mutation, "folder", "Prop folder must be a string")?
                    .ok_or("Prop folder is required.")?;
            let in_folder = |prop: &Value| {
                prop.get("folder")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    == folder
            };
            if !folder.is_empty() && !prop_folders.contains(&folder) && !props.iter().any(in_folder)
            {
                return Err("Prop folder was not found.".to_string());
            }
            if operation != "duplicateFolder" && folder.is_empty() {
                return Err("The default prop collection cannot be renamed or deleted.".to_string());
            }
            match operation {
                "renameFolder" => {
                    let title = required_mutation_string(
                        mutation,
                        "title",
                        "Prop folder title is required.",
                    )?;
                    let others = prop_folders
                        .iter()
                        .filter(|entry| **entry != folder)
                        .cloned()
                        .collect::<Vec<_>>();
                    if unique_prop_folder_title(title, &others) != title {
                        return Err("A prop folder with this title already exists.".to_string());
                    }
                    match prop_folders.iter().position(|entry| *entry == folder) {
                        Some(index) => prop_folders[index] = title.to_string(),
                        None => prop_folders.push(title.to_string()),
                    }
                    for prop in props.iter_mut().filter(|prop| in_folder(prop)) {
                        prop.as_object_mut()
                            .ok_or("Prop must be an object.")?
                            .insert("folder".to_string(), json!(title));
                    }
                }
                "duplicateFolder" => {
                    let source = if folder.is_empty() {
                        "Default Collection"
                    } else {
                        folder.as_str()
                    };
                    let title = unique_prop_folder_title(&format!("{source} Copy"), &prop_folders);
                    let index = prop_folders
                        .iter()
                        .position(|entry| *entry == folder)
                        .map_or(0, |index| index + 1);
                    prop_folders.insert(index, title.clone());
                    for source in original_props.iter().filter(|prop| in_folder(prop)) {
                        let (prop, _) = clone_prop_snapshot(source, &title, &props)?;
                        props.push(prop);
                    }
                    created_folder = Some(title);
                }
                _ => {
                    // Like ProPresenter, deleting a collection deletes the props in it.
                    prop_folders.retain(|entry| *entry != folder);
                    props.retain(|prop| !in_folder(prop));
                }
            }
        }
        "reorderFolders" => {
            let folders = mutation
                .get("folders")
                .and_then(Value::as_array)
                .ok_or("Prop folder order is required.")?
                .iter()
                .map(|folder| {
                    folder
                        .as_str()
                        .map(str::to_string)
                        .ok_or("Prop folder must be a string.")
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut expected = prop_folders.clone();
            for name in props
                .iter()
                .filter_map(|prop| prop["folder"].as_str())
                .filter(|name| !name.is_empty())
            {
                if !expected.iter().any(|folder| folder == name) {
                    expected.push(name.to_string());
                }
            }
            let mut requested = folders.clone();
            expected.sort();
            requested.sort();
            if expected != requested {
                return Err("Prop folder order must contain every prop folder once.".to_string());
            }
            prop_folders = folders;
        }
        "paste" => {
            let snapshot = mutation
                .get("prop")
                .ok_or_else(|| "Prop snapshot is required.".to_string())?;
            let folder =
                optional_mutation_string(mutation, "folder", "Prop folder must be a string")?
                    .unwrap_or_default();
            let (prop, id) = clone_prop_snapshot(snapshot, &folder, &props)?;
            let index = match optional_mutation_string(
                mutation,
                "afterPropId",
                "Prop anchor must be a string",
            )? {
                Some(after) => {
                    props
                        .iter()
                        .position(|prop| prop["id"] == after.as_str())
                        .ok_or("Prop was not found.")?
                        + 1
                }
                None => props.len(),
            };
            props.insert(index, prop);
            created_prop_id = Some(id);
        }
        "duplicate" => {
            let prop_id = required_mutation_string(mutation, "propId", "Prop id is required.")?;
            let index = props
                .iter()
                .position(|prop| prop.get("id").and_then(Value::as_str) == Some(prop_id))
                .ok_or_else(|| "Prop was not found.".to_string())?;
            let source = props[index].clone();
            let folder =
                optional_mutation_string(mutation, "folder", "Prop folder must be a string")?
                    .or_else(|| {
                        source
                            .get("folder")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
            let (prop, id) = clone_prop_snapshot(&source, &folder, &props)?;
            // In its own collection the copy follows its source; elsewhere it joins the end.
            let same_folder = source["folder"].as_str().unwrap_or_default() == folder;
            props.insert(if same_folder { index + 1 } else { props.len() }, prop);
            created_prop_id = Some(id);
        }
        "move" => {
            let prop_id = required_mutation_string(mutation, "propId", "Prop id is required.")?;
            let folder =
                optional_mutation_string(mutation, "folder", "Prop folder must be a string")?
                    .unwrap_or_default();
            let prop = props
                .iter_mut()
                .find(|prop| prop.get("id").and_then(Value::as_str) == Some(prop_id))
                .ok_or_else(|| "Prop was not found.".to_string())?;
            let object = prop
                .as_object_mut()
                .ok_or_else(|| "Prop must be an object.".to_string())?;
            if object
                .get("folder")
                .and_then(Value::as_str)
                .unwrap_or_default()
                != folder
            {
                object.insert("folder".to_string(), json!(folder));
            }
        }
        "reorder" => {
            let source = required_mutation_string(mutation, "propId", "Prop id is required.")?;
            let target =
                required_mutation_string(mutation, "targetPropId", "Target prop id is required.")?;
            let index = |id: &str| props.iter().position(|prop| prop["id"] == id);
            let from = index(source).ok_or("Prop was not found.")?;
            let to = index(target).ok_or("Target prop was not found.")?;
            if props[from]["folder"].as_str().unwrap_or_default()
                != props[to]["folder"].as_str().unwrap_or_default()
            {
                return Err("Props can only be reordered within the same collection.".into());
            }
            let after = match mutation["placement"].as_str() {
                Some("before") => false,
                Some("after") => true,
                _ => return Err("Prop placement must be before or after.".into()),
            };
            if from != to {
                let gap = to + usize::from(after);
                let prop = props.remove(from);
                props.insert(gap - usize::from(from < gap), prop);
            }
        }
        "updateDocument" => {
            let prop_id = required_mutation_string(mutation, "propId", "Prop id is required.")?;
            let slide = mutation
                .get("slide")
                .cloned()
                .ok_or_else(|| "Prop slide snapshot is required.".to_string())?;
            let slide_object = slide
                .as_object()
                .ok_or_else(|| "Prop slide snapshot must be an object.".to_string())?;
            let replacement_slide_id = slide_object
                .get("id")
                .and_then(Value::as_str)
                .filter(|slide_id| !slide_id.trim().is_empty())
                .ok_or_else(|| "Prop slide snapshot id is required.".to_string())?;
            let index = props
                .iter()
                .position(|prop| prop.get("id").and_then(Value::as_str) == Some(prop_id))
                .ok_or_else(|| "Prop was not found.".to_string())?;
            let current_slide_id = props[index]
                .get("slide")
                .and_then(|slide| slide.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| "Persisted prop slide id is required.".to_string())?;
            if current_slide_id != replacement_slide_id {
                return Err("Prop document update cannot change the slide id.".to_string());
            }
            let prop = props[index]
                .as_object_mut()
                .ok_or_else(|| "Prop must be an object.".to_string())?;
            if let Some(title) = slide_object
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|title| !title.is_empty())
            {
                prop.insert("title".to_string(), json!(title));
            }
            prop.insert("slide".to_string(), slide);
        }
        "setTransition" => {
            let prop_id = required_mutation_string(mutation, "propId", "Prop id is required.")?;
            let transition = mutation
                .get("transition")
                .ok_or("Transition is required; use null to remove it.")?;
            if !transition.is_null() {
                crate::native_transitions::validate(transition)?;
            }
            let object = props
                .iter_mut()
                .find(|prop| prop.get("id").and_then(Value::as_str) == Some(prop_id))
                .and_then(Value::as_object_mut)
                .ok_or_else(|| "Prop was not found.".to_string())?;
            if transition.is_null() {
                object.remove("transition");
            } else {
                object.insert("transition".to_string(), transition.clone());
            }
        }
        "setAutoClear" => {
            let prop_id = required_mutation_string(mutation, "propId", "Prop id is required.")?;
            let seconds = match mutation.get("seconds") {
                Some(Value::Null) => None,
                Some(value) => {
                    let seconds = value
                        .as_f64()
                        .filter(|value| value.is_finite() && *value > 0.0)
                        .ok_or_else(|| {
                            "Prop auto-clear seconds must be positive or null.".to_string()
                        })?;
                    Some(seconds)
                }
                None => return Err("Prop auto-clear seconds are required.".to_string()),
            };
            let prop = props
                .iter_mut()
                .find(|prop| prop.get("id").and_then(Value::as_str) == Some(prop_id))
                .ok_or_else(|| "Prop was not found.".to_string())?;
            let object = prop
                .as_object_mut()
                .ok_or_else(|| "Prop must be an object.".to_string())?;
            let next = seconds.map_or(Value::Null, |value| json!(value));
            let current = object
                .get("autoClearSeconds")
                .cloned()
                .unwrap_or(Value::Null);
            if current != next {
                object.insert("autoClearSeconds".to_string(), next);
            }
        }
        "rename" => {
            let prop_id = required_mutation_string(mutation, "propId", "Prop id is required.")?;
            let requested_title =
                required_mutation_string(mutation, "title", "Prop title is required.")?;
            let title = requested_title.to_string();
            let prop = props
                .iter_mut()
                .find(|prop| prop.get("id").and_then(Value::as_str) == Some(prop_id))
                .ok_or_else(|| "Prop was not found.".to_string())?;
            let object = prop
                .as_object_mut()
                .ok_or_else(|| "Prop must be an object.".to_string())?;
            object.insert("title".to_string(), json!(title));
            if let Some(slide) = object.get_mut("slide").and_then(Value::as_object_mut) {
                slide.insert("name".to_string(), json!(title));
            }
        }
        "delete" => {
            let prop_id = required_mutation_string(mutation, "propId", "Prop id is required.")?;
            let index = props
                .iter()
                .position(|prop| prop.get("id").and_then(Value::as_str) == Some(prop_id))
                .ok_or_else(|| "Prop was not found.".to_string())?;
            props.remove(index);
            deleted_prop_id = Some(prop_id.to_string());
        }
        _ => return Err("Unsupported props mutation type.".to_string()),
    }

    let changed = props != original_props || prop_folders != original_prop_folders;
    let workspace = json!({ "props": props, "propFolders": prop_folders });
    Ok(PropsMutationResult {
        workspace,
        changed,
        created_prop_id,
        created_folder,
        deleted_prop_id,
    })
}

/// Apply one semantic mutation to the persisted countdown definitions.
///
/// The entire definition collection is read, changed in memory, and handed
/// to `save_workspace` only after validation succeeds. `save_workspace`
/// writes all workspace documents through its staged transaction, so an
/// invalid definition or failed commit leaves both the old definitions and
/// the caller's revision unchanged.
pub fn mutate_countdown_timers(
    path: &Path,
    mutation: &Value,
) -> Result<CountdownTimerMutationResult, String> {
    let mutation = mutation
        .as_object()
        .ok_or_else(|| "Countdown timer mutation must be an object.".to_string())?;
    let operation = mutation
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "Countdown timer mutation type is required.".to_string())?;
    validate_countdown_timer_mutation_keys(mutation, operation)?;

    let workspace = shared_workspace(path)?;
    let document = workspace.fields();
    let mut timers = value_array(document, "countdownTimers")?;
    validate_countdown_timer_definitions(&timers)?;
    let original_timers = timers.clone();
    let mut created_timer_id = None;
    let mut deleted_timer_id = None;
    let mut removed_timer_ids = Vec::new();

    match operation {
        "create" => {
            let base_name = required_mutation_string(
                mutation,
                "baseName",
                "Countdown timer base name is required.",
            )?;
            let patch = mutation.get("patch");
            let requested_name = patch
                .and_then(Value::as_object)
                .and_then(|patch| patch.get("name"))
                .map(|value| {
                    value
                        .as_str()
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .ok_or_else(|| {
                            "Countdown timer name must be a non-empty string.".to_string()
                        })
                })
                .transpose()?
                .unwrap_or(base_name)
                .to_string();
            let id = unique_collection_id("timer", &requested_name, &timers);
            // Keep renderer-visible names stable. Only the native id is
            // disambiguated when another timer uses the same name.
            let name = requested_name.clone();
            let mut timer = json!({
                "id": id,
                "name": name,
                "durationSeconds": 300,
                "allowsOverrun": false
            });
            if let Some(patch) = patch {
                apply_countdown_timer_patch(&mut timer, patch)?;
            }
            timer
                .as_object_mut()
                .ok_or_else(|| "Countdown timer must be an object.".to_string())?
                .insert("name".to_string(), json!(name));
            validate_countdown_timer_definition(&timer)?;
            created_timer_id = Some(id);
            timers.push(timer);
        }
        "update" => {
            let timer_id =
                required_mutation_string(mutation, "timerId", "Countdown timer id is required.")?;
            let patch = mutation
                .get("patch")
                .ok_or_else(|| "Countdown timer patch is required.".to_string())?;
            let index = timers
                .iter()
                .position(|timer| timer.get("id").and_then(Value::as_str) == Some(timer_id))
                .ok_or_else(|| "Countdown timer was not found.".to_string())?;
            // A missing type means "countdown"; an explicit equal type is not a type change.
            let effective_type = |timer: &Value| {
                timer
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("countdown")
                    .to_string()
            };
            let previous_type = effective_type(&timers[index]);
            let mut next = timers[index].clone();
            apply_countdown_timer_patch(&mut next, patch)?;
            validate_countdown_timer_definition(&next)?;
            if next != timers[index] && effective_type(&next) != previous_type {
                removed_timer_ids.push(timer_id.to_string());
            }
            timers[index] = next;
        }
        "reorder" => {
            let timer_id =
                required_mutation_string(mutation, "timerId", "Countdown timer id is required.")?;
            let target_timer_id = required_mutation_string(
                mutation,
                "targetTimerId",
                "Countdown timer target id is required.",
            )?;
            let placement = mutation
                .get("placement")
                .and_then(Value::as_str)
                .ok_or_else(|| "Countdown timer placement is required.".to_string())?;
            if !matches!(placement, "before" | "after") {
                return Err("Countdown timer placement must be before or after.".to_string());
            }
            if timer_id == target_timer_id {
                if !timers
                    .iter()
                    .any(|timer| timer.get("id").and_then(Value::as_str) == Some(timer_id))
                {
                    return Err("Countdown timer was not found.".to_string());
                }
                return Ok(unchanged_countdown_timer_result(workspace));
            }
            let source_index = timers
                .iter()
                .position(|timer| timer.get("id").and_then(Value::as_str) == Some(timer_id))
                .ok_or_else(|| "Countdown timer was not found.".to_string())?;
            let target_index = timers
                .iter()
                .position(|timer| timer.get("id").and_then(Value::as_str) == Some(target_timer_id))
                .ok_or_else(|| "Countdown timer target was not found.".to_string())?;
            let moved = timers.remove(source_index);
            let target_index = if source_index < target_index {
                target_index.saturating_sub(1)
            } else {
                target_index
            };
            let insertion_index = if placement == "after" {
                target_index.saturating_add(1)
            } else {
                target_index
            };
            timers.insert(insertion_index.min(timers.len()), moved);
        }
        "delete" => {
            let timer_id =
                required_mutation_string(mutation, "timerId", "Countdown timer id is required.")?;
            let index = timers
                .iter()
                .position(|timer| timer.get("id").and_then(Value::as_str) == Some(timer_id))
                .ok_or_else(|| "Countdown timer was not found.".to_string())?;
            timers.remove(index);
            deleted_timer_id = Some(timer_id.to_string());
            removed_timer_ids.push(timer_id.to_string());
        }
        _ => return Err("Unsupported countdown timer mutation type.".to_string()),
    }

    let changed = timers != original_timers;
    let workspace = if changed {
        save_read_document(path, workspace, &json!({ "countdownTimers": timers }))?
    } else {
        workspace
    };
    Ok(CountdownTimerMutationResult {
        workspace,
        changed,
        created_timer_id,
        deleted_timer_id,
        removed_timer_ids: if changed {
            removed_timer_ids
        } else {
            Vec::new()
        },
    })
}

fn unchanged_countdown_timer_result(workspace: WorkspaceDocument) -> CountdownTimerMutationResult {
    CountdownTimerMutationResult {
        workspace,
        changed: false,
        created_timer_id: None,
        deleted_timer_id: None,
        removed_timer_ids: Vec::new(),
    }
}

fn validate_countdown_timer_mutation_keys(
    mutation: &Map<String, Value>,
    operation: &str,
) -> Result<(), String> {
    let allowed = match operation {
        "create" => &["type", "baseName", "patch"][..],
        "update" => &["type", "timerId", "patch"][..],
        "reorder" => &["type", "timerId", "targetTimerId", "placement"][..],
        "delete" => &["type", "timerId"][..],
        _ => return Err("Unsupported countdown timer mutation type.".to_string()),
    };
    validate_mutation_keys(mutation, allowed, "countdown timer mutation")
}

fn validate_countdown_timer_definitions(timers: &[Value]) -> Result<(), String> {
    let mut ids = HashSet::new();
    for timer in timers {
        validate_countdown_timer_definition(timer)?;
        let id = timer
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "Countdown timer id is required.".to_string())?;
        if !ids.insert(id.to_string()) {
            return Err(format!("Duplicate countdown timer id '{id}'."));
        }
    }
    Ok(())
}

fn validate_countdown_timer_definition(timer: &Value) -> Result<(), String> {
    let object = timer
        .as_object()
        .ok_or_else(|| "Countdown timer must be an object.".to_string())?;
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "Countdown timer id is required.".to_string())?;
    let _ = id;
    object
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "Countdown timer name is required.".to_string())?;
    let duration = object
        .get("durationSeconds")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .ok_or_else(|| "Countdown timer duration must be a non-negative number.".to_string())?;
    let _ = duration;
    if object
        .get("allowsOverrun")
        .and_then(Value::as_bool)
        .is_none()
    {
        return Err("Countdown timer allowsOverrun must be a boolean.".to_string());
    }
    if let Some(kind) = object.get("type") {
        let kind = kind
            .as_str()
            .ok_or_else(|| "Countdown timer type must be a string.".to_string())?;
        if !matches!(kind, "countdown" | "countdown-to-time" | "elapsed") {
            return Err("Countdown timer type is unsupported.".to_string());
        }
    }
    for key in [
        "targetTimeSeconds",
        "elapsedStartSeconds",
        "elapsedEndSeconds",
    ] {
        if let Some(value) = object.get(key) {
            if value
                .as_f64()
                .filter(|number| number.is_finite() && *number >= 0.0)
                .is_none()
            {
                return Err(format!(
                    "Countdown timer {key} must be a non-negative number."
                ));
            }
        }
    }
    if let Some(format) = object.get("format") {
        if !format.is_null() && !format.is_object() {
            return Err("Countdown timer format must be an object or null.".to_string());
        }
    }
    Ok(())
}

fn apply_countdown_timer_patch(timer: &mut Value, patch: &Value) -> Result<(), String> {
    let patch = patch
        .as_object()
        .ok_or_else(|| "Countdown timer patch must be an object.".to_string())?;
    let allowed = [
        "name",
        "allowsOverrun",
        "durationSeconds",
        "type",
        "targetTimeSeconds",
        "elapsedEndSeconds",
        "elapsedStartSeconds",
        "format",
    ];
    validate_mutation_keys(patch, &allowed, "countdown timer patch")?;
    let object = timer
        .as_object_mut()
        .ok_or_else(|| "Countdown timer must be an object.".to_string())?;
    for (key, value) in patch {
        if key == "name" {
            let name = value
                .as_str()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| "Countdown timer name must be a non-empty string.".to_string())?;
            object.insert(key.clone(), json!(name));
        } else if value.is_null()
            && matches!(
                key.as_str(),
                "targetTimeSeconds" | "elapsedEndSeconds" | "elapsedStartSeconds" | "format"
            )
        {
            object.remove(key);
        } else {
            object.insert(key.clone(), value.clone());
        }
    }
    Ok(())
}

fn validate_header_timer_configuration(configuration: &Value) -> Result<(), String> {
    let fields = configuration
        .as_object()
        .ok_or("Header timer configuration must be an object.")?;
    validate_mutation_keys(
        fields,
        &[
            "type",
            "allowsOverrun",
            "durationSeconds",
            "targetTimeSeconds",
            "elapsedStartSeconds",
            "elapsedEndSeconds",
            "format",
        ],
        "header timer configuration",
    )?;
    let seconds = |key: &str| {
        configuration[key]
            .as_f64()
            .filter(|value| value.is_finite() && *value >= 0.)
    };
    let duration =
        seconds("durationSeconds").ok_or("Header timer duration must be non-negative.")?;
    let valid = match configuration["type"].as_str() {
        Some("countdown") => {
            configuration["targetTimeSeconds"].is_null()
                && configuration["elapsedStartSeconds"].is_null()
                && configuration["elapsedEndSeconds"].is_null()
                && configuration["format"].is_null()
        }
        Some("countdown-to-time") => {
            let format = &configuration["format"];
            let valid_period = format.is_null()
                || (format.as_object().is_some_and(|fields| fields.len() == 1)
                    && match format["targetTimePeriod"].as_str() {
                        Some("am") => duration < 43_200.,
                        Some("pm") => duration >= 43_200.,
                        Some("24h") => true,
                        _ => false,
                    });
            duration < 86_400.
                && valid_period
                && seconds("targetTimeSeconds") == Some(duration)
                && configuration["elapsedStartSeconds"].is_null()
                && configuration["elapsedEndSeconds"].is_null()
        }
        Some("elapsed") => {
            configuration["targetTimeSeconds"].is_null()
                && configuration["format"].is_null()
                && seconds("elapsedStartSeconds").is_some()
                && if configuration["elapsedEndSeconds"].is_null() {
                    seconds("elapsedStartSeconds") == Some(duration)
                } else {
                    seconds("elapsedEndSeconds") == Some(duration)
                }
        }
        _ => false,
    };
    if !valid || !configuration["allowsOverrun"].is_boolean() {
        return Err("Header timer configuration is invalid.".into());
    }
    Ok(())
}

fn validate_props_mutation_keys(
    mutation: &Map<String, Value>,
    operation: &str,
) -> Result<(), String> {
    let allowed = match operation {
        "create" => &["type", "baseTitle", "folder"][..],
        "addMedia" => &[
            "type",
            "mediaId",
            "folder",
            "targetPropId",
            "placement",
            "videoPlayback",
        ][..],
        "createFolder" => &["type", "baseTitle"][..],
        "renameFolder" => &["type", "folder", "title"][..],
        "duplicateFolder" | "deleteFolder" => &["type", "folder"][..],
        "reorderFolders" => &["type", "folders"][..],
        "duplicate" => &["type", "propId", "folder"][..],
        "paste" => &["type", "prop", "folder", "afterPropId"][..],
        "move" => &["type", "propId", "folder"][..],
        "reorder" => &["type", "propId", "targetPropId", "placement"][..],
        "updateDocument" => &["type", "propId", "slide"][..],
        "setAutoClear" => &["type", "propId", "seconds"][..],
        "setTransition" => &["type", "propId", "transition"][..],
        "rename" => &["type", "propId", "title"][..],
        "delete" => &["type", "propId"][..],
        _ => return Err("Unsupported props mutation type.".to_string()),
    };
    validate_mutation_keys(mutation, allowed, "props mutation")
}

fn optional_mutation_string(
    mutation: &Map<String, Value>,
    key: &str,
    message: &str,
) -> Result<Option<String>, String> {
    match mutation.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.trim().to_string())),
        Some(_) => Err(message.to_string()),
    }
}

fn add_prop_media(
    workspace: &impl crate::WorkspaceRead,
    mutation: &Map<String, Value>,
    props: &mut Vec<Value>,
    folders: &[String],
) -> Result<Option<String>, String> {
    let media_id = required_mutation_string(mutation, "mediaId", "Prop media id is required.")?;
    let asset = workspace["media"]
        .as_array()
        .and_then(|media| {
            media.iter().find(|asset| {
                asset["id"] == media_id && matches!(asset["type"].as_str(), Some("image" | "video"))
            })
        })
        .ok_or("Prop image or video was not found.")?;
    let source = asset["sourcePath"]
        .as_str()
        .filter(|path| !path.is_empty())
        .ok_or("Prop media source path is required.")?;
    let folder = mutation
        .get("folder")
        .and_then(Value::as_str)
        .ok_or("Prop folder must be a string.")?;
    let in_folder = |prop: &Value| prop["folder"].as_str().unwrap_or_default() == folder;
    if !folder.is_empty()
        && !folders.iter().any(|known| known == folder)
        && !props.iter().any(in_folder)
    {
        return Err("Prop folder was not found.".into());
    }

    let placement = mutation.get("placement").and_then(Value::as_str);
    let target = match placement {
        Some("on" | "before" | "after") => {
            let id =
                required_mutation_string(mutation, "targetPropId", "Target prop id is required.")?;
            Some(
                props
                    .iter()
                    .position(|prop| prop["id"] == id && in_folder(prop))
                    .ok_or("Target prop was not found in the collection.")?,
            )
        }
        Some("end") if !mutation.contains_key("targetPropId") => None,
        _ => return Err("Prop media placement is invalid.".into()),
    };
    let playback = match mutation.get("videoPlayback") {
        Some(playback) if asset["type"] == "video" => {
            let fields = playback
                .as_object()
                .ok_or("Prop video playback must be an object.")?;
            validate_mutation_keys(
                fields,
                &[
                    "playback",
                    "endBehavior",
                    "softLoop",
                    "timesToLoop",
                    "loopTime",
                    "softLoopDuration",
                ],
                "prop video playback",
            )?;
            crate::native_compositor::PropVideoSettings::read(playback)?;
            Some(playback.clone())
        }
        Some(_) => return Err("Only prop videos can have playback settings.".into()),
        None if asset["type"] == "video" => Some(crate::prop_video_playback(asset)?),
        None => None,
    };
    let add_layer = |slide: &mut Value| -> Result<(), String> {
        let width = slide["width"]
            .as_f64()
            .filter(|width| *width > 0.)
            .ok_or("Prop slide width must be positive.")?;
        let height = slide["height"]
            .as_f64()
            .filter(|height| *height > 0.)
            .ok_or("Prop slide height must be positive.")?;
        let layers = slide["layers"]
            .as_array_mut()
            .ok_or("Prop slide layers must be an array.")?;
        let mut layer = json!({
            "id": uuid::Uuid::new_v4().to_string(), "name": asset["title"],
            "type": "Media", "role": "custom", "hidden": false,
            "bounds": {"x": 0, "y": 0, "width": width, "height": height},
            "fill": "Media", "fillType": "media", "fillEnabled": true,
            "mediaId": media_id, "mediaType": asset["type"], "mediaTitle": asset["title"],
            "mediaSourcePath": source, "mediaScale": "Scale to Fit",
        });
        if let Some(playback) = &playback {
            layer["propMedia"] = playback.clone();
        }
        layers.push(layer);
        Ok(())
    };
    if let Some(target) = target.filter(|_| placement == Some("on")) {
        add_layer(&mut props[target]["slide"])?;
        return Ok(None);
    }
    let title = crate::unique_suffixed_title("Prop", |candidate| {
        props.iter().any(|prop| {
            prop["title"]
                .as_str()
                .is_some_and(|title| title.trim().eq_ignore_ascii_case(candidate))
        })
    });
    let id = unique_prop_id(&title, props);
    let slide_id = unique_prop_slide_id(&id, props);
    let mut slide = json!({
        "id": slide_id, "name": title, "text": "", "backgroundEnabled": false,
        "width": 1920, "height": 1080, "layers": [],
    });
    add_layer(&mut slide)?;
    let index = target.map_or_else(
        || {
            props
                .iter()
                .rposition(in_folder)
                .map_or(props.len(), |index| index + 1)
        },
        |index| index + usize::from(placement == Some("after")),
    );
    props.insert(
        index,
        json!({"id": id, "title": title, "folder": folder, "slide": slide}),
    );
    Ok(Some(id))
}

fn clone_prop_snapshot(
    snapshot: &Value,
    folder: &str,
    props: &[Value],
) -> Result<(Value, String), String> {
    let source = snapshot
        .as_object()
        .ok_or_else(|| "Prop snapshot must be an object.".to_string())?;
    if source
        .get("id")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err("Prop snapshot id is required.".to_string());
    }
    let source_title = source
        .get("title")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "Prop snapshot title is required.".to_string())?;
    let source_slide = source
        .get("slide")
        .and_then(Value::as_object)
        .ok_or_else(|| "Prop snapshot slide is required.".to_string())?;
    if source_slide
        .get("id")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err("Prop snapshot slide id is required.".to_string());
    }
    let title = source_title.to_string();
    let id = unique_prop_id(&title, props);
    let slide_id = unique_prop_slide_id(&id, props);
    let mut prop = source.clone();
    prop.insert("id".to_string(), json!(id));
    prop.insert("title".to_string(), json!(title));
    prop.insert("folder".to_string(), json!(folder));
    let mut slide = source_slide.clone();
    slide.insert("id".to_string(), json!(slide_id));
    prop.insert("slide".to_string(), Value::Object(slide));
    Ok((Value::Object(prop), id))
}

fn unique_prop_title(base_title: &str, props: &[Value], exclude_id: Option<&str>) -> String {
    let base = if base_title.trim().is_empty() {
        "New prop"
    } else {
        base_title.trim()
    };
    let used = props
        .iter()
        .filter(|prop| prop.get("id").and_then(Value::as_str) != exclude_id)
        .filter_map(|prop| prop.get("title").and_then(Value::as_str))
        .map(|title| title.trim().to_lowercase())
        .collect::<HashSet<_>>();
    if !used.contains(&base.to_lowercase()) {
        return base.to_string();
    }
    let mut index = 2;
    loop {
        let candidate = format!("{base} {index}");
        if !used.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        index += 1;
    }
}

fn unique_prop_folder_title(base_title: &str, folders: &[String]) -> String {
    let base = if base_title.trim().is_empty() {
        "New prop folder"
    } else {
        base_title.trim()
    };
    let used = folders
        .iter()
        .map(|folder| folder.trim().to_lowercase())
        .collect::<HashSet<_>>();
    if !used.contains(&base.to_lowercase()) {
        return base.to_string();
    }
    let mut index = 2;
    loop {
        let candidate = format!("{base} {index}");
        if !used.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        index += 1;
    }
}

fn unique_prop_id(title: &str, props: &[Value]) -> String {
    unique_collection_id("prop", title, props)
}

fn unique_prop_slide_id(prop_id: &str, props: &[Value]) -> String {
    let used = props
        .iter()
        .filter_map(|prop| prop.get("slide"))
        .filter_map(|slide| slide.get("id").and_then(Value::as_str))
        .collect::<HashSet<_>>();
    let base = format!("{prop_id}-slide");
    let mut candidate = base.clone();
    let mut index = 2;
    while used.contains(candidate.as_str()) {
        candidate = format!("{base}-{index}");
        index += 1;
    }
    candidate
}

fn default_prop_slide(slide_id: &str) -> Value {
    static DEFAULT_TEXT_STYLE: OnceLock<Value> = OnceLock::new();
    let text_style = DEFAULT_TEXT_STYLE
        .get_or_init(|| {
            serde_json::from_str(
                r###"{
        "fontFamily": "Arial",
        "fontSize": 90,
        "bold": true,
        "italic": false,
        "underline": false,
        "strikethrough": false,
        "capitalization": "None",
        "scaling": "None",
        "lineTransform": "None",
        "textHorizontalAlign": "center",
        "textVerticalAlign": "middle",
        "textFillMode": "Text Color",
        "textColor": "#ffffff",
        "textGradientStart": "#0b63f6",
        "textGradientEnd": "#14c8e8",
        "textGradientAngle": 4,
        "mediaFillId": "",
        "mediaFillUrl": "",
        "mediaFillSourcePath": "",
        "mediaFillTitle": "",
        "mediaFillType": "",
        "mediaFillScale": "Scale to Fill",
        "mediaFillAlignment": "Middle Center",
        "mediaFillAlphaType": "Straight",
        "mediaFillCropTop": 0,
        "mediaFillCropRight": 0,
        "mediaFillCropBottom": 0,
        "mediaFillCropLeft": 0,
        "mediaFillPlayback": "Loop",
        "mediaFillVolume": 100,
        "mediaFillRampIn": 0,
        "mediaFillRampOut": 0,
        "backgroundBlurSaturation": 100,
        "backgroundBlurAmount": 14,
        "strokeEnabled": false,
        "strokeColor": "#000000",
        "strokeWidth": 2,
        "shadowEnabled": false,
        "shadowColor": "#000000",
        "shadowOpacity": 75,
        "shadowAngle": 315,
        "shadowOffset": 5,
        "shadowBlur": 5,
        "linesOnlyEnabled": false,
        "linesOnlyPadding": 0,
        "scrollingEnabled": false,
        "scrollDirection": "left",
        "scrollStart": "Automatic",
        "scrollSpeed": 50,
        "scrollRepeat": true,
        "scrollRepeatDistance": 100,
        "scrollFeatherLeft": 0,
        "scrollFeatherRight": 0,
        "scrollFeatherLinked": true,
        "linkedTextSource": "None",
        "linkedTextRssDescriptionSeparateLine": true,
        "linkedTextRssTitleSeparateLine": true,
        "systemClockDateFormat": "numeric",
        "systemClockTimeFormat": "hours-minutes",
        "systemClockUse24Hour": false
    }"###,
            )
            .expect("default prop text style should be valid JSON")
        })
        .clone();
    json!({
        "id": slide_id,
        "name": "Theme Slide",
        "text": "Text",
        "background": "#202020",
        "backgroundEnabled": false,
        "width": 1920,
        "height": 1080,
        "layers": [{
            "id": "text",
            "name": "Text",
            "type": "Text",
            "role": "slide-text",
            "hidden": false,
            "textStyle": text_style
        }]
    })
}

pub struct PresentationPlaylistMutationResult {
    pub workspace: WorkspaceDocument,
    pub changed: bool,
    pub created_playlist_ids: Vec<String>,
    pub deleted_playlist_ids: Vec<String>,
    pub created_entry_ids: Vec<String>,
    pub added_entry_ids: Vec<String>,
    pub renamed_entry_ids: Vec<String>,
    pub updated_entry_ids: Vec<String>,
    pub deleted_entry_ids: Vec<String>,
    pub reordered_entry_ids: Vec<String>,
    pub copied_entry_ids: Vec<String>,
}

fn collection_insert_position(
    mutation: &Map<String, Value>,
    items: &[Value],
) -> Result<usize, String> {
    if !mutation.contains_key("afterId") {
        return Ok(items.len());
    }
    let after = required_mutation_string(mutation, "afterId", "Invalid collection anchor.")?;
    items
        .iter()
        .position(|item| item["id"] == after)
        .map(|index| index + 1)
        .ok_or_else(|| "Collection anchor no longer exists.".to_string())
}

pub fn mutate_presentation_library(
    path: &Path,
    mutation: &Value,
) -> Result<PresentationLibraryMutationResult, String> {
    let mutation = mutation
        .as_object()
        .ok_or_else(|| "Presentation library mutation must be an object.".to_string())?;
    let operation = mutation
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "Presentation library mutation type is required.".to_string())?;
    if answers_with_record(operation) {
        let result = mutate_presentation_record(path, mutation, operation)?;
        return item_mutation_result(path, result);
    }
    let workspace = shared_workspace(path)?;
    let document = workspace.fields();
    let mut libraries = value_array(document, "libraries")?;

    match operation {
        "create" => {
            let base_title = required_mutation_string(
                mutation,
                "baseTitle",
                "Presentation library base title is required.",
            )?;
            let title = unique_presentation_library_title(base_title, &libraries);
            let library_id = unique_presentation_library_id(&title, &libraries);
            let position = collection_insert_position(mutation, &libraries)?;
            libraries.insert(
                position,
                json!({ "id": library_id, "title": title, "itemIds": [] }),
            );
            let workspace =
                save_read_document(path, workspace, &json!({ "libraries": libraries }))?;
            return Ok(PresentationLibraryMutationResult {
                workspace,
                changed: true,
                created_library_id: Some(library_id),
                created_item_id: None,
                created_playlist_id: None,
                created_slide_id: None,
                selected_slide_id: None,
                created_arrangement_id: None,
                copied_arrangement_id: None,
                deleted_library_ids: Vec::new(),
                deleted_item_ids: Vec::new(),
                copied_item_ids: Vec::new(),
                moved_item_ids: Vec::new(),
            });
        }
        "rename" => {
            let library_id = required_mutation_string(
                mutation,
                "libraryId",
                "Presentation library id is required.",
            )?;
            let title = required_mutation_string(
                mutation,
                "title",
                "Presentation library title is required.",
            )?;
            if libraries.iter().any(|other| {
                other["id"] != library_id
                    && other["title"].as_str().is_some_and(|name| {
                        name.trim().to_lowercase() == title.trim().to_lowercase()
                    })
            }) {
                return Err("A library with this name already exists.".into());
            }
            let library = libraries
                .iter_mut()
                .find(|library| library.get("id").and_then(Value::as_str) == Some(library_id))
                .ok_or_else(|| "Presentation library was not found.".to_string())?;
            let object = library
                .as_object_mut()
                .ok_or_else(|| "Presentation library must be an object.".to_string())?;
            let changed = object.get("title").and_then(Value::as_str) != Some(title);
            if !changed {
                return Ok(PresentationLibraryMutationResult {
                    workspace,
                    changed: false,
                    created_library_id: None,
                    created_item_id: None,
                    created_playlist_id: None,
                    created_slide_id: None,
                    selected_slide_id: None,
                    created_arrangement_id: None,
                    copied_arrangement_id: None,
                    deleted_library_ids: Vec::new(),
                    deleted_item_ids: Vec::new(),
                    copied_item_ids: Vec::new(),
                    moved_item_ids: Vec::new(),
                });
            }
            object.insert("title".to_string(), json!(title));
        }
        "setTheme" => {
            validate_mutation_keys(
                mutation,
                &["type", "libraryIds", "assignment"],
                "presentation library theme mutation",
            )?;
            let library_ids = dedupe_mutation_strings(required_mutation_string_array(
                mutation,
                "libraryIds",
                "Presentation library theme ids are required.",
            )?);
            let known_library_ids = libraries
                .iter()
                .filter_map(|library| library.get("id").and_then(Value::as_str))
                .collect::<HashSet<_>>();
            if let Some(missing) = library_ids
                .iter()
                .find(|library_id| !known_library_ids.contains(library_id.as_str()))
            {
                return Err(format!("Presentation library '{missing}' was not found."));
            }
            let assignment =
                presentation_theme_assignment_mutation(workspace.collection("themes"), mutation)?;
            let assignment_id = assignment
                .as_ref()
                .and_then(Value::as_str)
                .ok_or("Library theme requires an available layout.")?;
            let mut items = workspace.presentations().to_vec();
            let mut selected_items = HashSet::new();
            let requested = library_ids
                .iter()
                .map(String::as_str)
                .collect::<HashSet<_>>();
            for library in &mut libraries {
                if !library
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|library_id| requested.contains(library_id))
                {
                    continue;
                }
                selected_items.extend(
                    library["itemIds"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_string),
                );
                set_presentation_theme_assignment(library, assignment.as_ref())?;
            }
            for item in &mut items {
                if selected_items.contains(item["id"].as_str().unwrap_or_default()) {
                    let mut slides = presentation_item_slides(item)?;
                    for slide in &mut slides {
                        content_themes::assign_with(
                            &**workspace.collection("themes"),
                            slide,
                            assignment_id,
                        )?;
                    }
                    set_presentation_item_slides(Arc::make_mut(item), slides)?;
                }
            }
            if libraries == value_array(document, "libraries")?
                && same_presentations(&items, workspace.presentations())
                && document
                    .get("lastUsedPresentationThemeId")
                    .and_then(Value::as_str)
                    == Some(assignment_id)
            {
                return Ok(unchanged_presentation_library_result(workspace));
            }
            let saved = save_read_document(
                path,
                with_presentations(&workspace, items),
                &json!({ "libraries": libraries, "lastUsedPresentationThemeId": assignment_id }),
            )?;
            let mut result = unchanged_presentation_library_result(saved);
            result.changed = true;
            return Ok(result);
        }
        "reorder" => {
            let library_id = required_mutation_string(
                mutation,
                "libraryId",
                "Presentation library id is required.",
            )?;
            let target_id = required_mutation_string(
                mutation,
                "targetLibraryId",
                "Presentation library reorder target is required.",
            )?;
            let placement = required_mutation_string(
                mutation,
                "placement",
                "Presentation library reorder placement is required.",
            )?;
            if !matches!(placement, "before" | "after") {
                return Err(
                    "Presentation library reorder placement must be before or after.".to_string(),
                );
            }
            let dragged_index = libraries
                .iter()
                .position(|library| library.get("id").and_then(Value::as_str) == Some(library_id))
                .ok_or_else(|| "Presentation library was not found.".to_string())?;
            if !libraries
                .iter()
                .any(|library| library.get("id").and_then(Value::as_str) == Some(target_id))
            {
                return Err("Presentation library reorder target was not found.".to_string());
            }
            if library_id == target_id {
                return Ok(PresentationLibraryMutationResult {
                    workspace,
                    changed: false,
                    created_library_id: None,
                    created_item_id: None,
                    created_playlist_id: None,
                    created_slide_id: None,
                    selected_slide_id: None,
                    created_arrangement_id: None,
                    copied_arrangement_id: None,
                    deleted_library_ids: Vec::new(),
                    deleted_item_ids: Vec::new(),
                    copied_item_ids: Vec::new(),
                    moved_item_ids: Vec::new(),
                });
            }
            let original = libraries.clone();
            let dragged = libraries.remove(dragged_index);
            let target_index = libraries
                .iter()
                .position(|library| library.get("id").and_then(Value::as_str) == Some(target_id))
                .unwrap_or(libraries.len());
            let insert_index = if placement == "after" {
                target_index.saturating_add(1)
            } else {
                target_index
            };
            libraries.insert(insert_index.min(libraries.len()), dragged);
            if libraries == original {
                return Ok(PresentationLibraryMutationResult {
                    workspace,
                    changed: false,
                    created_library_id: None,
                    created_item_id: None,
                    created_playlist_id: None,
                    created_slide_id: None,
                    selected_slide_id: None,
                    created_arrangement_id: None,
                    copied_arrangement_id: None,
                    deleted_library_ids: Vec::new(),
                    deleted_item_ids: Vec::new(),
                    copied_item_ids: Vec::new(),
                    moved_item_ids: Vec::new(),
                });
            }
        }
        "copyItems" | "addItems" => {
            let adding = operation == "addItems";
            if adding
                && mutation.keys().any(|key| {
                    !matches!(key.as_str(), "type" | "sourceItemIds" | "targetLibraryId")
                })
            {
                return Err("Unexpected field in library addition.".into());
            }
            let target_library_id = required_mutation_string(
                mutation,
                "targetLibraryId",
                "Presentation library copy target is required.",
            )?;
            let has_source_item_ids = mutation.contains_key("sourceItemIds");
            let has_snapshot_items = mutation.contains_key("items");
            if has_source_item_ids == has_snapshot_items {
                return Err(
                    "Presentation library copy must use either sourceItemIds or items (but not both)."
                        .to_string(),
                );
            }
            let target_index = libraries
                .iter()
                .position(|library| {
                    library.get("id").and_then(Value::as_str) == Some(target_library_id)
                })
                .ok_or_else(|| "Presentation library copy target was not found.".to_string())?;
            let after_item_id = mutation
                .get("afterItemId")
                .map(|value| {
                    value
                        .as_str()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                        .ok_or_else(|| {
                            "Presentation library copy anchor must be a non-empty string."
                                .to_string()
                        })
                })
                .transpose()?;

            let library_items = workspace.presentations().to_vec();
            let source_items = if has_source_item_ids {
                let source_item_ids = required_mutation_string_array(
                    mutation,
                    "sourceItemIds",
                    "Presentation library copy source ids are required.",
                )?;
                let source_items_by_id = library_items
                    .iter()
                    .filter_map(|item| item.get("id").and_then(Value::as_str).map(|id| (id, item)))
                    .collect::<HashMap<_, _>>();
                source_item_ids
                    .into_iter()
                    .map(|source_item_id| {
                        source_items_by_id
                            .get(source_item_id.as_str())
                            .map(|item| (source_item_id.clone(), (***item).clone()))
                            .ok_or_else(|| {
                                format!(
                                    "Presentation library item '{source_item_id}' was not found."
                                )
                            })
                    })
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                mutation
                    .get("items")
                    .and_then(Value::as_array)
                    .filter(|items| !items.is_empty())
                    .ok_or_else(|| {
                        "Presentation library copy snapshot items are required.".to_string()
                    })?
                    .iter()
                    .map(|item| {
                        if !item.is_object() {
                            return Err(
                                "Presentation library copy snapshot items must be objects."
                                    .to_string(),
                            );
                        }
                        let source_item_id = item
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| {
                                "Presentation library copy snapshot item ids must be non-empty strings."
                                    .to_string()
                            })?;
                        Ok((source_item_id.to_string(), item.clone()))
                    })
                    .collect::<Result<Vec<_>, String>>()?
            };

            let target_item_ids = libraries[target_index]
                .get("itemIds")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let insertion_index = after_item_id
                .as_deref()
                .map(|after_item_id| {
                    target_item_ids
                        .iter()
                        .position(|item_id| item_id.as_str() == Some(after_item_id))
                        .map(|index| index.saturating_add(1))
                        .ok_or_else(|| {
                            "Presentation library copy anchor was not found in the target."
                                .to_string()
                        })
                })
                .transpose()?;

            let mut used_item_ids = library_items
                .iter()
                .filter_map(|item| item.get("id").and_then(Value::as_str))
                .map(str::to_string)
                .collect::<HashSet<_>>();
            for library in &libraries {
                used_item_ids.extend(
                    library
                        .get("itemIds")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_string),
                );
            }
            let mut existing_titles = library_items
                .iter()
                .filter(|item| target_item_ids.contains(&item["id"]))
                .filter_map(|item| item.get("title").and_then(Value::as_str))
                .map(str::trim)
                .map(str::to_string)
                .collect::<HashSet<_>>();
            let mut copies = Vec::with_capacity(source_items.len());
            let mut copied_item_ids = Vec::with_capacity(source_items.len());
            let mut origins = HashSet::new();
            if adding {
                for item in library_items
                    .iter()
                    .filter(|item| target_item_ids.contains(&item["id"]))
                {
                    origins.insert(crate::authoring::library_source_id(item)?.to_owned());
                }
            }
            for (source_item_id, source_item) in source_items {
                let origin = crate::authoring::library_source_id(&source_item)?;
                if adding && !origins.insert(origin.to_owned()) {
                    continue;
                }
                let copied_item_id = unique_copy_id(&source_item_id, &used_item_ids);
                used_item_ids.insert(copied_item_id.clone());
                let source_title = match source_item.get("title").and_then(Value::as_str) {
                    None | Some("") => Some("Untitled"),
                    Some(title) => Some(title),
                };
                let copied_title = copy_name(
                    source_title,
                    existing_titles.iter().map(|title| Some(title.as_str())),
                );
                existing_titles.insert(copied_title.clone());
                let mut copied_item = source_item.as_object().cloned().ok_or_else(|| {
                    "Presentation library copy snapshot items must be objects.".to_string()
                })?;
                if adding {
                    copied_item.insert("librarySourceId".into(), json!(origin));
                } else {
                    copied_item.remove("librarySourceId");
                }
                copied_item.insert("id".to_string(), json!(&copied_item_id));
                copied_item.insert("title".to_string(), json!(&copied_title));
                copies.push(Value::Object(copied_item));
                copied_item_ids.push(copied_item_id);
            }
            if adding && copies.is_empty() {
                return Ok(unchanged_presentation_library_result(workspace));
            }

            let mut target_item_ids = target_item_ids;
            if let Some(insertion_index) = insertion_index {
                target_item_ids.splice(
                    insertion_index..insertion_index,
                    copied_item_ids.iter().cloned().map(Value::String),
                );
            } else {
                target_item_ids.extend(copied_item_ids.iter().cloned().map(Value::String));
            }
            libraries[target_index]
                .as_object_mut()
                .ok_or_else(|| "Presentation library must be an object.".to_string())?
                .insert("itemIds".to_string(), Value::Array(target_item_ids));
            let mut library_items = library_items;
            library_items.extend(copies.into_iter().map(Arc::new));
            let workspace = save_read_document(
                path,
                with_presentations(&workspace, library_items),
                &json!({ "libraries": libraries }),
            )?;
            return Ok(PresentationLibraryMutationResult {
                workspace,
                changed: true,
                created_library_id: None,
                created_item_id: None,
                created_playlist_id: None,
                created_slide_id: None,
                selected_slide_id: None,
                created_arrangement_id: None,
                copied_arrangement_id: None,
                deleted_library_ids: Vec::new(),
                deleted_item_ids: Vec::new(),
                copied_item_ids,
                moved_item_ids: Vec::new(),
            });
        }
        "moveItems" => {
            let target_library_id = required_mutation_string(
                mutation,
                "targetLibraryId",
                "Presentation library move target is required.",
            )?;
            let requested_item_ids = required_mutation_string_array(
                mutation,
                "itemIds",
                "Presentation library move item ids are required.",
            )?;
            let item_ids = dedupe_mutation_strings(requested_item_ids);
            let target_index = libraries
                .iter()
                .position(|library| {
                    library.get("id").and_then(Value::as_str) == Some(target_library_id)
                })
                .ok_or_else(|| "Presentation library move target was not found.".to_string())?;
            let library_items = workspace.presentations().to_vec();
            let known_item_ids = library_items
                .iter()
                .filter_map(|item| item.get("id").and_then(Value::as_str))
                .collect::<HashSet<_>>();
            if let Some(missing) = item_ids
                .iter()
                .find(|item_id| !known_item_ids.contains(item_id.as_str()))
            {
                return Err(format!(
                    "Presentation library item '{missing}' was not found."
                ));
            }
            let mut names = HashSet::new();
            let target_ids = libraries[target_index]["itemIds"]
                .as_array()
                .ok_or("Missing library item IDs.")?;
            let mut origins = HashSet::new();
            for item in &library_items {
                if !target_ids.contains(&item["id"]) && !item_ids.iter().any(|id| item["id"] == *id)
                {
                    continue;
                }
                if !origins.insert(crate::authoring::library_source_id(item)?) {
                    return Err(
                        "This presentation already exists in the destination library.".into(),
                    );
                }
                if !names.insert(
                    item["title"]
                        .as_str()
                        .ok_or("Missing presentation title.")?
                        .trim()
                        .to_lowercase(),
                ) {
                    return Err(
                        "A presentation with this name already exists in the destination library."
                            .into(),
                    );
                }
            }
            let original = libraries.clone();
            let item_id_set = item_ids.iter().map(String::as_str).collect::<HashSet<_>>();
            for library in &mut libraries {
                let object = library
                    .as_object_mut()
                    .ok_or_else(|| "Presentation library must be an object.".to_string())?;
                let next_item_ids = object
                    .get("itemIds")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|item_id| {
                        item_id
                            .as_str()
                            .is_none_or(|item_id| !item_id_set.contains(item_id))
                    })
                    .collect::<Vec<_>>();
                object.insert("itemIds".to_string(), Value::Array(next_item_ids));
            }
            let target = libraries[target_index]
                .as_object_mut()
                .ok_or_else(|| "Presentation library must be an object.".to_string())?;
            let mut target_item_ids = target
                .get("itemIds")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            target_item_ids.extend(item_ids.iter().cloned().map(Value::String));
            target.insert("itemIds".to_string(), Value::Array(target_item_ids));
            if libraries == original {
                return Ok(PresentationLibraryMutationResult {
                    workspace,
                    changed: false,
                    created_library_id: None,
                    created_item_id: None,
                    created_playlist_id: None,
                    created_slide_id: None,
                    selected_slide_id: None,
                    created_arrangement_id: None,
                    copied_arrangement_id: None,
                    deleted_library_ids: Vec::new(),
                    deleted_item_ids: Vec::new(),
                    copied_item_ids: Vec::new(),
                    moved_item_ids: Vec::new(),
                });
            }
            let workspace =
                save_read_document(path, workspace, &json!({ "libraries": libraries }))?;
            return Ok(PresentationLibraryMutationResult {
                workspace,
                changed: true,
                created_library_id: None,
                created_item_id: None,
                created_playlist_id: None,
                created_slide_id: None,
                selected_slide_id: None,
                created_arrangement_id: None,
                copied_arrangement_id: None,
                deleted_library_ids: Vec::new(),
                deleted_item_ids: Vec::new(),
                copied_item_ids: Vec::new(),
                moved_item_ids: item_ids,
            });
        }
        "deleteItems" => {
            let requested_item_ids = required_mutation_string_array(
                mutation,
                "itemIds",
                "Presentation library delete item ids are required.",
            )?;
            let item_ids = dedupe_mutation_strings(requested_item_ids);
            let library_items = workspace.presentations().to_vec();
            let known_item_ids = library_items
                .iter()
                .filter_map(|item| item.get("id").and_then(Value::as_str))
                .collect::<HashSet<_>>();
            if let Some(missing) = item_ids
                .iter()
                .find(|item_id| !known_item_ids.contains(item_id.as_str()))
            {
                return Err(format!(
                    "Presentation library item '{missing}' was not found."
                ));
            }
            let item_id_set = item_ids.iter().map(String::as_str).collect::<HashSet<_>>();
            for library in &mut libraries {
                let object = library
                    .as_object_mut()
                    .ok_or_else(|| "Presentation library must be an object.".to_string())?;
                let next_item_ids = object
                    .get("itemIds")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|item_id| {
                        item_id
                            .as_str()
                            .is_none_or(|item_id| !item_id_set.contains(item_id))
                    })
                    .collect::<Vec<_>>();
                object.insert("itemIds".to_string(), Value::Array(next_item_ids));
            }
            let library = library_items
                .into_iter()
                .filter(|item| {
                    item.get("id")
                        .and_then(Value::as_str)
                        .is_none_or(|item_id| !item_id_set.contains(item_id))
                })
                .collect::<Vec<_>>();
            let mut playlists = value_array(document, "playlist")?;
            for playlist in &mut playlists {
                let object = playlist
                    .as_object_mut()
                    .ok_or_else(|| "Playlist must be an object.".to_string())?;
                let items = object
                    .get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|entry| {
                        entry.get("type").and_then(Value::as_str) != Some("presentation")
                            || entry
                                .get("itemId")
                                .and_then(Value::as_str)
                                .is_none_or(|item_id| !item_id_set.contains(item_id))
                    })
                    .collect::<Vec<_>>();
                let item_ids = items
                    .iter()
                    .filter(|entry| {
                        entry.get("type").and_then(Value::as_str) == Some("presentation")
                    })
                    .filter_map(|entry| entry.get("itemId").and_then(Value::as_str))
                    .map(|item_id| json!(item_id))
                    .collect::<Vec<_>>();
                object.insert("items".to_string(), Value::Array(items));
                object.insert("itemIds".to_string(), Value::Array(item_ids));
            }
            let workspace = save_read_document(
                path,
                with_presentations(&workspace, library),
                &json!({ "libraries": libraries, "playlist": playlists }),
            )?;
            return Ok(PresentationLibraryMutationResult {
                workspace,
                changed: true,
                created_library_id: None,
                created_item_id: None,
                created_playlist_id: None,
                created_slide_id: None,
                selected_slide_id: None,
                created_arrangement_id: None,
                copied_arrangement_id: None,
                deleted_library_ids: Vec::new(),
                deleted_item_ids: item_ids,
                copied_item_ids: Vec::new(),
                moved_item_ids: Vec::new(),
            });
        }
        "createPresentation" => {
            let mut creation = prepare_creation(&workspace, mutation)?;
            let next = creation.with_item(&workspace);
            let workspace = save_read_document(path, next, &Value::Object(creation.patch))?;
            return Ok(PresentationLibraryMutationResult {
                workspace,
                changed: true,
                created_library_id: None,
                created_item_id: Some(creation.item_id),
                created_playlist_id: creation.playlist_id,
                created_slide_id: None,
                selected_slide_id: None,
                created_arrangement_id: creation.arrangement_id,
                copied_arrangement_id: None,
                deleted_library_ids: Vec::new(),
                deleted_item_ids: Vec::new(),
                moved_item_ids: Vec::new(),
                copied_item_ids: Vec::new(),
            });
        }
        "delete" => {
            let library_ids = mutation
                .get("libraryIds")
                .and_then(Value::as_array)
                .filter(|ids| !ids.is_empty())
                .ok_or_else(|| "Presentation library delete ids are required.".to_string())?;
            let mut deleted_library_ids = HashSet::new();
            for library_id in library_ids {
                let library_id = library_id
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        "Presentation library delete ids must be strings.".to_string()
                    })?;
                deleted_library_ids.insert(library_id.to_string());
            }
            let known_library_ids = libraries
                .iter()
                .filter_map(|library| library.get("id").and_then(Value::as_str))
                .collect::<HashSet<_>>();
            if let Some(missing) = deleted_library_ids
                .iter()
                .find(|library_id| !known_library_ids.contains(library_id.as_str()))
            {
                return Err(format!("Presentation library '{missing}' was not found."));
            }
            let deleted_library_id_order = libraries
                .iter()
                .filter_map(|library| library.get("id").and_then(Value::as_str))
                .filter(|id| deleted_library_ids.contains(*id))
                .map(str::to_string)
                .collect::<Vec<_>>();

            let mut deleted_item_ids = Vec::new();
            let mut deleted_item_id_set = HashSet::new();
            for library in &libraries {
                if !library
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| deleted_library_ids.contains(id))
                {
                    continue;
                }
                for item_id in library
                    .get("itemIds")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if deleted_item_id_set.insert(item_id.to_string()) {
                        deleted_item_ids.push(item_id.to_string());
                    }
                }
            }
            libraries.retain(|library| {
                library
                    .get("id")
                    .and_then(Value::as_str)
                    .is_none_or(|id| !deleted_library_ids.contains(id))
            });
            for library in &mut libraries {
                let Some(object) = library.as_object_mut() else {
                    return Err("Presentation library must be an object.".to_string());
                };
                let item_ids = object
                    .get("itemIds")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|item_id| {
                        item_id
                            .as_str()
                            .is_none_or(|item_id| !deleted_item_id_set.contains(item_id))
                    })
                    .collect();
                object.insert("itemIds".to_string(), Value::Array(item_ids));
            }
            let library = workspace
                .presentations()
                .iter()
                .filter(|item| {
                    item.get("id")
                        .and_then(Value::as_str)
                        .is_none_or(|id| !deleted_item_id_set.contains(id))
                })
                .cloned()
                .collect::<Vec<_>>();
            let mut playlists = value_array(document, "playlist")?;
            for playlist in &mut playlists {
                let object = playlist
                    .as_object_mut()
                    .ok_or_else(|| "Playlist must be an object.".to_string())?;
                let items = object
                    .get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|entry| {
                        entry.get("type").and_then(Value::as_str) != Some("presentation")
                            || entry
                                .get("itemId")
                                .and_then(Value::as_str)
                                .is_none_or(|id| !deleted_item_id_set.contains(id))
                    })
                    .collect::<Vec<_>>();
                let item_ids = items
                    .iter()
                    .filter(|entry| {
                        entry.get("type").and_then(Value::as_str) == Some("presentation")
                    })
                    .filter_map(|entry| entry.get("itemId").and_then(Value::as_str))
                    .map(|id| json!(id))
                    .collect::<Vec<_>>();
                object.insert("items".to_string(), Value::Array(items));
                object.insert("itemIds".to_string(), Value::Array(item_ids));
            }
            let workspace = save_read_document(
                path,
                with_presentations(&workspace, library),
                &json!({ "libraries": libraries, "playlist": playlists }),
            )?;
            return Ok(PresentationLibraryMutationResult {
                workspace,
                changed: true,
                created_library_id: None,
                created_item_id: None,
                created_playlist_id: None,
                created_slide_id: None,
                selected_slide_id: None,
                created_arrangement_id: None,
                copied_arrangement_id: None,
                deleted_library_ids: deleted_library_id_order,
                deleted_item_ids,
                copied_item_ids: Vec::new(),
                moved_item_ids: Vec::new(),
            });
        }
        _ => return Err("Unsupported presentation library mutation type.".to_string()),
    }

    let workspace = save_read_document(path, workspace, &json!({ "libraries": libraries }))?;
    Ok(PresentationLibraryMutationResult {
        workspace,
        changed: true,
        created_library_id: None,
        created_item_id: None,
        created_playlist_id: None,
        created_slide_id: None,
        selected_slide_id: None,
        created_arrangement_id: None,
        copied_arrangement_id: None,
        deleted_library_ids: Vec::new(),
        deleted_item_ids: Vec::new(),
        copied_item_ids: Vec::new(),
        moved_item_ids: Vec::new(),
    })
}

/// The created presentation, unless an existing one is used, and the other keys to save.
pub(crate) fn import_text_presentation(
    workspace: &WorkspaceDocument,
    draft: &Map<String, Value>,
    duplicate: crate::workspace_import::Duplicate,
) -> Result<(Option<Value>, Map<String, Value>), String> {
    let creation = prepare_presentation_document(workspace, draft, Some(duplicate))?;
    Ok((creation.item, creation.patch))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreationChoice {
    item_id: String,
    choice: String,
}

/// `workspace` with its presentations replaced by `items`.
fn with_presentations(workspace: &WorkspaceDocument, items: Vec<Arc<Value>>) -> WorkspaceDocument {
    let mut next = workspace.clone();
    next.set_presentations(items);
    next
}

fn same_presentations(left: &[Arc<Value>], right: &[Arc<Value>]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| crate::workspace_document::same(left, right))
}

impl PreparedPresentation {
    /// `workspace` with the created presentation in place.
    fn with_item(&mut self, workspace: &WorkspaceDocument) -> WorkspaceDocument {
        let mut next = workspace.clone();
        if let Some(item) = self.item.take() {
            let records = next.presentations_mut();
            match records.iter_mut().find(|v| v["id"] == self.item_id) {
                Some(existing) => *existing = Arc::new(item),
                None => records.push(Arc::new(item)),
            }
        }
        next
    }
}

struct PreparedPresentation {
    item: Option<Value>,
    patch: Map<String, Value>,
    item_id: String,
    playlist_id: Option<String>,
    arrangement_id: Option<String>,
}

fn prepare_creation(
    workspace: &impl crate::WorkspaceRead,
    mutation: &Map<String, Value>,
) -> Result<PreparedPresentation, String> {
    let mut draft = mutation.clone();
    let duplicate = draft
        .remove("duplicate")
        .map(serde_json::from_value::<CreationChoice>)
        .transpose()
        .map_err(|e| e.to_string())?;
    if let Some(choice) = &duplicate {
        let library = required_mutation_string(&draft, "libraryId", "Missing library.")?;
        let title = required_mutation_string(&draft, "title", "Missing presentation title.")?;
        if crate::workspace_import::same_title(workspace, library, title).as_deref()
            != Some(choice.item_id.as_str())
        {
            return Err("The duplicate presentation changed. Check the name again.".into());
        }
    }
    let choice = duplicate
        .map(|d| crate::workspace_import::Duplicate::parse(&d.choice))
        .transpose()?;
    prepare_presentation_document(workspace, &draft, choice)
}

pub fn preview_presentation_creation(
    workspace: &impl crate::WorkspaceRead,
    mutation: &Value,
) -> Result<(Value, Option<Value>), String> {
    let draft = mutation
        .as_object()
        .ok_or("Expected a presentation creation object.")?;
    if mutation["type"] != "createPresentation" {
        return Err("Expected a presentation creation.".into());
    }
    let creation = prepare_creation(workspace, draft)?;
    let item = match creation.item {
        Some(item) => item,
        None => workspace["library"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["id"] == creation.item_id))
            .ok_or("Missing existing presentation.")?
            .clone(),
    };
    let entry = if let Some(id) = draft.get("playlistId") {
        let entries = creation.patch["playlist"]
            .as_array()
            .and_then(|lists| lists.iter().find(|list| list["id"] == *id))
            .and_then(|list| list["items"].as_array())
            .ok_or("Missing presentation playlist.")?;
        let entry = match draft.get("placeholderId") {
            Some(id) => entries.iter().find(|entry| entry["id"] == *id),
            None => match draft.get("afterId") {
                Some(after) => entries
                    .iter()
                    .skip_while(|entry| entry["id"] != *after)
                    .nth(1),
                None => entries.last(),
            },
        }
        .ok_or("Missing created playlist entry.")?;
        Some(entry.clone())
    } else {
        None
    };
    Ok((item, entry))
}

fn prepare_presentation_document(
    workspace: &impl crate::WorkspaceRead,
    mutation: &Map<String, Value>,
    duplicate: Option<crate::workspace_import::Duplicate>,
) -> Result<PreparedPresentation, String> {
    let allowed = [
        "type",
        "libraryId",
        "title",
        "content",
        "splitMode",
        "splitMarker",
        "splitUnits",
        "author",
        "operatorNotes",
        "playlistTitle",
        "playlistId",
        "placeholderId",
        "afterId",
        "presentationThemeId",
        "size",
        "slideGroups",
        "slideLabels",
        "slideOptions",
        "importArrangements",
        "slideContents",
        "slideNotes",
        "arrangement",
        "destination",
        "ccli",
    ];
    if let Some(key) = mutation.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("Unsupported presentation creation field '{key}'."));
    }

    let mut libraries = workspace_array(workspace, "libraries")?;
    let library_items = workspace
        .presentation_records()
        .ok_or("Missing presentation library.")?;
    let mut playlists = workspace_array(workspace, "playlist")?;
    let library_id = required_mutation_string(
        mutation,
        "libraryId",
        "Presentation creation library id is required.",
    )?;
    let library_index = libraries
        .iter()
        .position(|library| library.get("id").and_then(Value::as_str) == Some(library_id))
        .ok_or_else(|| "Presentation creation library was not found.".to_string())?;
    let base_title = required_mutation_string(
        mutation,
        "title",
        "Presentation creation title is required.",
    )?;
    let content = mutation_string(
        mutation,
        "content",
        "Presentation creation content must be a string.",
    )?;
    let split_mode = required_mutation_string(
        mutation,
        "splitMode",
        "Presentation creation split mode is required.",
    )?;
    if !matches!(split_mode, "paragraph" | "line" | "marker") {
        return Err("Presentation creation split mode is invalid.".to_string());
    }
    let split_marker = mutation_string(
        mutation,
        "splitMarker",
        "Presentation creation split marker must be a string.",
    )?;
    let split_units = mutation
        .get("splitUnits")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .ok_or_else(|| "Presentation creation split units must be a finite number.".to_string())?
        .max(1.0);
    let author = optional_trimmed_mutation_string(mutation, "author")?;
    let operator_notes = optional_trimmed_mutation_string(mutation, "operatorNotes")?;
    let playlist_title = optional_trimmed_mutation_string(mutation, "playlistTitle")?;
    if mutation.contains_key("playlistId") && mutation.contains_key("playlistTitle") {
        return Err(
            "Presentation creation cannot specify both playlistId and playlistTitle.".to_string(),
        );
    }
    let playlist_index = if mutation.contains_key("playlistId") {
        let playlist_id = required_mutation_string(
            mutation,
            "playlistId",
            "Presentation creation playlist id is required.",
        )?;
        Some(
            playlists
                .iter()
                .position(|playlist| {
                    playlist.get("id").and_then(Value::as_str) == Some(playlist_id)
                        && playlist.get("type").and_then(Value::as_str) != Some("folder")
                })
                .ok_or_else(|| {
                    "Presentation creation playlist was not found or is a folder.".to_string()
                })?,
        )
    } else {
        None
    };
    let placeholder_id = if mutation.contains_key("placeholderId") {
        if playlist_index.is_none() {
            return Err(
                "Presentation creation requires a playlist for the placeholder.".to_string(),
            );
        }
        Some(required_mutation_string(
            mutation,
            "placeholderId",
            "Presentation creation placeholder id is required.",
        )?)
    } else {
        None
    };
    if mutation.contains_key("afterId") && (playlist_index.is_none() || placeholder_id.is_some()) {
        return Err(
            "Presentation creation anchor requires a playlist without a placeholder.".into(),
        );
    }
    let theme_assignment = mutation
        .get("presentationThemeId")
        .or_else(|| Some(&workspace["lastUsedPresentationThemeId"]))
        .and_then(Value::as_str)
        .filter(|id| known_presentation_theme_assignment(&workspace["themes"], id))
        .ok_or("Presentation creation requires an available theme layout.")?
        .to_string();

    use crate::workspace_import::{same_title, Duplicate};
    let existing = same_title(workspace, library_id, base_title);
    if existing.is_some() && duplicate.is_none() {
        return Err("A presentation with this name already exists in this library.".into());
    }
    let use_existing = duplicate == Some(Duplicate::UseExisting) && existing.is_some();
    let replace = duplicate == Some(Duplicate::Replace) && existing.is_some();
    let (mut title, mut item_id) = unique_created_presentation_identity(
        base_title,
        &library_items,
        libraries[library_index]
            .get("itemIds")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default(),
        duplicate.is_some(),
    );
    if let Some(id) = existing.filter(|_| use_existing || replace) {
        title = base_title.to_string();
        item_id = id;
    }
    let sections = match mutation.get("slideContents") {
        Some(value) => value
            .as_array()
            .filter(|slides| !slides.is_empty())
            .ok_or("Edited presentation slides must be a nonempty array.")?
            .iter()
            .map(|slide| {
                slide
                    .as_str()
                    .map(str::to_string)
                    .ok_or("Edited presentation slide content must be text.")
            })
            .collect::<Result<Vec<_>, _>>()?,
        None => split_presentation_text(content, split_mode, split_marker, split_units),
    };
    let mut slides: Vec<_> = sections
        .into_iter()
        .enumerate()
        .map(|(index, content)| json!({ "id": format!("slide-{}", index + 1), "content": content }))
        .collect();
    if let Some(value) = mutation.get("slideGroups") {
        let groups = value
            .as_array()
            .filter(|groups| groups.len() == slides.len() && mutation.contains_key("slideContents"))
            .ok_or("Slide groups must match the supplied slide contents.")?;
        for (index, (slide, group)) in slides.iter_mut().zip(groups).enumerate() {
            if group
                .as_str()
                .is_some_and(crate::output_arrangement::is_local_group)
            {
                let details = mutation
                    .get("slideOptions")
                    .and_then(|v| v.get(index))
                    .and_then(|v| v["localGroup"].as_object())
                    .ok_or("Missing local group details.")?;
                validate_mutation_keys(details, &["name", "color"], "local group")?;
                let (name, color) = local_group_details(group.as_str(), details)?;
                slide["groupId"] = group.clone();
                slide["groupName"] = json!(name);
                slide["groupColor"] = json!(color);
                continue;
            }
            if group.is_null() {
                continue;
            }
            let id = group
                .as_str()
                .filter(|id| {
                    !id.is_empty()
                        && id.len() <= 80
                        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
                .ok_or("Invalid song group id.")?;
            slide["groupId"] = json!(id);
        }
    }
    if let Some(value) = mutation.get("slideLabels") {
        let labels = value
            .as_array()
            .filter(|labels| labels.len() == slides.len() && mutation.contains_key("slideContents"))
            .ok_or("Slide labels must match the supplied slide contents.")?;
        for (slide, label) in slides.iter_mut().zip(labels) {
            if let Some((name, color)) = parse_slide_label(Some(label))? {
                slide["label"] = json!(name);
                slide["labelColor"] = json!(color);
            }
        }
    }
    if let Some(value) = mutation.get("slideOptions") {
        let options = value
            .as_array()
            .filter(|v| mutation.contains_key("slideContents") && v.len() == slides.len())
            .ok_or("Slide options must match the supplied slide contents.")?;
        apply_import_options(&mut slides, options)?;
    }
    if let Some(value) = mutation.get("slideNotes") {
        let notes = value
            .as_array()
            .filter(|notes| notes.len() == slides.len())
            .ok_or("Slide notes must match the presentation slide count.")?;
        for (slide, note) in slides.iter_mut().zip(notes) {
            if !note.is_null() {
                let note = note.as_str().ok_or("Slide notes must be text or null.")?;
                slide["notes"] = json!(note);
            }
        }
    }
    let mut item = Map::new();
    item.insert("id".to_string(), json!(&item_id));
    item.insert("title".to_string(), json!(&title));
    item.insert("slides".to_string(), Value::Array(slides));
    if let Some(author) = author {
        item.insert("author".to_string(), json!(author));
    }
    if let Some(operator_notes) = operator_notes {
        item.insert("operatorNotes".to_string(), json!(operator_notes));
    }
    let mut item = Value::Object(item);
    if let Some(size) = mutation.get("size") {
        crate::presentation_settings::patch(&mut item, "size", size)?;
    }
    // The theme fits the presentation size, so the size comes first.
    for slide in item["slides"].as_array_mut().into_iter().flatten() {
        content_themes::assign_with(&workspace["themes"], slide, &theme_assignment)?;
    }
    if let Some(destination) = mutation.get("destination") {
        set_presentation_destination(&mut item, destination)?;
    }
    let created_arrangement_id = if let Some(import) = mutation.get("importArrangements") {
        if mutation.contains_key("arrangement") || !mutation.contains_key("slideContents") {
            return Err("Imported arrangements require edited slides and cannot accompany a single arrangement.".into());
        }
        let entries = import
            .as_array()
            .ok_or("Imported arrangements must be an array.")?;
        let sections = presentation_section_ids(&item);
        let mut selected = None;
        let mut arrangements = Vec::new();
        for entry in entries {
            let fields = entry
                .as_object()
                .ok_or("An imported arrangement must be an object.")?;
            validate_mutation_keys(
                fields,
                &["name", "sectionIds", "selected"],
                "imported arrangement",
            )?;
            let name =
                required_mutation_string(fields, "name", "An arrangement name is required.")?;
            let order = fields
                .get("sectionIds")
                .and_then(Value::as_array)
                .ok_or("Arrangement sections must be an array.")?;
            if !order.iter().all(|id| {
                id.as_str()
                    .is_some_and(|id| sections.iter().any(|known| known == id))
            }) {
                return Err("An imported arrangement refers to an unknown section.".into());
            }
            let id = Uuid::new_v4().to_string();
            if fields
                .get("selected")
                .and_then(Value::as_bool)
                .ok_or("Arrangement selection must be a boolean.")?
            {
                if selected.is_some() {
                    return Err("Only one arrangement can be selected.".into());
                }
                selected = Some(id.clone());
                item["selectedArrangementId"] = json!(id);
            }
            arrangements.push(json!({"id":id,"name":name,"sectionIds":order}));
        }
        item["arrangements"] = Value::Array(arrangements);
        selected
    } else if let Some(arrangement) = mutation.get("arrangement") {
        let arrangement = arrangement
            .as_object()
            .filter(|object| object.len() == 2)
            .ok_or("Arrangement requires a name and slideOrder.")?;
        let name = required_mutation_string(arrangement, "name", "Arrangement name is required.")?;
        let sections = presentation_section_ids(&item);
        let order = arrangement
            .get("slideOrder")
            .and_then(Value::as_array)
            .filter(|order| !order.is_empty())
            .ok_or("Arrangement slideOrder must be nonempty.")?;
        let section_ids = order
            .iter()
            .map(|index| {
                index
                    .as_u64()
                    .and_then(|index| index.checked_sub(1))
                    .and_then(|index| usize::try_from(index).ok())
                    .and_then(|index| sections.get(index))
                    .ok_or("Arrangement slide numbers must refer to slides in the presentation.")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let id = Uuid::new_v4().to_string();
        item["arrangements"] = json!([{"id":id,"name":name,"sectionIds":section_ids}]);
        item["selectedArrangementId"] = json!(id);
        Some(id)
    } else {
        None
    };
    if let Some(ccli) = mutation.get("ccli") {
        for (field, value) in ccli.as_object().ok_or("CCLI metadata must be an object.")? {
            if !matches!(
                field.as_str(),
                "title"
                    | "artistCredits"
                    | "author"
                    | "publisher"
                    | "copyrightYear"
                    | "songNumber"
                    | "display"
            ) {
                return Err(format!("Unknown CCLI field: {field}."));
            }
            crate::presentation_settings::patch(&mut item, field, value)?;
        }
    }
    let created_arrangement_id = if use_existing {
        None
    } else {
        if !replace {
            libraries[library_index]["itemIds"]
                .as_array_mut()
                .ok_or("Destination library item index is required.")?
                .push(json!(&item_id));
        }
        created_arrangement_id
    };

    if let Some(index) = playlist_index {
        let playlist = playlists[index]
            .as_object_mut()
            .ok_or_else(|| "Presentation playlist must be an object.".to_string())?;
        let mut entries = value_array(playlist, "items")?;
        if let Some(placeholder_id) = placeholder_id {
            let entry = entries
                .iter_mut()
                .find(|entry| entry["id"] == placeholder_id && entry["type"] == "placeholder")
                .ok_or_else(|| "Presentation creation placeholder was not found.".to_string())?;
            entry["linkedItemId"] = json!(&item_id);
            if let Some(entry) = entry.as_object_mut() {
                entry.remove("arrangementId");
                if let Some(id) = &created_arrangement_id {
                    entry.insert("arrangementId".into(), json!(id));
                }
            }
        } else {
            let entry_id = unique_presentation_entry_id(&item_id, &entries);
            let mut entry = json!({ "id": entry_id, "type": "presentation", "itemId": &item_id });
            if let Some(id) = &created_arrangement_id {
                entry["arrangementId"] = json!(id);
            }
            let position = collection_insert_position(mutation, &entries)?;
            entries.insert(position, entry);
        }
        set_playlist_entries(playlist, entries)?;
    }

    let created_playlist_id = playlist_title.map(|base_playlist_title| {
        let playlist_title = unique_collection_title(&base_playlist_title, &playlists);
        let playlist_id = unique_collection_id("playlist", &playlist_title, &playlists);
        playlists.push(json!({
            "id": &playlist_id,
            "title": playlist_title,
            "itemIds": [&item_id],
            "items": [{
                "id": format!("presentation-{item_id}"),
                "type": "presentation",
                "itemId": &item_id,
            }],
        }));
        playlist_id
    });

    let patch = Map::from_iter([
        ("libraries".into(), Value::Array(libraries)),
        ("playlist".into(), Value::Array(playlists)),
    ]);
    Ok(PreparedPresentation {
        item: (!use_existing).then_some(item),
        patch,
        item_id,
        playlist_id: created_playlist_id,
        arrangement_id: created_arrangement_id,
    })
}

fn optional_trimmed_mutation_string(
    mutation: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    match mutation.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => {
            Ok((!value.trim().is_empty()).then(|| value.trim().to_string()))
        }
        Some(_) => Err(format!("Presentation creation {key} must be a string.")),
    }
}

fn set_presentation_destination(item: &mut Value, destination: &Value) -> Result<(), String> {
    let item = item
        .as_object_mut()
        .ok_or("Presentation item must be an object.")?;
    match destination.as_str() {
        Some("announcements") => {
            item.insert("destination".to_string(), json!("announcements"));
        }
        Some("presentation") => {
            item.remove("destination");
        }
        _ => return Err("Presentation destination must be presentation or announcements.".into()),
    }
    Ok(())
}

pub fn split_presentation_text(
    content: &str,
    split_mode: &str,
    split_marker: &str,
    split_units: f64,
) -> Vec<String> {
    let split_units = split_units.max(1.0);
    let source = content.trim();
    let entries = match split_mode {
        "marker" => source
            .split(if split_marker.is_empty() {
                "//"
            } else {
                split_marker
            })
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>(),
        "line" => source
            .split('\n')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>(),
        _ => split_native_presentation_paragraphs(source),
    };
    let mut sections = Vec::<String>::new();
    for (index, entry) in entries.into_iter().enumerate() {
        let target = ((index as f64) / split_units).floor() as usize;
        if target == sections.len() {
            sections.push(entry);
        } else if let Some(section) = sections.get_mut(target) {
            section.push('\n');
            section.push_str(&entry);
        }
    }
    if sections.is_empty() {
        sections.push(String::new());
    }
    sections
}

fn split_native_presentation_paragraphs(source: &str) -> Vec<String> {
    let mut paragraphs = Vec::new();
    let mut paragraph = String::new();
    for line in source.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let content = content.strip_suffix('\r').unwrap_or(content);
        if content.trim().is_empty() {
            if !paragraph.is_empty() {
                paragraphs.push(paragraph.trim().to_string());
                paragraph.clear();
            }
        } else {
            paragraph.push_str(line);
        }
    }
    if !paragraph.is_empty() {
        paragraphs.push(paragraph.trim().to_string());
    }
    paragraphs
}

fn unique_created_presentation_identity(
    base_title: &str,
    items: &[&Value],
    target_item_ids: &[Value],
    importing: bool,
) -> (String, String) {
    let used_ids = items
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect::<HashSet<_>>();
    let target_ids = target_item_ids
        .iter()
        .filter_map(Value::as_str)
        .collect::<HashSet<_>>();
    let titles = items
        .iter()
        .filter(|item| {
            item["id"]
                .as_str()
                .is_some_and(|id| target_ids.contains(id))
        })
        .filter_map(|item| item["title"].as_str())
        .map(|title| title.trim().to_lowercase())
        .collect::<HashSet<_>>();
    let storage_names = items
        .iter()
        .filter(|item| {
            item.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| target_ids.contains(id))
        })
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?;
            let title = item.get("title").and_then(Value::as_str).unwrap_or(id);
            Some(safe_name(title, id).to_ascii_lowercase())
        })
        .collect::<HashSet<_>>();

    if importing {
        let title = crate::workspace_import::unique_import_title(base_title, |candidate| {
            let key = candidate.trim().to_lowercase();
            titles.contains(&key)
                || storage_names
                    .contains(&safe_name(candidate, "presentation").to_ascii_lowercase())
        });
        let slug = playlist_slug(&title);
        let id = unique_copy_id(
            if slug.is_empty() {
                "presentation"
            } else {
                &slug
            },
            &used_ids,
        );
        return (title, id);
    }
    let mut suffix = 1;
    loop {
        let title = if suffix == 1 {
            base_title.to_string()
        } else {
            format!("{base_title} {suffix}")
        };
        suffix += 1;
        if titles.contains(&title.to_lowercase()) {
            continue;
        }
        let slug = playlist_slug(&title);
        let item_id = unique_copy_id(
            if slug.is_empty() {
                "presentation"
            } else {
                slug.as_str()
            },
            &used_ids,
        );
        if storage_names.contains(&safe_name(&title, &item_id).to_ascii_lowercase()) {
            continue;
        }
        return (title, item_id);
    }
}

fn validate_presentation_item_mutation_keys(
    mutation: &Map<String, Value>,
    operation: &Map<String, Value>,
    operation_type: &str,
) -> Result<(), String> {
    let allowed_outer = ["type", "itemId", "operation"];
    if let Some(key) = mutation
        .keys()
        .find(|key| !allowed_outer.contains(&key.as_str()))
    {
        return Err(format!(
            "Unsupported presentation item mutation field '{key}'."
        ));
    }
    let allowed_operation = match operation_type {
        "setSlideDocument" => &["type", "slides", "title", "expectedSlides"][..],
        "setTitle" => &["type", "title"][..],
        "setPresentationSetting" => &["type", "field", "value"][..],
        "setSlideShortcut" => &["type", "slideId", "shortcut", "replaceSlideId"][..],
        "setSlideName" => &["type", "slideId", "name"][..],
        "setSlideNotes" => &["type", "slideId", "notes"][..],
        "setTimeline" => &["type", "timeline"][..],
        "setOperatorNotes" => &["type", "operatorNotes"][..],
        "setSlideTimer" => &["type", "expected", "completion"][..],
        "setDestination" => &["type", "destination"][..],
        "setTransition" => &["type", "slideId", "slideIds", "transition"][..],
        "setSlideContents" => &["type", "changes"][..],
        "setSlideEnabled" => &["type", "slideId", "enabled"][..],
        "setSlidesEnabled" => &["type", "slideIds", "enabled"][..],
        "setSlideMedia" => &["type", "slideId", "mediaId", "backgroundOnly"][..],
        "setSlideTheme" => &["type", "slideId", "assignment"][..],
        "setSlidesTheme" => &["type", "slideIds", "assignment", "expectedSlides"][..],
        "setSlideGroup" => &["type", "slideId", "groupId"][..],
        "setLocalSlideGroup" => &["type", "slideId", "groupId", "name", "color"][..],
        "setSlidesGroup" => &["type", "slideIds", "groupId"][..],
        "ungroupSlide" => &["type", "slideId"][..],
        "setSlidesLabel" => &["type", "slideIds", "label"][..],
        "splitSlide" => &[
            "type",
            "slideId",
            "beforeContent",
            "afterContent",
            "newSlideId",
        ][..],
        "mergeSlides" => &["type", "keepSlideId", "removeSlideId", "content"][..],
        "pasteSlide" => &["type", "afterSlideId", "slide"][..],
        "pasteSlides" => &["type", "afterSlideId", "slides", "newSlideIds"][..],
        "insertBlankSlide" => &["type", "afterSlideId", "newSlideId"][..],
        "insertMediaSlide" => &["type", "beforeSlideId", "mediaId"][..],
        "insertMediaSlides" => &["type", "slideId", "placement", "mediaIds", "newSlideIds"][..],
        "reorderSlide" => &["type", "slideId", "targetIndex"][..],
        "reorderSlides" => &["type", "slideIds", "targetIndex"][..],
        "deleteSlide" => &["type", "slideId"][..],
        "deleteSlides" => &["type", "slideIds"][..],
        _ => return Err("Unsupported presentation item mutation operation.".to_string()),
    };
    if let Some(key) = operation
        .keys()
        .find(|key| !allowed_operation.contains(&key.as_str()))
    {
        return Err(format!(
            "Unsupported presentation item mutation operation field '{key}'."
        ));
    }
    Ok(())
}

/// Runs a mutation of one presentation and answers only the saved presentation where it can.
pub fn mutate_presentation_item_record(
    path: &Path,
    mutation: &Value,
) -> Result<PresentationItemMutation, String> {
    let mutation = mutation
        .as_object()
        .ok_or("Presentation library mutation must be an object.")?;
    let operation = mutation
        .get("type")
        .and_then(Value::as_str)
        .ok_or("Presentation library mutation type is required.")?;
    mutate_presentation_record(path, mutation, operation)
}

fn mutate_presentation_record(
    path: &Path,
    mutation: &Map<String, Value>,
    operation: &str,
) -> Result<PresentationItemMutation, String> {
    if operation == "mutateItem" {
        mutate_presentation_item(path, shared_workspace(path)?, mutation)
    } else if ARRANGEMENT_OPERATIONS.contains(&operation) {
        mutate_presentation_arrangement(path, shared_workspace(path)?, mutation, operation)
    } else {
        Err("Only mutations of one presentation answer with a record.".into())
    }
}

/// Saves one changed presentation, `next_item` at `index` of `workspace`, as a whole-workspace save of the library
/// (and of `lastUsedPresentationThemeId` when a theme was picked) would, but validates and writes only that record.
fn save_presentation_item(
    path: &Path,
    workspace: WorkspaceDocument,
    index: usize,
    next_item: Value,
    assignment: Option<Value>,
) -> Result<PresentationRecord, String> {
    let folder = workspace_folder(path)?;
    let document = workspace.fields();
    let themes = workspace.collection("themes");
    let previous_item = workspace
        .presentations()
        .get(index)
        .map(|item| &**item)
        .ok_or("Presentation item mutation item was not found.")?;
    if previous_item["id"] != next_item["id"] {
        return Err("A presentation edit cannot change the presentation id.".into());
    }
    // Besides the themes, the theme refresh and the slide transitions read only these keys.
    let mut next: Map<String, Value> = [
        "lastUsedPresentationThemeId",
        "recentPresentationThemeIds",
        "slideTransition",
    ]
    .iter()
    .filter_map(|key| Some((key.to_string(), document.get(*key)?.clone())))
    .collect();
    if let Some(choice) = &assignment {
        next.insert("lastUsedPresentationThemeId".into(), choice.clone());
    }
    let mut item = next_item;
    content_themes::refresh_one(&**themes, previous_item, &mut item, &mut next)?;
    if let Some(choice) = assignment {
        next.insert("lastUsedPresentationThemeId".into(), choice.clone());
        if let Some(id) = choice.as_str() {
            if content_themes::layout_in(&**themes, id).is_some() {
                content_themes::remember_recent(&mut next, id);
            }
        }
    }
    validate_slide_transitions(&next, &[&item])?;
    crate::native_compositor::validate_object_links(&item)?;
    validate_workspace_charts(path, &item)?;
    let mut metadata = Map::new();
    metadata.insert("updatedAt".into(), json!(Utc::now().to_rfc3339()));
    for key in ["lastUsedPresentationThemeId", "recentPresentationThemeIds"] {
        if next.get(key) != document.get(key) {
            metadata.insert(key.into(), next.remove(key).unwrap_or(Value::Null));
        }
    }
    map_managed_references(&mut item, Some("library"), &mut |value| {
        store_managed_reference(folder, value)
    })?;
    drop(workspace);
    let stamp = DatabaseStamp::read(path)?;
    let mut connection = storage::open(path, true)?;
    let transaction = storage::begin(&mut connection)?;
    storage::write_presentation(&transaction, &item, &metadata)?;
    storage::commit(transaction)?;
    map_managed_references(&mut item, Some("library"), &mut |value| {
        resolve_managed_reference(folder, value)
    })?;
    let record = PresentationRecord {
        index,
        item: item.clone(),
        keys: metadata.clone(),
    };
    advance_cached_document(path, &stamp, stamp.after_own_commit(path)?, |document| {
        document.set_presentation(index, item);
        for (key, value) in metadata {
            document.set_key(&key, value)?;
        }
        Ok(())
    });
    Ok(record)
}

fn mutate_presentation_item(
    path: &Path,
    workspace: WorkspaceDocument,
    mutation: &Map<String, Value>,
) -> Result<PresentationItemMutation, String> {
    // Every key but the record collections, which come from the records.
    let document = workspace.fields();
    let library = workspace.presentations();
    let item_id = required_mutation_string(
        mutation,
        "itemId",
        "Presentation item mutation item id is required.",
    )?;
    let item_index = library
        .iter()
        .position(|item| item.get("id").and_then(Value::as_str) == Some(item_id))
        .ok_or_else(|| "Presentation item mutation item was not found.".to_string())?;
    let operation = mutation
        .get("operation")
        .and_then(Value::as_object)
        .ok_or_else(|| "Presentation item mutation operation is required.".to_string())?;
    let operation_type = operation
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "Presentation item mutation operation type is required.".to_string())?;
    validate_presentation_item_mutation_keys(mutation, operation, operation_type)?;
    let original_item = library
        .get(item_index)
        .map(|item| (**item).clone())
        .ok_or_else(|| "Presentation item mutation item was not found.".to_string())?;
    let mut next_item = original_item.clone();
    if matches!(
        operation_type,
        "setSlideContents" | "splitSlide" | "mergeSlides"
    ) {
        if let Some(slides) = next_item.get_mut("slides").and_then(Value::as_array_mut) {
            for slide in slides {
                let id = slide.get("id").and_then(Value::as_str);
                let targeted = if operation_type == "setSlideContents" {
                    operation
                        .get("changes")
                        .and_then(Value::as_array)
                        .is_some_and(|changes| {
                            changes.iter().any(|change| {
                                change.get("slideId").and_then(Value::as_str) == id
                                    && change.get("content") != slide.get("content")
                            })
                        })
                } else {
                    ["slideId", "keepSlideId", "removeSlideId"]
                        .iter()
                        .any(|key| {
                            operation
                                .get(*key)
                                .and_then(Value::as_str)
                                .is_some_and(|target| Some(target) == id)
                        })
                };
                if !targeted {
                    continue;
                }
                let theme = crate::authoring::slide_theme_from_document(
                    &**workspace.collection("themes"),
                    slide,
                )
                .cloned();
                slide_text_edit::prepare(slide, theme);
            }
        }
    }
    if let Some(expected) = operation.get("expectedSlides") {
        if !expected.is_array() || next_item.get("slides") != Some(expected) {
            return Err("Presentation slides changed since the theme edit.".into());
        }
    }
    let mut created_slide_id = None;
    let mut selected_slide_id = None;

    match operation_type {
        "setTimeline" => {
            let timeline = operation.get("timeline").ok_or("Timeline is required.")?;
            crate::native_timeline::validate(timeline, &next_item["slides"])?;
            crate::native_timeline::validate_occurrences(timeline, &next_item)?;
            crate::native_timeline::validate_soundtrack(
                timeline,
                workspace.collection("media").iter().map(|media| &**media),
            )?;
            next_item
                .as_object_mut()
                .ok_or("Presentation must be an object.")?
                .insert("timeline".to_string(), timeline.clone());
        }
        "setSlideDocument" => {
            let title =
                if operation.contains_key("expectedSlides") && !operation.contains_key("title") {
                    None
                } else {
                    Some(required_mutation_string(
                        operation,
                        "title",
                        "Presentation title is required.",
                    )?)
                };
            let slides = operation
                .get("slides")
                .and_then(Value::as_array)
                .ok_or_else(|| "Presentation slides must be an array.".to_string())?;
            let mut ids = std::collections::HashSet::new();
            for slide in slides {
                crate::native_automation::validate_slide_completion(slide)?;
                validate_slide_media_settings(slide, workspace.collection("media"))?;
                let id = slide
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| "Presentation slide id is required.".to_string())?;
                if !ids.insert(id) {
                    return Err("Presentation slide ids must be unique.".to_string());
                }
                if slide.get("notes").is_some_and(|notes| !notes.is_string()) {
                    return Err("Slide notes must be a string.".to_string());
                }
                if let Some(runs) = slide.get("notesRuns") {
                    let runs = runs
                        .as_array()
                        .ok_or_else(|| "Slide notes runs must be an array.".to_string())?;
                    if runs
                        .iter()
                        .any(|run| !run.get("text").is_some_and(Value::is_string))
                    {
                        return Err("Slide notes run text must be a string.".to_string());
                    }
                }
                validate_content_runs(slide)?;
                if let Some(layers) = slide.get("layers") {
                    let layers = layers
                        .as_array()
                        .ok_or_else(|| "Slide layers must be an array.".to_string())?;
                    let mut layer_ids = std::collections::HashSet::new();
                    for layer in layers {
                        if let Some(source) = layer.get("ndiSource") {
                            let source = serde_json::from_value(source.clone())
                                .map_err(|error| format!("Invalid NDI source: {error}"))?;
                            crate::ndi_input::validate_source(&source)?;
                        }
                        let id = layer
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| "Slide layer id is required.".to_string())?;
                        if !layer_ids.insert(id) {
                            return Err("Slide layer ids must be unique.".to_string());
                        }
                    }
                }
            }
            set_presentation_item_slides(&mut next_item, slides.clone())?;
            if let Some(title) = title {
                next_item
                    .as_object_mut()
                    .ok_or_else(|| "Presentation must be an object.".to_string())?
                    .insert("title".to_string(), json!(title));
            }
            normalize_presentation_item_groups(&mut next_item);
        }
        "setTransition" => {
            let transition = operation
                .get("transition")
                .ok_or("Transition is required; use null to remove it.")?;
            if !transition.is_null() {
                crate::native_transitions::validate(transition)?;
            }
            if operation.contains_key("slideIds") {
                if operation.contains_key("slideId") {
                    return Err("Specify either slideId or slideIds for a transition.".into());
                }
                let mut slides = presentation_item_slides(&next_item)?;
                for index in slide_mutation_indices(&slides, operation)? {
                    set_presentation_transition(&mut slides[index], transition)?;
                }
                set_presentation_item_slides(&mut next_item, slides)?;
            } else {
                // Without a slide id the transition applies to the whole presentation.
                let target = match operation.get("slideId") {
                    Some(slide_id) => next_item["slides"]
                        .as_array_mut()
                        .and_then(|slides| {
                            slides
                                .iter_mut()
                                .find(|slide| slide.get("id") == Some(slide_id))
                        })
                        .ok_or("Transition slide was not found.")?,
                    None => &mut next_item,
                };
                set_presentation_transition(target, transition)?;
            }
        }
        "setPresentationSetting" => {
            let field = required_mutation_string(
                operation,
                "field",
                "Presentation setting field is required.",
            )?;
            let value = operation
                .get("value")
                .ok_or("Presentation setting value is required.")?;
            crate::presentation_settings::patch(&mut next_item, field, value)?;
        }
        "setSlideShortcut" => {
            apply_slide_shortcut(&mut next_item, operation)?;
        }
        "setTitle" => {
            let title = required_mutation_string(
                operation,
                "title",
                "Presentation item title is required.",
            )?;
            for owner in value_array(document, "libraries")? {
                let ids = owner["itemIds"]
                    .as_array()
                    .ok_or("Missing library item IDs.")?;
                if ids.iter().any(|id| id == item_id)
                    && library.iter().any(|other| {
                        other["id"] != item_id
                            && ids.contains(&other["id"])
                            && other["title"].as_str().is_some_and(|name| {
                                name.trim().to_lowercase() == title.trim().to_lowercase()
                            })
                    })
                {
                    return Err(
                        "A presentation with this name already exists in this library.".into(),
                    );
                }
            }
            if next_item.get("title").and_then(Value::as_str) != Some(title) {
                next_item
                    .as_object_mut()
                    .ok_or_else(|| "Presentation item must be an object.".to_string())?
                    .insert("title".to_string(), json!(title));
            }
        }
        "setSlideTimer" => crate::authoring::apply_slide_timer(&mut next_item, operation)?,
        "setDestination" => {
            set_presentation_destination(&mut next_item, &operation["destination"])?;
        }
        "setOperatorNotes" => {
            let operator_notes = mutation_string(
                operation,
                "operatorNotes",
                "Presentation item operator notes must be a string.",
            )?
            .trim()
            .to_string();
            let current_notes = next_item
                .get("operatorNotes")
                .filter(|value| !value.is_null())
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            if operator_notes != current_notes {
                next_item
                    .as_object_mut()
                    .ok_or_else(|| "Presentation item must be an object.".to_string())?
                    .insert("operatorNotes".to_string(), json!(operator_notes));
            }
        }
        "setSlideContents" => {
            let changes = operation
                .get("changes")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    "Presentation slide content changes must be an array.".to_string()
                })?;
            if changes.is_empty() {
                return Ok(PresentationItemMutation::default());
            }
            let slides = presentation_item_slides(&next_item)?;
            let slide_ids = presentation_slide_ids(&slides)?;
            let mut parsed_changes = Vec::with_capacity(changes.len());
            let mut change_ids = HashSet::with_capacity(changes.len());
            for change in changes {
                let change = change.as_object().ok_or_else(|| {
                    "Presentation slide content changes must be objects.".to_string()
                })?;
                if let Some(key) = change
                    .keys()
                    .find(|key| !["slideId", "content"].contains(&key.as_str()))
                {
                    return Err(format!(
                        "Unsupported presentation slide content change field '{key}'."
                    ));
                }
                let slide_id = required_mutation_string(
                    change,
                    "slideId",
                    "Presentation slide content slide id is required.",
                )?;
                if !slide_ids.contains(slide_id) {
                    return Err(format!("Presentation slide '{slide_id}' was not found."));
                }
                if !change_ids.insert(slide_id.to_string()) {
                    return Err(format!(
                        "Presentation slide content change '{slide_id}' was provided more than once."
                    ));
                }
                let content = mutation_string(
                    change,
                    "content",
                    "Presentation slide content must be a string.",
                )?;
                parsed_changes.push((slide_id.to_string(), content.to_string()));
            }

            let mut next_slides = slides;
            for (slide_id, content) in parsed_changes {
                let slide = next_slides
                    .iter_mut()
                    .find(|slide| {
                        slide.get("id").and_then(Value::as_str) == Some(slide_id.as_str())
                    })
                    .ok_or_else(|| format!("Presentation slide '{slide_id}' was not found."))?;
                let slide_object = slide
                    .as_object_mut()
                    .ok_or_else(|| "Presentation slides must be objects.".to_string())?;
                let current_content = slide_object
                    .get("content")
                    .filter(|value| !value.is_null())
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if current_content != content {
                    set_slide_content(slide_object, &content);
                }
            }
            set_presentation_item_slides(&mut next_item, next_slides)?;
            normalize_presentation_item_groups(&mut next_item);
        }
        "setSlideName" | "setSlideNotes" => {
            let (field, value) = if operation_type == "setSlideName" {
                let name =
                    required_mutation_string(operation, "name", "Slide name is required.")?.trim();
                if name.is_empty() {
                    return Err("Slide name is required.".into());
                }
                ("name", name)
            } else {
                (
                    "notes",
                    mutation_string(operation, "notes", "Slide notes must be a string.")?,
                )
            };
            let slide_id = required_mutation_string(operation, "slideId", "Slide id is required.")?;
            let mut slides = presentation_item_slides(&next_item)?;
            let slide = slides
                .iter_mut()
                .find(|slide| slide["id"] == slide_id)
                .ok_or("The authoring slide was removed.")?;
            slide[field] = json!(value);
            set_presentation_item_slides(&mut next_item, slides)?;
        }
        "setSlideEnabled" | "setSlidesEnabled" => {
            let enabled = operation
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| "Presentation slide enabled state must be a boolean.".to_string())?;
            let mut slides = presentation_item_slides(&next_item)?;
            for index in slide_mutation_indices(&slides, operation)? {
                let slide = slides[index]
                    .as_object_mut()
                    .ok_or("Presentation slides must be objects.")?;
                if enabled {
                    slide.remove("disabled");
                } else {
                    slide.insert("disabled".into(), json!(true));
                }
            }
            set_presentation_item_slides(&mut next_item, slides)?;
            normalize_presentation_item_groups(&mut next_item);
        }
        "setSlideMedia" | "insertMediaSlide" | "insertMediaSlides" => {
            created_slide_id =
                apply_presentation_media_edit(workspace.keys(), &mut next_item, operation)?;
        }
        "setSlideTheme" | "setSlidesTheme" => {
            apply_presentation_slide_theme(workspace.keys(), &mut next_item, operation)?;
        }
        "setSlideGroup" | "setLocalSlideGroup" | "setSlidesGroup" | "ungroupSlide" => {
            apply_presentation_slide_group(&mut next_item, operation)?;
        }
        "setSlidesLabel" => {
            let label = parse_slide_label(operation.get("label"))?;
            let mut slides = presentation_item_slides(&next_item)?;
            for index in slide_mutation_indices(&slides, operation)? {
                let slide = slides[index]
                    .as_object_mut()
                    .ok_or("Presentation slides must be objects.")?;
                slide.remove("label");
                slide.remove("labelColor");
                // Imported ProPresenter actions can also carry the old label.
                if let Some(actions) = slide.get_mut("actions").and_then(Value::as_array_mut) {
                    for action in actions
                        .iter_mut()
                        .filter(|action| action["type"] == "presentation-slide")
                    {
                        if let Some(details) = action["details"].as_object_mut() {
                            details.remove("label");
                            details.remove("labelColor");
                        }
                    }
                }
                if let Some((name, color)) = label {
                    slide.insert("label".into(), json!(name));
                    slide.insert("labelColor".into(), json!(color));
                }
            }
            set_presentation_item_slides(&mut next_item, slides)?;
        }
        "splitSlide" => {
            let slide_id = required_mutation_string(
                operation,
                "slideId",
                "Presentation slide split slide id is required.",
            )?;
            let before_content = mutation_string(
                operation,
                "beforeContent",
                "Presentation slide split before content must be a string.",
            )?;
            let after_content = mutation_string(
                operation,
                "afterContent",
                "Presentation slide split after content must be a string.",
            )?;
            let mut slides = presentation_item_slides(&next_item)?;
            let new_id = if operation.contains_key("newSlideId") {
                required_mutation_string(operation, "newSlideId", "New slide id is required.")?
                    .to_string()
            } else {
                next_presentation_slide_id(&slides, &format!("{slide_id}-line"))?
            };
            split_presentation_slide(
                &mut slides,
                slide_id,
                &new_id,
                before_content,
                after_content,
            )?;
            set_presentation_item_slides(&mut next_item, slides)?;
            normalize_presentation_item_groups(&mut next_item);
            created_slide_id = Some(new_id.clone());
            selected_slide_id = Some(new_id);
        }
        "mergeSlides" => {
            let keep_slide_id = required_mutation_string(
                operation,
                "keepSlideId",
                "Presentation slide merge keep slide id is required.",
            )?;
            let remove_slide_id = required_mutation_string(
                operation,
                "removeSlideId",
                "Presentation slide merge remove slide id is required.",
            )?;
            if keep_slide_id == remove_slide_id {
                return Err("Presentation slide merge requires two different slides.".to_string());
            }
            let content = mutation_string(
                operation,
                "content",
                "Presentation slide merge content must be a string.",
            )?;
            let mut slides = presentation_item_slides(&next_item)?;
            let keep_index = find_presentation_slide_index(&slides, keep_slide_id)?;
            let remove_index = find_presentation_slide_index(&slides, remove_slide_id)?;
            if keep_index.abs_diff(remove_index) != 1 {
                return Err("Presentation slide merge targets must be adjacent.".to_string());
            }
            let keep_group = effective_slide_group_id(&slides, keep_index);
            let remove_group = effective_slide_group_id(&slides, remove_index);
            if keep_group.is_none() || keep_group != remove_group {
                return Err("Presentation slides do not share a mergeable group.".to_string());
            }
            if crate::slide_composition::merge_conflict(&slides[keep_index], &slides[remove_index])
            {
                return Err("Slides contain different objects, notes or actions. Resolve the differences in Edit before merging.".to_string());
            }
            if remove_index < keep_index && slides[keep_index].get("groupId").is_none() {
                let group = slides[remove_index].get("groupId").cloned();
                let section = slides[remove_index].get("sectionId").cloned();
                if let Some(object) = slides[keep_index].as_object_mut() {
                    if let Some(group) = group {
                        object.insert("groupId".to_string(), group);
                    }
                    if let Some(section) = section {
                        object.insert("sectionId".to_string(), section);
                    }
                }
            }
            slides[keep_index] =
                slide_text_edit::merge(&slides[keep_index], &slides[remove_index], content);
            slides.remove(remove_index);
            set_presentation_item_slides(&mut next_item, slides)?;
            normalize_presentation_item_groups(&mut next_item);
            selected_slide_id = Some(keep_slide_id.to_string());
        }
        "pasteSlide" | "pasteSlides" => {
            created_slide_id = Some(apply_presentation_slide_paste(&mut next_item, operation)?);
        }
        "insertBlankSlide" => {
            created_slide_id = Some(insert_blank_slide(
                workspace.keys(),
                &mut next_item,
                operation,
            )?);
        }
        "reorderSlide" | "reorderSlides" => {
            let target_index = mutation_index(
                operation,
                "targetIndex",
                "Presentation slide reorder target index is required.",
            )?;
            let slides = presentation_item_slides(&next_item)?;
            let sources = slide_mutation_indices(&slides, operation)?;
            let next_index = target_index.clamp(0, (slides.len() - sources.len()) as i64) as usize;
            set_presentation_item_slides(
                &mut next_item,
                reordered_slides(slides, &sources, next_index),
            )?;
            normalize_presentation_item_groups(&mut next_item);
        }
        "deleteSlide" | "deleteSlides" => {
            apply_presentation_slide_deletion(&mut next_item, operation)?;
        }
        _ => return Err("Unsupported presentation item mutation operation.".to_string()),
    }

    let remembers_assignment = !matches!(operation_type, "setSlideTheme" | "setSlidesTheme")
        || document.get("lastUsedPresentationThemeId") == operation.get("assignment");
    if next_item == original_item && remembers_assignment {
        return Ok(PresentationItemMutation::default());
    }
    let assignment = matches!(operation_type, "setSlideTheme" | "setSlidesTheme")
        .then(|| operation["assignment"].clone());
    let record = save_presentation_item(path, workspace, item_index, next_item, assignment)?;
    Ok(PresentationItemMutation {
        record: Some(record),
        created_slide_id,
        selected_slide_id,
        ..Default::default()
    })
}

fn find_visual_media<'a>(media: &'a [Value], id: &str) -> Result<&'a Value, String> {
    media
        .iter()
        .find(|entry| {
            entry["id"] == id && matches!(entry["type"].as_str(), Some("image" | "video"))
        })
        .ok_or_else(|| format!("Presentation media '{id}' was not found."))
}

fn validate_slide_media_settings(
    slide: &Value,
    media: &[std::sync::Arc<Value>],
) -> Result<(), String> {
    let Some(settings) = slide.get("mediaBackgroundSettings") else {
        return Ok(());
    };
    let fields = settings
        .as_object()
        .ok_or("Slide media settings must be an object.")?;
    if let Some(key) = fields
        .keys()
        .find(|key| !crate::output_scene::SLIDE_MEDIA_FIELDS.contains(&key.as_str()))
    {
        return Err(format!("Unsupported slide media setting '{key}'."));
    }
    // The library may no longer hold the media of a slide.
    if let Some(asset) = slide["mediaBackgroundId"].as_str().and_then(|id| {
        media
            .iter()
            .find(|asset| crate::media_matches_id(asset, id))
    }) {
        let mut settings = settings.clone();
        settings["type"] = asset["type"].clone();
        validate_media_runtime_settings(&settings)?;
    }
    crate::media_action_playback(settings)?;
    Ok(())
}

/// The media layer holds one picture, and a media action would replace the connected media on a take.
fn remove_visual_media_actions(document: &Map<String, Value>, slide: &mut Value) {
    let Some(actions) = slide.get_mut("actions").and_then(Value::as_array_mut) else {
        return;
    };
    actions.retain(|action| {
        let target = action["targetId"].as_str().filter(|id| !id.is_empty());
        let kind = document
            .get("media")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|asset| {
                target.is_some_and(|target| asset["id"] == target || asset["sourceId"] == target)
            })
            .map_or(&action["details"]["mediaType"], |asset| &asset["type"]);
        action["type"] != "media" || !matches!(kind.as_str(), Some("image" | "video"))
    });
}

// The editor previews these edits with the same rules the workspace uses when saving.
pub(crate) fn apply_presentation_media_edit(
    document: &Map<String, Value>,
    item: &mut Value,
    operation: &Map<String, Value>,
) -> Result<Option<String>, String> {
    let operation_type = operation
        .get("type")
        .and_then(Value::as_str)
        .ok_or("Presentation media operation is required.")?;
    let mut created_slide_id = None;
    match operation_type {
        "setSlideMedia" => {
            if !operation.contains_key("mediaId") {
                return Err("Presentation slide media id is required.".to_string());
            }
            let slide_id = required_mutation_string(
                operation,
                "slideId",
                "Presentation slide media slide id is required.",
            )?;
            let background_only = match operation.get("backgroundOnly") {
                None => false,
                Some(Value::Bool(value)) => *value,
                Some(_) => {
                    return Err("Presentation slide backgroundOnly must be a boolean.".into())
                }
            };
            let library = document
                .get("media")
                .and_then(Value::as_array)
                .ok_or("Workspace media must be an array.")?;
            let media = match operation.get("mediaId") {
                Some(Value::Null) => None,
                None => {
                    return Err(
                        "Presentation slide media id must be a non-empty string or null."
                            .to_string(),
                    )
                }
                Some(Value::String(value)) if !value.trim().is_empty() => {
                    Some(find_visual_media(library, value.trim())?)
                }
                Some(_) => {
                    return Err(
                        "Presentation slide media id must be a non-empty string or null."
                            .to_string(),
                    )
                }
            };
            let mut slides = presentation_item_slides(item)?;
            let slide_index = find_presentation_slide_index(&slides, slide_id)?;
            let slide = slides
                .get_mut(slide_index)
                .ok_or_else(|| "Presentation slide was not found.".to_string())?;
            crate::output_scene::connect_slide_media(slide, library, media);
            if media.is_some() {
                remove_visual_media_actions(document, slide);
            }
            let slide_object = slide
                .as_object_mut()
                .ok_or_else(|| "Presentation slides must be objects.".to_string())?;
            if background_only && slide_object.contains_key("mediaBackgroundId") {
                slide_object.insert("mediaBackgroundOnly".to_string(), json!(true));
            } else {
                slide_object.remove("mediaBackgroundOnly");
            }
            set_presentation_item_slides(item, slides)?;
            normalize_presentation_item_groups(item);
        }
        "insertMediaSlide" | "insertMediaSlides" => {
            let batch = operation_type == "insertMediaSlides";
            let media_ids = if !batch {
                vec![required_mutation_string(
                    operation,
                    "mediaId",
                    "Presentation media slide media id is required.",
                )?]
            } else {
                operation
                    .get("mediaIds")
                    .and_then(Value::as_array)
                    .filter(|ids| !ids.is_empty())
                    .ok_or("Presentation media slide ids must be a non-empty array.")?
                    .iter()
                    .map(|id| {
                        id.as_str()
                            .map(str::trim)
                            .filter(|id| !id.is_empty())
                            .ok_or("Presentation media slide ids must be non-empty strings.")
                    })
                    .collect::<Result<Vec<_>, _>>()?
            };
            let media = document
                .get("media")
                .and_then(Value::as_array)
                .ok_or("Workspace media must be an array.")?;
            let assets = media_ids
                .iter()
                .map(|id| find_visual_media(media, id))
                .collect::<Result<Vec<_>, _>>()?;
            let mut slides = presentation_item_slides(item)?;
            let (insert_index, group) = if batch {
                let slide_id = required_mutation_string(
                    operation,
                    "slideId",
                    "Presentation media target slide id is required.",
                )?;
                let anchor = find_presentation_slide_index(&slides, slide_id)?;
                let after = match operation.get("placement").and_then(Value::as_str) {
                    Some("before") => false,
                    Some("after") => true,
                    _ => return Err("Presentation media placement must be before or after.".into()),
                };
                let group = slides[..=anchor]
                    .iter()
                    .rev()
                    .find_map(crate::output_arrangement::slide_group_id);
                (anchor + usize::from(after), group)
            } else {
                (
                    optional_slide_insert_before_index(&slides, operation, "beforeSlideId")?,
                    None,
                )
            };
            let new_ids = if operation.contains_key("newSlideIds") {
                let requested = required_mutation_string_array(
                    operation,
                    "newSlideIds",
                    "New presentation slide ids are required.",
                )?;
                let mut used = presentation_slide_ids(&slides)?;
                if requested.len() != media_ids.len()
                    || requested.iter().any(|id| !used.insert(id.clone()))
                {
                    return Err("Each media slide requires a unique new slide id.".into());
                }
                Some(requested)
            } else {
                None
            };
            for (offset, asset) in assets.into_iter().enumerate() {
                let new_id = match &new_ids {
                    Some(ids) => ids[offset].clone(),
                    None => next_presentation_slide_id(&slides, "media")?,
                };
                let mut slide = json!({ "id": &new_id, "content": "" });
                crate::output_scene::connect_slide_media(&mut slide, media, Some(asset));
                if let Some(group) = &group {
                    slide["groupId"] = json!(group);
                }
                crate::presentation_settings::apply_defaults(item, &mut slide)?;
                content_themes::apply_insertion_theme(document, &slides, insert_index, &mut slide)?;
                content_themes::clear_visuals(&mut slide);
                slides.insert(insert_index + offset, slide);
                created_slide_id.get_or_insert(new_id);
            }
            set_presentation_item_slides(item, slides)?;
            normalize_presentation_item_groups(item);
        }
        _ => return Err("Unsupported presentation media operation.".into()),
    }
    Ok(created_slide_id)
}

pub(crate) fn apply_presentation_slide_theme(
    document: &Map<String, Value>,
    item: &mut Value,
    operation: &Map<String, Value>,
) -> Result<(), String> {
    let assignment =
        required_mutation_string(operation, "assignment", "Choose an available theme layout.")?;
    if content_themes::layout(document, assignment).is_none() {
        return Err("Choose an available theme layout.".into());
    }
    let mut slides = presentation_item_slides(item)?;
    for index in slide_mutation_indices(&slides, operation)? {
        content_themes::assign(document, &mut slides[index], assignment)?;
    }
    set_presentation_item_slides(item, slides)
}

pub(crate) fn apply_presentation_slide_paste(
    item: &mut Value,
    operation: &Map<String, Value>,
) -> Result<String, String> {
    let mut created_slide_id = None;
    if !operation.contains_key("afterSlideId") {
        return Err("Presentation slide paste anchor is required.".to_string());
    }
    let mut slides = presentation_item_slides(item)?;
    let insert_index = match operation.get("afterSlideId") {
        Some(Value::Null) => 0,
        Some(Value::String(value)) if !value.trim().is_empty() => {
            find_presentation_slide_index(&slides, value.trim())? + 1
        }
        _ => {
            return Err(
                "Presentation slide paste anchor must be a non-empty string or null.".to_string(),
            )
        }
    };
    let pasted = if operation.get("type").and_then(Value::as_str) == Some("pasteSlide") {
        std::slice::from_ref(
            operation
                .get("slide")
                .ok_or("Presentation pasted slide is required.")?,
        )
    } else {
        operation
            .get("slides")
            .and_then(Value::as_array)
            .filter(|slides| !slides.is_empty())
            .ok_or("Presentation pasted slides must be a non-empty array.")?
            .as_slice()
    };
    let new_ids = if operation.contains_key("newSlideIds") {
        let requested = required_mutation_string_array(
            operation,
            "newSlideIds",
            "New presentation slide ids are required.",
        )?;
        let mut used = presentation_slide_ids(&slides)?;
        if requested.len() != pasted.len() || requested.iter().any(|id| !used.insert(id.clone())) {
            return Err("Each pasted slide requires a unique new slide id.".into());
        }
        Some(requested)
    } else {
        None
    };
    for (offset, source) in pasted.iter().enumerate() {
        let mut slide = source
            .as_object()
            .cloned()
            .ok_or("Presentation pasted slide must be an object.")?;
        let source_id =
            required_mutation_string(&slide, "id", "Presentation pasted slide id is required.")?;
        let new_id = match &new_ids {
            Some(ids) => ids[offset].clone(),
            None => next_presentation_slide_id(&slides, source_id)?,
        };
        slide.insert("id".into(), json!(&new_id));
        slide.remove("shortcut");
        slides.insert(insert_index + offset, Value::Object(slide));
        if offset == 0 {
            created_slide_id = Some(new_id);
        }
    }
    set_presentation_item_slides(item, slides)?;
    normalize_presentation_item_groups(item);
    created_slide_id.ok_or_else(|| "No presentation slides were pasted.".into())
}

fn validate_group_color(color: &str) -> Result<(), String> {
    if color == "transparent"
        || (matches!(color.len(), 7 | 9)
            && color.starts_with('#')
            && color[1..].bytes().all(|b| b.is_ascii_hexdigit()))
    {
        Ok(())
    } else {
        Err("Group color must be a hex color or transparent.".into())
    }
}

fn local_group_details<'a>(
    group: Option<&str>,
    fields: &'a Map<String, Value>,
) -> Result<(&'a str, &'a str), String> {
    let id = group
        .and_then(|id| id.strip_prefix("local:"))
        .ok_or("Local group ID is required.")?;
    uuid::Uuid::parse_str(id).map_err(|_| "Local group ID must contain a UUID.")?;
    let name = required_mutation_string(fields, "name", "Local group name is required.")?;
    let color = required_mutation_string(fields, "color", "Local group color is required.")?;
    validate_group_color(color)?;
    Ok((name, color))
}

pub(crate) fn apply_presentation_slide_group(
    item: &mut Value,
    operation: &Map<String, Value>,
) -> Result<(), String> {
    let group = match operation.get("groupId") {
        Some(Value::Null) => Some(NO_GROUP),
        Some(Value::String(value)) if !value.trim().is_empty() => Some(value.trim()),
        Some(_) => {
            return Err("Presentation slide group id must be a non-empty string or null.".into())
        }
        None if operation.get("type").and_then(Value::as_str) == Some("ungroupSlide") => None,
        None => return Err("Presentation slide group id is required.".into()),
    };
    let local = if operation.get("type").and_then(Value::as_str) == Some("setLocalSlideGroup") {
        let (name, color) = local_group_details(group, operation)?;
        Some((name, color))
    } else {
        if group.is_some_and(crate::output_arrangement::is_local_group) {
            return Err("Local groups require a name and color.".into());
        }
        None
    };
    let mut slides = presentation_item_slides(item)?;
    for index in slide_mutation_indices(&slides, operation)? {
        remove_repeated_imported_groups(&mut slides, index);
        let group = group.or_else(|| slide_group_id(&slides[index]).is_none().then_some(NO_GROUP));
        let slide = slides[index]
            .as_object_mut()
            .ok_or("Presentation slides must be objects.")?;
        if group.is_none_or(|group| {
            group == NO_GROUP || slide.get("groupId").and_then(Value::as_str) != Some(group)
        }) {
            slide.remove("groupName");
            slide.remove("groupColor");
        }
        if let Some((name, color)) = local {
            slide.insert("groupName".into(), json!(name));
            slide.insert("groupColor".into(), json!(color));
        }
        if let Some(group) = group {
            slide.insert("groupId".into(), json!(group));
        } else {
            slide.remove("groupId");
        }
    }
    set_presentation_item_slides(item, slides)?;
    normalize_presentation_item_groups(item);
    Ok(())
}

/// The section of each slide, and whether that section is the position of a slide without a group.
fn slide_sections(slides: &[Value]) -> Vec<(String, bool)> {
    (0..slides.len())
        .map(|index| {
            (
                crate::output_arrangement::slide_section_id(slides, index),
                effective_slide_group_id(slides, index).is_none(),
            )
        })
        .collect()
}

/// Arrangements name sections by group or slide position, so an edit that changes either must
/// rename them for the arrangement to keep its slides.
fn update_arrangement_sections(item: &mut Value, slides: &[Value]) -> Result<(), String> {
    let previous = presentation_item_slides(item)?;
    let before = slide_sections(&previous);
    let after = slide_sections(slides);
    if before == after
        && previous
            .iter()
            .zip(slides)
            .all(|(old, new)| old["id"] == new["id"])
    {
        return Ok(());
    }
    let mut arrangements = presentation_arrangements(item)?;
    if arrangements.is_empty() {
        return Ok(());
    }
    let mut origins: Vec<Option<&str>> = slides
        .iter()
        .map(|slide| {
            let index = previous.iter().position(|old| old["id"] == slide["id"])?;
            Some(before[index].0.as_str())
        })
        .collect();
    // A new slide without a group plays next to its neighbour.
    for index in 1..slides.len() {
        if origins[index].is_none() && after[index].1 {
            origins[index] = origins[index - 1];
        }
    }
    for index in (1..slides.len()).rev() {
        if origins[index - 1].is_none() && after[index - 1].1 {
            origins[index - 1] = origins[index];
        }
    }
    for arrangement in &mut arrangements {
        let old = arrangement_section_ids(arrangement)?;
        let starts: Option<Vec<usize>> = old
            .iter()
            .map(|id| before.iter().position(|(section, _)| section == id))
            .collect();
        // Dragging a slide without a group moves it here too, unless the arrangement has its own order.
        let follows_slides = starts.is_some_and(|starts| {
            starts.iter().any(|&index| before[index].1) && starts.is_sorted_by(|a, b| a < b)
        });
        let mut added_for = HashMap::new();
        let mut next: Vec<&String> = Vec::new();
        for id in &old {
            let Some((_, was_position)) = before.iter().find(|(section, _)| section == id) else {
                if !after
                    .iter()
                    .any(|(section, position)| *position && section == id)
                {
                    next.push(id);
                }
                continue;
            };
            let mut replacements: Vec<&String> = Vec::new();
            for (index, _) in origins
                .iter()
                .enumerate()
                .filter(|(_, origin)| **origin == Some(id.as_str()))
            {
                let (mut section, mut position) = (&after[index].0, after[index].1);
                // An explicit section still holds the slide after its group changes.
                if !was_position && slides[index]["sectionId"] == *id {
                    (section, position) = (id, false);
                }
                let keep = position
                    || section == id
                    || (!old.contains(section) && *added_for.entry(section).or_insert(id) == id);
                if keep && !replacements.contains(&section) {
                    replacements.push(section);
                }
            }
            if !was_position && !origins.contains(&Some(id.as_str())) {
                next.push(id);
            }
            next.extend(replacements);
        }
        if follows_slides {
            let start = |id: &String| after.iter().position(|(section, _)| section == id);
            if next.iter().all(|id| start(id).is_some()) {
                next.sort_by_key(|id| start(id));
            }
        }
        arrangement["sectionIds"] = json!(next);
    }
    item["arrangements"] = Value::Array(arrangements);
    Ok(())
}

fn remove_repeated_imported_groups(slides: &mut [Value], index: usize) {
    let Some(source) = slides[index]["sourceGroupId"]
        .as_str()
        .filter(|source| !source.is_empty())
        .map(str::to_owned)
    else {
        return;
    };
    let start = slides[..index]
        .iter()
        .rposition(|slide| slide["sourceGroupId"] != source)
        .map_or(0, |previous| previous + 1);
    // Older imports copied the source group fields to every slide in the run.
    // Orbit-authored boundaries have a group ID without an imported group name.
    for slide in slides[start + 1..]
        .iter_mut()
        .take_while(|slide| slide["sourceGroupId"] == source)
        .filter(|slide| {
            slide["groupName"].is_string()
                && !slide["groupId"]
                    .as_str()
                    .is_some_and(crate::output_arrangement::is_local_group)
        })
        .filter_map(Value::as_object_mut)
    {
        slide.remove("groupId");
        slide.remove("groupName");
        slide.remove("groupColor");
    }
}

pub(crate) fn apply_presentation_slide_deletion(
    item: &mut Value,
    operation: &Map<String, Value>,
) -> Result<(), String> {
    let mut slides = presentation_item_slides(item)?;
    for removed_index in slide_mutation_indices(&slides, operation)?
        .into_iter()
        .rev()
    {
        let removed_slide = slides
            .get(removed_index)
            .cloned()
            .ok_or_else(|| "Presentation slide was not found.".to_string())?;
        let removed_group_id = slide_group_id(&removed_slide);
        slides.remove(removed_index);
        if let Some((group, next_slide)) = removed_group_id.zip(
            slides
                .get_mut(removed_index)
                .filter(|slide| slide_group_id(slide).is_none()),
        ) {
            let next_object = next_slide
                .as_object_mut()
                .ok_or("Presentation slides must be objects.")?;
            next_object.insert("groupId".into(), json!(group));
            for key in ["groupName", "groupColor", "sectionId"] {
                if let Some(value) = removed_slide.get(key) {
                    next_object.insert(key.into(), value.clone());
                }
            }
        }
    }
    set_presentation_item_slides(item, slides)?;
    normalize_presentation_item_groups(item);
    Ok(())
}

fn presentation_item_slides(item: &Value) -> Result<Vec<Value>, String> {
    match item.get("slides") {
        None => Ok(Vec::new()),
        Some(Value::Array(slides)) => Ok(slides.clone()),
        Some(_) => Err("Presentation item slides must be an array.".to_string()),
    }
}

// The target is an index in the remaining list. The selected slides keep their master order.
pub fn reordered_slides(slides: Vec<Value>, sources: &[usize], target: usize) -> Vec<Value> {
    let (moved, mut remaining): (Vec<_>, Vec<_>) = slides
        .into_iter()
        .enumerate()
        .partition(|(index, _)| sources.binary_search(index).is_ok());
    remaining.splice(target..target, moved);
    remaining.into_iter().map(|(_, slide)| slide).collect()
}

pub(crate) fn apply_slide_shortcut(
    item: &mut Value,
    operation: &Map<String, Value>,
) -> Result<(), String> {
    let slide_id =
        required_mutation_string(operation, "slideId", "Slide shortcut slide id is required.")?;
    let key = crate::presentation_settings::shortcut(
        operation
            .get("shortcut")
            .ok_or("Slide shortcut is required.")?,
    )?;
    let mut slides = presentation_item_slides(item)?;
    let index = find_presentation_slide_index(&slides, slide_id)?;
    let mut conflicts = slides.iter().enumerate().filter(|(i, slide)| {
        *i != index
            && !key.is_empty()
            && slide["shortcut"]
                .as_str()
                .is_some_and(|existing| existing.eq_ignore_ascii_case(&key))
    });
    let conflict = conflicts.next().map(|(i, _)| i);
    if operation.contains_key("replaceSlideId") {
        let expected = required_mutation_string(
            operation,
            "replaceSlideId",
            "Original shortcut slide id is required.",
        )?;
        let original = conflict
            .filter(|&i| slides[i]["id"] == expected && conflicts.next().is_none())
            .ok_or("The shortcut assignment changed before it could be replaced.")?;
        slides[original]
            .as_object_mut()
            .ok_or("Presentation slide must be an object.")?
            .remove("shortcut");
    } else if conflict.is_some() {
        return Err("Another slide already uses this shortcut.".into());
    }
    let slide = slides[index]
        .as_object_mut()
        .ok_or("Presentation slide must be an object.")?;
    if key.is_empty() {
        slide.remove("shortcut");
    } else {
        slide.insert("shortcut".into(), json!(key));
    }
    set_presentation_item_slides(item, slides)
}

fn apply_import_options(slides: &mut [Value], options: &[Value]) -> Result<(), String> {
    let mut keys = std::collections::HashSet::new();
    let ids = slides
        .iter()
        .map(|slide| slide["id"].clone())
        .collect::<Vec<_>>();
    for (slide, option) in slides.iter_mut().zip(options) {
        validate_mutation_keys(
            option.as_object().ok_or("Slide options must be objects.")?,
            &["transition", "shortcut", "completion", "localGroup"],
            "slide option",
        )?;
        if option.get("localGroup").is_some()
            && !slide["groupId"]
                .as_str()
                .is_some_and(crate::output_arrangement::is_local_group)
        {
            return Err("Local group details require a local group id.".into());
        }
        if !option["transition"].is_null() {
            crate::native_transitions::validate(&option["transition"])?;
            set_presentation_transition(slide, &option["transition"])?;
        }
        if !option["shortcut"].is_null() {
            let key = crate::presentation_settings::shortcut(&option["shortcut"])?;
            if key.is_empty() || !keys.insert(key.clone()) {
                return Err("Slide shortcuts must be unique letters.".into());
            }
            slide["shortcut"] = json!(key);
        }
        let fields = option["completion"]
            .as_object()
            .ok_or("Slide completion must be an object.")?;
        if fields.is_empty() {
            continue;
        }
        validate_mutation_keys(
            fields,
            &[
                "completionAction",
                "completionTimeSeconds",
                "completionTargetType",
                "completionTargetCueId",
            ],
            "slide completion",
        )?;
        if !matches!(
            fields.get("completionAction").and_then(Value::as_str),
            Some("AFTER_TIME" | "ON_MEDIA_END")
        ) || !fields.contains_key("completionTargetType")
        {
            return Err("Invalid slide completion.".into());
        }
        match fields.get("completionTargetCueId") {
            Some(id) if fields["completionTargetType"] == "CUE" && ids.contains(id) => {}
            None if fields["completionTargetType"] != "CUE" => {}
            _ => return Err("Invalid slide completion target.".into()),
        }
        for (k, v) in fields {
            slide[k] = v.clone();
        }
        crate::native_automation::validate_slide_completion(slide)?;
    }
    Ok(())
}

fn set_presentation_transition(target: &mut Value, transition: &Value) -> Result<(), String> {
    let target = target
        .as_object_mut()
        .ok_or("Transition target must be an object.")?;
    if transition.is_null() {
        target.remove("transition");
    } else {
        target.insert("transition".to_string(), transition.clone());
    }
    Ok(())
}

fn slide_mutation_indices(
    slides: &[Value],
    operation: &Map<String, Value>,
) -> Result<Vec<usize>, String> {
    let ids = if operation.contains_key("slideIds") {
        required_mutation_string_array(
            operation,
            "slideIds",
            "Presentation slide ids are required.",
        )?
    } else {
        vec![
            required_mutation_string(operation, "slideId", "Presentation slide id is required.")?
                .to_owned(),
        ]
    };
    let mut wanted = HashSet::with_capacity(ids.len());
    for id in &ids {
        if !wanted.insert(id.as_str()) {
            return Err(format!(
                "Presentation slide '{id}' was provided more than once."
            ));
        }
    }
    presentation_slide_ids(slides)?;
    let indices = slides
        .iter()
        .enumerate()
        .filter_map(|(index, slide)| {
            let id = slide["id"].as_str()?;
            wanted.remove(id).then_some(index)
        })
        .collect();
    if let Some(id) = wanted.into_iter().next() {
        return Err(format!("Presentation slide '{id}' was not found."));
    }
    Ok(indices)
}

pub(crate) fn insert_blank_slide(
    document: &Map<String, Value>,
    item: &mut Value,
    operation: &Map<String, Value>,
) -> Result<String, String> {
    let mut slides = presentation_item_slides(item)?;
    let insert_index = optional_slide_insert_after_index(&slides, operation, "afterSlideId")?;
    let new_id = if operation.contains_key("newSlideId") {
        let id = required_mutation_string(operation, "newSlideId", "New slide id is required.")?;
        if slides.iter().any(|slide| slide["id"] == id) {
            return Err(format!("Duplicate presentation slide id '{id}'."));
        }
        id.to_string()
    } else {
        next_presentation_slide_id(&slides, "new-slide")?
    };
    let mut slide = json!({ "id": &new_id, "label": "", "groupName": "", "content": "" });
    crate::presentation_settings::apply_defaults(item, &mut slide)?;
    content_themes::apply_insertion_theme(document, &slides, insert_index, &mut slide)?;
    slides.insert(insert_index, slide);
    set_presentation_item_slides(item, slides)?;
    normalize_presentation_item_groups(item);
    Ok(new_id)
}

fn presentation_slide_ids(slides: &[Value]) -> Result<HashSet<String>, String> {
    let mut ids = HashSet::with_capacity(slides.len());
    for slide in slides {
        let id = slide
            .get("id")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "Presentation slide id is required.".to_string())?;
        if !ids.insert(id.to_string()) {
            return Err(format!("Duplicate presentation slide id '{id}'."));
        }
    }
    Ok(ids)
}

fn find_presentation_slide_index(slides: &[Value], slide_id: &str) -> Result<usize, String> {
    presentation_slide_ids(slides)?;
    slides
        .iter()
        .position(|slide| slide.get("id").and_then(Value::as_str) == Some(slide_id))
        .ok_or_else(|| format!("Presentation slide '{slide_id}' was not found."))
}

fn next_presentation_slide_id(slides: &[Value], base_id: &str) -> Result<String, String> {
    let ids = presentation_slide_ids(slides)?;
    Ok(unique_copy_id(base_id, &ids))
}

pub(crate) fn split_presentation_slide(
    slides: &mut Vec<Value>,
    slide_id: &str,
    new_id: &str,
    before_content: &str,
    after_content: &str,
) -> Result<(), String> {
    let slide_index = find_presentation_slide_index(slides, slide_id)?;
    if slides.iter().any(|slide| slide["id"] == new_id) {
        return Err(format!("Presentation slide '{new_id}' already exists."));
    }
    let current_slide = slides
        .get(slide_index)
        .cloned()
        .ok_or_else(|| "Presentation slide was not found.".to_string())?;
    let mut next_slide = current_slide.clone();
    current_slide_with_content(&mut slides[slide_index], before_content)?;
    let next_object = next_slide
        .as_object_mut()
        .ok_or_else(|| "Presentation slides must be objects.".to_string())?;
    next_object.insert("id".to_string(), json!(new_id));
    slide_text_edit::set_content(next_object, after_content, true);
    next_object.remove("notes");
    next_object.remove("notesRuns");
    next_object.remove("notesTextStyle");
    next_object.remove("actions");
    next_object.remove("shortcut");
    next_object.remove("groupId");
    next_object.remove("groupName");
    next_object.remove("groupColor");
    let mut layer_ids = std::collections::HashMap::new();
    if let Some(layers) = next_object.get_mut("layers").and_then(Value::as_array_mut) {
        for layer in layers {
            if let Some(object) = layer.as_object_mut() {
                if let Some(id) = object.get("id").and_then(Value::as_str).map(str::to_string) {
                    let renamed = format!("{new_id}-{id}");
                    object.insert("id".to_string(), json!(&renamed));
                    layer_ids.insert(id, renamed);
                }
            }
        }
    }
    if let Some(primary) = next_object
        .get("primaryTextLayerId")
        .and_then(Value::as_str)
    {
        if let Some(renamed) = layer_ids.get(primary) {
            next_object.insert("primaryTextLayerId".to_string(), json!(renamed));
        }
    }
    if let Some(order) = next_object
        .get_mut("themeLayerOrder")
        .and_then(Value::as_array_mut)
    {
        for id in order {
            if let Some(renamed) = id.as_str().and_then(|id| layer_ids.get(id)) {
                *id = json!(renamed);
            }
        }
    }
    slides.insert(slide_index + 1, next_slide);
    Ok(())
}

fn current_slide_with_content(slide: &mut Value, content: &str) -> Result<(), String> {
    set_slide_content(
        slide
            .as_object_mut()
            .ok_or_else(|| "Presentation slides must be objects.".to_string())?,
        content,
    );
    Ok(())
}

fn set_slide_content(slide: &mut Map<String, Value>, content: &str) {
    slide_text_edit::set_content(slide, content, false);
}

fn validate_content_runs(slide: &Value) -> Result<(), String> {
    let Some(runs) = slide.get("contentRuns") else {
        return Ok(());
    };
    let runs = runs
        .as_array()
        .ok_or_else(|| "Slide content runs must be an array.".to_string())?;
    let mut text = String::new();
    for run in runs {
        text.push_str(
            run.get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "Slide content run text must be a string.".to_string())?,
        );
        let Some(style) = run.get("style") else {
            continue;
        };
        let style = style
            .as_object()
            .ok_or_else(|| "Slide content run style must be an object.".to_string())?;
        for (key, value) in style {
            let valid = match key.as_str() {
                "bold" | "italic" | "underline" | "strikethrough" | "strokeEnabled" => {
                    value.is_boolean()
                }
                "textColor" | "strokeColor" => value.as_str().is_some_and(|color| {
                    matches!(color.len(), 7 | 9)
                        && color.starts_with('#')
                        && color[1..].chars().all(|digit| digit.is_ascii_hexdigit())
                }),
                "fontFamily" => value.as_str().is_some_and(|family| !family.is_empty()),
                "letterSpacing" => value
                    .as_f64()
                    .is_some_and(|v| (-1000.0..=1000.0).contains(&v)),
                "capitalization" => {
                    matches!(value.as_str(), Some("None" | "All Caps" | "Small Caps"))
                }
                "superscript" => matches!(value.as_i64(), Some(-1..=1)),
                "fontSize" | "strokeWidth" => value
                    .as_f64()
                    .is_some_and(|size| size.is_finite() && size > 0.0),
                _ => false,
            };
            if !valid {
                return Err(format!(
                    "Slide content run style '{key}' is not a supported value."
                ));
            }
        }
    }
    if text
        != slide
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
    {
        return Err("Slide content runs must add up to the slide content.".to_string());
    }
    Ok(())
}

fn optional_slide_insert_after_index(
    slides: &[Value],
    operation: &Map<String, Value>,
    key: &str,
) -> Result<usize, String> {
    match operation.get(key) {
        None => {
            presentation_slide_ids(slides)?;
            Ok(slides.len())
        }
        Some(Value::String(value)) if !value.trim().is_empty() => {
            Ok(find_presentation_slide_index(slides, value.trim())? + 1)
        }
        Some(_) => {
            Err("Presentation slide insertion anchor must be a non-empty string.".to_string())
        }
    }
}

fn optional_slide_insert_before_index(
    slides: &[Value],
    operation: &Map<String, Value>,
    key: &str,
) -> Result<usize, String> {
    match operation.get(key) {
        None => {
            presentation_slide_ids(slides)?;
            Ok(slides.len())
        }
        Some(Value::String(value)) if !value.trim().is_empty() => {
            find_presentation_slide_index(slides, value.trim())
        }
        Some(_) => {
            Err("Presentation slide insertion anchor must be a non-empty string.".to_string())
        }
    }
}

fn set_presentation_item_slides(item: &mut Value, slides: Vec<Value>) -> Result<(), String> {
    update_arrangement_sections(item, &slides)?;
    item.as_object_mut()
        .ok_or_else(|| "Presentation item must be an object.".to_string())?
        .insert("slides".to_string(), Value::Array(slides));
    Ok(())
}

fn normalize_presentation_item_groups(item: &mut Value) {
    if let Some(object) = item.as_object_mut() {
        object.remove("groups");
    }
}

fn mutation_string<'a>(
    mutation: &'a Map<String, Value>,
    key: &str,
    message: &str,
) -> Result<&'a str, String> {
    mutation
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| message.to_string())
}

fn validate_mutation_keys(
    mutation: &Map<String, Value>,
    allowed: &[&str],
    context: &str,
) -> Result<(), String> {
    if let Some(key) = mutation.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("Unsupported {context} field '{key}'."));
    }
    Ok(())
}

fn presentation_theme_assignment_mutation(
    themes: &[Arc<Value>],
    mutation: &Map<String, Value>,
) -> Result<Option<Value>, String> {
    match mutation.get("assignment") {
        Some(Value::String(value)) if value == "inherit" => Ok(None),
        Some(Value::Null) => Ok(Some(Value::Null)),
        Some(Value::String(value)) if known_presentation_theme_assignment(themes, value) => {
            Ok(Some(Value::String(value.clone())))
        }
        Some(_) => Err(
            "Presentation theme assignment must be a known theme id, inherit, or null.".to_string(),
        ),
        None => Err("Presentation theme assignment is required.".to_string()),
    }
}

fn set_presentation_theme_assignment(
    target: &mut Value,
    assignment: Option<&Value>,
) -> Result<(), String> {
    let object = target
        .as_object_mut()
        .ok_or_else(|| "Presentation theme target must be an object.".to_string())?;
    if let Some(assignment) = assignment {
        object.insert("presentationThemeId".to_string(), assignment.clone());
    } else {
        object.remove("presentationThemeId");
    }
    Ok(())
}

fn mutation_index(mutation: &Map<String, Value>, key: &str, message: &str) -> Result<i64, String> {
    mutation
        .get(key)
        .and_then(Value::as_i64)
        .or_else(|| {
            mutation
                .get(key)
                .and_then(Value::as_u64)
                .and_then(|value| i64::try_from(value).ok())
        })
        .ok_or_else(|| message.to_string())
}

fn known_presentation_theme_assignment(
    themes: &(impl content_themes::ThemeList + ?Sized),
    assignment: &str,
) -> bool {
    let Some((theme_id, slide_id)) = assignment.split_once("::") else {
        return false;
    };
    if theme_id.is_empty() || slide_id.is_empty() {
        return false;
    }
    themes.themes().any(|theme| {
        theme.get("id").and_then(Value::as_str) == Some(theme_id)
            && theme
                .get("slides")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .any(|slide| slide.get("id").and_then(Value::as_str) == Some(slide_id))
    })
}

fn is_generated_slide_metadata_label(value: &str) -> bool {
    if value.len() >= 8 && value.chars().all(|character| character.is_ascii_digit()) {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    if lower == "new-slide" || lower == "new-slide-copy" {
        return true;
    }
    lower.strip_prefix("new-slide-copy-").is_some_and(|suffix| {
        !suffix.is_empty() && suffix.chars().all(|character| character.is_ascii_digit())
    })
}

fn mutate_presentation_arrangement(
    path: &Path,
    workspace: WorkspaceDocument,
    mutation: &Map<String, Value>,
    operation: &str,
) -> Result<PresentationItemMutation, String> {
    validate_presentation_arrangement_mutation_keys(mutation, operation)?;
    // Every key but the record collections, which come from the records.
    let document = workspace.fields();
    let library = workspace.presentations();
    let item_id = required_mutation_string(
        mutation,
        "itemId",
        "Presentation arrangement item id is required.",
    )?;
    let item_index = library
        .iter()
        .position(|item| item.get("id").and_then(Value::as_str) == Some(item_id))
        .ok_or_else(|| "Presentation arrangement item was not found.".to_string())?;
    let item = &**library
        .get(item_index)
        .ok_or_else(|| "Presentation arrangement item was not found.".to_string())?;
    let original_item = item.clone();
    let mut next_item = item.clone();
    let mut arrangements = presentation_arrangements(item)?;
    let known_section_ids = presentation_section_ids(item);
    let mut created_arrangement_id = None;
    let mut copied_arrangement_id = None;
    let mut next_playlists = None;

    match operation {
        "createArrangement" => {
            let name = required_mutation_string(
                mutation,
                "name",
                "Presentation arrangement name is required.",
            )?;
            let section_ids = match mutation.get("sectionIds") {
                None => known_section_ids.clone(),
                Some(value) => {
                    mutation_string_array(value, "Presentation arrangement section ids")?
                }
            };
            let arrangement_id = new_arrangement_id(mutation, &arrangements)?;
            let arrangement_name = unique_arrangement_name(name, &arrangements);
            arrangements.push(json!({
                "id": arrangement_id,
                "name": arrangement_name,
                "sectionIds": section_ids,
            }));
            created_arrangement_id = Some(arrangement_id);
        }
        "duplicateArrangement" => {
            let source_id = required_mutation_string(
                mutation,
                "arrangementId",
                "Presentation arrangement id is required.",
            )?;
            let source = arrangements
                .iter()
                .find(|arrangement| {
                    arrangement.get("id").and_then(Value::as_str) == Some(source_id)
                })
                .cloned()
                .ok_or_else(|| "Presentation arrangement was not found.".to_string())?;
            let source_object = source
                .as_object()
                .ok_or_else(|| "Presentation arrangement must be an object.".to_string())?;
            let source_name = source_object
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| "Presentation arrangement name must be a string.".to_string())?;
            let source_section_ids = arrangement_section_ids(&source)?;
            let arrangement_id = new_arrangement_id(mutation, &arrangements)?;
            let arrangement_name =
                unique_arrangement_name(&format!("{source_name} Copy"), &arrangements);
            let mut copy = source_object.clone();
            copy.insert("id".to_string(), json!(&arrangement_id));
            copy.insert("name".to_string(), json!(arrangement_name));
            copy.insert("sectionIds".to_string(), json!(source_section_ids));
            arrangements.push(Value::Object(copy));
            copied_arrangement_id = Some(arrangement_id);
        }
        "renameArrangement" => {
            let arrangement_id = required_mutation_string(
                mutation,
                "arrangementId",
                "Presentation arrangement id is required.",
            )?;
            let name = required_mutation_string(
                mutation,
                "name",
                "Presentation arrangement name is required.",
            )?;
            let arrangement = arrangements
                .iter_mut()
                .find(|arrangement| {
                    arrangement.get("id").and_then(Value::as_str) == Some(arrangement_id)
                })
                .ok_or_else(|| "Presentation arrangement was not found.".to_string())?;
            arrangement
                .as_object_mut()
                .ok_or_else(|| "Presentation arrangement must be an object.".to_string())?
                .insert("name".to_string(), json!(name));
        }
        "moveArrangement" => {
            let from_index = required_mutation_index(
                mutation,
                "fromIndex",
                "Presentation arrangement source index is required.",
            )?;
            let to_index = required_mutation_index(
                mutation,
                "toIndex",
                "Presentation arrangement target index is required.",
            )?;
            if from_index == to_index || from_index < 0 || from_index as usize >= arrangements.len()
            {
                return Ok(PresentationItemMutation::default());
            }
            let moved = arrangements.remove(from_index as usize);
            let insertion_index = to_index.clamp(0, arrangements.len() as i64) as usize;
            arrangements.insert(insertion_index, moved);
        }
        "setSelectedArrangement" => {
            let arrangement_id = mutation
                .get("arrangementId")
                .and_then(Value::as_str)
                .ok_or_else(|| "Presentation selected arrangement id is required.".to_string())?;
            if !arrangement_id.is_empty()
                && !arrangements.iter().any(|arrangement| {
                    arrangement.get("id").and_then(Value::as_str) == Some(arrangement_id)
                })
            {
                return Err("Presentation arrangement was not found.".to_string());
            }
            let object = next_item
                .as_object_mut()
                .ok_or_else(|| "Presentation library item must be an object.".to_string())?;
            if arrangement_id.is_empty() {
                object.remove("selectedArrangementId");
            } else {
                object.insert("selectedArrangementId".to_string(), json!(arrangement_id));
            }
        }
        "deleteArrangement" => {
            let arrangement_id = required_mutation_string(
                mutation,
                "arrangementId",
                "Presentation arrangement id is required.",
            )?;
            if !arrangements.iter().any(|arrangement| {
                arrangement.get("id").and_then(Value::as_str) == Some(arrangement_id)
            }) {
                return Err("Presentation arrangement was not found.".to_string());
            }
            arrangements.retain(|arrangement| {
                arrangement.get("id").and_then(Value::as_str) != Some(arrangement_id)
            });
            let object = next_item
                .as_object_mut()
                .ok_or_else(|| "Presentation library item must be an object.".to_string())?;
            if object.get("selectedArrangementId").and_then(Value::as_str) == Some(arrangement_id) {
                object.remove("selectedArrangementId");
            }

            let mut playlists = value_array(document, "playlist")?;
            for playlist in &mut playlists {
                let object = playlist
                    .as_object_mut()
                    .ok_or_else(|| "Playlist must be an object.".to_string())?;
                let entries = object
                    .get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|entry| {
                        if playlist_entry_document(&entry) != Some(item_id)
                            || entry.get("arrangementId").and_then(Value::as_str)
                                != Some(arrangement_id)
                        {
                            return Ok(entry);
                        }
                        let mut entry = entry
                            .as_object()
                            .cloned()
                            .ok_or_else(|| "Playlist entry must be an object.".to_string())?;
                        entry.remove("arrangementId");
                        Ok(Value::Object(entry))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                object.insert("items".to_string(), Value::Array(entries));
            }
            if document.get("playlist").and_then(Value::as_array) != Some(&playlists) {
                next_playlists = Some(playlists);
            }
        }
        "addArrangementSection"
        | "insertArrangementSection"
        | "removeArrangementSection"
        | "moveArrangementSection" => {
            let arrangement_id = required_mutation_string(
                mutation,
                "arrangementId",
                "Presentation arrangement id is required.",
            )?;
            let arrangement = arrangements
                .iter_mut()
                .find(|arrangement| {
                    arrangement.get("id").and_then(Value::as_str) == Some(arrangement_id)
                })
                .ok_or_else(|| "Presentation arrangement was not found.".to_string())?;
            let object = arrangement
                .as_object_mut()
                .ok_or_else(|| "Presentation arrangement must be an object.".to_string())?;
            let mut section_ids = arrangement_section_ids(&Value::Object(object.clone()))?;
            if let Some(expected) = mutation.get("expectedSectionIds") {
                if mutation_string_array(expected, "Expected arrangement sections")? != section_ids
                {
                    return Err(
                        "Arrangement sections changed before the edit could be saved.".into(),
                    );
                }
            }
            match operation {
                "addArrangementSection" | "insertArrangementSection" => {
                    let section_id = mutation
                        .get("sectionId")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            "Presentation arrangement section id must be a string.".to_string()
                        })?;
                    let index = if operation == "addArrangementSection" {
                        section_ids.len() as i64
                    } else {
                        required_mutation_index(
                            mutation,
                            "index",
                            "Presentation arrangement insertion index is required.",
                        )?
                    };
                    let insertion_index = index.clamp(0, section_ids.len() as i64) as usize;
                    section_ids.insert(insertion_index, section_id.to_string());
                }
                "removeArrangementSection" => {
                    let index = required_mutation_index(
                        mutation,
                        "index",
                        "Presentation arrangement section index is required.",
                    )?;
                    if index < 0 || index as usize >= section_ids.len() {
                        return Ok(PresentationItemMutation::default());
                    }
                    section_ids.remove(index as usize);
                }
                "moveArrangementSection" => {
                    let from_index = required_mutation_index(
                        mutation,
                        "fromIndex",
                        "Presentation arrangement section source index is required.",
                    )?;
                    let to_index = required_mutation_index(
                        mutation,
                        "toIndex",
                        "Presentation arrangement section target index is required.",
                    )?;
                    if from_index == to_index
                        || from_index < 0
                        || from_index as usize >= section_ids.len()
                        || section_ids[from_index as usize].is_empty()
                    {
                        return Ok(PresentationItemMutation::default());
                    }
                    let moved = section_ids.remove(from_index as usize);
                    let insertion_index = to_index.clamp(0, section_ids.len() as i64) as usize;
                    section_ids.insert(insertion_index, moved);
                }
                _ => unreachable!(),
            }
            object.insert("sectionIds".to_string(), json!(section_ids));
        }
        _ => return Err("Unsupported presentation arrangement mutation type.".to_string()),
    }

    if matches!(
        operation,
        "createArrangement"
            | "duplicateArrangement"
            | "renameArrangement"
            | "moveArrangement"
            | "deleteArrangement"
            | "addArrangementSection"
            | "insertArrangementSection"
            | "removeArrangementSection"
            | "moveArrangementSection"
    ) {
        next_item
            .as_object_mut()
            .ok_or_else(|| "Presentation library item must be an object.".to_string())?
            .insert("arrangements".to_string(), Value::Array(arrangements));
    }
    if next_item == original_item && next_playlists.is_none() {
        return Ok(PresentationItemMutation::default());
    }
    let (record, workspace) = match next_playlists {
        // A change that reaches playlist entries saves the whole workspace.
        Some(playlists) => {
            let mut next = workspace.clone();
            next.set_presentation(item_index, next_item);
            let saved = save_read_document(path, next, &json!({ "playlist": playlists }))?;
            (None, Some(saved))
        }
        None => {
            let record = save_presentation_item(path, workspace, item_index, next_item, None)?;
            (Some(record), None)
        }
    };
    Ok(PresentationItemMutation {
        record,
        workspace,
        created_arrangement_id,
        copied_arrangement_id,
        ..Default::default()
    })
}

fn unchanged_presentation_library_result(
    workspace: WorkspaceDocument,
) -> PresentationLibraryMutationResult {
    PresentationLibraryMutationResult {
        workspace,
        changed: false,
        created_library_id: None,
        created_item_id: None,
        created_playlist_id: None,
        created_slide_id: None,
        selected_slide_id: None,
        created_arrangement_id: None,
        copied_arrangement_id: None,
        deleted_library_ids: Vec::new(),
        deleted_item_ids: Vec::new(),
        copied_item_ids: Vec::new(),
        moved_item_ids: Vec::new(),
    }
}

fn presentation_arrangements(item: &Value) -> Result<Vec<Value>, String> {
    let Some(value) = item.get("arrangements") else {
        return Ok(Vec::new());
    };
    let arrangements = value
        .as_array()
        .ok_or_else(|| "Presentation arrangements must be an array.".to_string())?;
    let mut ids = HashSet::new();
    for arrangement in arrangements {
        let id = arrangement
            .get("id")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "Presentation arrangement id is required.".to_string())?;
        if !ids.insert(id.to_string()) {
            return Err(format!("Duplicate presentation arrangement id '{id}'."));
        }
        arrangement
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "Presentation arrangement name must be a string.".to_string())?;
        arrangement_section_ids(arrangement)?;
    }
    Ok(arrangements.clone())
}

fn arrangement_section_ids(arrangement: &Value) -> Result<Vec<String>, String> {
    let section_ids = arrangement
        .get("sectionIds")
        .and_then(Value::as_array)
        .ok_or_else(|| "Presentation arrangement section ids must be an array.".to_string())?;
    section_ids
        .iter()
        .map(|value| {
            value.as_str().map(str::to_string).ok_or_else(|| {
                "Presentation arrangement section ids must contain strings.".to_string()
            })
        })
        .collect()
}

fn mutation_string_array(value: &Value, label: &str) -> Result<Vec<String>, String> {
    value
        .as_array()
        .ok_or_else(|| format!("{label} must be an array."))?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("{label} must contain strings."))
        })
        .collect()
}

fn required_mutation_index(
    mutation: &Map<String, Value>,
    key: &str,
    message: &str,
) -> Result<i64, String> {
    mutation
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| message.to_string())
}

fn optional_mutation_index(
    mutation: &Map<String, Value>,
    key: &str,
    message: &str,
) -> Result<Option<usize>, String> {
    let Some(value) = mutation.get(key) else {
        return Ok(None);
    };
    let index = value.as_u64().ok_or_else(|| message.to_string())?;
    usize::try_from(index)
        .map(Some)
        .map_err(|_| message.to_string())
}

fn validate_presentation_arrangement_mutation_keys(
    mutation: &Map<String, Value>,
    operation: &str,
) -> Result<(), String> {
    let allowed = match operation {
        "createArrangement" => &["type", "itemId", "name", "sectionIds", "newArrangementId"][..],
        "duplicateArrangement" => &["type", "itemId", "arrangementId", "newArrangementId"][..],
        "setSelectedArrangement" | "deleteArrangement" => &["type", "itemId", "arrangementId"][..],
        "renameArrangement" => &["type", "itemId", "arrangementId", "name"][..],
        "moveArrangement" => &["type", "itemId", "fromIndex", "toIndex"][..],
        "moveArrangementSection" => &[
            "type",
            "itemId",
            "arrangementId",
            "fromIndex",
            "toIndex",
            "expectedSectionIds",
        ][..],
        "addArrangementSection" => &["type", "itemId", "arrangementId", "sectionId"][..],
        "insertArrangementSection" => &[
            "type",
            "itemId",
            "arrangementId",
            "sectionId",
            "index",
            "expectedSectionIds",
        ][..],
        "removeArrangementSection" => &[
            "type",
            "itemId",
            "arrangementId",
            "index",
            "expectedSectionIds",
        ][..],
        _ => return Err("Unsupported presentation arrangement mutation type.".to_string()),
    };
    if let Some(key) = mutation.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!(
            "Unsupported presentation arrangement mutation field '{key}'."
        ));
    }
    Ok(())
}

fn new_arrangement_id(
    mutation: &Map<String, Value>,
    arrangements: &[Value],
) -> Result<String, String> {
    let ids = arrangements
        .iter()
        .filter_map(|arrangement| arrangement.get("id").and_then(Value::as_str))
        .collect::<HashSet<_>>();
    if let Some(value) = mutation.get("newArrangementId") {
        let id = value
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or("Arrangement id must be a UUID.")?
            .to_string();
        if ids.contains(id.as_str()) {
            return Err("Arrangement id is already in use.".into());
        }
        return Ok(id);
    }
    loop {
        let candidate = Uuid::new_v4().to_string();
        if !ids.contains(candidate.as_str()) {
            return Ok(candidate);
        }
    }
}

fn unique_arrangement_name(base_name: &str, arrangements: &[Value]) -> String {
    let names = arrangements
        .iter()
        .filter_map(|arrangement| arrangement.get("name").and_then(Value::as_str))
        .map(str::to_lowercase)
        .collect::<HashSet<_>>();
    if !names.contains(&base_name.to_lowercase()) {
        return base_name.to_string();
    }
    let mut suffix = 2;
    loop {
        let candidate = format!("{base_name} {suffix}");
        if !names.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn parse_slide_label(value: Option<&Value>) -> Result<Option<(&str, &str)>, String> {
    Ok(match value {
        Some(Value::Null) => None,
        Some(Value::Object(label)) => {
            validate_mutation_keys(label, &["name", "color"], "slide label")?;
            let name = required_mutation_string(label, "name", "Slide label name is required.")?;
            let color = required_mutation_string(label, "color", "Slide label color is required.")?;
            if color != "transparent"
                && (!matches!(color.len(), 7 | 9)
                    || !color.starts_with('#')
                    || !color[1..].bytes().all(|byte| byte.is_ascii_hexdigit()))
            {
                return Err("Slide label color must be a hex color or transparent.".into());
            }
            Some((name, color))
        }
        _ => return Err("Slide label must be an object or null.".into()),
    })
}

fn presentation_section_ids(item: &Value) -> Vec<String> {
    let slides = item
        .get("slides")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut known = Vec::new();
    let mut seen = HashSet::new();
    let mut effective_group = None;
    for (index, slide) in slides.iter().enumerate() {
        if let Some(group_id) = slide_group_id(slide) {
            effective_group = (group_id != NO_GROUP).then_some(group_id);
        }
        let section_id = match effective_group.as_deref() {
            Some(group_id) => format!("section-{group_id}"),
            None => format!("section-{}", index + 1),
        };
        if seen.insert(section_id.clone()) {
            known.push(section_id);
        }
    }
    known
}

fn unique_presentation_library_title(base_title: &str, libraries: &[Value]) -> String {
    let titles = libraries
        .iter()
        .filter_map(|library| library.get("title").and_then(Value::as_str))
        .map(|v| v.trim().to_lowercase())
        .collect::<HashSet<_>>();
    if !titles.contains(&base_title.to_lowercase()) {
        return base_title.to_string();
    }
    let mut index = 2;
    loop {
        let candidate = format!("{base_title} {index}");
        if !titles.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        index += 1;
    }
}

fn unique_presentation_library_id(title: &str, libraries: &[Value]) -> String {
    let slug = title
        .to_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let base = format!("library-{}", if slug.is_empty() { "item" } else { &slug });
    let ids = libraries
        .iter()
        .filter_map(|library| library.get("id").and_then(Value::as_str))
        .collect::<HashSet<_>>();
    let mut candidate = base.clone();
    let mut index = 2;
    while ids.contains(candidate.as_str()) {
        candidate = format!("{base}-{index}");
        index += 1;
    }
    candidate
}

#[path = "playlist_creation.rs"]
mod playlist_creation;

pub fn mutate_presentation_playlist(
    path: &Path,
    mutation: &Value,
) -> Result<PresentationPlaylistMutationResult, String> {
    let mutation = mutation
        .as_object()
        .ok_or_else(|| "Presentation playlist mutation must be an object.".to_string())?;
    let operation = mutation
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "Presentation playlist mutation type is required.".to_string())?;
    let workspace = shared_workspace(path)?;
    let document = workspace.fields();
    let mut playlists = value_array(document, "playlist")?;
    let original = playlists.clone();
    let mut created_playlist_ids = Vec::new();
    let mut deleted_playlist_ids = Vec::new();
    let mut created_entry_ids = Vec::new();
    let mut added_entry_ids = Vec::new();
    let mut renamed_entry_ids = Vec::new();
    let mut updated_entry_ids = Vec::new();
    let mut deleted_entry_ids = Vec::new();
    let mut reordered_entry_ids = Vec::new();
    let mut copied_entry_ids = Vec::new();

    let mut updated_library = None;
    match operation {
        "create" | "createWithEntries" => {
            let base_title = required_mutation_string(
                mutation,
                "baseTitle",
                "Presentation playlist base title is required.",
            )?;
            let title = unique_collection_title(base_title, &playlists);
            let playlist_id = unique_collection_id("playlist", &title, &playlists);
            let mut playlist = match mutation.get("template") {
                Some(Value::Object(template)) => template.clone(),
                Some(_) => {
                    return Err("Presentation playlist template must be an object.".to_string())
                }
                None => Map::new(),
            };
            if operation == "createWithEntries" {
                validate_mutation_keys(
                    mutation,
                    &["type", "baseTitle", "entries"],
                    "playlist creation",
                )?;
                let input = mutation
                    .get("entries")
                    .ok_or("Playlist entries are required.")?;
                let (entries, library) = playlist_creation::build_entries(
                    workspace.collection("themes"),
                    workspace.presentations(),
                    input,
                )?;
                playlist.insert("items".into(), json!(entries));
                updated_library = Some(library);
            }
            playlist.insert("id".to_string(), json!(playlist_id));
            playlist.insert("title".to_string(), json!(title));
            playlist
                .entry("items".to_string())
                .or_insert_with(|| json!([]));
            if let Some(playlist_type) = mutation
                .get("playlistType")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                playlist.insert("type".to_string(), json!(playlist_type));
            }
            let playlist = normalize_playlist_value(&Value::Object(playlist))
                .ok_or_else(|| "Presentation playlist could not be normalized.".to_string())?;
            let position = collection_insert_position(mutation, &playlists)?;
            let mut playlist = playlist;
            if mutation.contains_key("afterId") {
                if let Some(parent) = playlists[position - 1].get("parentId") {
                    playlist["parentId"] = parent.clone();
                }
            }
            playlists.insert(position, playlist);
            created_playlist_ids.push(playlist_id);
        }
        "rename" => {
            let playlist_id = required_mutation_string(
                mutation,
                "playlistId",
                "Presentation playlist id is required.",
            )?;
            let title = required_mutation_string(
                mutation,
                "title",
                "Presentation playlist title is required.",
            )?;
            let playlist = playlist_object_mut(&mut playlists, playlist_id)?;
            if playlist.get("title").and_then(Value::as_str) == Some(title) {
                return Ok(unchanged_presentation_playlist_result(workspace));
            }
            playlist.insert("title".to_string(), json!(title));
        }
        "setTheme" => {
            validate_mutation_keys(
                mutation,
                &["type", "playlistIds", "assignment"],
                "presentation playlist theme mutation",
            )?;
            let playlist_ids = dedupe_mutation_strings(required_mutation_string_array(
                mutation,
                "playlistIds",
                "Presentation playlist theme ids are required.",
            )?);
            let known_playlist_ids = playlists
                .iter()
                .filter_map(|playlist| playlist.get("id").and_then(Value::as_str))
                .collect::<HashSet<_>>();
            if let Some(missing) = playlist_ids
                .iter()
                .find(|playlist_id| !known_playlist_ids.contains(playlist_id.as_str()))
            {
                return Err(format!("Presentation playlist '{missing}' was not found."));
            }
            let assignment =
                presentation_theme_assignment_mutation(workspace.collection("themes"), mutation)?;
            let requested = playlist_ids
                .iter()
                .map(String::as_str)
                .collect::<HashSet<_>>();
            for playlist in &mut playlists {
                if playlist
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|playlist_id| requested.contains(playlist_id))
                {
                    set_presentation_theme_assignment(playlist, assignment.as_ref())?;
                }
            }
        }
        "reorder" => {
            let mut playlist_ids = moved_playlist_ids(&playlists, mutation)?;
            let target_id = required_mutation_string(
                mutation,
                "targetPlaylistId",
                "Presentation playlist reorder target is required.",
            )?;
            let placement = required_mutation_string(
                mutation,
                "placement",
                "Presentation playlist reorder placement is required.",
            )?;
            if !matches!(placement, "before" | "after" | "after-root" | "inside") {
                return Err("Presentation playlist reorder placement is invalid.".to_string());
            }
            if matches!(placement, "after" | "after-root") {
                // Each one lands directly after the target, so the last goes first.
                playlist_ids.reverse();
            }
            for playlist_id in &playlist_ids {
                reorder_presentation_playlist(&mut playlists, playlist_id, target_id, placement)?;
            }
        }
        "moveParent" => {
            let playlist_ids = moved_playlist_ids(&playlists, mutation)?;
            let parent_id = mutation
                .get("parentId")
                .and_then(Value::as_str)
                .ok_or_else(|| "Presentation playlist parent id is required.".to_string())?;
            if playlist_ids.iter().any(|playlist_id| {
                playlist_id == parent_id
                    || playlist_is_descendant(&playlists, parent_id, playlist_id)
            }) {
                return Ok(unchanged_presentation_playlist_result(workspace));
            }
            for playlist_id in &playlist_ids {
                playlist_object_mut(&mut playlists, playlist_id)?
                    .insert("parentId".to_string(), json!(parent_id));
            }
        }
        "setCollapsed" => {
            let playlist_id = required_mutation_string(
                mutation,
                "playlistId",
                "Presentation playlist id is required.",
            )?;
            let collapsed = mutation
                .get("collapsed")
                .and_then(Value::as_bool)
                .ok_or_else(|| "Presentation playlist collapsed state is required.".to_string())?;
            let playlist = playlist_object_mut(&mut playlists, playlist_id)?;
            if playlist.get("collapsed").and_then(Value::as_bool) == Some(collapsed) {
                return Ok(unchanged_presentation_playlist_result(workspace));
            }
            playlist.insert("collapsed".to_string(), json!(collapsed));
        }
        "duplicate" => {
            let requested_ids = required_mutation_string_array(
                mutation,
                "playlistIds",
                "Presentation playlist duplicate ids are required.",
            )?;
            let fallback_title = required_mutation_string(
                mutation,
                "fallbackTitle",
                "Presentation playlist fallback title is required.",
            )?;
            let requested = requested_ids.iter().cloned().collect::<HashSet<_>>();
            let sources = playlists
                .iter()
                .filter(|playlist| {
                    playlist
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| requested.contains(id))
                })
                .cloned()
                .collect::<Vec<_>>();
            let mut copies_by_source = HashMap::new();
            for source in sources {
                let source_id = source
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Presentation playlist id is required.".to_string())?
                    .to_string();
                let source_title = source
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|title| !title.is_empty())
                    .unwrap_or(fallback_title);
                let copy_title = unique_copy_title(source_title, &playlists);
                let copy_id = unique_collection_id("playlist", &copy_title, &playlists);
                let mut copy = source
                    .as_object()
                    .cloned()
                    .ok_or_else(|| "Presentation playlist must be an object.".to_string())?;
                copy.insert("id".to_string(), json!(copy_id));
                copy.insert("title".to_string(), json!(copy_title));
                let copy = normalize_playlist_value(&Value::Object(copy))
                    .ok_or_else(|| "Presentation playlist could not be normalized.".to_string())?;
                let source_index = playlists
                    .iter()
                    .position(|playlist| {
                        playlist.get("id").and_then(Value::as_str) == Some(source_id.as_str())
                    })
                    .ok_or_else(|| "Presentation playlist was not found.".to_string())?;
                playlists.insert(source_index + 1, copy);
                copies_by_source.insert(source_id, copy_id);
            }
            created_playlist_ids = requested_ids
                .iter()
                .filter_map(|id| copies_by_source.get(id).cloned())
                .collect();
        }
        "deletePlaylist" => {
            validate_mutation_keys(mutation, &["type", "playlistId"], "playlist deletion")?;
            let id = required_mutation_string(mutation, "playlistId", "Playlist id is required.")?;
            let index = playlist_index(&playlists, id)?;
            if source_playlist_is_folder(&playlists[index]) {
                return Err("Only playlists can be deleted with this operation.".into());
            }
            playlists.remove(index);
            deleted_playlist_ids.push(id.to_owned());
        }
        "delete" => {
            let requested_ids = required_mutation_string_array(
                mutation,
                "playlistIds",
                "Presentation playlist delete ids are required.",
            )?;
            let mut deleted = HashSet::new();
            for playlist_id in requested_ids {
                deleted.extend(playlist_descendant_ids(&playlists, &playlist_id));
            }
            deleted_playlist_ids = playlists
                .iter()
                .filter_map(|playlist| playlist.get("id").and_then(Value::as_str))
                .filter(|id| deleted.contains(*id))
                .map(str::to_string)
                .collect();
            playlists.retain(|playlist| {
                playlist
                    .get("id")
                    .and_then(Value::as_str)
                    .is_none_or(|id| !deleted.contains(id))
            });
        }
        "createEntry" => {
            let playlist_id = required_mutation_string(
                mutation,
                "playlistId",
                "Presentation playlist id is required for an entry.",
            )?;
            let entry_type = required_mutation_string(
                mutation,
                "entryType",
                "Presentation playlist entry type is required.",
            )?;
            if !matches!(entry_type, "header" | "placeholder") {
                return Err(
                    "Presentation playlist entry type must be header or placeholder.".to_string(),
                );
            }
            let title = required_mutation_string(
                mutation,
                "title",
                "Presentation playlist entry title is required.",
            )?;
            let playlist = entry_playlist_object_mut(&mut playlists, playlist_id)?;
            let mut entries = playlist_entries(playlist);
            let title = unique_playlist_entry_title(title, &entries);
            let entry_id = unique_playlist_entry_id(entry_type, &title, &entries);
            let mut entry = Map::new();
            entry.insert("id".to_string(), json!(&entry_id));
            entry.insert("type".to_string(), json!(entry_type));
            entry.insert("title".to_string(), json!(&title));
            if entry_type == "header" {
                let color = match mutation.get("color") {
                    None | Some(Value::Null) => "#64748b".to_string(),
                    Some(Value::String(color)) => {
                        validate_playlist_header_color(color)?;
                        color.clone()
                    }
                    Some(_) => {
                        return Err(
                            "Presentation playlist header color must be a non-empty string."
                                .to_string(),
                        )
                    }
                };
                entry.insert("color".to_string(), json!(color));
            }
            let position = collection_insert_position(mutation, &entries)?;
            entries.insert(position, Value::Object(entry));
            set_playlist_entries(playlist, entries)?;
            created_entry_ids.push(entry_id);
        }
        "renameEntry" => {
            let playlist_id = required_mutation_string(
                mutation,
                "playlistId",
                "Presentation playlist id is required for an entry.",
            )?;
            let entry_id = required_mutation_string(
                mutation,
                "entryId",
                "Presentation playlist entry id is required.",
            )?;
            let title = required_mutation_string(
                mutation,
                "title",
                "Presentation playlist entry title is required.",
            )?;
            let entry_index = optional_mutation_index(
                mutation,
                "entryIndex",
                "Presentation playlist entry index must be a non-negative integer.",
            )?;
            let expected_title = mutation
                .get("expectedTitle")
                .map(|value| {
                    value.as_str().ok_or_else(|| {
                        "Presentation playlist expected entry title must be a string.".to_string()
                    })
                })
                .transpose()?;
            let playlist = entry_playlist_object_mut(&mut playlists, playlist_id)?;
            let mut entries = playlist_entries(playlist);
            let entry = if let Some(index) = entry_index {
                let entry = entries.get_mut(index).ok_or_else(|| {
                    "Presentation playlist entry index is out of range.".to_string()
                })?;
                if entry.get("id").and_then(Value::as_str) != Some(entry_id) {
                    return Err("Presentation playlist entry anchor no longer matches.".to_string());
                }
                entry
            } else {
                entries
                    .iter_mut()
                    .find(|entry| entry.get("id").and_then(Value::as_str) == Some(entry_id))
                    .ok_or_else(|| "Presentation playlist entry was not found.".to_string())?
            };
            let entry = entry
                .as_object_mut()
                .ok_or_else(|| "Presentation playlist entry must be an object.".to_string())?;
            if expected_title.is_some_and(|expected| {
                entry.get("title").and_then(Value::as_str).unwrap_or("") != expected
            }) {
                return Err("Presentation playlist entry title no longer matches.".to_string());
            }
            if entry.get("title").and_then(Value::as_str) == Some(title) {
                return Ok(unchanged_presentation_playlist_result(workspace));
            }
            entry.insert("title".to_string(), json!(title));
            set_playlist_entries(playlist, entries)?;
            renamed_entry_ids.push(entry_id.to_string());
        }
        "setHeader" | "setHeaderColor" => {
            let color_only = operation == "setHeaderColor";
            if mutation.keys().any(|key| {
                ![
                    "type",
                    "playlistId",
                    "entryId",
                    "title",
                    "color",
                    "timerId",
                    "timerCommand",
                    "timerConfiguration",
                ]
                .contains(&key.as_str())
            }) {
                return Err("Unsupported playlist header mutation field.".into());
            }
            let playlist_id =
                required_mutation_string(mutation, "playlistId", "Playlist id is required.")?;
            let entry_id =
                required_mutation_string(mutation, "entryId", "Playlist entry id is required.")?;
            let color = mutation["color"]
                .as_str()
                .ok_or("Header color must be text.")?;
            validate_playlist_header_color(color)?;
            let playlist = entry_playlist_object_mut(&mut playlists, playlist_id)?;
            let mut entries = playlist_entries(playlist);
            let entry = entries
                .iter_mut()
                .find(|entry| entry["id"] == entry_id && entry["type"] == "header")
                .and_then(Value::as_object_mut)
                .ok_or("Playlist header was not found.")?;
            entry.insert("color".into(), json!(color));
            if !color_only {
                let title =
                    required_mutation_string(mutation, "title", "Header title is required.")?;
                entry.insert("title".into(), json!(title));
                let timer_id = mutation["timerId"]
                    .as_str()
                    .ok_or("Header timer id must be text.")?;
                let command = mutation["timerCommand"]
                    .as_str()
                    .filter(|command| matches!(*command, "start" | "stop" | "reset"))
                    .ok_or("Unsupported header timer command.")?;
                let configuration = mutation.get("timerConfiguration");
                if let Some(configuration) = configuration.filter(|value| !value.is_null()) {
                    if timer_id.is_empty() {
                        return Err("Header timer configuration requires a linked timer.".into());
                    }
                    validate_header_timer_configuration(configuration)?;
                }
                let mut actions = entry
                    .get("actions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let timer = actions.iter().position(|action| action["type"] == "timer");
                if timer_id.is_empty() {
                    if let Some(index) = timer {
                        actions.remove(index);
                    }
                } else {
                    let index = timer.unwrap_or_else(|| {
                        actions
                            .push(json!({"id": uuid::Uuid::new_v4().to_string(), "type":"timer"}));
                        actions.len() - 1
                    });
                    let action = &mut actions[index];
                    action["targetId"] = json!(timer_id);
                    action["value"] = json!(command);
                    if let Some(configuration) = configuration {
                        if configuration.is_null() {
                            if let Some(details) = action["details"].as_object_mut() {
                                details.remove("configuration");
                            }
                        } else {
                            action["details"]["configuration"] = configuration.clone();
                        }
                    }
                }
                if actions.is_empty() {
                    entry.remove("actions");
                } else {
                    entry.insert("actions".into(), json!(actions));
                }
            } else if ["title", "timerId", "timerCommand", "timerConfiguration"]
                .iter()
                .any(|key| mutation.contains_key(*key))
            {
                return Err("A header color change only accepts the color.".into());
            }
            set_playlist_entries(playlist, entries)?;
            updated_entry_ids.push(entry_id.to_string());
        }
        "setEntriesHidden" => {
            if mutation
                .keys()
                .any(|key| !["type", "playlistId", "entryIds", "hidden"].contains(&key.as_str()))
            {
                return Err("Unsupported playlist visibility mutation field.".into());
            }
            let playlist_id =
                required_mutation_string(mutation, "playlistId", "Playlist id is required.")?;
            let entry_ids = dedupe_mutation_strings(required_mutation_string_array(
                mutation,
                "entryIds",
                "Playlist entry ids are required.",
            )?);
            let hidden = mutation
                .get("hidden")
                .and_then(Value::as_bool)
                .ok_or("Playlist entry visibility must be a boolean.")?;
            let playlist = entry_playlist_object_mut(&mut playlists, playlist_id)?;
            let mut entries = playlist_entries(playlist);
            for entry_id in &entry_ids {
                let entry = entries
                    .iter_mut()
                    .find(|entry| entry["id"] == *entry_id)
                    .and_then(Value::as_object_mut)
                    .ok_or("Playlist entry was not found.")?;
                if hidden {
                    entry.insert("hidden".into(), json!(true));
                } else {
                    entry.remove("hidden");
                }
            }
            set_playlist_entries(playlist, entries)?;
            updated_entry_ids.extend(entry_ids);
        }
        "setEntryArrangement" => {
            let playlist_id = required_mutation_string(
                mutation,
                "playlistId",
                "Presentation playlist id is required for an entry.",
            )?;
            let entry_id = required_mutation_string(
                mutation,
                "entryId",
                "Presentation playlist entry id is required.",
            )?;
            let arrangement_id = mutation
                .get("arrangementId")
                .and_then(Value::as_str)
                .ok_or_else(|| "Presentation playlist arrangement id is required.".to_string())?;
            let entry_index = optional_mutation_index(
                mutation,
                "entryIndex",
                "Presentation playlist entry index must be a non-negative integer.",
            )?;
            let expected_entry = mutation.get("expectedEntry");
            if entry_index.is_some() != expected_entry.is_some() {
                return Err("Presentation playlist arrangement anchor is incomplete.".to_string());
            }
            if expected_entry.is_some_and(|entry| !entry.is_object()) {
                return Err("Presentation playlist expected entry must be an object.".to_string());
            }
            let playlist = entry_playlist_object_mut(&mut playlists, playlist_id)?;
            let mut entries = playlist_entries(playlist);
            let entry = if let Some(index) = entry_index {
                let entry = entries.get_mut(index).ok_or_else(|| {
                    "Presentation playlist entry index is out of range.".to_string()
                })?;
                if entry.get("id").and_then(Value::as_str) != Some(entry_id)
                    || Some(&*entry) != expected_entry
                {
                    return Err("Presentation playlist entry anchor no longer matches.".to_string());
                }
                entry
            } else {
                entries
                    .iter_mut()
                    .find(|entry| entry.get("id").and_then(Value::as_str) == Some(entry_id))
                    .ok_or_else(|| "Presentation playlist entry was not found.".to_string())?
            };
            let item_id = playlist_entry_document(entry)
                .ok_or("Only playlist entries with a presentation can select an arrangement.")?;
            if !arrangement_id.is_empty()
                && !workspace.presentations().iter().any(|item| {
                    item["id"] == item_id
                        && item["arrangements"].as_array().is_some_and(|arrangements| {
                            arrangements
                                .iter()
                                .any(|arrangement| arrangement["id"] == arrangement_id)
                        })
                })
            {
                return Err("Presentation arrangement was not found.".to_string());
            }
            let entry = entry
                .as_object_mut()
                .ok_or_else(|| "Presentation playlist entry must be an object.".to_string())?;
            let current = entry
                .get("arrangementId")
                .and_then(Value::as_str)
                .unwrap_or("");
            if current == arrangement_id {
                return Ok(unchanged_presentation_playlist_result(workspace));
            }
            if arrangement_id.is_empty() {
                entry.remove("arrangementId");
            } else {
                entry.insert("arrangementId".to_string(), json!(arrangement_id));
            }
            set_playlist_entries(playlist, entries)?;
            updated_entry_ids.push(entry_id.to_string());
        }
        "setPlaceholderLink" => {
            let playlist_id = required_mutation_string(
                mutation,
                "playlistId",
                "Presentation playlist id is required for an entry.",
            )?;
            let entry_id = required_mutation_string(
                mutation,
                "entryId",
                "Presentation playlist entry id is required.",
            )?;
            let linked_item_id = mutation
                .get("linkedItemId")
                .and_then(Value::as_str)
                .ok_or_else(|| "Presentation playlist linked item id is required.".to_string())?;
            let entry_index = optional_mutation_index(
                mutation,
                "entryIndex",
                "Presentation playlist entry index must be a non-negative integer.",
            )?;
            let expected_entry = mutation.get("expectedEntry");
            if entry_index.is_some() != expected_entry.is_some() {
                return Err("Presentation playlist placeholder anchor is incomplete.".to_string());
            }
            if expected_entry.is_some_and(|entry| !entry.is_object()) {
                return Err("Presentation playlist expected entry must be an object.".to_string());
            }
            let playlist = entry_playlist_object_mut(&mut playlists, playlist_id)?;
            let mut entries = playlist_entries(playlist);
            let entry = if let Some(index) = entry_index {
                let entry = entries.get_mut(index).ok_or_else(|| {
                    "Presentation playlist entry index is out of range.".to_string()
                })?;
                if entry.get("id").and_then(Value::as_str) != Some(entry_id)
                    || Some(&*entry) != expected_entry
                {
                    return Err("Presentation playlist entry anchor no longer matches.".to_string());
                }
                entry
            } else {
                entries
                    .iter_mut()
                    .find(|entry| entry.get("id").and_then(Value::as_str) == Some(entry_id))
                    .ok_or_else(|| "Presentation playlist entry was not found.".to_string())?
            };
            if entry.get("type").and_then(Value::as_str) != Some("placeholder") {
                return Err(
                    "Only placeholder playlist entries can link a presentation.".to_string()
                );
            }
            let entry = entry
                .as_object_mut()
                .ok_or_else(|| "Presentation playlist entry must be an object.".to_string())?;
            let current = entry
                .get("linkedItemId")
                .and_then(Value::as_str)
                .unwrap_or("");
            if current == linked_item_id {
                return Ok(unchanged_presentation_playlist_result(workspace));
            }
            entry.remove("arrangementId");
            if linked_item_id.is_empty() {
                entry.remove("linkedItemId");
            } else {
                entry.insert("linkedItemId".to_string(), json!(linked_item_id));
            }
            set_playlist_entries(playlist, entries)?;
            updated_entry_ids.push(entry_id.to_string());
        }
        "addEntry" => {
            let playlist_id = required_mutation_string(
                mutation,
                "playlistId",
                "Presentation playlist id is required for an entry.",
            )?;
            let item_ids = required_mutation_string_array(
                mutation,
                "itemIds",
                "Presentation playlist item ids are required.",
            )?;
            let skip_existing = mutation
                .get("skipExisting")
                .and_then(Value::as_bool)
                .ok_or_else(|| "Presentation playlist add skipExisting is required.".to_string())?;
            let use_selected = match mutation.get("useSelectedArrangement") {
                Some(Value::Bool(value)) => *value,
                None => false,
                Some(_) => return Err("useSelectedArrangement must be a boolean.".into()),
            };
            let library_items = workspace.presentations();
            let library_item_ids = library_items
                .iter()
                .filter_map(|item| item["id"].as_str().map(|id| (id, item)))
                .collect::<std::collections::HashMap<_, _>>();
            if let Some(missing) = item_ids
                .iter()
                .find(|item_id| !library_item_ids.contains_key(item_id.as_str()))
            {
                return Err(format!(
                    "Presentation library item '{missing}' was not found."
                ));
            }
            let playlist = entry_playlist_object_mut(&mut playlists, playlist_id)?;
            let mut entries = playlist_entries(playlist);
            let existing_item_ids = entries
                .iter()
                .filter(|entry| entry.get("type").and_then(Value::as_str) == Some("presentation"))
                .filter_map(|entry| {
                    entry
                        .get("itemId")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect::<HashSet<_>>();
            let mut position = collection_insert_position(mutation, &entries)?;
            for item_id in item_ids {
                if skip_existing && existing_item_ids.contains(&item_id) {
                    continue;
                }
                let entry_id = unique_presentation_entry_id(item_id.as_str(), &entries);
                let mut entry = json!({
                    "id": &entry_id,
                    "type": "presentation",
                    "itemId": &item_id,
                });
                if use_selected {
                    let item = library_item_ids[item_id.as_str()];
                    let id = crate::authoring::selected_arrangement_id(item);
                    if !id.is_empty() {
                        entry["arrangementId"] = json!(id);
                    }
                }
                entries.insert(position, entry);
                position += 1;
                added_entry_ids.push(entry_id);
            }
            set_playlist_entries(playlist, entries)?;
        }
        "deleteEntry" => {
            let playlist_id = required_mutation_string(
                mutation,
                "playlistId",
                "Presentation playlist id is required for an entry.",
            )?;
            let entry_ids = required_mutation_string_array(
                mutation,
                "entryIds",
                "Presentation playlist entry ids are required.",
            )?;
            let entry_anchors = mutation
                .get("entryAnchors")
                .map(|value| {
                    value.as_array().ok_or_else(|| {
                        "Presentation playlist entry anchors must be an array.".to_string()
                    })
                })
                .transpose()?;
            let playlist = entry_playlist_object_mut(&mut playlists, playlist_id)?;
            let entries = playlist_entries(playlist);
            if let Some(anchors) = entry_anchors {
                if anchors.len() != entry_ids.len() {
                    return Err(
                        "Presentation playlist entry anchors must match the requested entries."
                            .to_string(),
                    );
                }
                let mut anchored_indexes = HashSet::new();
                for (position, anchor) in anchors.iter().enumerate() {
                    let anchor = anchor.as_object().ok_or_else(|| {
                        "Presentation playlist entry anchor must be an object.".to_string()
                    })?;
                    let entry_index = optional_mutation_index(
                        anchor,
                        "entryIndex",
                        "Presentation playlist entry anchor index must be a non-negative integer.",
                    )?
                    .ok_or_else(|| {
                        "Presentation playlist entry anchor index must be a non-negative integer."
                            .to_string()
                    })?;
                    let entry_id = required_mutation_string(
                        anchor,
                        "entryId",
                        "Presentation playlist entry anchor id is required.",
                    )?;
                    let expected_entry = anchor
                        .get("expectedEntry")
                        .filter(|value| value.is_object())
                        .ok_or_else(|| {
                            "Presentation playlist expected entry must be an object.".to_string()
                        })?;
                    if entry_ids.get(position).map(String::as_str) != Some(entry_id) {
                        return Err(
                            "Presentation playlist entry anchor order no longer matches."
                                .to_string(),
                        );
                    }
                    if !anchored_indexes.insert(entry_index) {
                        return Err(
                            "Presentation playlist entry anchors must be unique.".to_string()
                        );
                    }
                    let current_entry = entries.get(entry_index).ok_or_else(|| {
                        "Presentation playlist entry anchor index is out of range.".to_string()
                    })?;
                    if current_entry.get("id").and_then(Value::as_str) != Some(entry_id)
                        || current_entry != expected_entry
                    {
                        return Err(
                            "Presentation playlist entry anchor no longer matches.".to_string()
                        );
                    }
                }
                let mut retained = Vec::with_capacity(entries.len() - anchored_indexes.len());
                for (index, entry) in entries.into_iter().enumerate() {
                    if anchored_indexes.contains(&index) {
                        if let Some(entry_id) = entry.get("id").and_then(Value::as_str) {
                            deleted_entry_ids.push(entry_id.to_string());
                        }
                    } else {
                        retained.push(entry);
                    }
                }
                set_playlist_entries(playlist, retained)?;
            } else {
                let mut requested_counts =
                    entry_ids
                        .into_iter()
                        .fold(HashMap::new(), |mut counts, entry_id| {
                            *counts.entry(entry_id).or_insert(0_usize) += 1;
                            counts
                        });
                let mut retained = Vec::with_capacity(entries.len());
                for entry in entries {
                    let Some(entry_id) = entry.get("id").and_then(Value::as_str) else {
                        retained.push(entry);
                        continue;
                    };
                    if let Some(remaining) = requested_counts.get_mut(entry_id) {
                        if *remaining > 0 {
                            *remaining -= 1;
                            deleted_entry_ids.push(entry_id.to_string());
                            continue;
                        }
                    }
                    retained.push(entry);
                }
                if let Some((missing, _)) = requested_counts
                    .iter()
                    .find(|(_, remaining)| **remaining > 0)
                {
                    return Err(format!(
                        "Presentation playlist entry '{missing}' was not found."
                    ));
                }
                set_playlist_entries(playlist, retained)?;
            }
        }
        "reorderEntries" => {
            let playlist_id = required_mutation_string(
                mutation,
                "playlistId",
                "Presentation playlist id is required for an entry.",
            )?;
            let entry_ids = required_mutation_string_array(
                mutation,
                "entryIds",
                "Presentation playlist entry ids are required for reorder.",
            )?;
            let target_entry_id = required_mutation_string(
                mutation,
                "targetEntryId",
                "Presentation playlist reorder target is required.",
            )?;
            let placement = required_mutation_string(
                mutation,
                "placement",
                "Presentation playlist reorder placement is required.",
            )?;
            if !matches!(placement, "before" | "after") {
                return Err(
                    "Presentation playlist reorder placement must be before or after.".to_string(),
                );
            }
            let playlist = entry_playlist_object_mut(&mut playlists, playlist_id)?;
            let mut entries = playlist_entries(playlist);
            let entry_anchors = mutation.get("entryAnchors");
            let target_entry_index = optional_mutation_index(
                mutation,
                "targetEntryIndex",
                "Presentation playlist target entry index must be a non-negative integer.",
            )?;
            let target_expected_entry = mutation.get("targetExpectedEntry");
            if target_entry_index.is_some() != target_expected_entry.is_some() {
                return Err(
                    "Presentation playlist reorder target anchor is incomplete.".to_string()
                );
            }
            if target_expected_entry.is_some_and(|entry| !entry.is_object()) {
                return Err(
                    "Presentation playlist expected target entry must be an object.".to_string(),
                );
            }
            reordered_entry_ids = if let Some(anchors) = entry_anchors {
                let anchors = anchors.as_array().ok_or_else(|| {
                    "Presentation playlist reorder entry anchors must be an array.".to_string()
                })?;
                let target_entry_index = target_entry_index.ok_or_else(|| {
                    "Presentation playlist reorder target anchor is incomplete.".to_string()
                })?;
                let target_expected_entry = target_expected_entry.ok_or_else(|| {
                    "Presentation playlist reorder target anchor is incomplete.".to_string()
                })?;
                reorder_playlist_entries_by_anchors(
                    &mut entries,
                    &entry_ids,
                    anchors,
                    target_entry_id,
                    target_entry_index,
                    target_expected_entry,
                    placement,
                )?
            } else {
                if target_entry_index.is_some() || target_expected_entry.is_some() {
                    return Err(
                        "Presentation playlist reorder target anchor is incomplete.".to_string()
                    );
                }
                reorder_playlist_entries_by_id(
                    &mut entries,
                    &entry_ids,
                    target_entry_id,
                    placement,
                )?
            };
            if !reordered_entry_ids.is_empty() {
                set_playlist_entries(playlist, entries)?;
            }
        }
        "copyEntry" => {
            let target_playlist_id = required_mutation_string(
                mutation,
                "targetPlaylistId",
                "Presentation playlist target id is required for an entry copy.",
            )?;
            let target_index_in_workspace = playlist_index(&playlists, target_playlist_id)?;
            if source_playlist_is_folder(&playlists[target_index_in_workspace]) {
                return Err("Presentation playlist folders cannot contain entries.".to_string());
            }
            let source_entry_index = optional_mutation_index(
                mutation,
                "sourceEntryIndex",
                "Presentation playlist copy source entry index must be a non-negative integer.",
            )?;
            let expected_source_entry = mutation.get("expectedSourceEntry");
            if source_entry_index.is_some() != expected_source_entry.is_some() {
                return Err("Presentation playlist copy source anchor is incomplete.".to_string());
            }
            if expected_source_entry.is_some_and(|entry| !entry.is_object()) {
                return Err(
                    "Presentation playlist expected source entry must be an object.".to_string(),
                );
            }
            let target_entry_index = optional_mutation_index(
                mutation,
                "targetEntryIndex",
                "Presentation playlist copy target entry index must be a non-negative integer.",
            )?;
            let expected_target_entry = mutation.get("expectedTargetEntry");
            if target_entry_index.is_some() != expected_target_entry.is_some() {
                return Err("Presentation playlist copy target anchor is incomplete.".to_string());
            }
            if expected_target_entry.is_some_and(|entry| !entry.is_object()) {
                return Err(
                    "Presentation playlist expected target entry must be an object.".to_string(),
                );
            }
            let target_entry_id = match mutation.get("targetEntryId") {
                None => None,
                Some(value) => Some(
                    value
                        .as_str()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            "Presentation playlist copy target entry id must be non-empty."
                                .to_string()
                        })?,
                ),
            };
            if target_entry_index.is_some() && target_entry_id.is_none() {
                return Err(
                    "Presentation playlist copy target anchor requires a target entry id."
                        .to_string(),
                );
            }
            let (source_index, source_entry_index, source_entry) = if let Some(snapshot) =
                mutation.get("entry")
            {
                if mutation.get("sourcePlaylistId").is_some()
                    || mutation.get("entryId").is_some()
                    || source_entry_index.is_some()
                    || expected_source_entry.is_some()
                {
                    return Err(
                        "Presentation playlist copy must use either a source entry or a snapshot."
                            .to_string(),
                    );
                }
                let source_entry = normalize_playlist_entry_value(snapshot)
                    .ok_or_else(|| "Presentation playlist copy entry is invalid.".to_string())?;
                (None, None, source_entry)
            } else {
                let source_playlist_id = required_mutation_string(
                    mutation,
                    "sourcePlaylistId",
                    "Presentation playlist source id is required for an entry copy.",
                )?;
                let entry_id = required_mutation_string(
                    mutation,
                    "entryId",
                    "Presentation playlist entry id is required for an entry copy.",
                )?;
                let source_index = playlist_index(&playlists, source_playlist_id)?;
                if source_playlist_is_folder(&playlists[source_index]) {
                    return Err("Presentation playlist folders cannot contain entries.".to_string());
                }
                let source_entries = playlist_entries(
                    playlists[source_index]
                        .as_object()
                        .ok_or_else(|| "Presentation playlist must be an object.".to_string())?,
                );
                let source_entry_index = if let Some(index) = source_entry_index {
                    let expected_entry = expected_source_entry.ok_or_else(|| {
                        "Presentation playlist copy source anchor is incomplete.".to_string()
                    })?;
                    let current_entry = source_entries.get(index).ok_or_else(|| {
                        "Presentation playlist copy source entry anchor index is out of range."
                            .to_string()
                    })?;
                    if current_entry.get("id").and_then(Value::as_str) != Some(entry_id)
                        || current_entry != expected_entry
                    {
                        return Err(
                            "Presentation playlist copy source entry anchor no longer matches."
                                .to_string(),
                        );
                    }
                    index
                } else {
                    source_entries
                        .iter()
                        .position(|entry| entry.get("id").and_then(Value::as_str) == Some(entry_id))
                        .ok_or_else(|| "Presentation playlist entry was not found.".to_string())?
                };
                (
                    Some(source_index),
                    Some(source_entry_index),
                    source_entries[source_entry_index].clone(),
                )
            };
            let mut target_entries = playlist_entries(
                playlists[target_index_in_workspace]
                    .as_object()
                    .ok_or_else(|| "Presentation playlist must be an object.".to_string())?,
            );
            if target_entry_id.is_some() && mutation.get("placement").is_none() {
                return Err(
                    "Presentation playlist copy placement is required with a target entry."
                        .to_string(),
                );
            }
            let title = source_entry
                .get("title")
                .and_then(Value::as_str)
                .filter(|title| !title.trim().is_empty())
                .unwrap_or(
                    if source_entry.get("type").and_then(Value::as_str) == Some("header") {
                        "Header"
                    } else {
                        "Placeholder"
                    },
                );
            let title = unique_playlist_entry_title(title, &target_entries);
            let copied_entry_id = unique_playlist_entry_id(
                source_entry
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("presentation"),
                &title,
                &target_entries,
            );
            let mut copied_entry = source_entry
                .as_object()
                .cloned()
                .ok_or_else(|| "Presentation playlist entry must be an object.".to_string())?;
            copied_entry.insert("id".to_string(), json!(&copied_entry_id));
            copied_entry.insert("title".to_string(), json!(&title));
            let insertion_index = if let Some(target_entry_id) = target_entry_id {
                let placement = mutation
                    .get("placement")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        "Presentation playlist copy placement is required with a target entry."
                            .to_string()
                    })?;
                if !matches!(placement, "before" | "after") {
                    return Err(
                        "Presentation playlist copy placement must be before or after.".to_string(),
                    );
                }
                let target_entry_index = if let Some(index) = target_entry_index {
                    let expected_entry = expected_target_entry.ok_or_else(|| {
                        "Presentation playlist copy target anchor is incomplete.".to_string()
                    })?;
                    let current_entry = target_entries.get(index).ok_or_else(|| {
                        "Presentation playlist copy target entry anchor index is out of range."
                            .to_string()
                    })?;
                    if current_entry.get("id").and_then(Value::as_str) != Some(target_entry_id)
                        || current_entry != expected_entry
                    {
                        return Err(
                            "Presentation playlist copy target entry anchor no longer matches."
                                .to_string(),
                        );
                    }
                    index
                } else {
                    target_entries
                        .iter()
                        .position(|entry| {
                            entry.get("id").and_then(Value::as_str) == Some(target_entry_id)
                        })
                        .ok_or_else(|| {
                            "Presentation playlist copy target entry was not found.".to_string()
                        })?
                };
                if placement == "after" {
                    target_entry_index.saturating_add(1)
                } else {
                    target_entry_index
                }
            } else if mutation.get("placement").is_some() {
                return Err(
                    "Presentation playlist copy placement requires a target entry.".to_string(),
                );
            } else if source_index == Some(target_index_in_workspace) {
                source_entry_index
                    .map(|index| index.saturating_add(1))
                    .unwrap_or(target_entries.len())
            } else {
                target_entries.len()
            }
            .min(target_entries.len());
            target_entries.insert(insertion_index, Value::Object(copied_entry));
            set_playlist_entries(
                playlists[target_index_in_workspace]
                    .as_object_mut()
                    .ok_or_else(|| "Presentation playlist must be an object.".to_string())?,
                target_entries,
            )?;
            copied_entry_ids.push(copied_entry_id);
        }
        _ => return Err("Unsupported presentation playlist mutation type.".to_string()),
    }

    if playlists == original {
        return Ok(unchanged_presentation_playlist_result(workspace));
    }
    let next = match updated_library {
        Some(library) => with_presentations(&workspace, library),
        None => workspace,
    };
    let workspace = save_read_document(path, next, &json!({"playlist": playlists}))?;
    Ok(PresentationPlaylistMutationResult {
        workspace,
        changed: true,
        created_playlist_ids,
        deleted_playlist_ids,
        created_entry_ids,
        added_entry_ids,
        renamed_entry_ids,
        updated_entry_ids,
        deleted_entry_ids,
        reordered_entry_ids,
        copied_entry_ids,
    })
}

fn validate_playlist_header_color(color: &str) -> Result<(), String> {
    if color != "transparent"
        && !(matches!(color.len(), 7 | 9)
            && color.starts_with('#')
            && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err("Header color must be a hex color.".into());
    }
    Ok(())
}

fn unchanged_presentation_playlist_result(
    workspace: WorkspaceDocument,
) -> PresentationPlaylistMutationResult {
    PresentationPlaylistMutationResult {
        workspace,
        changed: false,
        created_playlist_ids: Vec::new(),
        deleted_playlist_ids: Vec::new(),
        created_entry_ids: Vec::new(),
        added_entry_ids: Vec::new(),
        renamed_entry_ids: Vec::new(),
        updated_entry_ids: Vec::new(),
        deleted_entry_ids: Vec::new(),
        reordered_entry_ids: Vec::new(),
        copied_entry_ids: Vec::new(),
    }
}

fn entry_playlist_object_mut<'a>(
    playlists: &'a mut [Value],
    playlist_id: &str,
) -> Result<&'a mut Map<String, Value>, String> {
    let playlist = playlist_object_mut(playlists, playlist_id)?;
    if playlist.get("type").and_then(Value::as_str) == Some("folder") {
        return Err("Presentation playlist folders cannot contain entries.".to_string());
    }
    Ok(playlist)
}

fn source_playlist_is_folder(playlist: &Value) -> bool {
    playlist.get("type").and_then(Value::as_str) == Some("folder")
}

fn playlist_index(playlists: &[Value], playlist_id: &str) -> Result<usize, String> {
    playlists
        .iter()
        .position(|playlist| playlist.get("id").and_then(Value::as_str) == Some(playlist_id))
        .ok_or_else(|| "Presentation playlist was not found.".to_string())
}

fn playlist_entries(playlist: &Map<String, Value>) -> Vec<Value> {
    playlist
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn playlist_entry_document(entry: &Value) -> Option<&str> {
    let field = match entry["type"].as_str()? {
        "presentation" => "itemId",
        "placeholder" => "linkedItemId",
        _ => return None,
    };
    entry[field].as_str().filter(|id| !id.is_empty())
}

fn set_playlist_entries(
    playlist: &mut Map<String, Value>,
    entries: Vec<Value>,
) -> Result<(), String> {
    let entries = entries
        .into_iter()
        .map(|entry| {
            normalize_playlist_entry_value(&entry)
                .ok_or_else(|| "Presentation playlist entry could not be normalized.".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let item_ids = entries
        .iter()
        .filter(|entry| entry.get("type").and_then(Value::as_str) == Some("presentation"))
        .filter_map(|entry| entry.get("itemId").and_then(Value::as_str))
        .map(|item_id| json!(item_id))
        .collect::<Vec<_>>();
    playlist.insert("items".to_string(), Value::Array(entries));
    playlist.insert("itemIds".to_string(), Value::Array(item_ids));
    Ok(())
}

fn unique_playlist_entry_title(base_title: &str, entries: &[Value]) -> String {
    let titles = entries
        .iter()
        .filter_map(|entry| entry.get("title").and_then(Value::as_str))
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .collect::<HashSet<_>>();
    if !titles.contains(base_title) {
        return base_title.to_string();
    }
    let mut index = 2;
    loop {
        let candidate = format!("{base_title} {index}");
        if !titles.contains(candidate.as_str()) {
            return candidate;
        }
        index += 1;
    }
}

fn unique_playlist_entry_id(entry_type: &str, title: &str, entries: &[Value]) -> String {
    let slug = playlist_slug(title);
    let base = format!(
        "{entry_type}-{}",
        if slug.is_empty() {
            "item"
        } else {
            slug.as_str()
        }
    );
    let ids = entries
        .iter()
        .filter_map(|entry| entry.get("id").and_then(Value::as_str))
        .collect::<HashSet<_>>();
    let mut candidate = base.clone();
    let mut index = 2;
    while ids.contains(candidate.as_str()) {
        candidate = format!("{base}-{index}");
        index += 1;
    }
    candidate
}

fn unique_presentation_entry_id(item_id: &str, entries: &[Value]) -> String {
    let base = format!("presentation-{item_id}");
    let ids = entries
        .iter()
        .filter_map(|entry| entry.get("id").and_then(Value::as_str))
        .collect::<HashSet<_>>();
    let mut candidate = base.clone();
    let mut index = 2;
    while ids.contains(candidate.as_str()) {
        candidate = format!("{base}-{index}");
        index += 1;
    }
    candidate
}

fn reorder_playlist_entries_by_anchors(
    entries: &mut Vec<Value>,
    entry_ids: &[String],
    anchors: &[Value],
    target_entry_id: &str,
    target_entry_index: usize,
    target_expected_entry: &Value,
    placement: &str,
) -> Result<Vec<String>, String> {
    if anchors.is_empty() || anchors.len() != entry_ids.len() {
        return Err(
            "Presentation playlist reorder entry anchors must match the requested entries."
                .to_string(),
        );
    }

    let mut source_indexes = Vec::with_capacity(anchors.len());
    let mut anchored_indexes = HashSet::new();
    for (position, anchor) in anchors.iter().enumerate() {
        let anchor = anchor.as_object().ok_or_else(|| {
            "Presentation playlist reorder entry anchor must be an object.".to_string()
        })?;
        let entry_index = optional_mutation_index(
            anchor,
            "entryIndex",
            "Presentation playlist reorder entry anchor index must be a non-negative integer.",
        )?
        .ok_or_else(|| {
            "Presentation playlist reorder entry anchor index must be a non-negative integer."
                .to_string()
        })?;
        let entry_id = required_mutation_string(
            anchor,
            "entryId",
            "Presentation playlist reorder entry anchor id is required.",
        )?;
        let expected_entry = anchor
            .get("expectedEntry")
            .filter(|value| value.is_object())
            .ok_or_else(|| "Presentation playlist expected entry must be an object.".to_string())?;
        if entry_ids.get(position).map(String::as_str) != Some(entry_id) {
            return Err(
                "Presentation playlist reorder entry anchor order no longer matches.".to_string(),
            );
        }
        if !anchored_indexes.insert(entry_index) {
            return Err("Presentation playlist reorder entry anchors must be unique.".to_string());
        }
        let current_entry = entries.get(entry_index).ok_or_else(|| {
            "Presentation playlist reorder entry anchor index is out of range.".to_string()
        })?;
        if current_entry.get("id").and_then(Value::as_str) != Some(entry_id)
            || current_entry != expected_entry
        {
            return Err(
                "Presentation playlist reorder entry anchor no longer matches.".to_string(),
            );
        }
        source_indexes.push(entry_index);
    }

    let target_entry = entries.get(target_entry_index).ok_or_else(|| {
        "Presentation playlist reorder target entry anchor index is out of range.".to_string()
    })?;
    if target_entry.get("id").and_then(Value::as_str) != Some(target_entry_id)
        || target_entry != target_expected_entry
    {
        return Err("Presentation playlist reorder target anchor no longer matches.".to_string());
    }
    if anchored_indexes.contains(&target_entry_index) {
        return Ok(Vec::new());
    }

    source_indexes.sort_unstable();
    let source_index_set = source_indexes.iter().copied().collect::<HashSet<_>>();
    let moved_entries = source_indexes
        .iter()
        .filter_map(|index| entries.get(*index).cloned())
        .collect::<Vec<_>>();
    let mut remaining_entries = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| (!source_index_set.contains(&index)).then_some(entry.clone()))
        .collect::<Vec<_>>();
    let remaining_target_index = target_entry_index.saturating_sub(
        source_indexes
            .iter()
            .filter(|index| **index < target_entry_index)
            .count(),
    );
    if remaining_target_index >= remaining_entries.len() {
        return Err(
            "Presentation playlist reorder target entry anchor could not be resolved.".to_string(),
        );
    }
    let insertion_index = if placement == "after" {
        remaining_target_index.saturating_add(1)
    } else {
        remaining_target_index
    };
    let moved_ids = moved_entries
        .iter()
        .filter_map(|entry| entry.get("id").and_then(Value::as_str).map(str::to_string))
        .collect::<Vec<_>>();
    remaining_entries.splice(insertion_index..insertion_index, moved_entries);
    *entries = remaining_entries;
    Ok(moved_ids)
}

fn reorder_playlist_entries_by_id(
    entries: &mut Vec<Value>,
    entry_ids: &[String],
    target_entry_id: &str,
    placement: &str,
) -> Result<Vec<String>, String> {
    let mut requested_counts = entry_ids
        .iter()
        .fold(HashMap::new(), |mut counts, entry_id| {
            *counts.entry(entry_id.as_str()).or_insert(0_usize) += 1;
            counts
        });
    let mut source_indexes = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some(entry_id) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        if let Some(remaining) = requested_counts.get_mut(entry_id) {
            if *remaining > 0 {
                *remaining -= 1;
                source_indexes.push(index);
            }
        }
    }
    if let Some((missing, _)) = requested_counts
        .iter()
        .find(|(_, remaining)| **remaining > 0)
    {
        return Err(format!(
            "Presentation playlist entry '{missing}' was not found."
        ));
    }
    if source_indexes.is_empty() {
        return Ok(Vec::new());
    }
    let target_index = entries
        .iter()
        .position(|entry| entry.get("id").and_then(Value::as_str) == Some(target_entry_id))
        .ok_or_else(|| "Presentation playlist reorder target was not found.".to_string())?;
    if source_indexes.contains(&target_index) {
        return Ok(Vec::new());
    }
    let source_index_set = source_indexes.iter().copied().collect::<HashSet<_>>();
    let moved_entries = source_indexes
        .iter()
        .filter_map(|index| entries.get(*index).cloned())
        .collect::<Vec<_>>();
    let mut remaining_entries = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| (!source_index_set.contains(&index)).then_some(entry.clone()))
        .collect::<Vec<_>>();
    let remaining_target_index = remaining_entries
        .iter()
        .position(|entry| entry.get("id").and_then(Value::as_str) == Some(target_entry_id))
        .ok_or_else(|| "Presentation playlist reorder target was not found.".to_string())?;
    let insertion_index = if placement == "after" {
        remaining_target_index.saturating_add(1)
    } else {
        remaining_target_index
    };
    let moved_ids = moved_entries
        .iter()
        .filter_map(|entry| entry.get("id").and_then(Value::as_str).map(str::to_string))
        .collect::<Vec<_>>();
    remaining_entries.splice(insertion_index..insertion_index, moved_entries);
    *entries = remaining_entries;
    Ok(moved_ids)
}

fn required_mutation_string_array(
    mutation: &Map<String, Value>,
    key: &str,
    message: &str,
) -> Result<Vec<String>, String> {
    mutation
        .get(key)
        .and_then(Value::as_array)
        .filter(|values| !values.is_empty())
        .ok_or_else(|| message.to_string())?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .ok_or_else(|| format!("{message} Values must be non-empty strings."))
        })
        .collect()
}

fn dedupe_mutation_strings(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

fn playlist_exists(playlists: &[Value], playlist_id: &str) -> bool {
    playlists
        .iter()
        .any(|playlist| playlist.get("id").and_then(Value::as_str) == Some(playlist_id))
}

fn playlist_object_mut<'a>(
    playlists: &'a mut [Value],
    playlist_id: &str,
) -> Result<&'a mut Map<String, Value>, String> {
    playlists
        .iter_mut()
        .find(|playlist| playlist.get("id").and_then(Value::as_str) == Some(playlist_id))
        .ok_or_else(|| "Presentation playlist was not found.".to_string())?
        .as_object_mut()
        .ok_or_else(|| "Presentation playlist must be an object.".to_string())
}

fn unique_collection_title(base_title: &str, values: &[Value]) -> String {
    let titles = values
        .iter()
        .filter_map(|value| value.get("title").and_then(Value::as_str))
        .map(str::trim)
        .collect::<HashSet<_>>();
    if !titles.contains(base_title) {
        return base_title.to_string();
    }
    let mut index = 2;
    loop {
        let candidate = format!("{base_title} {index}");
        if !titles.contains(candidate.as_str()) {
            return candidate;
        }
        index += 1;
    }
}

fn unique_copy_title(base_title: &str, values: &[Value]) -> String {
    let trimmed = base_title.trim();
    let base_title = if trimmed.is_empty() { "Media" } else { trimmed };
    let titles = values
        .iter()
        .filter_map(|value| value.get("title").and_then(Value::as_str))
        .map(str::trim)
        .collect::<HashSet<_>>();
    let mut index = 1;
    loop {
        let candidate = format!("{base_title} {index}");
        if !titles.contains(candidate.as_str()) {
            return candidate;
        }
        index += 1;
    }
}

fn unique_collection_id(prefix: &str, title: &str, values: &[Value]) -> String {
    let slug = title
        .to_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let base = format!("{prefix}-{}", if slug.is_empty() { "item" } else { &slug });
    let ids = values
        .iter()
        .filter_map(|value| value.get("id").and_then(Value::as_str))
        .collect::<HashSet<_>>();
    let mut candidate = base.clone();
    let mut index = 2;
    while ids.contains(candidate.as_str()) {
        candidate = format!("{base}-{index}");
        index += 1;
    }
    candidate
}

fn playlist_parent_id(playlists: &[Value], playlist: &Value) -> String {
    let parent_id = playlist
        .get("parentId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !parent_id.is_empty() && playlist_exists(playlists, parent_id) {
        parent_id.to_string()
    } else {
        String::new()
    }
}

fn playlist_visible_ids(playlists: &[Value]) -> Vec<String> {
    fn visit(playlists: &[Value], parent_id: &str, path: &HashSet<String>, ids: &mut Vec<String>) {
        for playlist in playlists {
            let Some(playlist_id) = playlist.get("id").and_then(Value::as_str) else {
                continue;
            };
            if playlist_parent_id(playlists, playlist) != parent_id || path.contains(playlist_id) {
                continue;
            }
            ids.push(playlist_id.to_string());
            let mut next_path = path.clone();
            next_path.insert(playlist_id.to_string());
            visit(playlists, playlist_id, &next_path, ids);
        }
    }

    let mut ids = Vec::new();
    visit(playlists, "", &HashSet::new(), &mut ids);
    ids
}

fn playlist_is_descendant(playlists: &[Value], candidate_id: &str, parent_id: &str) -> bool {
    let mut current_id = candidate_id.to_string();
    let mut visited = HashSet::new();
    while visited.insert(current_id.clone()) {
        let Some(current) = playlists.iter().find(|playlist| {
            playlist.get("id").and_then(Value::as_str) == Some(current_id.as_str())
        }) else {
            return false;
        };
        let Some(ancestor_id) = current
            .get("parentId")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        else {
            return false;
        };
        if ancestor_id == parent_id {
            return true;
        }
        current_id = ancestor_id.to_string();
    }
    false
}

fn playlist_root_ancestor_id(playlists: &[Value], playlist_id: &str) -> String {
    let mut root_id = playlist_id.to_string();
    let mut current_id = playlist_id.to_string();
    let mut visited = HashSet::new();
    while visited.insert(current_id.clone()) {
        let Some(current) = playlists.iter().find(|playlist| {
            playlist.get("id").and_then(Value::as_str) == Some(current_id.as_str())
        }) else {
            break;
        };
        let parent_id = playlist_parent_id(playlists, current);
        if parent_id.is_empty() {
            break;
        }
        root_id.clone_from(&parent_id);
        current_id = parent_id;
    }
    root_id
}

fn last_visible_playlist_descendant_id(playlists: &[Value], playlist_id: &str) -> String {
    let visible_ids = playlist_visible_ids(playlists);
    let Some(start_index) = visible_ids.iter().position(|id| id == playlist_id) else {
        return playlist_id.to_string();
    };
    let mut last_id = playlist_id.to_string();
    for id in visible_ids.iter().skip(start_index + 1) {
        if !playlist_is_descendant(playlists, id, playlist_id) {
            break;
        }
        last_id.clone_from(id);
    }
    last_id
}

fn playlist_descendant_ids(playlists: &[Value], playlist_id: &str) -> HashSet<String> {
    let mut ids = HashSet::from([playlist_id.to_string()]);
    loop {
        let before = ids.len();
        for playlist in playlists {
            let Some(id) = playlist.get("id").and_then(Value::as_str) else {
                continue;
            };
            let Some(parent_id) = playlist.get("parentId").and_then(Value::as_str) else {
                continue;
            };
            if ids.contains(parent_id) {
                ids.insert(id.to_string());
            }
        }
        if ids.len() == before {
            return ids;
        }
    }
}

/// The playlists a move names. One inside a folder that moves along keeps its place in that folder.
fn moved_playlist_ids(
    playlists: &[Value],
    mutation: &Map<String, Value>,
) -> Result<Vec<String>, String> {
    let ids = dedupe_mutation_strings(required_mutation_string_array(
        mutation,
        "playlistIds",
        "Presentation playlist ids are required.",
    )?);
    if !ids.iter().all(|id| playlist_exists(playlists, id)) {
        return Err("Presentation playlist was not found.".to_string());
    }
    Ok(ids
        .iter()
        .filter(|id| {
            !ids.iter()
                .any(|other| playlist_is_descendant(playlists, id, other))
        })
        .cloned()
        .collect())
}

fn reorder_presentation_playlist(
    playlists: &mut Vec<Value>,
    playlist_id: &str,
    target_id: &str,
    placement: &str,
) -> Result<(), String> {
    let dragged_index = playlists
        .iter()
        .position(|playlist| playlist.get("id").and_then(Value::as_str) == Some(playlist_id))
        .ok_or_else(|| "Presentation playlist was not found.".to_string())?;
    let target = playlists
        .iter()
        .find(|playlist| playlist.get("id").and_then(Value::as_str) == Some(target_id))
        .cloned()
        .ok_or_else(|| "Presentation playlist reorder target was not found.".to_string())?;
    if playlist_id == target_id {
        return Ok(());
    }
    if placement == "inside" {
        if target.get("type").and_then(Value::as_str) != Some("folder")
            || playlist_is_descendant(playlists, target_id, playlist_id)
        {
            return Ok(());
        }
        playlist_object_mut(playlists, playlist_id)?
            .insert("parentId".to_string(), json!(target_id));
        return Ok(());
    }
    if playlist_is_descendant(playlists, target_id, playlist_id) {
        return Ok(());
    }

    let mut dragged = playlists.remove(dragged_index);
    let next_parent_id = if placement == "after-root" {
        String::new()
    } else {
        target
            .get("parentId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let visible_ids = playlist_visible_ids(playlists);
    if !visible_ids.iter().any(|id| id == target_id) {
        playlists.insert(dragged_index.min(playlists.len()), dragged);
        return Ok(());
    }
    let anchor_id = if placement == "after-root" {
        let root_id = playlist_root_ancestor_id(playlists, target_id);
        last_visible_playlist_descendant_id(playlists, &root_id)
    } else if placement == "after" {
        last_visible_playlist_descendant_id(playlists, target_id)
    } else {
        target_id.to_string()
    };
    let Some(anchor_index) = playlists.iter().position(|playlist| {
        playlist.get("id").and_then(Value::as_str) == Some(anchor_id.as_str())
    }) else {
        playlists.insert(dragged_index.min(playlists.len()), dragged);
        return Ok(());
    };
    dragged
        .as_object_mut()
        .ok_or_else(|| "Presentation playlist must be an object.".to_string())?
        .insert("parentId".to_string(), json!(next_parent_id));
    let insert_index = if matches!(placement, "after" | "after-root") {
        anchor_index + 1
    } else {
        anchor_index
    };
    playlists.insert(insert_index.min(playlists.len()), dragged);
    Ok(())
}

fn required_mutation_string<'a>(
    mutation: &'a Map<String, Value>,
    key: &str,
    message: &str,
) -> Result<&'a str, String> {
    mutation
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| message.to_string())
}

pub fn mutate_media_library(
    path: &Path,
    mutation: &Value,
) -> Result<MediaLibraryMutationResult, String> {
    let workspace = shared_workspace(path)?;
    // The plan reads only the media and media libraries, as the UI's plan does.
    let current =
        json!({ "media": workspace["media"], "mediaLibraries": workspace["mediaLibraries"] });
    let mut result = plan_media_library_mutation(&current, mutation)?;
    let saved = if result.changed {
        save_read_document(path, workspace, &result.workspace)?
    } else {
        workspace
    };
    result.workspace =
        json!({ "mediaLibraries": saved["mediaLibraries"], "media": saved["media"] });
    Ok(result)
}

pub fn plan_media_library_mutation(
    workspace: &Value,
    mutation: &Value,
) -> Result<MediaLibraryMutationResult, String> {
    let mutation = mutation
        .as_object()
        .ok_or_else(|| "Media library mutation must be an object.".to_string())?;
    let operation = mutation
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "Media library mutation type is required.".to_string())?;
    let allowed = match operation {
        "create" => &["type", "baseTitle", "libraryType", "mediaType"][..],
        "duplicate" | "delete" => &["type", "libraryId"][..],
        "deleteMany" => &["type", "libraryIds"][..],
        "rename" => &["type", "libraryId", "title"][..],
        "reorder" => &[
            "type",
            "libraryId",
            "targetLibraryId",
            "placement",
            "mediaType",
        ][..],
        "moveParent" => &["type", "libraryId", "parentId", "mediaType"][..],
        "setCollapsed" => &["type", "libraryId", "collapsed"][..],
        "addAsset" => &["type", "libraryId", "mediaId"][..],
        _ => return Err("Unsupported media library mutation type.".to_string()),
    };
    validate_mutation_keys(mutation, allowed, "media library mutation")?;
    let document = workspace
        .as_object()
        .ok_or_else(|| "Workspace must be an object.".to_string())?;
    let mut media_libraries = value_array(document, "mediaLibraries")?;
    let mut media = value_array(document, "media")?;
    let original_media_libraries = media_libraries.clone();
    let original_media = media.clone();
    let mut selected_library_id = None;

    match operation {
        "create" => {
            let base_title = required_mutation_string(
                mutation,
                "baseTitle",
                "Media library base title is required.",
            )?;
            let library_type = required_mutation_string(
                mutation,
                "libraryType",
                "Media library type is required.",
            )?;
            if !matches!(library_type, "folder" | "playlist") {
                return Err("Media library type must be folder or playlist.".to_string());
            }
            let media_type = required_mutation_string(
                mutation,
                "mediaType",
                "Media library media type is required.",
            )?;
            if !matches!(media_type, "audio" | "graphics") {
                return Err("Media library media type must be audio or graphics.".to_string());
            }
            let title = unique_media_library_title(base_title, &media_libraries);
            let library_id = unique_media_library_id(&title, &media_libraries);
            media_libraries.push(json!({
                "id": library_id,
                "title": title,
                "type": library_type,
                "mediaType": media_type,
                "parentId": "",
                "collapsed": false,
                "itemFiles": [],
            }));
            selected_library_id = Some(library_id);
        }
        "duplicate" => {
            let library_id = required_mutation_string(
                mutation,
                "libraryId",
                "Media library mutation id is required.",
            )?;
            let (next_libraries, next_media, selected) =
                duplicate_media_library(workspace, library_id)?;
            media_libraries = next_libraries;
            media = next_media;
            selected_library_id = selected;
        }
        "rename" => {
            let library_id = required_mutation_string(
                mutation,
                "libraryId",
                "Media library mutation id is required.",
            )?;
            let title =
                required_mutation_string(mutation, "title", "Media library title is required.")?;
            let library = media_library_object_mut(&mut media_libraries, library_id)?;
            if library.get("title").and_then(Value::as_str) != Some(title) {
                library.insert("title".to_string(), json!(title));
            }
        }
        "reorder" => {
            let library_id = required_mutation_string(
                mutation,
                "libraryId",
                "Media library mutation id is required.",
            )?;
            let target_id = required_mutation_string(
                mutation,
                "targetLibraryId",
                "Media library reorder target is required.",
            )?;
            let placement = required_mutation_string(
                mutation,
                "placement",
                "Media library reorder placement is required.",
            )?;
            if !matches!(placement, "before" | "after" | "inside") {
                return Err("Media library reorder placement is invalid.".to_string());
            }
            let media_type = required_mutation_string(
                mutation,
                "mediaType",
                "Media library media type is required.",
            )?;
            if !matches!(media_type, "audio" | "graphics") {
                return Err("Media library media type must be audio or graphics.".to_string());
            }
            reorder_media_library(
                &mut media_libraries,
                library_id,
                target_id,
                placement,
                media_type,
            )?;
        }
        "moveParent" => {
            let library_id = required_mutation_string(
                mutation,
                "libraryId",
                "Media library mutation id is required.",
            )?;
            let parent_id = mutation
                .get("parentId")
                .and_then(Value::as_str)
                .ok_or_else(|| "Media library parent id is required.".to_string())?;
            let media_type = required_mutation_string(
                mutation,
                "mediaType",
                "Media library media type is required.",
            )?;
            if !matches!(media_type, "audio" | "graphics") {
                return Err("Media library media type must be audio or graphics.".to_string());
            }
            move_media_library_parent(&mut media_libraries, library_id, parent_id, media_type)?;
        }
        "setCollapsed" => {
            let library_id = required_mutation_string(
                mutation,
                "libraryId",
                "Media library mutation id is required.",
            )?;
            let collapsed = mutation
                .get("collapsed")
                .and_then(Value::as_bool)
                .ok_or_else(|| "Media library collapsed state is required.".to_string())?;
            let library = media_library_object_mut(&mut media_libraries, library_id)?;
            if library.get("collapsed").and_then(Value::as_bool) != Some(collapsed) {
                library.insert("collapsed".to_string(), json!(collapsed));
            }
        }
        "addAsset" => {
            let library_id = required_mutation_string(
                mutation,
                "libraryId",
                "Media library mutation id is required.",
            )?;
            let media_id =
                required_mutation_string(mutation, "mediaId", "Media asset id is required.")?;
            add_media_assets_to_library(&mut media_libraries, &media, library_id, &[media_id])?;
            selected_library_id = Some(library_id.to_string());
        }
        "delete" | "deleteMany" => {
            let ids = if operation == "delete" {
                vec![required_mutation_string(
                    mutation,
                    "libraryId",
                    "Media library mutation id is required.",
                )?
                .to_owned()]
            } else {
                required_mutation_string_array(
                    mutation,
                    "libraryIds",
                    "Media library ids are required.",
                )?
            };
            let (next_libraries, next_media, selected) = delete_media_library(workspace, &ids)?;
            media_libraries = next_libraries;
            media = next_media;
            selected_library_id = selected;
        }
        _ => unreachable!("media library mutation operation was validated above"),
    }
    let changed = media_libraries != original_media_libraries || media != original_media;
    Ok(MediaLibraryMutationResult {
        workspace: json!({ "mediaLibraries": media_libraries, "media": media }),
        changed,
        selected_library_id,
    })
}

type MediaLibraryChange = (Vec<Value>, Vec<Value>, Option<String>);

fn duplicate_media_library(
    workspace: &Value,
    library_id: &str,
) -> Result<MediaLibraryChange, String> {
    let document = workspace
        .as_object()
        .ok_or_else(|| "Workspace must be an object.".to_string())?;
    let mut libraries = value_array(document, "mediaLibraries")?;
    let mut media = value_array(document, "media")?;
    let source = libraries
        .iter()
        .find(|library| library.get("id").and_then(Value::as_str) == Some(library_id))
        .cloned()
        .ok_or_else(|| "Media library was not found.".to_string())?;
    let source_object = source
        .as_object()
        .ok_or_else(|| "Media library must be an object.".to_string())?;
    let is_smart = source_object.get("type").and_then(Value::as_str) == Some("smart");
    let title = copy_name(
        source_object.get("title").and_then(Value::as_str),
        libraries
            .iter()
            .map(|library| library.get("title").and_then(Value::as_str)),
    );
    let copy_id = unique_media_library_id(&title, &libraries);
    let mut library_copy = source_object.clone();
    library_copy.insert("id".to_string(), json!(copy_id));
    library_copy.insert("title".to_string(), json!(title));
    library_copy.insert(
        "parentId".to_string(),
        source_object
            .get("parentId")
            .cloned()
            .unwrap_or_else(|| json!("")),
    );
    library_copy.insert(
        "itemFiles".to_string(),
        source_object
            .get("itemFiles")
            .cloned()
            .unwrap_or_else(|| json!([])),
    );
    let mut copied_ids = HashMap::new();
    let copied_media = if is_smart {
        library_copy.remove("smartFiles");
        // Smart-library rows are a scanner result, not authored workspace data.
        // Keeping them out of this mutation means the persisted media index only
        // contains source-path settings; read_media derives the rows again for
        // both library identities after the metadata copy is committed.
        Vec::new()
    } else {
        let existing_media_ids = media
            .iter()
            .filter_map(|item| item.get("id").and_then(Value::as_str))
            .map(str::to_string)
            .collect::<HashSet<_>>();
        media
            .iter()
            .filter(|item| item.get("libraryId").and_then(Value::as_str) == Some(library_id))
            .map(|item| {
                let mut item = item
                    .as_object()
                    .cloned()
                    .ok_or_else(|| "Media entry must be an object.".to_string())?;
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| "Media entry id is required.".to_string())?;
                let copied = unique_copy_id(id, &existing_media_ids);
                copied_ids.insert(id.to_string(), copied.clone());
                item.insert("id".to_string(), json!(copied));
                item.insert("libraryId".to_string(), json!(copy_id));
                Ok(Value::Object(item))
            })
            .collect::<Result<Vec<_>, String>>()?
    };
    for key in [true, false].map(crate::remote_media::media_order_key) {
        for id in library_copy
            .get_mut(key)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(copied) = id.as_str().and_then(|id| copied_ids.get(id)) {
                *id = json!(copied);
            }
        }
    }
    libraries.push(Value::Object(library_copy));
    media.extend(copied_media);
    Ok((libraries, media, Some(copy_id)))
}

fn delete_media_library(
    workspace: &Value,
    library_ids: &[String],
) -> Result<MediaLibraryChange, String> {
    let document = workspace
        .as_object()
        .ok_or_else(|| "Workspace must be an object.".to_string())?;
    let libraries = value_array(document, "mediaLibraries")?;
    if library_ids
        .iter()
        .any(|id| !libraries.iter().any(|library| library["id"] == *id))
    {
        return Err("Media library was not found.".to_string());
    }
    let mut deleted_ids: HashSet<_> = library_ids.iter().cloned().collect();
    loop {
        let previous_len = deleted_ids.len();
        for library in &libraries {
            let Some(id) = library.get("id").and_then(Value::as_str) else {
                return Err("Media library id is required.".to_string());
            };
            if library
                .get("parentId")
                .and_then(Value::as_str)
                .is_some_and(|parent_id| deleted_ids.contains(parent_id))
            {
                deleted_ids.insert(id.to_string());
            }
        }
        if deleted_ids.len() == previous_len {
            break;
        }
    }
    let libraries = libraries
        .into_iter()
        .filter(|library| {
            library
                .get("id")
                .and_then(Value::as_str)
                .is_none_or(|id| !deleted_ids.contains(id))
        })
        .collect();
    let media = value_array(document, "media")?
        .into_iter()
        .filter(|item| {
            item.get("libraryId")
                .and_then(Value::as_str)
                .is_none_or(|id| !deleted_ids.contains(id))
        })
        .collect();
    Ok((libraries, media, None))
}

fn media_library_object_mut<'a>(
    libraries: &'a mut [Value],
    library_id: &str,
) -> Result<&'a mut Map<String, Value>, String> {
    libraries
        .iter_mut()
        .find(|library| library.get("id").and_then(Value::as_str) == Some(library_id))
        .ok_or_else(|| "Media library was not found.".to_string())?
        .as_object_mut()
        .ok_or_else(|| "Media library must be an object.".to_string())
}

fn media_library_is_descendant(libraries: &[Value], candidate_id: &str, ancestor_id: &str) -> bool {
    let mut current_id = candidate_id.to_string();
    let mut visited = HashSet::new();
    while visited.insert(current_id.clone()) {
        let Some(current) = libraries
            .iter()
            .find(|library| library.get("id").and_then(Value::as_str) == Some(current_id.as_str()))
        else {
            return false;
        };
        let Some(parent_id) = current
            .get("parentId")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        else {
            return false;
        };
        if parent_id == ancestor_id {
            return true;
        }
        current_id = parent_id.to_string();
    }
    false
}

pub fn plan_media_library_move(
    libraries: &[Value],
    sources: &[String],
    target: &str,
    placement: &str,
    media_type: &str,
) -> Result<Vec<Value>, String> {
    if !matches!(placement, "root" | "before" | "after" | "inside") {
        return Err("Media library reorder placement is invalid.".into());
    }
    // A library inside a folder that moves along keeps its place in that folder.
    let mut moved: Vec<_> = sources
        .iter()
        .filter(|id| {
            !sources
                .iter()
                .any(|other| media_library_is_descendant(libraries, id, other))
        })
        .collect();
    if placement == "after" {
        // Each one lands directly after the target, so the last goes first.
        moved.reverse();
    }
    let mut libraries = libraries.to_vec();
    for source in moved {
        if placement == "root" {
            move_media_library_parent(&mut libraries, source, "", media_type)?;
        } else {
            reorder_media_library(&mut libraries, source, target, placement, media_type)?;
        }
    }
    Ok(libraries)
}

fn reorder_media_library(
    libraries: &mut Vec<Value>,
    library_id: &str,
    target_id: &str,
    placement: &str,
    fallback_media_type: &str,
) -> Result<(), String> {
    let dragged_index = libraries
        .iter()
        .position(|library| library.get("id").and_then(Value::as_str) == Some(library_id))
        .ok_or_else(|| "Media library was not found.".to_string())?;
    let target = libraries
        .iter()
        .find(|library| library.get("id").and_then(Value::as_str) == Some(target_id))
        .cloned()
        .ok_or_else(|| "Media library reorder target was not found.".to_string())?;
    if library_id == target_id || media_library_is_descendant(libraries, target_id, library_id) {
        return Ok(());
    }
    let dragged_media_type = libraries[dragged_index]
        .get("mediaType")
        .and_then(Value::as_str)
        .unwrap_or(fallback_media_type);
    let target_media_type = target
        .get("mediaType")
        .and_then(Value::as_str)
        .unwrap_or(fallback_media_type);
    if dragged_media_type != target_media_type {
        return Ok(());
    }
    if placement == "inside" {
        if target.get("type").and_then(Value::as_str) != Some("folder")
            || media_library_is_descendant(libraries, target_id, library_id)
        {
            return Ok(());
        }
        let current_parent_id = libraries[dragged_index]
            .get("parentId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if current_parent_id == target_id {
            return Ok(());
        }
        media_library_object_mut(libraries, library_id)?
            .insert("parentId".to_string(), json!(target_id));
        return Ok(());
    }

    let mut dragged = libraries.remove(dragged_index);
    let target_index = libraries
        .iter()
        .position(|library| library.get("id").and_then(Value::as_str) == Some(target_id))
        .ok_or_else(|| "Media library reorder target was not found.".to_string())?;
    let parent_id = target
        .get("parentId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    dragged
        .as_object_mut()
        .ok_or_else(|| "Media library must be an object.".to_string())?
        .insert("parentId".to_string(), json!(parent_id));
    let insert_index = if placement == "after" {
        target_index + 1
    } else {
        target_index
    };
    libraries.insert(insert_index.min(libraries.len()), dragged);
    Ok(())
}

fn move_media_library_parent(
    libraries: &mut [Value],
    library_id: &str,
    parent_id: &str,
    fallback_media_type: &str,
) -> Result<(), String> {
    let library_media_type = libraries
        .iter()
        .find(|library| library.get("id").and_then(Value::as_str) == Some(library_id))
        .ok_or_else(|| "Media library was not found.".to_string())?
        .get("mediaType")
        .and_then(Value::as_str)
        .unwrap_or(fallback_media_type);
    if library_media_type != fallback_media_type {
        return Ok(());
    }
    if parent_id == library_id || media_library_is_descendant(libraries, parent_id, library_id) {
        return Ok(());
    }
    if !parent_id.is_empty() {
        let parent = libraries
            .iter()
            .find(|library| library.get("id").and_then(Value::as_str) == Some(parent_id))
            .ok_or_else(|| "Media library parent was not found.".to_string())?;
        if parent.get("type").and_then(Value::as_str) != Some("folder") {
            return Err("Media library parent must be a folder.".to_string());
        }
    }
    let library = media_library_object_mut(libraries, library_id)?;
    if library
        .get("parentId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        == parent_id
    {
        return Ok(());
    }
    library.insert("parentId".to_string(), json!(parent_id));
    Ok(())
}

pub fn add_media_assets_to_library(
    libraries: &mut [Value],
    media: &[Value],
    library_id: &str,
    ids: &[&str],
) -> Result<(), String> {
    if ids.is_empty() || ids.iter().any(|id| id.trim().is_empty()) {
        return Err("Media asset ids are required.".into());
    }
    let by_id: std::collections::HashMap<_, _> = media
        .iter()
        .filter_map(|item| Some((item["id"].as_str()?, item)))
        .collect();
    let files = ids
        .iter()
        .map(|id| {
            let item = by_id.get(id).ok_or("Media asset was not found.")?;
            item["assetFile"]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .ok_or("Media asset file is required.")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let shown: Vec<_> = libraries
        .iter()
        .find(|library| library["id"] == library_id)
        .map(|library| crate::remote_media::library_items(media, library))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    let library = media_library_object_mut(libraries, library_id)?;
    if library.get("type").and_then(Value::as_str) != Some("playlist") {
        return Err("Media assets can only be added to media playlists.".to_string());
    }
    let order = library
        .entry(crate::remote_media::media_order_key(
            by_id[ids[0]]["type"] == "audio",
        ))
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("Media playlist order must be an array.")?;
    for id in shown.iter().chain(ids) {
        if !order.iter().any(|entry| entry == id) {
            order.push(json!(id));
        }
    }
    let item_files = library
        .entry("itemFiles".to_string())
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| "Media playlist item files must be an array.".to_string())?;
    let mut existing: std::collections::HashSet<_> = item_files
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    for file in files {
        if existing.insert(file.to_owned()) {
            item_files.push(json!(file));
        }
    }
    Ok(())
}

fn unique_media_library_title(base_title: &str, libraries: &[Value]) -> String {
    unique_collection_title(base_title.trim(), libraries)
}

fn copy_name<'a>(
    name: Option<&str>,
    existing_names: impl Iterator<Item = Option<&'a str>>,
) -> String {
    let base = name.unwrap_or("Media").trim();
    let base = if base.is_empty() { "Media" } else { base };
    let names = existing_names
        .flatten()
        .map(|v| v.trim().to_lowercase())
        .collect::<HashSet<_>>();
    let mut index = 1;
    loop {
        let candidate = format!("{base} {index}");
        if !names.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        index += 1;
    }
}

fn unique_media_library_id(title: &str, libraries: &[Value]) -> String {
    let slug = title
        .to_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let base = format!(
        "media-library-{}",
        if slug.is_empty() { "library" } else { &slug }
    );
    let ids = libraries
        .iter()
        .filter_map(|library| library.get("id").and_then(Value::as_str))
        .collect::<HashSet<_>>();
    let mut candidate = base.clone();
    let mut index = 2;
    while ids.contains(candidate.as_str()) {
        candidate = format!("{base}-{index}");
        index += 1;
    }
    candidate
}

fn unique_copy_id(base_id: &str, ids: &HashSet<String>) -> String {
    let base = format!("{base_id}-copy");
    let mut candidate = base.clone();
    let mut index = 1;
    while ids.contains(&candidate) {
        index += 1;
        candidate = format!("{base}-{index}");
    }
    candidate
}

pub fn save_library_item(path: &Path, item: &Value) -> Result<WorkspaceDocument, String> {
    let id = item
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "Library item id is required.".to_string())?;
    let mut workspace = shared_workspace(path)?;
    let mut patch = Map::new();
    match workspace
        .presentations()
        .iter()
        .position(|entry| entry.get("id").and_then(Value::as_str) == Some(id))
    {
        Some(index) => workspace.set_presentation(index, item.clone()),
        None => {
            workspace.presentations_mut().push(Arc::new(item.clone()));
            let mut libraries = workspace
                .fields()
                .get("libraries")
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| "Libraries are required.".to_string())?;
            let target = libraries
                .first_mut()
                .and_then(Value::as_object_mut)
                .ok_or_else(|| "A default library is required.".to_string())?;
            let item_ids = target
                .entry("itemIds")
                .or_insert_with(|| Value::Array(Vec::new()));
            item_ids
                .as_array_mut()
                .ok_or_else(|| "Library item ids must be an array.".to_string())?
                .push(json!(id));
            patch.insert("libraries".into(), Value::Array(libraries));
        }
    }
    save_read_document(path, workspace, &Value::Object(patch))
}

pub fn save_library_items(path: &Path, items: &Value) -> Result<(), String> {
    let items = items
        .as_array()
        .ok_or_else(|| "Library items must be an array.".to_string())?;
    if items.is_empty() {
        return Err("Library items must not be empty.".to_string());
    }

    let mut item_ids = HashSet::with_capacity(items.len());
    for item in items {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| "Library item id is required.".to_string())?;
        if !item_ids.insert(id.to_string()) {
            return Err(format!("Duplicate library item id '{id}'."));
        }
    }

    let previous = shared_workspace(path)?;
    let mut workspace = previous.clone();
    let mut new_item_ids = Vec::new();
    {
        let library_items = workspace.presentations_mut();
        for item in items {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| "Library item id is required.".to_string())?;
            if let Some(existing) = library_items
                .iter_mut()
                .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id))
            {
                *existing = Arc::new(item.clone());
            } else {
                library_items.push(Arc::new(item.clone()));
                new_item_ids.push(id.to_string());
            }
        }
    }

    let document = workspace.fields_mut();
    if !new_item_ids.is_empty() {
        let libraries = document
            .get_mut("libraries")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "Libraries are required.".to_string())?;
        let target = libraries
            .first_mut()
            .and_then(Value::as_object_mut)
            .ok_or_else(|| "A default library is required.".to_string())?;
        let item_ids = target
            .entry("itemIds")
            .or_insert_with(|| Value::Array(Vec::new()));
        let item_ids = item_ids
            .as_array_mut()
            .ok_or_else(|| "Library item ids must be an array.".to_string())?;
        item_ids.extend(new_item_ids.into_iter().map(Value::String));
    }

    document.insert("workspacePath".to_string(), json!(path));
    document.insert("updatedAt".to_string(), json!(Utc::now().to_rfc3339()));
    content_themes::refresh_document(&previous, &mut workspace)?;
    write_workspace_files_with_assets(path, workspace, &[], &previous, None, &Value::Null)
        .map(|_| ())
}

pub fn delete_theme(
    path: &Path,
    theme_id: &str,
    slide_id: Option<&str>,
) -> Result<WorkspaceDocument, String> {
    let workspace = shared_workspace(path)?;
    let mut themes: Vec<Value> = workspace
        .collection("themes")
        .iter()
        .map(|theme| (**theme).clone())
        .collect();
    let index = themes
        .iter()
        .position(|theme| theme["id"].as_str() == Some(theme_id))
        .ok_or("Theme was not found.")?;
    if let Some(slide_id) = slide_id {
        let slides = themes[index]
            .get_mut("slides")
            .and_then(Value::as_array_mut)
            .ok_or("Theme layouts must be an array.")?;
        let index = slides
            .iter()
            .position(|slide| slide["id"].as_str() == Some(slide_id))
            .ok_or("Theme layout was not found.")?;
        slides.remove(index);
    } else {
        themes.remove(index);
    }
    save_read_document(path, workspace, &json!({ "themes": themes }))
}

pub fn save_named_collection(
    path: &Path,
    key: &str,
    value: &Value,
    id: &str,
) -> Result<WorkspaceDocument, String> {
    let mut workspace = shared_workspace(path)?;
    if crate::workspace_document::is_record_key(key) {
        let records = workspace.collection_mut(key);
        match records
            .iter()
            .position(|entry| entry.get("id").and_then(Value::as_str) == Some(id))
        {
            Some(index) => records[index] = Arc::new(value.clone()),
            None => records.push(Arc::new(value.clone())),
        }
        return save_read_document(path, workspace, &json!({}));
    }
    let mut patch = Map::new();
    let mut entries = workspace
        .fields()
        .get(key)
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| format!("{key} must be an array."))?;
    if let Some(existing) = entries
        .iter_mut()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id))
    {
        if key == "mediaLibraries"
            && existing["type"] == "smart"
            && value["type"] == "smart"
            && existing["sourcePath"] != value["sourcePath"]
        {
            let path = value["sourcePath"]
                .as_str()
                .ok_or("Choose a smart playlist folder.")?;
            if !Path::new(path).is_absolute() || !Path::new(path).is_dir() {
                return Err("Smart playlist folder is unavailable.".into());
            }
            let media: Vec<Value> = workspace
                .collection("media")
                .iter()
                .map(|item| (**item).clone())
                .collect();
            remember_smart_files(existing, &media)?;
            existing["sourcePath"] = json!(path);
            existing
                .as_object_mut()
                .ok_or("Invalid smart playlist.")?
                .remove("knownSources");
            let kept: Vec<Value> = media
                .into_iter()
                .filter(|item| item["libraryId"] != id)
                .collect();
            patch.insert("media".into(), Value::Array(kept));
        } else {
            *existing = value.clone();
        }
    } else {
        entries.push(value.clone());
    }
    patch.insert(key.into(), Value::Array(entries));
    save_read_document(path, workspace, &Value::Object(patch))
}

fn write_workspace_files_with_assets(
    path: &Path,
    workspace: WorkspaceDocument,
    additional_assets: &[SyncWorkspaceAsset],
    previous: &WorkspaceDocument,
    routing_token: Option<&str>,
    identities: &Value,
) -> Result<WorkspaceDocument, String> {
    let Changes {
        records: changed,
        keys: differing,
    } = changed_records(previous, &workspace)?;
    let changed_value = |key: &str, index: Option<usize>| match index {
        Some(index) => workspace
            .record(key, index)
            .ok_or_else(|| format!("Changed workspace record {key} {index} is missing.")),
        None => Ok(&workspace[key]),
    };
    // Unchanged records were validated and resolved when they were written.
    for (key, index) in &changed {
        let value = changed_value(key, *index)?;
        crate::native_compositor::validate_object_links(value)?;
        if !matches!(key.as_str(), "linkedTextContext" | "stageSceneResources") {
            crate::native_compositor::validate_stage_preview_fields(value)?;
        }
    }
    crate::macro_collections::validate_orders(workspace.fields())?;
    let folder = workspace_folder(path)?;
    let stamp = DatabaseStamp::read(path)?;
    let mut connection = storage::open(path, true)?;
    let transaction = storage::begin(&mut connection)?;
    let pending = workspace_target_path(folder, Path::new(WORKSPACE_TRANSACTION_DIRECTORY))?;
    if pending.exists() {
        // Only temporary copies are stored here. Published assets are immutable.
        fs::remove_dir_all(&pending).map_err(|error| error.to_string())?;
    }
    fs::create_dir(&pending).map_err(|error| error.to_string())?;
    let result = (|| -> Result<WorkspaceDocument, String> {
        stage_additional_workspace_assets(&pending, additional_assets)?;
        for (key, index) in &changed {
            validate_staged_workspace_charts(
                folder,
                &pending,
                changed_value(key, *index)?,
                additional_assets,
            )?;
        }
        let document = workspace.fields();
        let items = workspace.records("library").unwrap_or_default();
        validate_library_membership(document, &items)?;
        let existing = storage::media_index(&transaction)?;
        let media_unchanged = !differing.contains("media") && !differing.contains("mediaLibraries");
        let index_ready = storage::record_index_ready(&transaction)?;
        // Storage skips a table whose runtime records did not change, so it needs no stored form. Compare whole
        // lists: a removed record changes the list but no remaining record.
        let skipped =
            |key: &str| index_ready && storage::is_record_table(key) && !differing.contains(key);
        let mut persisted: Map<String, Value> = document
            .iter()
            .map(|(key, value)| {
                let value = if skipped(key) {
                    Value::Array(Vec::new())
                } else {
                    value.clone()
                };
                (key.clone(), value)
            })
            .collect();
        for key in crate::workspace_document::RECORD_KEYS {
            let records = workspace.collection(key);
            let list = if skipped(key) {
                Vec::new()
            } else {
                // With the record index ready, storage writes only the records that changed and reads just the id
                // of the others, so those need no copy. The media index is rebuilt from every media record.
                let mut copied = vec![!index_ready || key == "media"; records.len()];
                for (changed_key, index) in &changed {
                    match index {
                        _ if changed_key != key => {}
                        Some(index) => copied[*index] = true,
                        None => copied.fill(true),
                    }
                }
                records
                    .iter()
                    .zip(copied)
                    .map(|(record, copied)| {
                        if copied {
                            (**record).clone()
                        } else {
                            json!({ "id": record["id"] })
                        }
                    })
                    .collect()
            };
            persisted.insert(key.into(), Value::Array(list));
        }
        let media_index = if media_unchanged {
            existing.clone()
        } else {
            let resolved = resolve_media_index_paths(folder, existing.clone())?;
            store_media_index_paths(
                folder,
                write_media(folder, &pending, &persisted, &resolved, &HashSet::new())?,
            )?
        };
        persisted.remove("workspacePath");
        persisted.remove("mediaLibraries");
        persisted.remove("media");
        persisted.insert("storage".into(), json!({"layout": "sqlite"}));
        let mut persisted = Value::Object(persisted);
        crate::workspace_routing::strip(&mut persisted)?;
        store_managed_references(folder, &mut persisted)?;
        persisted["mediaIndex"] = media_index;
        storage::write(
            &transaction,
            &persisted,
            |field| {
                let (before, after) = if field == "media" {
                    (
                        existing.get(field)?.as_array()?.iter().collect(),
                        persisted["mediaIndex"]
                            .get(field)?
                            .as_array()?
                            .iter()
                            .collect(),
                    )
                } else {
                    // Compare runtime records before managed paths are converted to storage references.
                    (previous.records(field)?, workspace.records(field)?)
                };
                Some(storage::Snapshot { before, after })
            },
            identities,
        )?;
        if let Some(token) = routing_token {
            storage::write_routing_commit(&transaction, token)?;
        }
        for asset in additional_assets {
            crate::workspace_sync::verify_asset(
                &pending.join(&asset.relative_path),
                &asset.expected_fingerprint,
            )?;
        }
        publish_workspace_assets(folder, &pending)?;
        let mut saved =
            resolve_changed_records(folder, workspace.clone(), &persisted, changed.clone())?;
        if !media_unchanged {
            // Only the media and media libraries come from the media index; the other records do not depend on it.
            let mut media = runtime_media(folder, &persisted["mediaIndex"])?;
            let records = media["media"]
                .as_array()
                .ok_or("Workspace media must be an array.")?;
            saved.set_list("media", records, &workspace);
            saved.set_key("mediaLibraries", media["mediaLibraries"].take())?;
        }
        Ok(saved)
    })();
    let _ = fs::remove_dir_all(pending);
    let saved = result?;
    storage::commit(transaction)?;
    match stamp.after_own_commit(path)? {
        Some(after) => remember_document(path, after, saved.clone()),
        None => advance_cached_document(path, &stamp, None, |_| Ok(())),
    }
    Ok(saved)
}

/// The runtime `media` and `mediaLibraries` of a stored media index.
fn runtime_media(folder: &Path, index: &Value) -> Result<Value, String> {
    let (libraries, media) =
        read_media(folder, &resolve_media_index_paths(folder, index.clone())?)?;
    let mut records = json!({ "media": media, "mediaLibraries": libraries });
    resolve_managed_references(folder, &mut records)?;
    Ok(records)
}

/// What a save changes against the stored document.
struct Changes {
    /// The top-level values that differ, and for record arrays only the records that differ, by key and record
    /// index. Unchanged records were validated and resolved when they were written.
    records: Vec<(String, Option<usize>)>,
    /// Every top-level key whose value differs, including lists that only lost records.
    keys: HashSet<String>,
}

fn changed_records(
    previous: &WorkspaceDocument,
    workspace: &WorkspaceDocument,
) -> Result<Changes, String> {
    let mut changes = Changes {
        records: Vec::new(),
        keys: HashSet::new(),
    };
    let mut add = |key: &str, after: Option<Vec<&Value>>| {
        changes.keys.insert(key.to_string());
        match (previous.records(key), after) {
            (Some(before), Some(records))
                if records.iter().all(|record| record["id"].is_string()) =>
            {
                let before: HashMap<_, _> = before
                    .into_iter()
                    .map(|record| (&record["id"], record))
                    .collect();
                changes.records.extend(
                    records
                        .iter()
                        .enumerate()
                        .filter(|(_, record)| {
                            !before.get(&record["id"]).is_some_and(|before| {
                                crate::workspace_document::same(before, record)
                            })
                        })
                        .map(|(index, _)| (key.to_string(), Some(index))),
                );
            }
            _ => changes.records.push((key.to_string(), None)),
        }
    };
    for (key, value) in workspace.fields() {
        if !previous.holds(key, value) {
            add(
                key,
                value.as_array().map(|records| records.iter().collect()),
            );
        }
    }
    for key in crate::workspace_document::RECORD_KEYS {
        if !crate::workspace_document::same_records(
            previous.collection(key),
            workspace.collection(key),
        ) {
            add(key, workspace.records(key));
        }
    }
    Ok(changes)
}

/// What `resolve_workspace` would answer for a saved workspace whose media index did not change: the runtime
/// document with the stored form of each changed record resolved again.
fn resolve_changed_records(
    folder: &Path,
    mut workspace: WorkspaceDocument,
    persisted: &Value,
    mut changed: Vec<(String, Option<usize>)>,
) -> Result<WorkspaceDocument, String> {
    // Saving splits the machine routing out of these keys, so their stored form never reads back unchanged.
    for key in ["screenConfig", "audioInputs"] {
        if !changed.iter().any(|(changed, _)| changed == key) {
            changed.push((key.into(), None));
        }
    }
    let keys: HashSet<String> = changed.iter().map(|(key, _)| key.clone()).collect();
    for (key, index) in changed {
        let Some(stored) = persisted.get(&key) else {
            continue;
        };
        let mut target = match index {
            Some(index) => stored
                .get(index)
                .cloned()
                .ok_or_else(|| format!("Stored workspace record {key} {index} is missing."))?,
            None => stored.clone(),
        };
        map_managed_references(&mut target, Some(&key), &mut |value| {
            resolve_managed_reference(folder, value)
        })?;
        match (key.as_str(), index) {
            ("themes", Some(_)) => normalize_propresentation_theme_opacity(&mut target),
            ("themes", None) => target
                .as_array_mut()
                .ok_or("Workspace themes must be an array.")?
                .iter_mut()
                .for_each(normalize_propresentation_theme_opacity),
            ("stageLayouts" | "masks", Some(_)) => {
                normalize_imported_canvas_documents(std::slice::from_mut(&mut target))?
            }
            ("stageLayouts" | "masks", None) => normalize_imported_canvas_documents(
                target
                    .as_array_mut()
                    .ok_or("Workspace canvas documents must be an array.")?,
            )?,
            _ => {}
        }
        match index {
            Some(index) => workspace.set_record(&key, index, target)?,
            None => workspace.set_key(&key, target)?,
        }
    }
    // Normalized on read as in `resolve_workspace`.
    let root = workspace.fields_mut();
    if keys.contains("playlist") {
        let playlists = normalize_playlists_value(&root["playlist"]);
        root.insert("playlist".into(), playlists);
    }
    if keys.contains("screenConfig") {
        let screen_config =
            settings::normalize_workspace_screen_config_value(&root["screenConfig"]);
        crate::output_canvas::validate_screen_config_map(&screen_config)?;
        root.insert("screenConfig".into(), screen_config);
    }
    if keys.contains("groupSettings") {
        let group_settings =
            settings::normalize_workspace_group_settings_value(&root["groupSettings"]);
        root.insert("groupSettings".into(), group_settings);
    }
    if keys.contains("keyMappings") {
        let key_mappings = settings::normalize_workspace_key_mappings_value(&root["keyMappings"]);
        root.insert("keyMappings".into(), key_mappings);
    }
    validate_manifest(root)?;
    Ok(workspace)
}

/// Applies `edit` to the runtime `media` and `mediaLibraries` lists and stores only the media index, without
/// reading or rewriting the rest of the workspace. Answers the lists before and after, or `None` when unchanged.
pub(crate) fn save_media_records(
    path: &Path,
    edit: impl FnOnce(&mut Value) -> Result<(), String>,
) -> Result<Option<(Value, Value)>, String> {
    let folder = workspace_folder(path)?;
    let before = read_media_value(path)?;
    let stamp = DatabaseStamp::read(path)?;
    let mut connection = storage::open(path, true)?;
    let transaction = storage::begin(&mut connection)?;
    let existing = storage::media_index(&transaction)?;
    let mut after = before.clone();
    edit(&mut after)?;
    if after == before {
        return Ok(None);
    }
    let records = after
        .as_object()
        .ok_or("Media records must be an object.")?;
    let previous: HashMap<_, _> = before["media"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|media| (&media["id"], media))
        .collect();
    // Marker actions point into other collections, so the whole workspace is read only when an edited audio
    // record has markers, or when media a marker may target was removed.
    let media = records["media"]
        .as_array()
        .ok_or("Workspace media must be an array.")?;
    let markers = |media: &Value| {
        media["type"] == "audio"
            && media["markers"]
                .as_array()
                .is_some_and(|markers| !markers.is_empty())
    };
    let targets_shrank = before["mediaLibraries"] != after["mediaLibraries"]
        || previous.len() > media.len()
        || media
            .iter()
            .any(|media| !previous.contains_key(&media["id"]));
    if media.iter().any(|media| {
        markers(media) && (targets_shrank || previous.get(&media["id"]) != Some(&media))
    }) {
        let workspace = shared_workspace(path)?;
        let mut document = workspace.fields().clone();
        document.insert("media".into(), after["media"].clone());
        document.insert("mediaLibraries".into(), after["mediaLibraries"].clone());
        validate_audio_marker_dependencies(
            &document,
            &workspace.records("library").unwrap_or_default(),
            &listed(&document, "media"),
        )?;
    }
    let unchanged = media
        .iter()
        .filter(|media| previous.get(&media["id"]) == Some(media))
        .filter_map(|media| media["id"].as_str())
        .collect();
    let resolved = resolve_media_index_paths(folder, existing.clone())?;
    let pending = workspace_target_path(folder, Path::new(WORKSPACE_TRANSACTION_DIRECTORY))?;
    if pending.exists() {
        // Only temporary copies are stored here. Published assets are immutable.
        fs::remove_dir_all(&pending).map_err(|error| error.to_string())?;
    }
    fs::create_dir(&pending).map_err(|error| error.to_string())?;
    let result = (|| {
        let index = store_media_index_paths(
            folder,
            write_media(folder, &pending, records, &resolved, &unchanged)?,
        )?;
        storage::write_media_index(&transaction, &existing, &index)?;
        publish_workspace_assets(folder, &pending)?;
        runtime_media(folder, &index)
    })();
    let _ = fs::remove_dir_all(pending);
    let saved = result?;
    storage::commit(transaction)?;
    advance_cached_document(path, &stamp, stamp.after_own_commit(path)?, |document| {
        let previous = document.clone();
        let media = saved["media"]
            .as_array()
            .ok_or("Workspace media must be an array.")?;
        document.set_list("media", media, &previous);
        document.set_key("mediaLibraries", saved["mediaLibraries"].clone())
    });
    Ok(Some((before, saved)))
}

fn publish_workspace_assets(folder: &Path, staged: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    collect_transaction_files(staged, staged, &mut files)?;
    for relative in files {
        let source = staged.join(&relative);
        let target = workspace_target_path(folder, &relative)?;
        if target.exists() {
            if target.is_file() && files_have_equal_contents(&source, &target)? {
                continue;
            }
            return Err(format!(
                "Workspace asset already exists: {}",
                target.display()
            ));
        }
        let parent = target
            .parent()
            .ok_or("Workspace asset has no parent folder.")?;
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let target = workspace_target_path(folder, &relative)?;
        sync_file(&source)?;
        crate::workspace_sync::replace_file_atomically(&source, &target)?;
        sync_directory_chain(parent, folder)?;
    }
    Ok(())
}

fn stage_additional_workspace_assets(
    staged_folder: &Path,
    additional_assets: &[SyncWorkspaceAsset],
) -> Result<(), String> {
    let mut paths = HashSet::new();
    for asset in additional_assets {
        let relative = &asset.relative_path;
        let source = &asset.source_path;
        let relative_text = relative.to_string_lossy();
        let relative = validated_workspace_relative_path(&relative_text)?;
        let mut components = relative.components();
        if components.next() != Some(Component::Normal("Media".as_ref()))
            || !matches!(components.next(), Some(Component::Normal(name)) if name == "Assets" || name == "Charts")
        {
            return Err(
                "Synchronization assets must be stored under Media/Assets or Media/Charts.".into(),
            );
        }
        if !paths.insert(relative.clone()) {
            return Err("Synchronization asset paths must be unique.".into());
        }
        let metadata = fs::symlink_metadata(source).map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err("Additional workspace asset source must be a regular file.".into());
        }

        let destination = workspace_target_path(staged_folder, &relative)?;
        let parent = destination
            .parent()
            .ok_or("Additional workspace asset folder is required.")?;
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let destination = workspace_target_path(staged_folder, &relative)?;
        fs::copy(source, &destination).map_err(|error| error.to_string())?;
        crate::workspace_sync::verify_asset(&destination, &asset.expected_fingerprint)?;
    }
    Ok(())
}

fn validate_staged_workspace_charts(
    folder: &Path,
    staged: &Path,
    value: &Value,
    assets: &[SyncWorkspaceAsset],
) -> Result<(), String> {
    if assets.is_empty() {
        return validate_workspace_charts(&workspace_path(folder), value);
    }
    match value {
        Value::Object(object) => {
            if let Some(chart) = object.get("chordChart") {
                let mut chart: crate::chord_chart::ChordChart =
                    serde_json::from_value(chart.clone())
                        .map_err(|error| format!("Invalid chord chart: {error}"))?;
                let paths = std::iter::once(&chart.source_path).chain(chart.page_paths.iter());
                let mapped = paths
                    .map(|path| {
                        assets
                            .iter()
                            .find(|asset| folder.join(&asset.relative_path) == Path::new(path))
                    })
                    .collect::<Vec<_>>();
                if mapped.iter().any(Option::is_some) {
                    if mapped.iter().any(Option::is_none) {
                        return Err(
                            "Synchronized charts require all source and page assets.".into()
                        );
                    }
                    let mut mapped = mapped.into_iter().map(|asset| {
                        staged
                            .join(&asset.expect("Validated chart asset").relative_path)
                            .to_string_lossy()
                            .into_owned()
                    });
                    chart.source_path = mapped.next().expect("Chart source path");
                    chart.page_paths = mapped.collect();
                    crate::chord_chart::validate(staged, &chart)?;
                } else {
                    crate::chord_chart::validate(folder, &chart)?;
                }
            }
            for child in object.values() {
                validate_staged_workspace_charts(folder, staged, child, assets)?;
            }
        }
        Value::Array(values) => {
            for child in values {
                validate_staged_workspace_charts(folder, staged, child, assets)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_workspace_charts(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(object) = value.as_object() {
        if let Some(chart) = object.get("chordChart") {
            let chart: crate::chord_chart::ChordChart = serde_json::from_value(chart.clone())
                .map_err(|error| format!("Invalid chord chart: {error}"))?;
            let folder = path
                .parent()
                .ok_or("Workspace path has no parent folder.")?;
            crate::chord_chart::validate(folder, &chart)?;
        }
        for child in object.values() {
            validate_workspace_charts(path, child)?;
        }
    } else if let Some(values) = value.as_array() {
        for child in values {
            validate_workspace_charts(path, child)?;
        }
    }
    Ok(())
}

pub(crate) fn sync_validation_errors(document: &Map<String, Value>, download: bool) -> Vec<String> {
    let items = presentations_in(document);
    let items = items.as_deref();
    let mut checks = vec![
        items
            .map_err(Clone::clone)
            .and_then(|items| validate_library_membership(document, items)),
        validate_clear_groups(document.get("clearGroups")),
        validate_media_effect_presets(document.get("mediaEffectPresets")),
        validate_transition_presets(document.get("transitionPresets")),
    ];
    if download {
        checks.extend([
            items.map_err(Clone::clone).and_then(|items| {
                validate_audio_marker_dependencies(document, items, &listed(document, "media"))
            }),
            items
                .map_err(Clone::clone)
                .and_then(|items| validate_slide_transitions(document, items)),
            validate_layer_transitions(document, &listed(document, "media")),
            crate::audience_looks::validate_transitions(document.get("audienceLooks")),
        ]);
    }
    checks.into_iter().filter_map(Result::err).collect()
}

/// The records of an array key of a whole workspace object, none when it is missing.
fn listed<'a>(document: &'a Map<String, Value>, key: &str) -> Vec<&'a Value> {
    document
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect()
}

/// The presentations of a whole workspace object.
fn presentations_in(document: &Map<String, Value>) -> Result<Vec<&Value>, String> {
    Ok(document
        .get("library")
        .and_then(Value::as_array)
        .ok_or("Workspace presentations must be an array.")?
        .iter()
        .collect())
}

/// `document` holds the other keys of the workspace, `items` its presentations.
fn validate_library_membership(
    document: &Map<String, Value>,
    items: &[&Value],
) -> Result<(), String> {
    let mut ids = HashSet::new();
    for item in items {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .ok_or("Presentation ID is required.")?;
        if !ids.insert(id) {
            return Err(format!("Duplicate presentation ID '{id}'."));
        }
    }
    let libraries = document
        .get("libraries")
        .and_then(Value::as_array)
        .ok_or("Workspace libraries must be an array.")?;
    let mut library_ids = HashSet::new();
    let mut listed = HashSet::new();
    for library in libraries {
        let id = library
            .get("id")
            .and_then(Value::as_str)
            .ok_or("Library ID is required.")?;
        if !library_ids.insert(id) {
            return Err(format!("Duplicate library ID '{id}'."));
        }
        let item_ids = library
            .get("itemIds")
            .and_then(Value::as_array)
            .ok_or("Library presentation IDs must be an array.")?;
        for item in item_ids {
            let item_id = item
                .as_str()
                .ok_or("Library presentation ID is required.")?;
            if !ids.contains(item_id) {
                return Err(format!(
                    "Library '{id}' references missing presentation '{item_id}'."
                ));
            }
            listed.insert(item_id);
        }
    }
    if let Some(id) = ids.difference(&listed).next() {
        return Err(format!("Presentation '{id}' belongs to no library."));
    }
    Ok(())
}

fn write_media(
    source_folder: &Path,
    output_folder: &Path,
    workspace: &Map<String, Value>,
    existing: &Value,
    unchanged: &HashSet<&str>,
) -> Result<Value, String> {
    let source_root = source_folder.join("Media");
    let output_root = output_folder.join("Media");
    let assets = output_root.join("Assets");
    fs::create_dir_all(&assets).map_err(|error| error.to_string())?;
    let mut settings = existing
        .get("settings")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut media_libraries = value_array(workspace, "mediaLibraries")?;
    for library in &media_libraries {
        validate_audio_playlist_options(library)?;
        if let Some(mode) = library.get("audioPlaylistMode") {
            if !matches!(mode.as_str(), Some("stop" | "next" | "repeat"))
                || library.get("type").and_then(Value::as_str) != Some("playlist")
                || library.get("mediaType").and_then(Value::as_str) != Some("audio")
            {
                return Err(
                    "Audio playlist mode requires an audio playlist and stop, next or repeat."
                        .into(),
                );
            }
        }
    }
    let smart_library_ids = media_libraries
        .iter()
        .filter_map(Value::as_object)
        .filter(|library| library.get("type").and_then(Value::as_str) == Some("smart"))
        .filter_map(|library| library.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect::<HashSet<_>>();
    // A newly linked folder has no media records yet; its files keep the import defaults of this moment.
    for library in media_libraries.iter().filter_map(Value::as_object) {
        let (Some("smart"), Some(id), Some(root)) = (
            library.get("type").and_then(Value::as_str),
            library.get("id").and_then(Value::as_str),
            library.get("sourcePath").and_then(Value::as_str),
        ) else {
            continue;
        };
        let known = existing["libraries"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|known| known["id"] == id && known["sourcePath"] == root);
        if known {
            continue;
        }
        let behavior = smart_library_behavior(library)?;
        for media in scan_media_files(Path::new(root), id, behavior)? {
            let path = media["sourcePath"]
                .as_str()
                .ok_or("Missing scanned media path.")?;
            if !settings.contains_key(path) {
                store_media_background_settings(
                    &mut settings,
                    &media,
                    Some(Path::new(path)),
                    true,
                )?;
            }
        }
    }
    let mut media_entries = Vec::new();

    let mut paths = WorkspacePaths::new(source_folder);
    let mut persisted_asset_files = HashMap::new();
    let stored: HashMap<_, _> = existing["media"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|record| record["file"].is_string())
        .filter_map(|record| Some((record["id"].as_str()?, record)))
        .filter(|(id, _)| unchanged.contains(id))
        .collect();
    let managed_files: HashSet<_> = existing["media"]
        .as_array()
        .ok_or("Missing media records.")?
        .iter()
        .filter_map(|record| record["file"].as_str())
        .collect();
    for media in value_array(workspace, "media")? {
        // Checking every file on disk for each edit makes saving slow in a large library.
        if let Some(record) = media["id"].as_str().and_then(|id| stored.get(id)) {
            media_entries.push((*record).clone());
            continue;
        }
        validate_media_runtime_settings(&media)?;
        let source_path = media
            .get("sourcePath")
            .and_then(Value::as_str)
            .map(PathBuf::from);
        let asset_file = media
            .get("assetFile")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(validated_workspace_relative_path)
            .transpose()?;
        if media
            .get("libraryId")
            .and_then(Value::as_str)
            .is_some_and(|library_id| smart_library_ids.contains(library_id))
        {
            store_media_background_settings(&mut settings, &media, source_path.as_deref(), true)?;
            continue;
        }
        let source = source_path
            .as_ref()
            .filter(|path| path.is_file())
            .cloned()
            .map(|path| (path, false))
            .or_else(|| {
                asset_file
                    .as_ref()
                    .map(|path| (source_root.join(path), true))
            });
        let external = media.get("externalSource").and_then(Value::as_bool) == Some(true);
        let Some((source, workspace_asset)) =
            source.filter(|(path, asset)| !asset || path.is_file())
        else {
            if external {
                let source = source_path
                    .as_deref()
                    .ok_or("External media requires a source path.")?;
                store_media_background_settings(&mut settings, &media, Some(source), false)?;
                let mut entry = media
                    .as_object()
                    .cloned()
                    .ok_or("Media entry must be an object.")?;
                for key in [
                    "assetFile",
                    "sourcePath",
                    "sourceUrl",
                    "thumbnailUrl",
                    "missing",
                    "thumbnailMissing",
                    "externalSource",
                ] {
                    entry.remove(key);
                }
                entry.insert("externalPath".into(), json!(source));
                media_entries.push(Value::Object(entry));
            } else if let Some(asset_file) = asset_file {
                let mut entry = media
                    .as_object()
                    .cloned()
                    .ok_or("Media entry must be an object.")?;
                for key in [
                    "assetFile",
                    "sourcePath",
                    "sourceUrl",
                    "thumbnailUrl",
                    "missing",
                    "thumbnailMissing",
                ] {
                    entry.remove(key);
                }
                entry.insert(
                    "file".into(),
                    json!(asset_file.to_string_lossy().replace('\\', "/")),
                );
                media_entries.push(Value::Object(entry));
            } else {
                return Err("Media source is missing and has no managed asset reference.".into());
            }
            continue;
        };
        if workspace_asset {
            validate_existing_workspace_path(&source_root, &source)?;
        }
        // Media imported while their file was missing keep their original location until relinked.
        let external = external && !workspace_asset;
        let mut file_name = String::new();
        if external {
            store_media_background_settings(&mut settings, &media, Some(&source), false)?;
        } else {
            let known = media["assetFile"].as_str().filter(|file| {
                managed_files.contains(file)
                    && source == source_root.join(file)
                    && file
                        .strip_prefix("Assets/")
                        .and_then(|name| name.split_once('-'))
                        .is_some_and(|(len, rest)| {
                            len.parse::<u64>().is_ok()
                                && rest.split_once('.').is_some_and(|(hash, _)| {
                                    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
                                })
                        })
            });
            if let Some(file) = known {
                paths.file(&Path::new("Media").join(file))?;
                file_name = file.trim_start_matches("Assets/").to_owned();
            } else {
                let (marker, _) = crate::workspace_sync::asset_fingerprint(&source)?;
                file_name = crate::workspace_sync::marker_file_name(&marker)?.to_owned();
                let persisted_destination = workspace_target_path(
                    source_folder,
                    &Path::new("Media/Assets").join(&file_name),
                )?;
                let staged = assets.join(&file_name);
                if persisted_destination.exists() {
                    if source != persisted_destination {
                        crate::workspace_sync::verify_asset(&persisted_destination, &marker)?;
                    }
                } else if !staged.exists() {
                    fs::copy(&source, &staged).map_err(|error| error.to_string())?;
                    crate::workspace_sync::verify_asset(&staged, &marker)?;
                }
            }
        }
        let mut entry = media
            .as_object()
            .cloned()
            .ok_or_else(|| "Media entry must be an object.".to_string())?;
        entry.remove("assetFile");
        entry.remove("sourcePath");
        entry.remove("sourceUrl");
        entry.remove("thumbnailUrl");
        entry.remove("missing");
        entry.remove("thumbnailMissing");
        entry.remove("externalSource");
        if let Some(file) = entry.get("thumbnailFile").and_then(Value::as_str) {
            // The thumbnail is already in this workspace; only its location needs checking.
            paths.file(&Path::new("Media").join(validated_workspace_relative_path(file)?))?;
        }
        if external {
            entry.insert("externalPath".to_string(), json!(source));
            media_entries.push(Value::Object(entry));
            continue;
        }
        let persisted_file = format!("Assets/{file_name}");
        if let Some(original_file) = media.get("assetFile").and_then(Value::as_str) {
            persisted_asset_files.insert(original_file.to_string(), persisted_file.clone());
        }
        entry.insert("file".to_string(), json!(persisted_file));
        media_entries.push(Value::Object(entry));
    }
    let mut smart_sources: HashMap<&str, std::collections::BTreeSet<&str>> = HashMap::new();
    let workspace_media = workspace.get("media").and_then(Value::as_array);
    // Marker actions target other records, so stored markers must not outlive their media item.
    let sources = workspace_media
        .into_iter()
        .flatten()
        .filter_map(|media| media["sourcePath"].as_str())
        .map(|path| path.replace('\\', "/"))
        .collect::<HashSet<_>>();
    for (path, entry) in &mut settings {
        if !sources.contains(&path.replace('\\', "/")) {
            if let Some(entry) = entry.as_object_mut() {
                entry.remove("markers");
            }
        }
    }
    for media in workspace_media.into_iter().flatten() {
        if let (Some(library_id), Some(path)) = (
            media
                .get("libraryId")
                .and_then(Value::as_str)
                .filter(|id| smart_library_ids.contains(*id)),
            media.get("sourcePath").and_then(Value::as_str),
        ) {
            smart_sources.entry(library_id).or_default().insert(path);
        }
    }
    for library in media_libraries.iter_mut().filter_map(Value::as_object_mut) {
        if library.get("type").and_then(Value::as_str) != Some("smart") {
            continue;
        }
        let id = library
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        match smart_sources.get(id.as_str()) {
            Some(paths) => library.insert("knownSources".into(), json!(paths)),
            None => library.remove("knownSources"),
        };
    }
    for library in &mut media_libraries {
        if let Some(files) = library.get_mut("itemFiles").and_then(Value::as_array_mut) {
            for file in files {
                if let Some(persisted_file) = file
                    .as_str()
                    .and_then(|file| persisted_asset_files.get(file))
                {
                    *file = json!(persisted_file);
                }
            }
        }
    }
    Ok(json!({
        "libraries": media_libraries,
        "media": media_entries,
        "settings": Value::Object(settings)
    }))
}

const MEDIA_ITEM_FIELDS: [&str; 17] = [
    "imageDelaySeconds",
    "imageDurationSeconds",
    "backgroundNextCue",
    "audioPlayback",
    "audioLoopCount",
    "audioLoopTime",
    "markers",
    "mediaScale",
    "mediaAlignment",
    "mediaFlipX",
    "mediaFlipY",
    "mediaRotation",
    "mediaCrop",
    "mediaCropTop",
    "mediaCropRight",
    "mediaCropBottom",
    "mediaCropLeft",
];

fn store_media_background_settings(
    settings: &mut Map<String, Value>,
    media: &Value,
    source_path: Option<&Path>,
    smart: bool,
) -> Result<(), String> {
    if let Some(path) = source_path {
        let key = path.to_string_lossy().to_string();
        if let Some(entry) = settings.get_mut(&key).and_then(Value::as_object_mut) {
            entry.remove("mediaEffectPresetId");
        }
        let has_thumbnail = media.get("thumbnailFile").is_some()
            || settings
                .get(&key)
                .is_some_and(|entry| entry.get("thumbnailFile").is_some());
        if has_thumbnail {
            let entry = settings.entry(key).or_insert_with(|| json!({}));
            let object = entry
                .as_object_mut()
                .ok_or("Media settings must be objects.")?;
            for key in ["thumbnailFile", "thumbnailTimeSeconds"] {
                object.remove(key);
                if let Some(value) = media.get(key) {
                    object.insert(key.into(), value.clone());
                }
            }
        }
    }
    // Smart folder files are read again on every load, so their built-in values are stored too. Otherwise
    // later import defaults would change them.
    if !smart
        && ![
            "mediaDesaturate",
            "mediaEffects",
            "mediaEffectPresetId",
            "mediaHardwareDecoding",
            "mediaBrightness",
            "mediaContrast",
            "mediaHue",
            "mediaSaturation",
            "mediaTransport",
            "audioRouting",
            "audioPreviewTrim",
            "backgroundBehavior",
            "backgroundEndBehavior",
            "backgroundPlayback",
            "backgroundScale",
            "backgroundTransition",
        ]
        .iter()
        .chain(&MEDIA_ITEM_FIELDS)
        .any(|key| media.get(key).is_some())
    {
        return Ok(());
    }
    let mut value = json!({
        "backgroundBehavior": media.get("backgroundBehavior").and_then(Value::as_str).unwrap_or("foreground"),
        "backgroundEndBehavior": media.get("backgroundEndBehavior").and_then(Value::as_str).unwrap_or("hold"),
        "backgroundPlayback": media.get("backgroundPlayback").and_then(Value::as_str).unwrap_or("stop"),
        "backgroundScale": media.get("backgroundScale").and_then(Value::as_str).unwrap_or("fit"),
        "backgroundTransition": media.get("backgroundTransition").and_then(Value::as_str).unwrap_or("none")
    });
    for key in [
        "thumbnailFile",
        "thumbnailTimeSeconds",
        "mediaDesaturate",
        "mediaEffects",
        "mediaEffectPresetId",
        "mediaHardwareDecoding",
        "mediaBrightness",
        "mediaContrast",
        "mediaHue",
        "mediaSaturation",
        "mediaTransport",
        "audioRouting",
        "audioPreviewTrim",
    ]
    .into_iter()
    .chain(MEDIA_ITEM_FIELDS)
    {
        if let Some(field) = media.get(key) {
            value[key] = field.clone();
        }
    }
    if smart && media["type"] == "audio" && media.get("audioPlayback").is_none() {
        value["audioPlayback"] = json!("stop");
    }
    if let Some(path) = source_path {
        settings.insert(path.to_string_lossy().to_string(), value);
    }
    Ok(())
}

fn workspace_array(workspace: &impl crate::WorkspaceRead, key: &str) -> Result<Vec<Value>, String> {
    Ok(workspace[key].as_array().cloned().unwrap_or_default())
}

fn value_array(document: &Map<String, Value>, key: &str) -> Result<Vec<Value>, String> {
    Ok(document
        .get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

/// Standard base64 with padding, as data URLs need it.
pub(crate) fn base64(bytes: &[u8]) -> String {
    propresenter_proto::base64_encode(bytes)
}

pub(crate) fn safe_name(value: &str, fallback: &str) -> String {
    let name: String = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect();
    let name = name.trim_matches('-');
    if name.is_empty() {
        fallback.to_string()
    } else {
        name.to_string()
    }
}

const WORKSPACE_VERSION: u64 = 1;

/// The workspace default and every presentation and slide transition must be playable.
fn validate_slide_transitions(
    document: &Map<String, Value>,
    items: &[&Value],
) -> Result<(), String> {
    let defined = |value: Option<&Value>| value.filter(|value| !value.is_null()).cloned();
    let mut transitions = vec![defined(document.get("slideTransition"))];
    for item in items {
        transitions.push(defined(item.get("transition")));
        for slide in item
            .get("slides")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            transitions.push(defined(slide.get("transition")));
        }
    }
    transitions
        .iter()
        .flatten()
        .try_for_each(crate::native_transitions::validate)
}

/// The media, prop and message layer defaults, every prop's own transition and every
/// media selection transition must be playable.
/// `media` holds the media records of the workspace.
fn validate_layer_transitions(
    document: &Map<String, Value>,
    media: &[&Value],
) -> Result<(), String> {
    crate::native_transitions::validate_layer_defaults(document.get("layerTransitions"))?;
    let items = |key: &str| {
        document
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    for prop in items("props") {
        if let Some(transition) = prop.get("transition").filter(|value| !value.is_null()) {
            crate::native_transitions::validate(transition)?;
        }
    }
    for media in media {
        if let Some(transition) = media.get("backgroundTransition") {
            crate::native_transitions::media_transition(
                transition
                    .as_str()
                    .ok_or("Media transition must be a string.")?,
            )?;
        }
    }
    Ok(())
}

/// Transition favorites: named, uniquely identified library transitions.
pub fn new_transition_preset(name: &str, transition: Value) -> Result<Value, String> {
    if name.trim().is_empty() {
        return Err("transition.favoriteNameRequired".into());
    }
    crate::native_transitions::validate(&transition)?;
    Ok(json!({"id":Uuid::new_v4().to_string(),"name":name.trim(),"transition":transition}))
}

fn validate_transition_presets(value: Option<&Value>) -> Result<(), String> {
    let Some(value) = value else {
        return Ok(());
    };
    let presets = value
        .as_array()
        .ok_or("transitionPresets must be an array.")?;
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    for preset in presets {
        let object = preset
            .as_object()
            .ok_or("Transition favorite must be an object.")?;
        if object
            .keys()
            .any(|key| !["id", "name", "transition"].contains(&key.as_str()))
        {
            return Err("Unknown transition favorite field.".into());
        }
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or("Transition favorite id is required.")?;
        // ProPresenter identifies presets by UUID.
        if Uuid::parse_str(id).is_err() {
            return Err("Transition favorite id must be a UUID.".into());
        }
        if !ids.insert(id) {
            return Err("Transition favorite ids must be unique.".into());
        }
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .ok_or("Transition favorite name is required.")?;
        if !names.insert(name.trim().to_lowercase()) {
            return Err("Transition favorite names must be unique.".into());
        }
        crate::native_transitions::validate(
            object
                .get("transition")
                .ok_or("Transition favorite transition is required.")?,
        )?;
    }
    Ok(())
}

fn validate_manifest(manifest: &Map<String, Value>) -> Result<(), String> {
    if manifest.get("schema").and_then(Value::as_str) != Some("presenter-orbit.workspace")
        || manifest.get("version").and_then(Value::as_u64) != Some(WORKSPACE_VERSION)
    {
        return Err(
            "Workspace database must use schema presenter-orbit.workspace version 1.".to_string(),
        );
    }
    Ok(())
}

fn normalize_playlists_value(value: &Value) -> Value {
    Value::Array(
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(normalize_playlist_value)
            .collect(),
    )
}

fn normalize_playlist_value(value: &Value) -> Option<Value> {
    let mut playlist = value.as_object()?.clone();
    let entries = playlist
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(normalize_playlist_entry_value)
        .collect::<Vec<_>>();
    let item_ids = entries
        .iter()
        .filter(|entry| entry.get("type").and_then(Value::as_str) == Some("presentation"))
        .filter_map(|entry| entry.get("itemId").and_then(Value::as_str))
        .map(|item_id| Value::String(item_id.to_string()))
        .collect();
    playlist.insert("items".to_string(), Value::Array(entries));
    playlist.insert("itemIds".to_string(), Value::Array(item_ids));
    Some(Value::Object(playlist))
}

fn normalize_playlist_entry_value(value: &Value) -> Option<Value> {
    let mut entry = value.as_object()?.clone();
    if entry.remove("isHidden") == Some(json!(true)) {
        entry.insert("hidden".into(), json!(true));
    }
    let entry_type = match entry.get("type").and_then(Value::as_str) {
        Some("header") => "header",
        Some("placeholder") => "placeholder",
        _ => "presentation",
    };

    if entry_type == "presentation" {
        let item_id = playlist_scalar_string(entry.get("itemId"))
            .filter(|value| !value.is_empty())
            .or_else(|| {
                playlist_scalar_string(entry.get("id")).filter(|value| !value.is_empty())
            })?;
        let id = playlist_scalar_string(entry.get("id"))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| format!("presentation-{item_id}"));
        entry.insert("id".to_string(), Value::String(id));
        entry.insert("type".to_string(), Value::String(entry_type.to_string()));
        entry.insert("itemId".to_string(), Value::String(item_id));
        return Some(Value::Object(entry));
    }

    let fallback_title = if entry_type == "header" {
        "Header"
    } else {
        "Placeholder"
    };
    let title = playlist_scalar_string(entry.get("title"))
        .filter(|value| !value.is_empty())
        .or_else(|| playlist_scalar_string(entry.get("name")).filter(|value| !value.is_empty()))
        .unwrap_or_else(|| fallback_title.to_string());
    let id = playlist_scalar_string(entry.get("id"))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("{}-{}", entry_type, playlist_slug(&title)));
    entry.insert("id".to_string(), Value::String(id));
    entry.insert("type".to_string(), Value::String(entry_type.to_string()));
    entry.insert("title".to_string(), Value::String(title));
    Some(Value::Object(entry))
}

fn playlist_scalar_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(value) => Some(value.clone()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Number(value) => Some(value.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn playlist_slug(value: &str) -> String {
    let mut slug = String::new();
    let mut separator = false;
    for character in value.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            separator = false;
        } else if !separator && !slug.is_empty() {
            slug.push('-');
            separator = true;
        }
    }
    slug.trim_matches('-').to_string()
}

fn read_media(folder: &Path, media_index: &Value) -> Result<(Vec<Value>, Vec<Value>), String> {
    let mut libraries = array_field(media_index, "libraries")?;
    for library in &mut libraries {
        unlink_foreign_smart_folder(library)?;
    }
    let mut media = Vec::new();
    let mut paths = WorkspacePaths::new(folder);
    for entry in array_field(media_index, "media")? {
        let entry = entry
            .as_object()
            .ok_or_else(|| "Media index entry must be an object.".to_string())?;
        let external_path = entry.get("externalPath").and_then(Value::as_str);
        let file = match external_path {
            Some(path) => path,
            None => entry
                .get("file")
                .and_then(Value::as_str)
                .ok_or_else(|| "Media file is required.".to_string())?,
        };
        let (path, found) = if let Some(external_path) = external_path {
            let path = PathBuf::from(external_path);
            if !path.is_absolute() && !is_foreign_absolute(external_path) {
                return Err("External media path must be absolute.".into());
            }
            let found = path.is_file();
            (path, found)
        } else {
            paths.file(&Path::new("Media").join(validated_workspace_relative_path(file)?))?
        };
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let media_type = media_type_for_extension(&extension);
        let title = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("Media")
            .to_string();
        let mut item = entry.clone();
        item.remove("file");
        item.remove("externalPath");
        item.insert(
            "id".to_string(),
            entry
                .get("id")
                .filter(|value| value.as_str().is_some_and(|id| !id.is_empty()))
                .cloned()
                .unwrap_or_else(|| json!(format!("media-{}", safe_name(file, "asset")))),
        );
        item.insert(
            "title".to_string(),
            entry
                .get("title")
                .filter(|value| value.as_str().is_some_and(|title| !title.is_empty()))
                .cloned()
                .unwrap_or_else(|| json!(title)),
        );
        item.insert(
            "type".to_string(),
            entry
                .get("type")
                .filter(|value| value.as_str().is_some_and(|kind| !kind.is_empty()))
                .cloned()
                .unwrap_or_else(|| json!(media_type)),
        );
        if external_path.is_some() {
            item.insert("externalSource".to_string(), json!(true));
        } else {
            item.insert("assetFile".to_string(), json!(file));
        }
        item.insert("sourcePath".to_string(), json!(path));
        item.insert("sourceUrl".to_string(), json!(file_url(&path)?));
        item.insert("missing".into(), json!(!found));
        if external_path.is_some() {
            apply_media_background_settings(&mut item, &path, media_index);
            // Settings are shared per file; each linked item keeps its own markers and transform.
            for key in MEDIA_ITEM_FIELDS {
                match entry.get(key) {
                    Some(value) => item.insert(key.into(), value.clone()),
                    None => item.remove(key),
                };
            }
        }
        apply_media_thumbnail_url(&mut item, &mut paths)?;
        validate_media_runtime_settings(&Value::Object(item.clone()))?;
        media.push(Value::Object(item));
    }
    let mut media_ids = media
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect::<HashSet<_>>();
    for library in libraries.iter().filter_map(Value::as_object) {
        let is_smart = library.get("type").and_then(Value::as_str) == Some("smart");
        let source_path = library.get("sourcePath").and_then(Value::as_str);
        if !is_smart {
            continue;
        }
        let portable_ids = smart_file_ids(library)?;
        if let Some(source_path) = source_path {
            let library_id = library
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let behavior = smart_library_behavior(library)?;
            let mut scanned = scan_media_files(Path::new(source_path), library_id, behavior)?;
            for media in &mut scanned {
                let Some(item) = media.as_object_mut() else {
                    continue;
                };
                let Some(base_id) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let relative = smart_relative(
                    Path::new(source_path),
                    Path::new(
                        item.get("sourcePath")
                            .and_then(Value::as_str)
                            .ok_or("Missing scanned media path.")?,
                    ),
                )?;
                let base_id = portable_ids.get(&relative).map_or(base_id, String::as_str);
                let mut media_id = base_id.to_string();
                if media_ids.contains(&media_id) {
                    let library_suffix = safe_name(library_id, "library");
                    let base = format!("{base_id}-{library_suffix}");
                    media_id = base.clone();
                    let mut suffix = 2;
                    while media_ids.contains(&media_id) {
                        media_id = format!("{base}-{suffix}");
                        suffix += 1;
                    }
                }
                item.insert("id".to_string(), json!(&media_id));
                media_ids.insert(media_id);
                let Some(path) = item
                    .get("sourcePath")
                    .and_then(Value::as_str)
                    .map(PathBuf::from)
                else {
                    continue;
                };
                apply_media_background_settings(item, &path, media_index);
                apply_media_thumbnail_url(item, &mut paths)?;
                validate_media_runtime_settings(&Value::Object(item.clone()))?;
            }
            let found = scanned
                .iter()
                .filter_map(|item| item.get("sourcePath").and_then(Value::as_str))
                .map(PathBuf::from)
                .collect::<HashSet<_>>();
            for path in known_smart_sources(library, Path::new(source_path))? {
                if found.contains(&path) {
                    continue;
                }
                let extension = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let media_type = media_type_for_extension(&extension);
                if media_type == "media" {
                    return Err(format!(
                        "Known smart-folder source '{}' is not a media file.",
                        path.display()
                    ));
                }
                let mut entry = smart_media_entry(&path, library_id, media_type, behavior)?;
                let item = entry
                    .as_object_mut()
                    .ok_or("Smart media entry must be an object.")?;
                if let Some(id) = portable_ids.get(&smart_relative(Path::new(source_path), &path)?)
                {
                    item.insert("id".into(), json!(id));
                }
                if !media_ids.insert(item["id"].as_str().unwrap_or_default().to_string()) {
                    continue;
                }
                item.insert("missing".into(), json!(true));
                apply_media_background_settings(item, &path, media_index);
                apply_media_thumbnail_url(item, &mut paths)?;
                validate_media_runtime_settings(&entry)?;
                scanned.push(entry);
            }
            media.extend(scanned);
        }
    }
    Ok((libraries, media))
}

fn apply_media_thumbnail_url(
    item: &mut Map<String, Value>,
    paths: &mut WorkspacePaths,
) -> Result<(), String> {
    item.remove("thumbnailUrl");
    item.remove("thumbnailMissing");
    if let Some(file) = item.get("thumbnailFile").and_then(Value::as_str) {
        let relative = validated_workspace_relative_path(file)?;
        let (thumbnail, found) = paths.file(&Path::new("Media").join(relative))?;
        if found {
            item.insert("thumbnailUrl".into(), json!(file_url(&thumbnail)?));
        } else {
            item.insert("thumbnailMissing".into(), json!(true));
        }
    }
    Ok(())
}

fn validate_audio_marker_dependencies(
    document: &Map<String, Value>,
    items: &[&Value],
    media: &[&Value],
) -> Result<(), String> {
    let mut smart_targets = HashSet::new();
    for library in document
        .get("mediaLibraries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|v| v["type"] == "smart" && v.get("smartFiles").is_some())
    {
        smart_targets.extend(
            smart_file_ids(library.as_object().ok_or("Invalid smart playlist.")?)?.into_values(),
        );
    }
    for audio in media.iter().filter(|media| media["type"] == "audio") {
        validate_media_runtime_settings(audio)?;
        for marker in audio
            .get("markers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let mut ids = HashSet::new();
            for action in marker["actions"]
                .as_array()
                .ok_or("Audio marker actions must be an array.")?
            {
                let id = action["id"]
                    .as_str()
                    .filter(|id| !id.trim().is_empty())
                    .ok_or("Audio marker action id is required.")?;
                if !ids.insert(id) {
                    return Err("Audio marker action ids must be unique.".into());
                }
                if action.get("delaySeconds").is_some_and(|delay| {
                    delay
                        .as_f64()
                        .is_none_or(|delay| !delay.is_finite() || delay < 0.0)
                }) {
                    return Err("Audio marker action delay is invalid.".into());
                }
                let kind = action["type"]
                    .as_str()
                    .ok_or("Audio marker action type is required.")?;
                let collection = match kind {
                    "media" => Some("media"),
                    "macro" => Some("macros"),
                    "message" => Some("messages"),
                    "presentation" => Some("library"),
                    "playlist" => Some("playlist"),
                    "prop" => Some("props"),
                    "stage" => Some("stageLayouts"),
                    "audience-look" => Some("audienceLooks"),
                    "video-input" => Some("videoInputs"),
                    "audio-input" if action.get("targetId").is_some() => Some("audioInputs"),
                    "mask" => Some("masks"),
                    "timer" => Some("countdownTimers"),
                    "clear-group" => Some("clearGroups"),
                    "communication" => Some("communicationDevices"),
                    _ => None,
                };
                if let Some(collection) = collection {
                    let target = action["targetId"]
                        .as_str()
                        .filter(|target| !target.is_empty())
                        .ok_or("Audio marker action target is required.")?;
                    if collection == "media" && smart_targets.contains(target) {
                        continue;
                    }
                    let mut entries: Box<dyn Iterator<Item = &Value>> = if collection == "library" {
                        Box::new(items.iter().copied())
                    } else if collection == "media" {
                        Box::new(media.iter().copied())
                    } else {
                        Box::new(
                            document
                                .get(collection)
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten(),
                        )
                    };
                    if !entries.any(|entry| {
                        entry["id"].as_str() == Some(target)
                            || entry["sourceId"].as_str() == Some(target)
                    }) {
                        return Err(format!("Audio marker action target is missing: {target}"));
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_media_runtime_settings(media: &Value) -> Result<(), String> {
    if media
        .get("mediaHardwareDecoding")
        .is_some_and(|mode| !matches!(mode.as_str(), Some("automatic" | "disabled")))
    {
        return Err("Media hardware decoding must be automatic or disabled.".into());
    }
    if media
        .get("mediaEffectPresetId")
        .is_some_and(|id| !id.as_str().is_some_and(|id| !id.trim().is_empty()))
    {
        return Err("A media effect preset link requires a preset id.".into());
    }
    if let Some(markers) = media.get("markers") {
        let mut ids = HashSet::new();
        for marker in markers
            .as_array()
            .ok_or("Media markers must be an array.")?
        {
            if let Some(color) = marker.get("color") {
                if !color.as_str().is_some_and(|color| {
                    color.len() == 7
                        && color.starts_with('#')
                        && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
                }) {
                    return Err("Playback marker color must be a six-digit hex color.".into());
                }
            }
            if media["type"] == "audio" {
                let id = marker["id"]
                    .as_str()
                    .filter(|id| !id.trim().is_empty())
                    .ok_or("Audio marker id is required.")?;
                if !ids.insert(id) {
                    return Err("Audio marker ids must be unique.".into());
                }
                if marker["title"]
                    .as_str()
                    .is_none_or(|title| title.trim().is_empty())
                    || marker["timeSeconds"]
                        .as_f64()
                        .is_none_or(|time| !time.is_finite() || time < 0.0)
                    || !marker["actions"].is_array()
                {
                    return Err(
                        "Audio marker title, finite non-negative time and actions are required."
                            .into(),
                    );
                }
            }
            if let Some(repeat) = marker.get("repeatOnLoop") {
                if !repeat.is_boolean() {
                    return Err("Media marker repeatOnLoop must be a boolean.".into());
                }
            }
            if marker
                .get("repeatOnLoop")
                .is_none_or(|repeat| repeat == &json!(true))
                && media["type"] == "video"
            {
                if let Some(transport) = media.get("mediaTransport") {
                    crate::output_playback::validate_media_transport(transport)?;
                    let time = marker
                        .get("timeSeconds")
                        .and_then(Value::as_f64)
                        .filter(|time| time.is_finite())
                        .ok_or("Repeating media marker time must be finite.")?;
                    if time < transport["inSeconds"].as_f64().expect("validated in point")
                        || transport["outSeconds"]
                            .as_f64()
                            .is_some_and(|end| time >= end)
                    {
                        return Err(
                            "Repeating media marker must be within its media trim range.".into(),
                        );
                    }
                }
            }
        }
    }
    crate::output_scene::validate_media_color_effects(media)?;
    if let Some(effect) = media.get("mediaDesaturate") {
        if !matches!(
            media.get("type").and_then(Value::as_str),
            Some("image") | Some("video")
        ) || !effect.is_boolean()
        {
            return Err("Desaturation requires an image/video asset and a boolean setting.".into());
        }
    }
    if let Some(transport) = media.get("mediaTransport") {
        if media.get("type").and_then(Value::as_str) != Some("video") {
            return Err("Media transport settings require a video asset.".into());
        }
        crate::output_playback::validate_media_transport(transport)?;
    }
    if let Some(trim) = media.get("audioPreviewTrim") {
        let start = trim["inSeconds"]
            .as_f64()
            .filter(|time| time.is_finite() && *time >= 0.);
        let valid_end = start.is_some_and(|start| {
            trim.get("outSeconds").is_some_and(|end| {
                end.is_null()
                    || end
                        .as_f64()
                        .is_some_and(|end| end.is_finite() && end > start)
            })
        });
        if media["type"] != "audio"
            || !valid_end
            || trim.as_object().is_none_or(|trim| trim.len() != 2)
        {
            return Err(
                "Audio preview trim requires a valid in point and an optional out point.".into(),
            );
        }
    }
    for (key, may_be_zero) in [("imageDelaySeconds", true), ("imageDurationSeconds", false)] {
        if media.get(key).is_some_and(|value| {
            media["type"] != "image"
                || !value.as_f64().is_some_and(|seconds| {
                    seconds.is_finite() && (seconds > 0. || may_be_zero && seconds == 0.)
                })
        }) {
            return Err(format!("{key} requires an image and a valid time."));
        }
    }
    if let Some(cue) = media.get("backgroundNextCue") {
        if !matches!(media["type"].as_str(), Some("image" | "video"))
            || cue.as_str().is_none_or(str::is_empty)
        {
            return Err("The next cue requires a visual asset and a target.".into());
        }
    }
    if let Some(playback) = media.get("audioPlayback") {
        if media.get("type").and_then(Value::as_str) != Some("audio")
            || !matches!(
                playback.as_str(),
                Some("stop" | "next" | "loop" | "loop-count" | "loop-time")
            )
        {
            return Err("Audio playback behavior is invalid.".into());
        }
        if playback == "loop-count"
            && !media["audioLoopCount"]
                .as_u64()
                .is_some_and(|count| count > 0 && count <= u32::MAX as u64)
        {
            return Err("Audio loop count is invalid.".into());
        }
        if playback == "loop-time"
            && !media["audioLoopTime"]
                .as_f64()
                .is_some_and(|time| time.is_finite() && time > 0.0)
        {
            return Err("Audio loop time is invalid.".into());
        }
    }
    if let Some(routing) = media.get("audioRouting") {
        if !matches!(
            media.get("type").and_then(Value::as_str),
            Some("audio" | "video")
        ) {
            return Err("Per-asset audio routing requires an audio or video asset.".into());
        }
        crate::native_audio::validate_audio_routing(routing)?;
    }
    Ok(())
}

fn validate_media_effect_presets(value: Option<&Value>) -> Result<(), String> {
    let Some(value) = value else {
        return Ok(());
    };
    let presets = value
        .as_array()
        .ok_or("mediaEffectPresets must be an array.")?;
    let mut ids = HashSet::new();
    let mut titles = HashSet::new();
    for preset in presets {
        let object = preset
            .as_object()
            .ok_or("Media effect preset must be an object.")?;
        if object
            .keys()
            .any(|key| !["id", "title", "effects", "mediaEffects"].contains(&key.as_str()))
        {
            return Err("Unknown media effect preset field.".into());
        }
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or("Media effect preset id is required.")?;
        if !ids.insert(id) {
            return Err("Media effect preset ids must be unique.".into());
        }
        let title = object
            .get("title")
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .ok_or("Media effect preset title is required.")?;
        if !titles.insert(title.trim().to_lowercase()) {
            return Err("Media effect preset titles must be unique.".into());
        }
        let effects = object
            .get("effects")
            .and_then(Value::as_object)
            .ok_or("Media effect preset effects must be an object.")?;
        let fields = [
            "mediaHue",
            "mediaSaturation",
            "mediaBrightness",
            "mediaContrast",
        ];
        if effects.len() != fields.len() || fields.iter().any(|key| !effects.contains_key(*key)) {
            return Err("Media effect presets require four canonical color adjustments.".into());
        }
        crate::native_compositor::validate_object_color_effects(effects)?;
        if let Some(chain) = object.get("mediaEffects") {
            crate::native_media_effects::validate_chain(chain)?;
        }
    }
    Ok(())
}

fn validate_capture_presets(value: Option<&Value>) -> Result<(), String> {
    let presets = value
        .and_then(Value::as_array)
        .ok_or("recordingPresets must be an array.")?;
    let mut ids = HashSet::new();
    let mut active = false;
    for entry in presets {
        if let Some(value) = entry.get("active") {
            let selected = value
                .as_bool()
                .ok_or("Recording preset active must be a boolean.")?;
            if selected && std::mem::replace(&mut active, true) {
                return Err("Only one recording preset may be active.".into());
            }
        }
        if let Some(config) = entry.get("capture") {
            let preset: crate::capture::CapturePreset = serde_json::from_value(config.clone())
                .map_err(|error| format!("Invalid recording preset: {error}"))?;
            preset.validate()?;
            if entry.get("id").and_then(Value::as_str) != Some(preset.id.as_str())
                || entry.get("title").and_then(Value::as_str) != Some(preset.title.as_str())
            {
                return Err(
                    "Recording preset identity must match its capture configuration.".into(),
                );
            }
            if !ids.insert(preset.id) {
                return Err("Duplicate recording preset id.".into());
            }
        }
    }
    Ok(())
}

fn validate_changed_clear_group_icons(
    previous: &WorkspaceDocument,
    document: &Map<String, Value>,
) -> Result<(), String> {
    for group in document
        .get("clearGroups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(data) = group.get("imageData").and_then(Value::as_str) else {
            continue;
        };
        let unchanged = previous
            .get("clearGroups")
            .and_then(Value::as_array)
            .and_then(|groups| groups.iter().find(|old| old.get("id") == group.get("id")))
            .is_some_and(|old| old.get("imageData") == group.get("imageData"));
        if !unchanged {
            crate::macro_image::validate_data(data)?;
        }
    }
    Ok(())
}

fn validate_changed_macro_images(
    previous: &WorkspaceDocument,
    document: &Map<String, Value>,
) -> Result<(), String> {
    let Some(macros) = document.get("macros").and_then(Value::as_array) else {
        return Ok(());
    };
    for item in macros {
        if item.get("imageType").and_then(Value::as_str) != Some("ImageTypeCustom") {
            continue;
        }
        let old = previous
            .get("macros")
            .and_then(Value::as_array)
            .and_then(|items| items.iter().find(|old| old.get("id") == item.get("id")));
        if old.is_some_and(|old| {
            old.get("imageData") == item.get("imageData")
                && old.get("imageType") == item.get("imageType")
        }) {
            continue;
        }
        let data = item
            .get("imageData")
            .and_then(Value::as_str)
            .ok_or("Custom macro image data is required.")?;
        crate::macro_image::validate_data(data)?;
    }
    Ok(())
}

fn apply_media_background_settings(item: &mut Map<String, Value>, path: &Path, index: &Value) {
    let path_key = path.to_string_lossy().replace('\\', "/");
    let Some(settings) = index
        .get("settings")
        .and_then(Value::as_object)
        .and_then(|settings| {
            settings
                .iter()
                .find_map(|(key, value)| (key.replace('\\', "/") == path_key).then_some(value))
        })
        .and_then(Value::as_object)
    else {
        return;
    };
    for (key, value) in settings {
        item.insert(key.clone(), value.clone());
    }
}

pub fn scan_media_folder(folder: &Path) -> Result<Value, String> {
    if !folder.is_dir() {
        return Ok(json!({ "library": Value::Null, "media": [] }));
    }
    let resolved = folder.canonicalize().map_err(|error| error.to_string())?;
    let id = format!(
        "smart-{}",
        safe_name(&resolved.to_string_lossy(), "playlist")
    );
    let title = resolved
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("Smart Playlist");
    Ok(json!({
        "library": { "id": id, "title": title, "type": "smart", "sourcePath": resolved },
        "media": scan_media_files(&resolved, &id, None)?
    }))
}

/// The import behavior of a smart folder applies unless a file has its own setting.
fn smart_library_behavior(library: &Map<String, Value>) -> Result<Option<&str>, String> {
    library
        .get("backgroundBehavior")
        .map(|value| {
            value
                .as_str()
                .filter(|value| matches!(*value, "background" | "foreground"))
                .ok_or_else(|| {
                    "Smart library behavior must be background or foreground.".to_string()
                })
        })
        .transpose()
}

fn scan_media_files(
    folder: &Path,
    library_id: &str,
    behavior: Option<&str>,
) -> Result<Vec<Value>, String> {
    let mut files = Vec::new();
    if !folder.is_dir() {
        return Ok(files);
    }
    let entries = fs::read_dir(folder).map_err(|error| error.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            files.extend(scan_media_files(&path, library_id, behavior)?);
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let media_type = media_type_for_extension(&extension);
        if media_type == "media" {
            continue;
        }
        files.push(smart_media_entry(&path, library_id, media_type, behavior)?);
    }
    files.sort_by(|left, right| {
        left.get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .cmp(
                right
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            )
    });
    Ok(files)
}

/// A folder on disk as a new playlist with its media, subfolders included. Graphics and audio live in separate
/// trees, so a folder with both gives a playlist for each. A folder without media gives nothing.
pub fn read_media_folder(folder: &Path) -> Result<(Vec<Value>, Vec<Value>), String> {
    let title = folder
        .file_name()
        .unwrap_or(folder.as_os_str())
        .to_string_lossy();
    let mut files = vec![];
    media_folder_files(folder, &mut files)?;
    let (mut libraries, mut media) = (vec![], vec![]);
    for kind in ["graphics", "audio"] {
        let id = format!("media-library-{}", uuid::Uuid::new_v4());
        let before = media.len();
        for (path, media_type) in &files {
            if (*media_type == "audio") == (kind == "audio") {
                let mut item = smart_media_entry(path, &id, media_type, None)?;
                item["id"] = json!(uuid::Uuid::new_v4().to_string());
                media.push(item);
            }
        }
        if media.len() > before {
            libraries.push(json!({
                "id": id, "title": title, "type": "playlist", "mediaType": kind,
                "parentId": "", "collapsed": false, "itemFiles": []
            }));
        }
    }
    Ok((libraries, media))
}

/// The media files in a folder by name, followed by those in its subfolders.
fn media_folder_files(
    folder: &Path,
    files: &mut Vec<(PathBuf, &'static str)>,
) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", folder.display());
    let mut entries = fs::read_dir(folder)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(failed)?;
    entries.retain(|entry| !entry.file_name().to_string_lossy().starts_with('.'));
    entries.sort_by(|left, right| {
        crate::workspace_document::natural_cmp(
            &left.file_name().to_string_lossy(),
            &right.file_name().to_string_lossy(),
        )
    });
    let mut folders = vec![];
    for entry in entries {
        let path = entry.path();
        // The entry type does not follow links, so a linked folder cannot loop.
        if entry.file_type().map_err(failed)?.is_dir() {
            folders.push(path);
            continue;
        }
        let extension = path
            .extension()
            .map(|value| value.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let media_type = match extension.as_str() {
            "ogg" => "audio",
            extension => media_type_for_extension(extension),
        };
        if media_type != "media" && path.is_file() {
            files.push((path, media_type));
        }
    }
    folders
        .iter()
        .try_for_each(|folder| media_folder_files(folder, files))
}

// Portable identities are lookup keys only. Never open a path supplied by another computer.
pub(crate) fn smart_file_ids(
    library: &Map<String, Value>,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let Some(files) = library.get("smartFiles") else {
        return Ok(Default::default());
    };
    let entries: Vec<(String, String)> =
        serde_json::from_value(files.clone()).map_err(|e| e.to_string())?;
    let mut ids = HashSet::new();
    let mut result = std::collections::BTreeMap::new();
    for (name, id) in entries {
        validated_workspace_relative_path(&name)?;
        if id.trim().is_empty() || !ids.insert(id.clone()) || result.insert(name, id).is_some() {
            return Err("Invalid smart playlist file identities.".into());
        }
    }
    Ok(result)
}

fn smart_relative(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "Smart playlist item is outside its folder.")?;
    Ok(relative
        .to_str()
        .ok_or("Invalid smart playlist file name.")?
        .replace(std::path::MAIN_SEPARATOR, "/"))
}

pub(crate) fn remember_smart_files(library: &mut Value, media: &[Value]) -> Result<(), String> {
    let mut files = smart_file_ids(library.as_object().ok_or("Invalid smart playlist.")?)?;
    if let Some(root) = library["sourcePath"].as_str() {
        for item in media
            .iter()
            .filter(|item| item["libraryId"] == library["id"])
        {
            let path = item["sourcePath"]
                .as_str()
                .ok_or("Missing smart playlist file path.")?;
            let relative = smart_relative(Path::new(root), Path::new(path))?;
            files.insert(
                relative,
                item["id"]
                    .as_str()
                    .ok_or("Missing smart playlist file ID.")?
                    .to_owned(),
            );
        }
    }
    library["smartFiles"] = json!(files.into_iter().collect::<Vec<_>>());
    Ok(())
}

/// Whether a path is absolute on another operating system but not here, as in a backup from a Mac opened on Windows.
fn is_foreign_absolute(path: &str) -> bool {
    !Path::new(path).is_absolute()
        && (path.starts_with('/')
            || path.starts_with("\\\\")
            || matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic()))
}

/// A smart folder from another operating system becomes unlinked, as after sharing content. Its files keep their
/// ids by relative name, so cues work again once the operator links a folder here.
fn unlink_foreign_smart_folder(library: &mut Value) -> Result<(), String> {
    let Some(root) = library["sourcePath"]
        .as_str()
        .filter(|path| library["type"] == "smart" && is_foreign_absolute(path))
        .map(str::to_owned)
    else {
        return Ok(());
    };
    let slashes = |path: &str| {
        if root.starts_with('/') {
            path.to_owned()
        } else {
            path.replace('\\', "/")
        }
    };
    let folder = format!("{}/", slashes(&root).trim_end_matches('/'));
    let object = library.as_object_mut().ok_or("Invalid smart playlist.")?;
    let library_id = object.get("id").and_then(Value::as_str).unwrap_or_default();
    let mut files = smart_file_ids(object)?;
    for source in object
        .get("knownSources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let source = source
            .as_str()
            .ok_or("Smart library known sources must be paths.")?;
        let relative = slashes(source)
            .strip_prefix(&folder)
            .ok_or("Smart playlist item is outside its folder.")?
            .to_owned();
        // A name this system cannot store can never match a file in a folder linked here.
        if validated_workspace_relative_path(&relative).is_ok() {
            files
                .entry(relative)
                .or_insert_with(|| smart_media_id(library_id, source));
        }
    }
    object.insert(
        "smartFiles".into(),
        json!(files.into_iter().collect::<Vec<_>>()),
    );
    object.insert("smartFolderHint".into(), json!(root));
    object.remove("sourcePath");
    object.remove("knownSources");
    Ok(())
}

fn smart_media_id(library_id: &str, path: &str) -> String {
    format!(
        "media-{}-{}",
        safe_name(library_id, "library"),
        safe_name(path, "asset")
    )
}

/// A smart-folder media entry; its id derives from the library and the file path.
fn media_file_entry(path: &Path, library_id: &str, media_type: &str) -> Result<Value, String> {
    Ok(json!({
        "id": smart_media_id(library_id, &path.to_string_lossy()),
        "title": path.file_stem().and_then(|value| value.to_str()).unwrap_or("Media"),
        "type": media_type,
        "libraryId": library_id,
        "sourcePath": path,
        "sourceUrl": file_url(path)?
    }))
}

/// A media entry with the import defaults. The scale depends on the behavior, so the folder's own comes first.
fn smart_media_entry(
    path: &Path,
    library_id: &str,
    media_type: &str,
    behavior: Option<&str>,
) -> Result<Value, String> {
    let mut entry = media_file_entry(path, library_id, media_type)?;
    if let Some(item) = entry.as_object_mut() {
        if let Some(behavior) = behavior {
            item.insert("backgroundBehavior".into(), json!(behavior));
        }
        crate::general_settings_options::apply(item);
    }
    Ok(entry)
}

/// The files a smart library is known to hold (`knownSources`): every file it showed when
/// the workspace was last saved, or that the ProPresenter smart playlist it was imported
/// from had synced. Each must lie inside the library folder.
fn known_smart_sources(library: &Map<String, Value>, root: &Path) -> Result<Vec<PathBuf>, String> {
    let Some(known) = library.get("knownSources") else {
        return Ok(Vec::new());
    };
    known
        .as_array()
        .ok_or("Smart library known sources must be an array.")?
        .iter()
        .map(|value| {
            let path = PathBuf::from(
                value
                    .as_str()
                    .ok_or("Smart library known sources must be paths.")?,
            );
            if !path.starts_with(root)
                || path
                    .components()
                    .any(|part| matches!(part, std::path::Component::ParentDir))
            {
                return Err(format!(
                    "Known smart-folder source '{}' is outside its folder.",
                    path.display()
                ));
            }
            Ok(path)
        })
        .collect()
}

pub(crate) fn media_type_for_extension(extension: &str) -> &'static str {
    match extension {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "svg" => "image",
        "mp4" | "mov" | "m4v" | "webm" | "avi" | "mkv" => "video",
        "mp3" | "wav" | "m4a" | "aac" | "aiff" | "flac" => "audio",
        _ => "media",
    }
}

fn file_url(path: &Path) -> Result<String, String> {
    if let Some(foreign) = path.to_str().filter(|path| is_foreign_absolute(path)) {
        let mut url = url::Url::parse("file:///").map_err(|error| error.to_string())?;
        url.set_path(foreign);
        return Ok(url.into());
    }
    url::Url::from_file_path(path)
        .map(|value| value.to_string())
        .map_err(|_| "Could not convert media path to a URL.".to_string())
}

pub fn library_item_location(path: &Path, item_id: &str) -> Result<String, String> {
    let document = read_workspace(path)?;
    if array_field(&document, "library")?
        .iter()
        .any(|item| item["id"] == item_id)
    {
        Ok(path.to_string_lossy().into_owned())
    } else {
        Ok(String::new())
    }
}

fn normalize_propresentation_theme_opacity(theme: &mut Value) {
    if theme.get("sourceType").and_then(Value::as_str) != Some("propresenter") {
        return;
    }

    let Some(slides) = theme.get_mut("slides").and_then(Value::as_array_mut) else {
        return;
    };

    for slide in slides {
        let Some(layers) = slide.get_mut("layers").and_then(Value::as_array_mut) else {
            continue;
        };
        for layer in layers {
            let Some(layer) = layer.as_object_mut() else {
                continue;
            };
            normalize_fractional_opacity(layer, "opacity");
            normalize_fractional_opacity(layer, "shadowOpacity");
        }
    }
}

fn normalize_fractional_opacity(layer: &mut Map<String, Value>, key: &str) {
    let Some(value) = layer.get(key).and_then(Value::as_f64) else {
        return;
    };
    if (0.0..=1.0).contains(&value) {
        layer.insert(key.to_string(), json!(value * 100.0));
    }
}

fn array_field(document: &Value, key: &str) -> Result<Vec<Value>, String> {
    document
        .get(key)
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| format!("{key} must be an array."))
}

fn validated_workspace_relative_path(value: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("Workspace file path must stay inside the workspace.".to_string());
    }
    Ok(path)
}

const MANAGED_PATH_PREFIX: &str = "orbit-workspace-path:";
const MANAGED_URL_PREFIX: &str = "orbit-workspace-url:";

fn store_managed_references(folder: &Path, value: &mut Value) -> Result<(), String> {
    map_managed_references(value, None, &mut |value| {
        store_managed_reference(folder, value)
    })
}

fn resolve_managed_references(folder: &Path, value: &mut Value) -> Result<(), String> {
    // Slides share assets, and each resolution checks the file system, so resolve each reference once.
    let mut resolved = HashMap::<String, Option<String>>::new();
    map_managed_references(value, None, &mut |value| {
        if let Some(path) = resolved.get(value) {
            return Ok(path.clone());
        }
        let path = resolve_managed_reference(folder, value)?;
        resolved.insert(value.to_owned(), path.clone());
        Ok(path)
    })
}

fn map_managed_references(
    value: &mut Value,
    key: Option<&str>,
    map: &mut impl FnMut(&str) -> Result<Option<String>, String>,
) -> Result<(), String> {
    match value {
        Value::Object(object) => {
            let imported = object.get("sourceType").is_some() && object.contains_key("slides");
            let smart = object.get("type").and_then(Value::as_str) == Some("smart");
            for (key, value) in object {
                if key != "sourcePath" || !(imported || smart) {
                    map_managed_references(value, Some(key), map)?;
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                map_managed_references(value, key, map)?;
            }
        }
        Value::String(value)
            if matches!(
                key,
                Some(
                    "sourcePath"
                        | "sourceUrl"
                        | "thumbnailPath"
                        | "thumbnailUrl"
                        | "mediaFillSourcePath"
                        | "mediaFillUrl"
                        | "mediaUrl"
                        | "mediaSourcePath"
                        | "mediaPath"
                        | "backgroundMediaPath"
                        | "backgroundMediaUrl"
                        | "audioPath"
                        | "audioUrl"
                        | "logoImagePath"
                        | "logoImageUrl"
                        | "foregroundPath"
                        | "chordChartPath"
                        | "chordChartUrl"
                        | "artwork"
                        | "pagePaths"
                )
            ) =>
        {
            if let Some(mapped) = map(value)? {
                *value = mapped;
            }
        }
        _ => {}
    }
    Ok(())
}

fn store_managed_reference(folder: &Path, value: &str) -> Result<Option<String>, String> {
    if value.starts_with(MANAGED_PATH_PREFIX) || value.starts_with(MANAGED_URL_PREFIX) {
        return Err("Reserved managed media reference in workspace content.".into());
    }
    let (path, prefix) = if value.starts_with("file:") {
        let Some(path) = url::Url::parse(value)
            .ok()
            .and_then(|url| url.to_file_path().ok())
        else {
            return Ok(None);
        };
        (path, MANAGED_URL_PREFIX)
    } else {
        (PathBuf::from(value), MANAGED_PATH_PREFIX)
    };
    if !path.is_absolute() {
        return Ok(None);
    }
    let relative = match path.strip_prefix(folder) {
        Ok(relative) => relative.to_path_buf(),
        // A Windows file URL may omit the workspace path's verbatim prefix.
        #[cfg(windows)]
        Err(_) => {
            let strip_prefix = |path: &Path| {
                let path = path.to_string_lossy().replace('\\', "/");
                if let Some(path) = path.strip_prefix("//?/UNC/") {
                    format!("//{path}")
                } else {
                    path.strip_prefix("//?/").unwrap_or(&path).to_string()
                }
            };
            let path = strip_prefix(&path);
            let folder = format!("{}/", strip_prefix(folder).trim_end_matches('/'));
            if !path
                .to_ascii_lowercase()
                .starts_with(&folder.to_ascii_lowercase())
            {
                return Ok(None);
            }
            PathBuf::from(&path[folder.len()..])
        }
        #[cfg(not(windows))]
        Err(_) => return Ok(None),
    };
    if !relative.starts_with("Media") {
        return Ok(None);
    }
    let relative = validated_workspace_relative_path(&relative.to_string_lossy())?;
    workspace_target_path(folder, &relative)?;
    Ok(Some(format!(
        "{prefix}{}",
        relative.to_string_lossy().replace('\\', "/")
    )))
}

fn resolve_managed_reference(folder: &Path, value: &str) -> Result<Option<String>, String> {
    let (relative, url) = if let Some(relative) = value.strip_prefix(MANAGED_PATH_PREFIX) {
        (relative, false)
    } else if let Some(relative) = value.strip_prefix(MANAGED_URL_PREFIX) {
        (relative, true)
    } else {
        return Ok(None);
    };
    let relative = validated_workspace_relative_path(relative)?;
    if !relative.starts_with("Media") {
        return Err("Workspace asset must be under Media.".into());
    }
    let path = workspace_target_path(folder, &relative)?;
    if url {
        file_url(&path).map(Some)
    } else {
        Ok(Some(path.to_string_lossy().into_owned()))
    }
}

fn store_media_index_paths(folder: &Path, index: Value) -> Result<Value, String> {
    map_media_index_settings(index, |key| store_managed_reference(folder, key))
}

fn resolve_media_index_paths(folder: &Path, index: Value) -> Result<Value, String> {
    map_media_index_settings(index, |key| resolve_managed_reference(folder, key))
}

fn map_media_index_settings(
    mut index: Value,
    map: impl Fn(&str) -> Result<Option<String>, String>,
) -> Result<Value, String> {
    let settings = index
        .get_mut("settings")
        .and_then(Value::as_object_mut)
        .ok_or("Workspace media settings must be an object.")?;
    *settings = std::mem::take(settings)
        .into_iter()
        .map(|(key, value)| Ok((map(&key)?.unwrap_or(key), value)))
        .collect::<Result<_, String>>()?;
    Ok(index)
}

fn workspace_target_path(folder: &Path, relative: &Path) -> Result<PathBuf, String> {
    let value = relative.to_string_lossy();
    let relative = validated_workspace_relative_path(&value)?;
    let canonical_folder = folder.canonicalize().map_err(|error| error.to_string())?;
    let target = folder.join(&relative);
    let mut current = folder.to_path_buf();
    for component in relative.components() {
        let Component::Normal(component) = component else {
            return Err("Workspace file path must stay inside the workspace.".to_string());
        };
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err("Workspace target cannot pass through a symlink.".to_string());
                }
                let canonical = current.canonicalize().map_err(|error| error.to_string())?;
                if !canonical.starts_with(&canonical_folder) {
                    return Err("Workspace target resolves outside the workspace.".to_string());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(target)
}

/// Checks many files of one workspace as [`workspace_target_path`] does, but each folder only once.
struct WorkspacePaths<'a> {
    folder: &'a Path,
    checked: HashSet<PathBuf>,
}

impl<'a> WorkspacePaths<'a> {
    fn new(folder: &'a Path) -> Self {
        Self {
            folder,
            checked: HashSet::new(),
        }
    }

    /// The absolute path of `relative` and whether it is an existing file.
    fn file(&mut self, relative: &Path) -> Result<(PathBuf, bool), String> {
        let relative = validated_workspace_relative_path(&relative.to_string_lossy())?;
        let parent = relative
            .parent()
            .ok_or("Workspace asset has no parent folder.")?;
        if !self.checked.contains(parent) {
            workspace_target_path(self.folder, parent)?;
            self.checked.insert(parent.to_path_buf());
        }
        let target = self.folder.join(&relative);
        // Its folder is inside the workspace, so only a link could lead the file outside it.
        match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                Err("Workspace target cannot pass through a symlink.".into())
            }
            Ok(metadata) => Ok((target, metadata.is_file())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((target, false)),
            Err(error) => Err(error.to_string()),
        }
    }
}

fn validate_existing_workspace_path(root: &Path, path: &Path) -> Result<(), String> {
    let canonical_root = root.canonicalize().map_err(|error| error.to_string())?;
    let canonical_path = path.canonicalize().map_err(|error| error.to_string())?;
    if !canonical_path.starts_with(canonical_root) {
        return Err("Workspace asset resolves outside the workspace.".to_string());
    }
    Ok(())
}

fn collect_transaction_files(
    root: &Path,
    current: &Path,
    files: &mut Vec<PathBuf>,
) -> Result<(), String> {
    for entry in fs::read_dir(current).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let file_type = entry.file_type().map_err(|error| error.to_string())?;
        if file_type.is_symlink() {
            return Err("Workspace transaction payload cannot contain symlinks.".to_string());
        }
        if file_type.is_dir() {
            collect_transaction_files(root, &entry.path(), files)?;
        } else if file_type.is_file() {
            files.push(
                entry
                    .path()
                    .strip_prefix(root)
                    .map_err(|error| error.to_string())?
                    .to_path_buf(),
            );
        }
    }
    Ok(())
}

#[cfg(windows)]
fn set_windows_readonly(path: &Path, readonly: bool) -> std::io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    if permissions.readonly() != readonly {
        permissions.set_readonly(readonly);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

fn sync_file(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        set_windows_readonly(path, false).map_err(|error| error.to_string())?;
        OpenOptions::new()
            .write(true)
            .open(path)
            .and_then(|file| file.sync_all())
            .map_err(|error| error.to_string())
    }

    #[cfg(not(windows))]
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())
}

fn files_have_equal_contents(left: &Path, right: &Path) -> Result<bool, String> {
    if fs::metadata(left).map_err(|error| error.to_string())?.len()
        != fs::metadata(right)
            .map_err(|error| error.to_string())?
            .len()
    {
        return Ok(false);
    }
    let mut left = BufReader::new(File::open(left).map_err(|error| error.to_string())?);
    let mut right = BufReader::new(File::open(right).map_err(|error| error.to_string())?);
    let mut left_buffer = [0_u8; 64 * 1024];
    let mut right_buffer = [0_u8; 64 * 1024];
    loop {
        let left_count = left
            .read(&mut left_buffer)
            .map_err(|error| error.to_string())?;
        let right_count = right
            .read(&mut right_buffer)
            .map_err(|error| error.to_string())?;
        if left_count != right_count || left_buffer[..left_count] != right_buffer[..right_count] {
            return Ok(false);
        }
        if left_count == 0 {
            return Ok(true);
        }
    }
}

#[cfg(unix)]
fn sync_parent_directory(path: &Path) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Workspace transaction path has no parent.".to_string())?;
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| error.to_string())
}

#[cfg(not(unix))]
fn sync_parent_directory(_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(unix)]
fn sync_directory_chain(path: &Path, root: &Path) -> Result<(), String> {
    let mut current = path;
    loop {
        File::open(current)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| error.to_string())?;
        if current == root {
            return Ok(());
        }
        current = current
            .parent()
            .ok_or_else(|| "Workspace transaction directory escaped its root.".to_string())?;
    }
}

#[cfg(not(unix))]
fn sync_directory_chain(_path: &Path, _root: &Path) -> Result<(), String> {
    Ok(())
}

/// ProPresenter's application preferences on this computer, which hold its global layer
/// transitions. ProPresenter keeps them outside the workspace folder; only the Windows
/// location is known.
pub fn propresenter_app_preferences() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let path = PathBuf::from(std::env::var_os("APPDATA")?)
        .join("RenewedVision")
        .join("ProPresenter")
        .join("Preferences")
        .join("AppPreferences.proPref");
    path.is_file().then_some(path)
}

fn canonical_source(source: &Path) -> Result<PathBuf, String> {
    let source = source
        .canonicalize()
        .map_err(|error| format!("ProPresenter workspace could not be read: {error}"))?;
    if !source.is_dir() {
        return Err("ProPresenter workspace must be a folder.".to_string());
    }
    Ok(source)
}

pub(super) fn list_pro_presenter_workspaces(root: &Path) -> Result<Value, String> {
    serde_json::to_value(propresenter22::workspaces(root)?).map_err(|error| error.to_string())
}

/// Read-only: what importing `source` would create, for the selection dialog. Presentations
/// are counted as `.pro` files instead of decoded, which dominates the cost of a full read.
pub fn scan_pro_presenter_workspace(source: &Path) -> Result<Value, String> {
    let source = canonical_source(source)?;
    let projection = propresenter22::Projection::open(&source, None)?;
    let documents = projection
        .as_ref()
        .map_or(source.as_path(), propresenter22::Projection::path);
    let libraries_root = documents.join("Libraries");
    if !libraries_root.is_dir() {
        return Err("The ProPresenter workspace does not contain a Libraries folder.".to_string());
    }
    let mut folders = fs::read_dir(&libraries_root)
        .map_err(|error| {
            format!(
                "Could not scan ProPresenter libraries folder '{}': {error}",
                libraries_root.display()
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    folders.sort_by_key(|entry| entry.file_name());
    let mut libraries = Vec::new();
    for entry in folders {
        if !entry.path().is_dir() || entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let mut files = Vec::new();
        collect_files_with_extension(&entry.path(), &mut files, &["pro"])?;
        files.sort();
        let presentations = files
            .iter()
            .map(|file| {
                json!({
                    "id": presentation_id(&libraries_root, file),
                    "name": file.file_stem().map(|name| name.to_string_lossy()),
                })
            })
            .collect::<Vec<_>>();
        libraries.push(json!({
            "title": entry.file_name().to_string_lossy(),
            "presentations": presentations,
        }));
    }
    if libraries.is_empty() {
        return Err("The ProPresenter workspace contains no library folders.".to_string());
    }
    let categories = crate::workspace_import_selection::CATEGORIES;
    let selection = ImportSelection::parse(&json!({ "libraries": [], "categories": categories }))?;
    let content = read_pro_presenter_content(
        (
            documents,
            &source,
            projection.as_ref().is_some_and(|value| value.empty_masks),
        ),
        None,
        &json!({}),
        None,
        &selection,
        &|_, _, _| {},
    )?;
    let mut inventory = crate::workspace_import_selection::inventory(&content);
    inventory["libraries"] = Value::Array(libraries);
    Ok(inventory)
}

/// Imports a ProPresenter workspace; missing media keep referencing their original files.
pub fn import_pro_presenter_workspace_media(
    source: &Path,
    destination: &Path,
    preferences: Option<&Path>,
    selection: &ImportSelection,
) -> Result<Value, String> {
    import_pro_presenter_workspace_using(
        source,
        destination,
        preferences,
        selection,
        &|_, _, _| {},
        |workspace, patch| {
            let mut imported = save_read_workspace(destination, workspace, patch, &[])?;
            if selection.wants("settings") {
                imported["screenConfig"] = patch["screenConfig"].clone();
                imported["audioInputs"] = patch["audioInputs"].clone();
            }
            Ok(imported)
        },
    )
}

pub(crate) fn import_pro_presenter_workspace_using(
    source: &Path,
    destination: &Path,
    preferences: Option<&Path>,
    selection: &ImportSelection,
    progress: Progress,
    persist: impl FnOnce(Value, &Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let source = canonical_source(source)?;
    crate::workspace_import::validate_destination(&source, destination)?;
    let projection = propresenter22::Projection::open(&source, Some(selection))?;
    let documents = projection
        .as_ref()
        .map_or(source.as_path(), propresenter22::Projection::path);
    let existing = if destination.exists() {
        read_workspace(destination)?["groupSettings"].take()
    } else {
        Value::Object(settings::default_group_settings())
    };
    let mut imported_content = read_pro_presenter_content(
        (
            documents,
            &source,
            projection.as_ref().is_some_and(|value| value.empty_masks),
        ),
        Some(destination),
        &existing,
        preferences.filter(|_| projection.is_none()),
        selection,
        progress,
    )?;
    if let Some(projection) = projection {
        projection.attach_report(&source, &mut imported_content)?;
    }
    screen_preview_import::resolve_sources(&mut imported_content)?;
    let import_destination = crate::workspace_import::Destination::reserve(destination)?;
    ensure_workspace(destination)?;
    let imported = propresenter_assets::save(
        destination,
        &source,
        imported_content,
        progress,
        |workspace, mut portable| {
            let document = portable
                .as_object_mut()
                .ok_or("Import patch must be an object.")?;
            let imported = document
                .remove("globalLabels")
                .ok_or("Missing imported labels.")?;
            if selection.wants("settings") {
                let mut labels = workspace
                    .get("slideLabels")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                let list = labels
                    .as_array_mut()
                    .ok_or("Workspace labels must be an array.")?;
                for label in imported
                    .as_array()
                    .ok_or("Imported labels must be an array.")?
                {
                    let name = label["name"]
                        .as_str()
                        .ok_or("Missing imported label name.")?;
                    let color = label["color"]
                        .as_str()
                        .ok_or("Missing imported label color.")?;
                    if !list
                        .iter()
                        .any(|entry| settings::preset_matches(entry, name, color))
                    {
                        let mut label = label.clone();
                        label["id"] = json!(Uuid::new_v4().to_string());
                        list.push(label);
                    }
                }
                document.insert("slideLabels".into(), labels);
            }
            if !selection.wants("groups") {
                document.remove("groups");
                document.remove("groupSettings");
            }
            propresenter_merge::merge(
                &workspace,
                &mut portable,
                selection.wants("settings"),
                selection.conflicts(),
            )?;
            persist(workspace, &portable)
        },
    )?;
    import_destination.commit();
    Ok(imported)
}

/// Decodes the selected parts of `source` into one workspace patch. Without a destination
/// (the scan), sample themes are not loaded.
fn read_pro_presenter_content(
    (source, original, empty_masks): (&Path, &Path, bool),
    destination: Option<&Path>,
    existing_group_settings: &Value,
    preferences: Option<&Path>,
    selection: &ImportSelection,
    progress: Progress,
) -> Result<Value, String> {
    let libraries_root = source.join("Libraries");
    if !libraries_root.is_dir() {
        return Err("The ProPresenter workspace does not contain a Libraries folder.".to_string());
    }
    let mut libraries = Vec::new();
    let mut items = Vec::new();
    let mut import_stats = ImportStats::default();
    let wants_settings = selection.wants("settings");
    let global_labels = if wants_settings {
        import_native_definitions(
            source,
            &mut import_stats,
            "Labels",
            propresenter_proto::decode_labels,
        )
    } else {
        Vec::new()
    };
    let communication_devices = if wants_settings {
        import_native_communications(source, &mut import_stats)?
    } else {
        Vec::new()
    };
    let mut known_presentations = HashSet::new();
    let mut library_entries = fs::read_dir(&libraries_root)
        .map_err(|error| {
            format!(
                "Could not scan ProPresenter libraries folder '{}': {error}",
                libraries_root.display()
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    library_entries.sort_by_key(|entry| entry.file_name());
    let mut wanted_libraries = Vec::new();
    for entry in library_entries {
        if !entry.path().is_dir() || entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let title = entry.file_name().to_string_lossy().to_string();
        if !selection.wants_library(&title) {
            continue;
        }
        let mut paths = Vec::new();
        presentation_paths(&entry.path(), &mut paths)?;
        paths.retain(|path| {
            let id = presentation_id(&libraries_root, path);
            let wanted = selection.wants_presentation(&id);
            known_presentations.insert(id);
            wanted
        });
        wanted_libraries.push((title, paths));
    }
    let total = wanted_libraries.iter().map(|(_, paths)| paths.len()).sum();
    let done = AtomicUsize::new(0);
    for (title, paths) in wanted_libraries {
        let mut item_ids = Vec::new();
        collect_presentations(paths, &mut items, &mut item_ids, &mut import_stats, &|| {
            progress(
                "presentations",
                done.fetch_add(1, Ordering::Relaxed) + 1,
                total,
            )
        })?;
        let id = unique_id(
            &safe_name(&title, "library"),
            libraries
                .iter()
                .filter_map(|value: &Value| value.get("id").and_then(Value::as_str)),
        );
        libraries.push(json!({ "id": id, "title": title, "itemIds": item_ids }));
    }
    if libraries.is_empty() && !selection.excludes_all_libraries() {
        return Err("The ProPresenter workspace contains no library folders.".to_string());
    }
    selection.check_presentations(&known_presentations)?;
    let mut playlist = if selection.wants("playlists") {
        let mut playlists = import_native_playlists(source, &items, &mut import_stats)?;
        let parents = playlist_parents(&playlists);
        selection.retain_items("playlists", &mut [&mut playlists])?;
        reparent_playlists(&mut playlists, &parents);
        playlists
    } else {
        Vec::new()
    };
    let (media_libraries, mut media) = if selection.wants("media") {
        let (libraries, mut media) = import_native_media(source, original, &mut import_stats)?;
        selection.retain_items("media", &mut [&mut media])?;
        (libraries, media)
    } else {
        (Vec::new(), Vec::new())
    };
    let (media_effect_presets, transition_presets) = if selection.wants("presets") {
        let mut effects = import_native_effect_presets(source, &mut import_stats)?;
        let mut transitions = import_native_transition_presets(source, &mut import_stats)?;
        selection.retain_items("presets", &mut [&mut effects, &mut transitions])?;
        (effects, transitions)
    } else {
        (Vec::new(), Vec::new())
    };
    let mut trigger_bindings = if wants_settings {
        import_native_key_mappings(source, &mut import_stats)?
    } else {
        Vec::new()
    };
    let mut themes = if selection.wants("themes") {
        let mut themes = import_native_themes(source, &mut import_stats)?;
        selection.retain_items("themes", &mut [&mut themes])?;
        themes
    } else {
        Vec::new()
    };
    let imported_theme_count = themes.len();
    let use_sample_themes = themes.is_empty() && selection.wants("themes") && destination.is_some();
    if let (true, Some(destination)) = (use_sample_themes, destination) {
        themes = crate::sample_content::themes(
            destination
                .parent()
                .ok_or("Workspace folder is required.")?,
        )?;
    }
    content_themes::import_layouts(&mut items, &mut themes)?;
    let mut countdown_timers = if selection.wants("timers") {
        let mut timers = import_native_timers(source, &mut import_stats)?;
        selection.retain_items("timers", &mut [&mut timers])?;
        timers
    } else {
        Vec::new()
    };
    if use_sample_themes {
        for timer in crate::sample_content::countdown_timers()? {
            if !countdown_timers
                .iter()
                .any(|existing| existing["id"] == timer["id"])
            {
                countdown_timers.push(timer);
            }
        }
    }
    let masks = if selection.wants("masks") && !empty_masks {
        let mut masks = import_native_masks(source, &mut import_stats)?;
        selection.retain_items("masks", &mut [&mut masks])?;
        masks
    } else {
        Vec::new()
    };
    let stage_layouts = if selection.wants("stageLayouts") {
        let mut layouts = import_native_stage_layouts(source, &mut import_stats)?;
        selection.retain_items("stageLayouts", &mut [&mut layouts])?;
        layouts
    } else {
        Vec::new()
    };
    let workspace_config = if wants_settings {
        import_native_workspace_config(source, &mut import_stats)?
    } else {
        json!({})
    };
    let (props, props_transition) = if selection.wants("props") {
        let (mut props, transition) = import_native_props(source, &mut import_stats)?;
        selection.retain_items("props", &mut [&mut props])?;
        (props, transition)
    } else {
        (Vec::new(), None)
    };
    let mut layer_transitions = if wants_settings {
        import_native_layer_transitions(preferences, &mut import_stats)
    } else {
        Map::new()
    };
    if let Some(transition) = props_transition {
        layer_transitions.insert("props".to_string(), transition);
    }
    let groups = if selection.wants("groups") {
        let mut groups = import_native_definitions(
            source,
            &mut import_stats,
            "Groups",
            propresenter_proto::decode_groups,
        );
        selection.retain_items("groups", &mut [&mut groups])?;
        groups
    } else {
        Vec::new()
    };
    let group_settings = settings::merge_pro_presenter_groups(existing_group_settings, &groups);
    for item in &mut items {
        settings::resolve_presentation_groups(item, &group_settings, &groups);
    }
    let messages = if selection.wants("messages") {
        let mut messages = import_native_messages(source, &themes, &mut import_stats)?;
        selection.retain_items("messages", &mut [&mut messages])?;
        messages
    } else {
        Vec::new()
    };
    let (mut macros, macro_collections) = if selection.wants("macros") {
        let (mut macros, collections) = import_native_macros(source, &mut import_stats)?;
        selection.retain_items("macros", &mut [&mut macros])?;
        (macros, collections)
    } else {
        (Vec::new(), Vec::new())
    };
    let clear_groups = if wants_settings {
        import_native_clear_groups(source, &mut import_stats)?
    } else {
        Vec::new()
    };
    for (reference, warning) in timeline_soundtrack_import::resolve(&mut items, &mut media) {
        import_stats.warn(Path::new(&reference), &warning);
    }
    resolve_imported_action_targets(
        &mut items,
        &mut macros,
        &mut playlist,
        &mut trigger_bindings,
        &mut media,
        (&props, &media_libraries),
        &workspace_config,
    );
    let mut imported_content = json!({
        "title": original.file_name().and_then(|value| value.to_str()).unwrap_or("Imported Workspace"),
        "libraries": libraries,
        "library": items,
        "playlist": playlist,
        "mediaLibraries": media_libraries,
        "media": media,
        "clearGroups": clear_groups,
        "triggerBindings": trigger_bindings,
        "communicationDevices": communication_devices,
        "themes": themes,
        "countdownTimers": countdown_timers,
        "mediaEffectPresets": media_effect_presets,
        "transitionPresets": transition_presets,
        "masks": masks,
        "stageLayouts": stage_layouts,
        "screenConfig": workspace_config
            .get("screenConfig")
            .cloned()
            .unwrap_or_else(|| json!({})),
        "stageScreenAssignments": workspace_config
            .get("stageScreenAssignments")
            .cloned()
            .unwrap_or_else(|| json!([])),
        "audienceLooks": workspace_config
            .get("audienceLooks")
            .cloned()
            .unwrap_or_else(|| json!([])),
        "videoInputs": workspace_config
            .get("videoInputs")
            .cloned()
            .unwrap_or_else(|| json!([])),
        "audioInputs": workspace_config
            .get("audioInputs")
            .cloned()
            .unwrap_or_else(|| json!([])),
        "recordingPresets": workspace_config
            .get("recordingPresets")
            .cloned()
            .unwrap_or_else(|| json!([])),
        "tickers": [],
        "layerTransitions": layer_transitions,
        "props": props,
        "groups": groups,
        "groupSettings": group_settings,
        "globalLabels": global_labels,
        "messages": messages,
        "macros": macros,
        "macroCollections": macro_collections,
        "stats": {
            "scannedFileCount": import_stats.scanned_file_count,
            "skippedFileCount": import_stats.skipped_file_count,
            "proPresenterVersions": import_stats.application_versions,
            "importedGlobalLabelCount": global_labels.len(),
            "importedStageLayoutCount": stage_layouts.len(),
            "importedMaskCount": masks.len(),
            "importedThemeCount": imported_theme_count
        },
        "importWarnings": import_stats.warnings,
        "importedFrom": original
    });
    let video_inputs = imported_content["videoInputs"].clone();
    let mut warnings = Vec::new();
    for key in [
        "library",
        "themes",
        "props",
        "masks",
        "stageLayouts",
        "messages",
    ] {
        bind_imported_video_inputs(&mut imported_content[key], &video_inputs, &mut warnings);
    }
    if let Some(import_warnings) = imported_content["importWarnings"].as_array_mut() {
        import_warnings.extend(warnings);
    }
    Ok(imported_content)
}

fn bind_imported_video_inputs(value: &mut Value, inputs: &Value, warnings: &mut Vec<Value>) {
    match value {
        Value::Array(values) => {
            for value in values {
                bind_imported_video_inputs(value, inputs, warnings);
            }
        }
        Value::Object(fields) => {
            if let Some(index) = fields
                .remove("proPresenterVideoInputIndex")
                .and_then(|value| value.as_u64())
            {
                if let Some(id) = inputs
                    .get(index as usize)
                    .and_then(|input| input["id"].as_str())
                {
                    fields.insert("videoInputId".into(), json!(id));
                } else {
                    let name = fields
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("Video input layer");
                    warnings.push(json!(format!(
                        "{name}: ProPresenter video input {} is missing from the imported settings",
                        index + 1
                    )));
                }
            }
            for value in fields.values_mut() {
                bind_imported_video_inputs(value, inputs, warnings);
            }
        }
        _ => {}
    }
}

fn playlist_parents(playlists: &[Value]) -> HashMap<String, String> {
    playlists
        .iter()
        .filter_map(|playlist| {
            Some((
                playlist["id"].as_str()?.to_string(),
                playlist["parentId"].as_str()?.to_string(),
            ))
        })
        .collect()
}

/// A playlist whose folder was deselected moves up to the nearest folder that stayed.
fn reparent_playlists(playlists: &mut [Value], parents: &HashMap<String, String>) {
    let kept = playlists
        .iter()
        .filter_map(|playlist| playlist["id"].as_str().map(str::to_string))
        .collect::<HashSet<_>>();
    for playlist in playlists {
        let Some(mut parent) = playlist["parentId"].as_str().map(str::to_string) else {
            continue;
        };
        let mut steps = parents.len();
        while !parent.is_empty() && !kept.contains(&parent) && steps > 0 {
            parent = parents.get(&parent).cloned().unwrap_or_default();
            steps -= 1;
        }
        if playlist["parentId"] != json!(parent) {
            playlist["parentId"] = json!(parent);
        }
    }
}

/// Rewrite ProPresenter collection identities in imported actions to the
/// Orbit records created by this import. Unresolved identities stay as imported.
fn resolve_imported_action_targets(
    items: &mut [Value],
    macros: &mut [Value],
    playlists: &mut [Value],
    bindings: &mut [Value],
    media: &mut [Value],
    (props, media_libraries): (&[Value], &[Value]),
    workspace_config: &Value,
) {
    let library_ids = media_libraries
        .iter()
        .filter_map(|library| Some((library["sourceId"].as_str()?, library["id"].as_str()?)))
        .collect::<HashMap<_, _>>();
    let prop_ids = props
        .iter()
        .filter_map(|prop| Some((prop["sourceId"].as_str()?, prop["id"].as_str()?)))
        .collect::<HashMap<_, _>>();
    let screen_ids = workspace_config["screenConfig"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, config)| Some((config["sourceScreenId"].as_str()?, id.as_str())))
        .collect::<HashMap<_, _>>();
    let slide_actions = items
        .iter_mut()
        .filter_map(|item| item.get_mut("slides").and_then(Value::as_array_mut))
        .flatten()
        .filter_map(|slide| slide.get_mut("actions").and_then(Value::as_array_mut));
    let macro_actions = macros
        .iter_mut()
        .filter_map(|value| value.get_mut("actions").and_then(Value::as_array_mut));
    let header_actions = playlists
        .iter_mut()
        .filter_map(|playlist| playlist["items"].as_array_mut())
        .flatten()
        .filter_map(|entry| entry.get_mut("actions").and_then(Value::as_array_mut));
    let marker_actions = media
        .iter_mut()
        .filter_map(|item| item.get_mut("markers").and_then(Value::as_array_mut))
        .flatten()
        .filter_map(|marker| marker.get_mut("actions").and_then(Value::as_array_mut));
    for action in slide_actions
        .chain(macro_actions)
        .chain(header_actions)
        .chain(marker_actions)
        .flatten()
        .chain(bindings.iter_mut())
    {
        match action["type"].as_str() {
            Some("prop") => {
                if let Some(id) = action["targetId"]
                    .as_str()
                    .and_then(|target| prop_ids.get(target))
                {
                    action["targetId"] = json!(id);
                }
            }
            Some("audio-playlist" | "playlist") => {
                if let Some(id) = action["targetId"]
                    .as_str()
                    .and_then(|target| library_ids.get(target))
                {
                    action["targetId"] = json!(id);
                }
            }
            Some("video-input") => {
                let index = action["details"]
                    .as_object_mut()
                    .and_then(|details| details.remove("proPresenterVideoInputIndex"))
                    .and_then(|index| index.as_u64());
                if let Some(index) = index {
                    action["targetId"] =
                        workspace_config["videoInputs"][index as usize]["id"].clone();
                }
            }
            Some("stage") => {
                let Some(details) = action.get_mut("details").and_then(Value::as_object_mut) else {
                    continue;
                };
                let Some(Value::Array(imported)) = details.remove("stageScreenAssignments") else {
                    continue;
                };
                // "No Change" screens are encoded without a layout.
                let assignments = imported
                    .iter()
                    .filter_map(|entry| {
                        let screen = entry["screenId"].as_str()?;
                        let layout = entry["layoutId"].as_str().filter(|id| !id.is_empty())?;
                        Some(json!({
                            "screen": screen_ids.get(screen).copied().unwrap_or(screen),
                            "layout": layout
                        }))
                    })
                    .collect::<Vec<_>>();
                if let Some(layout) = assignments.first().map(|entry| entry["layout"].clone()) {
                    action["targetId"] = layout;
                }
                if let Some(details) = action.get_mut("details").and_then(Value::as_object_mut) {
                    details.insert("assignments".to_string(), Value::Array(assignments));
                }
            }
            _ => {}
        }
    }
}

/// The selection id of a presentation: its path below the libraries folder, with `/`.
fn presentation_id(libraries_root: &Path, file: &Path) -> String {
    file.strip_prefix(libraries_root)
        .unwrap_or(file)
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Presentation files under `folder` in import order.
fn presentation_paths(folder: &Path, paths: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries = fs::read_dir(folder)
        .map_err(|error| {
            format!(
                "Could not scan ProPresenter folder '{}': {error}",
                folder.display()
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Could not read an entry in '{}': {error}", folder.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            presentation_paths(&path, paths)?;
            continue;
        }
        if !path.is_file()
            || path.file_name().and_then(|value| value.to_str()) == Some("library.json")
        {
            continue;
        }
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !matches!(
            extension.as_str(),
            "png" | "jpg" | "jpeg" | "mp4" | "mov" | "mp3" | "wav"
        ) {
            paths.push(path);
        }
    }
    Ok(())
}

/// Reports `(phase, done, total)` while a ProPresenter import or export runs; a total of 0 has no count.
pub(crate) type Progress<'a> = &'a (dyn Fn(&str, usize, usize) + Sync);

/// Maps `items` on all cores; the results keep the order of `items`.
pub(crate) fn parallel_map<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let chunk = items.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let work = &work;
        let handles = items
            .chunks(chunk)
            .map(|items| scope.spawn(move || items.iter().map(work).collect::<Vec<_>>()))
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("parallel work does not panic"))
            .collect()
    })
}

fn collect_presentations(
    paths: Vec<PathBuf>,
    items: &mut Vec<Value>,
    item_ids: &mut Vec<String>,
    stats: &mut ImportStats,
    decoded_one: &(dyn Fn() + Sync),
) -> Result<(), String> {
    let decoded = parallel_map(&paths, |path| {
        let decoded = fs::read(path).ok().map(|bytes| {
            let item = propresenter_proto::decode_presentation(&bytes, path);
            (bytes, item)
        });
        decoded_one();
        decoded
    });
    for (path, decoded) in paths.into_iter().zip(decoded) {
        stats.scanned();
        let Some((bytes, item)) = decoded else {
            stats.skipped(&path, "file could not be read");
            continue;
        };
        stats.source_version(&path, &bytes);
        let Some(mut item) = item else {
            // A library can contain non-presentation metadata files.  They are
            // intentionally skipped instead of being treated as slide text.
            stats.skipped(&path, "file is not a supported ProPresenter presentation");
            continue;
        };
        stats.findings(&path, &item);
        let fallback_title = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("Presentation");
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .unwrap_or(fallback_title)
            .to_string();
        let id = unique_id(
            &safe_name(&title, "presentation"),
            items
                .iter()
                .filter_map(|value| value.get("id").and_then(Value::as_str)),
        );
        let Some(object) = item.as_object_mut() else {
            stats.skipped(&path, "decoded presentation has no object payload");
            continue;
        };
        object.insert("id".to_string(), json!(id));
        object.insert("title".to_string(), json!(title));
        let Some(slides) = object.get_mut("slides").and_then(Value::as_array_mut) else {
            stats.skipped(&path, "decoded presentation has no slides array");
            continue;
        };
        for (index, slide) in slides.iter_mut().enumerate() {
            if let Some(slide) = slide.as_object_mut() {
                slide.insert("id".to_string(), json!(format!("slide-{}", index + 1)));
            }
        }
        item_ids.push(id);
        items.push(item);
    }
    Ok(())
}

fn import_native_playlists(
    source: &Path,
    items: &[Value],
    stats: &mut ImportStats,
) -> Result<Vec<Value>, String> {
    let playlists_root = source.join("Playlists");
    if !playlists_root.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    collect_files_with_extension(&playlists_root, &mut files, &["proplaylist", ""])?;
    files.sort();
    let mut imported: Vec<Value> = Vec::new();
    for file in files {
        // These native documents belong to the media bins, not presentation playlists.
        if file == playlists_root.join("Media") || file == playlists_root.join("Audio") {
            continue;
        }
        // Playlist templates are a ProPresenter-only feature; Orbit has no playlist templates.
        if file == playlists_root.join("Templates").join("PlaylistTemplates") {
            continue;
        }
        stats.scanned();
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.skipped(&file, "file could not be read");
                continue;
            }
        };
        stats.source_version(&file, &bytes);
        let mut decoded_playlists = propresenter_proto::decode_playlists(&bytes);
        if decoded_playlists.is_empty() {
            stats.skipped(&file, "file is not a supported ProPresenter playlist");
        }
        let mut identities = HashMap::new();
        let mut used = imported
            .iter()
            .filter_map(|playlist| playlist["id"].as_str().map(str::to_string))
            .collect::<Vec<_>>();
        for playlist in &decoded_playlists {
            let source_id = playlist["id"]
                .as_str()
                .ok_or("Imported playlist identity is required.")?;
            if identities.contains_key(source_id) {
                return Err("ProPresenter playlist document contains duplicate identities.".into());
            }
            let id = unique_id(source_id, used.iter().map(String::as_str));
            used.push(id.clone());
            identities.insert(source_id.to_string(), id);
        }
        for playlist in &mut decoded_playlists {
            playlist["id"] = json!(identities[playlist["id"].as_str().unwrap()]);
            if let Some(parent) = playlist["parentId"]
                .as_str()
                .filter(|parent| !parent.is_empty())
            {
                playlist["parentId"] = json!(identities
                    .get(parent)
                    .ok_or("Imported playlist parent is missing.")?);
            }
        }
        for mut playlist in decoded_playlists {
            stats.findings(&file, &playlist);
            let Some(object) = playlist.as_object_mut() else {
                stats.skipped(&file, "decoded playlist has no object payload");
                continue;
            };
            let Some(entries) = object.get_mut("items").and_then(Value::as_array_mut) else {
                stats.skipped(&file, "decoded playlist has no items array");
                continue;
            };
            let mut matched = Vec::new();
            for mut entry in std::mem::take(entries) {
                let Some(entry_object) = entry.as_object_mut() else {
                    continue;
                };
                if entry_object.get("type").and_then(Value::as_str) == Some("cue") {
                    stats.warn(
                        &file,
                        "inline playlist cue is unsupported; retained as an unlinked placeholder",
                    );
                    entry_object.insert("type".into(), json!("placeholder"));
                }
                let entry_type = entry_object.get("type").and_then(Value::as_str);
                if matches!(entry_type, Some("presentation") | Some("placeholder")) {
                    let document_path = entry_object
                        .get("documentPath")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let Some(item_id) = crate::workspace_import::match_presentation(
                        &Value::Object(entry_object.clone()),
                        source,
                        items,
                    ) else {
                        if !document_path.is_empty()
                            || entry_object.contains_key("documentRelativePath")
                        {
                            stats.warn(&file, &format!("presentation reference could not be resolved; retained as an unlinked placeholder: {document_path}"));
                        }
                        entry_object.insert("type".into(), json!("placeholder"));
                        entry_object.remove("arrangementId");
                        entry_object.remove("documentRelativePath");
                        entry_object.remove("documentPath");
                        matched.push(entry);
                        continue;
                    };
                    if entry_type == Some("presentation") {
                        entry_object.insert("itemId".to_string(), json!(item_id));
                    } else {
                        entry_object.insert("linkedItemId".to_string(), json!(item_id));
                    }
                    entry_object.remove("documentPath");
                    entry_object.remove("documentRelativePath");
                }
                matched.push(entry);
            }
            *entries = matched;
            let item_ids = entries
                .iter()
                .filter(|entry| entry.get("type").and_then(Value::as_str) == Some("presentation"))
                .filter_map(|entry| {
                    entry
                        .get("itemId")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect::<Vec<_>>();
            let _ = entries;
            if !item_ids.is_empty() {
                object.insert("itemIds".to_string(), json!(item_ids));
            }
            let base_id = object
                .get("id")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| safe_name(&file.to_string_lossy(), "playlist"));
            let id = unique_id(
                &base_id,
                imported
                    .iter()
                    .filter_map(|value| value.get("id").and_then(Value::as_str)),
            );
            object.insert("id".to_string(), json!(id));
            imported.push(playlist);
        }
    }
    Ok(imported)
}

/// ProPresenter stores a configuration document either as a single file or as a folder of files.
fn configuration_files(root: &Path, extensions: &[&str]) -> Result<Vec<PathBuf>, String> {
    if root.is_file() {
        return Ok(vec![root.to_path_buf()]);
    }
    let mut files = Vec::new();
    if root.is_dir() {
        collect_files_with_extension(root, &mut files, extensions)?;
        files.sort();
    }
    Ok(files)
}

fn collect_files_with_extension(
    folder: &Path,
    files: &mut Vec<PathBuf>,
    extensions: &[&str],
) -> Result<(), String> {
    for entry in fs::read_dir(folder).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            collect_files_with_extension(&path, files, extensions)?;
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if extensions.iter().any(|candidate| *candidate == extension) {
            files.push(path);
        }
    }
    Ok(())
}

fn import_native_themes(source: &Path, stats: &mut ImportStats) -> Result<Vec<Value>, String> {
    let root = source.join("Themes");
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    collect_files_with_extension(&root, &mut files, &["", "protheme"])?;
    files.sort();
    let mut themes: Vec<Value> = Vec::new();
    for file in files {
        stats.scanned();
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.skipped(&file, "file could not be read");
                continue;
            }
        };
        let fallback_title = file
            .file_stem()
            .and_then(|value| value.to_str())
            .filter(|value| !value.eq_ignore_ascii_case("theme"))
            .map(str::to_string)
            .or_else(|| {
                file.parent()
                    .and_then(Path::file_name)
                    .and_then(|value| value.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "Theme".to_string());
        stats.source_version(&file, &bytes);
        let Some(mut theme) = propresenter_proto::decode_template(&bytes, &file, &fallback_title)
        else {
            stats.skipped(&file, "file is not a supported ProPresenter theme");
            continue;
        };
        stats.findings(&file, &theme);
        let id = unique_id(
            &safe_name(&fallback_title, "theme"),
            themes
                .iter()
                .filter_map(|value| value.get("id").and_then(Value::as_str)),
        );
        if let Some(object) = theme.as_object_mut() {
            object.insert("id".to_string(), json!(id));
        }
        themes.push(theme);
    }
    Ok(themes)
}

fn import_native_timers(source: &Path, stats: &mut ImportStats) -> Result<Vec<Value>, String> {
    let root = source.join("Configuration").join("Timers");
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut files = if root.is_file() {
        vec![root.clone()]
    } else {
        Vec::new()
    };
    if files.is_empty() {
        collect_files_with_extension(&root, &mut files, &["", "timers"])?;
    }
    let mut timers = Vec::new();
    for file in files {
        stats.scanned();
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.skipped(&file, "file could not be read");
                continue;
            }
        };
        if let Some(values) = propresenter_proto::decode_timers(&bytes) {
            timers.extend(values);
        } else {
            stats.skipped(&file, "file is not a supported ProPresenter timer document");
        }
    }
    let mut ids = HashSet::new();
    Ok(timers
        .into_iter()
        .filter(|timer| {
            timer
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| ids.insert(id.to_string()))
        })
        .collect())
}

/// Imports `Presets/Effect` presets; each file holds one `Effect.Preset`.
fn import_native_effect_presets(
    source: &Path,
    stats: &mut ImportStats,
) -> Result<Vec<Value>, String> {
    let root = source.join("Presets").join("Effect");
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    collect_files_with_extension(&root, &mut files, &["", "effectpreset"])?;
    files.sort();
    let mut presets: Vec<Value> = Vec::new();
    for file in files {
        stats.scanned();
        let Ok(bytes) = fs::read(&file) else {
            stats.skipped(&file, "file could not be read");
            continue;
        };
        let mut unsupported = Vec::new();
        let Some(preset) = propresenter_proto::decode_effect_preset(&bytes, &mut unsupported)
        else {
            stats.skipped(&file, "file is not a ProPresenter effect preset");
            continue;
        };
        if !unsupported.is_empty() {
            stats.findings(&file, &json!({ "unsupportedMediaEffects": unsupported }));
        }
        let duplicate = presets.iter().any(|existing| {
            existing["id"] == preset["id"]
                || existing["title"].as_str().map(str::to_lowercase)
                    == preset["title"].as_str().map(str::to_lowercase)
        });
        if duplicate {
            stats.skipped(&file, "effect preset id or title is already imported");
            continue;
        }
        presets.push(preset);
    }
    Ok(presets)
}

/// Imports `Presets/Transition` favorites; each file holds one `Transition.Preset`.
fn import_native_transition_presets(
    source: &Path,
    stats: &mut ImportStats,
) -> Result<Vec<Value>, String> {
    let root = source.join("Presets").join("Transition");
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    collect_files_with_extension(&root, &mut files, &["", "transitionpreset"])?;
    files.sort();
    let mut presets: Vec<Value> = Vec::new();
    for file in files {
        stats.scanned();
        let Ok(bytes) = fs::read(&file) else {
            stats.skipped(&file, "file could not be read");
            continue;
        };
        let Some(mut preset) = propresenter_proto::decode_transition_preset(&bytes) else {
            stats.skipped(
                &file,
                "file is not a ProPresenter transition preset of a built-in library effect",
            );
            continue;
        };
        if let Some(names) = preset
            .as_object_mut()
            .and_then(|object| object.remove("unsupportedTransitionVariables"))
        {
            stats.findings(&file, &json!({ "unsupportedTransitionVariables": names }));
        }
        let duplicate = presets.iter().any(|existing| {
            existing["id"] == preset["id"]
                || existing["name"].as_str().map(str::to_lowercase)
                    == preset["name"].as_str().map(str::to_lowercase)
        });
        if duplicate {
            stats.skipped(&file, "transition preset id or name is already imported");
            continue;
        }
        presets.push(preset);
    }
    Ok(presets)
}

fn import_native_masks(source: &Path, stats: &mut ImportStats) -> Result<Vec<Value>, String> {
    let candidates = [
        source.join("Workspace"),
        source.join("Configuration").join("Workspace"),
        source.join("Masks"),
        source.join("Configuration").join("Masks"),
    ];
    for candidate in candidates {
        if !candidate.is_file() {
            continue;
        }
        stats.scanned();
        let bytes = match fs::read(&candidate) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.skipped(&candidate, "file could not be read");
                continue;
            }
        };
        if let Some(mut masks) = propresenter_proto::decode_masks(&bytes, &candidate) {
            normalize_imported_canvas_documents(&mut masks)?;
            for value in &masks {
                stats.findings(&candidate, value);
            }
            return Ok(masks);
        }
        stats.skipped(
            &candidate,
            "file is not a supported ProPresenter mask document",
        );
    }
    Ok(Vec::new())
}

fn import_native_stage_layouts(
    source: &Path,
    stats: &mut ImportStats,
) -> Result<Vec<Value>, String> {
    let candidates = [
        source.join("Stage"),
        source.join("Configuration").join("Stage"),
    ];
    for candidate in candidates {
        if !candidate.is_file() {
            continue;
        }
        stats.scanned();
        let bytes = match fs::read(&candidate) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.skipped(&candidate, "file could not be read");
                continue;
            }
        };
        stats.source_version(&candidate, &bytes);
        if let Some(mut layouts) = propresenter_proto::decode_stage(&bytes, &candidate) {
            normalize_imported_canvas_documents(&mut layouts)?;
            for value in &layouts {
                stats.findings(&candidate, value);
            }
            return Ok(layouts);
        }
        stats.skipped(
            &candidate,
            "file is not a supported ProPresenter stage document",
        );
    }
    Ok(Vec::new())
}

// ProPresenter's embedded Stage and mask slides need an Orbit editing ID and a layer list.
fn normalize_imported_canvas_documents(layouts: &mut [Value]) -> Result<(), String> {
    for layout in layouts
        .iter_mut()
        .filter(|layout| layout["sourceType"] == "propresenter")
    {
        let id = layout["id"]
            .as_str()
            .ok_or("Imported canvas document ID is required.")?;
        let slide_id = format!("{id}-slide");
        let slide = layout["slide"]
            .as_object_mut()
            .ok_or("Imported canvas document slide must be an object.")?;
        slide.entry("id").or_insert_with(|| json!(slide_id));
        slide.entry("layers").or_insert_with(|| json!([]));
        slide.entry("width").or_insert_with(|| json!(1920));
        slide.entry("height").or_insert_with(|| json!(1080));
    }
    Ok(())
}

fn import_native_workspace_config(source: &Path, stats: &mut ImportStats) -> Result<Value, String> {
    let candidates = [
        source.join("Workspace"),
        source.join("Configuration").join("Workspace"),
    ];
    for candidate in candidates {
        if !candidate.is_file() {
            continue;
        }
        stats.scanned();
        let bytes = match fs::read(&candidate) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.skipped(&candidate, "file could not be read");
                continue;
            }
        };
        let mut warnings = Vec::new();
        if let Some(config) = propresenter_proto::decode_workspace_config(&bytes, &mut warnings)? {
            for warning in warnings {
                stats.warn(&candidate, &warning);
            }
            return Ok(config);
        }
        stats.skipped(
            &candidate,
            "file is not a supported ProPresenter workspace document",
        );
    }
    Ok(json!({
        "screenConfig": {},
        "stageScreenAssignments": [],
        "audienceLooks": [],
        "videoInputs": [],
        "audioInputs": [],
        "recordingPresets": []
    }))
}

/// The background, foreground and message layer defaults from ProPresenter's preferences.
fn import_native_layer_transitions(
    preferences: Option<&Path>,
    stats: &mut ImportStats,
) -> Map<String, Value> {
    let Some(path) = preferences else {
        return Map::new();
    };
    stats.scanned();
    let Ok(text) = fs::read_to_string(path) else {
        stats.skipped(
            path,
            "ProPresenter preferences could not be read; layer transitions were not imported",
        );
        return Map::new();
    };
    let (layers, unsupported) = propresenter_proto::decode_layer_transition_preferences(&text);
    for finding in unsupported {
        stats.warn(
            path,
            &format!(
                "{finding} is not in the built-in library Orbit supports; it was not imported"
            ),
        );
    }
    layers
}

/// The props and the props layer transition of `Configuration/Props`.
fn import_native_props(
    source: &Path,
    stats: &mut ImportStats,
) -> Result<(Vec<Value>, Option<Value>), String> {
    let root = source.join("Configuration").join("Props");
    if !root.exists() {
        return Ok((Vec::new(), None));
    }
    let relative_root = if root.is_file() {
        root.parent().unwrap_or(&root)
    } else {
        &root
    };
    let mut files = if root.is_file() {
        vec![root.clone()]
    } else {
        Vec::new()
    };
    if files.is_empty() {
        collect_files_with_extension(&root, &mut files, &["", "props"])?;
    }
    let mut props: Vec<Value> = Vec::new();
    let mut layer_transition = None;
    for file in files {
        stats.scanned();
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.skipped(&file, "file could not be read");
                continue;
            }
        };
        stats.source_version(&file, &bytes);
        let has_transition = propresenter_proto::decode_props_transition(&bytes);
        let transition_only = has_transition.is_some();
        if let Some(mut found) = has_transition {
            stats.findings(&file, &Value::Object(found.clone()));
            if let Some(transition) = found.remove("transition") {
                if layer_transition
                    .as_ref()
                    .is_some_and(|current| current != &transition)
                {
                    stats.warn(&file, "props documents define different layer transitions; the first was imported");
                } else {
                    layer_transition = Some(transition);
                }
            }
        }
        if let Some(values) = propresenter_proto::decode_props(&bytes, &file) {
            for value in &values {
                stats.findings(&file, value);
            }
            let relative = file.strip_prefix(relative_root).unwrap_or(&file);
            let folder = relative
                .parent()
                .filter(|value| !value.as_os_str().is_empty())
                .map(|value| value.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            for (index, mut prop) in values.into_iter().enumerate() {
                let Some(object) = prop.as_object_mut() else {
                    continue;
                };
                object.insert(
                    "id".to_string(),
                    json!(unique_id(
                        &format!(
                            "prop-{}-{}",
                            safe_name(&relative.to_string_lossy(), "prop"),
                            index + 1
                        ),
                        props
                            .iter()
                            .filter_map(|value| value.get("id").and_then(Value::as_str)),
                    )),
                );
                if object
                    .get("folder")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                    && !folder.is_empty()
                {
                    object.insert("folder".to_string(), json!(&folder));
                }
                props.push(prop);
            }
        } else if !transition_only {
            stats.skipped(&file, "file is not a supported ProPresenter props document");
        }
    }
    Ok((props, layer_transition))
}

fn import_native_definitions(
    source: &Path,
    stats: &mut ImportStats,
    name: &str,
    decode: fn(&[u8]) -> Option<Vec<Value>>,
) -> Vec<Value> {
    for candidate in [source.join("Configuration").join(name), source.join(name)] {
        if !candidate.is_file() {
            continue;
        }
        stats.scanned();
        match fs::read(&candidate) {
            Ok(bytes) => {
                if let Some(entries) = decode(&bytes) {
                    return entries;
                }
                stats.skipped(
                    &candidate,
                    &format!("file is not a supported ProPresenter {name} document"),
                );
            }
            Err(_) => stats.skipped(&candidate, "file could not be read"),
        }
    }
    Vec::new()
}

fn import_native_messages(
    source: &Path,
    themes: &[Value],
    stats: &mut ImportStats,
) -> Result<Vec<Value>, String> {
    let files = configuration_files(
        &source.join("Configuration").join("Messages"),
        &["", "messages"],
    )?;
    let mut messages = Vec::new();
    for file in files {
        stats.scanned();
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.skipped(&file, "file could not be read");
                continue;
            }
        };
        if let Some(values) = propresenter_proto::decode_messages(&bytes) {
            for mut message in values {
                resolve_message_template(&mut message, themes, &file, stats);
                messages.push(message);
            }
        } else {
            stats.skipped(
                &file,
                "file is not a supported ProPresenter messages document",
            );
        }
    }
    Ok(messages)
}

/// ProPresenter messages name their template by theme slide UUID; imported theme slides keep
/// that UUID as `sourceSlideId`.
fn resolve_message_template(
    message: &mut Value,
    themes: &[Value],
    file: &Path,
    stats: &mut ImportStats,
) {
    let Some(slide_id) = message.get("templateSlideId").and_then(Value::as_str) else {
        return;
    };
    let resolved = themes.iter().find_map(|theme| {
        let slide =
            theme.get("slides")?.as_array()?.iter().find(|slide| {
                slide.get("sourceSlideId").and_then(Value::as_str) == Some(slide_id)
            })?;
        Some((theme.get("id")?.clone(), slide.get("id")?.clone()))
    });
    match resolved {
        Some((theme_id, theme_slide_id)) => {
            message["themeId"] = theme_id;
            message["themeSlideId"] = theme_slide_id;
        }
        None => {
            stats.warn(
                file,
                &format!(
                "message {} uses template slide {slide_id}, which is not an imported theme slide",
                message.get("title").and_then(Value::as_str).unwrap_or_default()
            ),
            )
        }
    }
}

fn import_native_macros(
    source: &Path,
    stats: &mut ImportStats,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let files = configuration_files(
        &source.join("Configuration").join("Macros"),
        &["", "macros"],
    )?;
    let mut macros = Vec::new();
    let mut collections = Vec::new();
    for file in files {
        stats.scanned();
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.skipped(&file, "file could not be read");
                continue;
            }
        };
        if let Some(values) = propresenter_proto::decode_macros(&bytes) {
            for value in &values {
                stats.findings(&file, value);
            }
            macros.extend(values);
            let decoded_collections = propresenter_proto::decode_macro_collections(&bytes)
                .ok_or_else(|| format!("{}: invalid macro collections document", file.display()))?;
            collections.extend(decoded_collections);
        } else if let Some(values) =
            propresenter_proto::decode_macro_collections(&bytes).filter(|values| !values.is_empty())
        {
            collections.extend(values);
        } else {
            stats.skipped(
                &file,
                "file is not a supported ProPresenter macros document",
            );
        }
    }
    Ok((macros, collections))
}

fn import_native_clear_groups(
    source: &Path,
    stats: &mut ImportStats,
) -> Result<Vec<Value>, String> {
    let file = source.join("Configuration").join("ClearGroups");
    if !file.is_file() {
        return Ok(Vec::new());
    }
    stats.scanned();
    let Ok(bytes) = fs::read(&file) else {
        stats.skipped(&file, "file could not be read");
        return Ok(Vec::new());
    };
    let Some((groups, findings)) = propresenter_proto::decode_clear_groups(&bytes) else {
        stats.skipped(
            &file,
            "file is not a supported ProPresenter clear groups document",
        );
        return Ok(Vec::new());
    };
    for finding in findings {
        stats.warn(&file, &finding);
    }
    Ok(groups)
}

fn import_native_media(
    documents: &Path,
    source: &Path,
    stats: &mut ImportStats,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let mut libraries = Vec::new();
    let mut media = Vec::new();
    let mut smart_folders = Vec::new();
    let playlists = documents.join("Playlists");
    for (name, category, default) in [
        ("Media", "graphics", default_graphics_playlist()),
        ("Audio", "audio", default_audio_playlist()),
    ] {
        let file = playlists.join(name);
        let (bins, smart) = match fs::read(&file) {
            Ok(bytes) => {
                stats.scanned();
                propresenter_proto::decode_media_bins(&bytes, category)
                    .map_err(|error| format!("Could not import {}: {error}", file.display()))?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Vec::new(), Vec::new()),
            Err(error) => return Err(format!("Could not read {}: {error}", file.display())),
        };
        smart_folders.extend(smart);
        if !bins.iter().any(|bin| default["id"] == bin.id) {
            libraries.push(default);
        }
        for bin in bins {
            libraries.push(json!({
                "id": bin.id,
                "sourceId": bin.source_id,
                "title": bin.title,
                "type": if bin.folder { "folder" } else { "playlist" },
                "mediaType": category,
                "parentId": bin.parent,
                "itemFiles": [],
            }));
            for cue in bin.cues {
                let Some(path) = media_bin_path(source, &cue) else {
                    stats.warn(
                        &file,
                        &format!(
                            "Playlist {} has a cue without a supported file path",
                            bin.title
                        ),
                    );
                    continue;
                };
                let media_type = path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .and_then(|extension| propresenter_media_type(&extension.to_ascii_lowercase()));
                let Some(media_type) = media_type
                    .filter(|kind| (*kind == "audio") == (category == "audio"))
                    .or_else(|| {
                        (category == "audio"
                            && media_type == Some("video")
                            && crate::native_media::validate_audio_file(&path).is_ok())
                        .then_some("audio")
                    })
                else {
                    stats.warn(
                        &file,
                        &format!(
                            "Playlist {} contains unsupported media: {}",
                            bin.title,
                            path.display()
                        ),
                    );
                    continue;
                };
                for warning in cue.warnings {
                    stats.warn(&file, &format!("{}: {warning}", path.display()));
                }
                let exists = path.is_file();
                if !exists {
                    let name = path
                        .file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy();
                    stats.warn(
                        &file,
                        &format!(
                            "Media {name} is unavailable; its playlist entry was retained ({})",
                            path.display()
                        ),
                    );
                }
                let url = file_url(&path)?;
                let title = cue
                    .title
                    .as_deref()
                    .filter(|title| !title.is_empty())
                    .or_else(|| path.file_stem().and_then(|name| name.to_str()))
                    .unwrap_or("Media");
                let mut item = Map::from_iter([
                    (
                        "id".into(),
                        json!(format!("media-{}-{}", media_slug(title), media.len() + 1)),
                    ),
                    ("libraryId".into(), json!(bin.id)),
                    ("title".into(), json!(title)),
                    ("sourcePath".into(), json!(path)),
                    ("sourceUrl".into(), json!(&url)),
                    ("sourceId".into(), json!(url)),
                    ("type".into(), json!(media_type)),
                    ("externalSource".into(), json!(!exists)),
                ]);
                item.extend(cue.settings);
                media.push(Value::Object(item));
            }
        }
    }
    let (smart_libraries, smart_media) =
        import_native_smart_folders(&playlists.join("Media"), smart_folders, stats)?;
    libraries.extend(smart_libraries);
    media.extend(smart_media);
    Ok((libraries, media))
}

fn media_bin_path(source_root: &Path, cue: &propresenter_proto::MediaBinCue) -> Option<PathBuf> {
    let relative_path = |reference: &str| {
        let reference = reference.replace('\\', "/");
        if reference.contains(':') {
            return None;
        }
        validated_workspace_relative_path(&reference)
            .ok()
            .map(|path| source_root.join(path))
    };
    let relative = cue.relative_path.as_deref().and_then(relative_path);
    let absolute = cue.source.as_deref().and_then(|reference| {
        if reference.starts_with("file:") {
            return url::Url::parse(reference).ok()?.to_file_path().ok();
        }
        let path = Path::new(reference);
        if path.is_absolute() {
            Some(path.to_path_buf())
        } else {
            relative_path(reference)
        }
    });
    match relative {
        Some(relative)
            if relative.is_file() || absolute.as_ref().is_none_or(|path| !path.is_file()) =>
        {
            Some(relative)
        }
        _ => absolute,
    }
}

/// ProPresenter's smart media playlists become smart libraries linked to the same folder.
/// The files of the playlist's last folder sync are the library's known files, so files
/// that have since disappeared stay identified as missing media and can be relinked.
fn import_native_smart_folders(
    file: &Path,
    folders: Vec<Value>,
    stats: &mut ImportStats,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let mut libraries: Vec<Value> = Vec::new();
    let mut media = Vec::new();
    for folder in folders {
        let title = folder["title"].as_str().unwrap_or_default();
        let stored = PathBuf::from(folder["sourcePath"].as_str().unwrap_or_default());
        if !stored.is_absolute() {
            stats.warn(
                file,
                &format!("smart playlist {title} has no absolute folder; it was not imported"),
            );
            continue;
        }
        let root = if stored.is_dir() {
            stored.canonicalize().map_err(|error| error.to_string())?
        } else {
            stats.warn(file, &format!("smart playlist {title}: folder {} is missing; its files are listed as missing media", stored.display()));
            stored.clone()
        };
        let id = format!("smart-{}", safe_name(&root.to_string_lossy(), "playlist"));
        if libraries.iter().any(|library| library["id"] == json!(id)) {
            stats.warn(
                file,
                &format!("smart playlist {title} links a folder that is already imported"),
            );
            continue;
        }
        let mut known = Vec::new();
        let mut missing = 0;
        for item in folder["items"].as_array().into_iter().flatten() {
            let synced = Path::new(item["sourcePath"].as_str().unwrap_or_default());
            let Ok(relative) = synced.strip_prefix(&stored) else {
                stats.warn(
                    file,
                    &format!(
                        "smart playlist {title}: {} lies outside its folder; it was not imported",
                        synced.display()
                    ),
                );
                continue;
            };
            let path = root.join(relative);
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let media_type = media_type_for_extension(&extension);
            if media_type == "media" {
                stats.warn(
                    file,
                    &format!(
                        "smart playlist {title}: {} is not a media file Orbit plays",
                        path.display()
                    ),
                );
                continue;
            }
            let mut entry = media_file_entry(&path, &id, media_type)?;
            let object = entry
                .as_object_mut()
                .ok_or("Smart media entry must be an object.")?;
            object.insert("sourceId".into(), item["sourceId"].clone());
            if let Some(visual) = item["visual"].as_object() {
                object.extend(
                    visual
                        .iter()
                        .filter(|(key, _)| {
                            media_type == "video"
                                || (media_type == "image" && *key == "backgroundScale")
                        })
                        .map(|(key, value)| (key.clone(), value.clone())),
                );
            }
            object.insert(
                "backgroundBehavior".into(),
                folder["backgroundBehavior"].clone(),
            );
            if let Some(chain) = item.get("mediaEffects") {
                object.insert("mediaEffects".into(), chain.clone());
            }
            if let Some(effects) = item.get("unsupportedMediaEffects") {
                stats.findings(file, &json!({ "unsupportedMediaEffects": effects }));
            }
            if let Some(audio) = item["audio"].as_object() {
                object.extend(
                    audio
                        .iter()
                        .filter(|(key, _)| {
                            media_type == "audio"
                                || (media_type == "video" && *key == "audioRouting")
                        })
                        .map(|(key, value)| (key.clone(), value.clone())),
                );
            }
            for warning in item["warnings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                stats.warn(file, &format!("{}: {warning}", path.display()));
            }
            if !path.is_file() {
                object.insert("missing".into(), json!(true));
                missing += 1;
            }
            known.push(json!(path));
            media.push(entry);
        }
        if missing > 0 {
            stats.warn(file, &format!("smart playlist {title}: {missing} synced files are missing; they are listed in Missing media"));
        }
        libraries.push(json!({
            "id": id,
            "title": title,
            "type": "smart",
            "mediaType": "graphics",
            "parentId": folder["parentId"],
            "sourcePath": root,
            "sourceId": folder["sourceId"],
            "backgroundBehavior": folder["backgroundBehavior"],
            "knownSources": known,
        }));
    }
    Ok((libraries, media))
}

fn propresenter_media_type(extension: &str) -> Option<&'static str> {
    match extension {
        "aac" | "aiff" | "m4a" | "mp3" | "wav" => Some("audio"),
        "bmp" | "gif" | "jpeg" | "jpg" | "png" | "tif" | "tiff" | "webp" => Some("image"),
        "mov" | "mp4" => Some("video"),
        _ => None,
    }
}

fn media_slug(value: &str) -> String {
    let mut slug = String::new();
    let mut separator = false;
    for character in value.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            separator = false;
        } else if !separator && !slug.is_empty() {
            slug.push('-');
            separator = true;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "item".to_string()
    } else {
        slug.to_string()
    }
}

fn import_native_key_mappings(
    source: &Path,
    stats: &mut ImportStats,
) -> Result<Vec<Value>, String> {
    let root = [
        source.join("Configuration").join("KeyMappings"),
        source.join("Configuration").join("Key Mappings"),
        source.join("KeyMappings"),
        source.join("Key Mappings"),
    ]
    .into_iter()
    .find(|candidate| candidate.exists());
    let Some(root) = root else {
        return Ok(Vec::new());
    };
    let mut files = Vec::new();
    if root.is_file() {
        files.push(root);
    } else {
        collect_all_files(&root, &mut files)?;
    }
    files.sort();

    let mut bindings = HashMap::new();
    for file in files {
        stats.scanned();
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.skipped(&file, "key mappings file could not be read");
                continue;
            }
        };
        let Some(values) = propresenter_proto::decode_key_mappings(&bytes) else {
            stats.skipped(
                &file,
                "file is not a supported ProPresenter key mappings document",
            );
            continue;
        };
        for value in values {
            if let Some(id) = value.get("id").and_then(Value::as_str) {
                bindings.insert(id.to_string(), value);
            }
        }
    }
    let mut values = bindings.into_values().collect::<Vec<_>>();
    values.sort_by(|left, right| {
        left.get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .cmp(right.get("id").and_then(Value::as_str).unwrap_or_default())
    });
    Ok(values)
}

fn import_native_communications(
    source: &Path,
    stats: &mut ImportStats,
) -> Result<Vec<Value>, String> {
    let source_file = [
        source.join("Configuration").join("Communications"),
        source.join("Communications"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file());
    let Some(source_file) = source_file else {
        return Ok(Vec::new());
    };
    stats.scanned();
    let bytes = match fs::read(&source_file) {
        Ok(bytes) => bytes,
        Err(_) => {
            stats.skipped(&source_file, "communications file could not be read");
            return Ok(Vec::new());
        }
    };
    let Some(mut devices) = propresenter_proto::decode_communications(&bytes) else {
        stats.skipped(
            &source_file,
            "file is not a supported ProPresenter communications document",
        );
        return Ok(Vec::new());
    };
    devices.retain(
        |device| match crate::communication::validate_configuration(device) {
            Ok(()) => true,
            Err(error) => {
                let name = device["title"].as_str().unwrap_or("Communication device");
                stats.warn(
                    &source_file,
                    &format!("Device {name:?} was not imported: {error}"),
                );
                false
            }
        },
    );
    Ok(devices)
}

fn collect_all_files(folder: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries = fs::read_dir(folder)
        .map_err(|error| {
            format!(
                "Could not scan ProPresenter folder '{}': {error}",
                folder.display()
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Could not read an entry in '{}': {error}", folder.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            collect_all_files(&path, files)?;
        } else if path.is_file() {
            files.push(path);
        }
    }
    Ok(())
}

fn unique_id<'a, I>(base: &str, existing: I) -> String
where
    I: Iterator<Item = &'a str>,
{
    let existing = existing.collect::<Vec<_>>();
    if !existing.contains(&base) {
        return base.to_string();
    }
    let mut index = 2;
    loop {
        let candidate = format!("{base}-{index}");
        if !existing.iter().any(|value| *value == candidate) {
            return candidate;
        }
        index += 1;
    }
}

pub(crate) fn pro_presenter_export_losses(
    path: &Path,
    progress: Progress,
) -> Result<Vec<String>, String> {
    let mut workspace = read_workspace(path)?;
    crate::workspace_export::bind_video_inputs(&mut workspace);
    let object = workspace
        .as_object_mut()
        .ok_or_else(|| "Workspace must be an object.".to_string())?;
    let items = value_array(object, "library")?;
    let composed = parallel_map(&items, |item| content_themes::compose_item(object, item));
    object.insert("library".to_string(), Value::Array(composed));
    Ok(import_export_report::export_losses(&workspace, progress))
}

/// `reviewed_losses` is the answer of `pro_presenter_export_losses` for the same workspace revision.
pub(crate) fn export_pro_presenter_workspace_with_settings(
    path: &Path,
    destination: &Path,
    settings: &Value,
    reviewed_losses: Vec<String>,
    progress: Progress,
) -> Result<Value, String> {
    let mut workspace = read_workspace(path)?;
    workspace["screenConfig"] = crate::effective_workspace_screens(&workspace, settings);
    workspace["audioInputs"] = crate::effective_workspace_audio_inputs(&workspace, settings);
    export_pro_presenter_workspace_document(workspace, destination, reviewed_losses, progress)
}

fn export_pro_presenter_workspace_document(
    mut workspace: Value,
    destination: &Path,
    reviewed_losses: Vec<String>,
    progress: Progress,
) -> Result<Value, String> {
    let labels = workspace.get_mut("slideLabels").map(Value::take);
    let labels = labels
        .as_ref()
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if destination.exists() {
        return Err("The ProPresenter export destination already exists.".to_string());
    }
    crate::workspace_export::file_url(destination)?;
    crate::workspace_export::validate_references(&workspace)?;
    crate::workspace_export::bind_video_inputs(&mut workspace);
    let groups = crate::workspace_export::group_definitions(&workspace)?;
    workspace["groupSettings"] = Value::Object(groups.clone());
    let playlist_roots = crate::workspace_export::playlist_roots(
        workspace["playlist"]
            .as_array()
            .ok_or("Workspace playlists are required.")?,
    )?;
    let mut library_names = crate::workspace_export::Names::default();
    let mut theme_names = crate::workspace_export::Names::default();
    let export_directory = crate::workspace_export::NewDirectory::create(destination)?;
    fs::create_dir_all(destination.join("Libraries")).map_err(|error| error.to_string())?;
    fs::create_dir_all(destination.join("Playlists")).map_err(|error| error.to_string())?;
    fs::create_dir_all(destination.join("Configuration")).map_err(|error| error.to_string())?;
    let mut presentation_files = Vec::new();
    let mut media_files = crate::workspace_export::MediaFiles::default();
    let mut presentation_paths = Map::new();
    let items = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "library",
    )?;
    let libraries = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "libraries",
    )?;
    for library in &libraries {
        let library_object = library
            .as_object()
            .ok_or_else(|| "Library must be an object.".to_string())?;
        let title = library_object
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Library");
        let folder = destination
            .join("Libraries")
            .join(library_names.folder(title, "Library"));
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let mut item_names = crate::workspace_export::Names::default();
        for item_id in library_object
            .get("itemIds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let Some(item) = items
                .iter()
                .find(|item| item.get("id").and_then(Value::as_str) == Some(item_id))
            else {
                continue;
            };
            let item_title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Presentation");
            let file = folder.join(format!(
                "{}.pro",
                item_names.folder(item_title, "Presentation")
            ));
            presentation_paths.insert(
                item_id.to_string(),
                json!(crate::workspace_export::file_url(&file)?),
            );
            presentation_files.push((item, file));
        }
    }

    let assigned_ids = libraries
        .iter()
        .filter_map(|library| library.get("itemIds").and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_str)
        .collect::<std::collections::HashSet<_>>();
    let unassigned = items.iter().filter(|item| {
        item.get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| !assigned_ids.contains(id))
    });
    if unassigned.clone().next().is_some() {
        let folder = destination
            .join("Libraries")
            .join(library_names.reserve("Unassigned", "Library"));
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let mut item_names = crate::workspace_export::Names::default();
        for item in unassigned {
            let item_id = item.get("id").and_then(Value::as_str).unwrap_or("item");
            let item_title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Presentation");
            let file = folder.join(format!(
                "{}.pro",
                item_names.folder(item_title, "Presentation")
            ));
            presentation_paths.insert(
                item_id.to_string(),
                json!(crate::workspace_export::file_url(&file)?),
            );
            presentation_files.push((item, file));
        }
    }
    media_files.write_presentations(
        workspace.as_object().unwrap(),
        &presentation_files,
        destination,
        progress,
    )?;
    progress("exportMedia", 0, 0);

    let playlists = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "playlist",
    )?;
    fs::write(
        destination.join("Playlists/Library"),
        propresenter_proto::encode_workspace_playlist(
            &playlist_roots,
            &presentation_paths,
            destination,
        )?,
    )
    .map_err(|error| error.to_string())?;
    let (bin_workspace, bin_paths) = media_files.prepare_media_bins(&workspace, destination)?;
    for (file, kind) in [("Media", "graphics"), ("Audio", "audio")] {
        let bytes = propresenter_proto::media_bin_export::encode(&bin_workspace, &bin_paths, kind)?;
        fs::write(destination.join("Playlists").join(file), bytes)
            .map_err(|error| error.to_string())?;
    }
    let themes = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "themes",
    )?
    .into_iter()
    .map(crate::workspace_export::theme)
    .collect::<Vec<_>>();
    for theme in &themes {
        let title = theme
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Theme");
        let folder = destination
            .join("Themes")
            .join(theme_names.folder(title, "Theme"));
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        fs::write(
            folder.join("Theme"),
            media_files.encode_theme(workspace.as_object().unwrap(), theme, destination)?,
        )
        .map_err(|error| error.to_string())?;
    }
    let timers = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "countdownTimers",
    )?;
    let effect_presets = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "mediaEffectPresets",
    )?;
    if !effect_presets.is_empty() {
        let folder = destination.join("Presets").join("Effect");
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let mut file_names = crate::workspace_export::Names::default();
        for preset in &effect_presets {
            let bytes = propresenter_proto::encode_effect_preset(preset)
                .ok_or("Media effect preset cannot be exported.")?;
            let file_name =
                file_names.preset(preset["title"].as_str().unwrap_or_default(), "Effect");
            fs::write(folder.join(format!("{file_name}.effectPreset")), bytes)
                .map_err(|error| error.to_string())?;
        }
    }
    let transition_presets = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "transitionPresets",
    )?;
    if !transition_presets.is_empty() {
        let folder = destination.join("Presets").join("Transition");
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let mut file_names = crate::workspace_export::Names::default();
        for preset in &transition_presets {
            let bytes = propresenter_proto::encode_transition_preset(preset)
                .ok_or("Transition favorite cannot be exported.")?;
            let file_name =
                file_names.preset(preset["name"].as_str().unwrap_or_default(), "Transition");
            fs::write(folder.join(format!("{file_name}.transitionPreset")), bytes)
                .map_err(|error| error.to_string())?;
        }
    }
    if let Some(bytes) = propresenter_proto::device_export::encode_communications(&workspace) {
        let folder = destination.join("Configuration");
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        fs::write(folder.join("Communications"), bytes).map_err(|error| error.to_string())?;
    }
    if !timers.is_empty() {
        let folder = destination.join("Configuration");
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        fs::write(
            folder.join("Timers"),
            propresenter_proto::encode_timers(&timers),
        )
        .map_err(|error| error.to_string())?;
    }
    let masks = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "masks",
    )?;
    {
        fs::create_dir_all(destination.join("Configuration")).map_err(|error| error.to_string())?;
        let (masks, relative) = media_files.copy_collection_media(
            workspace.as_object().unwrap(),
            &masks,
            destination,
        )?;
        fs::write(
            destination.join("Configuration/Workspace"),
            propresenter_proto::screen_config::encode(
                &workspace,
                propresenter_proto::encode_workspace_masks(&masks, &relative),
            )?,
        )
        .map_err(|error| error.to_string())?;
    }
    let stage_layouts = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "stageLayouts",
    )?;
    if !stage_layouts.is_empty() {
        let (stage_layouts, relative) = media_files.copy_collection_media(
            workspace.as_object().unwrap(),
            &stage_layouts,
            destination,
        )?;
        fs::write(
            destination.join("Configuration/Stage"),
            propresenter_proto::encode_stage(&stage_layouts, &relative),
        )
        .map_err(|error| error.to_string())?;
    }
    let props = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "props",
    )?;
    let props_transition = workspace
        .get("layerTransitions")
        .and_then(|layers| layers.get("props"));
    if !props.is_empty() || props_transition.is_some() {
        let folder = destination.join("Configuration");
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let (props, relative) = media_files.copy_collection_media(
            workspace.as_object().unwrap(),
            &props,
            destination,
        )?;
        fs::write(
            folder.join("Props"),
            propresenter_proto::encode_props_with_media(&props, props_transition, &relative),
        )
        .map_err(|error| error.to_string())?;
    }
    if !groups.is_empty() {
        fs::write(
            destination.join("Configuration/Groups"),
            propresenter_proto::encode_groups(&groups)?,
        )
        .map_err(|error| error.to_string())?;
    }
    if !labels.is_empty() {
        fs::write(
            destination.join("Configuration/Labels"),
            propresenter_proto::encode_labels(labels)?,
        )
        .map_err(|error| error.to_string())?;
    }
    let messages = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "messages",
    )?;
    if !messages.is_empty() {
        let folder = destination.join("Configuration");
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        fs::write(
            folder.join("Messages"),
            propresenter_proto::encode_messages(&messages, &themes),
        )
        .map_err(|error| error.to_string())?;
    }
    let macros = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "macros",
    )?;
    let macro_collections = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "macroCollections",
    )?;
    if !macros.is_empty() || !macro_collections.is_empty() {
        let folder = destination.join("Configuration");
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let (macros, relative) = media_files.copy_collection_media(
            workspace.as_object().unwrap(),
            &macros,
            destination,
        )?;
        fs::write(
            folder.join("Macros"),
            propresenter_proto::encode_macros(&macros, &macro_collections, &relative)?,
        )
        .map_err(|error| error.to_string())?;
    }
    let clear_groups = value_array(
        workspace
            .as_object()
            .ok_or_else(|| "Workspace must be an object.".to_string())?,
        "clearGroups",
    )?;
    if !clear_groups.is_empty() {
        let folder = destination.join("Configuration");
        fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        fs::write(
            folder.join("ClearGroups"),
            propresenter_proto::encode_clear_groups(&clear_groups)?,
        )
        .map_err(|error| error.to_string())?;
    }
    let summary = json!({
        "destinationPath": destination,
        "exportedPresentations": presentation_files.len(),
        "exportedPlaylists": playlists.len(),
        "exportedThemes": themes.len(),
        "exportedTimers": timers.len(),
        "exportedMasks": masks.len(),
        "exportedStageLayouts": stage_layouts.len(),
        "exportedProps": props.len(),
        "exportedGroups": groups.len(),
        "exportedLabels":labels.len(),
        "exportedMessages": messages.len(),
        "exportedMacros": macros.len(),
        "exportedClearGroups": clear_groups.len(),
        "exportedEffectPresets": effect_presets.len(),
        "exportedTransitionPresets": transition_presets.len(),
        "missingMedia": media_files.missing.len()
    });
    let mut losses = media_files
        .missing
        .iter()
        .map(|file| {
            format!(
                "media/{}: the file is missing and was not copied",
                file.display()
            )
        })
        .collect::<Vec<_>>();
    losses.extend(reviewed_losses);
    fs::write(destination.join("export-report.json"), serde_json::to_vec_pretty(&json!({
        "format": "Presenter Orbit ProPresenter structure export",
        "summary": summary,
        "presentations": presentation_paths,
        "presentationNames": items.iter().map(|item| (item["id"].as_str().unwrap().to_string(), item["title"].clone())).collect::<Map<String, Value>>(),
        "losses": losses
    })).map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
    export_directory.commit();
    Ok(summary)
}

pub(crate) fn validate_audio_playlist_options(library: &Value) -> Result<(), String> {
    if library
        .get("audioShuffle")
        .is_some_and(|value| !value.is_boolean())
        || library.get("audioCrossfadeSeconds").is_some_and(|value| {
            value
                .as_f64()
                .is_none_or(|seconds| !seconds.is_finite() || !(0.0..=10.0).contains(&seconds))
        })
        || (library.get("audioShuffle").is_some() || library.get("audioCrossfadeSeconds").is_some())
            && (library["type"] != "playlist" || library["mediaType"] != "audio")
    {
        return Err("Shuffle and crossfade require an audio playlist, a boolean shuffle flag and a crossfade duration between 0 and 10 seconds.".into());
    }
    Ok(())
}
