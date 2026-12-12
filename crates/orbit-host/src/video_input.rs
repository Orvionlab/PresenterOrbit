use std::collections::HashSet;

use serde_json::{json, Value};

pub const VISUAL_FIELDS: [&str; 8] = [
    "mediaAlignment",
    "mediaFlipX",
    "mediaFlipY",
    "mediaHue",
    "mediaSaturation",
    "mediaBrightness",
    "mediaContrast",
    "mediaEffects",
];

pub fn clear_snapshot(snapshot: &Value) -> Result<(Value, Value), String> {
    let mut next = snapshot.clone();
    let object = next
        .as_object_mut()
        .ok_or("Output snapshot must be an object.")?;
    object.insert("liveVideoInputId".into(), Value::Null);
    object.insert("liveVideoInputSettings".into(), Value::Null);
    object.insert("liveVideoInputMediaId".into(), Value::Null);
    object.insert("liveVideoInputStartedAtMs".into(), Value::Null);
    Ok((
        next,
        json!({"liveVideoInputId":null,"liveVideoInputSettings":null,"liveVideoInputMediaId":null,"liveVideoInputStartedAtMs":null}),
    ))
}

pub fn validate_collection(value: &Value) -> Result<(), String> {
    let inputs = value.as_array().ok_or("videoInputs must be an array.")?;
    let mut ids = HashSet::new();
    let mut media_ids = HashSet::new();
    for input in inputs {
        let id = input
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or("Video input ID is required.")?;
        if !ids.insert(id) {
            return Err(format!("Duplicate video input ID: {id}"));
        }
        if input.get("title").and_then(Value::as_str).is_none() {
            return Err("Video input title must be a string.".into());
        }
        if input.get("thumbnailPng").is_some_and(|thumbnail| {
            thumbnail
                .as_str()
                .is_none_or(|png| png.len() > 320_000 || !png.starts_with("iVBORw0KGgo"))
        }) {
            return Err("Video input thumbnail must be a bounded PNG image.".into());
        }
        if input
            .get("audioInputId")
            .is_some_and(|id| id.as_str().is_none_or(|id| id.trim().is_empty()))
        {
            return Err("Video input audio source must be an audio input ID.".into());
        }
        let (ndi, camera) = (input.get("ndiSource"), input.get("cameraSource"));
        if ndi.is_some() && camera.is_some() {
            return Err(
                "A video input uses either an NDI source or a camera source, not both.".into(),
            );
        }
        if let Some(source) = ndi {
            let source: crate::ndi_input::NdiSource = serde_json::from_value(source.clone())
                .map_err(|error| format!("Invalid video input NDI source: {error}"))?;
            crate::ndi_input::validate_source(&source)?;
        }
        if let Some(source) = camera {
            let source: crate::camera_devices::CameraSource =
                serde_json::from_value(source.clone())
                    .map_err(|error| format!("Invalid video input camera source: {error}"))?;
            crate::camera_devices::validate_source(&source)?;
        }
        if !input["scale"].is_null()
            && !matches!(input["scale"].as_str(), Some("fit" | "fill" | "stretch"))
        {
            return Err("Video input scale must be fit, fill or stretch.".into());
        }
        if let Some(items) = input.get("mediaItems") {
            for item in items
                .as_array()
                .ok_or("Video input media items must be an array.")?
            {
                let id = item["id"]
                    .as_str()
                    .filter(|id| !id.trim().is_empty())
                    .ok_or("Video input media item ID is required.")?;
                if !media_ids.insert(id)
                    || !valid_scale(&item["scale"])
                    || item["order"].as_u64().is_none()
                {
                    return Err(
                        "Video input media items need unique IDs, a scale, and an order.".into(),
                    );
                }
                if item.get("behavior").is_some_and(|behavior| {
                    !matches!(
                        behavior.as_str(),
                        Some("background" | "foreground" | "video-input")
                    )
                }) || item.get("title").is_some_and(|title| !title.is_string())
                {
                    return Err("Invalid video input media behavior or title.".into());
                }
                if item.get("mediaAlignment").is_some_and(|value| {
                    !matches!(
                        value.as_str(),
                        Some(
                            "Top Left"
                                | "Top Center"
                                | "Top Right"
                                | "Middle Left"
                                | "Middle Center"
                                | "Middle Right"
                                | "Bottom Left"
                                | "Bottom Center"
                                | "Bottom Right"
                        )
                    )
                }) || ["mediaFlipX", "mediaFlipY"]
                    .iter()
                    .any(|key| item.get(key).is_some_and(|value| !value.is_boolean()))
                    || item.get("delaySeconds").is_some_and(|value| {
                        !value
                            .as_f64()
                            .is_some_and(|seconds| seconds.is_finite() && seconds >= 0.)
                    })
                    || item.get("mediaEffectPresetId").is_some_and(|value| {
                        !value.as_str().is_some_and(|id| !id.trim().is_empty())
                    })
                {
                    return Err("Invalid video input media properties.".into());
                }
                if let Some(fields) = item.as_object() {
                    crate::native_compositor::validate_object_color_effects(fields)?;
                }
            }
        }
    }
    Ok(())
}

fn valid_scale(value: &Value) -> bool {
    matches!(value.as_str(), Some("fit" | "fill" | "stretch" | "blur"))
}

pub fn media_scale(scale: &str) -> &'static str {
    match scale {
        "fill" => "Scale to Fill",
        "stretch" => "Stretch to Fill",
        "blur" => "Scale + Blur",
        _ => "Scale to Fit",
    }
}

pub(crate) fn apply_action_settings(slide: &mut Value, settings: &Value) -> Result<(), String> {
    let fields = settings
        .as_object()
        .ok_or("Video input settings must be an object.")?;
    if let Some(behavior) = fields.get("videoInputBehavior") {
        if !matches!(
            behavior.as_str(),
            Some("background" | "foreground" | "video-input")
        ) {
            return Err("Invalid video input behavior.".into());
        }
        slide["videoInputBehavior"] = behavior.clone();
    }
    if let Some(scale) = fields.get("scale") {
        if !valid_scale(scale) {
            return Err("Invalid video input scale.".into());
        }
        slide["layers"][0]["mediaScale"] =
            json!(media_scale(scale.as_str().ok_or("Missing scale.")?));
    }
    if let Some(effects) = fields.get("mediaEffects") {
        crate::native_compositor::validate_object_color_effects(fields)?;
        slide["layers"][0]["mediaEffects"] = effects.clone();
    }
    Ok(())
}

pub fn scene(
    inputs: &[Value],
    active_id: Option<&str>,
    media_id: Option<&str>,
    started_at_ms: Option<u64>,
    width: u32,
    height: u32,
) -> Result<Option<Value>, String> {
    let Some(id) = active_id else { return Ok(None) };
    validate_collection(&json!(inputs))?;
    let input = inputs
        .iter()
        .find(|input| input.get("id").and_then(Value::as_str) == Some(id))
        .ok_or_else(|| format!("Video input is unavailable: {id}"))?;
    let (source_key, source) = ["ndiSource", "cameraSource"]
        .into_iter()
        .find_map(|key| input.get(key).map(|source| (key, source)))
        .ok_or_else(|| format!("Video input has no configured source: {id}"))?;
    let item = if let Some(media_id) = media_id {
        let Some(item) = input["mediaItems"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["id"] == media_id)
        else {
            return Ok(None);
        };
        Some(item)
    } else {
        None
    };
    let scale = media_scale(item.unwrap_or(input)["scale"].as_str().unwrap_or("fit"));
    let mut slide = json!({
        "id": format!("video-input-{}", media_id.unwrap_or(id)), "width": width, "height": height,
        "backgroundEnabled": false,
        "layers": [{"id": id, "type": "Shape", "shape": "rect", "fill": "transparent",
            "fillType": "ndi", source_key: source, "mediaScale": scale,
            "bounds": {"x":0,"y":0,"width":width,"height":height}}]
    });
    if let Some(item) = item {
        if let Some(behavior) = item.get("behavior") {
            slide["videoInputBehavior"] = behavior.clone();
        }
        for field in VISUAL_FIELDS {
            if let Some(value) = item.get(field) {
                slide["layers"][0][field] = value.clone();
            }
        }
        if let Some((started, delay)) = started_at_ms.zip(item["delaySeconds"].as_f64()) {
            slide["videoInputVisibleAtMs"] =
                json!(started.saturating_add((delay * 1000.).round() as u64));
        }
    }
    Ok(Some(slide))
}
