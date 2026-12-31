//! The build order of a slide: every object, or part of its text, that appears or disappears.
use orbit_host::native_transitions::CUT_ID;
use serde_json::{json, Value};

pub const ON_CLICK: &str = "on-click";
pub const WITH_PREVIOUS: &str = "with-previous";
pub const AFTER_PREVIOUS: &str = "after-previous";
pub const WITH_SLIDE: &str = "with-slide";
pub const ORDER_INVALID: &str = "build.orderInvalid";

/// The builds of one object, in the order in which they can run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    In,
    /// A position in the text reveal's children.
    Part(usize),
    Out,
}

/// One row of the build order.
#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub layer: usize,
    pub slot: Slot,
    pub start: &'static str,
    pub delay: f64,
}

fn step(build: &Value) -> Option<u64> {
    build["step"]
        .as_f64()
        .filter(|step| step.fract() == 0. && (0. ..=9_007_199_254_740_991.).contains(step))
        .map(|step| step as u64)
}

fn parts_of(layer: &Value) -> &[Value] {
    layer["textReveal"]["children"]
        .as_array()
        .map_or(&[], Vec::as_slice)
}

fn slots(layer: &Value) -> impl Iterator<Item = (Slot, &Value)> {
    std::iter::once((Slot::In, &layer["build"]))
        .chain(
            parts_of(layer)
                .iter()
                .enumerate()
                .map(|(index, part)| (Slot::Part(index), part)),
        )
        .chain([(Slot::Out, &layer["buildOut"])])
        .filter(|(_, build)| build.is_object())
}

fn built_together(slide: &Value, first: usize, second: usize) -> bool {
    let group = |layer: usize| slide["layers"][layer]["buildGroup"].as_str();
    first == second || group(first).is_some() && group(first) == group(second)
}

/// The object and those that appear and disappear with it, such as the cells of a table.
pub fn members(slide: &Value, layer: usize) -> Vec<usize> {
    let count = slide["layers"].as_array().map_or(0, Vec::len);
    (0..count)
        .filter(|other| built_together(slide, layer, *other))
        .collect()
}

/// The objects that a row of the build order animates. Text parts belong to one object.
pub fn layers_of(slide: &Value, layer: usize, slot: Slot) -> Vec<usize> {
    match slot {
        Slot::Part(_) => vec![layer],
        _ => members(slide, layer),
    }
}

fn build_mut(slide: &mut Value, layer: usize, slot: Slot) -> &mut Value {
    let layer = &mut slide["layers"][layer];
    match slot {
        Slot::In => &mut layer["build"],
        Slot::Part(index) => &mut layer["textReveal"]["children"][index],
        Slot::Out => &mut layer["buildOut"],
    }
}

fn entry(layer: &Value, index: usize, slot: Slot, build: &Value) -> Entry {
    Entry {
        id: format!("{}/{slot:?}", layer["id"].as_str().unwrap_or("")),
        layer: index,
        slot,
        start: match build["start"].as_str() {
            Some(AFTER_PREVIOUS) => AFTER_PREVIOUS,
            Some(WITH_PREVIOUS) => WITH_PREVIOUS,
            Some(WITH_SLIDE) => WITH_SLIDE,
            _ => ON_CLICK,
        },
        delay: build["delaySeconds"].as_f64().unwrap_or(0.),
    }
}

/// The builds of a slide in running order. Builds that share a step run with the first one.
pub fn order(slide: &Value) -> Vec<Entry> {
    let mut rows: Vec<(u64, Entry)> = Vec::new();
    for (index, layer) in slide["layers"].as_array().into_iter().flatten().enumerate() {
        for (slot, build) in slots(layer) {
            let listed = !matches!(slot, Slot::Part(_))
                && rows.iter().any(|(_, entry)| {
                    entry.slot == slot && built_together(slide, entry.layer, index)
                });
            if let Some(step) = step(build).filter(|_| !listed) {
                rows.push((step, entry(layer, index, slot, build)));
            }
        }
    }
    rows.sort_by_key(|(step, entry)| {
        let rank = match entry.start {
            WITH_PREVIOUS => 2,
            AFTER_PREVIOUS => 1,
            _ => 0,
        };
        (*step, rank)
    });
    let mut previous = 0;
    rows.into_iter()
        .map(|(step, mut entry)| {
            if step == 0 {
                entry.start = WITH_SLIDE;
            } else if step == previous {
                entry.start = WITH_PREVIOUS;
            } else if entry.start != AFTER_PREVIOUS {
                entry.start = ON_CLICK;
            }
            previous = step;
            entry
        })
        .collect()
}

/// Whether every object appears before its text parts, and those before it disappears.
fn runs_forward(slide: &Value) -> bool {
    slide["layers"]
        .as_array()
        .into_iter()
        .flatten()
        .all(|layer| {
            slots(layer)
                .filter_map(|(_, build)| step(build))
                .is_sorted()
        })
}

fn write(slide: &Value, mut order: Vec<Entry>) -> Result<Value, String> {
    let mut next = slide.clone();
    order.sort_by_key(|entry| entry.start != WITH_SLIDE);
    let mut step = 0;
    for entry in &order {
        let start = match entry.start {
            ON_CLICK | AFTER_PREVIOUS => {
                step += 1;
                entry.start
            }
            _ if step == 0 => WITH_SLIDE,
            _ => WITH_PREVIOUS,
        };
        for index in layers_of(slide, entry.layer, entry.slot) {
            let layer = &slide["layers"][index];
            // A cell whose first paragraphs are on the slide from the start has no step.
            let shown = entry.slot == Slot::In
                && layer["textReveal"]["fromIndex"].as_u64().unwrap_or(0) > 0;
            let built = slots(layer).any(|(slot, _)| slot == entry.slot);
            if index != entry.layer && (shown || !built) {
                continue;
            }
            let build = build_mut(&mut next, index, entry.slot);
            build["step"] = json!(step);
            build["start"] = json!(start);
            build["delaySeconds"] = super::editing::numeric(entry.delay);
        }
    }
    // An imported order that already runs backwards stays editable.
    if runs_forward(slide) && !runs_forward(&next) {
        return Err(ORDER_INVALID.into());
    }
    Ok(next)
}

/// Gives the builds of an object that have no step yet a place in the order.
fn place(slide: &Value, index: usize) -> Result<Value, String> {
    let mut order = order(slide);
    let layer = &slide["layers"][index];
    let from = layer["textReveal"]["fromIndex"].as_u64().unwrap_or(0);
    for (slot, build) in slots(layer) {
        // Text before the first animated paragraph is on the slide from the start.
        let shown = match slot {
            Slot::In => from > 0,
            Slot::Part(_) => build["index"].as_u64().is_some_and(|part| part + 1 < from),
            Slot::Out => false,
        };
        let own = |entry: &Entry| built_together(slide, entry.layer, index);
        let listed = order.iter().any(|entry| {
            entry.slot == slot && layers_of(slide, entry.layer, entry.slot).contains(&index)
        });
        if shown || listed {
            continue;
        }
        let at = match slot {
            Slot::In => order.iter().position(own),
            Slot::Part(_) => order
                .iter()
                .rposition(|entry| own(entry) && entry.slot < slot)
                .map(|at| {
                    let followers = order[at + 1..]
                        .iter()
                        .take_while(|entry| matches!(entry.start, WITH_PREVIOUS | WITH_SLIDE));
                    at + 1 + followers.count()
                })
                .or_else(|| order.iter().position(own)),
            Slot::Out => None,
        };
        let mut entry = entry(layer, index, slot, build);
        entry.start = ON_CLICK;
        order.insert(at.unwrap_or(order.len()), entry);
    }
    write(slide, order)
}

pub fn set_start(slide: &Value, ids: &[String], start: &str) -> Result<Value, String> {
    let start = [ON_CLICK, WITH_PREVIOUS, AFTER_PREVIOUS, WITH_SLIDE]
        .into_iter()
        .find(|known| *known == start)
        .ok_or("Invalid build start.")?;
    let mut order = order(slide);
    for entry in order.iter_mut().filter(|entry| ids.contains(&entry.id)) {
        entry.start = start;
    }
    write(slide, order)
}

pub fn set_delay(slide: &Value, ids: &[String], delay: &Value) -> Result<Value, String> {
    let delay = super::editing::number(delay)?;
    if delay < 0. {
        return Err("Build delay must be nonnegative.".into());
    }
    let mut order = order(slide);
    for entry in order.iter_mut().filter(|entry| ids.contains(&entry.id)) {
        entry.delay = delay;
    }
    write(slide, order)
}

/// Moves rows to the place of `target`: below it when they come from above.
pub fn reorder(slide: &Value, ids: &[String], target: &str) -> Result<Value, String> {
    let order = order(slide);
    let place = |rows: &[Entry], id: &str| rows.iter().position(|entry| entry.id == id);
    let first = order.iter().position(|entry| ids.contains(&entry.id));
    let (Some(first), Some(at)) = (first, place(&order, target)) else {
        return Err("The build no longer exists.".into());
    };
    let (moved, mut rest): (Vec<_>, Vec<_>) =
        order.into_iter().partition(|entry| ids.contains(&entry.id));
    if let Some(at_rest) = place(&rest, target) {
        let at = at_rest + usize::from(first < at);
        rest.splice(at..at, moved);
        return write(slide, rest);
    }
    Ok(slide.clone())
}

/// The texts of an object that its delivery shows one after another.
pub fn text_parts(slide: &Value, layer: &Value, mode: &str) -> Vec<String> {
    let layers = || slide["layers"].as_array().into_iter().flatten();
    let primary = layers()
        .find(|candidate| candidate["id"] == slide["primaryTextLayerId"])
        .or_else(|| {
            layers().find(|candidate| {
                matches!(candidate["role"].as_str(), Some("primary" | "slide-text"))
            })
        })
        .or_else(|| layers().find(|candidate| super::editing::is_text(candidate)))
        .is_some_and(|primary| primary["id"] == layer["id"]);
    let raw = if primary {
        slide["content"]
            .as_str()
            .or_else(|| slide["text"].as_str())
            .or_else(|| layer["text"].as_str())
            .unwrap_or("")
    } else {
        layer["text"].as_str().unwrap_or("")
    };
    if mode != "underline" {
        return super::editing::paragraphs(raw)
            .into_iter()
            .filter(|line| !line.is_empty())
            .collect();
    }
    let style = super::editing::style(slide, Some(layer));
    let text = super::editing::display_text(raw, &style);
    if text.is_empty() {
        return Vec::new();
    }
    if style["underline"] == true {
        return vec![raw.to_string()];
    }
    let runs = if primary {
        slide["contentRuns"]
            .as_array()
            .or_else(|| layer["textRuns"].as_array())
    } else {
        layer["textRuns"].as_array()
    };
    let runs = runs.filter(|runs| {
        runs.iter()
            .filter_map(|run| run["text"].as_str())
            .collect::<String>()
            == text
    });
    let mut parts: Vec<String> = Vec::new();
    let mut underlined = false;
    for run in runs.into_iter().flatten() {
        let Some(text) = run["text"].as_str().filter(|text| !text.is_empty()) else {
            continue;
        };
        let previous = underlined;
        underlined = run["style"]["underline"] == true;
        match parts.last_mut() {
            Some(part) if underlined && previous => part.push_str(text),
            _ if underlined => parts.push(text.to_string()),
            _ => {}
        }
    }
    parts
}

/// What a row of the build order shows: the text that it reveals, or else the object's name.
pub fn title(slide: &Value, entry: &Entry) -> String {
    let layer = &slide["layers"][entry.layer];
    let reveal = &layer["textReveal"];
    let mode = reveal["mode"].as_str().unwrap_or("");
    let text = match entry.slot {
        Slot::Part(part) => {
            let index = reveal["children"][part]["index"].as_u64().unwrap_or(0) as usize;
            // The object itself brings the first paragraph.
            text_parts(slide, layer, if mode == "underline" { mode } else { "" })
                .get(index + usize::from(mode == "paragraph"))
                .cloned()
                .unwrap_or_default()
        }
        _ => members(slide, entry.layer)
            .into_iter()
            .map(|index| &slide["layers"][index])
            .filter(|layer| super::editing::is_text(layer))
            .flat_map(|layer| text_parts(slide, layer, ""))
            .collect::<Vec<_>>()
            .join(" "),
    };
    if text.trim().is_empty() {
        layer["name"].as_str().unwrap_or("").to_string()
    } else {
        text
    }
}

/// Changes a build field of an object and returns the slide with its updated build order.
pub fn patch(slide: &Value, index: usize, field: &str, value: Value) -> Result<Value, String> {
    let mut next = slide.clone();
    let layer = next["layers"]
        .get_mut(index)
        .ok_or("The object no longer exists.")?;
    let (key, suffix) = match field.strip_prefix("buildOut") {
        Some(suffix) => ("buildOut", suffix),
        None => (
            "build",
            field
                .strip_prefix("build")
                .ok_or("Unsupported build field.")?,
        ),
    };
    match suffix {
        "Delivery" => {
            let mode = value.as_str().ok_or("Choose text delivery.")?;
            if !super::editing::is_text(layer)
                || !matches!(mode, "whole-object" | "paragraph" | "underline")
            {
                return Err("Text delivery requires a text object.".into());
            }
            layer["textReveal"] = if mode == "whole-object" {
                Value::Null
            } else {
                let count = text_parts(slide, layer, mode)
                    .len()
                    .saturating_sub(usize::from(mode == "paragraph"));
                let id = layer["id"].as_str().ok_or("Object identity is required.")?;
                json!({"mode": mode, "fromIndex": 0, "children": (0..count).map(|index| json!({
                    "id": format!("orbit-{mode}-build:{id}:{index}"), "index": index,
                    "start": ON_CLICK, "delaySeconds": 0,
                })).collect::<Vec<_>>()})
            };
        }
        "From" => {
            let from = value
                .as_str()
                .and_then(|value| value.parse::<u64>().ok())
                .ok_or("Choose a paragraph.")?;
            layer["textReveal"]["fromIndex"] = json!(from);
            if from > 0 {
                if let Some(build) = layer["build"].as_object_mut() {
                    build.remove("step");
                }
            }
            for part in layer["textReveal"]["children"]
                .as_array_mut()
                .into_iter()
                .flatten()
            {
                if part["index"].as_u64().is_some_and(|part| part + 1 < from) {
                    if let Some(part) = part.as_object_mut() {
                        part.remove("step");
                    }
                }
            }
        }
        "Transition" | "TransitionDirection" => {
            for member in members(slide, index) {
                let layer = &mut next["layers"][member];
                if suffix == "TransitionDirection" {
                    layer[key]["transition"]["direction"] = value.clone();
                } else if value.is_null() {
                    layer[key] = Value::Null;
                    if key == "build" {
                        layer["textReveal"] = Value::Null;
                    }
                } else {
                    if !layer[key].is_object() {
                        layer[key] = json!({"start": ON_CLICK, "delaySeconds": 0});
                    }
                    layer[key]["transition"] = value.clone();
                }
            }
        }
        _ => return Err("Unsupported build field.".into()),
    }
    place(&next, index)
}

/// The transition of a build that can be edited, or null when the object has none.
pub fn transition(build: &Value) -> Value {
    if !build.is_object() {
        Value::Null
    } else if build["transition"].is_object() {
        build["transition"].clone()
    } else {
        json!({"effectId": CUT_ID, "durationSeconds": 0})
    }
}
