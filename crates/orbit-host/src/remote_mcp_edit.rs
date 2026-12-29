use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::{actions, entries, find, workspace_target, Access, Host};

const MAX_BATCH_EDITS: usize = 50;

pub(super) fn run(app: &Host, name: &str, input: &Value) -> Result<Value, String> {
    let result = if name == "edit.batch" {
        batch(app, input)?
    } else {
        apply(app, name, input)?
    };
    if name != "audio_output.save" && result["changed"] != false {
        let (path, _) = workspace_target(app, text(input, "workspaceId")?)?;
        let _ = app.emit_to(
            "main",
            "workspace-mcp-mutated",
            json!({"workspacePath":path}),
        );
    }
    Ok(result)
}

/// Every edit is checked before the first one runs. Each saves on its own, so a failure keeps the earlier ones.
fn batch(app: &Host, input: &Value) -> Result<Value, String> {
    let edits = entries(input, "edits")?;
    if edits.is_empty() || edits.len() > MAX_BATCH_EDITS {
        return Err(format!("Supply 1 to {MAX_BATCH_EDITS} edits."));
    }
    let registry = actions();
    let mut prepared = Vec::with_capacity(edits.len());
    for (index, edit) in edits.iter().enumerate() {
        let invalid = |message: &str| format!("Nothing was saved. Edit {index}: {message}");
        let name = text(edit, "action").map_err(|error| invalid(&error))?;
        let action = registry
            .iter()
            .find(|action| action.name == name && action.access == Access::Edit)
            .filter(|_| {
                !matches!(
                    name,
                    "edit.batch" | "media.import" | "motion_background.save"
                )
            })
            .ok_or_else(|| invalid(&format!("{name} is not available in a batch.")))?;
        let mut parameters = edit["parameters"].clone();
        let fields = parameters
            .as_object_mut()
            .ok_or_else(|| invalid("Action parameters must be an object."))?;
        if fields.contains_key("workspaceId") || fields.contains_key("revision") {
            return Err(invalid(
                "Supply workspaceId and revision once, for the whole batch.",
            ));
        }
        for key in ["workspaceId", "revision"] {
            fields.insert(key.into(), input[key].clone());
        }
        action
            .validate(&parameters)
            .map_err(|error| invalid(&error))?;
        prepared.push((name, parameters));
    }
    let mut revision = input["revision"].clone();
    let mut results = Vec::with_capacity(prepared.len());
    let mut failed = Value::Null;
    for (index, (name, mut parameters)) in prepared.into_iter().enumerate() {
        parameters["revision"] = revision.clone();
        match apply(app, name, &parameters) {
            Ok(result) => {
                revision = result["revision"].clone();
                results.push(result);
            }
            Err(error) => {
                failed = json!({"index":index,"action":name,"error":error});
                break;
            }
        }
    }
    let changed = results.iter().any(|result| result["changed"] != false);
    Ok(json!({
        "completed":failed.is_null(), "failed":failed, "results":results,
        "revision":revision, "changed":changed
    }))
}

fn apply(app: &Host, name: &str, input: &Value) -> Result<Value, String> {
    let (path, _) = workspace_target(app, text(input, "workspaceId")?)?;
    let path = json!(path);
    let revision = &input["revision"];
    let mut result = match name {
        "timer.edit" => app.invoke(
            "mutateCountdownTimers",
            vec![path.clone(), input["mutation"].clone(), revision.clone()],
        )?,
        "presentation.edit" | "presentation.arrangement" => {
            let mut operation = input["operation"].clone();
            let mutation = match (name, operation["type"].as_str()) {
                (
                    "presentation.edit",
                    Some(
                        "setTitle" | "setOperatorNotes" | "setSlideContents" | "setSlideNotes"
                        | "setSlideName" | "setSlideEnabled" | "setSlidesTheme"
                        | "setSlideDocument" | "setTimeline" | "insertBlankSlide" | "deleteSlide"
                        | "reorderSlide",
                    ),
                ) => json!({"type":"mutateItem","itemId":input["id"],"operation":operation}),
                (
                    "presentation.arrangement",
                    Some(
                        "createArrangement"
                        | "renameArrangement"
                        | "duplicateArrangement"
                        | "setSelectedArrangement"
                        | "deleteArrangement"
                        | "moveArrangement"
                        | "addArrangementSection"
                        | "insertArrangementSection"
                        | "removeArrangementSection"
                        | "moveArrangementSection",
                    ),
                ) => {
                    if operation.get("itemId").is_some() {
                        return Err("Supply the presentation ID as id.".into());
                    }
                    operation["itemId"] = input["id"].clone();
                    operation
                }
                _ => return Err("Unsupported presentation edit.".into()),
            };
            app.invoke(
                "mutatePresentationLibrary",
                vec![path.clone(), mutation, revision.clone()],
            )?
        }
        "playlist.edit" => {
            let mutation = &input["mutation"];
            if !matches!(
                mutation["type"].as_str(),
                Some(
                    "rename"
                        | "addEntry"
                        | "createEntry"
                        | "renameEntry"
                        | "setHeader"
                        | "setEntriesHidden"
                        | "setEntryArrangement"
                        | "setPlaceholderLink"
                        | "deleteEntry"
                        | "reorderEntries"
                )
            ) {
                return Err("Unsupported playlist edit.".into());
            }
            if mutation["type"] == "setPlaceholderLink" {
                if let Some(id) = mutation["linkedItemId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                {
                    let snapshot = app.invoke("readWorkspaceSnapshot", vec![path.clone()])?;
                    if snapshot["revision"] != *revision {
                        return Err("Workspace changed since the supplied revision. Read the playlist again.".into());
                    }
                    find(entries(&snapshot["workspace"], "library")?, &json!(id))?;
                }
            }
            app.invoke(
                "mutatePresentationPlaylist",
                vec![path.clone(), mutation.clone(), revision.clone()],
            )?
        }
        "audio_output.save" => return save_audio_output(app, input, &path),
        "screen.edit" => {
            let mutation = &input["mutation"];
            validate_screen_edit(mutation)?;
            app.invoke(
                "mutateScreenConfig",
                vec![
                    path.clone(),
                    mutation.clone(),
                    input["settingsRevision"].clone(),
                    revision.clone(),
                ],
            )?
        }
        "prop.edit" | "media_library.edit" => {
            let method = if name == "prop.edit" {
                "mutateProps"
            } else {
                "mutateMediaLibrary"
            };
            app.invoke(
                method,
                vec![path.clone(), input["mutation"].clone(), revision.clone()],
            )?
        }
        "theme.delete" | "theme.layout.delete" => {
            let mut response = app.invoke(
                "deleteTheme",
                vec![
                    path.clone(),
                    input["id"].clone(),
                    input["layoutId"].clone(),
                    revision.clone(),
                ],
            )?;
            response["id"] = input["id"].clone();
            response
        }
        _ => {
            let snapshot = app.invoke("readWorkspaceSnapshot", vec![path.clone()])?;
            if snapshot["revision"] != *revision {
                return Err(
                    "Workspace changed since the supplied revision. Read the target again.".into(),
                );
            }
            let workspace = &snapshot["workspace"];
            match name {
                "motion_background.save" => super::motion::save(app, &path, workspace, input)?,
                "theme.save" | "theme.layout.save" => {
                    save_theme(app, &path, workspace, name, input)?
                }
                "media.import" | "media.rename" | "media.delete" => {
                    edit_media(app, &path, workspace, name, input)?
                }
                "macro.save" | "macro.delete" | "message.save" | "message.delete" => {
                    edit_definition(app, &path, workspace, name, input)?
                }
                "look.save" | "look.delete" | "audio_input.save" | "audio_input.delete"
                | "video_input.save" | "video_input.delete" => {
                    edit_preset(app, &path, workspace, name, input)?
                }
                _ => return Err("Unknown workspace edit.".into()),
            }
        }
    };
    let answer = result
        .as_object_mut()
        .ok_or("Invalid workspace edit response.")?;
    for key in ["workspace", "keys", "library"] {
        answer.remove(key);
    }
    Ok(result)
}

fn validate_screen_edit(mutation: &Value) -> Result<(), String> {
    match mutation["type"].as_str() {
        Some(
            "add"
            | "delete"
            | "setLookLayer"
            | "setGroupEnabled"
            | "setStageAssignment"
            | "clearStageAssignment",
        ) => Ok(()),
        Some("update") => {
            let changes = mutation["patch"]
                .as_object()
                .filter(|patch| !patch.is_empty())
                .ok_or("A screen update patch is required.")?;
            for (key, value) in changes {
                let valid = match key.as_str() {
                    "enabled" | "disabled" => value.is_boolean(),
                    "label" | "ndiName" => {
                        value.as_str().is_some_and(|text| !text.trim().is_empty())
                    }
                    "targetId" => value.is_string(),
                    "targetType" => matches!(value.as_str(), Some("display" | "ndi")),
                    "ndiWidth" | "ndiHeight" | "ndiFramerate" => {
                        value.as_u64().is_some_and(|number| number > 0)
                    }
                    "outputFormat"
                    | "ndiAlphaMode"
                    | "contentDestination"
                    | "ndiResolution"
                    | "videoDelay"
                    | "outputLayout"
                    | "projectorCorrection"
                    | "keyFill"
                    | "testPattern" => true,
                    _ => false,
                };
                if !valid {
                    return Err(format!("Invalid or unsupported screen property {key}."));
                }
            }
            Ok(())
        }
        _ => Err("Unsupported screen edit.".into()),
    }
}

fn save_audio_output(app: &Host, input: &Value, path: &Value) -> Result<Value, String> {
    let settings = app.invoke("getSettings", vec![])?;
    if settings["settingsRevision"] != input["settingsRevision"] {
        return Err(
            "Settings changed since the supplied revision. Read audio_output.get again.".into(),
        );
    }
    let section = text(input, "section")?;
    let mut audio = settings["audioSettings"].clone();
    let changes = input["patch"]
        .as_object()
        .filter(|changes| !changes.is_empty())
        .ok_or("A nonempty audio patch is required.")?;
    for (key, value) in changes {
        let valid = match key.as_str() {
            "device" => {
                section != "sdiNdi" && value.as_str().is_some_and(|id| !id.trim().is_empty())
            }
            "deviceLabel" => section != "sdiNdi" && value.is_string(),
            "enabled" => section != "inspector" && value.is_boolean(),
            "delay" => section != "inspector" && value.as_i64().is_some_and(|delay| delay >= 0),
            "level" => value
                .as_f64()
                .is_some_and(|level| (-60.0..=6.0).contains(&level)),
            "routing" => value.is_object(),
            _ => false,
        };
        if !valid {
            return Err(format!(
                "Invalid or unsupported audio property {key} for {section}."
            ));
        }
        audio[section][key] = value.clone();
    }
    let normalized = crate::output_playback::normalize_audio_settings_value(&audio);
    if changes
        .get("routing")
        .is_some_and(|routing| *routing != normalized[section]["routing"])
    {
        return Err("Supply the complete native audio routing map in the format returned by audio_output.get.".into());
    }
    app.invoke(
        "applyAudioSettings",
        vec![normalized, input["settingsRevision"].clone(), path.clone()],
    )
}

fn edit_preset(
    app: &Host,
    path: &Value,
    workspace: &Value,
    name: &str,
    input: &Value,
) -> Result<Value, String> {
    let (domain, operation) = name.split_once('.').ok_or("Invalid preset action.")?;
    let (field, allowed): (&str, &[&str]) = match domain {
        "look" => (
            "audienceLooks",
            &["title", "screenLooks", "transitionSeconds"],
        ),
        "audio_input" => (
            "audioInputs",
            &["title", "behaviorMode", "capture", "linkedVideoInputIds"],
        ),
        "video_input" => (
            "videoInputs",
            &["title", "scale", "cameraSource", "ndiSource"],
        ),
        _ => return Err("Unsupported preset type.".into()),
    };
    let mut presets = entries(workspace, field)?.to_vec();
    let (id, index) = match input.get("id") {
        Some(id) => (
            id.clone(),
            Some(
                presets
                    .iter()
                    .position(|item| item["id"] == *id)
                    .ok_or("Preset was not found.")?,
            ),
        ),
        None => (json!(Uuid::new_v4().to_string()), None),
    };
    if operation == "delete" {
        presets.remove(index.ok_or("A preset ID is required.")?);
    } else {
        let mut preset = index.map_or_else(
            || match domain {
                "audio_input" => json!({"id":id,"behaviorMode":"off","linkedVideoInputIds":[]}),
                "video_input" => json!({"id":id,"scale":"fit"}),
                _ => json!({"id":id,"screenLooks":[]}),
            },
            |index| presets[index].clone(),
        );
        let changes = &input["patch"];
        patch(&mut preset, changes, Some(allowed))?;
        preset["title"] = json!(text(&preset, "title")?.trim());
        let fields = preset
            .as_object_mut()
            .ok_or("A preset must be an object.")?;
        match domain {
            "look" => {
                let settings = app.invoke("getSettings", vec![])?;
                validate_look(&preset, workspace, &settings)?;
            }
            "audio_input" => {
                if fields.get("capture").is_some_and(Value::is_null) {
                    fields.remove("capture");
                }
                if preset.get("capture").is_none()
                    && preset["behaviorMode"] != "off"
                    && (changes.get("behaviorMode").is_some() || changes.get("capture").is_some())
                {
                    return Err("Turn off an audio input when disconnecting its source.".into());
                }
                if preset.get("linkedVideoInputIds").is_some() {
                    for id in entries(&preset, "linkedVideoInputIds")? {
                        find(entries(workspace, "videoInputs")?, id)?;
                    }
                }
            }
            _ => {
                if changes["cameraSource"].is_object() && changes["ndiSource"].is_object() {
                    return Err("Select one camera or NDI source.".into());
                }
                for (source, other) in
                    [("cameraSource", "ndiSource"), ("ndiSource", "cameraSource")]
                {
                    if changes[source].is_object() {
                        fields.remove(other);
                    }
                    if fields.get(source).is_some_and(Value::is_null) {
                        fields.remove(source);
                    }
                }
                if preset.get("scale").is_some()
                    && !matches!(preset["scale"].as_str(), Some("fit" | "fill" | "stretch"))
                {
                    return Err("Video input scale must be fit, fill or stretch.".into());
                }
            }
        }
        if let Some(index) = index {
            presets[index] = preset;
        } else {
            presets.push(preset);
        }
    }
    let mut changes = json!({field:presets});
    if field == "videoInputs" && operation == "delete" {
        let settings = app.invoke("getSettings", vec![])?;
        let effective = crate::effective_workspace_audio_inputs(workspace, &settings);
        let mut inputs = effective
            .as_array()
            .cloned()
            .ok_or("Workspace audio inputs are unavailable.")?;
        let mut changed = false;
        for input in &mut inputs {
            if let Some(links) = input
                .get_mut("linkedVideoInputIds")
                .and_then(Value::as_array_mut)
            {
                let count = links.len();
                links.retain(|link| *link != id);
                changed |= count != links.len();
            }
        }
        if changed {
            changes["audioInputs"] = json!(inputs);
        }
    }
    let answer = app.invoke(
        "saveWorkspaceContent",
        vec![path.clone(), changes, input["revision"].clone()],
    )?;
    Ok(json!({"id":id,"revision":answer["revision"]}))
}

fn validate_look(look: &Value, workspace: &Value, settings: &Value) -> Result<(), String> {
    let screens = crate::effective_workspace_screens(workspace, settings);
    let entries_in_look = entries(look, "screenLooks")?;
    if !entries_in_look.is_empty()
        || screens
            .as_object()
            .into_iter()
            .flatten()
            .any(|(_, screen)| screen["type"] == "audience")
    {
        crate::audience_looks::activation_patches(&screens, look)?;
    }
    for screen in entries_in_look {
        if let Some(layers) = screen.get("lookLayers") {
            let layers = layers.as_object().ok_or("Look layers must be an object.")?;
            if layers.iter().any(|(key, value)| {
                !matches!(
                    key.as_str(),
                    "slide"
                        | "media"
                        | "music"
                        | "props"
                        | "messages"
                        | "announcements"
                        | "videoInput"
                ) || !value.is_boolean()
            }) {
                return Err(
                    "Look layers must name supported layers and use boolean values.".into(),
                );
            }
        }
        if let Some(mask) = screen.get("maskId").filter(|value| !value.is_null()) {
            let mask = mask.as_str().ok_or("Mask ID must be a string.")?;
            if !mask.is_empty() {
                find(entries(workspace, "masks")?, &json!(mask))?;
            }
        }
        if let Some(theme) = screen
            .get("presentationThemeId")
            .filter(|value| !value.is_null())
        {
            let theme = theme
                .as_str()
                .ok_or("Presentation theme ID must be a string.")?;
            if !theme.is_empty() {
                let (theme, layout) = theme
                    .split_once("::")
                    .ok_or("A combined theme and layout ID is required.")?;
                let theme = find(entries(workspace, "themes")?, &json!(theme))?;
                find(entries(theme, "slides")?, &json!(layout))?;
            }
        }
    }
    Ok(())
}

fn edit_media(
    app: &Host,
    path: &Value,
    workspace: &Value,
    name: &str,
    input: &Value,
) -> Result<Value, String> {
    let mut media = entries(workspace, "media")?.to_vec();
    let id = if name != "media.import" {
        let id = &input["id"];
        let index = media
            .iter()
            .position(|asset| asset["id"] == *id)
            .ok_or("Media asset was not found.")?;
        let item = &mut media[index];
        if entries(workspace, "mediaLibraries")?
            .iter()
            .any(|library| library["id"] == item["libraryId"] && library["type"] == "smart")
        {
            return Err("Edit this file in its smart playlist folder.".into());
        }
        if name == "media.rename" {
            item["title"] = json!(text(input, "title")?.trim());
        } else {
            media.remove(index);
        }
        id.clone()
    } else {
        let source = std::path::Path::new(text(input, "path")?);
        if !source.is_absolute() {
            return Err("Supply an absolute path on this computer.".into());
        }
        let source = source
            .canonicalize()
            .map_err(|error| format!("Media file is unavailable: {error}"))?;
        if !source.is_file() {
            return Err("The media source must be a file.".into());
        }
        let extension = source
            .extension()
            .and_then(|value| value.to_str())
            .ok_or("Media file extension is required.")?;
        let kind = crate::workspace::media_type_for_extension(&extension.to_ascii_lowercase());
        if !matches!(kind, "image" | "video" | "audio") {
            return Err("Unsupported media file extension.".into());
        }
        let library = find(entries(workspace, "mediaLibraries")?, &input["libraryId"])?;
        let media_type = if kind == "audio" { "audio" } else { "graphics" };
        if library["type"] != "playlist" || library["mediaType"] != media_type {
            return Err(format!("Choose an existing {media_type} playlist."));
        }
        let title = source
            .file_stem()
            .and_then(|value| value.to_str())
            .ok_or("Media file name must be text.")?;
        let id = json!(Uuid::new_v4().to_string());
        let mut item = json!({"id":id,"title":title,"type":kind,"sourcePath":source,"libraryId":input["libraryId"]});
        if let Some(fields) = item.as_object_mut() {
            crate::general_settings_options::apply(fields);
        }
        media.push(item);
        id
    };
    let answer = app.invoke(
        "saveMediaSettings",
        vec![path.clone(), json!(media), input["revision"].clone()],
    )?;
    Ok(json!({"id":id,"revision":answer["revision"]}))
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value[key]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| format!("{key} must be a nonempty string."))
}

fn patch(value: &mut Value, changes: &Value, allowed: Option<&[&str]>) -> Result<(), String> {
    let changes = changes
        .as_object()
        .filter(|changes| !changes.is_empty())
        .ok_or("A nonempty patch is required.")?;
    for (field, change) in changes {
        if field == "id" || allowed.is_some_and(|allowed| !allowed.contains(&field.as_str())) {
            return Err(format!(
                "Field {field} cannot be changed through this action."
            ));
        }
        value[field] = change.clone();
    }
    Ok(())
}

fn save_theme(
    app: &Host,
    path: &Value,
    workspace: &Value,
    name: &str,
    input: &Value,
) -> Result<Value, String> {
    let mut theme = match input.get("id") {
        Some(id) => find(entries(workspace, "themes")?, id)?.clone(),
        None => json!({"id":Uuid::new_v4().to_string()}),
    };
    let mut layout_id = Value::Null;
    if name == "theme.save" {
        patch(&mut theme, &input["patch"], None)?;
    } else {
        let mut layout = input["layout"].clone();
        let slides = theme["slides"]
            .as_array_mut()
            .ok_or("Theme layouts must be an array.")?;
        if let Some(id) = input.get("layoutId") {
            let slot = slides
                .iter_mut()
                .find(|slide| slide["id"] == *id)
                .ok_or("Theme layout was not found.")?;
            if layout.get("id").is_some_and(|supplied| supplied != id) {
                return Err("The layout ID must match layoutId.".into());
            }
            layout["id"] = id.clone();
            *slot = layout;
            layout_id = id.clone();
        } else {
            layout_id = json!(Uuid::new_v4().to_string());
            layout["id"] = layout_id.clone();
            slides.push(layout);
        }
    }
    text(&theme, "title")?;
    let mut ids = std::collections::HashSet::new();
    for layout in entries(&theme, "slides")? {
        if !ids.insert(text(layout, "id")?) {
            return Err("Theme layout IDs must be unique.".into());
        }
        text(layout, "name")?;
        entries(layout, "layers")?;
        for key in ["width", "height"] {
            if !layout[key]
                .as_f64()
                .is_some_and(|size| (1.0..=16384.0).contains(&size))
            {
                return Err(format!("Layout {key} must be between 1 and 16384."));
            }
        }
    }
    let id = theme["id"].clone();
    let result = app.invoke(
        "saveTheme",
        vec![path.clone(), theme, input["revision"].clone()],
    )?;
    Ok(json!({"id":id,"layoutId":layout_id,"revision":result["revision"]}))
}

fn edit_definition(
    app: &Host,
    path: &Value,
    workspace: &Value,
    name: &str,
    input: &Value,
) -> Result<Value, String> {
    let is_macro = name.starts_with("macro.");
    let field = if is_macro { "macros" } else { "messages" };
    let mut definitions = entries(workspace, field)?.to_vec();
    let id = input
        .get("id")
        .cloned()
        .unwrap_or_else(|| json!(Uuid::new_v4().to_string()));
    let position = if input.get("id").is_some() {
        Some(
            definitions
                .iter()
                .position(|item| item["id"] == id)
                .ok_or("Definition was not found.")?,
        )
    } else {
        None
    };
    if name.ends_with(".delete") {
        definitions.remove(position.ok_or("A definition ID is required.")?);
    } else {
        let mut item = position.map_or_else(
            || {
                if is_macro {
                    json!({"id":id,"actions":[],"collectionIds":[]})
                } else {
                    json!({"id":id,"text":"","clearType":"manual","tokens":[],"tokenValues":{}})
                }
            },
            |index| definitions[index].clone(),
        );
        let changes = &input["patch"];
        let allowed: &[_] = if is_macro {
            &["title", "actions", "collectionIds"]
        } else {
            &[
                "title",
                "text",
                "themeId",
                "themeSlideId",
                "clearType",
                "clearAfterSeconds",
                "tokens",
                "tokenValues",
            ]
        };
        patch(&mut item, changes, Some(allowed))?;
        item["title"] = json!(text(&item, "title")?.trim());
        if is_macro {
            if changes.get("actions").is_some() {
                validate_actions(workspace, &item)?;
            }
        } else {
            validate_message(workspace, &mut item)?;
        }
        if let Some(index) = position {
            definitions[index] = item;
        } else {
            definitions.push(item);
        }
    }
    let mut changes = json!({field:definitions});
    if is_macro {
        let mut collections = entries(workspace, "macroCollections")?.to_vec();
        if let Some(item) = definitions.iter_mut().find(|item| item["id"] == id) {
            if collections.is_empty() {
                collections.push(json!({"id":Uuid::new_v4().to_string(),"title":"Default Collection","macroOrder":[]}));
            }
            let memberships = item["collectionIds"]
                .as_array_mut()
                .ok_or("collectionIds must be an array.")?;
            if memberships.is_empty() {
                memberships.push(collections[0]["id"].clone());
            }
            let mut seen = std::collections::HashSet::new();
            for member in memberships {
                let key = member.as_str().ok_or("Collection IDs must be strings.")?;
                if !seen.insert(key) || !collections.iter().any(|entry| entry["id"] == *member) {
                    return Err(
                        "Macro collection IDs must be distinct and refer to existing collections."
                            .into(),
                    );
                }
            }
        }
        for collection in &mut collections {
            let mut members = definitions
                .iter()
                .filter(|item| {
                    item["collectionIds"]
                        .as_array()
                        .is_some_and(|ids| ids.contains(&collection["id"]))
                })
                .map(|item| item["id"].clone())
                .collect::<Vec<_>>();
            if let Some(order) = collection
                .get_mut("macroOrder")
                .and_then(Value::as_array_mut)
            {
                order.retain(|id| members.contains(id));
                members.retain(|id| !order.contains(id));
                order.extend(members);
            }
        }
        changes[field] = json!(definitions);
        changes["macroCollections"] = json!(collections);
    }
    let result = app.invoke(
        "saveWorkspaceContent",
        vec![path.clone(), changes, input["revision"].clone()],
    )?;
    Ok(json!({"id":id,"revision":result["revision"]}))
}

fn validate_actions(workspace: &Value, item: &Value) -> Result<(), String> {
    let mut ids = std::collections::HashSet::new();
    for action in entries(item, "actions")? {
        if !ids.insert(text(action, "id")?) {
            return Err("Macro action IDs must be unique.".into());
        }
        let kind = text(action, "type")?;
        if action.as_object().is_some_and(|fields| {
            fields.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "id" | "type" | "targetId" | "targetLayer" | "value"
                )
            })
        }) {
            return Err("The macro action contains unsupported fields.".into());
        }
        match kind {
            "clear"
                if matches!(
                    action["targetLayer"].as_str(),
                    Some(
                        "all"
                            | "slide"
                            | "background"
                            | "prop"
                            | "audio"
                            | "messages"
                            | "video-input"
                            | "announcements"
                    )
                ) => {}
            "prop" | "message" if matches!(action["value"].as_str(), Some("show" | "clear")) => {
                if kind == "prop" || action["value"] == "show" {
                    text(action, "targetId")?;
                    let field = if kind == "prop" { "props" } else { "messages" };
                    find(entries(workspace, field)?, &action["targetId"])?;
                }
            }
            "media" => {
                text(action, "targetId")?;
                find(entries(workspace, "media")?, &action["targetId"])?;
            }
            _ => return Err(format!("Invalid or unsupported macro action {kind}.")),
        }
    }
    Ok(())
}

fn validate_message(workspace: &Value, message: &mut Value) -> Result<(), String> {
    let theme = find(entries(workspace, "themes")?, &message["themeId"])?;
    let slides = entries(theme, "slides")?;
    if slides.is_empty() {
        return Err("The message theme must have a layout.".into());
    }
    if let Some(layout) = message
        .get("themeSlideId")
        .filter(|layout| !layout.is_null() && layout.as_str() != Some(""))
    {
        find(slides, layout)?;
    }
    let content = message["text"]
        .as_str()
        .ok_or("Message text must be a string.")?;
    let tokens = message
        .get("tokens")
        .map_or(Ok(&[][..]), |_| entries(message, "tokens"))?;
    let empty = Map::new();
    let values = message.get("tokenValues").map_or(Ok(&empty), |value| {
        value.as_object().ok_or("tokenValues must be an object.")
    })?;
    let mut names = std::collections::HashSet::new();
    let mut ids = std::collections::HashSet::new();
    for token in tokens {
        let name = text(token, "name")?;
        if name.contains(['{', '}']) || !names.insert(name) || !ids.insert(text(token, "id")?) {
            return Err(
                "Message token names and IDs must be unique and names cannot contain braces."
                    .into(),
            );
        }
        match token["type"].as_str() {
            Some("text") if values.get(name).is_some_and(Value::is_string) => {}
            Some("timer") => {
                find(entries(workspace, "countdownTimers")?, &token["timerId"])?;
            }
            _ => {
                return Err(
                    "Use a text token with a string value or a timer token with an existing timer."
                        .into(),
                )
            }
        }
    }
    if values
        .iter()
        .any(|(name, value)| !value.is_string() || !names.contains(name.as_str()))
    {
        return Err("Message token values must match declared tokens.".into());
    }
    if crate::remote_definitions::placeholders(content)
        .iter()
        .any(|name| !names.contains(name))
    {
        return Err("Message text references an undefined token.".into());
    }
    match message["clearType"].as_str() {
        Some("after-time")
            if message["clearAfterSeconds"]
                .as_f64()
                .is_some_and(|seconds| seconds > 0.0) =>
        {
            return Ok(())
        }
        Some("after-timers") if tokens.iter().any(|token| token["type"] == "timer") => {}
        Some("manual") => {}
        _ => return Err(
            "Use manual, after-time with a positive duration, or after-timers with a timer token."
                .into(),
        ),
    }
    if let Some(object) = message.as_object_mut() {
        object.remove("clearAfterSeconds");
    }
    Ok(())
}
