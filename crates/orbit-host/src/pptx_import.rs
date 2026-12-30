//! Import of an editable `.pptx` deck as one new library presentation. Images
//! are copied into the workspace `Media` folder; everything that cannot be
//! represented is returned as an import report and stored in `importWarnings`.

use super::pptx_fonts;
use super::pptx_package::{child, children, parse, real, related, Package, Report, REL_NS};
use super::pptx_slide::{convert_slide, Deck, Media};
use super::propresenter_archive::media_items;
use super::{content_themes, read_workspace, safe_name, save_workspace, unique_id};
use crate::workspace_import::{place, same_title, Duplicate};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path};

const MAX_IMPORT_WARNINGS: usize = 64;
const PRESENTATION_PART: &str = "ppt/presentation.xml";

struct Outline {
    /// Slide parts in presentation order, each with the name of its section.
    slides: Vec<(String, Option<Section>)>,
    /// Slide size in EMU.
    width: f64,
    height: f64,
}

#[derive(Clone)]
struct Section {
    id: String,
    name: String,
}

fn presentation(package: &mut Package) -> Result<Outline, String> {
    let text = package.text(PRESENTATION_PART)?;
    let relationships = package.relationships(PRESENTATION_PART)?;
    let document = parse(&text)?;
    let find = |name: &str| {
        document
            .descendants()
            .find(|node| node.tag_name().name() == name)
    };
    let size = find("sldSz");
    let dimension = |name: &str| {
        size.and_then(|node| node.attribute(name))
            .and_then(real)
            .filter(|value| *value > 0.0)
            .ok_or("PowerPoint presentation has no valid slide size.".to_string())
    };
    let (width, height) = (dimension("cx")?, dimension("cy")?);
    let mut sections = HashMap::new();
    let lists = find("sectionLst")
        .into_iter()
        .flat_map(|list| children(list, "section"))
        .collect::<Vec<_>>();
    // One section for everything says nothing.
    for section in lists.iter().filter(|_| lists.len() > 1) {
        let (Some(id), Some(name)) = (section.attribute("id"), section.attribute("name")) else {
            continue;
        };
        for slide in section.descendants() {
            if let Some(slide) = slide.attribute("id").filter(|_| slide != *section) {
                sections.insert(
                    slide.to_string(),
                    Section {
                        id: id.trim_matches(['{', '}']).to_string(),
                        name: name.to_string(),
                    },
                );
            }
        }
    }
    let slides = find("sldIdLst")
        .map(|list| {
            list.children()
                .filter(|node| node.is_element())
                .map(|node| {
                    let part = node
                        .attribute((REL_NS, "id"))
                        .and_then(|id| relationships.get(id))
                        .map(|relationship| relationship.target.clone())
                        .ok_or("PowerPoint slide list references a missing slide.".to_string())?;
                    let section = node.attribute("id").and_then(|id| sections.get(id));
                    Ok((part, section.cloned()))
                })
                .collect::<Result<Vec<_>, String>>()
        })
        .transpose()?
        .unwrap_or_default();
    if slides.is_empty() {
        return Err("PowerPoint presentation has no slides.".into());
    }
    Ok(Outline {
        slides,
        width,
        height,
    })
}

/// Returns the saved workspace and the import report (also stored in the workspace).
/// Title the deck is imported under.
pub fn title(source: &Path) -> &str {
    source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("Presentation")
}

pub fn import(
    workspace_path: &Path,
    source: &Path,
    library_id: &str,
    duplicate: Duplicate,
) -> Result<(crate::workspace_document::WorkspaceDocument, Vec<String>), String> {
    let workspace = read_workspace(workspace_path)?;
    let library_index = workspace["libraries"]
        .as_array()
        .and_then(|libraries| {
            libraries
                .iter()
                .position(|library| library["id"].as_str() == Some(library_id))
        })
        .ok_or("Selected destination library is missing.")?;
    let taken = workspace["library"]
        .as_array()
        .ok_or("Library is invalid.")?
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect::<Vec<_>>();
    let mut title = title(source).to_string();
    let id = match (same_title(&workspace, library_id, &title), duplicate) {
        (Some(_), Duplicate::UseExisting) => {
            return Ok((
                crate::workspace::shared_workspace(workspace_path)?,
                Vec::new(),
            ))
        }
        (Some(existing), Duplicate::Replace) => existing,
        _ => {
            title = crate::workspace_import::unique_import_title(&title, |name| {
                same_title(&workspace, library_id, name).is_some()
            });
            unique_id(&safe_name(&title, "presentation"), taken.into_iter())
        }
    };

    let (root, mut destination) = super::propresenter_assets::reserve_staging(workspace_path)?;
    let (slides, report) = convert(source, &root, (1920, 1080), &|_, _| true)?;
    // Slide graphics live in theme layouts, as for every other imported presentation.
    let mut items =
        vec![json!({ "id": id, "title": title, "libraryId": library_id, "slides": slides })];
    let mut themes = workspace["themes"]
        .as_array()
        .cloned()
        .ok_or("Themes are invalid.")?;
    content_themes::import_layouts(&mut items, &mut themes)?;
    let mut patch = workspace.clone();
    patch["themes"] = json!(themes);
    let mut media = Vec::new();
    for item in items {
        media_items(&item, &root, &workspace, &mut media);
        place(&mut patch, library_index, item)?;
    }
    patch["media"]
        .as_array_mut()
        .ok_or("Media is invalid.")?
        .extend(media);
    let warnings = patch["importWarnings"]
        .as_array_mut()
        .ok_or("Import warnings are required.")?;
    for message in &report.0 {
        if warnings.len() < MAX_IMPORT_WARNINGS {
            warnings.push(json!(format!("library/{id}: {message}")));
        }
    }
    super::propresenter_assets::publish(workspace_path, &root, &mut destination, &mut patch)?;
    let saved = save_workspace(workspace_path, &patch)?;
    destination.commit();
    Ok((saved, report.0))
}

pub(super) fn convert(
    source: &Path,
    root: &Path,
    size: (u32, u32),
    progress: &dyn Fn(usize, usize) -> bool,
) -> Result<(Vec<Value>, Report), String> {
    let mut package = Package::open(source)?;
    let Outline {
        slides: parts,
        width,
        height,
    } = presentation(&mut package)?;
    let mut deck = Deck::new(width, height, size);
    deck.presentation = package.text(PRESENTATION_PART)?;
    let relationships = package.relationships(PRESENTATION_PART)?;
    if let Some(part) = related(&relationships, "/tableStyles") {
        deck.table_styles = Some(package.text(part)?);
    }
    let mut repeats = false;
    if let Some(part) = related(&relationships, "/presProps") {
        let text = package.text(part)?;
        let document = parse(&text)?;
        if let Some(show) = child(document.root_element(), "showPr") {
            deck.timings = !matches!(show.attribute("useTimings"), Some("0" | "false"));
            repeats = matches!(show.attribute("loop"), Some("1" | "true"))
                || child(show, "kiosk").is_some();
        }
    }
    let mut report = Report::default();
    let fonts = pptx_fonts::install(&mut package, PRESENTATION_PART, &mut report)?;
    let mut media = Media::new(root.to_owned(), fonts);
    if !progress(0, parts.len()) {
        return Err("PowerPoint import cancelled.".into());
    }
    let mut slides = parts
        .iter()
        .enumerate()
        .map(|(index, (part, section))| {
            let mut slide = convert_slide(
                &mut package,
                part,
                index + 1,
                &deck,
                &mut media,
                &mut report,
            )?;
            if let Some(section) = section {
                slide["groupId"] = json!(crate::output_arrangement::local_group_id(&section.id));
                slide["sectionId"] = json!(section.id);
                slide["groupName"] = json!(section.name);
            }
            if !progress(index + 1, parts.len()) {
                return Err("PowerPoint import cancelled.".to_string());
            }
            Ok(slide)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let last = slides.iter_mut().rfind(|slide| slide["disabled"] != true);
    if let Some(last) = last.filter(|last| repeats && last["completionTargetType"] == "NEXT") {
        last["completionTargetType"] = json!("FIRST");
    }
    Ok((slides, report))
}
