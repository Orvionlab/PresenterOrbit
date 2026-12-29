//! Click animations of a slide as Orbit object builds.
use super::{child, is, number, pptx_text::paragraph_text, Node};
use crate::native_transitions::DISSOLVE_ID;
use serde_json::{json, Value};
use std::{collections::HashMap, ops::Range};

struct Effect<'a> {
    shape: &'a str,
    layers: Range<usize>,
    /// First and last animated paragraph, or `None` for the whole shape.
    paragraphs: Option<(usize, usize)>,
    build: Value,
}

/// Adds the builds to `layers`. `owners` holds the layers made from each shape ID.
/// Returns false, with `layers` unchanged, when any animation has no equivalent.
pub(super) fn apply(
    timing: Node,
    owners: &HashMap<String, Range<usize>>,
    layers: &mut [Value],
) -> bool {
    let Some(effects) = read(timing, owners) else {
        return false;
    };
    let mut reveals = Vec::new();
    for (index, effect) in effects.iter().enumerate() {
        let first = effects.iter().position(|other| other.shape == effect.shape);
        if effect.paragraphs.is_some() && first == Some(index) {
            let Some(reveal) = paragraph_reveal(timing, effect, &effects, layers) else {
                return false;
            };
            reveals.push(reveal);
        }
    }
    for effect in effects.iter().filter(|effect| effect.paragraphs.is_none()) {
        for layer in &mut layers[effect.layers.clone()] {
            layer["build"] = effect.build.clone();
        }
    }
    for (index, build, reveal) in reveals {
        if let Some(build) = build {
            layers[index]["build"] = build;
        }
        layers[index]["textReveal"] = reveal;
    }
    true
}

/// The text layer of an animated shape with its build and paragraph reveal. Orbit shows the first
/// line with the object and the others from top to bottom, all with the transition of the object.
fn paragraph_reveal(
    timing: Node,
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
    let body = timing
        .document()
        .descendants()
        .filter(|node| is(node, "sp"))
        .find(|node| {
            node.descendants()
                .find(|node| is(node, "cNvPr"))
                .is_some_and(|node| node.attribute("id") == Some(target.shape))
        })
        .and_then(|shape| child(shape, "txBody"))?;
    let effects = effects
        .iter()
        .filter(|effect| effect.shape == target.shape)
        .collect::<Vec<_>>();
    if effects
        .iter()
        .any(|effect| effect.build["transition"] != target.build["transition"])
    {
        return None;
    }
    // Orbit counts every line that is not empty, so a paragraph with line breaks spans several.
    let paragraphs = body
        .children()
        .filter(|node| is(node, "p"))
        .enumerate()
        .flat_map(|(index, node)| {
            std::iter::repeat_n(index, paragraph_text(node).matches('\n').count() + 1)
        });
    let mut lines = Vec::new();
    for (line, paragraph) in layers[index]["text"].as_str()?.split('\n').zip(paragraphs) {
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
        lines.push((paragraph, effect.map(|effect| &effect.build)));
    }
    let shown = lines
        .iter()
        .take_while(|(_, build)| build.is_none())
        .count();
    if shown > 0 && !target.build["transition"].is_null() {
        return None;
    }
    let mut children = Vec::new();
    let mut previous = 0;
    for (line, (paragraph, build)) in lines.iter().enumerate().skip(shown) {
        let build = (*build)?;
        let step = build["step"].as_u64()?;
        if step < previous {
            return None;
        }
        previous = step;
        if line == 0 {
            continue;
        }
        let continues = lines[line - 1].0 == *paragraph;
        children.push(json!({
            "id": format!("orbit-paragraph-build:{}:{}", layers[index]["id"].as_str()?, line - 1),
            "index": line - 1, "step": step, "delaySeconds": build["delaySeconds"],
            "start": if continues { json!("with-previous") } else { build["start"].clone() },
        }));
    }
    let build = lines.first()?.1.cloned();
    let reveal = json!({"mode": "paragraph", "fromIndex": shown, "children": children});
    Some((index, build, reveal))
}

fn read<'a>(
    timing: Node<'a, '_>,
    owners: &HashMap<String, Range<usize>>,
) -> Option<Vec<Effect<'a>>> {
    if timing
        .descendants()
        .any(|node| is(&node, "video") || is(&node, "audio"))
    {
        return None;
    }
    let mut effects: Vec<Effect> = Vec::new();
    let mut step = 0;
    for effect in timing
        .descendants()
        .filter(|node| is(node, "cTn") && node.attribute("presetClass").is_some())
    {
        let in_main_sequence = effect
            .ancestors()
            .any(|node| node.attribute("nodeType") == Some("mainSeq"));
        let altered = ["repeatCount", "repeatDur", "autoRev", "spd"]
            .iter()
            .any(|name| effect.attribute(*name).is_some());
        if !in_main_sequence
            || altered
            || child(effect, "iterate").is_some()
            || effect.attribute("presetClass") != Some("entr")
        {
            return None;
        }
        let start = match effect.attribute("nodeType")? {
            "clickEffect" => {
                step += 1;
                "on-click"
            }
            "withEffect" if step > 0 => "with-previous",
            _ => return None,
        };
        let delay = child(effect, "stCondLst").and_then(|list| child(list, "cond"));
        let mut build = json!({
            "step": step, "start": start, "delaySeconds": number(delay, "delay")? / 1000.0,
        });
        match effect.attribute("presetID")? {
            "1" => {}
            "10" => {
                let fade = effect
                    .descendants()
                    .find(|node| is(node, "animEffect") && node.attribute("filter") == Some("fade"))
                    .and_then(|fade| child(child(fade, "cBhvr")?, "cTn"));
                let seconds = number(fade, "dur")? / 1000.0;
                if !(0.0..=10.0).contains(&seconds) {
                    return None;
                }
                build["transition"] = json!({"effectId": DISSOLVE_ID, "durationSeconds": seconds});
            }
            _ => return None,
        }
        let target = effect.descendants().find(|node| is(node, "spTgt"))?;
        let paragraphs = match target.children().find(Node::is_element) {
            None => None,
            Some(part) => {
                let range = child(part, "pRg");
                Some((
                    number(range, "st")? as usize,
                    number(range, "end")? as usize,
                ))
            }
        };
        let shape = target.attribute("spid")?;
        let layers = owners.get(shape)?.clone();
        if effects.iter().any(|other| {
            other.layers.start < layers.end
                && layers.start < other.layers.end
                && (other.shape != shape || other.paragraphs.is_none() || paragraphs.is_none())
        }) {
            return None;
        }
        effects.push(Effect {
            shape,
            layers,
            paragraphs,
            build,
        });
    }
    Some(effects)
}
