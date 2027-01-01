use std::{
    collections::{HashMap, VecDeque},
    io::Cursor,
    sync::{Mutex, OnceLock},
};

use image::{DynamicImage, ImageFormat};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::super::Backend;
use super::{catalog, data, decode_segment, index as parse_index};

const DEFAULT_QUALITY: u32 = 400;
const MAX_QUALITY: u32 = 1920;

#[derive(Clone)]
pub(crate) struct ThumbnailResponse {
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ThumbnailType {
    Jpeg,
    Png,
    /// PNG for a picture with transparency, JPEG for any other.
    Transparent,
}

type ThumbnailKey = ([u8; 32], u32, ThumbnailType);
#[derive(Default)]
struct ThumbnailCache {
    entries: HashMap<ThumbnailKey, ThumbnailResponse>,
    bytes: usize,
    recent: VecDeque<ThumbnailKey>,
}
static THUMBNAILS: OnceLock<Mutex<ThumbnailCache>> = OnceLock::new();
const MAX_THUMBNAIL_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_THUMBNAIL_CACHE_ENTRIES: usize = 128;

fn cached_thumbnail(
    cache: &Mutex<ThumbnailCache>,
    key: ThumbnailKey,
    render: impl FnOnce() -> Result<ThumbnailResponse, String>,
) -> Result<ThumbnailResponse, String> {
    {
        let mut cache = cache
            .lock()
            .map_err(|_| "Thumbnail cache is unavailable.")?;
        if let Some(response) = cache.entries.get(&key).cloned() {
            cache.recent.retain(|entry| entry != &key);
            cache.recent.push_back(key);
            return Ok(response);
        }
    }
    let response = render()?;
    if response.body.len() <= MAX_THUMBNAIL_CACHE_BYTES {
        let mut cache = cache
            .lock()
            .map_err(|_| "Thumbnail cache is unavailable.")?;
        if !cache.entries.contains_key(&key) {
            while cache.entries.len() >= MAX_THUMBNAIL_CACHE_ENTRIES
                || cache.bytes + response.body.len() > MAX_THUMBNAIL_CACHE_BYTES
            {
                let oldest = cache
                    .recent
                    .pop_front()
                    .ok_or("Thumbnail cache order is inconsistent.")?;
                let removed = cache
                    .entries
                    .remove(&oldest)
                    .ok_or("Thumbnail cache entry is missing.")?;
                cache.bytes -= removed.body.len();
            }
            cache.bytes += response.body.len();
            cache.recent.push_back(key);
            cache.entries.insert(key, response.clone());
        }
    }
    Ok(response)
}

struct ThumbnailRequest {
    target: ImageTarget,
    quality: u32,
    thumbnail_type: ThumbnailType,
}

enum ImageTarget {
    Presentation(String, usize),
    Playlist(String, usize, usize),
    ActivePlaylist(usize, usize),
    Asset(&'static str, String),
    ThemeSlide(String, String),
}

pub(in super::super) fn handle(
    backend: &dyn Backend,
    target: &str,
    accept: Option<&str>,
) -> Result<ThumbnailResponse, String> {
    let request = parse_target(target, accept)?;
    let status = match &request.target {
        ImageTarget::Presentation(id, _) if matches!(id.as_str(), "active" | "focused") => {
            backend.full()?
        }
        ImageTarget::ActivePlaylist(..) => backend.full()?,
        _ => backend.catalog()?,
    };
    let (presentation, index) = match &request.target {
        ImageTarget::Presentation(id, index) => {
            let resolved = match id.as_str() {
                "active" => super::live_resolved(&status)?,
                "focused" => super::focused_resolved(&status)?,
                _ => catalog::resolve_presentation(&status, id)?,
            };
            (resolved, *index)
        }
        ImageTarget::Playlist(id, entry, index) => (
            catalog::resolve_playlist_presentation(&status, id, *entry)?,
            *index,
        ),
        ImageTarget::ActivePlaylist(entry, index) => {
            let id = status["livePlaylistId"]
                .as_str()
                .ok_or("There is no active playlist.")?;
            let selector = catalog::identity(id, "", 0)["uuid"]
                .as_str()
                .ok_or("Active playlist UUID is unavailable.")?
                .to_string();
            (
                catalog::resolve_playlist_presentation(&status, &selector, *entry)?,
                *index,
            )
        }
        ImageTarget::Asset(kind, selector) => {
            let id = asset_source(&status, kind, selector)?;
            let bytes = backend.asset_image(kind, &id)?;
            let decoded = image::load_from_memory(&bytes)
                .map_err(|_| "The native asset preview is invalid.")?;
            return encode_thumbnail(decoded, request.quality, request.thumbnail_type);
        }
        ImageTarget::ThemeSlide(theme, slide) => {
            let theme_id = asset_source(&status, "themes", theme)?;
            let source = status["modernCatalog"]["themes"]
                .as_array()
                .and_then(|themes| themes.iter().find(|entry| entry["id"] == theme_id))
                .ok_or("Theme is unavailable.")?;
            let slide_id = resolve_source(
                source["slides"]
                    .as_array()
                    .ok_or("Theme slides are unavailable.")?,
                slide,
                "name",
            )?;
            let bytes = backend.asset_image("themeSlide", &format!("{theme_id}::{slide_id}"))?;
            let decoded = image::load_from_memory(&bytes)
                .map_err(|_| "The native theme preview is invalid.")?;
            return encode_thumbnail(decoded, request.quality, request.thumbnail_type);
        }
    };
    let slide = presentation
        .slides
        .get(index)
        .ok_or("The thumbnail cue index is unavailable.")?;
    backend.slide_image(
        data::workspace_path(&status)?,
        &presentation.cue,
        slide,
        request.quality,
        request.thumbnail_type,
    )
}

pub(in super::super) fn slide_image(
    document: &crate::workspace_document::WorkspaceDocument,
    (workspace, revision): (&str, u64),
    general: &Value,
    cue: &Value,
    summary: &Value,
    quality: u32,
    kind: ThumbnailType,
) -> Result<ThumbnailResponse, String> {
    let key = (
        Sha256::digest(
            serde_json::to_vec(&(workspace, revision, general, cue, summary))
                .map_err(|error| error.to_string())?,
        )
        .into(),
        quality,
        kind,
    );
    cached_thumbnail(THUMBNAILS.get_or_init(Default::default), key, || {
        let frame = super::super::preview::render(
            document,
            general,
            cue,
            summary,
            quality,
            kind == ThumbnailType::Transparent,
        )?;
        frame_image(frame, quality, kind)
    })
}

pub(in super::super) fn frame_image(
    frame: crate::native_compositor::NativeFrame,
    quality: u32,
    kind: ThumbnailType,
) -> Result<ThumbnailResponse, String> {
    let mut pixels = frame.pixels;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let rgba = image::RgbaImage::from_raw(frame.width as u32, frame.height as u32, pixels)
        .ok_or("The preview frame size is invalid.")?;
    encode_thumbnail(DynamicImage::ImageRgba8(rgba), quality, kind)
}

type ImageQuery<'a> = HashMap<std::borrow::Cow<'a, str>, std::borrow::Cow<'a, str>>;

fn image_query(query: &str) -> Result<(ImageQuery<'_>, u32), String> {
    let query: ImageQuery = url::form_urlencoded::parse(query.as_bytes()).collect();
    let size = match query.get("size") {
        None => DEFAULT_QUALITY,
        Some(size) => size
            .parse()
            .ok()
            .filter(|size| (1..=MAX_QUALITY).contains(size))
            .ok_or_else(|| format!("The size must be between 1 and {MAX_QUALITY}."))?,
    };
    Ok((query, size))
}

/// The screen and size of a live picture request, with its first picture.
pub(in super::super::super) fn live_target(
    backend: &dyn Backend,
    query: &str,
) -> Result<(Vec<u8>, String, u32), String> {
    let (query, size) = image_query(query)?;
    let screen = query.get("id").ok_or("The id parameter is required.")?;
    let first = backend.output_image(screen, size)?;
    Ok((first.body, screen.to_string(), size))
}

/// An image for the browser page, named by the IDs of `/api/v1/status`:
/// `slide?presentation=&slide=`, or `media`, `props`, `stageLayouts` or `output` with `?id=`.
pub(in super::super::super) fn browser_image(
    backend: &dyn Backend,
    target: &str,
) -> Result<ThumbnailResponse, String> {
    let (kind, query) = target.split_once('?').unwrap_or((target, ""));
    let (query, size) = image_query(query)?;
    let required = |name: &str| {
        query
            .get(name)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("The {name} parameter is required."))
    };
    if kind == "output" {
        return backend.output_image(required("id")?, size);
    }
    let status = backend.catalog()?;
    match kind {
        "slide" => {
            let (presentation, slide) = (required("presentation")?, required("slide")?);
            let (library, source) = data::array(&status, "libraries")?
                .iter()
                .find_map(|library| {
                    let presentation = library["presentations"]
                        .as_array()?
                        .iter()
                        .find(|entry| entry["id"] == presentation.as_ref())?;
                    Some((library, presentation))
                })
                .ok_or("Presentation is unavailable.")?;
            let resolved = catalog::resolved_library_presentation(library, source)?;
            let slide = resolved
                .slides
                .iter()
                .find(|entry| entry["id"] == slide.as_ref())
                .ok_or("The slide is unavailable in this arrangement.")?;
            backend.slide_image(
                data::workspace_path(&status)?,
                &resolved.cue,
                slide,
                size,
                ThumbnailType::Transparent,
            )
        }
        "media" | "props" | "stageLayouts" => {
            let id = required("id")?;
            let source = (
                &status["workspacePath"],
                &status["workspaceRevision"],
                kind,
                id,
            );
            let key = (
                Sha256::digest(serde_json::to_vec(&source).map_err(|error| error.to_string())?)
                    .into(),
                size,
                ThumbnailType::Transparent,
            );
            cached_thumbnail(THUMBNAILS.get_or_init(Default::default), key, || {
                let decoded = image::load_from_memory(&backend.asset_image(kind, id)?)
                    .map_err(|_| "The native asset preview is invalid.")?;
                encode_thumbnail(decoded, size, ThumbnailType::Transparent)
            })
        }
        _ => Err("This kind of image is unavailable.".into()),
    }
}

fn parse_target(target: &str, accept: Option<&str>) -> Result<ThumbnailRequest, String> {
    if target.is_empty() || target.len() > 4096 || target.contains('#') || target.contains('\\') {
        return Err("A bounded thumbnail request target is required.".into());
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = path.strip_prefix('/').unwrap_or(path);
    let parts = path
        .split('/')
        .map(|segment| decode_segment(segment, "thumbnail"))
        .collect::<Result<Vec<_>, _>>()?;
    if parts
        .iter()
        .any(|part| part.is_empty() || part == "." || part == ".." || part.contains('/'))
    {
        return Err("Invalid thumbnail request path.".into());
    }
    let path = parts.iter().map(String::as_str).collect::<Vec<_>>();
    let image_target = match path.as_slice() {
        ["v1", "presentation", id, "thumbnail", index] => {
            ImageTarget::Presentation((*id).into(), parse_index(index, "thumbnail cue")?)
        }
        ["v1", "playlist", id, entry, "thumbnail", index] => ImageTarget::Playlist(
            (*id).into(),
            parse_index(entry, "thumbnail cue")?,
            parse_index(index, "thumbnail cue")?,
        ),
        ["v1", "playlist", "active", "presentation", entry, "thumbnail", index] => {
            ImageTarget::ActivePlaylist(
                parse_index(entry, "thumbnail cue")?,
                parse_index(index, "thumbnail cue")?,
            )
        }
        ["v1", "prop", id, "thumbnail"] => ImageTarget::Asset("props", (*id).into()),
        ["v1", "media", id, "thumbnail"] => ImageTarget::Asset("media", (*id).into()),
        ["v1", "mask", id, "thumbnail"] => ImageTarget::Asset("masks", (*id).into()),
        ["v1", "stage", "layout", id, "thumbnail"] => {
            ImageTarget::Asset("stageLayouts", (*id).into())
        }
        ["v1", "macro", id, "icon"] => ImageTarget::Asset("macros", (*id).into()),
        ["v1", "clear", "group", id, "icon"] => ImageTarget::Asset("clearGroups", (*id).into()),
        ["v1", "theme", id, "slides", slide, "thumbnail"] => {
            ImageTarget::ThemeSlide((*id).into(), (*slide).into())
        }
        _ => return Err("The thumbnail request path is invalid.".into()),
    };
    let mut quality = None;
    let mut thumbnail_type = None;
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match name.as_ref() {
            "quality" => {
                if quality.is_some() {
                    return Err("Duplicate quality parameter.".into());
                }
                let parsed = value
                    .parse::<u32>()
                    .map_err(|_| "The quality parameter must be an integer.")?;
                if !(1..=MAX_QUALITY).contains(&parsed) {
                    return Err(format!(
                        "The quality parameter must be between 1 and {MAX_QUALITY}."
                    ));
                }
                quality = Some(parsed);
            }
            "thumbnail_type" => {
                if thumbnail_type.is_some() {
                    return Err("Duplicate thumbnail_type parameter.".into());
                }
                thumbnail_type = Some(match value.as_ref() {
                    "jpeg" => ThumbnailType::Jpeg,
                    "png" => ThumbnailType::Png,
                    _ => return Err("thumbnail_type must be jpeg or png.".into()),
                });
            }
            _ => {}
        }
    }
    let icon = matches!(
        &image_target,
        ImageTarget::Asset("macros" | "clearGroups", _)
    );
    if icon && thumbnail_type == Some(ThumbnailType::Jpeg) {
        return Err("Icon images support PNG only.".into());
    }
    let thumbnail_type = match thumbnail_type {
        _ if icon => ThumbnailType::Png,
        Some(thumbnail_type) => thumbnail_type,
        None => negotiate_thumbnail_type(accept)?,
    };
    Ok(ThumbnailRequest {
        target: image_target,
        quality: quality.unwrap_or(DEFAULT_QUALITY),
        thumbnail_type,
    })
}

fn asset_source(status: &serde_json::Value, kind: &str, selector: &str) -> Result<String, String> {
    resolve_source(
        status["modernCatalog"][kind]
            .as_array()
            .ok_or("The preview catalog is unavailable.")?,
        selector,
        "title",
    )
}

fn resolve_source(
    entries: &[serde_json::Value],
    selector: &str,
    name: &str,
) -> Result<String, String> {
    let found = entries
        .iter()
        .enumerate()
        .filter(|(index, entry)| {
            entry["id"].as_str().is_some_and(|id| {
                catalog::matches_id(id, entry[name].as_str().unwrap_or(""), *index, selector)
            })
        })
        .collect::<Vec<_>>();
    let [(_, entry)] = found.as_slice() else {
        return Err("The preview identity must match exactly one asset.".into());
    };
    Ok(entry["id"]
        .as_str()
        .ok_or("The preview identity is invalid.")?
        .into())
}

fn negotiate_thumbnail_type(accept: Option<&str>) -> Result<ThumbnailType, String> {
    let Some(accept) = accept else {
        return Ok(ThumbnailType::Jpeg);
    };
    let mut jpeg = (0_u8, 0.0_f64);
    let mut png = (0_u8, 0.0_f64);
    let mut recognized = false;
    for range in accept.split(',') {
        let mut sections = range.trim().split(';');
        let media = sections
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let (kind, subtype) = media
            .split_once('/')
            .ok_or("The Accept header contains an invalid media range.")?;
        if kind.is_empty() || subtype.is_empty() || subtype.contains('/') {
            return Err("The Accept header contains an invalid media range.".into());
        }
        let mut quality = 1.0_f64;
        let mut quality_seen = false;
        for parameter in sections {
            let Some((name, value)) = parameter.trim().split_once('=') else {
                continue;
            };
            if name.trim().eq_ignore_ascii_case("q") {
                if quality_seen {
                    return Err("The Accept header contains a duplicate quality value.".into());
                }
                quality_seen = true;
                quality = value
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|quality| quality.is_finite() && (0.0..=1.0).contains(quality))
                    .ok_or("The Accept quality value must be between 0 and 1.")?;
            }
        }
        let (specificity, matches_jpeg, matches_png) = match (kind, subtype) {
            ("*", "*") => (0, true, true),
            ("image", "*") => (1, true, true),
            ("image", "jpeg") => (2, true, false),
            ("image", "png") => (2, false, true),
            _ => continue,
        };
        recognized = true;
        for (candidate, matches) in [(&mut jpeg, matches_jpeg), (&mut png, matches_png)] {
            if matches
                && (specificity > candidate.0
                    || (specificity == candidate.0 && quality > candidate.1))
            {
                *candidate = (specificity, quality);
            }
        }
    }
    if !recognized || (jpeg.1 == 0.0 && png.1 == 0.0) {
        return Err("The Accept header does not allow JPEG or PNG.".into());
    }
    Ok(if png.1 > jpeg.1 {
        ThumbnailType::Png
    } else {
        ThumbnailType::Jpeg
    })
}

fn encode_thumbnail(
    image: DynamicImage,
    quality: u32,
    thumbnail_type: ThumbnailType,
) -> Result<ThumbnailResponse, String> {
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return Err("The slide renderer returned an empty image.".into());
    }
    let longest = width.max(height);
    let output_width = ((u64::from(width) * u64::from(quality) + u64::from(longest) / 2)
        / u64::from(longest))
    .max(1) as u32;
    let output_height = ((u64::from(height) * u64::from(quality) + u64::from(longest) / 2)
        / u64::from(longest))
    .max(1) as u32;
    let resized = if longest == quality {
        image
    } else {
        image.resize_exact(
            output_width,
            output_height,
            image::imageops::FilterType::Lanczos3,
        )
    };
    let mut body = Vec::new();
    let png = match thumbnail_type {
        ThumbnailType::Jpeg => false,
        ThumbnailType::Png => true,
        ThumbnailType::Transparent => {
            resized.color().has_alpha() && resized.to_rgba8().pixels().any(|pixel| pixel[3] < 255)
        }
    };
    let content_type = match png {
        false => {
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut body, 85)
                .encode_image(&resized.to_rgb8())
                .map_err(|_| "The thumbnail could not be encoded as JPEG.")?;
            "image/jpeg"
        }
        true => {
            resized
                .write_to(&mut Cursor::new(&mut body), ImageFormat::Png)
                .map_err(|_| "The thumbnail could not be encoded as PNG.")?;
            "image/png"
        }
    };
    Ok(ThumbnailResponse { content_type, body })
}
