//! XML presentations, templates and playlists from ProPresenter 6.
use super::{presentation_files::has_extension, propresenter_proto};
use base64::{engine::general_purpose::STANDARD, Engine};
use roxmltree::{Document, Node};
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn playlist_file(path: &Path) -> bool {
    has_extension(path, &["pro6pl", "pro6plx"])
}

fn xml(bytes: &[u8]) -> Result<Document<'_>, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|e| format!("Invalid ProPresenter XML encoding: {e}"))?;
    Document::parse(text).map_err(|e| format!("Invalid ProPresenter XML: {e}"))
}

fn element_text(element: Node) -> Result<String, String> {
    for key in ["PlainText", "RTFData"] {
        if let Some(encoded) = element
            .children()
            .find(|n| n.attribute("rvXMLIvarName") == Some(key) || n.tag_name().name() == key)
            .and_then(|n| n.text())
            .filter(|s| !s.trim().is_empty())
        {
            let bytes = STANDARD
                .decode(encoded.split_whitespace().collect::<String>())
                .map_err(|e| format!("Invalid {key}: {e}"))?;
            return if key == "RTFData" {
                Ok(propresenter_proto::rtf_to_text(&bytes))
            } else {
                String::from_utf8(bytes).map_err(|e| e.to_string())
            };
        }
    }
    Ok(String::new())
}

fn bounds(element: Node) -> Result<Option<Value>, String> {
    let Some(rect) = element.children().find(|node| {
        node.has_tag_name("RVRect3D") && node.attribute("rvXMLIvarName") == Some("position")
    }) else {
        return Ok(None);
    };
    let invalid = "Invalid ProPresenter text position.";
    let parts = rect
        .text()
        .ok_or(invalid)?
        .trim()
        .trim_matches(['{', '}'])
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|v| !v.is_empty())
        .map(|v| v.parse::<f64>().map_err(|_| invalid))
        .collect::<Result<Vec<_>, _>>()?;
    match parts.as_slice() {
        [x, y, _, width, height]
            if parts.iter().all(|n| n.is_finite()) && *width > 0. && *height > 0. =>
        {
            Ok(Some(json!({"x":x,"y":y,"width":width,"height":height})))
        }
        _ => Err(invalid.into()),
    }
}

pub(super) fn presentation(bytes: &[u8], name: &str) -> Result<Value, String> {
    let doc = xml(bytes)?;
    let template = has_extension(Path::new(name), &["pro6template", "pro6templatebundle"]);
    let mut slides = Vec::new();
    let mut supported = false;
    for node in doc.descendants().filter(|n| {
        matches!(
            n.tag_name().name(),
            "RVDisplaySlide" | "RVSlide" | "RVTemplateSlide"
        )
    }) {
        let mut layers = Vec::new();
        let mut texts = Vec::new();
        for element in node
            .descendants()
            .filter(|n| n.has_tag_name("RVTextElement"))
        {
            let text = element_text(element)?;
            if let Some(position) = bounds(element)? {
                layers.push(json!({"id":format!("text-{}",layers.len()+1),"role":"slide-text","type":"Text","name":"Text","text":text,"bounds":position}));
            }
            texts.push(text);
        }
        supported |= texts.iter().any(|text| !text.trim().is_empty());
        let mut slide = if layers.len() == texts.len() && !layers.is_empty() {
            supported |= template;
            let mut slide = json!({"content":texts[0],"layers":layers});
            for key in ["width", "height"] {
                if let Some(size) = doc.root_element().attribute(key) {
                    let size = size
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite() && *n > 0.)
                        .ok_or("Invalid ProPresenter page size.")?;
                    slide[key] = json!(size);
                }
            }
            slide
        } else {
            let content = texts.join("\n");
            json!({"content":content,"layers":[{"id":"text","role":"slide-text","type":"Text","name":"Text","text":content,
                "bounds":{"x":96,"y":54,"width":1728,"height":972}}],"width":1920,"height":1080})
        };
        if let Some(label) = node.attribute("label").filter(|s| !s.is_empty()) {
            slide["name"] = json!(label);
        }
        slides.push(slide);
    }
    if !supported {
        return Err(format!("No supported text slides in {name}."));
    }
    Ok(json!({"slides":slides}))
}

pub(super) fn playlist(
    bytes: &[u8],
    name: &str,
    documents: &[(String, String)],
    workspace: &crate::workspace_document::WorkspaceDocument,
    library: &str,
) -> Result<(Value, Vec<String>), String> {
    let doc = xml(bytes)?;
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    for node in doc.descendants().filter(|n| {
        matches!(
            n.tag_name().name(),
            "RVPlaylistItem"
                | "RVPlaylistHeader"
                | "RVPlaylistCue"
                | "RVPlaylistPresentation"
                | "RVPlaylistElement"
        )
    }) {
        let path = node
            .attribute("location")
            .or_else(|| node.attribute("path"))
            .or_else(|| node.attribute("filePath"));
        let file = path.and_then(|s| s.rsplit(['/', '\\']).next());
        let title = node
            .attribute("name")
            .or_else(|| node.attribute("title"))
            .filter(|s| !s.is_empty())
            .or_else(|| file.and_then(|s| Path::new(s).file_stem()?.to_str()))
            .ok_or("Legacy playlist entry has no title or file.")?;
        let id = uuid::Uuid::new_v4().to_string();
        let entry =
            if node.has_tag_name("RVPlaylistHeader") || node.attribute("type") == Some("header") {
                json!({"id":id,"type":"header","title":title})
            } else {
                let matches = documents
                    .iter()
                    .filter(|(path, _)| {
                        let p = Path::new(path);
                        p.file_name()
                            .and_then(|s| s.to_str())
                            .is_some_and(|s| file.is_some_and(|f| s.eq_ignore_ascii_case(f)))
                            || p.file_stem()
                                .and_then(|s| s.to_str())
                                .is_some_and(|s| s.eq_ignore_ascii_case(title))
                    })
                    .collect::<Vec<_>>();
                let item = match matches.as_slice() {
                    [(_, id)] => Some(id.clone()),
                    [] => crate::workspace_import::same_title(workspace, library, title),
                    _ => return Err(format!("Ambiguous legacy playlist entry: {title}")),
                };
                if let Some(item) = item {
                    json!({"id":id,"type":"presentation","itemId":item})
                } else {
                    warnings.push(format!("Missing presentation in playlist: {title}"));
                    json!({"id":id,"type":"placeholder","title":title})
                }
            };
        entries.push(entry);
    }
    if entries.is_empty() {
        return Err("No supported ProPresenter playlist entries.".into());
    }
    let playlists = workspace["playlist"]
        .as_array()
        .ok_or("Missing playlists.")?;
    let title = super::unique_collection_title(name, playlists);
    let mut playlist = serde_json::Map::new();
    playlist.insert(
        "id".into(),
        json!(super::unique_collection_id("playlist", &title, playlists)),
    );
    playlist.insert("title".into(), json!(title));
    super::set_playlist_entries(&mut playlist, entries)?;
    Ok((Value::Object(playlist), warnings))
}
