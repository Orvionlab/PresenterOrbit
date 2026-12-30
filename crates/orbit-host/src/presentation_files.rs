//! File picker formats and conversion into library presentations.
use super::{
    content_themes, pptx_import,
    propresenter_archive::{self, Import},
    propresenter_assets, safe_name, set_playlist_entries, unique_id, unique_presentation_entry_id,
};
use crate::{
    workspace_import::{place, same_title, unique_import_title, Duplicate},
    Host,
};
use serde_json::{json, Value};
use std::{fs, io::Read, path::Path, process::Command};

const DOCUMENTS: &[&str] = &["pro", "probundle", "pro6", "pro6x", "pro6bundle"];
const PLAYLISTS: &[&str] = &["proplaylist", "pro6pl", "pro6plx"];
const THEMES: &[&str] = &["protheme", "pro6template", "pro6templatebundle"];
const TEXT: &[&str] = &["txt", "rtf", "md", "csv"];
const WORD: &[&str] = &["docx"];
const IMAGES: &[&str] = &[
    "gif", "jpg", "jpeg", "png", "bmp", "dib", "tif", "tiff", "wmf", "ras", "eps", "pcx", "pcd",
    "tga", "psd", "heic", "webp", "svg",
];
const VIDEOS: &[&str] = &[
    "avi", "mpg", "mpeg", "mov", "qt", "wmv", "mp4", "mxf", "flv", "m4v", "dv", "3gp", "3g2",
    "3gp2", "m2v", "mv4", "webm", "mkv",
];
pub(crate) const GROUPS: &[(&str, &[&str])] = &[
    ("Text", TEXT),
    ("Word", WORD),
    ("PDF", &["pdf"]),
    ("Images", IMAGES),
    ("Video", VIDEOS),
    (
        "PowerPoint",
        &["ppt", "pptx", "pptm", "potx", "pps", "ppsx", "ppsm"],
    ),
    ("ProPresenter presentations", DOCUMENTS),
    ("ProPresenter playlists", PLAYLISTS),
    ("ProPresenter themes and templates", THEMES),
    ("Lottie", &["json"]),
];

pub(crate) fn pro_presenter_extensions() -> Vec<&'static str> {
    [DOCUMENTS, PLAYLISTS, THEMES].concat()
}

pub(crate) fn is_text(path: &Path) -> bool {
    has_extension(path, TEXT) || has_extension(path, WORD)
}

pub(crate) fn extensions() -> Vec<&'static str> {
    GROUPS
        .iter()
        .flat_map(|(_, types)| types.iter().copied())
        .collect()
}

pub(crate) fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .is_some_and(|ext| extensions.iter().any(|kind| ext.eq_ignore_ascii_case(kind)))
}

pub(crate) fn read_text(path: &Path) -> Result<String, String> {
    if !has_extension(path, WORD) {
        return crate::local_text::read_text(path);
    }
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Invalid Word file: {e}"))?;
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .map_err(|e| e.to_string())?
        .take(16 * 1024 * 1024 + 1)
        .read_to_string(&mut xml)
        .map_err(|e| e.to_string())?;
    if xml.len() > 16 * 1024 * 1024 {
        return Err("Word document exceeds 16 MiB of XML.".into());
    }
    let doc = roxmltree::Document::parse(&xml).map_err(|e| e.to_string())?;
    if doc.root_element().tag_name().name() != "document" {
        return Err("Invalid Word document.".into());
    }
    let namespace = doc.root_element().tag_name().namespace();
    let mut paragraphs = Vec::new();
    for p in doc
        .descendants()
        .filter(|n| n.has_tag_name("p") && n.tag_name().namespace() == namespace)
    {
        let mut line = String::new();
        for n in p
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().namespace() == namespace)
        {
            match n.tag_name().name() {
                "t" => {
                    if let Some(text) = n.text() {
                        line.push_str(text)
                    }
                }
                "br" | "cr" => line.push('\n'),
                "tab" => line.push('\t'),
                _ => {}
            }
        }
        paragraphs.push(line);
    }
    Ok(paragraphs.join("\n\n"))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PowerPointOptions {
    pub mode: crate::PowerPointMode,
    pub resolution: (u32, u32),
}
pub(crate) struct ImportTarget<'a> {
    pub playlist_id: Option<&'a str>,
    pub powerpoint: Option<&'a PowerPointOptions>,
    pub progress: crate::external_presentation::SlideProgress,
}

pub(crate) fn prepare(
    app: &Host,
    path: &Path,
    workspace: &Value,
    source: &Path,
    library_id: &str,
    destination: ImportTarget<'_>,
    choice: Option<Duplicate>,
) -> Result<Import, String> {
    let ImportTarget {
        playlist_id,
        powerpoint,
        progress,
    } = destination;
    let size = powerpoint.map_or((1920, 1080), |options| options.resolution);
    let title = source
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or("Invalid presentation name.")?;
    let existing = same_title(workspace, library_id, title);
    let mut patch = serde_json::Map::new();
    let mut warnings = Vec::new();
    let mut assets = None;
    let (id, title, create) = match (existing, choice) {
        (Some(_), None) => return Ok(Import::Conflicts(vec![title.to_owned()])),
        (Some(id), Some(Duplicate::UseExisting)) => (id, title.to_owned(), false),
        (Some(id), Some(Duplicate::Replace)) => (id, title.to_owned(), true),
        _ => {
            let title = unique_import_title(title, |name| {
                same_title(workspace, library_id, name).is_some()
            });
            let id = unique_id(
                &safe_name(&title, "presentation"),
                workspace["library"]
                    .as_array()
                    .ok_or("Missing library.")?
                    .iter()
                    .filter_map(|v| v["id"].as_str()),
            );
            (id, title, true)
        }
    };
    if create {
        let (root, mut destination) = propresenter_assets::reserve_staging(path)?;
        let slides = if has_extension(source, &["pdf"]) {
            pdf_slides(source, &root)?
        } else if has_extension(source, crate::PowerPointMode::Presentation.extensions())
            && !powerpoint.is_some_and(|options| options.mode == crate::PowerPointMode::Images)
        {
            let (slides, report) = pptx_import::convert(source, &root, size, &*progress)?;
            warnings = report.0;
            slides
        } else if has_extension(source, crate::PowerPointMode::Images.extensions()) {
            let export = app
                .state::<crate::external_presentation::ExternalPresentationService>()
                .export_images(source, &root, size, progress)?;
            if powerpoint.is_some() {
                crate::powerpoint_import::validate_export(&root, &export)?;
            }
            export
                .slides
                .iter()
                .map(|slide| {
                    media_slide(
                        &slide.path,
                        "image",
                        &slide.notes,
                        (slide.width, slide.height),
                    )
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            vec![import_media(source, &root)?]
        };
        if slides.is_empty() {
            return Err("No slides found.".into());
        }
        let mut items = [json!({"id":id,"title":title,"libraryId":library_id,"slides":slides})];
        let mut data = json!({"library":workspace["library"],"libraries":workspace["libraries"],"themes":workspace["themes"],"media":workspace["media"]});
        content_themes::import_layouts(
            &mut items,
            data["themes"].as_array_mut().ok_or("Missing themes.")?,
        )?;
        let index = data["libraries"]
            .as_array()
            .and_then(|ls| ls.iter().position(|l| l["id"] == library_id))
            .ok_or("Missing library.")?;
        let [item] = items;
        let mut media = Vec::new();
        propresenter_archive::media_items(&item, &root, workspace, &mut media);
        place(&mut data, index, item)?;
        data["media"]
            .as_array_mut()
            .ok_or("Missing media.")?
            .extend(media);
        propresenter_assets::publish(path, &root, &mut destination, &mut data)?;
        assets = Some(destination);
        if let Value::Object(object) = data {
            patch = object;
        }
    }
    if let Some(playlist_id) = playlist_id {
        let mut playlists = workspace["playlist"].clone();
        let playlist = playlists
            .as_array_mut()
            .and_then(|ps| ps.iter_mut().find(|p| p["id"] == playlist_id))
            .and_then(Value::as_object_mut)
            .ok_or("Missing playlist.")?;
        let mut entries = playlist["items"]
            .as_array()
            .cloned()
            .ok_or("Missing playlist entries.")?;
        let entry = unique_presentation_entry_id(&id, &entries);
        entries.push(json!({"id":entry,"type":"presentation","itemId":id}));
        set_playlist_entries(playlist, entries)?;
        patch.insert("playlist".into(), playlists);
    }
    Ok(Import::Prepared {
        patch,
        warnings,
        assets,
    })
}

// Each converter appends its presentation entries. Move only those entries before committing
// the patch, so duplicate resolution and linking always use the same presentation IDs.
pub(crate) fn position_import(
    workspace: &Value,
    patch: &mut serde_json::Map<String, Value>,
    playlist_id: &str,
    placeholder_id: &str,
    after: Option<&str>,
) -> Result<String, String> {
    let previous = workspace["playlist"]
        .as_array()
        .and_then(|lists| lists.iter().find(|p| p["id"] == playlist_id))
        .and_then(|p| p["items"].as_array())
        .ok_or("Missing destination playlist.")?;
    let playlist = patch
        .get_mut("playlist")
        .and_then(Value::as_array_mut)
        .and_then(|lists| lists.iter_mut().find(|p| p["id"] == playlist_id))
        .and_then(Value::as_object_mut)
        .ok_or("Missing imported playlist.")?;
    let mut entries = playlist["items"]
        .as_array()
        .cloned()
        .ok_or("Missing playlist entries.")?;
    if entries.len() <= previous.len() {
        return Err("This file did not add any presentations to the playlist.".into());
    }
    let mut added = entries.split_off(previous.len()).into_iter();
    let target = entries
        .iter()
        .position(|e| e["id"] == placeholder_id && e["type"] == "placeholder")
        .ok_or("The selected placeholder is missing.")?;
    let linked = entries[target]["linkedItemId"]
        .as_str()
        .is_some_and(|s| !s.is_empty());
    let anchor = match after {
        None if !linked => {
            let first = added.next().ok_or("Missing presentation.")?;
            let item = first["itemId"].as_str().ok_or("Missing presentation ID.")?;
            entries[target]["linkedItemId"] = json!(item);
            if let Some(entry) = entries[target].as_object_mut() {
                entry.remove("arrangementId");
            }
            target
        }
        Some(id) if linked => entries
            .iter()
            .enumerate()
            .skip(target)
            .find(|(_, e)| e["id"] == id)
            .map(|(i, _)| i)
            .ok_or("The playlist insertion point is missing.")?,
        _ => return Err("The selected placeholder changed during import.".into()),
    };
    let last = anchor + added.len();
    entries.splice(anchor + 1..anchor + 1, added);
    let cursor = entries[last]["id"]
        .as_str()
        .ok_or("Missing playlist entry ID.")?
        .to_owned();
    set_playlist_entries(playlist, entries)?;
    Ok(cursor)
}

fn pdf_slides(source: &Path, root: &Path) -> Result<Vec<Value>, String> {
    const MAX_BYTES: u64 = 256 * 1024 * 1024;
    let mut bytes = Vec::new();
    fs::File::open(source)
        .and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("PDF exceeds 256 MiB.".into());
    }
    let mut slides = Vec::new();
    crate::chord_chart_pdf::for_each_pdf_page(
        &bytes,
        "PDF presentation",
        1000,
        |width, height| {
            let scale = (1920.0 / width).min(1080.0 / height);
            Ok((
                (width * scale).round().max(1.) as u32,
                (height * scale).round().max(1.) as u32,
            ))
        },
        |index, _, image| {
            let target = root.join(format!("page-{}.png", index + 1));
            image.save(&target).map_err(|e| e.to_string())?;
            slides.push(media_slide(&target, "image", "", image.dimensions())?);
            Ok(())
        },
    )?;
    Ok(slides)
}

fn media_slide(
    path: &Path,
    kind: &str,
    notes: &str,
    (width, height): (u32, u32),
) -> Result<Value, String> {
    let url = url::Url::from_file_path(path).map_err(|_| "Invalid media URL.")?;
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("Invalid media name.")?;
    Ok(
        json!({"id":uuid::Uuid::new_v4().to_string(),"content":"","notes":notes,"name":name,
        "width":width,"height":height,"background":"#000000","backgroundEnabled":true,
        "layers":[{"id":uuid::Uuid::new_v4().to_string(),"name":name,"type":"Shape","shape":"rectangle",
        "bounds":{"x":0,"y":0,"width":width,"height":height},"fillType":"media","fill":"Media",
        "sourcePath":path,"sourceUrl":url.as_str(),"mediaUrl":url.as_str(),"mediaType":kind,
        "mediaScale":"Scale to Fit","strokeEnabled":false}]}),
    )
}

fn import_media(source: &Path, root: &Path) -> Result<Value, String> {
    let video = has_extension(source, VIDEOS);
    let target = if crate::portable_bundle::bundle_asset_kind(source).is_some() {
        let target = root.join(source.file_name().ok_or("Invalid media name.")?);
        fs::copy(source, &target).map_err(|e| e.to_string())?;
        target
    } else if has_extension(source, &["dib"]) {
        let target = root.join("image.png");
        let file = fs::File::open(source).map_err(|e| e.to_string())?;
        let decoder =
            image::codecs::bmp::BmpDecoder::new_without_file_header(std::io::BufReader::new(file))
                .map_err(|e| e.to_string())?;
        image::DynamicImage::from_decoder(decoder)
            .and_then(|image| image.save(&target))
            .map_err(|e| e.to_string())?;
        target
    } else if has_extension(source, &["json"]) {
        let target = root.join("animation.png");
        lottie(source, &target)?;
        target
    } else {
        let target = root.join(if video { "video.mp4" } else { "image.png" });
        transcode(source, &target)?;
        target
    };
    crate::portable_bundle::validate_asset(&target)?;
    media_slide(
        &target,
        if video { "video" } else { "image" },
        "",
        (1920, 1080),
    )
}

/// Converts media to the format that the name of `target` asks for.
pub(crate) fn transcode(source: &Path, target: &Path) -> Result<(), String> {
    let mut command = if has_extension(source, &["eps", "wmf", "pcd"]) {
        let mut cmd = Command::new("magick");
        let mut first = source.as_os_str().to_owned();
        first.push("[0]");
        cmd.arg(first);
        cmd
    } else {
        let mut cmd = Command::new(ffmpeg_sidecar::paths::ffmpeg_path());
        cmd.args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(source);
        if has_extension(target, VIDEOS) {
            cmd.args([
                "-map",
                "0:v:0",
                "-map",
                "0:a:0?",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "pad=ceil(iw/2)*2:ceil(ih/2)*2",
                "-c:a",
                "aac",
            ]);
        } else if has_extension(target, &["wav"]) {
            cmd.args(["-map", "0:a:0", "-vn"]);
        } else {
            cmd.args(["-frames:v", "1"]);
        }
        cmd
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.arg(target).output().map_err(|e| {
        format!(
            "Cannot run {}: {e}",
            command.get_program().to_string_lossy()
        )
    })?;
    if !output.status.success() {
        return Err(format!(
            "Media conversion failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(())
}

fn lottie(source: &Path, target: &Path) -> Result<(), String> {
    use rasterlottie::{Animation, RenderConfig, Renderer};
    let mut text = String::new();
    fs::File::open(source)
        .and_then(|f| f.take(64 * 1024 * 1024 + 1).read_to_string(&mut text))
        .map_err(|e| e.to_string())?;
    if text.len() > 64 * 1024 * 1024 {
        return Err("Lottie file exceeds 64 MiB.".into());
    }
    let animation = Animation::from_json_str(&text).map_err(|e| e.to_string())?;
    let frames = (animation.out_point - animation.in_point).ceil() as u32;
    let (w, h) = (animation.width, animation.height);
    if animation.layers.is_empty()
        || !(1..=4096).contains(&w)
        || !(1..=4096).contains(&h)
        || !(1..=crate::native_render::MAX_ANIMATED_IMAGE_FRAMES).contains(&(frames as usize))
        || !(1.0..=120.0).contains(&animation.frame_rate)
        || u64::from(w) * u64::from(h) * u64::from(frames) > 128 * 1024 * 1024
    {
        return Err("Invalid Lottie animation or animation exceeds the frame budget.".into());
    }
    let renderer = Renderer::default();
    let prepared = renderer.prepare(&animation).map_err(|e| e.to_string())?;
    let file = fs::File::create(target).map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_animated(frames, 0).map_err(|e| e.to_string())?;
    encoder
        .set_frame_delay(100, (animation.frame_rate * 100.).round() as u16)
        .map_err(|e| e.to_string())?;
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    for index in 0..frames {
        let frame = prepared
            .render_frame(animation.in_point + index as f32, RenderConfig::default())
            .map_err(|e| e.to_string())?;
        writer
            .write_image_data(&frame.pixels)
            .map_err(|e| e.to_string())?;
    }
    writer.finish().map_err(|e| e.to_string())
}
