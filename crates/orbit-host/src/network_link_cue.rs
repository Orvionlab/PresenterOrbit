//! Native cue identities mapped to Network Link's authored indexes.
use serde_json::{json, Value};
pub fn cue(workspace: &impl crate::WorkspaceRead, live: &Value) -> Result<Option<Value>, String> {
    let Some(item) = workspace.presentation(&live["liveItemId"]) else {
        return Ok(None);
    };
    let playlists = workspace["playlist"].as_array().into_iter().flatten();
    if let Some((playlist_index, playlist)) = playlists
        .enumerate()
        .find(|(_, p)| p["id"] == live["livePlaylistId"])
    {
        let entries = playlist["items"].as_array().into_iter().flatten();
        let (entry_index, entry) = entries
            .enumerate()
            .find(|(_, e)| e["id"] == live["livePlaylistEntryId"])
            .ok_or("Network Link playlist occurrence is unavailable.")?;
        let arrangement = live["liveItem"]["selectedArrangementId"]
            .as_str()
            .or_else(|| entry["arrangementId"].as_str())
            .unwrap_or_else(|| crate::authoring::selected_arrangement_id(item));
        let cues = crate::Host::presentation_cues(item, arrangement, entry["id"].as_str())?;
        let index = index(&cues, live)?;
        return Ok(Some(with_build(
            json!({"type":"playlist","playlistIndex":playlist_index,"entryIndex":entry_index,"slideIndex":index}),
            live,
        )));
    }
    let libraries = workspace["libraries"].as_array().into_iter().flatten();
    let Some((library_index, presentation_index)) = libraries.enumerate().find_map(|(i, l)| {
        l["itemIds"]
            .as_array()
            .and_then(|ids| ids.iter().position(|id| *id == item["id"]))
            .map(|p| (i, p))
    }) else {
        return Err("Network Link library membership is unavailable.".into());
    };
    let cues = crate::Host::presentation_cues(
        item,
        crate::authoring::selected_arrangement_id(item),
        None,
    )?;
    Ok(Some(with_build(
        json!({"type":"library","libraryIndex":library_index,"presentationIndex":presentation_index,"slideIndex":index(&cues,live)?}),
        live,
    )))
}
fn with_build(mut cue: Value, live: &Value) -> Value {
    if let Some(step) = live["liveBuildStep"].as_u64().filter(|step| *step > 0) {
        cue["buildStep"] = json!(step);
    }
    cue
}
fn index(cues: &[Value], live: &Value) -> Result<usize, String> {
    cues.iter()
        .position(|s| {
            s["id"] == live["liveSlideId"]
                && (live["liveCueInstanceId"].is_null()
                    || s["arrangementInstanceId"] == live["liveCueInstanceId"])
        })
        .ok_or_else(|| "Network Link cue occurrence is unavailable.".into())
}

/// The link cue that repeats an operator's action; `None` for an action Network Link does not carry.
pub(crate) fn action(
    workspace: &impl crate::WorkspaceRead,
    action: &Value,
) -> Result<Option<Value>, String> {
    let details = &action["details"];
    let (control, field) = match action["type"].as_str() {
        Some("macro") => ("macro", "macros"),
        Some("prop") => ("prop", "props"),
        Some("timer") => ("timer", "countdownTimers"),
        Some("message") => ("message", "messages"),
        Some("clear") if action["targetLayer"] == "messages" => {
            return Ok(Some(
                json!({"type":"showControl","control":"message","action":"clear"}),
            ))
        }
        Some("clear") => {
            return Ok(Some(
                json!({"type":"showControl","control":"clear","action":action["targetLayer"]}),
            ))
        }
        Some("clear-group") => ("clear", "clearGroups"),
        Some("media") => return media(workspace, action).map(Some),
        _ => return Ok(None),
    };
    let (index, target) = workspace[field]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .find(|(_, entry)| entry["id"] == action["targetId"])
        .ok_or_else(|| format!("Network Link {control} position is unavailable."))?;
    let (operation, values) = match control {
        "macro" => ("trigger", None),
        "clear" => {
            let groups = workspace[field].as_array().map(Vec::as_slice);
            // Every computer has its own Clear All, wherever it is in the list.
            if crate::clear_groups::builtin(groups.unwrap_or_default()) == Some(target) {
                return Ok(Some(
                    json!({"type":"showControl","control":"clear","action":"all"}),
                ));
            }
            ("group", None)
        }
        "timer" => {
            let operation = action["value"].as_str().unwrap_or("start");
            let values = (operation == "increment")
                .then(|| json!({"incrementSeconds": details["incrementSeconds"]}));
            (operation, values)
        }
        "prop" => (
            action["value"].as_str().unwrap_or("show"),
            Some(json!({
                "singleMode": details["singleMode"] == true,
                "autoClearEnabled": details["autoClearEnabled"] == true,
                "autoClearSeconds": details["autoClearSeconds"],
            })),
        ),
        _ => {
            let tokens = target["tokens"].as_array().into_iter().flatten();
            let values = tokens
                .enumerate()
                .filter(|(_, token)| token["type"] == "text")
                .filter_map(|(position, token)| {
                    let name = token["name"].as_str()?;
                    let value = Some(&details["tokenValues"][name])
                        .filter(|value| value.is_string())
                        .unwrap_or(&target["tokenValues"][name]);
                    value
                        .is_string()
                        .then(|| (position.to_string(), value.clone()))
                })
                .collect::<serde_json::Map<_, _>>();
            (
                "show",
                (!values.is_empty()).then(|| json!({"tokenValues": values})),
            )
        }
    };
    let mut cue = json!({"type":"showControl","control":control,"index":index,"action":operation});
    if let Some(values) = values {
        cue["values"] = values;
    }
    Ok(Some(cue))
}

/// A file can be in several bins: the one the operator took it from names the position.
fn media(workspace: &impl crate::WorkspaceRead, action: &Value) -> Result<Value, String> {
    let bins = crate::remote_media::catalog(workspace)?;
    let position = |bin: &Value| {
        bin["items"]
            .as_array()?
            .iter()
            .position(|item| item["id"] == action["targetId"])
    };
    let bins = || bins.as_array().into_iter().flatten().enumerate();
    let (bin, item) = bins()
        .filter(|(_, bin)| bin["id"] == action["libraryId"])
        .chain(bins())
        .find_map(|(index, bin)| Some((index, position(bin)?)))
        .ok_or("Network Link media position is unavailable.")?;
    Ok(json!({"type":"media","binIndex":bin,"itemIndex":item,"action":action["value"]}))
}
