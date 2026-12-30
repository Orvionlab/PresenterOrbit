//! Animations of a slide as Orbit object builds.
use super::{child, is, number, transition, Node};
use serde_json::{json, Value};
use std::{collections::HashMap, ops::Range};

struct Effect<'a> {
    shape: &'a str,
    layers: Range<usize>,
    /// First and last animated paragraph, or `None` for the whole shape.
    paragraphs: Option<(usize, usize)>,
    exit: bool,
    build: Value,
}

/// Adds the builds to `layers`. `owners` holds the layers made from each shape ID.
/// Returns what is lost.
pub(super) fn apply(
    timing: Node,
    owners: &HashMap<String, Range<usize>>,
    layers: &mut [Value],
) -> Vec<String> {
    let mut lost = Vec::new();
    let effects = read(timing, owners, layers, &mut lost);
    let mut reveals = Vec::new();
    for (index, effect) in effects.iter().enumerate() {
        let first = effects
            .iter()
            .position(|other| other.shape == effect.shape && other.paragraphs.is_some());
        if first != Some(index) {
            continue;
        }
        match paragraph_reveal(effect, &effects, layers) {
            Some(reveal) => reveals.push(reveal),
            None => {
                lost.push("text that appears in parts appears at once".into());
                for layer in &mut layers[effect.layers.clone()] {
                    layer["build"] = effect.build.clone();
                }
            }
        }
    }
    for effect in effects.iter().filter(|effect| effect.paragraphs.is_none()) {
        for layer in &mut layers[effect.layers.clone()] {
            layer[if effect.exit { "buildOut" } else { "build" }] = effect.build.clone();
        }
    }
    for (index, build, reveal) in reveals {
        if let Some(build) = build {
            layers[index]["build"] = build;
        }
        layers[index]["textReveal"] = reveal;
    }
    lost
}

/// The text layer of an animated shape with its build and paragraph reveal. Orbit shows the first
/// line with the object and the others from top to bottom, all with the transition of the object.
fn paragraph_reveal(
    target: &Effect,
    effects: &[Effect],
    layers: &[Value],
) -> Option<(usize, Option<Value>, Value)> {
    let mut texts = target
        .layers
        .clone()
        .filter(|index| layers[*index]["type"] == "Text");
    let (index, None) = (texts.next()?, texts.next()) else {
        return None;
    };
    let effects = effects
        .iter()
        .filter(|effect| effect.shape == target.shape && effect.paragraphs.is_some())
        .collect::<Vec<_>>();
    if effects
        .iter()
        .any(|effect| effect.build["transition"] != target.build["transition"])
    {
        return None;
    }
    // Orbit counts every line that is not empty.
    let mut lines = Vec::new();
    for (paragraph, line) in layers[index]["text"].as_str()?.split('\n').enumerate() {
        if line.is_empty() {
            continue;
        }
        let mut found = effects.iter().filter(|effect| {
            effect
                .paragraphs
                .is_some_and(|(first, last)| (first..=last).contains(&paragraph))
        });
        let effect = found.next();
        if found.next().is_some() {
            return None;
        }
        lines.push(effect.map(|effect| &effect.build));
    }
    let shown = lines.iter().take_while(|build| build.is_none()).count();
    let mut children = Vec::new();
    let mut previous = 0;
    for (line, build) in lines.iter().enumerate().skip(shown) {
        let build = (*build)?;
        let step = build["step"].as_u64()?;
        if step < previous {
            return None;
        }
        previous = step;
        if line == 0 {
            continue;
        }
        children.push(json!({
            "id": format!("orbit-paragraph-build:{}:{}", layers[index]["id"].as_str()?, line - 1),
            "index": line - 1, "step": step, "delaySeconds": build["delaySeconds"],
            "start": build["start"].clone(),
        }));
    }
    let build = match lines.first()? {
        Some(build) => Some((*build).clone()),
        // The first lines are on the slide already. A build without a step only holds the
        // transition of the lines that follow.
        None if !target.build["transition"].is_null() => {
            Some(json!({"start": "on-click", "transition": target.build["transition"]}))
        }
        None => None,
    };
    let reveal = json!({"mode": "paragraph", "fromIndex": shown, "children": children});
    Some((index, build, reveal))
}

/// Seconds that the behaviours of an effect take.
fn duration(effect: Node) -> f64 {
    effect
        .descendants()
        .filter(|node| is(node, "cTn"))
        .filter_map(|node| number(Some(node), "dur"))
        .fold(0.0, f64::max)
        / 1000.0
}

fn read<'a>(
    timing: Node<'a, '_>,
    owners: &HashMap<String, Range<usize>>,
    all: &[Value],
    lost: &mut Vec<String>,
) -> Vec<Effect<'a>> {
    let mut effects: Vec<Effect> = Vec::new();
    let mut step = 0;
    // When the previous effect starts and ends on the clock of the slide, before the first click.
    let mut clock = (0.0, 0.0);
    for effect in timing
        .descendants()
        .filter(|node| is(node, "cTn") && node.attribute("presetClass").is_some())
    {
        let class = effect.attribute("presetClass").unwrap_or_default();
        // Orbit starts recordings with their slide.
        if class == "mediacall" {
            if effect.attribute("nodeType") == Some("clickEffect") {
                step += 1;
            }
            continue;
        }
        let in_main_sequence = effect
            .ancestors()
            .any(|node| node.attribute("nodeType") == Some("mainSeq"));
        if !in_main_sequence {
            lost.push("animations that start by a click on an object are not imported".into());
            continue;
        }
        let own_delay = child(effect, "stCondLst")
            .and_then(|list| number(child(list, "cond"), "delay"))
            .unwrap_or(0.0)
            .max(0.0)
            / 1000.0;
        let seconds = duration(effect);
        let kind = effect.attribute("nodeType").unwrap_or_default();
        let after = kind.starts_with("after");
        // An effect after another one is a step that starts by itself.
        if kind.starts_with("click") || after && step > 0 {
            step += 1;
        }
        let (start, delay) = if step == 0 {
            let start = if after { clock.1 } else { clock.0 };
            clock = (start, (start + own_delay + seconds).max(clock.1));
            ("with-slide", start + own_delay)
        } else if kind.starts_with("click") {
            ("on-click", own_delay)
        } else if after {
            ("after-previous", own_delay)
        } else {
            ("with-previous", own_delay)
        };
        let exit = class == "exit";
        if !exit && class != "entr" {
            lost.push("emphasis and motion path animations are not imported".into());
            continue;
        }
        let mut build = json!({"step": step, "start": start, "delaySeconds": delay});
        // Subtypes name the side of the slide that the object comes from.
        let side = match effect.attribute("presetSubtype") {
            Some("1") => Some("top"),
            Some("2") => Some("right"),
            Some("3") => Some("top-right"),
            Some("4") => Some("bottom"),
            Some("6") => Some("bottom-right"),
            Some("8") => Some("left"),
            Some("9") => Some("top-left"),
            Some("12") => Some("bottom-left"),
            _ => None,
        };
        let (name, side, same) = match effect.attribute("presetID").unwrap_or_default() {
            "1" => (None, None, true),
            "10" => (Some("Dissolve"), None, true),
            "2" => (Some("Move In"), side, true),
            "22" => (Some("Wipe"), side, true),
            "9" => (Some("Random Pixels"), None, true),
            // Blinds and random bars have no equivalent that draws in strips.
            "3" | "14" | "18" => (Some("Wipe"), side, false),
            // Box, circle, diamond, plus, wedge and wheel.
            "4" | "6" | "8" | "13" | "20" | "21" => (Some("Iris"), None, false),
            "5" => (Some("Random Squares"), None, false),
            // Crawl, peek, ease, credits, light speed, whip and glide.
            "7" | "12" | "28" | "29" | "34" | "41" | "54" => (Some("Move In"), side, false),
            "16" => (Some("Door"), None, false),
            "19" | "45" | "56" => (Some("Flip"), None, false),
            // Zooms, compress, expand, grow and turn, revolve and spinner.
            "23" | "31" | "43" | "49" | "50" | "53" | "55" => (Some("Zoom In"), None, false),
            // Float, rise up and ascend, and descend.
            "30" | "37" | "42" => (Some("Move In"), Some("bottom"), false),
            "47" => (Some("Move In"), Some("top"), false),
            _ => (Some("Dissolve"), None, false),
        };
        if !same {
            lost.push("some animations are replaced by a similar one".into());
        }
        if let Some(value) = name.and_then(|name| transition::effect(name, side, seconds)) {
            build["transition"] = value;
        }
        let target = effect.descendants().find(|node| is(node, "spTgt"));
        let shape = target.and_then(|target| target.attribute("spid"));
        let Some((shape, layers)) =
            shape.and_then(|shape| Some((shape, owners.get(shape)?.clone())))
        else {
            // The object itself is already reported.
            continue;
        };
        let range = target
            .and_then(|target| child(target, "txEl"))
            .and_then(|part| child(part, "pRg"));
        let paragraphs = number(range, "st")
            .zip(number(range, "end"))
            .map(|(first, last)| (first as usize, last as usize));
        if exit && paragraphs.is_some() {
            lost.push("text that disappears in parts stays".into());
            continue;
        }
        // The text of a shape is its last layer. Its box can have an effect of its own.
        let text = layers.end.saturating_sub(1);
        let has_text = !layers.is_empty() && all[text]["type"] == "Text";
        let layers = if paragraphs.is_some() && has_text {
            text..text + 1
        } else if target.is_some_and(|target| child(target, "bg").is_some()) && has_text {
            layers.start..text
        } else {
            layers
        };
        if layers.is_empty() {
            continue;
        }
        let taken = effects.iter().any(|other| {
            other.exit == exit
                && other.layers.start < layers.end
                && layers.start < other.layers.end
                && (other.shape != shape || other.paragraphs.is_none() || paragraphs.is_none())
        });
        if taken {
            lost.push("an object with several animations keeps the first one".into());
            continue;
        }
        effects.push(Effect {
            shape,
            layers,
            paragraphs,
            exit,
            build,
        });
    }
    effects
}
