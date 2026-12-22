use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs::{self, File},
    hash::{Hash, Hasher},
    io::{BufReader, BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;
pub(crate) mod shared;

const MANIFEST_NAME: &str = ".presenter-orbit-sync.json";
const MANIFEST_SCHEMA: &str = "presenter-orbit.sync";
const SNAPSHOT_SCHEMA: &str = "presenter-orbit.sync-snapshot";
const MISSING_PREFIX: &str = "orbit-missing://";
const SYNC_ASSET_PREFIX: &str = "orbit-sync://";
const MAX_MANIFEST_BYTES: u64 = 32 * 1024 * 1024;
pub(super) const MAX_SNAPSHOT_BYTES: u64 = 512 * 1024 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
struct SnapshotDocument<T> {
    schema: String,
    version: u64,
    content: T,
}

fn check_snapshot_size(bytes: u64) -> Result<(), String> {
    if bytes > MAX_SNAPSHOT_BYTES {
        return Err(format!(
            "Workspace data exceeds {} MiB. Share fewer categories at once.",
            MAX_SNAPSHOT_BYTES / (1024 * 1024)
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Scope {
    Libraries,
    Playlists,
    Media,
    Themes,
    Controls,
    Layouts,
    Presets,
}

impl Scope {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "libraries" => Ok(Self::Libraries),
            "playlists" => Ok(Self::Playlists),
            "media" => Ok(Self::Media),
            "themes" => Ok(Self::Themes),
            "presets" => Ok(Self::Presets),
            "layouts" => Ok(Self::Layouts),
            "controls" => Ok(Self::Controls),
            _ => Err(format!("Unsupported sync scope '{value}'.")),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Libraries => "libraries",
            Self::Playlists => "playlists",
            Self::Media => "media",
            Self::Themes => "themes",
            Self::Presets => "presets",
            Self::Layouts => "layouts",
            Self::Controls => "controls",
        }
    }

    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Libraries => &["libraries", "library"],
            Self::Playlists => &["playlist"],
            Self::Media => &["mediaLibraries", "media"],
            Self::Themes => &["themes"],
            Self::Presets => &["mediaEffectPresets", "transitionPresets"],
            Self::Layouts => &["stageLayouts", "masks", "audienceLooks"],
            Self::Controls => &[
                "props",
                "propFolders",
                "macros",
                "macroCollections",
                "messages",
                "countdownTimers",
                "clearGroups",
            ],
        }
    }

    fn collection_fields(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Libraries => &[("libraries", "libraries"), ("presentations", "library")],
            Self::Playlists => &[("playlists", "playlist")],
            Self::Media => &[("mediaLibraries", "mediaLibraries"), ("media", "media")],
            Self::Themes => &[("themes", "themes")],
            Self::Presets => &[
                ("mediaEffectPresets", "mediaEffectPresets"),
                ("transitionPresets", "transitionPresets"),
            ],
            Self::Layouts => &[
                ("stageLayouts", "stageLayouts"),
                ("masks", "masks"),
                ("audienceLooks", "audienceLooks"),
            ],
            Self::Controls => &[
                ("props", "props"),
                ("propFolders", "propFolders"),
                ("macros", "macros"),
                ("macroCollections", "macroCollections"),
                ("messages", "messages"),
                ("countdownTimers", "countdownTimers"),
                ("clearGroups", "clearGroups"),
            ],
        }
    }
}

#[derive(Clone)]
struct Snapshot {
    content: Value,
    assets: HashMap<String, PathBuf>,
}

struct Repository {
    generation: Option<String>,
    content: Value,
    assets: HashMap<String, PathBuf>,
    scopes: BTreeSet<String>,
}

struct Plan {
    merged: Value,
    entries: Vec<Value>,
    added: usize,
    updated: usize,
    conflicts: usize,
    unchanged: usize,
}

pub fn preview(
    workspace_path: &Path,
    repository: &Path,
    direction: &str,
    scopes: &[String],
    replace: bool,
) -> Result<Value, String> {
    let mut request = request(workspace_path, repository, direction, scopes, replace)?;
    let current = crate::workspace::read_workspace(&request.workspace_path)?;
    ensure_repository_unlocked(&request.repository_root)?;
    let mut repository_state = load_repository(&request.repository_root)?;
    let workspace_snapshot = prepare_snapshot(&mut request, &current, &mut repository_state)?;
    let (source, destination) = match request.direction.as_str() {
        "upload" => (&workspace_snapshot.content, &repository_state.content),
        "download" => (&repository_state.content, &workspace_snapshot.content),
        _ => unreachable!(),
    };
    let plan = merge(source, destination, &request)?;
    let unresolved =
        validate_dependencies(&plan.merged, &current, &request.scopes, &request.direction)?;
    let token = plan_token(&request, source, &repository_state, destination, &current)?;
    Ok(plan_value(
        &request,
        &plan,
        &token,
        source,
        destination,
        &unresolved,
    ))
}

pub fn apply(
    workspace_path: &Path,
    repository: &Path,
    direction: &str,
    scopes: &[String],
    replace: bool,
    expected_token: &str,
) -> Result<(Value, Vec<String>), String> {
    let mut request = request(workspace_path, repository, direction, scopes, replace)?;
    let _repository_lock = acquire_repository_lock(&request.repository_root)?;
    let current = crate::workspace::read_workspace(&request.workspace_path)?;
    let mut repository_state = load_repository(&request.repository_root)?;
    let workspace_snapshot = prepare_snapshot(&mut request, &current, &mut repository_state)?;
    let (source, destination) = match request.direction.as_str() {
        "upload" => (&workspace_snapshot.content, &repository_state.content),
        "download" => (&repository_state.content, &workspace_snapshot.content),
        _ => unreachable!(),
    };
    let plan = merge(source, destination, &request)?;
    let findings =
        validate_dependencies(&plan.merged, &current, &request.scopes, &request.direction)?;
    let token = plan_token(&request, source, &repository_state, destination, &current)?;
    if !findings.blockers.is_empty() {
        return Err(findings.blockers.join("\n"));
    }
    if token != expected_token {
        return Err("Sync preview is stale. Preview the operation again.".into());
    }

    let needs_upload_scope_marker = request.direction == "upload"
        && request
            .scopes
            .iter()
            .any(|scope| !repository_state.scopes.contains(scope.name()));
    let can_relink = request.direction == "download"
        && request.scopes.contains(&Scope::Media)
        && current["mediaLibraries"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|library| {
                library["type"] == "smart"
                    && library["sourcePath"].is_null()
                    && matching_smart_folder(library).is_some()
            });
    if plan.added == 0 && plan.updated == 0 && !needs_upload_scope_marker && !can_relink {
        return Ok((current, request.scope_names));
    }

    let result = match request.direction.as_str() {
        "upload" => {
            let assets = combine_assets(&repository_state.assets, &workspace_snapshot.assets)?;
            let scopes = repository_state
                .scopes
                .iter()
                .cloned()
                .chain(request.scopes.iter().map(|scope| scope.name().to_string()))
                .collect::<BTreeSet<_>>();
            write_repository(
                &request.repository_root,
                &plan.merged,
                &assets,
                &scopes,
                &repository_state,
                &request,
                &workspace_snapshot,
            )?;
            Ok(current)
        }
        "download" => {
            let mut selected = plan.merged.clone();
            let asset_sources =
                combine_assets(&repository_state.assets, &workspace_snapshot.assets)?;
            let additional_assets = prepare_download(
                &mut selected,
                &request.workspace_root,
                &asset_sources,
                &workspace_snapshot.assets,
            )?;
            // The merge keeps destination rows in place and appends new rows. Retain the
            // original references when an untouched local record has unavailable media.
            for field in request.scopes.iter().flat_map(|scope| scope.fields()) {
                if matches!(*field, "media" | "mediaLibraries") {
                    continue;
                }
                let rows = selected[*field]
                    .as_array_mut()
                    .ok_or("Missing sync collection.")?;
                for (index, row) in rows.iter_mut().enumerate() {
                    let local = &workspace_snapshot.content[*field][index];
                    if local == &plan.merged[*field][index] {
                        let mut missing = HashSet::new();
                        collect_prefixed(local, &mut missing, MISSING_PREFIX);
                        if !missing.is_empty() {
                            *row = current[*field][index].clone();
                        }
                    }
                }
            }
            if request.scopes.contains(&Scope::Media) {
                restore_local_smart_folders(&mut selected, &current)?;
            }
            let mut patch = Map::new();
            for scope in &request.scopes {
                for field in scope.fields() {
                    patch.insert((*field).to_string(), selected[*field].take());
                }
            }
            crate::workspace::save_read_workspace_with_routing(
                &request.workspace_path,
                current,
                &Value::Object(patch),
                &additional_assets,
                None,
                &selected["recordIds"],
            )
        }
        _ => unreachable!(),
    }?;
    Ok((result, request.scope_names))
}

struct Request {
    repository_source: PathBuf,
    _package: Option<tempfile::TempDir>,
    workspace_path: PathBuf,
    workspace_root: PathBuf,
    repository_root: PathBuf,
    direction: String,
    requested: Vec<Scope>,
    implicit_media: bool,
    scopes: Vec<Scope>,
    scope_names: Vec<String>,
    replace: bool,
}

fn request(
    workspace_path: &Path,
    repository: &Path,
    direction: &str,
    scopes: &[String],
    replace: bool,
) -> Result<Request, String> {
    if !matches!(direction, "upload" | "download") {
        return Err("Sync direction must be upload or download.".into());
    }
    if scopes.is_empty() {
        return Err("Select at least one sync scope.".into());
    }
    let mut parsed = Vec::with_capacity(scopes.len());
    let mut seen = HashSet::new();
    for name in scopes {
        let scope = Scope::parse(name)?;
        if !seen.insert(scope) {
            return Err(format!(
                "Sync scope '{}' was selected more than once.",
                scope.name()
            ));
        }
        parsed.push(scope);
    }
    reject_symlink_components(workspace_path)?;
    reject_symlink_components(repository)?;
    let workspace_path = workspace_path
        .canonicalize()
        .map_err(|error| format!("Workspace path is unavailable: {error}"))?;
    if workspace_path.file_name().and_then(|name| name.to_str())
        != Some(crate::workspace::WORKSPACE_FILE_NAME)
    {
        return Err("Workspace path must point to workspace.sqlite3.".into());
    }
    let workspace_root = workspace_path
        .parent()
        .ok_or("Workspace path has no parent folder.")?
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let repository_source = repository.canonicalize().map_err(|e| e.to_string())?;
    let package = if repository.is_file() {
        if direction != "download" {
            return Err("Packages are read-only.".into());
        }
        Some(crate::workspace_package::open_package(repository)?)
    } else {
        None
    };
    let repository = package.as_ref().map_or(repository, |folder| folder.path());
    let metadata = fs::symlink_metadata(repository).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("Sync repository must be an existing folder.".into());
    }
    let repository_root = repository
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if paths_overlap(&workspace_root, &repository_root) {
        return Err("Sync repository must be separate from the workspace.".into());
    }
    let scope_names = scopes.to_vec();
    Ok(Request {
        repository_source,
        _package: package,
        workspace_path,
        workspace_root,
        repository_root,
        direction: direction.to_string(),
        requested: parsed.clone(),
        implicit_media: !parsed.contains(&Scope::Media),
        scopes: parsed,
        scope_names,
        replace,
    })
}

fn prepare_snapshot(
    request: &mut Request,
    current: &Value,
    repository: &mut Repository,
) -> Result<Snapshot, String> {
    let ids = crate::workspace::record_ids(&request.workspace_path)?;
    let mut local = current.clone();
    request.scopes = if request.direction == "upload" {
        prepare_upload(&mut local, request, &ids)?
    } else {
        require_repository_scopes(repository, &request.requested)?;
        let mut scopes = linked_scopes(&mut repository.content, &request.requested)?;
        if request.implicit_media && select_linked_media(&mut repository.content, &scopes)? {
            scopes.push(Scope::Media);
        }
        scopes
    };
    request.scope_names = request.scopes.iter().map(|s| s.name().to_owned()).collect();
    capture_workspace(
        &request.workspace_root,
        local,
        &request.scopes,
        &ids,
        &mut |_| {},
    )
}

// Traverse only reachable records. A macro can refer back to itself or to another macro.
fn linked_scopes(document: &mut Value, requested: &[Scope]) -> Result<Vec<Scope>, String> {
    let mut scopes = requested.to_vec();
    let mut index = HashMap::new();
    let mut deps = Dependencies::default();
    for scope in ALL_SCOPES {
        for &field in scope.fields() {
            if requested.contains(&scope) {
                collect_dependencies(&document[field], field, &mut deps)?;
                continue;
            }
            for row in document[field].as_array().into_iter().flatten() {
                let id = item_id(row, field)?;
                index.insert((field, id), row);
                if let Some(alias) = row["sourceId"].as_str() {
                    index.entry((field, alias)).or_insert(row);
                }
            }
        }
    }
    let mut selected: HashMap<String, HashSet<String>> = HashMap::new();
    let mut pending = Vec::new();
    loop {
        pending.extend(deps.workspace_targets.drain());
        pending.extend(deps.presentations.drain().map(|id| ("library".into(), id)));
        pending.extend(deps.themes.drain().map(|(id, _)| ("themes".into(), id)));
        pending.extend(deps.media.drain().map(|id| ("media".into(), id)));
        let Some((field, id)) = pending.pop() else {
            break;
        };
        let Some(row) = index.get(&(field.as_str(), id.as_str())) else {
            continue;
        };
        if selected
            .entry(field.clone())
            .or_default()
            .insert(item_id(row, &field)?.to_owned())
        {
            collect_dependencies(row, &field, &mut deps)?;
        }
    }
    for scope in ALL_SCOPES {
        if scope == Scope::Media
            || requested.contains(&scope)
            || !scope
                .fields()
                .iter()
                .any(|field| selected.contains_key(*field))
        {
            continue;
        }
        scopes.push(scope);
        for &field in scope.fields() {
            let rows = document[field]
                .as_array_mut()
                .ok_or_else(|| format!("Missing {field} collection."))?;
            if field == "libraries" {
                for library in rows.iter_mut() {
                    let ids = library["itemIds"]
                        .as_array_mut()
                        .ok_or("Missing library membership.")?;
                    ids.retain(|id| {
                        id.as_str()
                            .is_some_and(|id| selected["library"].contains(id))
                    });
                }
                rows.retain(|row| row["itemIds"].as_array().is_some_and(|ids| !ids.is_empty()));
            } else {
                rows.retain(|row| {
                    selected
                        .get(field)
                        .is_some_and(|ids| item_id(row, field).is_ok_and(|id| ids.contains(id)))
                });
            }
        }
    }
    Ok(scopes)
}

fn prepare_upload(
    document: &mut Value,
    request: &Request,
    records: &HashMap<String, String>,
) -> Result<Vec<Scope>, String> {
    let mut scopes = linked_scopes(document, &request.requested)?;
    let mut media = document["media"].take();
    let rows = media.as_array_mut().ok_or("Missing workspace media.")?;
    let mut aliases = HashMap::new();
    for row in rows.iter() {
        let id = item_id(row, "media")?;
        if let Some(uuid) = records.get(&crate::workspace::record_key("media", id)) {
            aliases.insert(uuid.clone(), id.to_owned());
        }
    }
    // A real local ID takes precedence if it also occurs as a record UUID.
    for row in rows.iter() {
        aliases.remove(item_id(row, "media")?);
    }
    for field in scopes
        .iter()
        .flat_map(|scope| scope.fields())
        .filter(|field| **field != "media")
    {
        bind_media_actions(&mut document[*field], rows, &aliases)?;
    }
    document["media"] = media;
    if request.implicit_media && select_linked_media(document, &scopes)? {
        scopes.push(Scope::Media);
    }
    Ok(scopes)
}

const MEDIA_KEYS: [&str; 6] = [
    "mediaId",
    "mediaFillId",
    "audioId",
    "backgroundId",
    "mediaBackgroundId",
    "soundtrackMediaId",
];

// ProPresenter can retain the original URL as the action target after importing a managed copy.
fn bind_media_actions(
    value: &mut Value,
    rows: &mut Vec<Value>,
    aliases: &HashMap<String, String>,
) -> Result<(), String> {
    if let Some(object) = value.as_object_mut() {
        for key in MEDIA_KEYS {
            if let Some(local) = object
                .get(key)
                .and_then(Value::as_str)
                .and_then(|id| aliases.get(id))
            {
                object.insert(key.into(), json!(local));
            }
        }
    }
    if value["type"] == "media" {
        if let Some(target) = value["targetId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
        {
            let source = value["details"]["sourceUrl"]
                .as_str()
                .filter(|s| !s.is_empty());
            let local = aliases.get(&target).unwrap_or(&target);
            let found = rows
                .iter()
                .find(|row| row["id"] == *local)
                .or_else(|| rows.iter().find(|row| row["sourceId"] == target))
                .or_else(|| rows.iter().find(|row| row["sourceUrl"] == target));
            if let Some(row) = found {
                let id = item_id(row, "media")?.to_owned();
                if source.is_some() && row["missing"] != true && row["sourceUrl"].is_string() {
                    value["details"]["sourceUrl"] = row["sourceUrl"].clone();
                }
                value["targetId"] = json!(id);
            } else if let Some(url) = source.filter(|s| s.starts_with("file:")) {
                let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
                let path = parsed.to_file_path().ok();
                let file = path.as_deref().unwrap_or_else(|| Path::new(parsed.path()));
                let kind = crate::workspace::media_type_for_extension(
                    &file
                        .extension()
                        .and_then(|v| v.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase(),
                );
                let id = format!(
                    "action-{}",
                    Uuid::new_v5(&Uuid::NAMESPACE_URL, target.as_bytes())
                );
                let title = file
                    .file_stem()
                    .and_then(|v| v.to_str())
                    .ok_or("Media action requires a file name.")?;
                rows.push(json!({"id":id,"sourceId":target,"title":title,"type":kind,"sourcePath":path,"sourceUrl":url,"missing":!file.is_file() || path.is_none()}));
                value["targetId"] = json!(id);
            }
        }
    }
    match value {
        Value::Array(items) => {
            for item in items {
                bind_media_actions(item, rows, aliases)?;
            }
        }
        Value::Object(object) => {
            for item in object.values_mut() {
                bind_media_actions(item, rows, aliases)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn select_linked_media(document: &mut Value, scopes: &[Scope]) -> Result<bool, String> {
    let mut deps = Dependencies::default();
    for field in scopes
        .iter()
        .filter(|s| **s != Scope::Media)
        .flat_map(|scope| scope.fields())
    {
        collect_dependencies(&document[*field], field, &mut deps)?;
    }
    if deps.media.is_empty() {
        return Ok(false);
    }
    let mut media = document["media"].take();
    let rows = media.as_array_mut().ok_or("Missing media.")?;
    let mut selected = HashSet::new();
    loop {
        let before = selected.len();
        for row in rows.iter() {
            let id = item_id(row, "media")?;
            if (deps.media.contains(id)
                || row["sourceId"]
                    .as_str()
                    .is_some_and(|alias| deps.media.contains(alias)))
                && selected.insert(id.to_owned())
            {
                collect_dependencies(row, "media", &mut deps)?;
            }
        }
        if selected.len() == before {
            break;
        }
    }
    rows.retain(|row| row["id"].as_str().is_some_and(|id| selected.contains(id)));
    let libraries = document["mediaLibraries"]
        .as_array_mut()
        .ok_or("Missing media libraries.")?;
    for library in libraries
        .iter()
        .filter(|library| library["type"] == "smart")
    {
        let files = crate::workspace::smart_file_ids(
            library.as_object().ok_or("Invalid smart playlist.")?,
        )?;
        if files.values().any(|id| deps.media.contains(id)) {
            deps.media_libraries
                .insert(item_id(library, "mediaLibraries")?.to_owned());
        }
    }
    libraries.retain(|library| {
        library["id"]
            .as_str()
            .is_some_and(|id| deps.media_libraries.contains(id))
    });
    for library in libraries.iter_mut() {
        if let Some(files) = library.get_mut("itemFiles").and_then(Value::as_array_mut) {
            files.retain(|file| rows.iter().any(|row| row.get("assetFile") == Some(file)));
        }
        if let Some(ids) = library.get_mut("itemIds").and_then(Value::as_array_mut) {
            ids.retain(|id| id.as_str().is_some_and(|id| selected.contains(id)));
        }
    }
    let included = !rows.is_empty() || !libraries.is_empty();
    document["media"] = media;
    Ok(included)
}

fn content_object() -> Value {
    json!({
        "recordIds": {}, "libraries": [], "library": [], "playlist": [], "mediaLibraries": [],
        "media": [], "themes": [], "props":[],"propFolders":[],"macros":[],"macroCollections":[],"messages":[],"countdownTimers":[],"clearGroups":[],"stageLayouts":[],"masks":[],"audienceLooks":[],"mediaEffectPresets":[],"transitionPresets":[]
    })
}

fn detach_smart_folders(content: &mut Value) -> Result<(), String> {
    let mut media = content["media"].take();
    let rows = media.as_array_mut().ok_or("Missing sync media.")?;
    let mut smart = HashSet::new();
    for library in content["mediaLibraries"]
        .as_array_mut()
        .ok_or("Missing media libraries.")?
        .iter_mut()
        .filter(|v| v["type"] == "smart")
    {
        smart.insert(item_id(library, "mediaLibraries")?.to_owned());
        crate::workspace::remember_smart_files(library, rows)?;
        let object = library.as_object_mut().ok_or("Invalid smart playlist.")?;
        if let Some(path) = object.remove("sourcePath") {
            object.entry("smartFolderHint").or_insert(path);
        }
        object.remove("knownSources");
    }
    rows.retain(|row| {
        !row["libraryId"]
            .as_str()
            .is_some_and(|id| smart.contains(id))
    });
    let missing_files: HashSet<_> = rows
        .iter()
        .filter(|row| row["missing"] == true)
        .filter_map(|row| row["assetFile"].as_str())
        .collect();
    if !missing_files.is_empty() {
        for library in content["mediaLibraries"]
            .as_array_mut()
            .ok_or("Missing media libraries.")?
        {
            if let Some(files) = library.get_mut("itemFiles").and_then(Value::as_array_mut) {
                files.retain(|file| {
                    !file
                        .as_str()
                        .is_some_and(|path| missing_files.contains(path))
                });
            }
        }
    }
    for row in rows.iter_mut().filter(|row| row["missing"] == true) {
        let item = row.as_object_mut().ok_or("Invalid missing media item.")?;
        for key in [
            "sourcePath",
            "sourceUrl",
            "assetFile",
            "thumbnailFile",
            "thumbnailUrl",
            "thumbnailPath",
            "thumbnailMissing",
        ] {
            item.remove(key);
        }
    }
    content["media"] = media;
    Ok(())
}

fn matching_smart_folder(library: &Value) -> Option<&str> {
    let hint = library["smartFolderHint"].as_str()?;
    let path = Path::new(hint);
    let mut parts = path.components();
    #[cfg(windows)]
    match parts.next()? {
        Component::Prefix(prefix)
            if matches!(
                prefix.kind(),
                std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
            ) => {}
        _ => return None,
    }
    if parts.next()? != Component::RootDir
        || !matches!(parts.next()?, Component::Normal(_))
        || !parts.all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    reject_symlink_components(path).ok()?;
    fs::read_dir(path).ok()?;
    Some(hint)
}

fn restore_local_smart_folders(selected: &mut Value, current: &Value) -> Result<(), String> {
    let local = current["mediaLibraries"]
        .as_array()
        .ok_or("Missing local media libraries.")?;
    let mut linked = HashSet::new();
    for library in selected["mediaLibraries"]
        .as_array_mut()
        .ok_or("Missing media libraries.")?
        .iter_mut()
        .filter(|v| v["type"] == "smart")
    {
        if let Some(previous) = local
            .iter()
            .find(|row| row["type"] == "smart" && row["id"] == library["id"])
        {
            if let Some(path) = previous["sourcePath"]
                .as_str()
                .filter(|path| Path::new(path).is_dir())
            {
                library["sourcePath"] = json!(path);
                linked.insert(item_id(library, "mediaLibraries")?.to_owned());
                continue;
            }
        }
        if let Some(path) = matching_smart_folder(library) {
            library["sourcePath"] = json!(path);
        }
    }
    for item in selected["media"]
        .as_array_mut()
        .ok_or("Missing sync media.")?
        .iter_mut()
        .filter(|item| item["missing"] == true)
    {
        if let Some(previous) = current["media"]
            .as_array()
            .ok_or("Missing local media.")?
            .iter()
            .find(|row| row["id"] == item["id"])
        {
            *item = previous.clone();
        } else {
            // Reserve a workspace-relative location for later relinking without reading a remote path.
            item["assetFile"] = json!(format!("Assets/missing-{}", Uuid::new_v4()));
        }
    }
    selected["media"]
        .as_array_mut()
        .ok_or("Missing sync media.")?
        .extend(
            current["media"]
                .as_array()
                .ok_or("Missing local media.")?
                .iter()
                .filter(|row| {
                    row["libraryId"]
                        .as_str()
                        .is_some_and(|id| linked.contains(id))
                })
                .cloned(),
        );
    Ok(())
}

fn capture_workspace(
    root: &Path,
    mut workspace: Value,
    scopes: &[Scope],
    ids: &HashMap<String, String>,
    progress: &mut dyn FnMut(usize),
) -> Result<Snapshot, String> {
    let mut content = content_object();
    for scope in scopes {
        for field in scope.fields() {
            if !workspace[*field].is_array() {
                return Err(format!("Workspace {field} must be an array."));
            }
            content[*field] = workspace[*field].take();
        }
    }
    detach_smart_folders(&mut content)?;
    let mut scan = AssetScan {
        cache: None,
        assets: HashMap::new(),
        paths: HashMap::new(),
        progress,
    };
    capture_references(&mut content, None, root, &mut scan)?;
    let assets = scan.assets;
    // A linked file needs a managed destination before the workspace transaction stages it.
    for row in content["media"].as_array_mut().ok_or("Missing media.")? {
        if row.get("assetFile").is_none()
            && row["sourcePath"]
                .as_str()
                .is_some_and(|path| path.starts_with(SYNC_ASSET_PREFIX))
        {
            row["assetFile"] = row["sourcePath"].clone();
        }
    }
    validate_content_ids(&content, scopes)?;
    let mut records = Map::new();
    for field in scopes.iter().flat_map(|scope| scope.fields()) {
        for item in content[*field]
            .as_array()
            .ok_or("Missing sync collection.")?
        {
            let id = item_id(item, field)?;
            let key = crate::workspace::record_key(field, id);
            let uuid = match ids.get(&key) {
                Some(uuid) => uuid.clone(),
                None => crate::workspace::initial_uuid(&workspace, field, id)?.to_string(),
            };
            records.insert(key, json!(uuid));
        }
    }
    content["recordIds"] = Value::Object(records);
    Ok(Snapshot { content, assets })
}

struct AssetScan<'a> {
    cache: Option<&'a mut shared::Cache>,
    assets: HashMap<String, PathBuf>,
    paths: HashMap<PathBuf, String>,
    progress: &'a mut dyn FnMut(usize),
}

fn capture_references(
    value: &mut Value,
    key: Option<&str>,
    root: &Path,
    assets: &mut AssetScan<'_>,
) -> Result<(), String> {
    if matches!(key, Some("pagePaths" | "itemFiles")) {
        let pages = value
            .as_array_mut()
            .ok_or_else(|| format!("{key:?} must be an array."))?;
        for page in pages {
            capture_reference(page, key.unwrap(), root, assets)?;
        }
        return Ok(());
    }
    if let Some(key) = key.filter(|key| is_asset_key(key)) {
        capture_reference(value, key, root, assets)?;
        return Ok(());
    }
    match value {
        Value::Object(object) => {
            let is_import_source = object
                .get("sourceType")
                .and_then(Value::as_str)
                .is_some_and(|kind| matches!(kind, "propresenter" | "presenter-orbit"));
            if is_import_source && !object.contains_key("slides") {
                // Imported props and stage layouts retain the original document as provenance.
                object.remove("sourcePath");
            }
            // Synchronized media always restore as managed copies on the receiving host.
            object.remove("externalSource");
            for (child_key, child) in object.iter_mut() {
                if child_key == "sourcePath" && is_import_source {
                    continue;
                }
                capture_references(child, Some(child_key), root, assets)?;
            }
            reconcile_layer_sources(object);
        }
        Value::Array(values) => {
            for child in values {
                capture_references(child, None, root, assets)?;
            }
        }
        _ => {}
    }
    Ok(())
}

// A ProPresenter layer can retain a foreign URL alongside a usable local path.
const LAYER_SOURCES: &[(&str, &str)] = &[
    ("mediaSourcePath", "mediaUrl"),
    ("mediaPath", "mediaUrl"),
    ("mediaFillSourcePath", "mediaFillUrl"),
    ("backgroundMediaPath", "backgroundMediaUrl"),
    ("audioPath", "audioUrl"),
    ("logoImagePath", "logoImageUrl"),
    ("thumbnailPath", "thumbnailUrl"),
    ("sourcePath", "sourceUrl"),
];

fn reconcile_layer_sources(object: &mut Map<String, Value>) {
    for &(path, url) in LAYER_SOURCES {
        let (Some(a), Some(b)) = (
            object.get(path).and_then(Value::as_str),
            object.get(url).and_then(Value::as_str),
        ) else {
            continue;
        };
        if a.starts_with(MISSING_PREFIX)
            && (b.starts_with(SYNC_ASSET_PREFIX) || b.starts_with("data:"))
        {
            object.insert(path.into(), json!(b));
        } else if b.starts_with(MISSING_PREFIX) && !a.is_empty() {
            object.insert(url.into(), json!(a));
        }
    }
}

fn layer_key(key: &str) -> bool {
    matches!(
        key,
        "foregroundPath" | "artwork" | "thumbnailFile" | "itemFiles"
    ) || LAYER_SOURCES
        .iter()
        .any(|&(path, url)| key == path || key == url)
}

fn valid_missing_name(name: &str) -> bool {
    let Some((hash, file)) = name.split_once('-') else {
        return false;
    };
    hash.len() == 16
        && hash.bytes().all(|c| c.is_ascii_hexdigit())
        && !file.is_empty()
        && file.len() <= 120
        && file
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn missing_marker(text: &str) -> String {
    let name = text.rsplit(['/', '\\']).next().unwrap_or_default();
    if (text.replace('\\', "/").contains("/Media/Missing/") || text.starts_with("Missing/"))
        && valid_missing_name(name)
    {
        return format!("{MISSING_PREFIX}{name}");
    }
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hash);
    let file: String = name
        .chars()
        .take(120)
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "{MISSING_PREFIX}{:016x}-{}",
        hash.finish(),
        if file.is_empty() { "media" } else { &file }
    )
}

fn capture_reference(
    value: &mut Value,
    key: &str,
    root: &Path,
    assets: &mut AssetScan<'_>,
) -> Result<(), String> {
    let Some(text) = value.as_str() else {
        if value.is_null() {
            return Ok(());
        }
        return Err(format!("Asset reference {key} must be a path string."));
    };
    if text.is_empty() || text.starts_with("data:") {
        return Ok(());
    }
    let Some(path) = resolve_asset_path(text, key, root)? else {
        *value = json!(missing_marker(text));
        return Ok(());
    };
    if let Some(marker) = assets.paths.get(&path) {
        *value = json!(marker);
        return Ok(());
    }
    let marker = match &mut assets.cache {
        Some(cache) => cache.fingerprint(&path)?,
        None => asset_fingerprint(&path)?.0,
    };
    assets.paths.insert(path.clone(), marker.clone());
    (assets.progress)(assets.paths.len());
    if let Some(previous) = assets.assets.get(&marker) {
        if !files_equal(previous, &path)? {
            return Err("Asset fingerprint collision detected.".into());
        }
    } else {
        assets.assets.insert(marker.clone(), path);
    }
    *value = json!(marker);
    Ok(())
}

fn is_asset_key(key: &str) -> bool {
    matches!(
        key,
        "sourcePath"
            | "sourceUrl"
            | "assetFile"
            | "thumbnailFile"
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
            | "itemFiles"
    )
}

fn resolve_asset_path(text: &str, key: &str, root: &Path) -> Result<Option<PathBuf>, String> {
    let raw = if text.starts_with("file:") {
        let url = url::Url::parse(text)
            .map_err(|error| format!("Invalid local asset URL in {key}: {error}"))?;
        match url.to_file_path() {
            Ok(path) => path,
            Err(_) if layer_key(key) && url.host_str().is_none() && url.path().starts_with('/') => {
                return Ok(None)
            }
            Err(_) => return Err(format!("Invalid local asset URL in {key}: {text}")),
        }
    } else if text.contains("://") {
        return Err(format!(
            "Unsupported external asset reference in {key}: {text}"
        ));
    } else {
        let path = PathBuf::from(text);
        if path.is_absolute() {
            path
        } else if cfg!(windows)
            && layer_key(key)
            && text.starts_with('/')
            && !text.starts_with("//")
        {
            return Ok(None);
        } else {
            validate_relative_asset_path(&path, key)?;
            if matches!(key, "assetFile" | "thumbnailFile" | "itemFiles") {
                root.join("Media").join(path)
            } else {
                root.join(path)
            }
        }
    };
    reject_symlink_components(&raw)
        .map_err(|error| format!("Asset reference {key} is not safe: {error}"))?;
    if layer_key(key) && matches!(raw.try_exists(), Ok(false)) {
        return Ok(None);
    }
    let canonical = raw.canonicalize().map_err(|error| {
        format!(
            "Asset reference {key} is unavailable ({}): {error}",
            raw.display()
        )
    })?;
    let metadata = fs::metadata(&canonical).map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err(format!(
            "Asset reference {key} is not a file: {}",
            raw.display()
        ));
    }
    Ok(Some(canonical))
}

fn validate_relative_asset_path(path: &Path, key: &str) -> Result<(), String> {
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(format!(
            "Asset reference {key} must stay inside its workspace."
        ));
    }
    Ok(())
}

pub(crate) fn asset_fingerprint(path: &Path) -> Result<(String, u64), String> {
    reject_symlink_components(path)?;
    let before = fs::metadata(path).map_err(|error| error.to_string())?;
    if !before.is_file() {
        return Err(format!(
            "Sync asset is not a regular file: {}",
            path.display()
        ));
    }
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    let hash = digest.finalize();
    let after = file.metadata().map_err(|error| error.to_string())?;
    if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
        return Err("Asset changed while sync was scanning. Preview again.".into());
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("bin")
        .to_ascii_lowercase();
    Ok((
        format!("{SYNC_ASSET_PREFIX}{}-{hash:x}.{extension}", before.len()),
        before.len(),
    ))
}

fn files_equal(left: &Path, right: &Path) -> Result<bool, String> {
    let left_metadata = fs::metadata(left).map_err(|error| error.to_string())?;
    let right_metadata = fs::metadata(right).map_err(|error| error.to_string())?;
    if left_metadata.len() != right_metadata.len() {
        return Ok(false);
    }
    let mut left = File::open(left).map_err(|error| error.to_string())?;
    let mut right = File::open(right).map_err(|error| error.to_string())?;
    let mut left_buffer = [0u8; 65536];
    let mut right_buffer = [0u8; 65536];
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

fn merge(source: &Value, destination: &Value, request: &Request) -> Result<Plan, String> {
    let scopes = &request.scopes;
    let mut merged = destination.clone();
    let mut entries = Vec::new();
    let (mut added, mut updated, mut conflicts, mut unchanged) = (0, 0, 0, 0);
    for scope in scopes {
        for (collection, field) in scope.collection_fields() {
            let source_items = source
                .get(*field)
                .and_then(Value::as_array)
                .ok_or_else(|| format!("Sync {field} collection must be an array."))?;
            let target_items = merged
                .get_mut(*field)
                .and_then(Value::as_array_mut)
                .ok_or_else(|| format!("Sync destination {field} collection must be an array."))?;
            let mut additions = Vec::new();
            for item in source_items {
                let key = crate::workspace::record_key(field, item_id(item, field)?);
                let uuid = source["recordIds"][&key]
                    .as_str()
                    .ok_or("Missing sync UUID.")?;
                Uuid::parse_str(uuid).map_err(|e| e.to_string())?;
                additions.push((key, uuid));
            }
            merge_collection(
                target_items,
                source_items,
                scope.name(),
                collection,
                request,
                &mut entries,
                &mut added,
                &mut updated,
                &mut conflicts,
                &mut unchanged,
            )?;
            for (key, uuid) in additions {
                if merged["recordIds"].get(&key).is_none() {
                    merged["recordIds"][key] = json!(uuid);
                }
            }
        }
    }
    entries.sort_by(|left, right| {
        left["scope"]
            .as_str()
            .cmp(&right["scope"].as_str())
            .then_with(|| {
                left["collection"]
                    .as_str()
                    .cmp(&right["collection"].as_str())
            })
            .then_with(|| left["id"].as_str().cmp(&right["id"].as_str()))
    });
    Ok(Plan {
        merged,
        entries,
        added,
        updated,
        conflicts,
        unchanged,
    })
}

#[allow(clippy::too_many_arguments)]
fn merge_collection(
    destination: &mut Vec<Value>,
    source: &[Value],
    scope: &str,
    collection: &str,
    request: &Request,
    entries: &mut Vec<Value>,
    added: &mut usize,
    updated: &mut usize,
    conflicts: &mut usize,
    unchanged: &mut usize,
) -> Result<(), String> {
    let replace = request.replace;
    let mut positions = HashMap::new();
    for (index, item) in destination.iter().enumerate() {
        let id = item_id(item, collection)?;
        if positions.insert(id.to_string(), index).is_some() {
            return Err(format!(
                "Sync destination {collection} contains duplicate id '{id}'."
            ));
        }
    }
    let mut source_ids = HashSet::new();
    for source_item in source {
        let id = item_id(source_item, collection)?;
        if !source_ids.insert(id.to_string()) {
            return Err(format!(
                "Sync source {collection} contains duplicate id '{id}'."
            ));
        }
        let status = match positions.get(id).copied() {
            None => {
                positions.insert(id.to_string(), destination.len());
                destination.push(source_item.clone());
                *added += 1;
                "added"
            }
            Some(index)
                if collection == "media"
                    && source_item["missing"] == true
                    && destination[index]["missing"] != true =>
            {
                *unchanged += 1;
                "unchanged"
            }
            Some(_)
                if request.implicit_media
                    && collection == "mediaLibraries"
                    && source_item["type"] != "smart" =>
            {
                *unchanged += 1;
                "unchanged"
            }
            Some(index) if destination[index] == *source_item => {
                *unchanged += 1;
                "unchanged"
            }
            Some(index) if collection == "libraries" => {
                let previous = destination[index].clone();
                let mut unioned = previous.clone();
                merge_item_ids(&mut unioned, source_item)?;
                if record_without_item_ids(&unioned) == record_without_item_ids(source_item) {
                    if unioned == previous {
                        *unchanged += 1;
                        "unchanged"
                    } else {
                        destination[index] = unioned;
                        *updated += 1;
                        "updated"
                    }
                } else if replace {
                    let mut replacement = source_item.clone();
                    merge_item_ids(&mut replacement, &previous)?;
                    destination[index] = replacement;
                    *updated += 1;
                    "updated"
                } else {
                    if unioned != previous {
                        // Keep library membership additive even when its descriptive
                        // metadata conflicts and is deliberately retained locally.
                        destination[index] = unioned;
                        *updated += 1;
                    }
                    *conflicts += 1;
                    "conflict"
                }
            }
            Some(index) if replace => {
                destination[index] = source_item.clone();
                *updated += 1;
                "updated"
            }
            Some(_) => {
                *conflicts += 1;
                "conflict"
            }
        };
        entries.push(json!({
            "scope": scope,
            "collection": collection,
            "id": id,
            "title": source_item.get("title").and_then(Value::as_str)
                .filter(|title| !title.trim().is_empty()).unwrap_or(id),
            "status": status
        }));
    }
    Ok(())
}

fn item_id<'a>(value: &'a Value, collection: &str) -> Result<&'a str, String> {
    (if collection == "propFolders" {
        Some(value)
    } else {
        value.get("id")
    })
    .and_then(Value::as_str)
    .filter(|id| !id.trim().is_empty())
    .ok_or_else(|| format!("Sync {collection} record requires a stable id."))
}

fn merge_item_ids(target: &mut Value, source: &Value) -> Result<(), String> {
    let additions = source
        .get("itemIds")
        .and_then(Value::as_array)
        .ok_or("Presentation library itemIds must be an array.")?;
    let object = target
        .as_object_mut()
        .ok_or("Presentation library record must be an object.")?;
    let current = object
        .entry("itemIds")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("Presentation library itemIds must be an array.")?;
    let mut seen = current
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect::<HashSet<_>>();
    for item_id in additions {
        let id = item_id
            .as_str()
            .ok_or("Presentation library item id must be a string.")?;
        if seen.insert(id.to_string()) {
            current.push(json!(id));
        }
    }
    Ok(())
}

fn record_without_item_ids(value: &Value) -> Value {
    let mut value = value.clone();
    if let Some(object) = value.as_object_mut() {
        object.remove("itemIds");
    }
    value
}

fn validate_content_ids(content: &Value, scopes: &[Scope]) -> Result<(), String> {
    for scope in scopes {
        for (_, field) in scope.collection_fields() {
            let values = content
                .get(*field)
                .and_then(Value::as_array)
                .ok_or_else(|| format!("Sync {field} collection must be an array."))?;
            let mut ids = HashSet::new();
            for value in values {
                let id = item_id(value, field)?;
                if !ids.insert(id) {
                    return Err(format!("Sync {field} collection has duplicate id '{id}'."));
                }
            }
        }
    }
    Ok(())
}

fn copy_scopes(target: &mut Value, source: &Value, scopes: &[Scope]) -> Result<(), String> {
    let target = target
        .as_object_mut()
        .ok_or("Sync content must be an object.")?;
    for scope in scopes {
        for field in scope.fields() {
            let value = source
                .get(*field)
                .and_then(Value::as_array)
                .ok_or_else(|| format!("Sync {field} collection must be an array."))?;
            target.insert((*field).to_string(), Value::Array(value.clone()));
        }
    }
    Ok(())
}

fn validate_dependencies(
    merged: &Value,
    workspace: &Value,
    scopes: &[Scope],
    direction: &str,
) -> Result<SyncFindings, String> {
    // Upload merges into the complete repository. A download still needs local-only fields.
    let mut local;
    let full = if direction == "upload" {
        merged
    } else {
        local = workspace.clone();
        copy_scopes(&mut local, merged, scopes)?;
        &local
    };
    let library_ids = ids(full, "library")?;
    let mut media_ids = ids(full, "media")?;
    media_ids.extend(
        full["media"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["sourceId"].as_str().map(str::to_owned)),
    );
    for library in full["mediaLibraries"]
        .as_array()
        .ok_or("Missing media libraries.")?
        .iter()
        .filter(|v| v["type"] == "smart")
    {
        media_ids.extend(
            crate::workspace::smart_file_ids(
                library.as_object().ok_or("Invalid smart playlist.")?,
            )?
            .into_values(),
        );
    }
    let media_library_ids = ids(full, "mediaLibraries")?;
    let mut unresolved = SyncFindings::default();
    for field in scopes.iter().flat_map(|scope| scope.fields()) {
        for value in merged[*field]
            .as_array()
            .ok_or("Missing sync collection.")?
        {
            let mut deps = Dependencies::default();
            collect_dependencies(value, field, &mut deps)?;
            let title = value["title"]
                .as_str()
                .or_else(|| value["name"].as_str())
                .filter(|s| !s.trim().is_empty());
            for id in deps.media.difference(&media_ids) {
                unresolved.ids.insert(id.clone());
                if let Some(title) = title {
                    unresolved.titles.insert(title.to_owned());
                }
            }
            if !deps.presentations.is_subset(&library_ids) {
                unresolved.note("library", title);
            }
            if !deps.media_libraries.is_subset(&media_library_ids) {
                unresolved.note("mediaLibraries", title);
            }
            for (collection, id) in deps.workspace_targets {
                let exists =
                    full.get(&collection)
                        .and_then(Value::as_array)
                        .is_some_and(|values| {
                            values
                                .iter()
                                .any(|row| row["id"] == id || row["sourceId"] == id)
                        });
                if !exists {
                    unresolved.note(&collection, title);
                }
            }
            for (theme, layout) in deps.themes {
                let found = full["themes"]
                    .as_array()
                    .and_then(|items| items.iter().find(|row| row["id"] == theme))
                    .and_then(|row| row["slides"].as_array())
                    .is_some_and(|slides| slides.iter().any(|row| row["id"] == layout));
                if !found {
                    unresolved.note("themes", title);
                }
            }
        }
    }
    let document = full.as_object().ok_or("Invalid sync document.")?;
    unresolved.blockers =
        crate::workspace::sync_validation_errors(document, direction == "download");
    Ok(unresolved)
}

#[derive(Default)]
struct SyncFindings {
    ids: HashSet<String>,
    titles: BTreeSet<String>,
    links: BTreeMap<String, BTreeSet<String>>,
    blockers: Vec<String>,
}

impl SyncFindings {
    fn note(&mut self, kind: &str, title: Option<&str>) {
        let titles = self.links.entry(kind.to_owned()).or_default();
        if let Some(title) = title {
            titles.insert(title.to_owned());
        }
    }
}

#[derive(Default)]
struct Dependencies {
    presentations: HashSet<String>,
    media: HashSet<String>,
    media_libraries: HashSet<String>,
    workspace_targets: HashSet<(String, String)>,
    themes: HashSet<(String, String)>,
}

/// A layer with its own source travels as an asset, so its media id need not be in the media bin.
pub(crate) fn has_own_media_source(object: &serde_json::Map<String, Value>, key: &str) -> bool {
    let keys: &[&str] = match key {
        "mediaId" => &["mediaSourcePath", "mediaUrl", "mediaPath"],
        "mediaFillId" => &["mediaFillSourcePath", "mediaFillUrl"],
        _ => return false,
    };
    keys.iter().any(|key| {
        object
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|path| !path.is_empty())
    })
}

fn collect_dependencies(
    value: &Value,
    collection: &str,
    dependencies: &mut Dependencies,
) -> Result<(), String> {
    match value {
        Value::Object(object) => {
            if collection == "media" {
                if let Some(id) = object
                    .get("libraryId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                {
                    dependencies.media_libraries.insert(id.to_string());
                }
            }
            for key in MEDIA_KEYS {
                if has_own_media_source(object, key) {
                    continue;
                }
                if let Some(id) = object
                    .get(key)
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                {
                    dependencies.media.insert(id.to_string());
                }
            }
            if object.get("type").and_then(Value::as_str) == Some("presentation") {
                if let Some(id) = object
                    .get("itemId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                {
                    dependencies.presentations.insert(id.to_string());
                }
            }
            for (reference_key, collection) in [
                ("macroId", "macros"),
                ("timerId", "countdownTimers"),
                ("clearGroupId", "clearGroups"),
                ("communicationDeviceId", "communicationDevices"),
                ("messageId", "messages"),
                ("planId", "plans"),
                ("propId", "props"),
                ("maskId", "masks"),
                ("linkedPresentationId", "library"),
                ("linkedItemId", "library"),
                ("mediaEffectPresetId", "mediaEffectPresets"),
            ] {
                if let Some(id) = object
                    .get(reference_key)
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                {
                    if collection == "library" {
                        dependencies.presentations.insert(id.to_string());
                    } else {
                        dependencies
                            .workspace_targets
                            .insert((collection.to_string(), id.to_string()));
                    }
                }
            }
            if let Some(target) = object
                .get("targetId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
            {
                let collection = match object.get("type").and_then(Value::as_str) {
                    Some("media") => Some("media"),
                    Some("macro") => Some("macros"),
                    Some("message") => Some("messages"),
                    Some("presentation") => Some("library"),
                    Some("playlist") => Some("playlist"),
                    Some("prop") => Some("props"),
                    Some("stage") => Some("stageLayouts"),
                    Some("audience-look") => Some("audienceLooks"),
                    Some("video-input") => Some("videoInputs"),
                    Some("audio-input") => Some("audioInputs"),
                    Some("mask") => Some("masks"),
                    Some("timer") => Some("countdownTimers"),
                    Some("clear-group") => Some("clearGroups"),
                    Some("communication") => Some("communicationDevices"),
                    _ => None,
                };
                match collection {
                    Some("media") => {
                        dependencies.media.insert(target.to_string());
                    }
                    Some("library") => {
                        dependencies.presentations.insert(target.to_string());
                    }
                    Some(collection) => {
                        dependencies
                            .workspace_targets
                            .insert((collection.to_string(), target.to_string()));
                    }
                    None => {
                        dependencies
                            .workspace_targets
                            .insert(("other".into(), target.to_owned()));
                    }
                }
            }
            if let Some(ids) = object.get("itemIds").and_then(Value::as_array) {
                let target = match collection {
                    "libraries" => Some(&mut dependencies.presentations),
                    "mediaLibraries" => Some(&mut dependencies.media),
                    _ => None,
                };
                if let Some(target) = target {
                    for id in ids {
                        target.insert(
                            id.as_str()
                                .filter(|id| !id.is_empty())
                                .ok_or("Library item id must be a nonempty string.")?
                                .to_string(),
                        );
                    }
                }
            }
            if let Some(assignment) = object
                .get("presentationThemeId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .filter(|_| {
                    !object
                        .get("presentationThemeSnapshot")
                        .is_some_and(Value::is_object)
                })
            {
                let (theme, layout) = assignment
                    .split_once("::")
                    .ok_or("Presentation theme assignment must include a theme and layout id.")?;
                if theme.is_empty() || layout.is_empty() {
                    return Err(
                        "Presentation theme assignment must include a theme and layout id.".into(),
                    );
                }
                dependencies
                    .themes
                    .insert((theme.to_string(), layout.to_string()));
            }
            for child in object.values() {
                collect_dependencies(child, collection, dependencies)?;
            }
        }
        Value::Array(values) => {
            for child in values {
                collect_dependencies(child, collection, dependencies)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn ids(content: &Value, field: &str) -> Result<HashSet<String>, String> {
    content
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("Workspace {field} must be an array."))?
        .iter()
        .map(|item| item_id(item, field).map(str::to_string))
        .collect()
}

fn plan_value(
    request: &Request,
    plan: &Plan,
    token: &str,
    source: &Value,
    destination: &Value,
    unresolved: &SyncFindings,
) -> Value {
    let mut asset_markers = HashSet::new();
    let mut missing = HashSet::new();
    for field in request.scopes.iter().flat_map(|scope| scope.fields()) {
        collect_prefixed(&source[*field], &mut missing, MISSING_PREFIX);
    }
    let mut missing_files = missing
        .iter()
        .filter_map(|marker| {
            marker
                .strip_prefix(MISSING_PREFIX)?
                .split_once('-')
                .map(|(_, name)| name)
        })
        .collect::<BTreeSet<_>>();
    if request.scopes.contains(&Scope::Media) {
        missing_files.extend(
            source["media"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["missing"] == true)
                .filter_map(|row| row["title"].as_str()),
        );
    }
    collect_markers(source, &mut asset_markers);
    collect_markers(destination, &mut asset_markers);
    json!({
        "direction": request.direction,
        "scopes": request.scope_names,
        "replace": request.replace,
        "token": token,
        "added": plan.added,
        "updated": plan.updated,
        "conflicts": plan.conflicts,
        "unchanged": plan.unchanged,
        "assetCount": asset_markers.len(),
        "linkedMediaIncluded": request.implicit_media && request.scopes.contains(&Scope::Media),
        "missingFiles": missing_files,
        "unresolvedTitles": unresolved.titles,
        "missingLinks": unresolved.links,
        "blockers": unresolved.blockers,
        "linkedScopes": request.scopes.iter().filter(|s| !request.requested.contains(s) && **s != Scope::Media).map(|s|s.name()).collect::<Vec<_>>(),
        "unresolvedMediaCount": unresolved.ids.len(),
        "missingMedia": missing.len() + source["media"].as_array().into_iter().flatten().filter(|row| row["missing"] == true && request.scopes.contains(&Scope::Media)).count(),
        "entries": plan.entries
    })
}

fn plan_token(
    request: &Request,
    source: &Value,
    repository: &Repository,
    destination: &Value,
    workspace: &Value,
) -> Result<String, String> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    request.workspace_path.to_string_lossy().hash(&mut hasher);
    request
        .repository_source
        .to_string_lossy()
        .hash(&mut hasher);
    request.direction.hash(&mut hasher);
    request.requested.hash(&mut hasher);
    request.scope_names.hash(&mut hasher);
    request.replace.hash(&mut hasher);
    source.hash(&mut hasher);
    repository.content.hash(&mut hasher);
    repository.generation.hash(&mut hasher);
    repository.scopes.hash(&mut hasher);
    destination.hash(&mut hasher);
    let mut dependency_ids = BTreeMap::new();
    for field in [
        "libraries",
        "library",
        "playlist",
        "mediaLibraries",
        "media",
        "themes",
        "props",
        "propFolders",
        "macros",
        "macroCollections",
        "messages",
        "countdownTimers",
        "clearGroups",
        "stageLayouts",
        "masks",
        "audienceLooks",
        "mediaEffectPresets",
        "transitionPresets",
    ] {
        let values = workspace
            .get(field)
            .and_then(Value::as_array)
            .ok_or_else(|| format!("Workspace {field} collection must be an array."))?;
        let ids = values
            .iter()
            .map(|value| item_id(value, field).map(str::to_string))
            .collect::<Result<BTreeSet<_>, _>>()?;
        dependency_ids.insert(field, ids.into_iter().collect::<Vec<_>>());
    }
    dependency_ids.hash(&mut hasher);
    Ok(format!("sync-{:016x}", hasher.finish()))
}

fn collect_markers(value: &Value, output: &mut HashSet<String>) {
    collect_prefixed(value, output, SYNC_ASSET_PREFIX);
}

fn collect_prefixed(value: &Value, output: &mut HashSet<String>, prefix: &str) {
    match value {
        Value::String(text) if text.starts_with(prefix) => {
            output.insert(text.clone());
        }
        Value::Object(object) => {
            for value in object.values() {
                collect_prefixed(value, output, prefix);
            }
        }
        Value::Array(values) => {
            for value in values {
                collect_prefixed(value, output, prefix);
            }
        }
        _ => {}
    }
}

pub(crate) fn verify_asset(path: &Path, expected: &str) -> Result<(), String> {
    let (actual, _) = asset_fingerprint(path)?;
    if actual != expected {
        return Err(format!(
            "Synchronization asset changed while copying: {}. Preview again.",
            path.display()
        ));
    }
    Ok(())
}

fn load_repository(root: &Path) -> Result<Repository, String> {
    let manifest_path = root.join(MANIFEST_NAME);
    let manifest_metadata = match fs::symlink_metadata(&manifest_path) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.to_string()),
    };
    let Some(metadata) = manifest_metadata else {
        if fs::read_dir(root)
            .map_err(|error| error.to_string())?
            .filter_map(Result::ok)
            .any(|entry| entry.file_name() != ".presenter-orbit-sync.lock")
        {
            return Err(
                "Sync repository is not empty and has no Presenter Orbit sync manifest.".into(),
            );
        }
        return Ok(Repository {
            generation: None,
            content: content_object(),
            assets: HashMap::new(),
            scopes: BTreeSet::new(),
        });
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("Sync repository manifest must be a regular file.".into());
    }
    let manifest: Value = serde_json::from_slice(&read_repository_manifest(&manifest_path)?)
        .map_err(|error| format!("Sync repository manifest is invalid: {error}"))?;
    if manifest.get("schema").and_then(Value::as_str) != Some(MANIFEST_SCHEMA) {
        return Err("Sync repository manifest schema is unsupported.".into());
    }
    if manifest.get("version").and_then(Value::as_u64) != Some(2) {
        return Err("Sync repository manifest version is unsupported.".into());
    }
    let generation = manifest
        .get("generation")
        .and_then(Value::as_str)
        .filter(|value| Uuid::parse_str(value).is_ok())
        .ok_or("Sync repository generation id is invalid.")?
        .to_string();
    let scope_names = manifest
        .get("scopes")
        .and_then(Value::as_array)
        .ok_or("Sync repository scopes are invalid.")?
        .iter()
        .map(|value| {
            let name = value
                .as_str()
                .ok_or("Sync repository scope must be a string.")?;
            Scope::parse(name)?;
            Ok::<String, String>(name.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let scopes = scope_names.iter().cloned().collect::<BTreeSet<_>>();
    if scopes.is_empty() || scopes.len() != scope_names.len() {
        return Err("Sync repository scopes must be nonempty and unique.".into());
    }
    let generation_root = root.join("generations").join(&generation);
    reject_symlink_components(&generation_root)?;
    let canonical_generation = generation_root
        .canonicalize()
        .map_err(|error| format!("Sync repository generation is unavailable: {error}"))?;
    if !canonical_generation.starts_with(root) {
        return Err("Sync repository generation escapes the repository folder.".into());
    }
    let snapshot_path = generation_root.join("snapshot.json");
    let snapshot_metadata =
        fs::symlink_metadata(&snapshot_path).map_err(|error| error.to_string())?;
    if snapshot_metadata.file_type().is_symlink() || !snapshot_metadata.is_file() {
        return Err("Sync repository snapshot must be a regular file.".into());
    }
    let file = File::open(&snapshot_path).map_err(|error| error.to_string())?;
    check_snapshot_size(file.metadata().map_err(|error| error.to_string())?.len())?;
    let mut reader = BufReader::new(file.take(MAX_SNAPSHOT_BYTES + 1));
    let snapshot: SnapshotDocument<Value> = serde_json::from_reader(&mut reader)
        .map_err(|error| format!("Sync repository snapshot is invalid: {error}"))?;
    check_snapshot_size(MAX_SNAPSHOT_BYTES + 1 - reader.get_ref().limit())?;
    if snapshot.schema != SNAPSHOT_SCHEMA {
        return Err("Sync repository snapshot schema is unsupported.".into());
    }
    if snapshot.version != 2 {
        return Err("Sync repository snapshot version is unsupported.".into());
    }
    let content = snapshot.content;
    if !content.is_object() {
        return Err("Sync repository content is invalid.".into());
    }
    for field in [
        "libraries",
        "library",
        "playlist",
        "mediaLibraries",
        "media",
        "themes",
        "props",
        "propFolders",
        "macros",
        "macroCollections",
        "messages",
        "countdownTimers",
        "clearGroups",
        "stageLayouts",
        "masks",
        "audienceLooks",
        "mediaEffectPresets",
        "transitionPresets",
    ] {
        if !content.get(field).is_some_and(Value::is_array) {
            return Err(format!("Sync repository {field} collection is invalid."));
        }
    }
    for scope in ALL_SCOPES {
        if !scopes.contains(scope.name())
            && scope
                .fields()
                .iter()
                .any(|field| !content[*field].as_array().is_some_and(Vec::is_empty))
        {
            return Err(format!(
                "Sync repository contains '{}' data without marking that scope available.",
                scope.name()
            ));
        }
    }
    for library in content["mediaLibraries"]
        .as_array()
        .ok_or("Missing media libraries.")?
        .iter()
        .filter(|v| v["type"] == "smart")
    {
        if library.get("smartFolderHint").is_some_and(|hint| {
            !hint
                .as_str()
                .is_some_and(|path| !path.is_empty() && !path.contains('\0'))
        }) {
            return Err("Invalid smart playlist folder hint.".into());
        }
        if library.get("sourcePath").is_some() || library.get("knownSources").is_some() {
            return Err("Shared smart playlists cannot set a local folder.".into());
        }
        crate::workspace::smart_file_ids(library.as_object().ok_or("Invalid smart playlist.")?)?;
    }
    validate_portable_references(&content, None)?;
    validate_content_ids(&content, &ALL_SCOPES)?;
    let records = content["recordIds"]
        .as_object()
        .ok_or("Missing sync identities.")?;
    let mut uuids = HashSet::new();
    for field in ALL_SCOPES.iter().flat_map(|scope| scope.fields()) {
        for item in content[*field].as_array().ok_or("Invalid collection.")? {
            let key = crate::workspace::record_key(field, item_id(item, field)?);
            let uuid = Uuid::parse_str(
                records
                    .get(&key)
                    .and_then(Value::as_str)
                    .ok_or("Missing sync UUID.")?,
            )
            .map_err(|e| e.to_string())?;
            if !uuids.insert(uuid) {
                return Err("Duplicate sync UUID.".into());
            }
        }
    }
    if uuids.len() != records.len() {
        return Err("Unexpected sync UUID.".into());
    }
    let mut markers = HashSet::new();
    collect_markers(&content, &mut markers);
    let mut assets = HashMap::new();
    let assets_root = generation_root.join("assets");
    for marker in markers {
        let file_name = marker_file_name(&marker)?;
        let path = assets_root.join(file_name);
        reject_symlink_components(&path)?;
        verify_asset(&path, &marker)?;
        assets.insert(marker, path);
    }
    Ok(Repository {
        generation: Some(generation),
        content,
        assets,
        scopes,
    })
}

fn read_repository_manifest(path: &Path) -> Result<Vec<u8>, String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("Sync repository documents must be regular files.".into());
    }
    if metadata.len() > MAX_MANIFEST_BYTES {
        return Err("Sync manifest exceeds the 32 MiB limit.".into());
    }
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("Sync manifest exceeds the 32 MiB limit.".into());
    }
    Ok(bytes)
}

fn validate_portable_references(value: &Value, key: Option<&str>) -> Result<(), String> {
    if matches!(key, Some("pagePaths" | "itemFiles")) {
        let values = value
            .as_array()
            .ok_or_else(|| format!("Repository {key:?} must be an array."))?;
        for item in values {
            validate_portable_references(item, Some("sourcePath"))?;
        }
        return Ok(());
    }
    if let Some(key) = key.filter(|key| is_asset_key(key)) {
        let Some(text) = value.as_str() else {
            return if value.is_null() {
                Ok(())
            } else {
                Err(format!(
                    "Repository asset reference {key} must be a string."
                ))
            };
        };
        if layer_key(key)
            && text
                .strip_prefix(MISSING_PREFIX)
                .is_some_and(valid_missing_name)
        {
            return Ok(());
        }
        if text.is_empty() || text.starts_with("data:") || text.starts_with(SYNC_ASSET_PREFIX) {
            return Ok(());
        }
        return Err(format!(
            "Sync repository contains a nonportable asset reference in {key}. Preview and upload it again from the source workspace."
        ));
    }
    match value {
        Value::Object(object) => {
            let is_import_source = object.contains_key("slides")
                && object
                    .get("sourceType")
                    .and_then(Value::as_str)
                    .is_some_and(|kind| matches!(kind, "propresenter" | "presenter-orbit"));
            for (child_key, child) in object {
                if child_key == "sourcePath" && is_import_source {
                    continue;
                }
                validate_portable_references(child, Some(child_key))?;
            }
        }
        Value::Array(values) => {
            for child in values {
                validate_portable_references(child, None)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn require_repository_scopes(repository: &Repository, scopes: &[Scope]) -> Result<(), String> {
    for scope in scopes {
        if !repository.scopes.contains(scope.name()) {
            return Err(format!(
                "Sync repository has no '{}' data. Upload that scope first.",
                scope.name()
            ));
        }
    }
    Ok(())
}

fn ensure_repository_unlocked(root: &Path) -> Result<(), String> {
    match fs::symlink_metadata(root.join(".presenter-orbit-sync.lock")) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err("Sync repository lock cannot be a symbolic link.".into())
        }
        Ok(_) => Err("Sync repository is locked by another or interrupted operation. Remove the lock only after confirming no sync operation is active.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

struct RepositoryLock {
    path: PathBuf,
    nonce: String,
}

impl Drop for RepositoryLock {
    fn drop(&mut self) {
        if fs::read_to_string(&self.path).ok().as_deref() == Some(self.nonce.as_str()) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn acquire_repository_lock(root: &Path) -> Result<RepositoryLock, String> {
    let path = root.join(".presenter-orbit-sync.lock");
    let nonce = Uuid::new_v4().to_string();
    let mut file = match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err("Sync repository is locked by another or interrupted operation. Remove the lock only after confirming no sync operation is active.".into());
        }
        Err(error) => return Err(format!("Could not lock sync repository: {error}")),
    };
    if let Err(error) = file
        .write_all(nonce.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        if fs::read_to_string(&path).ok().as_deref() == Some(nonce.as_str()) {
            let _ = fs::remove_file(&path);
        }
        return Err(format!(
            "Could not initialize sync repository lock: {error}"
        ));
    }
    Ok(RepositoryLock { path, nonce })
}

fn combine_assets(
    left: &HashMap<String, PathBuf>,
    right: &HashMap<String, PathBuf>,
) -> Result<HashMap<String, PathBuf>, String> {
    let mut assets = left.clone();
    for (marker, path) in right {
        if let Some(previous) = assets.get(marker) {
            if !files_equal(previous, path)? {
                return Err("Synchronization asset fingerprint collision detected.".into());
            }
        } else {
            assets.insert(marker.clone(), path.clone());
        }
    }
    Ok(assets)
}

fn write_snapshot(staging: &Path, content: &Value) -> Result<(), String> {
    let snapshot = SnapshotDocument {
        schema: SNAPSHOT_SCHEMA.to_owned(),
        version: 2,
        content,
    };
    let file = File::create(staging.join("snapshot.json")).map_err(|error| error.to_string())?;
    let mut writer = BufWriter::new(file);
    serde_json::to_writer(&mut writer, &snapshot).map_err(|error| error.to_string())?;
    let file = writer.into_inner().map_err(|error| error.to_string())?;
    check_snapshot_size(file.metadata().map_err(|error| error.to_string())?.len())?;
    file.sync_all().map_err(|error| error.to_string())?;
    drop(file);
    Ok(())
}

pub(super) struct PackageSource {
    pub report: Value,
    pub generation: String,
    pub assets: HashMap<String, PathBuf>,
}

// A private export starts empty. Freeze its workspace and identities in one read
// transaction and stream the referenced files directly into the final archive.
pub(super) fn package_source(
    db: &Path,
    root: &Path,
    scopes: &[String],
    progress: &mut dyn FnMut(usize),
) -> Result<PackageSource, String> {
    let mut request = request(db, root, "upload", scopes, false)?;
    let (mut workspace, ids) = crate::workspace::export_snapshot(&request.workspace_path)?;
    request.scopes = prepare_upload(&mut workspace, &request, &ids)?;
    request.scope_names = request.scopes.iter().map(|s| s.name().to_owned()).collect();
    let snapshot = capture_workspace(
        &request.workspace_root,
        workspace,
        &request.scopes,
        &ids,
        progress,
    )?;
    let findings =
        validate_dependencies(&snapshot.content, &Value::Null, &request.scopes, "upload")?;
    if !findings.blockers.is_empty() {
        return Err(findings.blockers.join("\n"));
    }
    let empty = content_object();
    let added = request
        .scopes
        .iter()
        .flat_map(|scope| scope.fields())
        .filter_map(|field| snapshot.content[*field].as_array())
        .map(Vec::len)
        .sum();
    let plan = Plan {
        merged: snapshot.content,
        added,
        entries: Vec::new(),
        updated: 0,
        conflicts: 0,
        unchanged: 0,
    };
    let report = plan_value(&request, &plan, "", &plan.merged, &empty, &findings);
    let generation = Uuid::new_v4().to_string();
    let folder = root.join("generations").join(&generation);
    fs::create_dir_all(folder.join("assets")).map_err(|error| error.to_string())?;
    write_snapshot(&folder, &plan.merged)?;
    replace_repository_manifest(
        root,
        &json!({"schema":MANIFEST_SCHEMA,"version":2,"generation":generation,"scopes":request.scope_names}),
    )?;
    Ok(PackageSource {
        report,
        generation,
        assets: snapshot.assets,
    })
}

fn write_repository(
    root: &Path,
    content: &Value,
    assets: &HashMap<String, PathBuf>,
    scopes: &BTreeSet<String>,
    previous: &Repository,
    request: &Request,
    source: &Snapshot,
) -> Result<(), String> {
    let generation = Uuid::new_v4().to_string();
    let staging = root.join(format!(".presenter-orbit-stage-{generation}"));
    let generation_path = root.join("generations").join(&generation);
    let generations_root = root.join("generations");
    let generations_preexisted = generations_root.exists();
    let result = (|| {
        if let Ok(metadata) = fs::symlink_metadata(&generations_root) {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err("Sync repository generations path must be a regular folder.".into());
            }
        }
        fs::create_dir_all(&generations_root).map_err(|error| error.to_string())?;
        fs::create_dir(&staging).map_err(|error| error.to_string())?;
        write_snapshot(&staging, content)?;
        let assets_root = staging.join("assets");
        fs::create_dir(&assets_root).map_err(|error| error.to_string())?;
        let mut markers = HashSet::new();
        collect_markers(content, &mut markers);
        for marker in markers {
            let source_path = assets
                .get(&marker)
                .ok_or_else(|| format!("Sync asset is missing for {marker}."))?;
            reject_symlink_components(source_path)?;
            verify_asset(source_path, &marker)?;
            let target = assets_root.join(marker_file_name(&marker)?);
            fs::copy(source_path, &target).map_err(|error| error.to_string())?;
            verify_asset(source_path, &marker)?;
            verify_asset(&target, &marker)?;
            fs::OpenOptions::new()
                .write(true)
                .open(&target)
                .and_then(|file| file.sync_all())
                .map_err(|error| error.to_string())?;
        }
        let (mut check, ids) = crate::workspace::export_snapshot(&request.workspace_path)?;
        let checked_scopes = prepare_upload(&mut check, request, &ids)?;
        let rescanned = capture_workspace(
            &request.workspace_root,
            check,
            &checked_scopes,
            &ids,
            &mut |_| {},
        )?;
        if rescanned.content != source.content {
            return Err("Workspace changed while sync assets were copied. Preview again.".into());
        }
        if previous.generation.is_some() {
            let repository_now = load_repository(root)?;
            if repository_now.generation != previous.generation
                || repository_now.scopes != previous.scopes
                || repository_now.content != previous.content
            {
                return Err(
                    "Sync repository changed while assets were copied. Preview again.".into(),
                );
            }
        } else if root.join(MANIFEST_NAME).exists() {
            return Err("Sync repository changed while assets were copied. Preview again.".into());
        }

        fs::rename(&staging, &generation_path).map_err(|error| error.to_string())?;
        let manifest = json!({
            "schema": MANIFEST_SCHEMA,
            "version": 2,
            "generation": generation,
            "scopes": scopes.iter().collect::<Vec<_>>(),
        });
        replace_repository_manifest(root, &manifest)?;
        Ok(())
    })();
    if result.is_err() {
        if staging.exists() {
            let _ = fs::remove_dir_all(&staging);
        }
        let published_generation = fs::read(root.join(MANIFEST_NAME))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|manifest| {
                manifest
                    .get("generation")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        if published_generation.as_deref() != Some(generation.as_str()) && generation_path.exists()
        {
            let _ = fs::remove_dir_all(&generation_path);
        }
        if !generations_preexisted {
            let _ = fs::remove_dir(&generations_root);
        }
    }
    result
}

fn replace_repository_manifest(root: &Path, manifest: &Value) -> Result<(), String> {
    let id = Uuid::new_v4().to_string();
    let temporary = root.join(format!("{MANIFEST_NAME}.{id}.tmp"));
    let target = root.join(MANIFEST_NAME);
    let bytes = serde_json::to_vec_pretty(manifest).map_err(|error| error.to_string())?;
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        drop(file);
        replace_file_atomically(&temporary, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(not(windows))]
pub(crate) fn replace_file_atomically(source: &Path, destination: &Path) -> Result<(), String> {
    fs::rename(source, destination)
        .map_err(|error| format!("Could not atomically replace file: {error}"))
}

#[cfg(windows)]
pub(crate) fn replace_file_atomically(source: &Path, destination: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "Kernel32")]
    extern "system" {
        fn MoveFileExW(source: *const u16, destination: *const u16, flags: u32) -> i32;
    }

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    let source = source
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let destination = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let result = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(format!(
            "Could not atomically replace file: {}",
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

pub(crate) fn marker_file_name(marker: &str) -> Result<&str, String> {
    let name = marker
        .strip_prefix(SYNC_ASSET_PREFIX)
        .ok_or("Sync asset marker is invalid.")?;
    if name.is_empty()
        || name
            .chars()
            .any(|character| matches!(character, '/' | '\\' | ':'))
        || Path::new(name).components().count() != 1
        || !matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
    {
        return Err("Sync asset marker contains an invalid file name.".into());
    }
    Ok(name)
}

fn prepare_download(
    content: &mut Value,
    workspace_root: &Path,
    assets: &HashMap<String, PathBuf>,
    local_assets: &HashMap<String, PathBuf>,
) -> Result<Vec<crate::workspace::SyncWorkspaceAsset>, String> {
    let mut staged = BTreeMap::<PathBuf, crate::workspace::SyncWorkspaceAsset>::new();
    remap_download_assets(
        content,
        None,
        false,
        workspace_root,
        assets,
        local_assets,
        &mut staged,
    )?;
    Ok(staged.into_values().collect())
}

fn remap_download_assets(
    value: &mut Value,
    key: Option<&str>,
    in_chart: bool,
    workspace_root: &Path,
    assets: &HashMap<String, PathBuf>,
    local_assets: &HashMap<String, PathBuf>,
    staged: &mut BTreeMap<PathBuf, crate::workspace::SyncWorkspaceAsset>,
) -> Result<(), String> {
    if matches!(key, Some("pagePaths" | "itemFiles")) {
        let values = value
            .as_array_mut()
            .ok_or_else(|| format!("{key:?} must be an array."))?;
        for item in values {
            remap_download_asset(
                item,
                key.unwrap(),
                in_chart,
                workspace_root,
                assets,
                local_assets,
                staged,
            )?;
        }
        return Ok(());
    }
    if let Some(key) = key.filter(|key| is_asset_key(key)) {
        remap_download_asset(
            value,
            key,
            in_chart,
            workspace_root,
            assets,
            local_assets,
            staged,
        )?;
        return Ok(());
    }
    match value {
        Value::Object(object) => {
            let chart = in_chart || key == Some("chordChart");
            for (child_key, child) in object.iter_mut() {
                remap_download_assets(
                    child,
                    Some(child_key),
                    chart,
                    workspace_root,
                    assets,
                    local_assets,
                    staged,
                )?;
            }
        }
        Value::Array(values) => {
            for child in values {
                remap_download_assets(
                    child,
                    None,
                    in_chart,
                    workspace_root,
                    assets,
                    local_assets,
                    staged,
                )?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn remap_download_asset(
    value: &mut Value,
    key: &str,
    in_chart: bool,
    workspace_root: &Path,
    assets: &HashMap<String, PathBuf>,
    local_assets: &HashMap<String, PathBuf>,
    staged: &mut BTreeMap<PathBuf, crate::workspace::SyncWorkspaceAsset>,
) -> Result<(), String> {
    let Some(marker) = value.as_str() else {
        return if value.is_null() {
            Ok(())
        } else {
            Err(format!("Asset reference {key} must be a path string."))
        };
    };
    if let Some(name) = marker.strip_prefix(MISSING_PREFIX) {
        if !layer_key(key) || !valid_missing_name(name) {
            return Err("Invalid missing media reference.".into());
        }
        if matches!(key, "thumbnailFile" | "itemFiles") {
            *value = json!(format!("Missing/{name}"));
            return Ok(());
        }
        let path = workspace_root.join("Media/Missing").join(name);
        *value = if key.ends_with("Url") {
            json!(url::Url::from_file_path(path)
                .map_err(|_| "Invalid missing media URL.")?
                .as_str())
        } else {
            json!(path)
        };
        return Ok(());
    }
    if !marker.starts_with(SYNC_ASSET_PREFIX) {
        return Ok(());
    }
    if let Some(path) = local_assets.get(marker).filter(|path| {
        (!in_chart || path.starts_with(workspace_root.join("Media/Charts")))
            && (!matches!(key, "assetFile" | "thumbnailFile" | "itemFiles")
                || path.starts_with(workspace_root.join("Media")))
    }) {
        let media_root = workspace_root.join("Media");
        let output = if matches!(key, "assetFile" | "thumbnailFile" | "itemFiles") {
            path.strip_prefix(&media_root)
                .map_err(|_| {
                    format!(
                        "Workspace asset {marker} is outside Media and cannot be stored in {key}."
                    )
                })?
                .to_string_lossy()
                .replace('\\', "/")
        } else if key.ends_with("Url") || key == "sourceUrl" {
            url::Url::from_file_path(path)
                .map_err(|_| format!("Could not create local URL for workspace asset {marker}."))?
                .to_string()
        } else {
            path.to_string_lossy().into_owned()
        };
        *value = json!(output);
        return Ok(());
    }
    let source_path = assets
        .get(marker)
        .ok_or_else(|| format!("Sync repository asset is missing: {marker}."))?;
    verify_asset(source_path, marker)?;
    let file_name = marker_file_name(marker)?;
    let relative_path = if in_chart {
        PathBuf::from("Media/Charts/Sync").join(file_name)
    } else {
        PathBuf::from("Media/Assets").join(file_name)
    };
    if let Some(previous) = staged.get(&relative_path) {
        if previous.expected_fingerprint != marker
            || !files_equal(&previous.source_path, source_path)?
        {
            return Err("Sync asset fingerprint collision detected.".into());
        }
    } else {
        staged.insert(
            relative_path.clone(),
            crate::workspace::SyncWorkspaceAsset {
                relative_path: relative_path.clone(),
                source_path: source_path.clone(),
                expected_fingerprint: marker.to_string(),
            },
        );
    }
    let absolute = workspace_root.join(&relative_path);
    let asset_file = if in_chart {
        absolute.to_string_lossy().into_owned()
    } else {
        PathBuf::from("Assets")
            .join(file_name)
            .to_string_lossy()
            .into_owned()
    };
    let output = if matches!(key, "assetFile" | "thumbnailFile" | "itemFiles") {
        asset_file
    } else if key.ends_with("Url") || key == "sourceUrl" {
        url::Url::from_file_path(&absolute)
            .map_err(|_| format!("Could not create local URL for synchronized asset {marker}."))?
            .to_string()
    } else {
        absolute.to_string_lossy().into_owned()
    };
    *value = json!(output);
    Ok(())
}

pub(super) fn reject_symlink_components(path: &Path) -> Result<(), String> {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        if !matches!(component, Component::Normal(_)) {
            continue;
        }
        // macOS itself links these to /private; temporary folders live below them.
        if cfg!(target_os = "macos")
            && (current == Path::new("/var") || current == Path::new("/tmp"))
        {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "Path cannot pass through a symbolic link: {}",
                    current.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

pub(crate) fn package_scopes(root: &Path) -> Result<Vec<String>, String> {
    let repository = load_repository(root)?;
    if repository.generation.is_none() {
        return Err("Missing package repository.".into());
    }
    Ok(repository.scopes.into_iter().collect())
}

const ALL_SCOPES: [Scope; 7] = [
    Scope::Libraries,
    Scope::Playlists,
    Scope::Media,
    Scope::Themes,
    Scope::Controls,
    Scope::Layouts,
    Scope::Presets,
];

pub(crate) fn export_scopes(names: &[String]) -> Result<Vec<String>, String> {
    if !valid_scopes(names) {
        return Err("Invalid package selection.".into());
    }
    if names.is_empty() {
        return Ok(ALL_SCOPES
            .iter()
            .map(|scope| scope.name().to_owned())
            .collect());
    }
    Ok(names.to_vec())
}

pub(super) fn valid_scopes(names: &[String]) -> bool {
    let mut seen = HashSet::new();
    names
        .iter()
        .all(|name| Scope::parse(name).is_ok() && seen.insert(name))
}
