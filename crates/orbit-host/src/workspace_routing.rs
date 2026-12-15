use std::path::Path;

use serde_json::{json, Map, Value};

pub(crate) const ROUTING: &str = "workspaceRouting";
pub(crate) const PENDING: &str = "pendingWorkspaceRouting";

const SCREEN_BINDINGS: &[&str] = &[
    "enabled",
    "targetType",
    "targetId",
    "ndiName",
    "ndiResolution",
    "ndiWidth",
    "ndiHeight",
    "ndiFramerate",
    "ndiAlphaMode",
    "outputFormat",
    "videoDelay",
    "projectorCorrection",
    "keyFill",
];
const DEVICE_BINDINGS: &[&str] = &["target", "color", "cornerPin", "alpha"];

pub(crate) fn repair_saved_screen_canvases(settings: &mut Value) {
    if let Some(screens) = settings.get_mut("screenConfig") {
        repair_layout_canvases(screens);
    }
    // Compare and promote routing journal entries in the same form as the saved screen map.
    if let Some(pending) = settings.get_mut(PENDING).and_then(Value::as_object_mut) {
        for update in pending.values_mut() {
            for key in ["previousScreens", "screens"] {
                if let Some(screens) = update.get_mut(key) {
                    repair_layout_canvases(screens);
                }
            }
        }
    }
}

fn repair_layout_canvases(screens: &mut Value) {
    for (id, screen) in screens.as_object_mut().into_iter().flatten() {
        // Older routing writes could leave a valid canvas size from the previous layout.
        let valid_canvas = screen
            .get("canvasSize")
            .and_then(|size| {
                serde_json::from_value::<crate::output_canvas::CanvasSize>(size.clone()).ok()
            })
            .is_some_and(|size| size.validate().is_ok());
        if !valid_canvas || screen.get("outputLayout").is_none_or(Value::is_null) {
            continue;
        }
        if let Ok(size) = crate::output_layout::OutputLayout::from_screen(id, screen)
            .and_then(|layout| layout.canvas())
        {
            screen["canvasSize"] = json!(size);
        }
    }
}

pub(crate) fn workspace_id(workspace: &Value) -> Result<&str, String> {
    workspace["id"]
        .as_str()
        .filter(|id| uuid::Uuid::parse_str(id).is_ok())
        .ok_or_else(|| "Workspace ID is missing or invalid.".to_string())
}

fn local<'a>(workspace: &Value, settings: &'a Value) -> &'a Value {
    workspace["id"]
        .as_str()
        .map_or(&Value::Null, |id| &settings[ROUTING][id])
}

pub(crate) fn update_settings(
    settings: &Value,
    workspace: &Value,
    field: &str,
    value: Value,
) -> Result<Value, String> {
    let id = workspace_id(workspace)?;
    let mut next = settings.clone();
    next[ROUTING][id][field] = value;
    Ok(next)
}

pub(crate) fn write_settings(app: &crate::Host, settings: &Value) -> Result<(), String> {
    let mut settings = settings.clone();
    if let Some(settings) = settings.as_object_mut() {
        settings.remove("settingsRevision");
    }
    let bytes = serde_json::to_vec_pretty(&settings).map_err(|error| error.to_string())?;
    crate::write_settings_file(&crate::settings_path(app)?, &bytes)
}

fn clear_pending(settings: &mut Value, id: &str) {
    if let Some(pending) = settings.get_mut(PENDING).and_then(Value::as_object_mut) {
        pending.remove(id);
    }
}

/// Reconcile a mixed edit before serving or modifying the workspace's bindings.
pub(crate) fn recover(
    app: &crate::Host,
    path: &Path,
    workspace: &Value,
    settings: &mut Value,
) -> Result<(), String> {
    let id = workspace_id(workspace)?;
    if let Some(pending) = settings[PENDING].get(id) {
        let token = pending["token"]
            .as_str()
            .ok_or("Pending routing update has no token.")?;
        if crate::workspace::has_routing_commit(path, token)? {
            let bindings = pending["bindings"].clone();
            let screens = pending
                .get("screens")
                .cloned()
                .filter(|_| pending["previousScreens"] == settings["screenConfig"]);
            let groups = pending
                .get("groupSettings")
                .cloned()
                .filter(|_| pending["previousGroupSettings"] == settings["groupSettings"]);
            let labels = pending.get("slideLabels").cloned().filter(|_| {
                pending["previousSlideLabels"] == settings["generalSettings"]["slideLabels"]
            });
            if let Some(groups) = groups {
                settings["groupSettings"] = groups;
            }
            if let Some(labels) = labels {
                settings["generalSettings"]["slideLabels"] = labels;
            }
            settings[ROUTING][id] = bindings;
            if let Some(screens) = screens {
                settings["screenConfig"] = screens;
            }
        }
        clear_pending(settings, id);
        write_settings(app, settings)?;
    }
    Ok(())
}

/// A durable settings candidate becomes active only after SQLite records its commit token.
pub(crate) fn save(
    app: &crate::Host,
    path: &Path,
    workspace: Value,
    current: &Value,
    next: &Value,
    patch: &Value,
) -> Result<Value, String> {
    let id = workspace_id(&workspace)?.to_owned();
    let labels_changed =
        current["generalSettings"]["slideLabels"] != next["generalSettings"]["slideLabels"];
    let groups_changed = current["groupSettings"] != next["groupSettings"];
    let changed = groups_changed
        || labels_changed
        || current[ROUTING][&id] != next[ROUTING][&id]
        || current["screenConfig"] != next["screenConfig"];
    let empty_patch = patch.as_object().is_some_and(Map::is_empty);
    if !changed {
        return if empty_patch {
            Ok(workspace)
        } else {
            crate::workspace::save_workspace(path, patch)
        };
    }
    if empty_patch {
        write_settings(app, next)?;
        return Ok(workspace);
    }
    let token = uuid::Uuid::new_v4().to_string();
    let mut candidate = current.clone();
    candidate[PENDING][&id] = json!({ "token": token, "bindings": next[ROUTING][&id] });
    if groups_changed {
        candidate[PENDING][&id]["previousGroupSettings"] = current["groupSettings"].clone();
        candidate[PENDING][&id]["groupSettings"] = next["groupSettings"].clone();
    }
    if labels_changed {
        candidate[PENDING][&id]["previousSlideLabels"] =
            current["generalSettings"]["slideLabels"].clone();
        candidate[PENDING][&id]["slideLabels"] = next["generalSettings"]["slideLabels"].clone();
    }
    if current["screenConfig"] != next["screenConfig"] {
        candidate[PENDING][&id]["previousScreens"] = current["screenConfig"].clone();
        candidate[PENDING][&id]["screens"] = next["screenConfig"].clone();
    }
    write_settings(app, &candidate)?;
    let result = crate::workspace::save_workspace_with_routing(path, workspace, patch, &token);
    if crate::workspace::has_routing_commit(path, &token)? {
        // SQLite already committed the records. Keep the durable candidate for the next recovery if promotion fails.
        if let Err(error) = write_settings(app, next) {
            eprintln!("Workspace routing promotion deferred: {error}");
        }
        return result.or_else(|_| crate::workspace::read_workspace(path));
    } else {
        write_settings(app, current)?;
    }
    result
}

fn take_fields(object: &mut Map<String, Value>, fields: &[&str]) -> Map<String, Value> {
    fields
        .iter()
        .filter_map(|field| object.remove(*field).map(|value| ((*field).into(), value)))
        .collect()
}

pub(crate) fn split_screens(screens: &Value) -> Result<(Value, Value), String> {
    let mut portable = screens
        .as_object()
        .cloned()
        .ok_or("Screen configuration must be an object.")?;
    let mut bindings = Map::new();
    for (id, screen) in &mut portable {
        let screen = screen
            .as_object_mut()
            .ok_or("Screen configuration must be an object.")?;
        let mut binding = take_fields(screen, SCREEN_BINDINGS);
        if let Some(layout) = screen
            .get_mut("outputLayout")
            .filter(|layout| !layout.is_null())
        {
            let mut parsed: crate::output_layout::OutputLayout =
                serde_json::from_value(layout.clone()).map_err(|error| error.to_string())?;
            let mut devices = Map::new();
            for output in &mut parsed.outputs {
                let mut device = serde_json::to_value(&*output)
                    .map_err(|error| error.to_string())?
                    .as_object()
                    .cloned()
                    .ok_or("Output device must be an object.")?;
                devices.insert(
                    output.id.clone(),
                    Value::Object(take_fields(&mut device, DEVICE_BINDINGS)),
                );
                output.target = crate::output_layout::DeviceTarget::placeholder(
                    parsed.tile_width,
                    parsed.tile_height,
                );
                output.color = crate::output_layout::OutputColor::default();
                output.corner_pin = None;
                output.alpha = None;
            }
            *layout = serde_json::to_value(parsed).map_err(|error| error.to_string())?;
            binding.insert("devices".into(), Value::Object(devices));
        }
        bindings.insert(id.clone(), Value::Object(binding));
    }
    Ok((Value::Object(portable), Value::Object(bindings)))
}

pub(crate) fn split_audio_inputs(inputs: &Value) -> Result<(Value, Value), String> {
    crate::audio_input_config::validate_collection(inputs)?;
    let mut inputs = inputs
        .as_array()
        .cloned()
        .ok_or("Audio inputs must be an array.")?;
    let mut bindings = Map::new();
    for input in &mut inputs {
        let id = input["id"]
            .as_str()
            .ok_or("Audio input ID is required.")?
            .to_owned();
        if let Some(capture) = input
            .as_object_mut()
            .and_then(|input| input.remove("capture"))
        {
            bindings.insert(id, capture);
        }
    }
    Ok((Value::Array(inputs), Value::Object(bindings)))
}

/// Overlay logical show configuration on the screen definitions and destinations of this computer.
pub fn effective_workspace_screens(workspace: &Value, settings: &Value) -> Value {
    let machine = crate::settings::normalize_screen_config_value(&settings["screenConfig"]);
    let mut screens = machine.as_object().cloned().unwrap_or_default();
    let Ok((portable, _)) = split_screens(&workspace["screenConfig"]) else {
        return machine;
    };
    for (id, logical) in portable.as_object().into_iter().flatten() {
        let local = screens.entry(id.clone()).or_insert_with(|| json!({}));
        let hardware_layout = local.get("outputLayout").cloned();
        if let Some((local, logical)) = local.as_object_mut().zip(logical.as_object()) {
            local.extend(logical.clone());
        }
        let Some(outputs) = local
            .get_mut("outputLayout")
            .and_then(|layout| layout.get_mut("outputs"))
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        let Some(devices) = hardware_layout
            .as_ref()
            .and_then(|layout| layout["outputs"].as_array())
        else {
            continue;
        };
        for output in outputs {
            if let Some(device) = devices.iter().find(|device| device["id"] == output["id"]) {
                for field in DEVICE_BINDINGS {
                    if let Some(value) = device.get(*field) {
                        output[*field] = value.clone();
                    }
                }
            }
        }
    }
    crate::settings::normalize_screen_config_value(&Value::Object(screens))
}

/// Update only the machine fields changed by this screen edit.
pub(crate) fn update_machine_screens(
    settings: &Value,
    before: &Value,
    after: &Value,
    deleted: Option<&str>,
) -> Result<Value, String> {
    let machine = crate::settings::normalize_screen_config_value(&settings["screenConfig"]);
    let mut machine = machine
        .as_object()
        .cloned()
        .ok_or("Machine screens must be an object.")?;
    let (_, old_bindings) = split_screens(before)?;
    let (_, new_bindings) = split_screens(after)?;
    if let Some(deleted) = deleted {
        machine.remove(deleted);
    }
    for (id, screen) in after.as_object().into_iter().flatten() {
        if old_bindings[id] == new_bindings[id] && before.get(id).is_some() {
            continue;
        }
        let local = machine.entry(id.clone()).or_insert_with(|| {
            json!({
                "type":screen["type"], "label":screen["label"]
            })
        });
        let local = local
            .as_object_mut()
            .ok_or("Machine screen must be an object.")?;
        for key in SCREEN_BINDINGS {
            if let Some(value) = screen.get(*key) {
                local.insert((*key).to_owned(), value.clone());
            } else {
                local.remove(*key);
            }
        }
        if old_bindings[id]["devices"] != new_bindings[id]["devices"] {
            for key in ["outputLayout", "canvasSize"] {
                if let Some(value) = screen.get(key) {
                    local.insert(key.into(), value.clone());
                } else {
                    local.remove(key);
                }
            }
        }
    }
    Ok(crate::settings::normalize_screen_config_value(
        &Value::Object(machine),
    ))
}

pub fn effective_workspace_audio_inputs(workspace: &Value, settings: &Value) -> Value {
    let mut inputs = workspace["audioInputs"].clone();
    let bindings = &local(workspace, settings)["audioInputs"];
    if let Some(inputs) = inputs.as_array_mut() {
        for input in inputs {
            if let Some(capture) = input["id"].as_str().and_then(|id| bindings.get(id)) {
                input["capture"] = capture.clone();
            }
        }
    }
    inputs
}

pub(crate) fn strip(workspace: &mut Value) -> Result<(), String> {
    workspace["screenConfig"] = split_screens(&workspace["screenConfig"])?.0;
    workspace["audioInputs"] = split_audio_inputs(&workspace["audioInputs"])?.0;
    Ok(())
}
