use serde_json::{json, Value};
#[path = "propresenter_assets/sticker.rs"]
mod sticker;
use std::{
    collections::HashMap,
    fs,
    path::{Component, Path, PathBuf},
};

const ASSET_KEYS: &[&str] = &[
    "sourcePath",
    "sourceUrl",
    "mediaSourcePath",
    "mediaUrl",
    "mediaPath",
    "mediaFillSourcePath",
    "mediaFillUrl",
    "backgroundMediaPath",
    "backgroundMediaUrl",
];

pub(super) struct Capture<'a> {
    root: PathBuf,
    source_root: &'a Path,
    paths: HashMap<PathBuf, PathBuf>,
    /// Assets `rewrite` has pointed at their target; `copy_pending` validates and copies them.
    pending: Vec<PathBuf>,
    /// Set while `convert_stickers` only lists the stickers `rewrite` would convert.
    sticker_sources: Option<Vec<PathBuf>>,
    stickers: HashMap<PathBuf, Result<PathBuf, String>>,
    pub warnings: Vec<String>,
}

impl<'a> Capture<'a> {
    pub fn new(root: PathBuf, source_root: &'a Path) -> Self {
        Self {
            root,
            source_root,
            paths: HashMap::new(),
            pending: Vec::new(),
            sticker_sources: None,
            stickers: HashMap::new(),
            warnings: Vec::new(),
        }
    }

    fn resolve(&self, reference: &str) -> Result<Option<PathBuf>, String> {
        let source = if reference.starts_with("file:") {
            let Some(path) = url::Url::parse(reference)
                .ok()
                .and_then(|url| url.to_file_path().ok())
            else {
                return Ok(None);
            };
            path
        } else {
            PathBuf::from(reference)
        };
        let relative = !source.is_absolute();
        let source = if relative {
            let local = reference.replace('\\', "/");
            let path = Path::new(&local);
            if local.contains(':')
                || !path
                    .components()
                    .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
            {
                return Ok(None);
            }
            self.source_root.join(path)
        } else {
            source
        };
        match source.canonicalize() {
            Ok(source) if !relative || source.starts_with(self.source_root) => Ok(Some(source)),
            Ok(_) => Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!(
                "Imported media is unavailable: {reference}: {error}"
            )),
        }
    }

    fn copy(&mut self, source: PathBuf) -> Result<PathBuf, String> {
        if self.sticker_sources.is_some() {
            return Ok(source);
        }
        if let Some(target) = self.paths.get(&source) {
            return Ok(target.clone());
        }
        let extension = source
            .extension()
            .and_then(|extension| extension.to_str())
            .ok_or("Imported media extension is required.")?;
        if self.paths.is_empty() {
            fs::create_dir_all(&self.root).map_err(|error| error.to_string())?;
        }
        let target = self
            .root
            .join(format!("{}.{}", self.paths.len(), extension));
        self.paths.insert(source.clone(), target.clone());
        self.pending.push(source);
        Ok(target)
    }

    /// Validating decodes images and probes video and audio, so the assets are handled in parallel.
    pub fn copy_pending(&mut self, progress: super::Progress) -> Result<(), String> {
        let pending = std::mem::take(&mut self.pending);
        let total = pending.len();
        let done = std::sync::atomic::AtomicUsize::new(0);
        let paths = &self.paths;
        let results = super::parallel_map(&pending, |source| {
            let result = crate::portable_bundle::validate_asset(source).and_then(|()| {
                fs::copy(source, &paths[source])
                    .map(drop)
                    .map_err(|error| format!("Imported media could not be copied: {error}"))
            });
            let done = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            progress("media", done, total);
            result
        });
        results.into_iter().collect()
    }

    /// Converting a sticker decodes and re-encodes every frame, so all of them are converted in
    /// parallel before `rewrite` points the slides at the results.
    pub fn convert_stickers(
        &mut self,
        patch: &Value,
        keys: &[&str],
        progress: super::Progress,
    ) -> Result<(), String> {
        let mut probe = Capture::new(self.root.clone(), self.source_root);
        probe.sticker_sources = Some(Vec::new());
        for key in keys {
            if let Some(values) = patch.get(*key) {
                probe.rewrite(&mut values.clone(), key)?;
            }
        }
        let sources = probe.sticker_sources.unwrap_or_default();
        if sources.is_empty() {
            return Ok(());
        }
        fs::create_dir_all(&self.root).map_err(|error| error.to_string())?;
        let targets = sources
            .iter()
            .enumerate()
            .map(|(index, source)| (source, self.root.join(format!("sticker-{index}.png"))))
            .collect::<HashMap<_, _>>();
        let total = sources.len();
        let done = std::sync::atomic::AtomicUsize::new(0);
        let results = super::parallel_map(&sources, |source| {
            let target = &targets[&source.to_path_buf()];
            let result = sticker::convert(source, target).map(|()| target.clone());
            let done = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            progress("stickers", done, total);
            result
        });
        self.stickers = sources.iter().cloned().zip(results).collect();
        Ok(())
    }

    fn copy_sticker(&mut self, source: PathBuf) -> Result<PathBuf, String> {
        if let Some(sources) = &mut self.sticker_sources {
            if !sources.contains(&source) {
                sources.push(source.clone());
            }
            return Ok(source);
        }
        self.stickers
            .get(&source)
            .cloned()
            .unwrap_or_else(|| Err("The sticker was not converted.".into()))
    }

    pub fn rewrite(&mut self, value: &mut Value, location: &str) -> Result<(), String> {
        match value {
            Value::Object(object) => {
                let provenance = object.contains_key("sourceType");
                let mut sticker_types = Vec::new();
                let mut missing = Vec::new();
                for (key, value) in object.iter_mut() {
                    if ASSET_KEYS.contains(&key.as_str()) && !(key == "sourcePath" && provenance) {
                        if let Some(reference) = value
                            .as_str()
                            .filter(|value| !value.is_empty() && !value.starts_with("data:"))
                        {
                            let Some(source) = self.resolve(reference)? else {
                                if !missing.iter().any(|entry| entry == reference) {
                                    self.warnings.push(format!(
                                        "{location}/{key}: media {reference} is unavailable on this system; the original reference was retained"
                                    ));
                                    missing.push(reference.to_owned());
                                }
                                continue;
                            };
                            let sticker_type = match key.as_str() {
                                "mediaUrl" | "mediaSourcePath" => Some("mediaType"),
                                "mediaFillUrl" | "mediaFillSourcePath" => Some("mediaFillType"),
                                "backgroundMediaUrl" | "backgroundMediaPath" => {
                                    Some("backgroundMediaType")
                                }
                                _ => None,
                            };
                            let target = if crate::portable_bundle::bundle_asset_kind(&source)
                                .is_some()
                            {
                                self.copy(source)?
                            } else if let Some(type_key) = sticker_type.filter(|_| {
                                source
                                    .extension()
                                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                            }) {
                                match self.copy_sticker(source) {
                                    Ok(target) => {
                                        sticker_types.push(type_key);
                                        target
                                    }
                                    Err(error) => {
                                        self.warnings.push(format!(
                                            "{location}/{key}: unsupported media format for {reference} ({error}); the original reference was retained"
                                        ));
                                        continue;
                                    }
                                }
                            } else {
                                self.warnings.push(format!(
                                    "{location}/{key}: unsupported media format for {reference}; the original reference was retained"
                                ));
                                continue;
                            };
                            *value = if key.ends_with("Url") {
                                json!(url::Url::from_file_path(target)
                                    .map_err(|_| "Imported media path is invalid.")?
                                    .to_string())
                            } else {
                                json!(target)
                            };
                        }
                    } else {
                        self.rewrite(value, &format!("{location}/{key}"))?;
                    }
                }
                for type_key in sticker_types {
                    object.insert(type_key.into(), json!("image"));
                    if type_key == "mediaType"
                        && object.get("type").is_some_and(|kind| kind == "Video")
                    {
                        object.insert("type".into(), json!("Media"));
                    }
                }
            }
            Value::Array(values) => {
                for (index, value) in values.iter_mut().enumerate() {
                    self.rewrite(value, &format!("{location}/{index}"))?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn media_directory(workspace_path: &Path, name: &str) -> Result<PathBuf, String> {
    let folder = workspace_path
        .parent()
        .ok_or("Workspace folder is required.")?
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let media = folder
        .join("Media/Assets")
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !media.starts_with(&folder) {
        return Err("Imported media must remain inside the workspace.".into());
    }
    let container = media.join(name);
    fs::create_dir_all(&container).map_err(|error| error.to_string())?;
    let container = container
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !container.starts_with(&media) {
        return Err("Imported media folder escapes the workspace.".into());
    }
    Ok(container)
}

pub(super) fn sync_imported_media(workspace_path: &Path, directory: &Path) -> Result<(), String> {
    if !directory.try_exists().map_err(|error| error.to_string())? {
        return Ok(());
    }
    let workspace = super::workspace_folder(workspace_path)?;
    let mut files = Vec::new();
    super::collect_transaction_files(directory, directory, &mut files)?;
    for file in files {
        let file = directory.join(file);
        super::sync_file(&file)?;
        super::sync_directory_chain(
            file.parent().ok_or("Imported media has no parent.")?,
            workspace,
        )?;
    }
    Ok(())
}

pub(super) fn save(
    workspace_path: &Path,
    source_root: &Path,
    mut patch: Value,
    progress: super::Progress,
    persist: impl FnOnce(Value, Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let container = media_directory(workspace_path, "ProPresenter Imports")?;
    let folder = workspace_path
        .parent()
        .ok_or("Workspace folder is required.")?
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let mut capture = Capture::new(
        container.join(uuid::Uuid::new_v4().to_string()),
        source_root,
    );
    let mut charts = Vec::new();
    let result = (|| {
        let keys = ["library", "themes", "props", "masks", "stageLayouts"];
        capture.convert_stickers(&patch, &keys, progress)?;
        for key in keys {
            if let Some(values) = patch.get_mut(key) {
                capture.rewrite(values, key)?;
            }
        }
        capture.copy_pending(progress)?;
        progress("saving", 0, 0);
        patch["importWarnings"]
            .as_array_mut()
            .ok_or("Import warnings are required.")?
            .extend(capture.warnings.iter().map(|warning| json!(warning)));
        super::propresenter_charts::attach(&folder, &mut patch, &mut charts)?;
        let workspace = super::read_workspace(workspace_path)?;
        for key in ["stageLayouts", "masks"] {
            merge_canvas_documents(&workspace, &mut patch, key)?;
        }
        if crate::authoring::reusable_themes(&patch["themes"])
            .next()
            .is_none()
        {
            let themes = patch["themes"]
                .as_array_mut()
                .ok_or("Imported themes must be an array.")?;
            themes.extend(crate::authoring::reusable_themes(&workspace["themes"]).cloned());
        }
        sync_imported_media(workspace_path, &capture.root)?;
        persist(workspace, patch)
    })();
    if result.is_err() {
        for directory in charts {
            fs::remove_dir_all(&directory)
                .map_err(|error| format!("Imported chord chart cleanup failed: {error}"))?;
        }
        if capture.root.exists() {
            fs::remove_dir_all(&capture.root)
                .map_err(|error| format!("Imported media cleanup failed: {error}"))?;
        }
    }
    result
}

fn merge_canvas_documents(workspace: &Value, patch: &mut Value, key: &str) -> Result<(), String> {
    let patch = patch
        .as_object_mut()
        .ok_or("Import patch must be an object.")?;
    let imported = patch
        .remove(key)
        .and_then(|value| match value {
            Value::Array(layouts) => Some(layouts),
            _ => None,
        })
        .ok_or_else(|| format!("Imported {key} must be an array."))?;
    if imported.is_empty() {
        return Ok(());
    }
    let mut layouts = workspace[key]
        .as_array()
        .ok_or_else(|| format!("Workspace {key} must be an array."))?
        .clone();
    for layout in imported {
        let id = layout["id"]
            .as_str()
            .ok_or_else(|| format!("An imported document in {key} requires an ID."))?;
        if let Some(existing) = layouts.iter_mut().find(|existing| existing["id"] == id) {
            *existing = layout;
        } else {
            layouts.push(layout);
        }
    }
    patch.insert(key.into(), Value::Array(layouts));
    Ok(())
}
