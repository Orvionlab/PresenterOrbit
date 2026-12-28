//! Playback rules for video fills on slide objects and text glyphs.
//!
//! A slide's fill videos start when the slide occurrence is shown and follow the
//! object's authored playback: `Loop` repeats, `Hold` keeps the last frame and `Stop`
//! clears the fill at the end. Ramp In fades the fill in from its start; Ramp Out fades
//! a stopping fill out before its end.

use std::{path::Path, sync::Arc};

use image::DynamicImage;
use serde_json::{json, Map, Value};

use super::is_video_media_path;
use crate::native_render::NativeRenderRuntime;
use crate::output_playback::MediaLoop;

const PLAYBACK_MODES: [&str; 3] = ["Loop", "Stop", "Hold"];

pub(super) fn validate(object: &Map<String, Value>) -> Result<(), String> {
    if let Some(settings) = object.get("propMedia") {
        PropVideoSettings::read(settings)?;
    }
    for prefix in ["media", "mediaFill"] {
        let field = format!("{prefix}Playback");
        if let Some(value) = object.get(&field) {
            if !value
                .as_str()
                .is_some_and(|mode| PLAYBACK_MODES.contains(&mode))
            {
                return Err(format!("{field} must be Loop, Stop or Hold."));
            }
        }
        for suffix in ["RampIn", "RampOut"] {
            let field = format!("{prefix}{suffix}");
            if let Some(value) = object.get(&field) {
                if !value
                    .as_f64()
                    .is_some_and(|seconds| seconds.is_finite() && seconds >= 0.0)
                {
                    return Err(format!("{field} must be a finite number of seconds."));
                }
            }
        }
    }
    Ok(())
}

pub(crate) struct PropVideoSettings {
    pub looping: bool,
    pub options: Option<MediaLoop>,
}

impl PropVideoSettings {
    pub fn read(value: &Value) -> Result<Self, String> {
        let playback = value["playback"]
            .as_str()
            .ok_or("Prop video playback is required.")?;
        if !matches!(
            playback,
            "PLAYBACK_BEHAVIOR_STOP"
                | "PLAYBACK_BEHAVIOR_LOOP"
                | "PLAYBACK_BEHAVIOR_LOOP_FOR_COUNT"
                | "PLAYBACK_BEHAVIOR_LOOP_FOR_TIME"
        ) {
            return Err("Invalid prop video playback behavior.".into());
        }
        if value.get("endBehavior").is_some_and(|end| {
            !matches!(
                end.as_str(),
                Some(
                    "END_BEHAVIOR_STOP"
                        | "END_BEHAVIOR_STOP_ON_BLACK"
                        | "END_BEHAVIOR_STOP_ON_CLEAR"
                        | "END_BEHAVIOR_FADE_TO_BLACK"
                        | "END_BEHAVIOR_FADE_TO_CLEAR"
                )
            )
        }) {
            return Err("Invalid prop video end behavior.".into());
        }
        if value.get("softLoop").is_some_and(|soft| !soft.is_boolean()) {
            return Err("Prop video soft loop must be a boolean.".into());
        }
        let options = MediaLoop::from_action(value)?;
        let looping = playback != "PLAYBACK_BEHAVIOR_STOP";
        Ok(Self {
            looping,
            options: options.filter(|_| looping),
        })
    }
}

pub(super) fn bind_prop_videos(content: &Value, namespace: &str, timed: &mut Option<Value>) {
    let has_prop_videos = content["propSlides"].as_array().is_some_and(|slides| {
        slides.iter().any(|slide| {
            slide["layers"]
                .as_array()
                .is_some_and(|layers| layers.iter().any(|layer| layer.get("propMedia").is_some()))
        })
    });
    if !has_prop_videos {
        return;
    }
    let scoped = timed.get_or_insert_with(|| content.clone());
    if let Some(slides) = scoped["propSlides"].as_array_mut() {
        for slide in slides {
            let id = slide["id"].clone();
            if let Some(layers) = slide["layers"].as_array_mut() {
                for (index, layer) in layers.iter_mut().enumerate() {
                    if layer.get("propMedia").is_some() && layer.get("mediaPlaybackState").is_none()
                    {
                        let identity = json!([namespace, id, layer["id"], index]);
                        layer["propVideoInstance"] = json!(identity.to_string());
                    }
                }
            }
        }
    }
}

pub(super) fn prop_video(
    renderer: &mut NativeRenderRuntime,
    path: &Path,
    instance: &str,
    layer: &Map<String, Value>,
    hardware_disabled: bool,
) -> Result<(Option<Arc<DynamicImage>>, f64), String> {
    let settings = &layer["propMedia"];
    let config = PropVideoSettings::read(settings)?;
    let frame = renderer.prop_video_frame(
        path,
        instance,
        config.looping,
        config.options,
        hardware_disabled,
    )?;
    let Some(elapsed) = frame.ended_for else {
        return Ok((frame.image, 1.));
    };
    let (brightness, opacity) = end_look(
        settings["endBehavior"].as_str().unwrap_or_default(),
        elapsed.as_secs_f64(),
    );
    let image = frame.image.map(|image| {
        if brightness == 1. {
            return image;
        }
        let mut pixels = image.to_rgba8();
        darken(&mut pixels, brightness);
        Arc::new(DynamicImage::ImageRgba8(pixels))
    });
    Ok((image, opacity))
}

/// The brightness and opacity of a video this long after its end.
fn end_look(behavior: &str, elapsed_seconds: f64) -> (f64, f64) {
    let fade = (1. - elapsed_seconds / 0.3).max(0.);
    match behavior {
        "black" | "END_BEHAVIOR_STOP_ON_BLACK" => (0., 1.),
        "clear" | "END_BEHAVIOR_STOP_ON_CLEAR" => (1., 0.),
        "fade-black" | "END_BEHAVIOR_FADE_TO_BLACK" => (fade, 1.),
        "fade-clear" | "END_BEHAVIOR_FADE_TO_CLEAR" => (1., fade),
        _ => (1., 1.),
    }
}

/// The brightness and opacity of an ended media layer, or `None` while it shows its own picture.
pub(super) fn background_end_look(content: &Value) -> Option<(f64, f64)> {
    let elapsed = content["backgroundPlaybackState"]["endedSeconds"].as_f64()?;
    let look = end_look(content["backgroundEndBehavior"].as_str()?, elapsed);
    (look != (1., 1.)).then_some(look)
}

pub(super) fn darken(pixels: &mut [u8], brightness: f64) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        for channel in &mut pixel[..3] {
            *channel = (f64::from(*channel) * brightness).round() as u8;
        }
    }
}

/// The fill clock of one output: a new revision each time another slide occurrence is shown.
pub(super) struct FillClock {
    key: Value,
    revision: u64,
}

impl FillClock {
    pub(super) fn new(key: Value) -> Self {
        Self { key, revision: 1 }
    }

    pub(super) fn observe(&mut self, key: &Value) -> u64 {
        if &self.key != key {
            self.key = key.clone();
            self.revision += 1;
        }
        self.revision
    }
}

/// The content with the slide's untimed fill videos bound to the slide occurrence, or
/// `None` when the slide has none. Explicit playback states, such as frozen stage
/// previews, are kept.
pub(super) fn with_slide_fill_clocks(content: &Value, revision: u64) -> Option<Value> {
    let slide = content.get("presentationThemeSlide")?.as_object()?;
    let untimed = |object: &Map<String, Value>| {
        untimed_fill(object, "media")
            || object
                .get("textStyle")
                .and_then(Value::as_object)
                .is_some_and(|style| untimed_fill(style, "mediaFill"))
    };
    let layers = || {
        slide
            .get("layers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
    };
    if !untimed(slide) && !layers().any(untimed) {
        return None;
    }
    let mut content = content.clone();
    let slide = content["presentationThemeSlide"].as_object_mut()?;
    time_object(slide, revision);
    for layer in slide
        .get_mut("layers")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        time_object(layer, revision);
    }
    Some(content)
}

fn time_object(object: &mut Map<String, Value>, revision: u64) {
    time_fill(object, "media", revision);
    if let Some(style) = object.get_mut("textStyle").and_then(Value::as_object_mut) {
        time_fill(style, "mediaFill", revision);
    }
}

fn time_fill(object: &mut Map<String, Value>, prefix: &str, revision: u64) {
    if !untimed_fill(object, prefix) {
        return;
    }
    let looping = fill_loops(object, prefix);
    object.insert(
        format!("{prefix}PlaybackState"),
        json!({ "status": "playing", "currentTime": 0, "slideFill": true, "preparedStart": true, "inSeconds": 0, "clockRevision": revision, "loop": looping }),
    );
}

fn untimed_fill(object: &Map<String, Value>, prefix: &str) -> bool {
    !object.contains_key(&format!("{prefix}PlaybackState")) && is_video_fill(object, prefix)
}

fn fill_loops(object: &Map<String, Value>, prefix: &str) -> bool {
    !matches!(
        object
            .get(&format!("{prefix}Playback"))
            .and_then(Value::as_str),
        Some("Stop" | "Hold")
    )
}

/// Describe local fills without opening live inputs or resolving remote URLs.
pub fn slide_fill_media(slide: &Value) -> Vec<Value> {
    let mut items = Vec::new();
    for layer in std::iter::once(slide).chain(slide["layers"].as_array().into_iter().flatten()) {
        if layer["hidden"] == true {
            continue;
        }
        for (object, prefix) in [(layer, "media"), (&layer["textStyle"], "mediaFill")] {
            let Some(object) = object.as_object() else {
                continue;
            };
            let Some(path) =
                fill_source(object, prefix).filter(|path| Path::new(path).is_absolute())
            else {
                continue;
            };
            items.push(json!({
                "sourcePath": path,
                "type": if is_video_fill(object, prefix) { "video" } else { "image" },
                "backgroundPlayback": if fill_loops(object, prefix) { "loop" } else { "stop" },
                "mediaHardwareDecoding": object.get("mediaHardwareDecoding"),
            }));
        }
    }
    items
}

fn fill_source<'a>(object: &'a Map<String, Value>, prefix: &str) -> Option<&'a str> {
    let sources: &[&str] = if prefix == "media" {
        &[
            "sourcePath",
            "mediaSourcePath",
            "mediaPath",
            "mediaUrl",
            "sourceUrl",
        ]
    } else {
        &["mediaFillSourcePath", "mediaFillUrl"]
    };
    sources
        .iter()
        .filter_map(|key| object.get(*key).and_then(Value::as_str))
        .find(|source| !source.trim().is_empty())
}

fn is_video_fill(object: &Map<String, Value>, prefix: &str) -> bool {
    let Some(source) = fill_source(object, prefix) else {
        return false;
    };
    let video = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.eq_ignore_ascii_case("video"))
    };
    if prefix == "media" {
        video("mediaType") || video("type")
    } else {
        video("mediaFillType") || is_video_media_path(source)
    }
}

/// The opacity of a fill video under its playback rules; zero once a stopping fill ended.
/// Fills without a running playback state, such as frozen previews, stay fully visible.
pub(super) fn opacity(
    renderer: &NativeRenderRuntime,
    path: &Path,
    object: &Map<String, Value>,
    prefix: &str,
) -> f64 {
    let Some(progress) = object
        .get(&format!("{prefix}PlaybackState"))
        .and_then(Value::as_object)
        .filter(|clock| clock.get("status").and_then(Value::as_str) == Some("playing"))
        .and_then(|clock| renderer.video_progress(path, clock))
    else {
        return 1.0;
    };
    let stops = object
        .get(&format!("{prefix}Playback"))
        .and_then(Value::as_str)
        == Some("Stop");
    if stops && progress.ended {
        return 0.0;
    }
    let position = progress.position.unwrap_or(0.0);
    let ramp = |suffix: &str| {
        object
            .get(&format!("{prefix}{suffix}"))
            .and_then(Value::as_f64)
            .filter(|seconds| *seconds > 0.0)
    };
    let fade_in = ramp("RampIn").map_or(1.0, |seconds| position / seconds);
    let fade_out = match (stops, ramp("RampOut"), progress.duration) {
        (true, Some(seconds), Some(duration)) => (duration - position) / seconds,
        _ => 1.0,
    };
    fade_in.min(fade_out).clamp(0.0, 1.0)
}
