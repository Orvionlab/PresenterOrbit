use super::{entries, find, Host};
use crate::motion_background::{
    is_native_design, presets, Design, Filter, Finish, Layer, Look, Overlay, Timer,
};
use serde_json::{json, Value};

pub(super) fn catalog() -> Value {
    json!({
        "presets": presets::preset_keys().collect::<Vec<_>>(),
        "looks": presets::LOOKS.map(|(look, ..)| look).as_slice(),
        "overlays": presets::EFFECTS.map(|(kind, _)| kind),
        "finishes": presets::FINISHES.map(|(kind, _)| kind),
        "palettes": presets::PALETTES,
        "examples": {
            "scene": Layer::scene(Look::Aurora),
            "overlay": Layer::new(Overlay::Stars, Design::default().light_color),
            "filter": Filter::new(Finish::Reeded),
            "timer": Timer::default()
        }
    })
}

fn expanded(design: Design) -> Value {
    let mut value = json!(design);
    value["studio"] = json!(design.studio);
    value["style"] = json!(design.style());
    value
}

pub(super) fn preset(key: &Value) -> Result<Value, String> {
    key.as_str()
        .and_then(presets::preset_design)
        .map(expanded)
        .ok_or_else(|| "Unknown moving background preset. See motion_background.catalog.".into())
}

fn merge(target: &mut Value, changes: &Value) {
    if let (Some(fields), Some(updates)) = (target.as_object_mut(), changes.as_object()) {
        for (key, value) in updates {
            if key == "audioSource" {
                // Track and input are mutually exclusive enum variants.
                fields.insert(key.clone(), value.clone());
            } else {
                merge(fields.entry(key).or_insert(Value::Null), value);
            }
        }
    } else {
        *target = changes.clone();
    }
}

pub(super) fn save(
    app: &Host,
    path: &Value,
    workspace: &Value,
    input: &Value,
) -> Result<Value, String> {
    if (input["mode"] == "still") != input.get("stillPhase").is_some() {
        return Err("stillPhase is required for still mode and forbidden otherwise.".into());
    }
    let mut design = match (input.get("preset"), input.get("id"), input.get("sourceId")) {
        (Some(key), None, None) => preset(key)?,
        (None, Some(id), None) | (None, None, Some(id)) => {
            let item = find(entries(workspace, "media")?, id)?;
            if !is_native_design(item) {
                return Err("Select a native moving background.".into());
            }
            expanded(
                serde_json::from_value(item["motionBackground"].clone())
                    .map_err(|error| format!("Invalid stored moving background: {error}"))?,
            )
        }
        _ => return Err("Supply exactly one of preset, id or sourceId.".into()),
    };
    if let Some(changes) = input.get("design") {
        merge(&mut design, changes);
    }
    let request = json!({
        "id": input["id"], "title": input["title"], "design": design,
        "live": input["mode"] == "live", "still_phase": input["stillPhase"]
    });
    let result = app.invoke(
        "saveMotionBackground",
        vec![path.clone(), request, input["revision"].clone()],
    )?;
    Ok(
        json!({"id":result["motionBackgroundId"],"revision":result["revision"],"mode":input["mode"]}),
    )
}
