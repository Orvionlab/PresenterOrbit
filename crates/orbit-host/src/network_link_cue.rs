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
    let control =
        |control: &str| json!({"type":"showControl","control":control,"action":action["value"]});
    match action["type"].as_str() {
        Some("stage-message") => {
            let mut cue = control("stageMessage");
            if action["value"] == "edit" {
                cue["values"] = json!({"text": action["text"]});
            }
            return Ok(Some(cue));
        }
        Some("ticker") if action["value"] != "play" => {
            let mut cue = control("ticker");
            if action["value"] == "seek" {
                cue["values"] = json!({"seconds": action["seconds"]});
            }
            return Ok(Some(cue));
        }
        Some("playlist-header") => return playlist_header(workspace, action).map(Some),
        _ => {}
    }
    let (control, field) = match action["type"].as_str() {
        Some("macro") => ("macro", "macros"),
        Some("prop") => ("prop", "props"),
        Some("timer" | "timer-definition") => ("timer", "countdownTimers"),
        Some("message" | "message-definition") => ("message", "messages"),
        Some("stage-layout") => ("stageLayout", "stageLayouts"),
        Some("audience-look") => ("audienceLook", "audienceLooks"),
        Some("capture") => ("capture", "recordingPresets"),
        Some("ticker") => ("ticker", "tickers"),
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
        "audienceLook" => ("activate", None),
        "ticker" => ("play", None),
        "stageLayout" => (
            "assign",
            Some(json!({"screenIndex": action["screenIndex"]})),
        ),
        "capture" => {
            // A live stream goes to the audience of its own computer's account.
            if target["capture"]["streamUrl"].is_string() {
                return Ok(None);
            }
            if action["value"] == "stop" {
                return Ok(Some(
                    json!({"type":"showControl","control":"capture","action":"stop"}),
                ));
            }
            ("start", None)
        }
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
        "timer" if action["type"] == "timer-definition" => (
            "configure",
            Some(json!({
                "type": target["type"].as_str().unwrap_or("countdown"),
                "durationSeconds": target["durationSeconds"],
                "targetTimeSeconds": target["targetTimeSeconds"],
                "elapsedStartSeconds": target["elapsedStartSeconds"],
                "elapsedEndSeconds": target["elapsedEndSeconds"],
                "allowsOverrun": target["allowsOverrun"] == true,
                "format": target["format"],
            })),
        ),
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
            if action["type"] == "message-definition" {
                let of_tokens = |field: &str| {
                    let tokens = target["tokens"].as_array().into_iter().flatten();
                    tokens.map(|token| token[field].clone()).collect::<Vec<_>>()
                };
                let values = json!({
                    "text": target["text"],
                    "tokenValues": values,
                    "tokenNames": of_tokens("name"),
                    "tokenTypes": of_tokens("type"),
                });
                return Ok(Some(
                    json!({"type":"showControl","control":control,"index":index,"action":"configure","values":values}),
                ));
            }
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

fn playlist_header(workspace: &impl crate::WorkspaceRead, action: &Value) -> Result<Value, String> {
    let position = |list: &Value, id: &Value| {
        list.as_array()
            .and_then(|list| list.iter().position(|entry| entry["id"] == *id))
            .ok_or("Network Link playlist header position is unavailable.")
    };
    let playlist = position(&workspace["playlist"], &action["playlistId"])?;
    let entry = position(
        &workspace["playlist"][playlist]["items"],
        &action["entryId"],
    )?;
    Ok(
        json!({"type":"showControl","control":"playlistHeader","index":playlist,"action":"trigger","values":{"entryIndex":entry}}),
    )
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
    let mut cue = json!({"type":"media","binIndex":bin,"itemIndex":item,"action":action["value"]});
    if action["value"] == "seek" {
        cue["position"] = action["position"].clone();
    }
    Ok(cue)
}
