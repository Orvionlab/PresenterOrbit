//! Portable workspace content for collaboration. Never accept a path or a settings patch from a peer.
use super::*;
use std::time::SystemTime;

const SCOPES: [Scope; 7] = [
    Scope::Libraries,
    Scope::Playlists,
    Scope::Media,
    Scope::Themes,
    Scope::Controls,
    Scope::Layouts,
    Scope::Presets,
];
const EXTRA: &[&str] = &[
    "plans",
    "scheduledEvents",
    "stageScreenAssignments",
    "tickers",
    "audioInputs",
    "screenConfig",
    "groups",
    "groupSettings",
    "slideLabels",
    "keyMappings",
    "ccliTemplate",
    "triggerBindings",
    "lastUsedPresentationThemeId",
];

fn fields() -> impl Iterator<Item = &'static str> {
    SCOPES
        .into_iter()
        .flat_map(|s| s.fields())
        .chain(EXTRA)
        .copied()
}

#[derive(Default)]
pub(crate) struct Cache {
    files: HashMap<PathBuf, (SystemTime, u64, String)>,
    smart: Vec<PathBuf>,
}
impl Cache {
    pub(super) fn fingerprint(&mut self, path: &Path) -> Result<String, String> {
        if self.smart.iter().any(|root| path.starts_with(root)) {
            return Err("A shared object points directly into a local smart folder. Import that file into managed media first.".into());
        }
        let info = path.metadata().map_err(|e| e.to_string())?;
        let modified = info.modified().map_err(|e| e.to_string())?;
        if let Some((stamp, size, key)) = self.files.get(path) {
            if *stamp == modified && *size == info.len() {
                return Ok(key.clone());
            }
        }
        let (key, size) = asset_fingerprint(path)?;
        self.files
            .insert(path.to_owned(), (modified, size, key.clone()));
        Ok(key)
    }
}

pub(crate) struct Portable {
    pub content: Value,
    pub assets: HashMap<String, PathBuf>,
}

fn smart_ids(doc: &Value) -> Result<HashSet<String>, String> {
    doc["mediaLibraries"]
        .as_array()
        .ok_or("Missing media libraries")?
        .iter()
        .filter(|row| row["type"] == "smart")
        .map(|row| item_id(row, "mediaLibraries").map(str::to_owned))
        .collect()
}

fn local_row(row: &Value, field: &str, ids: &HashSet<String>) -> bool {
    row[if field == "media" { "libraryId" } else { "id" }]
        .as_str()
        .is_some_and(|id| ids.contains(id))
}

pub(crate) fn capture(
    path: &Path,
    doc: &Value,
    ids: &HashMap<String, String>,
    cache: &mut Cache,
) -> Result<Portable, String> {
    let mut content = json!({});
    for field in fields() {
        if let Some(value) = doc.get(field) {
            content[field] = value.clone();
        }
    }
    let smart = smart_ids(doc)?;
    cache.smart = doc["mediaLibraries"]
        .as_array()
        .ok_or("Missing media libraries")?
        .iter()
        .filter(|row| row["type"] == "smart")
        .filter_map(|row| row["sourcePath"].as_str())
        .map(PathBuf::from)
        .map(|p| p.canonicalize().unwrap_or(p))
        .collect();
    for field in ["media", "mediaLibraries"] {
        content[field]
            .as_array_mut()
            .ok_or("Missing workspace media")?
            .retain(|row| !local_row(row, field, &smart));
    }
    for row in content["library"]
        .as_array_mut()
        .ok_or("Missing presentations")?
    {
        if matches!(
            row["sourceType"].as_str(),
            Some("propresenter" | "presenter-orbit")
        ) {
            if let Some(obj) = row.as_object_mut() {
                obj.remove("sourcePath");
            }
        }
    }
    let mut scan = AssetScan {
        cache: Some(cache),
        assets: HashMap::new(),
        paths: HashMap::new(),
        progress: &mut |_| {},
    };
    capture_references(
        &mut content,
        None,
        path.parent().ok_or("Invalid workspace path")?,
        &mut scan,
    )?;
    for row in content["media"].as_array_mut().ok_or("Missing media")? {
        if row.get("assetFile").is_none()
            && row["sourcePath"]
                .as_str()
                .is_some_and(|s| s.starts_with(SYNC_ASSET_PREFIX))
        {
            row["assetFile"] = row["sourcePath"].clone();
        }
    }
    let mut records = Map::new();
    for field in SCOPES.into_iter().flat_map(|s| s.fields()) {
        for item in content[*field]
            .as_array()
            .ok_or_else(|| format!("Missing {field}"))?
        {
            let id = item_id(item, field)?;
            let key = crate::workspace::record_key(field, id);
            let uuid = match ids.get(&key) {
                Some(uuid) => uuid.clone(),
                None => crate::workspace::initial_uuid(doc, field, id)?.to_string(),
            };
            records.insert(key, json!(uuid));
        }
    }
    content["recordIds"] = Value::Object(records);
    validate(&content)?;
    Ok(Portable {
        content,
        assets: scan.assets,
    })
}

pub(crate) fn validate(content: &Value) -> Result<(), String> {
    let map = content.as_object().ok_or("Invalid shared workspace")?;
    if map
        .keys()
        .any(|k| k != "recordIds" && !fields().any(|field| field == k))
        || !smart_ids(content)?.is_empty()
    {
        return Err("Unexpected workspace fields or smart folders".into());
    }
    validate_content_ids(content, &SCOPES)?;
    validate_portable_references(content, None)?;
    let records = content["recordIds"]
        .as_object()
        .ok_or("Missing shared record identities")?;
    let mut keys = HashSet::new();
    for field in SCOPES.into_iter().flat_map(|s| s.fields()) {
        for row in content[*field]
            .as_array()
            .ok_or("Missing shared collection")?
        {
            let key = crate::workspace::record_key(field, item_id(row, field)?);
            Uuid::parse_str(
                records
                    .get(&key)
                    .and_then(Value::as_str)
                    .ok_or("Invalid shared identity")?,
            )
            .map_err(|e| e.to_string())?;
            keys.insert(key);
        }
    }
    if keys.len() != records.len() {
        return Err("Unexpected shared identities".into());
    }
    Ok(())
}

pub(crate) fn markers(doc: &Value) -> HashSet<String> {
    let mut markers = HashSet::new();
    collect_markers(doc, &mut markers);
    markers
}

pub(crate) fn install(
    path: &Path,
    current: Value,
    mut content: Value,
    assets: &HashMap<String, PathBuf>,
    local: &HashMap<String, PathBuf>,
) -> Result<(), String> {
    validate(&content)?;
    let root = path.parent().ok_or("Missing workspace root")?;
    let staged = prepare_download(&mut content, root, assets, local)?;
    let smart = smart_ids(&current)?;
    for field in ["mediaLibraries", "media"] {
        let target = content[field]
            .as_array_mut()
            .ok_or("Missing shared media")?;
        if target.iter().any(|row| local_row(row, field, &smart)) {
            return Err("Shared media conflicts with a local smart folder".into());
        }
        for (index, row) in current[field]
            .as_array()
            .ok_or("Missing local media")?
            .iter()
            .enumerate()
            .filter(|(_, row)| local_row(row, field, &smart))
        {
            if target.iter().any(|other| other["id"] == row["id"]) {
                return Err("Shared media conflicts with a local smart folder".into());
            }
            target.insert(index.min(target.len()), row.clone());
        }
    }
    let ids = content
        .as_object_mut()
        .and_then(|o| o.remove("recordIds"))
        .ok_or("Missing record identities")?;
    crate::workspace::save_read_workspace_with_routing(
        path, current, &content, &staged, None, &ids,
    )?;
    Ok(())
}
