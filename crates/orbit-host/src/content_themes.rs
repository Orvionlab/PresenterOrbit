use std::collections::HashMap;

use serde_json::{json, Map, Value};

pub fn layout(document: &Map<String, Value>, assignment: &str) -> Option<Value> {
    layout_ref(document, assignment).cloned()
}

pub fn layout_ref<'a>(document: &'a Map<String, Value>, assignment: &str) -> Option<&'a Value> {
    layout_in(document.get("themes")?, assignment)
}

/// The themes of a workspace: its `themes` array, or its theme records.
pub trait ThemeList {
    fn themes(&self) -> impl Iterator<Item = &Value>;
}

impl ThemeList for Value {
    fn themes(&self) -> impl Iterator<Item = &Value> {
        self.as_array().into_iter().flatten()
    }
}

impl ThemeList for [std::sync::Arc<Value>] {
    fn themes(&self) -> impl Iterator<Item = &Value> {
        self.iter().map(|theme| &**theme)
    }
}

impl ThemeList for Vec<std::sync::Arc<Value>> {
    fn themes(&self) -> impl Iterator<Item = &Value> {
        self.as_slice().themes()
    }
}

pub fn layout_in<'a>(themes: &'a (impl ThemeList + ?Sized), assignment: &str) -> Option<&'a Value> {
    let (theme_id, slide_id) = assignment.split_once("::")?;
    themes
        .themes()
        .find(|theme| theme["id"].as_str() == Some(theme_id))?
        .get("slides")?
        .as_array()?
        .iter()
        .find(|slide| slide["id"].as_str() == Some(slide_id))
}

/// How many recently picked theme layouts the theme picker keeps.
pub const RECENT_LIMIT: usize = 3;

/// `picked` moved to the front of the recents, once, capped at [`RECENT_LIMIT`].
pub fn remember_recent(workspace: &mut Map<String, Value>, picked: &str) {
    let folder = |id: &str| id.split_once("::").map(|(theme, _)| theme.to_owned());
    let mut seen = std::collections::HashSet::from([folder(picked)]);
    let mut recents = vec![picked.to_string()];
    recents.extend(
        workspace
            .get("recentPresentationThemeIds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|id| seen.insert(folder(id)))
            .map(str::to_string),
    );
    recents.truncate(RECENT_LIMIT);
    workspace.insert("recentPresentationThemeIds".into(), json!(recents));
}

/// The canvas of a slide: its own dimensions, or those of the theme layout it follows.
pub(crate) fn canvas_size(slide: &Value, theme: Option<&Value>) -> Option<(f64, f64)> {
    let dimension = |key: &str| {
        slide
            .get(key)
            .or_else(|| theme?.get(key))?
            .as_f64()
            .filter(|value| value.is_finite() && *value > 0.0)
    };
    Some((dimension("width")?, dimension("height")?))
}

/// Text and object measurements in slide pixels, which scale with the canvas.
const LENGTHS: [&str; 22] = [
    "backgroundBlurAmount",
    "fontSize",
    "letterSpacing",
    "linesOnlyHeightOffset",
    "linesOnlyHorizontalOffset",
    "linesOnlyVerticalOffset",
    "linesOnlyWidthOffset",
    "shadowBlur",
    "shadowOffset",
    "strokeWidth",
    "textFirstLineIndent",
    "textLeftIndent",
    "textLineSpacing",
    "textMarginBottom",
    "textMarginLeft",
    "textMarginRight",
    "textMarginTop",
    "textMaximumLineHeight",
    "textMinimumLineHeight",
    "textParagraphSpacingAfter",
    "textParagraphSpacingBefore",
    "textRightIndent",
];

fn scale_number(value: &mut Value, scale: f64, offset: f64) {
    if let Some(number) = value.as_f64() {
        *value = json!(number * scale + offset);
    }
}

fn scale_lengths(value: &mut Value, scale: f64) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if LENGTHS.contains(&key.as_str()) {
                    scale_number(value, scale, 0.0);
                } else if matches!(key.as_str(), "textTabStops" | "textBarTabStops") {
                    for stop in value.as_array_mut().into_iter().flatten() {
                        if let Some(position) = stop.get_mut("position") {
                            scale_number(position, scale, 0.0);
                        }
                    }
                } else if key == "stroke" {
                    // A stroke is stored as a CSS border, such as `4px solid #ffffff`.
                    if let Some(width) = crate::native_compositor::leading_number(Some(value)) {
                        let css = value.as_str().unwrap_or_default();
                        let rest = css.trim_start_matches(|c: char| {
                            c.is_ascii_digit() || matches!(c, '.' | '-')
                        });
                        *value = json!(format!("{}{rest}", width * scale));
                    }
                } else {
                    scale_lengths(value, scale);
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                scale_lengths(value, scale);
            }
        }
        _ => {}
    }
}

/// Fits a theme layout in the middle of a canvas with other dimensions, with its proportions kept.
pub fn fit_layout(layout: &mut Value, (width, height): (f64, f64)) {
    let Some(source) = canvas_size(layout, None).filter(|source| *source != (width, height)) else {
        return;
    };
    let scale = (width / source.0).min(height / source.1);
    let offset = (
        (width - source.0 * scale) / 2.0,
        (height - source.1 * scale) / 2.0,
    );
    scale_lengths(layout, scale);
    let place = |point: &mut Value, offset: (f64, f64)| {
        for (key, offset) in [("x", offset.0), ("y", offset.1)] {
            if let Some(value) = point.get_mut(key) {
                scale_number(value, scale, offset);
            }
        }
    };
    let layers = layout.get_mut("layers").and_then(Value::as_array_mut);
    for layer in layers.into_iter().flatten() {
        if let Some(bounds) = layer.get_mut("bounds") {
            place(bounds, offset);
            for key in ["width", "height"] {
                if let Some(value) = bounds.get_mut(key) {
                    scale_number(value, scale, 0.0);
                }
            }
        }
        let offset = if layer["pathCoordinateSpace"] == "local" {
            (0.0, 0.0)
        } else {
            offset
        };
        let points = layer.get_mut("pathPoints").and_then(Value::as_array_mut);
        for point in points.into_iter().flatten() {
            place(point, offset);
            for handle in ["q0", "q1"] {
                if let Some(handle) = point.get_mut(handle) {
                    place(handle, offset);
                }
            }
        }
    }
    layout["width"] = json!(width);
    layout["height"] = json!(height);
}

pub fn assign(
    document: &Map<String, Value>,
    slide: &mut Value,
    assignment: &str,
) -> Result<(), String> {
    assign_with(
        document.get("themes").unwrap_or(&Value::Null),
        slide,
        assignment,
    )
}

pub fn assign_with(
    themes: &(impl ThemeList + ?Sized),
    slide: &mut Value,
    assignment: &str,
) -> Result<(), String> {
    let mut snapshot = layout_in(themes, assignment).cloned().ok_or_else(|| {
        format!(
            "Presentation theme '{assignment}' was not found. Choose an available theme layout."
        )
    })?;
    if let Some(size) = canvas_size(slide, slide.get("presentationThemeSnapshot")) {
        fit_layout(&mut snapshot, size);
    }
    let theme_id = assignment.split_once("::").unwrap().0;
    let theme = themes
        .themes()
        .find(|theme| theme["id"].as_str() == Some(theme_id))
        .ok_or_else(|| format!("Presentation theme '{theme_id}' was not found."))?;
    let name = format!(
        "{} / {}",
        theme["title"].as_str().unwrap_or(theme_id),
        snapshot["name"]
            .as_str()
            .unwrap_or(snapshot["id"].as_str().unwrap_or_default())
    );
    let object = slide
        .as_object_mut()
        .ok_or("Presentation slide must be an object.")?;
    if object.get("presentationThemeId").and_then(Value::as_str) != Some(assignment) {
        for key in [
            "themeLayerOverrides",
            "themeLayerOrder",
            "primaryTextLayerId",
        ] {
            object.remove(key);
        }
    }
    object.insert("presentationThemeId".into(), json!(assignment));
    object.insert("presentationThemeSnapshot".into(), snapshot);
    object.insert("presentationThemeName".into(), json!(name));
    Ok(())
}

/// Keeps the required theme assignment and text style, without the background and objects of the theme.
pub(crate) fn clear_visuals(slide: &mut Value) {
    if let Some(slide) = slide.as_object_mut() {
        slide.remove("background");
        slide.remove("backgroundEnabled");
    }
    if let Some(layout) = slide["presentationThemeSnapshot"].as_object_mut() {
        layout.remove("background");
        layout.remove("themeLayerOrder");
        layout.insert("backgroundEnabled".into(), json!(false));
        layout.insert("layers".into(), json!([]));
    }
}

/// A slide made by [`clear_visuals`], which has no theme visuals to pass on to a new slide.
fn is_media_slide(slide: &Value) -> bool {
    slide["mediaBackgroundId"].is_string()
        && slide["presentationThemeSnapshot"]["layers"]
            .as_array()
            .is_some_and(Vec::is_empty)
}

pub fn apply_insertion_theme(
    document: &Map<String, Value>,
    slides: &[Value],
    index: usize,
    slide: &mut Value,
) -> Result<(), String> {
    let before = &slides[..index.min(slides.len())];
    let after = &slides[before.len()..];
    let neighbor = before
        .iter()
        .rev()
        .chain(after)
        .find(|slide| !is_media_slide(slide))
        .or_else(|| before.last())
        .or_else(|| slides.first());
    if let Some(neighbor) = neighbor.filter(|slide| {
        slide["presentationThemeId"].is_string() && slide["presentationThemeSnapshot"].is_object()
    }) {
        for key in [
            "presentationThemeId",
            "presentationThemeSnapshot",
            "presentationThemeName",
        ] {
            if let Some(value) = neighbor.get(key) {
                slide[key] = value.clone();
            }
        }
        return Ok(());
    }
    let assignment = neighbor
        .and_then(|slide| slide.get("presentationThemeId"))
        .or_else(|| {
            if slides.is_empty() {
                document.get("lastUsedPresentationThemeId")
            } else {
                None
            }
        })
        .and_then(Value::as_str)
        .ok_or("Choose a theme layout before adding a slide.")?;
    assign(document, slide, assignment)
}

/// Refreshes the theme snapshots of the presentations of `next` against the stored `previous`, copying only the
/// presentations it checks and keeping the shared record of each one it leaves unchanged.
pub fn refresh_document(
    previous: &crate::workspace_document::WorkspaceDocument,
    next: &mut crate::workspace_document::WorkspaceDocument,
) -> Result<(), String> {
    let previous_themes = previous.collection("themes");
    let themes = next.collection("themes").clone();
    let themes_changed = !crate::workspace_document::same_records(previous_themes, &themes);
    let previous_items = by_id(previous.presentations().iter().map(|item| &**item));
    let mut last = None;
    for record in next.presentations_mut() {
        let old_item = record["id"]
            .as_str()
            .and_then(|id| previous_items.get(id))
            .copied();
        // An unchanged presentation only gains the snapshots its assigned slides lack.
        if old_item.is_some_and(|old| crate::workspace_document::same(old, record))
            && (!themes_changed || !lacks_snapshot(record))
        {
            continue;
        }
        let mut item = (**record).clone();
        refresh_item(&**previous_themes, &*themes, old_item, &mut item, &mut last)?;
        if item != **record {
            *record = std::sync::Arc::new(item);
        }
    }
    finish(&*themes, themes_changed, last, next.fields_mut());
    Ok(())
}

/// [`refresh_document`] for one presentation while the themes stay the same; `workspace` holds the remembered theme keys.
pub fn refresh_one(
    themes: &(impl ThemeList + ?Sized),
    previous_item: &Value,
    item: &mut Value,
    workspace: &mut Map<String, Value>,
) -> Result<(), String> {
    let mut last = None;
    refresh_item(themes, themes, Some(previous_item), item, &mut last)?;
    finish(themes, false, last, workspace);
    Ok(())
}

fn lacks_snapshot(item: &Value) -> bool {
    item["slides"].as_array().is_some_and(|slides| {
        slides.iter().any(|slide| {
            slide["presentationThemeId"].is_string()
                && slide.get("presentationThemeSnapshot").is_none()
        })
    })
}

fn by_id<'a>(items: impl Iterator<Item = &'a Value>) -> HashMap<&'a str, &'a Value> {
    items
        .filter_map(|item| Some((item["id"].as_str()?, item)))
        .collect()
}

fn refresh_item(
    previous_themes: &(impl ThemeList + ?Sized),
    themes: &(impl ThemeList + ?Sized),
    old_item: Option<&Value>,
    item: &mut Value,
    last: &mut Option<String>,
) -> Result<(), String> {
    let Some(slides) = item.get_mut("slides").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for slide in slides {
        let old = old_item
            .and_then(|item| item.get("slides"))
            .and_then(Value::as_array)
            .and_then(|slides| slides.iter().find(|old| old["id"] == slide["id"]));
        let changed = old
            .is_none_or(|old| old.get("presentationThemeId") != slide.get("presentationThemeId"));
        let assignment = slide
            .get("presentationThemeId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let Some(id) = assignment else {
            if changed {
                return Err("Every new slide requires a theme assignment.".into());
            }
            continue;
        };
        if !changed && slide.get("presentationThemeSnapshot").is_none() {
            if let Some(old) = old.filter(|old| old["presentationThemeSnapshot"].is_object()) {
                for key in ["presentationThemeSnapshot", "presentationThemeName"] {
                    if let Some(value) = old.get(key) {
                        slide[key] = value.clone();
                    }
                }
            } else if layout_in(previous_themes, &id).is_some() {
                assign_with(previous_themes, slide, &id)?;
            }
        }
        if changed {
            if !id.split_once("::").is_some_and(|(theme, layout)| {
                !theme.is_empty()
                    && !layout.is_empty()
                    && slide["presentationThemeSnapshot"]["id"] == layout
            }) {
                assign_with(themes, slide, &id)?;
            }
            if layout_in(themes, &id).is_some()
                && !crate::authoring::is_imported_layout_assignment(themes, &id)
            {
                *last = Some(id);
            }
        }
    }
    Ok(())
}

/// Remembers the last theme a refresh assigned, or picks a reusable one when the themes changed under the choice.
fn finish(
    themes: &(impl ThemeList + ?Sized),
    themes_changed: bool,
    last: Option<String>,
    next: &mut Map<String, Value>,
) {
    if let Some(id) = last {
        next.insert("lastUsedPresentationThemeId".into(), json!(id));
        remember_recent(next, &id);
    } else if themes_changed
        && next
            .get("lastUsedPresentationThemeId")
            .and_then(Value::as_str)
            .is_none_or(|id| {
                layout_in(themes, id).is_none()
                    || crate::authoring::is_imported_layout_assignment(themes, id)
            })
    {
        let first = crate::authoring::reusable_themes(themes).find_map(|theme| {
            Some(format!(
                "{}::{}",
                theme["id"].as_str()?,
                theme["slides"][0]["id"].as_str()?
            ))
        });
        next.insert("lastUsedPresentationThemeId".into(), json!(first));
    }
}

pub fn basic_countdown_timers() -> Vec<Value> {
    vec![json!({
        "id": "7bdebe74-0aa6-4665-8e31-98831ae5adc8",
        "name": "Segment Countdown",
        "durationSeconds": 300,
        "allowsOverrun": true,
    })]
}

fn imported_layout(slide: &Value) -> Value {
    let mut layout = Map::new();
    for key in [
        "id",
        "width",
        "height",
        "background",
        "backgroundEnabled",
        "textStyle",
        "layers",
        "themeLayerOrder",
    ] {
        if let Some(value) = slide.get(key) {
            layout.insert(key.into(), value.clone());
        }
    }
    layout.insert(
        "name".into(),
        json!(slide["name"]
            .as_str()
            .unwrap_or(slide["id"].as_str().unwrap_or("Slide"))),
    );
    Value::Object(layout)
}

fn imported_visual(slide: &Value) -> Value {
    let mut visual = imported_layout(slide);
    let object = visual.as_object_mut().unwrap();
    object.remove("id");
    object.remove("name");
    object.remove("themeLayerOrder");
    if let Some(layers) = object.get_mut("layers").and_then(Value::as_array_mut) {
        for layer in layers {
            if let Some(layer) = layer.as_object_mut() {
                layer.remove("id");
                layer.remove("name");
                if layer.get("type").and_then(Value::as_str) == Some("Text") {
                    layer.remove("text");
                }
            }
        }
    }
    visual
}

/// A native theme layout with its visual precomputed, so each slide compares against it
/// without rebuilding it.
struct NativeLayout {
    reference: Option<String>,
    source_slide_id: Option<Value>,
    visual: Value,
}

fn native_layouts(themes: &[Value]) -> Vec<NativeLayout> {
    themes
        .iter()
        .filter(|theme| theme["sourceType"] == "propresenter")
        .flat_map(|theme| {
            theme["slides"]
                .as_array()
                .into_iter()
                .flatten()
                .map(move |layout| NativeLayout {
                    reference: theme["id"]
                        .as_str()
                        .zip(layout["id"].as_str())
                        .map(|(theme, layout)| format!("{theme}::{layout}")),
                    source_slide_id: layout.get("sourceSlideId").cloned(),
                    visual: imported_visual(layout),
                })
        })
        .collect()
}

fn matching_imported_layout(slide: &Value, native: &[NativeLayout]) -> Option<String> {
    // Presentation files contain the applied graphics, not a theme reference.
    // Only restore a link when the decoded layout identifies one candidate.
    if !slide
        .get("layers")
        .and_then(Value::as_array)
        .is_some_and(|layers| !layers.is_empty())
    {
        return None;
    }
    let visual = imported_visual(slide);
    let matches = native
        .iter()
        .filter(|candidate| candidate.visual == visual)
        .collect::<Vec<_>>();
    let candidate = if matches.len() == 1 {
        matches.first().copied()
    } else {
        let identified = matches
            .into_iter()
            .filter(|candidate| {
                slide
                    .get("sourceSlideId")
                    .is_some_and(|id| candidate.source_slide_id.as_ref() == Some(id))
            })
            .collect::<Vec<_>>();
        (identified.len() == 1).then(|| identified[0])
    }?;
    candidate.reference.clone()
}

/// [`import_layouts`] against the themes of a workspace, answering with only the added themes.
pub(crate) fn import_layouts_into(
    items: &mut [Value],
    workspace: &crate::workspace_document::WorkspaceDocument,
) -> Result<Vec<Value>, String> {
    let stored = workspace.collection("themes");
    let mut themes: Vec<Value> = stored.iter().map(|theme| (**theme).clone()).collect();
    import_layouts(items, &mut themes)?;
    Ok(themes.split_off(stored.len()))
}

pub fn import_layouts(items: &mut [Value], themes: &mut Vec<Value>) -> Result<(), String> {
    // Themes added below are never native, so this set stays valid for every item.
    let native = native_layouts(themes);
    let mut imported = std::collections::HashMap::new();
    for item in items {
        let id = format!("imported-{}", uuid::Uuid::new_v4());
        let title = format!(
            "Imported {}",
            item["title"].as_str().unwrap_or("Presentation")
        );
        let Some(slides) = item.get_mut("slides").and_then(Value::as_array_mut) else {
            continue;
        };
        let mut assignments = Vec::with_capacity(slides.len());
        let mut layouts = Vec::new();
        for slide in slides.iter() {
            let slide_id = slide["id"]
                .as_str()
                .ok_or("Imported slide id is required.")?;
            let assignment = if let Some(assignment) = matching_imported_layout(slide, &native) {
                assignment
            } else {
                let visual = serde_json::to_string(&imported_visual(slide))
                    .map_err(|error| error.to_string())?;
                imported
                    .entry(visual)
                    .or_insert_with(|| {
                        layouts.push(imported_layout(slide));
                        format!("{id}::{slide_id}")
                    })
                    .clone()
            };
            assignments.push(assignment);
        }
        if !layouts.is_empty() {
            themes.push(json!({ "id": id, "title": title, "editable": true, "schemaVersion": 2, "sourceType": "presenter-orbit", "presentationOnly": true, "slides": layouts }));
        }
        // Moved, not cloned: cloning every theme per presentation is quadratic.
        let mut document = Map::new();
        document.insert("themes".into(), Value::Array(std::mem::take(themes)));
        for (slide, assignment) in slides.iter_mut().zip(assignments) {
            let source_layers = slide
                .get("layers")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let primary_source = slide["primaryTextLayerId"].as_str().map(str::to_string);
            let source_order = slide
                .get("themeLayerOrder")
                .and_then(Value::as_array)
                .cloned();
            assign(&document, slide, &assignment)?;
            let target_layers = slide["presentationThemeSnapshot"]["layers"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if let Some(order) = source_order {
                let order = order
                    .iter()
                    .map(|id| {
                        source_layers
                            .iter()
                            .position(|layer| layer.get("id") == Some(id))
                            .and_then(|index| target_layers.get(index))
                            .and_then(|layer| layer.get("id"))
                            .cloned()
                            .ok_or("Imported layer order refers to an unavailable object.")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                slide["themeLayerOrder"] = json!(order);
            }
            let mut overrides = Map::new();
            for (source, target) in source_layers.iter().zip(&target_layers) {
                if source["type"] == "Text" {
                    let target_id = target["id"]
                        .as_str()
                        .ok_or("Imported theme layer id is required.")?;
                    let primary = primary_source.as_deref().map_or_else(
                        || slide.get("primaryTextLayerId").is_none(),
                        |id| source["id"].as_str() == Some(id),
                    );
                    if primary {
                        slide["primaryTextLayerId"] = json!(target_id);
                    } else {
                        overrides.insert(target_id.into(), json!({"text": source["text"]}));
                    }
                }
            }
            if !overrides.is_empty() {
                slide["themeLayerOverrides"] = Value::Object(overrides);
            }
            // Imported visual objects now belong to their retained theme layout.
            for key in [
                "layers",
                "background",
                "backgroundEnabled",
                "textStyle",
                "width",
                "height",
            ] {
                slide.as_object_mut().unwrap().remove(key);
            }
        }
        if let Some(Value::Array(restored)) = document.remove("themes") {
            *themes = restored;
        }
    }
    Ok(())
}

pub fn compose_item(document: &Map<String, Value>, item: &Value) -> Value {
    compose_item_with(document.get("themes").unwrap_or(&Value::Null), item)
}

/// Like [`compose_item`], with only the workspace themes.
pub fn compose_item_with(themes: &Value, item: &Value) -> Value {
    let mut item = item.clone();
    if let Some(slides) = item.get_mut("slides").and_then(Value::as_array_mut) {
        for slide in slides {
            let theme = slide
                .get("presentationThemeSnapshot")
                .or_else(|| layout_in(themes, slide["presentationThemeId"].as_str()?))
                .cloned();
            *slide = crate::slide_composition::compose_slide(slide, theme);
        }
    }
    item
}
