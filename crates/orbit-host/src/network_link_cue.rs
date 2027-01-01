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
