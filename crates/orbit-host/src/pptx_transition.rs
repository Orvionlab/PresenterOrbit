//! Slide transitions as effects of the Orbit library.
use super::{child, is, number, Node};
use crate::native_transitions::{CATALOG, CUT_ID};
use serde_json::{json, Value};

/// The edge a movement comes from, for the direction that PowerPoint names.
fn side(direction: &str) -> Option<&'static str> {
    Some(match direction {
        "l" => "right",
        "r" => "left",
        "u" => "bottom",
        "d" => "top",
        "lu" => "bottom-right",
        "ru" => "bottom-left",
        "ld" => "top-right",
        "rd" => "top-left",
        _ => return None,
    })
}

/// A library effect by name, entering from `side` where the effect allows it.
pub(super) fn effect(name: &str, side: Option<&str>, seconds: f64) -> Option<Value> {
    let entry = CATALOG.iter().find(|entry| entry.name == name)?;
    let mut value = json!({
        "effectId": entry.id, "durationSeconds": (seconds.clamp(0.0, 10.0) * 100.0).round() / 100.0,
    });
    let side = side.filter(|side| {
        crate::native_transitions::direction_bitmask(side)
            .is_some_and(|bitmask| entry.directions & bitmask != 0)
    });
    if let Some(side) = side {
        value["direction"] = json!(side);
    }
    Some(value)
}

/// The transition of `node` and what is lost.
pub(super) fn convert(node: Node) -> (Option<Value>, Vec<String>) {
    let mut lost = Vec::new();
    let number = |name: &str| {
        node.attributes()
            .find(|attribute| attribute.name() == name)
            .and_then(|attribute| attribute.value().parse::<f64>().ok())
    };
    if node.children().any(|node| is(&node, "sndAc")) {
        lost.push("the transition sound is not imported".into());
    }
    let seconds = number("dur").map_or_else(
        || match node.attribute("spd") {
            Some("slow") => 1.0,
            Some("med") => 0.75,
            _ => 0.5,
        },
        |milliseconds| milliseconds / 1000.0,
    );
    let Some(kind) = node
        .children()
        .find(|node| node.is_element() && !matches!(node.tag_name().name(), "sndAc" | "extLst"))
    else {
        return (None, lost);
    };
    let name = match kind.tag_name().name() {
        "prstTrans" => kind.attribute("prst").unwrap_or("prstTrans"),
        name => name,
    };
    let direction = kind.attribute("dir").unwrap_or("l");
    // The flag says whether the effect looks the same.
    let (effect_name, same) = match name {
        "cut" => {
            return (
                Some(json!({"effectId": CUT_ID, "durationSeconds": 0})),
                lost,
            )
        }
        "fade" if matches!(kind.attribute("thruBlk"), Some("1" | "true")) => ("Fade Black", true),
        "fade" => ("Dissolve", true),
        "push" | "pan" | "gallery" | "conveyor" | "ferris" => ("Push", name == "push"),
        "wipe" => ("Wipe", true),
        "cover" => ("Move In", true),
        "pull" | "reveal" | "peelOff" | "pageCurlSingle" | "pageCurlDouble" => {
            ("Reveal", name == "pull")
        }
        "split" | "doors" | "window" => ("Door", false),
        "dissolve" => ("Random Pixels", true),
        "checker" | "glitter" => ("Random Squares", false),
        "circle" | "diamond" | "plus" | "wedge" | "wheel" | "wheelReverse" => ("Iris", false),
        "zoom" | "newsflash" | "flythrough" => ("Zoom In", false),
        "flash" => ("Fade White", true),
        "ripple" => ("Ripple", true),
        "honeycomb" => ("Mosaic", false),
        "prism" => ("Cube", true),
        "flip" => ("Flip", true),
        "switch" => ("Swap", true),
        "warp" => ("Warp Fade", false),
        _ => ("Dissolve", false),
    };
    if !same {
        lost.push(format!(
            "the slide transition {name} is replaced by {effect_name}"
        ));
    }
    (effect(effect_name, side(direction), seconds), lost)
}

/// The slide timer for the time after which PowerPoint advances by itself. PowerPoint counts
/// from the end of the transition and waits for running animations and recordings, while Orbit
/// counts from the start of the slide.
pub(super) fn advance(node: Node, timing: Option<Node>, slide: &Value) -> Option<Value> {
    const LONGEST: f64 = 24.0 * 60.0 * 60.0;
    let after = number(Some(node), "advTm")?.max(0.0) / 1000.0;
    let seconds = |value: &Value| value["durationSeconds"].as_f64().unwrap_or(0.0);
    let mut busy = timing.map_or(0.0, recordings);
    for layer in slide["layers"].as_array().into_iter().flatten() {
        let entrance = seconds(&layer["build"]["transition"]);
        let own = [
            (&layer["build"], entrance),
            (
                &layer["buildOut"],
                seconds(&layer["buildOut"]["transition"]),
            ),
        ];
        let lines = layer["textReveal"]["children"].as_array();
        let lines = lines.into_iter().flatten().map(|line| (line, entrance));
        for (build, length) in own.into_iter().chain(lines) {
            if build["step"] == 0 {
                busy = busy.max(build["delaySeconds"].as_f64().unwrap_or(0.0) + length);
            }
        }
    }
    // A timer of zero is invalid in Orbit.
    let total = (seconds(&slide["transition"]) + after.max(busy)).clamp(0.01, LONGEST);
    Some(json!({
        "completionAction": "AFTER_TIME", "completionTargetType": "NEXT",
        "completionTimeSeconds": (total * 100.0).round() / 100.0,
    }))
}

/// Seconds that the longest recording of the slide plays. Loops and music that continues on
/// the next slides do not hold the slide.
fn recordings(timing: Node) -> f64 {
    let target = |node: Node| {
        node.descendants()
            .find(|node| is(node, "spTgt"))
            .and_then(|node| node.attribute("spid").map(str::to_string))
    };
    let endless = timing
        .descendants()
        .filter(|node| is(node, "cMediaNode"))
        .filter(|node| {
            number(Some(*node), "numSld").is_some_and(|slides| slides > 1.0)
                || child(*node, "cTn").and_then(|node| node.attribute("repeatCount"))
                    == Some("indefinite")
        })
        .filter_map(target)
        .collect::<Vec<_>>();
    timing
        .descendants()
        .filter(|node| node.attribute("presetClass") == Some("mediacall"))
        .filter(|node| target(*node).is_some_and(|id| !endless.contains(&id)))
        .flat_map(|node| node.descendants())
        .filter(|node| is(node, "cTn"))
        .filter_map(|node| number(Some(node), "dur"))
        .fold(0.0, f64::max)
        / 1000.0
}
