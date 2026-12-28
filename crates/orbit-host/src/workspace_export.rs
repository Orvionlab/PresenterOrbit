use crate::workspace::{content_themes, parallel_map, propresenter_proto, Progress};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct NewDirectory(std::path::PathBuf, bool);

impl NewDirectory {
    pub fn create(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err("Export destination must be an absolute path.".into());
        }
        std::fs::create_dir(path)
            .map_err(|error| format!("Cannot reserve new export destination: {error}"))?;
        Ok(Self(path.into(), false))
    }
    pub fn commit(mut self) {
        self.1 = true;
    }
}

impl Drop for NewDirectory {
    fn drop(&mut self) {
        if !self.1 {
            if let Err(error) = std::fs::remove_dir_all(&self.0) {
                eprintln!("Failed to remove incomplete ProPresenter export: {error}");
            }
        }
    }
}

#[derive(Default)]
pub struct Names(HashSet<String>);

impl Names {
    pub fn reserve(&mut self, title: &str, kind: &str) -> String {
        let base = crate::workspace::safe_name(title, kind);
        self.reserve_base(base)
    }
    pub fn folder(&mut self, title: &str, kind: &str) -> String {
        let base = title
            .chars()
            .map(|c| {
                if c.is_control() || "<>:\"/\\|?*".contains(c) {
                    '-'
                } else {
                    c
                }
            })
            .collect::<String>();
        let base = base.trim_end_matches(['.', ' ']);
        let base = if base.is_empty() { kind } else { base };
        let stem = base.split('.').next().unwrap().to_uppercase();
        let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(stem.as_bytes()[3], b'1'..=b'9'));
        self.reserve_base(if reserved {
            format!("_{base}")
        } else {
            base.to_string()
        })
    }
    /// ProPresenter lists effect presets by the file name up to its first dot and
    /// replaces dots with underscores in the preset files it names itself.
    pub fn preset(&mut self, title: &str, kind: &str) -> String {
        self.folder(&title.replace('.', "_"), kind)
    }
    fn reserve_base(&mut self, base: String) -> String {
        for index in 1_u64.. {
            let name = if index == 1 {
                base.clone()
            } else {
                format!("{base}-{index}")
            };
            if self.0.insert(name.to_uppercase()) {
                return name;
            }
        }
        unreachable!()
    }
}

pub fn file_url(path: &Path) -> Result<String, String> {
    url::Url::from_file_path(path)
        .map(String::from)
        .map_err(|_| "ProPresenter export requires an absolute destination path.".into())
}

/// The image and video files that exported layers fill with, copied once each into the show's
/// `Media` folder. `relative` maps the file URL of each copy to its path inside the show.
/// The show keeps its reference to a `missing` file, so ProPresenter can relink it.
#[derive(Default)]
pub struct MediaFiles {
    names: Names,
    copied: HashMap<PathBuf, String>,
    relative: BTreeMap<String, String>,
    details: HashMap<String, Value>,
    pub missing: Vec<PathBuf>,
}

impl MediaFiles {
    fn copy(&mut self, reference: &str, destination: &Path) -> Result<String, String> {
        let source = if reference.starts_with("file://") {
            let url = url::Url::parse(reference).map_err(|error| error.to_string())?;
            // A path from another operating system is not a local path here, so its file is missing.
            url.to_file_path()
                .unwrap_or_else(|_| PathBuf::from(url.path()))
        } else if reference.contains("://") {
            return Err(format!("Remote media cannot be exported: {reference}"));
        } else {
            PathBuf::from(reference)
        };
        if let Some(url) = self.copied.get(&source) {
            return Ok(url.clone());
        }
        let extension = source
            .extension()
            .and_then(|extension| extension.to_str())
            .ok_or_else(|| format!("Media file has no extension: {}", source.display()))?;
        let stem = source
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        let name = format!("{}.{extension}", self.names.folder(stem, "Media"));
        let folder = destination.join("Media");
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
        let target = folder.join(&name);
        match std::fs::copy(&source, &target) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.missing.push(source.clone());
            }
            Err(error) => {
                return Err(format!(
                    "Media file {} cannot be exported: {error}",
                    source.display()
                ))
            }
        }
        let url = file_url(&target)?;
        self.relative.insert(url.clone(), format!("Media/{name}"));
        self.copied.insert(source, url.clone());
        Ok(url)
    }

    /// ProPresenter needs the size and length of a media file. A file that cannot be read keeps
    /// neither; it is in `missing` or fails to play in Orbit as well.
    fn file_details(&mut self, url: &str) -> Value {
        let path = url::Url::parse(url)
            .ok()
            .and_then(|url| url.to_file_path().ok());
        self.details
            .entry(url.to_string())
            .or_insert_with(|| {
                path.and_then(|path| crate::media_metadata::probe(&json!(path)).ok())
                    .unwrap_or_default()
            })
            .clone()
    }

    pub fn prepare_media_bins(
        &mut self,
        workspace: &Value,
        destination: &Path,
    ) -> Result<(Value, BTreeMap<String, String>), String> {
        let mut exported = workspace.clone();
        let mut relative = self.relative.clone();
        for item in exported["media"]
            .as_array_mut()
            .ok_or("Workspace media must be an array.")?
        {
            let source = item["sourceUrl"]
                .as_str()
                .ok_or("Media source URL is required for export.")?
                .to_string();
            let copied = self.copy(&source, destination)?;
            let path = self
                .relative
                .get(&copied)
                .ok_or("Copied media has no show-relative path.")?
                .clone();
            for key in ["sourceUrl", "sourcePath", "assetFile"] {
                if let Some(reference) = item[key].as_str() {
                    if relative
                        .get(reference)
                        .is_some_and(|existing| existing != &path)
                    {
                        return Err(format!("Ambiguous media export reference: {reference}"));
                    }
                    relative.insert(reference.to_string(), path.clone());
                }
            }
            relative.insert(copied.clone(), path);
            item["mediaFile"] = self.file_details(&copied);
            item["sourceUrl"] = json!(copied);
        }
        Ok((exported, relative))
    }

    /// Writes the ProPresenter document of each workspace item with its themes composed into its
    /// slides and the media of its layers copied into the show.
    pub fn write_presentations(
        &mut self,
        workspace: &Map<String, Value>,
        files: &[(&Value, PathBuf)],
        destination: &Path,
        progress: Progress,
    ) -> Result<(), String> {
        let groups = workspace["groupSettings"]
            .as_object()
            .ok_or("Missing export group settings.")?;
        let done = AtomicUsize::new(0);
        // A batch at a time keeps only that many composed presentations in memory.
        for batch in files.chunks(128) {
            let mut items = parallel_map(batch, |(item, _)| {
                presentation(content_themes::compose_item(workspace, item))
            });
            for item in &mut items {
                self.copy_slide_media(workspace, item, destination)?;
            }
            let documents = items.iter().zip(batch).collect::<Vec<_>>();
            parallel_map(&documents, |(item, (_, file))| {
                let bytes = propresenter_proto::encode_presentation_with_media(
                    item,
                    &self.relative,
                    groups,
                );
                std::fs::write(file, bytes).map_err(|error| error.to_string())?;
                progress(
                    "exportPresentations",
                    done.fetch_add(1, Ordering::Relaxed) + 1,
                    files.len(),
                );
                Ok(())
            })
            .into_iter()
            .collect::<Result<(), String>>()?;
        }
        Ok(())
    }

    /// The ProPresenter template of a theme with the media of its layers copied into the show.
    pub fn encode_theme(
        &mut self,
        workspace: &Map<String, Value>,
        theme: &Value,
        destination: &Path,
    ) -> Result<Vec<u8>, String> {
        let mut theme = theme.clone();
        self.copy_slide_media(workspace, &mut theme, destination)?;
        Ok(propresenter_proto::encode_template_with_media(
            &theme,
            &self.relative,
        ))
    }

    /// Props and masks with the media of their slide's layers copied into the show, and the
    /// show-relative paths of every copy so far.
    pub fn copy_collection_media(
        &mut self,
        workspace: &Map<String, Value>,
        items: &[Value],
        destination: &Path,
    ) -> Result<(Vec<Value>, BTreeMap<String, String>), String> {
        let mut copied = Vec::with_capacity(items.len());
        for item in items {
            let mut slides = json!({"slides": [item.get("slide").unwrap_or(item)]});
            self.copy_slide_media(workspace, &mut slides, destination)?;
            let slide = slides["slides"][0].take();
            let mut item = item.clone();
            if item.get("slide").is_some() {
                item["slide"] = slide;
            } else {
                item = slide;
            }
            copied.push(item);
        }
        Ok((copied, self.relative.clone()))
    }

    fn copy_action_media(&mut self, action: &mut Value, destination: &Path) -> Result<(), String> {
        if action["type"] == "media" {
            if let Some(reference) = action["details"]["sourceUrl"]
                .as_str()
                .filter(|reference| !reference.trim().is_empty())
            {
                let copied = self.copy(reference, destination)?;
                action["details"]["mediaFile"] = self.file_details(&copied);
                action["details"]["sourceUrl"] = json!(copied);
            }
        }
        Ok(())
    }

    fn copy_slide_media(
        &mut self,
        workspace: &Map<String, Value>,
        item: &mut Value,
        destination: &Path,
    ) -> Result<(), String> {
        if let Some(timeline) = item["timeline"].as_object_mut() {
            for cue in timeline
                .get_mut("cues")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if let Some(action) = cue.get_mut("action") {
                    self.copy_action_media(action, destination)?;
                }
            }
            if let Some(id) = timeline.get("soundtrackMediaId") {
                let source = workspace["media"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|media| media["id"] == *id)
                    .and_then(|media| media["sourceUrl"].as_str())
                    .ok_or("Timeline soundtrack has no source URL.")?;
                let source = self.copy(source, destination)?;
                let details = self.file_details(&source);
                timeline.insert(
                    "importedSoundtrack".into(),
                    json!({ "sourceUrl": source, "mediaFile": details }),
                );
            }
        }
        for slide in item["slides"].as_array_mut().into_iter().flatten() {
            for action in slide["actions"].as_array_mut().into_iter().flatten() {
                self.copy_action_media(action, destination)?;
            }
            if let Some(media) = slide["mediaBackgroundId"].as_str().and_then(|id| {
                workspace["media"]
                    .as_array()?
                    .iter()
                    .find(|media| media["id"] == id)
            }) {
                let mut media = crate::slide_media_asset(slide, media).into_owned();
                let source = media["sourceUrl"]
                    .as_str()
                    .ok_or("Slide media background has no source URL.")?
                    .to_string();
                let copied = self.copy(&source, destination)?;
                media["mediaFile"] = self.file_details(&copied);
                media["sourceUrl"] = json!(copied);
                slide[propresenter_proto::cue_export::MEDIA_BACKGROUND] = media;
            }
            for layer in slide["layers"].as_array_mut().into_iter().flatten() {
                if layer["fillType"] == "media" {
                    if let Some(reference) = [
                        "sourcePath",
                        "mediaSourcePath",
                        "mediaPath",
                        "mediaUrl",
                        "sourceUrl",
                    ]
                    .into_iter()
                    .filter_map(|key| layer.get(key).and_then(Value::as_str))
                    .find(|reference| !reference.trim().is_empty())
                    {
                        let copied = self.copy(reference, destination)?;
                        layer["mediaFile"] = self.file_details(&copied);
                        layer["mediaUrl"] = json!(copied);
                    }
                }
                if layer["textStyle"]["textFillMode"] == "Media Fill" {
                    if let Some(reference) = layer["textStyle"]["mediaFillSourcePath"]
                        .as_str()
                        .filter(|reference| !reference.trim().is_empty())
                        .or_else(|| {
                            layer["textStyle"]["mediaFillUrl"]
                                .as_str()
                                .filter(|reference| !reference.trim().is_empty())
                        })
                    {
                        let copied = self.copy(reference, destination)?;
                        layer["textStyle"]["mediaFillFile"] = self.file_details(&copied);
                        layer["textStyle"]["mediaFillUrl"] = json!(copied);
                    }
                }
            }
        }
        Ok(())
    }
}

pub fn playlist_roots(playlists: &[Value]) -> Result<Vec<Value>, String> {
    fn parent(playlist: &Value) -> Result<&str, String> {
        match playlist.get("parentId") {
            None => Ok(""),
            Some(Value::String(id)) => Ok(id),
            _ => Err("Export playlist parent id must be a string.".into()),
        }
    }
    let mut ids = HashMap::new();
    for playlist in playlists {
        let id = playlist["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Export playlist id is required.")?;
        if ids.insert(id, playlist).is_some() {
            return Err(format!("Duplicate export playlist id: {id}"));
        }
    }
    for playlist in playlists {
        let mut visited = HashSet::new();
        let mut current = playlist;
        loop {
            if !visited.insert(current["id"].as_str().unwrap()) {
                return Err("Export playlist hierarchy contains a cycle.".into());
            }
            let parent_id = parent(current)?;
            if parent_id.is_empty() {
                break;
            }
            if visited.len() > 128 {
                return Err("Export playlist hierarchy exceeds 128 levels.".into());
            }
            current = ids
                .get(parent_id)
                .ok_or_else(|| format!("Export playlist parent is missing: {parent_id}"))?;
            if current["type"] != "folder" {
                return Err("Export playlist parent must be a folder.".into());
            }
        }
    }
    fn node(playlist: &Value, playlists: &[Value]) -> Value {
        let mut result = playlist.clone();
        let children = playlists
            .iter()
            .filter(|child| child["parentId"] == playlist["id"])
            .map(|child| node(child, playlists))
            .collect::<Vec<_>>();
        result["children"] = json!(children);
        result
    }
    Ok(playlists
        .iter()
        .filter(|playlist| playlist["parentId"].as_str().unwrap_or("").is_empty())
        .map(|playlist| node(playlist, playlists))
        .collect())
}

pub fn validate_references(workspace: &Value) -> Result<(), String> {
    let items = workspace["library"]
        .as_array()
        .ok_or("Export presentations are required.")?;
    let mut ids = HashSet::new();
    for item in items {
        let id = item["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Export presentation id is required.")?;
        if !ids.insert(id) {
            return Err(format!("Duplicate export presentation id: {id}"));
        }
    }
    for library in workspace["libraries"]
        .as_array()
        .ok_or("Export libraries are required.")?
    {
        for id in library["itemIds"]
            .as_array()
            .ok_or("Export library item ids are required.")?
        {
            if !id.as_str().is_some_and(|id| ids.contains(id)) {
                return Err(format!(
                    "Export library references a missing presentation: {id}"
                ));
            }
        }
    }
    for playlist in workspace["playlist"]
        .as_array()
        .ok_or("Export playlists are required.")?
    {
        for entry in playlist["items"]
            .as_array()
            .ok_or("Export playlist entries are required.")?
        {
            let key = match entry["type"].as_str() {
                Some("presentation") => "itemId",
                Some("placeholder") if entry.get("linkedItemId").is_some() => "linkedItemId",
                Some("placeholder" | "header") => continue,
                _ => return Err("Export playlist entry type is unsupported.".into()),
            };
            if !entry[key].as_str().is_some_and(|id| ids.contains(id)) {
                return Err(format!(
                    "Export playlist references a missing presentation: {}",
                    entry[key]
                ));
            }
        }
    }
    Ok(())
}

/// A section and its application group have separate ProPresenter identities.
pub fn group_definitions(workspace: &Value) -> Result<Map<String, Value>, String> {
    let imported = workspace["groups"]
        .as_array()
        .ok_or("Workspace groups are required.")?;
    let mut groups = workspace["groupSettings"]
        .as_object()
        .ok_or("Workspace group settings are required.")?
        .clone();
    let mut used = std::collections::HashSet::new();
    for (id, group) in &mut groups {
        let name = group["name"].as_str().ok_or("Missing group name.")?;
        let color = group["color"].as_str().ok_or("Missing group color.")?;
        let source = imported
            .iter()
            .filter(|entry| crate::settings::preset_matches(entry, name, color))
            .filter_map(|entry| uuid::Uuid::parse_str(entry["id"].as_str()?).ok())
            .find(|uuid| used.insert(*uuid));
        group["id"] = json!(source
            .unwrap_or_else(|| uuid::Uuid::new_v5(
                &uuid::Uuid::NAMESPACE_URL,
                format!("presenter-orbit:group/{id}").as_bytes()
            ))
            .to_string());
    }
    Ok(groups)
}

/// Gives video input fills the position of their input, which is how ProPresenter refers to it.
pub fn bind_video_inputs(workspace: &mut Value) {
    fn bind(value: &mut Value, inputs: &[Value]) {
        match value {
            Value::Array(values) => values.iter_mut().for_each(|value| bind(value, inputs)),
            Value::Object(fields) => {
                let id = if fields.get("type").and_then(Value::as_str) == Some("video-input") {
                    fields.get("targetId")
                } else {
                    fields.get("videoInputId")
                };
                let index = id.and_then(|id| inputs.iter().position(|input| input["id"] == *id));
                if let Some(index) = index {
                    fields.insert("proPresenterVideoInputIndex".into(), json!(index));
                }
                fields.values_mut().for_each(|value| bind(value, inputs));
            }
            _ => {}
        }
    }
    let inputs = workspace["videoInputs"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for key in [
        "library",
        "themes",
        "props",
        "masks",
        "stageLayouts",
        "macros",
        "playlist",
    ] {
        bind(&mut workspace[key], &inputs);
    }
}

pub fn presentation(mut item: Value) -> Value {
    let id = item["sourceId"]
        .as_str()
        .or_else(|| item["id"].as_str())
        .and_then(|id| uuid::Uuid::parse_str(id).ok())
        .unwrap_or_else(uuid::Uuid::new_v4);
    item["sourceId"] = json!(id.to_string());
    let mut cue_ids = BTreeMap::new();
    if let Some(slides) = item["slides"].as_array_mut() {
        for slide in slides {
            let id = slide["sourceCueId"]
                .as_str()
                .or_else(|| slide["id"].as_str())
                .and_then(|id| uuid::Uuid::parse_str(id).ok())
                .unwrap_or_else(uuid::Uuid::new_v4);
            for key in ["id", "sourceCueId"] {
                if let Some(old) = slide[key].as_str() {
                    cue_ids.insert(old.to_string(), id.to_string());
                }
            }
            slide["sourceCueId"] = json!(id.to_string());
        }
    }
    for cue in item["timeline"]["cues"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        if let Some(id) = cue["cueId"].as_str().and_then(|id| cue_ids.get(id)) {
            cue["cueId"] = json!(id);
        }
    }
    item
}

pub fn theme(mut theme: Value) -> Value {
    if let Some(slides) = theme["slides"].as_array_mut() {
        for slide in slides {
            let id = slide["sourceSlideId"]
                .as_str()
                .and_then(|id| uuid::Uuid::parse_str(id).ok())
                .unwrap_or_else(uuid::Uuid::new_v4);
            slide["sourceSlideId"] = json!(id.to_string());
        }
    }
    theme
}
