//! Shared slide-editor composition and text commits. The renderer equivalents live in slide-composition.ts.
use serde_json::{json, Map, Value};

pub use crate::output_arrangement::{
    effective_slide_group, effective_slide_group_id, is_local_group, local_group_id,
    slide_group_id, NO_GROUP,
};
pub use crate::presentation_settings::slide_show_duration;
pub use crate::workspace::content_themes::fit_layout;
pub use crate::workspace::{reordered_slides, split_presentation_text};

const COMPLETION_FIELDS: [&str; 6] = [
    "completionAction",
    "completionTimeSeconds",
    "completionTargetCueId",
    "completionTargetType",
    "completionTargetInstanceId",
    "completionActionId",
];

/// The fields compared when a timer edit is saved or replayed.
pub fn read_completion(slide: &Value) -> Value {
    let mut fields = Map::new();
    for key in COMPLETION_FIELDS {
        if !slide[key].is_null() {
            fields.insert(key.to_string(), slide[key].clone());
        }
    }
    Value::Object(fields)
}

pub fn set_completion(slide: &mut Value, completion: &Value) {
    if let Some(object) = slide.as_object_mut() {
        for key in COMPLETION_FIELDS {
            object.remove(key);
        }
        for (key, value) in completion.as_object().into_iter().flatten() {
            object.insert(key.clone(), value.clone());
        }
    }
}

pub(crate) fn apply_slide_timer(
    item: &mut Value,
    operation: &Map<String, Value>,
) -> Result<(), String> {
    let expected = operation
        .get("expected")
        .and_then(Value::as_object)
        .filter(|ids| !ids.is_empty())
        .ok_or("Slide timer selection is required.")?;
    let timer = operation
        .get("completion")
        .filter(|timer| timer.is_object())
        .ok_or("Slide timer settings are required.")?;
    let removing = timer.as_object().is_some_and(Map::is_empty);
    if !removing {
        if timer["completionAction"] != "AFTER_TIME"
            || !matches!(
                timer["completionTargetType"].as_str(),
                Some("FIRST" | "NEXT" | "CUE" | "RANDOM")
            )
            || read_completion(timer) != *timer
            || timer.get("completionActionId").is_some()
        {
            return Err("Invalid slide timer settings.".into());
        }
        crate::native_automation::validate_slide_completion(timer)?;
        let cue = timer.get("completionTargetCueId");
        let instance = timer.get("completionTargetInstanceId");
        if timer["completionTargetType"] == "CUE" {
            if cue.is_some() == instance.is_some() {
                return Err("A slide timer needs one cue or instance target.".into());
            }
        } else if cue.is_some() || instance.is_some() {
            return Err("Unexpected slide timer target.".into());
        }
    }
    let slides = item["slides"]
        .as_array_mut()
        .ok_or("Presentation slides are required.")?;
    let mut indices = Vec::new();
    for (index, slide) in slides.iter().enumerate() {
        let Some(before) = slide["id"].as_str().and_then(|id| expected.get(id)) else {
            continue;
        };
        if read_completion(slide) != *before {
            return Err("Slide timer changed during editing.".into());
        }
        indices.push(index);
    }
    if indices.len() != expected.len() {
        return Err("Slide timer selection changed during editing.".into());
    }
    for index in indices {
        let slide = &mut slides[index];
        if !removing
            || slide["completionAction"]
                .as_str()
                .is_some_and(|action| action.ends_with("AFTER_TIME"))
        {
            set_completion(slide, timer);
        }
    }
    Ok(())
}

/// The arrangement `id` names in `item`, or "" (master order) when it no longer exists, as React's
/// `resolvePresentationArrangement` does. Imported data often keeps stale arrangement ids.
pub fn existing_arrangement_id<'a>(item: &Value, id: &'a str) -> &'a str {
    let exists = item["arrangements"].as_array().is_some_and(|arrangements| {
        arrangements
            .iter()
            .any(|arrangement| arrangement["id"].as_str() == Some(id))
    });
    if exists {
        id
    } else {
        ""
    }
}

/// Copies made by Add to share an origin. Explicit duplicates start a new one.
pub fn library_source_id(item: &Value) -> Result<&str, &'static str> {
    item.get("librarySourceId")
        .unwrap_or(&item["id"])
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .ok_or("Invalid library source ID.")
}

pub fn selected_arrangement_id(item: &Value) -> &str {
    existing_arrangement_id(item, item["selectedArrangementId"].as_str().unwrap_or(""))
}

pub use crate::workspace::preview_presentation_creation;

pub fn preview_slide_group(item: &mut Value, operation: &Value) -> Result<(), String> {
    crate::workspace::apply_presentation_slide_group(
        item,
        operation
            .as_object()
            .ok_or("Slide grouping must be an operation object.")?,
    )
}

pub fn preview_slide_split(
    slides: &mut Vec<Value>,
    slide_id: &str,
    new_id: &str,
    before: &str,
    after: &str,
) -> Result<(), String> {
    crate::workspace::split_presentation_slide(slides, slide_id, new_id, before, after)
}

pub fn preview_slide_shortcut(item: &mut Value, operation: &Value) -> Result<(), String> {
    crate::workspace::apply_slide_shortcut(
        item,
        operation
            .as_object()
            .ok_or("Slide shortcut must be an operation object.")?,
    )
}

/// The few keys a slide edit preview reads, copied out of the workspace.
fn document(workspace: &impl crate::WorkspaceRead, keys: &[&str]) -> Map<String, Value> {
    keys.iter()
        .filter(|key| !workspace[**key].is_null())
        .map(|key| (key.to_string(), workspace[*key].clone()))
        .collect()
}

pub fn preview_context_slide_edit(
    workspace: &impl crate::WorkspaceRead,
    item: &mut Value,
    operation: &Value,
) -> Result<(), String> {
    let operation = operation
        .as_object()
        .ok_or("Slide edit must be an operation object.")?;
    match operation.get("type").and_then(Value::as_str) {
        Some("setSlideTimer") => apply_slide_timer(item, operation),
        Some("setSlidesTheme") => crate::workspace::apply_presentation_slide_theme(
            &document(workspace, &["themes", "lastUsedPresentationThemeId"]),
            item,
            operation,
        ),
        Some("setSlideGroup" | "setLocalSlideGroup" | "ungroupSlide") => {
            crate::workspace::apply_presentation_slide_group(item, operation)
        }
        Some("pasteSlides") => {
            crate::workspace::apply_presentation_slide_paste(item, operation).map(drop)
        }
        Some("deleteSlides") => {
            crate::workspace::apply_presentation_slide_deletion(item, operation)
        }
        _ => Err("Unsupported slide menu operation.".into()),
    }
}

pub fn preview_blank_slide(
    workspace: &impl crate::WorkspaceRead,
    item: &mut Value,
    operation: &Value,
) -> Result<(), String> {
    crate::workspace::insert_blank_slide(
        &document(workspace, &["themes", "lastUsedPresentationThemeId"]),
        item,
        operation
            .as_object()
            .ok_or("Blank slide operation must be an object.")?,
    )?;
    Ok(())
}

/// Applies the media mutation to a draft using the same validation and slide assembly as saving.
pub fn preview_media_edit(
    workspace: &impl crate::WorkspaceRead,
    item: &mut Value,
    operation: &Value,
) -> Result<(), String> {
    crate::workspace::apply_presentation_media_edit(
        &document(workspace, &["media"]),
        item,
        operation
            .as_object()
            .ok_or("Presentation media operation must be an object.")?,
    )?;
    Ok(())
}

pub fn is_imported_layout_theme(theme: &Value) -> bool {
    theme["presentationOnly"] == true
        || (theme["sourceType"] == "presenter-orbit"
            && theme["id"]
                .as_str()
                .and_then(|id| id.strip_prefix("imported-"))
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok()))
}

pub fn reusable_themes(
    themes: &(impl crate::workspace::content_themes::ThemeList + ?Sized),
) -> impl Iterator<Item = &Value> {
    themes
        .themes()
        .filter(|theme| !is_imported_layout_theme(theme))
}

pub fn is_imported_layout_assignment(
    themes: &(impl crate::workspace::content_themes::ThemeList + ?Sized),
    assignment: &str,
) -> bool {
    let Some((theme_id, layout_id)) = assignment.split_once("::") else {
        return false;
    };
    themes.themes().any(|theme| {
        theme["id"] == theme_id
            && is_imported_layout_theme(theme)
            && theme["slides"]
                .as_array()
                .is_some_and(|slides| slides.iter().any(|slide| slide["id"] == layout_id))
    })
}

/// Validate and apply the same presentation setting used by workspace persistence.
pub fn patch_presentation_setting(
    item: &mut Value,
    field: &str,
    value: &Value,
) -> Result<(), String> {
    crate::presentation_settings::patch(item, field, value)
}

/// The colors the editor gives a new capture status fill; ProPresenter's import uses them too.
pub fn default_capture_status_colors() -> Value {
    json!({"idle":"#000000","recording":"#00aa00","finalizing":"#ffaa00","error":"#ff0000"})
}

pub fn slide_theme(workspace: &impl crate::WorkspaceRead, slide: &Value) -> Option<Value> {
    slide_theme_ref(workspace, slide).cloned()
}

pub fn slide_theme_ref<'a>(
    workspace: &'a impl crate::WorkspaceRead,
    slide: &'a Value,
) -> Option<&'a Value> {
    slide.get("presentationThemeSnapshot").or_else(|| {
        let assignment = slide["presentationThemeId"].as_str()?;
        crate::workspace::content_themes::layout_in(&workspace["themes"], assignment)
    })
}

pub(crate) fn slide_theme_from_document<'a>(
    themes: &'a (impl crate::workspace::content_themes::ThemeList + ?Sized),
    slide: &'a Value,
) -> Option<&'a Value> {
    slide.get("presentationThemeSnapshot").or_else(|| {
        let assignment = slide["presentationThemeId"].as_str()?;
        crate::workspace::content_themes::layout_in(themes, assignment)
    })
}

/// The canvas of a stored slide, which follows its theme layout until it has dimensions of its own.
pub fn slide_size(slide: &Value, theme: Option<&Value>) -> (f64, f64) {
    crate::workspace::content_themes::canvas_size(slide, theme).unwrap_or((1920.0, 1080.0))
}

pub fn compose(slide: &Value, theme: Option<Value>) -> Result<Value, String> {
    let mut result = crate::slide_composition::compose_slide(slide, theme);
    for (key, default) in [("width", 1920), ("height", 1080)] {
        if result[key].is_null() {
            result[key] = json!(default);
        }
    }
    let primary = result["primaryTextLayerId"].clone();
    for layer in result["layers"]
        .as_array_mut()
        .ok_or("The slide has no layer list.")?
    {
        layer
            .as_object_mut()
            .ok_or("Slide layers must be objects.")?
            .remove("usePresentationText");
        if layer["id"] == primary {
            layer["role"] = json!("primary");
        }
    }
    Ok(result)
}
pub fn with_content(slide: &Value, content: &str) -> Result<Value, String> {
    let mut next = with_raw_content(slide, content)?;
    let primary = next["primaryTextLayerId"].clone();
    if let Some(layers) = next["layers"].as_array_mut() {
        for layer in layers {
            if layer["id"] == primary {
                layer["text"] = json!(content);
            }
        }
    }
    Ok(next)
}

pub fn with_raw_content(slide: &Value, content: &str) -> Result<Value, String> {
    let mut next = slide.clone();
    crate::workspace::slide_text_edit::set_content(
        next.as_object_mut().ok_or("The slide must be an object.")?,
        content,
        false,
    );
    Ok(next)
}
fn is_linked_text(layer: &Value) -> bool {
    let style = &layer["textStyle"];
    style["linkedTextEnabled"] != false
        && style["linkedTextSource"]
            .as_str()
            .is_some_and(|source| source != "None")
}

/// The slide text goes with its deleted text box. Composition always gives the slide text to some text box, so a
/// remaining one becomes the slide text with its own words instead of losing them.
fn release_deleted_text(edited: &mut Value, inherited: &[Value]) -> Result<(), String> {
    let layers = edited["layers"].as_array().cloned().unwrap_or_default();
    if layers
        .iter()
        .any(|layer| layer["id"] == edited["primaryTextLayerId"])
    {
        return Ok(());
    }
    let next = layers
        .iter()
        .filter(|layer| {
            layer["type"]
                .as_str()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("text"))
                && !is_linked_text(layer)
                // A hidden theme layer is one deleted from this slide.
                && !(layer["hidden"] == true
                    && inherited.iter().any(|base| base["id"] == layer["id"]))
        })
        .min_by_key(|layer| layer["hidden"] == true);
    let fields = edited
        .as_object_mut()
        .ok_or("The edited slide must be an object.")?;
    fields.remove("contentRuns");
    fields.insert("content".into(), json!(""));
    if let Some(next) = next {
        fields.insert("primaryTextLayerId".into(), next["id"].clone());
        fields.insert(
            "content".into(),
            json!(next["text"].as_str().unwrap_or_default()),
        );
        if let Some(runs) = next.get("textRuns") {
            fields.insert("contentRuns".into(), runs.clone());
        }
    }
    Ok(())
}

pub fn store(source: &Value, edited: &Value, theme: Option<&Value>) -> Result<Value, String> {
    let inherited = theme
        .and_then(|theme| theme["layers"].as_array())
        .cloned()
        .unwrap_or_default();
    let mut edited = edited.clone();
    release_deleted_text(&mut edited, &inherited)?;
    let layers = edited["layers"].as_array().cloned().unwrap_or_default();
    let mut overrides = Map::new();
    for base in &inherited {
        let id = base["id"]
            .as_str()
            .ok_or("Theme layers must have an identity.")?;
        let Some(layer) = layers.iter().find(|layer| layer["id"] == id) else {
            overrides.insert(id.into(), json!({"hidden":true}));
            continue;
        };
        let mut patch = Map::new();
        for (key, value) in layer.as_object().ok_or("Slide layers must be objects.")? {
            if key == "id"
                || (matches!(key.as_str(), "text" | "textRuns")
                    && layer["id"] == edited["primaryTextLayerId"])
            {
                continue;
            }
            if key == "textStyle" {
                if let Some(style) = value.as_object() {
                    let style: Map<String, Value> = style
                        .iter()
                        .filter(|(name, value)| base["textStyle"].get(*name) != Some(*value))
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect();
                    if !style.is_empty() {
                        patch.insert(key.clone(), Value::Object(style));
                    }
                }
            } else if base.get(key) != Some(value) {
                patch.insert(key.clone(), value.clone());
            }
        }
        if !patch.is_empty() {
            overrides.insert(id.into(), Value::Object(patch));
        }
    }
    let mut result = source.clone();
    result
        .as_object_mut()
        .ok_or("The stored slide must be an object.")?
        .extend(
            edited
                .as_object()
                .ok_or("The edited slide must be an object.")?
                .clone(),
        );
    if let Some(result) = result.as_object_mut() {
        for key in [
            "contentRuns",
            "label",
            "labelColor",
            "mediaBackgroundId",
            "mediaBackgroundLabel",
            "mediaBackgroundOnly",
            "mediaBackgroundBehavior",
            "mediaBackgroundScale",
            "mediaBackgroundSettings",
        ] {
            if edited.get(key).is_none() {
                result.remove(key);
            }
        }
    }
    result["themeLayerOverrides"] = Value::Object(overrides);
    result["themeLayerOrder"] = json!(layers
        .iter()
        .map(|layer| layer["id"].clone())
        .collect::<Vec<_>>());
    let mut own = Vec::new();
    for layer in &layers {
        if inherited.iter().any(|base| base["id"] == layer["id"]) {
            continue;
        }
        let mut layer = layer.clone();
        let fields = layer
            .as_object_mut()
            .ok_or("Slide layers must be objects.")?;
        if fields.get("id") == edited.get("primaryTextLayerId") {
            fields.remove("textRuns");
        }
        own.push(layer);
    }
    result["layers"] = json!(own);
    let content = layers
        .iter()
        .find(|layer| layer["id"] == edited["primaryTextLayerId"])
        .and_then(|layer| layer["text"].as_str())
        .or_else(|| edited["content"].as_str())
        .unwrap_or("");
    if result["content"].as_str() != Some(content) {
        result = with_content(&result, content)?;
    }
    if let Some(theme) = theme {
        for key in [
            "background",
            "backgroundEnabled",
            "width",
            "height",
            "textStyle",
        ] {
            if source.get(key).is_none() && edited.get(key) == theme.get(key) {
                if let Some(result) = result.as_object_mut() {
                    result.remove(key);
                }
            }
        }
    }
    Ok(result)
}
const MAX_PARAGRAPHS: usize = 2000;

fn paragraphs(text: &str) -> Vec<&str> {
    // `\r\n`, `\n\r`, `\r` and `\n` all end a paragraph, as in the renderer's splitParagraphs.
    let mut result = Vec::new();
    let (mut start, bytes) = (0, text.as_bytes());
    let mut index = 0;
    while index < bytes.len() {
        if matches!(bytes[index], b'\r' | b'\n') {
            result.push(&text[start..index]);
            let pair = bytes
                .get(index + 1)
                .is_some_and(|next| matches!(next, b'\r' | b'\n') && *next != bytes[index]);
            index += if pair { 2 } else { 1 };
            start = index;
        } else {
            index += 1;
        }
    }
    result.push(&text[start..]);
    result
}

/// Carries the per-paragraph overrides of a text style over to edited text: unchanged paragraphs at both ends keep
/// their override and a changed middle takes the overrides of the paragraph it replaces. Port of the renderer's
/// `preservePresentationTextParagraphOverrides`.
pub fn preserve_paragraph_overrides(
    style: &Value,
    previous: &str,
    next: &str,
) -> Result<Value, String> {
    let Some(existing) = style["textParagraphStyles"]
        .as_array()
        .filter(|existing| !existing.is_empty())
    else {
        return Ok(style.clone());
    };
    let mut result = style.clone();
    result["textParagraphStyles"] = remap_paragraphs(existing, previous, next)?;
    Ok(result)
}
fn remap_paragraphs(existing: &[Value], previous: &str, next: &str) -> Result<Value, String> {
    if existing.len() > MAX_PARAGRAPHS {
        return Err("Too many paragraph style overrides.".into());
    }
    let previous = paragraphs(previous);
    let next: Vec<&str> = paragraphs(next).into_iter().take(MAX_PARAGRAPHS).collect();
    let at = |index: usize| existing.get(index).cloned().unwrap_or_else(|| json!({}));
    let limit = previous.len().min(next.len());
    let mut prefix = 0;
    while prefix < limit && previous[prefix] == next[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < previous.len() - prefix
        && suffix < next.len() - prefix
        && previous[previous.len() - suffix - 1] == next[next.len() - suffix - 1]
    {
        suffix += 1;
    }
    let mut mapped = vec![json!({}); next.len()];
    for (index, slot) in mapped.iter_mut().enumerate().take(prefix) {
        *slot = at(index);
    }
    let old_middle = previous.len() - prefix - suffix;
    let new_middle = next.len() - prefix - suffix;
    if new_middle > 0 && old_middle > 0 {
        for offset in 0..new_middle {
            mapped[prefix + offset] = at(prefix + offset.min(old_middle - 1));
        }
    } else if new_middle > 0 {
        let inherited = existing
            .get(prefix.saturating_sub(1))
            .or_else(|| existing.get(prefix + suffix))
            .cloned()
            .unwrap_or_else(|| json!({}));
        for offset in 0..new_middle {
            mapped[prefix + offset] = inherited.clone();
        }
    }
    for offset in 0..suffix {
        mapped[next.len() - suffix + offset] = at(previous.len() - suffix + offset);
    }
    Ok(Value::Array(mapped))
}

pub fn text_commit(slide: &Value, runs: Value, notes: bool) -> Result<Value, String> {
    let entries = runs.as_array().ok_or("Text runs must be an array.")?;
    let mut content = String::new();
    for run in entries {
        content.push_str(run["text"].as_str().ok_or("Text runs require text.")?);
    }
    let mut next = if notes {
        slide.clone()
    } else {
        with_content(slide, &content)?
    };
    if notes {
        if next["notesTextStyle"].is_object() {
            if let Some(ruler) = next["notesTextStyle"].get_mut("editorRuler") {
                *ruler = remap_paragraphs(
                    ruler.as_array().ok_or("Invalid note ruler.")?,
                    slide["notes"].as_str().unwrap_or(""),
                    &content,
                )?;
            }
            next["notesTextStyle"] = preserve_paragraph_overrides(
                &next["notesTextStyle"],
                slide["notes"].as_str().unwrap_or(""),
                &content,
            )?;
        }
        next["notes"] = json!(content);
        next["notesRuns"] = runs;
    } else {
        let styled = entries.iter().any(|run| run.get("style").is_some());
        if styled {
            next["contentRuns"] = runs.clone();
        } else {
            next.as_object_mut()
                .ok_or("The slide must be an object.")?
                .remove("contentRuns");
        }
        let primary = next["primaryTextLayerId"].clone();
        if let Some(layer) = next["layers"]
            .as_array_mut()
            .and_then(|layers| layers.iter_mut().find(|layer| layer["id"] == primary))
        {
            if styled {
                layer["textRuns"] = runs;
            } else {
                layer
                    .as_object_mut()
                    .ok_or("Slide layers must be objects.")?
                    .remove("textRuns");
            }
        }
    }
    Ok(next)
}
