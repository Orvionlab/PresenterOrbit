//! Import of ProPresenter presentations and ZIP bundles into an existing Orbit workspace.

use super::{
    content_themes,
    presentation_files::{has_extension, pro_presenter_extensions},
    propresenter_assets, propresenter_legacy, propresenter_proto, safe_name, save_with_records,
    shared_workspace, unique_id, unique_presentation_entry_id,
};
use crate::workspace_document::WorkspaceDocument;
use crate::workspace_import::{list_in_library, same_title, unique_import_title, Duplicate};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;

const ASSET_KEYS: [&str; 10] = [
    "sourcePath",
    "sourceUrl",
    "mediaFillSourcePath",
    "mediaFillUrl",
    "mediaUrl",
    "mediaSourcePath",
    "mediaPath",
    "backgroundMediaPath",
    "backgroundMediaUrl",
    "thumbnailUrl",
];

struct Archive {
    zip: Option<zip::ZipArchive<fs::File>>,
    documents: Vec<(String, Vec<u8>)>,
    playlist: Option<Vec<u8>>,
    media: Vec<(usize, String)>,
}

fn read_entry(entry: &mut zip::read::ZipFile<'_, fs::File>, name: &str) -> Result<Vec<u8>, String> {
    if entry.size() > MAX_DOCUMENT_BYTES {
        return Err(format!(
            "ProPresenter archive document is too large: {name}"
        ));
    }
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut bytes).map_err(|error| {
        format!("ProPresenter archive entry could not be read: {name}: {error}")
    })?;
    Ok(bytes)
}

fn open(path: &Path) -> Result<Archive, String> {
    let mut file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut signature = [0; 4];
    file.read_exact(&mut signature).map_err(|e| e.to_string())?;
    std::io::Seek::rewind(&mut file).map_err(|e| e.to_string())?;
    if signature != *b"PK\x03\x04" {
        if has_extension(path, &["probundle", "proplaylist"]) {
            return Err("ProPresenter archive is not a valid bundle.".into());
        }
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_DOCUMENT_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
            return Err("ProPresenter presentation is too large.".into());
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("ProPresenter file name is invalid.")?;
        if propresenter_legacy::playlist_file(path) {
            return Ok(Archive {
                zip: None,
                documents: Vec::new(),
                playlist: Some(bytes),
                media: Vec::new(),
            });
        }
        return Ok(Archive {
            zip: None,
            documents: vec![(name.into(), bytes)],
            playlist: None,
            media: Vec::new(),
        });
    }
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|error| format!("ProPresenter archive is not a valid bundle: {error}"))?;
    let mut documents = Vec::new();
    let mut playlist = None;
    let mut media = Vec::new();
    let extensions = pro_presenter_extensions();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|error| error.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .enclosed_name()
            .ok_or_else(|| {
                format!(
                    "ProPresenter archive entry escapes the archive: {}",
                    entry.name()
                )
            })?
            .to_string_lossy()
            .replace('\\', "/");
        if has_extension(path, &["protheme"])
            && (name == "data"
                || Path::new(&name)
                    .file_name()
                    .is_some_and(|s| s.eq_ignore_ascii_case("theme")))
        {
            let title = path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or("Theme file name is invalid.")?;
            documents.push((title.to_owned(), read_entry(&mut entry, &name)?));
        } else if name == "data"
            || (propresenter_legacy::playlist_file(path)
                && propresenter_legacy::playlist_file(Path::new(&name)))
        {
            playlist = Some(read_entry(&mut entry, &name)?);
        } else if has_extension(Path::new(&name), &["pro"])
            || (!has_extension(path, &["probundle", "proplaylist"])
                && has_extension(Path::new(&name), &extensions))
        {
            let bytes = read_entry(&mut entry, &name)?;
            documents.push((name, bytes));
        } else {
            media.push((index, name));
        }
    }
    if documents.is_empty() && !(playlist.is_some() && propresenter_legacy::playlist_file(path)) {
        return Err("ProPresenter archive contains no presentation documents.".into());
    }
    Ok(Archive {
        zip: Some(zip),
        documents,
        playlist,
        media,
    })
}

fn path_components(value: &str) -> Vec<String> {
    let path = url::Url::parse(value)
        .ok()
        .filter(|url| url.scheme() == "file")
        .and_then(|url| url.to_file_path().ok())
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| value.to_string());
    path.replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty() && !part.ends_with(':'))
        .map(str::to_lowercase)
        .collect()
}

/// Bundles store media under their own folder layout, so a reference is located
/// by the longest unique trailing path match inside the archive.
fn locate(reference: &str, media: &[(usize, String)]) -> Result<usize, String> {
    let wanted = path_components(reference);
    let scored = media
        .iter()
        .map(|(index, name)| {
            let parts = path_components(name);
            let shared = parts
                .iter()
                .rev()
                .zip(wanted.iter().rev())
                .take_while(|(left, right)| left == right)
                .count();
            (*index, shared)
        })
        .filter(|(_, shared)| *shared > 0)
        .collect::<Vec<_>>();
    let best = scored.iter().map(|(_, shared)| *shared).max().unwrap_or(0);
    let matches = scored
        .iter()
        .filter(|(_, shared)| *shared == best)
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [(index, _)] => Ok(*index),
        [] => Err(format!(
            "ProPresenter archive is missing media: {reference}"
        )),
        _ => Err(format!(
            "ProPresenter archive media is ambiguous: {reference}"
        )),
    }
}

struct Extractor<'a> {
    archive: &'a mut Archive,
    root: PathBuf,
    extracted: HashMap<usize, PathBuf>,
    warnings: Vec<String>,
}

impl Extractor<'_> {
    fn extract(&mut self, reference: &str) -> Result<Option<PathBuf>, String> {
        let index = match locate(reference, &self.archive.media) {
            Ok(index) => index,
            Err(warning) => {
                self.warnings.push(warning);
                return Ok(None);
            }
        };
        if let Some(path) = self.extracted.get(&index) {
            return Ok(Some(path.clone()));
        }
        let name = &self
            .archive
            .media
            .iter()
            .find(|(entry, _)| *entry == index)
            .expect("located entry")
            .1;
        if crate::portable_bundle::bundle_asset_kind(Path::new(name)).is_none() {
            self.warnings.push(format!(
                "ProPresenter archive media uses an unsupported format: {name}."
            ));
            return Ok(None);
        }
        let extension = Path::new(name)
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| format!("ProPresenter archive media has no extension: {name}"))?;
        let target = self
            .root
            .join(format!("{}.{extension}", self.extracted.len()));
        let mut entry = self
            .archive
            .zip
            .as_mut()
            .ok_or("ProPresenter media archive is unavailable.")?
            .by_index(index)
            .map_err(|error| error.to_string())?;
        let mut output = fs::File::create(&target).map_err(|error| error.to_string())?;
        std::io::copy(&mut entry, &mut output).map_err(|error| {
            format!("ProPresenter archive media could not be extracted: {name}: {error}")
        })?;
        crate::portable_bundle::validate_asset(&target)?;
        self.extracted.insert(index, target.clone());
        Ok(Some(target))
    }

    fn rewrite(&mut self, value: &mut Value) -> Result<(), String> {
        match value {
            Value::Object(object) => {
                object.remove("importSourcePath");
                for (key, child) in object.iter_mut() {
                    if ASSET_KEYS.contains(&key.as_str()) {
                        if let Some(reference) = child
                            .as_str()
                            .filter(|value| !value.is_empty() && !value.starts_with("data:"))
                        {
                            let Some(path) = self.extract(reference)? else {
                                continue;
                            };
                            *child = if key.ends_with("Url") {
                                json!(url::Url::from_file_path(&path)
                                    .map_err(|_| "Extracted media path is not absolute.")?
                                    .to_string())
                            } else {
                                json!(path)
                            };
                        }
                    } else {
                        self.rewrite(child)?;
                    }
                }
            }
            Value::Array(values) => {
                for child in values {
                    self.rewrite(child)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn media_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "mp4" | "mov" | "m4v" | "avi" | "mkv" | "webm" => "video",
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "aiff" => "audio",
        _ => "image",
    }
}

/// Presentations that share the target of an imported media action share its workspace item.
pub(super) fn media_items(
    value: &Value,
    root: &Path,
    workspace: &impl crate::WorkspaceRead,
    items: &mut Vec<Value>,
) {
    match value {
        Value::Object(object) => {
            if object.get("type").and_then(Value::as_str) == Some("media") {
                let target = object
                    .get("targetId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Some(source) = object
                    .get("details")
                    .and_then(|details| details.get("sourceUrl"))
                    .and_then(Value::as_str)
                    .filter(|_| !target.is_empty())
                {
                    let path = url::Url::parse(source)
                        .ok()
                        .and_then(|url| url.to_file_path().ok())
                        .and_then(|path| path.canonicalize().ok());
                    if let Some(path) = path.filter(|path| path.starts_with(root)) {
                        let registered = workspace["media"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .chain(items.iter())
                            .any(|item| {
                                item["sourceId"].as_str() == Some(target)
                                    || item["id"].as_str() == Some(target)
                            });
                        if !registered {
                            items.push(json!({
                            "id": format!("media-{}", uuid::Uuid::new_v4()),
                            "title": path.file_stem().and_then(|value| value.to_str()).unwrap_or("Media"),
                            "sourcePath": path,
                            "sourceUrl": source,
                            "sourceId": target,
                            "type": media_type(&path),
                        }));
                        }
                    }
                }
            }
            for child in object.values() {
                media_items(child, root, workspace, items);
            }
        }
        Value::Array(values) => {
            for child in values {
                media_items(child, root, workspace, items);
            }
        }
        _ => {}
    }
}

fn file_name(path: &str) -> String {
    path.replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_lowercase()
}

fn playlists(
    bytes: &[u8],
    documents: &[(String, String)],
    workspace: &WorkspaceDocument,
) -> Result<Vec<Value>, String> {
    let decoded = propresenter_proto::decode_playlists(bytes);
    if decoded.is_empty() {
        return Err("ProPresenter playlist archive has no supported playlist document.".into());
    }
    let mut ids = workspace["playlist"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|playlist| playlist["id"].as_str().map(str::to_string))
        .collect::<Vec<_>>();
    let mut imported = Vec::new();
    for mut playlist in decoded {
        let mut item_ids = Vec::new();
        for entry in playlist["items"].as_array_mut().into_iter().flatten() {
            let Some(path) = entry
                .get("documentPath")
                .and_then(Value::as_str)
                .map(file_name)
            else {
                continue;
            };
            let matches = documents
                .iter()
                .filter(|(name, _)| file_name(name) == path)
                .collect::<Vec<_>>();
            let item_id = match (matches.as_slice(), entry["type"].as_str()) {
                ([(_, id)], _) => Some(id.clone()),
                ([], Some("placeholder")) => None,
                _ => {
                    return Err(format!(
                        "ProPresenter playlist document is missing or ambiguous: {path}"
                    ))
                }
            };
            let object = entry
                .as_object_mut()
                .ok_or("Playlist entry must be an object.")?;
            object.remove("documentPath");
            if let Some(item_id) = item_id {
                if entry["type"] == "presentation" {
                    item_ids.push(item_id.clone());
                    entry["itemId"] = json!(item_id);
                } else {
                    entry["linkedItemId"] = json!(item_id);
                }
            }
        }
        let base = playlist["id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| "playlist".into());
        let id = unique_id(&base, ids.iter().map(String::as_str));
        ids.push(id.clone());
        playlist["id"] = json!(id);
        playlist["itemIds"] = json!(item_ids);
        imported.push(playlist);
    }
    Ok(imported)
}

fn title(item: &Value, name: &str) -> String {
    item["title"]
        .as_str()
        .filter(|title| !title.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            Path::new(name)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("Presentation")
                .to_string()
        })
}

fn decode_document(name: &str, bytes: &[u8]) -> Result<Value, String> {
    let path = Path::new(name);
    if has_extension(path, &["protheme"]) {
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("Theme name is invalid.")?;
        let theme = propresenter_proto::decode_template(bytes, path, title)
            .ok_or("Unsupported ProPresenter theme.")?;
        return Ok(json!({"title":title,"slides":theme["slides"]}));
    }
    if !has_extension(path, &["pro"]) {
        return propresenter_legacy::presentation(bytes, name);
    }
    propresenter_proto::decode_presentation(bytes, path)
        .ok_or_else(|| format!("Not a supported ProPresenter presentation: {name}"))
}

/// Titles the archive's presentations will be imported under.
pub fn archive_titles(archive_path: &Path) -> Result<Vec<String>, String> {
    open(archive_path)?
        .documents
        .iter()
        .map(|(name, bytes)| decode_document(name, bytes).map(|item| title(&item, name)))
        .collect()
}

pub fn import_archive(
    workspace_path: &Path,
    archive_path: &Path,
    library_id: &str,
    playlist_id: Option<&str>,
    duplicate: Duplicate,
) -> Result<(WorkspaceDocument, Vec<String>), String> {
    let workspace = shared_workspace(workspace_path)?;
    let Import::Prepared {
        records,
        patch,
        warnings,
        assets,
    } = prepare_import(
        workspace_path,
        &workspace,
        archive_path,
        library_id,
        playlist_id,
        Some(duplicate),
    )?
    else {
        unreachable!("An import choice was supplied");
    };
    if patch.is_empty() && records.is_empty() {
        return Ok((workspace, warnings));
    }
    let saved = save_with_records(workspace_path, workspace, records, &Value::Object(patch))?;
    if let Some(assets) = assets {
        assets.commit();
    }
    Ok((saved, warnings))
}

/// The records of an object with a list for each record key.
pub(super) fn record_list(mut lists: Value) -> Result<Vec<(&'static str, Value)>, String> {
    let mut records = Vec::new();
    for key in crate::workspace_document::RECORD_KEYS {
        let Value::Array(list) = lists[key].take() else {
            return Err(format!("Imported {key} must be an array."));
        };
        records.extend(list.into_iter().map(|record| (key, record)));
    }
    Ok(records)
}

pub(crate) enum Import {
    Conflicts(Vec<String>),
    Prepared {
        /// Imported presentations, themes and media by record key; the workspace keeps its other records.
        records: Vec<(&'static str, Value)>,
        /// The other keys to save.
        patch: serde_json::Map<String, Value>,
        warnings: Vec<String>,
        assets: Option<crate::workspace_import::Destination>,
    },
}

pub(crate) fn prepare_import(
    workspace_path: &Path,
    workspace: &WorkspaceDocument,
    archive_path: &Path,
    library_id: &str,
    playlist_id: Option<&str>,
    duplicate: Option<Duplicate>,
) -> Result<Import, String> {
    let mut archive = open(archive_path)?;
    let library_index = workspace["libraries"]
        .as_array()
        .and_then(|libraries| {
            libraries
                .iter()
                .position(|library| library["id"].as_str() == Some(library_id))
        })
        .ok_or("Selected destination library is missing.")?;
    let playlist_index = playlist_id
        .map(|id| {
            workspace["playlist"]
                .as_array()
                .and_then(|playlists| {
                    playlists.iter().position(|playlist| {
                        playlist["id"].as_str() == Some(id) && playlist["type"] != "folder"
                    })
                })
                .ok_or("Selected destination playlist is missing.")
        })
        .transpose()?;
    let mut taken = workspace
        .presentations()
        .iter()
        .filter_map(|item| item["id"].as_str().map(str::to_string))
        .collect::<Vec<_>>();
    let mut items: Vec<Value> = Vec::new();
    let mut documents = Vec::new();
    let mut conflicts = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (name, bytes) in &archive.documents {
        let mut item = decode_document(name, bytes)?;
        crate::settings::resolve_presentation_groups(&mut item, &workspace["groupSettings"], &[]);
        let title = title(&item, name);
        let matching_item = |candidate: &str| {
            let key = candidate.trim().to_lowercase();
            items.iter().position(|item| {
                item["title"]
                    .as_str()
                    .is_some_and(|title| title.trim().to_lowercase() == key)
            })
        };
        let staged = matching_item(&title);
        let existing = same_title(workspace, library_id, &title);
        if duplicate.is_none() {
            let key = title.trim().to_lowercase();
            if (!seen.insert(key.clone()) || existing.is_some())
                && !conflicts
                    .iter()
                    .any(|title: &String| title.trim().to_lowercase() == key)
            {
                conflicts.push(title);
                continue;
            }
        }
        let replacing = staged
            .and_then(|index| items[index]["id"].as_str().map(str::to_string))
            .or(existing);
        let (title, id) = match (replacing, duplicate) {
            (Some(id), Some(Duplicate::UseExisting)) => {
                documents.push((name.clone(), id));
                continue;
            }
            (Some(id), Some(Duplicate::Replace)) => (title, id),
            (existing, _) => {
                let title = if existing.is_some() {
                    unique_import_title(&title, |candidate| {
                        same_title(workspace, library_id, candidate).is_some()
                            || matching_item(candidate).is_some()
                    })
                } else {
                    title
                };
                let id = unique_id(
                    &safe_name(&title, "presentation"),
                    taken.iter().map(String::as_str),
                );
                (title, id)
            }
        };
        taken.push(id.clone());
        let slides = item["slides"]
            .as_array_mut()
            .filter(|slides| !slides.is_empty())
            .ok_or_else(|| format!("ProPresenter presentation has no slides: {name}"))?;
        for (index, slide) in slides.iter_mut().enumerate() {
            slide["id"] = json!(format!("slide-{}", index + 1));
        }
        item["id"] = json!(id);
        item["title"] = json!(title);
        item["libraryId"] = json!(library_id);
        documents.push((name.clone(), id));
        if let Some(index) = staged.filter(|_| duplicate == Some(Duplicate::Replace)) {
            items[index] = item;
        } else {
            items.push(item);
        }
    }
    if !conflicts.is_empty() {
        return Ok(Import::Conflicts(conflicts));
    }
    if items.is_empty() && archive.playlist.is_none() && playlist_index.is_none() {
        return Ok(Import::Prepared {
            records: Vec::new(),
            patch: Default::default(),
            warnings: Vec::new(),
            assets: None,
        });
    }
    let mut new_themes = content_themes::import_layouts_into(&mut items, workspace)?;
    let mut notices = Vec::new();
    if archive
        .documents
        .iter()
        .any(|(name, _)| !has_extension(Path::new(name), &["pro", "protheme"]))
    {
        notices.push("Legacy ProPresenter import preserves slide text and order. Original formatting, media and cues are omitted.".to_string());
    }
    let playlist = match archive.playlist.take() {
        Some(bytes) if propresenter_legacy::playlist_file(archive_path) => {
            let name = archive_path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or("Playlist name is invalid.")?;
            let (playlist, warnings) =
                propresenter_legacy::playlist(&bytes, name, &documents, workspace, library_id)?;
            notices.extend(warnings);
            vec![playlist]
        }
        Some(bytes) => playlists(&bytes, &documents, workspace)?,
        None => Vec::new(),
    };

    let source = archive_path
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let source_root = source
        .parent()
        .ok_or("ProPresenter source folder is required.")?;
    let (root, mut assets) = propresenter_assets::reserve_staging(workspace_path)?;
    let mut warnings = if archive.zip.is_some() {
        let mut extractor = Extractor {
            archive: &mut archive,
            root: root.clone(),
            extracted: HashMap::new(),
            warnings: Vec::new(),
        };
        for value in items.iter_mut().chain(new_themes.iter_mut()) {
            extractor.rewrite(value)?;
        }
        extractor.warnings
    } else {
        let mut capture = propresenter_assets::Capture::new(root.clone(), source_root);
        let content = json!({ "library": items, "themes": new_themes });
        capture.convert_stickers(&content, &["library", "themes"], &|_, _, _| {})?;
        for value in items.iter_mut().chain(new_themes.iter_mut()) {
            capture.rewrite(value, &source.display().to_string())?;
        }
        capture.copy_pending(&|_, _, _| {})?;
        capture.warnings
    };
    warnings.extend(notices);
    let mut media = Vec::new();
    for item in &items {
        media_items(item, &root, workspace, &mut media);
    }
    let mut patch = Value::Object(
        ["libraries", "playlist", "importWarnings"]
            .into_iter()
            .map(|key| (key.to_string(), workspace[key].clone()))
            .collect(),
    );
    for item in &items {
        list_in_library(workspace, &mut patch["libraries"], library_index, item)?;
    }
    if let Some(index) = playlist_index {
        let playlist = &mut patch["playlist"][index];
        let entries = playlist["items"]
            .as_array_mut()
            .ok_or("Playlist entries are invalid.")?;
        for (_, item_id) in &documents {
            let id = unique_presentation_entry_id(item_id, entries);
            entries.push(json!({"id": id, "type": "presentation", "itemId": item_id}));
        }
        playlist["itemIds"] = json!(entries
            .iter()
            .filter(|entry| entry["type"] == "presentation")
            .map(|entry| &entry["itemId"])
            .collect::<Vec<_>>());
    }
    patch["playlist"]
        .as_array_mut()
        .ok_or("Playlists are invalid.")?
        .extend(playlist);
    patch["importWarnings"]
        .as_array_mut()
        .ok_or("Import warnings are required.")?
        .extend(warnings.iter().map(|warning| json!(warning)));
    let mut records = json!({ "library": items, "themes": new_themes, "media": media });
    propresenter_assets::publish(workspace_path, &root, &mut assets, &mut records)?;
    let Value::Object(patch) = patch else {
        return Err("Workspace import patch is invalid.".into());
    };
    Ok(Import::Prepared {
        records: record_list(records)?,
        patch,
        warnings,
        assets: Some(assets),
    })
}
