//! What the slide tiles of the app and the web remote show about a slide: its timer, media and transition.
use serde_json::{json, Map, Value};

/// The set badges of a slide, or null. A shortcut also depends on the other slides, so the reader decides that.
pub(crate) fn slide_badges(
    workspace: &(impl crate::WorkspaceRead + ?Sized),
    slide: &Value,
) -> Value {
    let mut badges = Map::new();
    if let Some(key) = slide["shortcut"].as_str().filter(|key| !key.is_empty()) {
        badges.insert("shortcut".into(), json!(key));
    }
    if let Some(seconds) = timer_seconds(slide) {
        badges.insert("timerSeconds".into(), json!(seconds));
    }
    if let Some(target @ ("NEXT" | "FIRST" | "RANDOM")) = slide["completionTargetType"].as_str() {
        badges.insert("completion".into(), json!(target.to_ascii_lowercase()));
    }
    let [background, foreground, video_input] = connected_visual_layers(workspace, slide);
    for (name, on) in [
        ("backgroundMedia", background),
        ("foregroundMedia", foreground),
        ("videoInput", video_input),
        ("mediaMissing", missing_media(workspace, slide)),
        ("transition", !slide["transition"].is_null()),
    ] {
        if on {
            badges.insert(name.into(), json!(true));
        }
    }
    if badges.is_empty() {
        Value::Null
    } else {
        Value::Object(badges)
    }
}

pub fn timer_seconds(slide: &Value) -> Option<f64> {
    if !slide["completionAction"].as_str()?.ends_with("AFTER_TIME") {
        return None;
    }
    let seconds = slide["completionTimeSeconds"].as_f64()?;
    (seconds > 0.).then_some(seconds)
}

pub fn media_assets(
    workspace: &(impl crate::WorkspaceRead + ?Sized),
) -> impl Iterator<Item = &Value> {
    workspace["media"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|asset| matches!(asset["type"].as_str(), Some("image" | "video" | "audio")))
}

pub fn connected_media<'a>(
    workspace: &'a (impl crate::WorkspaceRead + ?Sized),
    slide: &'a Value,
) -> impl Iterator<Item = (&'a Value, Option<&'a Value>)> {
    let attached = slide["mediaBackgroundId"].as_str().map(|id| (id, None));
    let actions = slide["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|action| action["type"] == "media")
        .filter_map(|action| Some((action["targetId"].as_str()?, Some(action))));
    attached
        .into_iter()
        .chain(actions)
        .filter_map(|(id, action)| {
            let asset = media_assets(workspace).find(|asset| crate::media_matches_id(asset, id))?;
            Some((asset, action))
        })
}

/// Whether the slide refers to media that was deleted or whose file is missing.
pub fn missing_media(workspace: &(impl crate::WorkspaceRead + ?Sized), slide: &Value) -> bool {
    let attached = slide["mediaBackgroundId"].as_str();
    let actions = slide["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|action| action["type"] == "media" && action["enabled"] != false)
        .filter_map(|action| action["targetId"].as_str());
    attached
        .into_iter()
        .chain(actions)
        .filter(|id| !id.is_empty())
        .any(|id| {
            media_assets(workspace)
                .find(|asset| crate::media_matches_id(asset, id))
                .is_none_or(|asset| asset["missing"] == true)
        })
}

pub fn media_behavior<'a>(
    slide: &'a Value,
    asset: &'a Value,
    is_action: bool,
    action_behavior: Option<&'a Value>,
) -> &'a str {
    let value = if is_action {
        action_behavior.and_then(Value::as_str)
    } else if slide["mediaBackgroundOnly"] == true {
        Some("background")
    } else {
        slide["mediaBackgroundBehavior"].as_str()
    };
    value
        .or(asset["backgroundBehavior"].as_str())
        .unwrap_or("foreground")
}

pub fn connected_visual_layers(
    workspace: &(impl crate::WorkspaceRead + ?Sized),
    slide: &Value,
) -> [bool; 3] {
    let mut layers = [false; 3];
    layers[2] = slide["actions"].as_array().is_some_and(|actions| {
        actions
            .iter()
            .any(|action| action["type"] == "video-input" && action["enabled"] != false)
    });
    for (asset, action) in
        connected_media(workspace, slide).filter(|(asset, _)| asset["type"] != "audio")
    {
        let behavior = media_behavior(
            slide,
            asset,
            action.is_some(),
            action.map(|action| &action["details"]["backgroundBehavior"]),
        );
        layers[usize::from(behavior == "foreground")] = true;
    }
    layers
}
