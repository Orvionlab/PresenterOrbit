use crate::bible::{format_reference, Passage, PassageRequest, Store};
use crate::native_render::NativeRenderRuntime;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{ops::Range, path::Path};
use uuid::Uuid;

const MAX_VERSES_PER_SLIDE: usize = 20;
/// The strip at the bottom of the slide that holds the reference when no theme text object does.
const BAND_TOP: f64 = 0.9;
const BAND_HEIGHT: f64 = 0.07;
const BAND_FONT_SIZE: f64 = 0.033;
const VERSE_NUMBER_SCALE: f64 = 0.6;
const MIN_FONT_PERCENT: u32 = 30;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    presentation_theme_id: String,
    /// One text object per translation. `None` takes the largest text object that is still free.
    text_layer_ids: Vec<Option<String>>,
    reference_layer_id: Option<String>,
    passage: PassageRequest,
    options: Options,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Destination {
    library_id: String,
    playlist_id: Option<String>,
    /// The playlist entry the presentation goes below. `None` puts it at the end.
    after_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    show_verse_numbers: bool,
    /// `None` puts as many whole verses on a slide as fit at the theme's font size.
    verses_per_slide: Option<usize>,
    show_translation: bool,
    reference_mode: ReferenceMode,
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum ReferenceMode {
    Verse,
    PassageEach,
    PassageLast,
    None,
}

/// The presentation as it would be created, and the passage index of the first verse on each slide.
pub fn preview(path: &Path, store: &Store, request: &Request) -> Result<Value, String> {
    let current = crate::workspace::shared_workspace(path)?;
    let (mut item, starts) = generate(&current, store, request)?;
    item["unsaved"] = json!(true);
    Ok(json!({"item": item, "starts": starts}))
}

pub fn create(
    path: &Path,
    store: &Store,
    request: &Request,
    destination: &Destination,
) -> Result<
    (
        crate::workspace_document::WorkspaceDocument,
        String,
        Option<String>,
    ),
    String,
> {
    let current = crate::workspace::shared_workspace(path)?;
    let (item, _) = generate(&current, store, request)?;
    let item_id = item["id"]
        .as_str()
        .ok_or("The scripture presentation has no ID.")?
        .to_string();
    let mut libraries = array(&current, "libraries")?;
    let library = libraries
        .iter_mut()
        .find(|entry| entry["id"].as_str() == Some(&destination.library_id))
        .ok_or("Choose an existing library for the scripture presentation.")?;
    library["itemIds"]
        .as_array_mut()
        .ok_or("Library itemIds must be an array.")?
        .push(json!(item_id));
    let mut playlist = array(&current, "playlist")?;
    let entry_id = add_to_playlist(&mut playlist, destination, &item_id)?;
    let saved = crate::workspace::save_with_records(
        path,
        current,
        vec![("library", item)],
        &json!({"libraries":libraries,
        "playlist":playlist,"lastUsedPresentationThemeId":request.presentation_theme_id}),
    )?;
    Ok((saved, item_id, entry_id))
}

fn generate(
    workspace: &crate::workspace_document::WorkspaceDocument,
    store: &Store,
    request: &Request,
) -> Result<(Value, Vec<usize>), String> {
    let layout = crate::workspace::content_themes::layout_in(
        &**workspace.collection("themes"),
        &request.presentation_theme_id,
    )
    .cloned()
    .ok_or("Choose an available scripture theme layout.")?;
    let text_layers = text_layers(&layout, request)?;
    let passage = store.passage(&request.passage)?;
    let (slides, starts) = generate_slides(&layout, &passage, request, &text_layers)?;
    let primary = passage
        .translations
        .first()
        .ok_or("Select at least one translation.")?;
    let item = json!({"id":Uuid::new_v4().to_string(),"title":passage.reference,"sourceType":"presenter-orbit","sourcePath":"",
        "bibleReference":{"bookKey":passage.book_id,"book":passage.book_name,
            "chapterStart":passage.chapter_start,"chapterEnd":passage.chapter_end,
            "verseStart":passage.verse_start,"verseEnd":passage.verse_end,
            "translation":primary.translation.abbreviation,
            "translations":passage.translations.iter().map(|entry| &entry.translation).collect::<Vec<_>>()},
        "slides":slides});
    Ok((item, starts))
}

/// The theme text object of each translation, with the automatic choices resolved.
fn text_layers(layout: &Value, request: &Request) -> Result<Vec<String>, String> {
    if request.text_layer_ids.is_empty()
        || request.text_layer_ids.len() != request.passage.translation_ids.len()
    {
        return Err("Map one distinct theme text object to each selected translation.".into());
    }
    let mut free = Vec::new();
    for layer in layout["layers"]
        .as_array()
        .ok_or("The scripture theme requires text objects.")?
    {
        if !layer.as_object().is_some_and(crate::scene::is_text_layer) {
            continue;
        }
        let id = layer["id"]
            .as_str()
            .ok_or("A scripture theme text object has no ID.")?;
        let area = dimension(&layer["bounds"], "width")? * dimension(&layer["bounds"], "height")?;
        free.push((id, area));
    }
    free.sort_by(|left, right| right.1.total_cmp(&left.1));
    for id in request
        .text_layer_ids
        .iter()
        .flatten()
        .chain(&request.reference_layer_id)
    {
        let index = free.iter().position(|(entry, _)| entry == id).ok_or(
            "Scripture text and reference mappings must use distinct existing theme text objects.",
        )?;
        free.remove(index);
    }
    let mut free = free.into_iter();
    request
        .text_layer_ids
        .iter()
        .map(|id| {
            id.clone()
                .or_else(|| free.next().map(|(id, _)| id.to_string()))
                .ok_or_else(|| {
                    "This theme layout has too few text objects for the selected translations."
                        .to_string()
                })
        })
        .collect()
}

/// A text object with the style it draws with.
struct TextBox {
    bounds: Value,
    style: Map<String, Value>,
    font_size: f64,
}

impl TextBox {
    fn new(layout: &Value, id: &str) -> Result<Self, String> {
        let layer = layout["layers"]
            .as_array()
            .and_then(|layers| layers.iter().find(|layer| layer["id"].as_str() == Some(id)))
            .ok_or("Mapped scripture text object is missing.")?;
        let mut style = layout["textStyle"].as_object().cloned().unwrap_or_default();
        if let Some(overrides) = layer["textStyle"].as_object() {
            style.extend(overrides.clone());
        }
        let font_size = style
            .get("fontSize")
            .and_then(Value::as_f64)
            .unwrap_or(90.0)
            .max(1.0);
        Ok(Self {
            bounds: layer["bounds"].clone(),
            style,
            font_size,
        })
    }

    fn fits(
        &self,
        text: &str,
        percent: u32,
        renderer: &mut NativeRenderRuntime,
    ) -> Result<bool, String> {
        if text.is_empty() {
            return Ok(true);
        }
        let option = |key: &str| self.style.get(key).and_then(Value::as_str);
        let text = crate::native_compositor::apply_capitalization(
            text,
            option("capitalization").unwrap_or("None"),
        );
        let text = crate::native_compositor::apply_line_transform(
            &text,
            option("lineTransform").unwrap_or("None"),
            option("lineTransformDelimiter"),
        );
        Ok(renderer.text_fits_box(
            &text,
            dimension(&self.bounds, "width")?.round() as usize,
            dimension(&self.bounds, "height")?.round() as usize,
            (self.font_size * f64::from(percent) / 100.0) as f32,
            &self.style,
        ))
    }

    /// The authored font size, or the largest smaller one at which the text fits.
    fn fitted_size(&self, text: &str, renderer: &mut NativeRenderRuntime) -> Result<f64, String> {
        for percent in (MIN_FONT_PERCENT..=100).rev().step_by(5) {
            if self.fits(text, percent, renderer)? {
                return Ok(self.font_size * f64::from(percent) / 100.0);
            }
        }
        Err("The scripture text does not fit the theme text object. Show fewer verses per slide or choose a layout with a larger text object.".into())
    }
}

fn generate_slides(
    layout: &Value,
    passage: &Passage,
    request: &Request,
    text_layers: &[String],
) -> Result<(Vec<Value>, Vec<usize>), String> {
    let count = passage
        .translations
        .first()
        .ok_or("Select at least one translation.")?
        .verses
        .len();
    if count == 0 || count > 500 {
        return Err("Select a passage containing 1–500 verses.".into());
    }
    let width = dimension(layout, "width")?;
    let height = dimension(layout, "height")?;
    let mut renderer = NativeRenderRuntime::new();
    let mut boxes = text_layers
        .iter()
        .map(|id| TextBox::new(layout, id))
        .collect::<Result<Vec<_>, _>>()?;
    let reference_box = match &request.reference_layer_id {
        Some(id) => TextBox::new(layout, id)?,
        None => {
            let mut style = boxes[0].style.clone();
            for key in [
                "textMarginLeft",
                "textMarginRight",
                "textMarginTop",
                "textMarginBottom",
            ] {
                style.insert(key.into(), json!(0));
            }
            style.insert("textVerticalAlign".into(), json!("middle"));
            style.insert("linkedTextEnabled".into(), json!(false));
            TextBox {
                bounds: json!({"x": width * 0.05, "y": height * BAND_TOP,
                    "width": width * 0.9, "height": height * BAND_HEIGHT}),
                style,
                font_size: height * BAND_FONT_SIZE,
            }
        }
    };
    let banded = request.reference_layer_id.is_none()
        && (0..count).any(|index| {
            !reference_text(passage, request, index..index + 1, index + 1 == count).is_empty()
        });
    let mut trimmed = vec![false; boxes.len()];
    if banded {
        let top = height * BAND_TOP;
        for (text_box, trimmed) in boxes.iter_mut().zip(&mut trimmed) {
            let y = text_box.bounds["y"]
                .as_f64()
                .ok_or("The scripture theme text object has no position.")?;
            if y < top && y + dimension(&text_box.bounds, "height")? > top {
                text_box.bounds["height"] = json!(top - y);
                *trimmed = true;
            }
        }
    }

    // Theme text objects without scripture still hold the example text of the theme.
    let unused = layout["layers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|layer| {
            layer.as_object().is_some_and(crate::scene::is_text_layer)
                && layer["textStyle"]["linkedTextEnabled"] != true
        })
        .filter_map(|layer| layer["id"].as_str())
        .filter(|id| {
            !text_layers.iter().any(|used| used == id)
                && request.reference_layer_id.as_deref() != Some(id)
        })
        .collect::<Vec<_>>();
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < count {
        let end = match request.options.verses_per_slide {
            Some(verses) if (1..=MAX_VERSES_PER_SLIDE).contains(&verses) => {
                (start + verses).min(count)
            }
            Some(_) => {
                return Err(format!(
                    "Choose 1 to {MAX_VERSES_PER_SLIDE} verses per slide."
                ))
            }
            None => {
                let mut end = start + 1;
                'grow: while end < count {
                    for (index, text_box) in boxes.iter().enumerate() {
                        let text = verse_text(passage, request, index, start..end + 1).0;
                        if !text_box.fits(&text, 100, &mut renderer)? {
                            break 'grow;
                        }
                    }
                    end += 1;
                }
                end
            }
        };
        ranges.push(start..end);
        start = end;
    }

    let mut slides = Vec::with_capacity(ranges.len());
    for (index, range) in ranges.iter().enumerate() {
        let mut overrides = unused
            .iter()
            .map(|id| (id.to_string(), json!({"text": ""})))
            .collect::<Map<_, _>>();
        let mut content = (String::new(), Value::Null);
        for (translation, text_box) in boxes.iter().enumerate() {
            let (text, numbers) = verse_text(passage, request, translation, range.clone());
            let size = text_box.fitted_size(&text, &mut renderer)?;
            let runs = number_runs(&text, &numbers, size);
            let mut layer =
                json!({"text":text,"textStyle":{"linkedTextEnabled":false,"fontSize":size}});
            if trimmed[translation] {
                layer["bounds"] = text_box.bounds.clone();
            }
            if translation == 0 {
                content = (text, runs);
            } else if runs.is_array() {
                layer["textRuns"] = runs;
            }
            overrides.insert(text_layers[translation].clone(), layer);
        }
        let reference = reference_text(passage, request, range.clone(), index + 1 == ranges.len());
        let reference_size = reference_box.fitted_size(&reference, &mut renderer)?;
        let mut layers = Vec::new();
        if let Some(id) = &request.reference_layer_id {
            overrides.insert(id.clone(), json!({"text":reference,"textStyle":{"linkedTextEnabled":false,"fontSize":reference_size}}));
        } else if !reference.is_empty() {
            let mut style = reference_box.style.clone();
            style.insert("fontSize".into(), json!(reference_size));
            layers.push(
                json!({"id":"scripture-reference","type":"Text","role":"custom","name":"Reference",
                "bounds":reference_box.bounds,"text":reference,"textStyle":style}),
            );
        }
        let mut slide = json!({"id":Uuid::new_v4().to_string(),"name":range_reference(passage, range.clone()),"label":index + 1,
            "content":content.0,"width":width,"height":height,
            "presentationThemeId":request.presentation_theme_id,
            "primaryTextLayerId":text_layers[0],"themeLayerOverrides":overrides,"layers":layers});
        if content.1.is_array() {
            slide["contentRuns"] = content.1;
        }
        slides.push(slide);
    }
    Ok((
        slides,
        ranges.into_iter().map(|range| range.start).collect(),
    ))
}

/// The verses of one translation and the byte ranges of their numbers.
fn verse_text(
    passage: &Passage,
    request: &Request,
    translation: usize,
    range: Range<usize>,
) -> (String, Vec<Range<usize>>) {
    let mut text = String::new();
    let mut numbers = Vec::new();
    for verse in &passage.translations[translation].verses[range] {
        if !text.is_empty() {
            text.push('\n');
        }
        if request.options.show_verse_numbers {
            let start = text.len();
            if passage.chapter_start == passage.chapter_end {
                text.push_str(&verse.verse.to_string());
            } else {
                text.push_str(&format!("{}:{}", verse.chapter, verse.verse));
            }
            numbers.push(start..text.len());
            text.push(' ');
        }
        text.push_str(&verse.text);
    }
    (text, numbers)
}

/// Text runs that draw the verse numbers smaller than the text, or null without numbers.
fn number_runs(text: &str, numbers: &[Range<usize>], font_size: f64) -> Value {
    if numbers.is_empty() {
        return Value::Null;
    }
    let mut runs = Vec::new();
    let mut end = 0;
    for number in numbers {
        if number.start > end {
            runs.push(json!({"text": text[end..number.start]}));
        }
        runs.push(json!({"text": text[number.clone()],
            "style": {"fontSize": (font_size * VERSE_NUMBER_SCALE).round()}}));
        end = number.end;
    }
    runs.push(json!({"text": text[end..]}));
    Value::Array(runs)
}

fn range_reference(passage: &Passage, range: Range<usize>) -> String {
    let verses = &passage.translations[0].verses;
    let (first, last) = (&verses[range.start], &verses[range.end - 1]);
    format_reference(
        &first.book_name,
        first.chapter,
        first.verse,
        last.chapter,
        last.verse,
    )
}

/// The reference, the translation names, and every license notice.
fn reference_text(passage: &Passage, request: &Request, range: Range<usize>, last: bool) -> String {
    let mode = request.options.reference_mode;
    let reference = match mode {
        ReferenceMode::Verse => range_reference(passage, range),
        ReferenceMode::PassageEach => passage.reference.clone(),
        ReferenceMode::PassageLast if last => passage.reference.clone(),
        _ => String::new(),
    };
    let names = passage
        .translations
        .iter()
        .map(|entry| entry.translation.abbreviation.as_str())
        .collect::<Vec<_>>()
        .join(" / ");
    let mut lines = Vec::new();
    match (reference.is_empty(), request.options.show_translation) {
        (false, true) => lines.push(format!("{reference} ({names})")),
        (false, false) => lines.push(reference),
        (true, true) if mode == ReferenceMode::None => lines.push(names),
        _ => {}
    }
    lines.extend(
        passage
            .translations
            .iter()
            .filter_map(|entry| entry.translation.license.notice.clone())
            .filter(|notice| !notice.is_empty()),
    );
    lines.join("\n")
}

fn dimension(layout: &Value, field: &str) -> Result<f64, String> {
    layout[field]
        .as_f64()
        .filter(|value| value.is_finite() && *value > 0.0)
        .ok_or_else(|| format!("The scripture theme requires a positive {field}."))
}

fn array(workspace: &impl crate::WorkspaceRead, field: &str) -> Result<Vec<Value>, String> {
    workspace[field]
        .as_array()
        .cloned()
        .ok_or_else(|| format!("Workspace {field} must be an array."))
}

fn add_to_playlist(
    playlists: &mut [Value],
    destination: &Destination,
    item_id: &str,
) -> Result<Option<String>, String> {
    let Some(id) = destination.playlist_id.as_deref() else {
        return Ok(None);
    };
    let playlist = playlists
        .iter_mut()
        .find(|entry| entry["id"].as_str() == Some(id) && entry["type"] != "folder")
        .ok_or("Choose an existing destination playlist, rather than a folder.")?;
    let entry_id = Uuid::new_v4().to_string();
    let entries = playlist["items"]
        .as_array_mut()
        .ok_or("Playlist entries must be an array.")?;
    let position = match &destination.after_id {
        Some(after) => entries
            .iter()
            .position(|entry| entry["id"] == *after)
            .map(|index| index + 1)
            .ok_or("Playlist anchor no longer exists.")?,
        None => entries.len(),
    };
    entries.insert(
        position,
        json!({"id":entry_id,"type":"presentation","itemId":item_id}),
    );
    let item_ids: Vec<Value> = entries
        .iter()
        .filter(|entry| entry["type"] == "presentation")
        .map(|entry| entry["itemId"].clone())
        .collect();
    playlist["itemIds"] = json!(item_ids);
    Ok(Some(entry_id))
}
