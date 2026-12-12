use serde_json::{json, Value};

pub const BUILTIN_ID: &str = "00000000-0000-4000-8000-000000000001";
pub const LAYERS: [&str; 8] = [
    "audio",
    "audio-effects",
    "messages",
    "prop",
    "announcements",
    "slide",
    "background",
    "video-input",
];

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OutputClearAll {
    layers: Vec<OutputClearLayer>,
    stop_presentation_timeline: bool,
    stop_announcements_timeline: bool,
    clear_presentation_next: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum OutputClearLayer {
    Audio,
    AudioEffects,
    Messages,
    StageMessages,
    Prop,
    Announcements,
    Slide,
    Background,
    VideoInput,
}

fn reserved_title(title: &str) -> bool {
    ["Clear All", "Alles wissen"]
        .iter()
        .any(|name| title.trim().eq_ignore_ascii_case(name))
}

pub fn builtin(groups: &[Value]) -> Option<&Value> {
    groups
        .iter()
        .find(|group| group["id"] == BUILTIN_ID || group["isClearAll"] == true)
        .or_else(|| {
            groups.iter().find(|group| {
                group.get("isClearAll").is_none()
                    && group["title"].as_str().is_some_and(reserved_title)
            })
        })
}

pub fn default_group() -> Value {
    json!({
        "id": BUILTIN_ID,
        "title": "Clear All",
        "layers": LAYERS,
        "imageType": "ImageTypeAll",
        "clearPresentationNext": true,
    })
}

pub fn clears_presentation(group: &Value) -> bool {
    group["stopPresentationTimeline"] != false
        && group["layers"]
            .as_array()
            .is_some_and(|layers| layers.iter().any(|layer| layer == "slide"))
}

pub fn clear_patch(live: &mut Value, layer: &str) {
    match layer {
        "slide" => {
            for key in [
                "liveItemId",
                "liveSlideId",
                "liveItem",
                "liveSlide",
                "liveCueInstanceId",
                "livePlaylistId",
                "livePlaylistEntryId",
            ] {
                live[key] = Value::Null;
            }
        }
        "media" | "background" => {
            live["backgroundId"] = json!("");
            live["backgroundSelectionId"] =
                json!(live["backgroundSelectionId"].as_u64().unwrap_or(0) + 1);
            live["backgroundPlaybackState"] = Value::Null;
            live["transportPlaybackPaused"]["media"] = json!(false);
        }
        "music" | "audio" => {
            live["audioId"] = Value::Null;
        }
        "videoInput" | "video-input" => {
            live["liveVideoInputSettings"] = Value::Null;
            live["liveVideoInputId"] = Value::Null;
            live["liveVideoInputMediaId"] = Value::Null;
            live["liveVideoInputStartedAtMs"] = Value::Null;
        }
        "stage-messages" => {
            live["stageMessage"] = json!({"text":"","state":"cleared"});
        }
        "messages" => {
            for key in [
                "activeMessageId",
                "activeMessageInstanceId",
                "activeMessageDefinition",
            ] {
                live[key] = Value::Null;
            }
            live["activeMessageText"] = json!("");
        }
        "props" | "prop" | "announcements" => {
            let layer = if layer == "prop" { "props" } else { layer };
            if let Some(screens) = live["screenConfig"].as_object_mut() {
                for screen in screens.values_mut() {
                    screen["lookLayers"][layer] = json!(false);
                }
            }
        }
        _ => {}
    }
}
pub fn apply_group(live: &mut Value, group: &Value) -> Result<(), String> {
    apply(live, group, false)
}

pub fn apply_all(live: &mut Value, group: &Value) -> Result<(), String> {
    apply(live, group, true)
}

fn apply(live: &mut Value, group: &Value, all: bool) -> Result<(), String> {
    let layers = group["layers"]
        .as_array()
        .ok_or("The clear group has no layer list.")?;
    if group["stopPresentationTimeline"] == true {
        live["timelineStartedAtMs"] = Value::Null;
        live["timelineTransport"] = Value::Null;
    }
    if group["clearPresentationNext"] == true {
        live["presentationNextAnchor"] = Value::Null;
    }
    if group["stopAnnouncementsTimeline"] == true
        && !layers.iter().any(|layer| layer == "announcements")
        && live["announcements"]["player"]["status"] == "playing"
    {
        let now = chrono::Utc::now().timestamp_millis() as f64;
        let announcements = &mut live["announcements"];
        let player = &mut announcements["player"];
        let elapsed = player["elapsedMs"].as_f64().unwrap_or(0.0)
            + player["startedAt"]
                .as_f64()
                .map_or(0.0, |started| (now - started).max(0.0));
        player["status"] = json!("paused");
        player["startedAt"] = Value::Null;
        player["elapsedMs"] = json!(elapsed);
        announcements["paused"] = json!(true);
        announcements["currentTime"] = json!(elapsed / 1000.0);
        announcements["capturedAt"] = json!(now);
    }
    for layer in layers {
        match layer
            .as_str()
            .ok_or("A clear-group layer is not a string.")?
        {
            "slide" if group["stopPresentationTimeline"] == false => {
                if let Some(screens) = live["screenConfig"].as_object_mut() {
                    for screen in screens.values_mut() {
                        screen["lookLayers"]["slide"] = json!(false);
                    }
                }
            }
            "slide" => {
                live["presentationNextAnchor"] = if group["clearPresentationNext"] == true
                    || live["liveItemId"].is_null()
                {
                    Value::Null
                } else {
                    json!({"itemId":live["liveItemId"],"slideId":live["liveSlideId"],"cueInstanceId":live["liveCueInstanceId"],"playlistId":live["livePlaylistId"],"playlistEntryId":live["livePlaylistEntryId"]})
                };
                clear_patch(live, "slide");
                if all {
                    live["activeActionSlide"] = Value::Null;
                }
                live["timelineStartedAtMs"] = Value::Null;
                live["timelineTransport"] = Value::Null;
                live["liveBuildStepStartedAtMsByStep"] = json!({});
            }
            "announcements" if group["stopAnnouncementsTimeline"] != false => {
                live["announcements"] = Value::Null;
            }
            "prop" if all => {
                live["livePropIds"] = json!([]);
                live["remotePropDeadlines"] = json!({});
            }
            "audio" if all => {
                clear_patch(live, "audio");
                live["selectedAudio"] = Value::Null;
                live["transportPlaybackPaused"]["music"] = json!(false);
            }
            "audio-effects" => {}
            layer @ ("background" | "prop" | "audio" | "messages" | "stage-messages"
            | "announcements" | "video-input") => clear_patch(live, layer),
            _ => return Err("The clear group contains an unsupported output layer.".into()),
        }
    }
    Ok(())
}
