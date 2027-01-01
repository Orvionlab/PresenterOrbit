use serde_json::Value;

/// Applies the visible slide document from the local operator. The caller still resolves the
/// presentation and playlist occurrence from the committed workspace.
pub(crate) fn apply_operator_slide_preview(item: &mut Value, preview: Option<&Value>) {
    if let Some(preview) = preview.filter(|preview| {
        preview["id"].is_string() && preview["id"] == item["id"] && preview["slides"].is_array()
    }) {
        item["slides"] = preview["slides"].clone();
    }
}

pub(crate) fn library_catalog(
    workspace: &(impl crate::WorkspaceRead + ?Sized),
) -> Result<Value, String> {
    let items = workspace
        .presentation_records()
        .ok_or("Workspace library must be an array.")?;
    let libraries = workspace["libraries"]
        .as_array()
        .ok_or("Workspace libraries must be an array.")?;
    let mut result = Vec::new();
    for library in libraries {
        let ids = library["itemIds"]
            .as_array()
            .ok_or("Library itemIds must be an array.")?;
        let mut members = Vec::with_capacity(ids.len());
        for id in ids {
            let item = items
                .iter()
                .find(|item| item["id"] == *id)
                .ok_or("Library presentation is unavailable.")?;
            let title = item["title"]
                .as_str()
                .ok_or("Library presentation title must be text.")?;
            members.push((title, *item));
        }
        members.sort_by(|(a, _), (b, _)| crate::workspace_document::natural_cmp(a, b));
        let mut presentations = Vec::with_capacity(members.len());
        for (_, item) in members {
            let slides = arrangement_slides(item, None)?;
            let arrangements = item.get("arrangements").and_then(Value::as_array).into_iter().flatten()
                .map(|arrangement| {
                    let id = arrangement["id"].as_str().ok_or("Arrangement identity is required.")?;
                    Ok(serde_json::json!({"id":id,"title":arrangement["name"],"slides":cue_summaries(&arrangement_slides(item, Some(id))?)}))
                }).collect::<Result<Vec<Value>, String>>()?;
            // A selected arrangement that no longer exists plays the master order, so cues carry none.
            let arrangement_id = item.get("selectedArrangementId").filter(|id| {
                arrangements
                    .iter()
                    .any(|arrangement| arrangement["id"] == **id)
            });
            presentations.push(serde_json::json!({"id":item["id"],"title":item["title"],"arrangementId":arrangement_id,"arrangements":arrangements,"slides":cue_summaries(&slides),"modern":modern_presentation_source(workspace, item)}));
        }
        result.push(serde_json::json!({"id":library["id"],"title":library["title"],"presentations":presentations}));
    }
    Ok(Value::Array(result))
}

fn arrangement_item(item: &Value, arrangement_id: Option<&str>) -> Result<Value, String> {
    let mut item = item.clone();
    if let Some(id) = arrangement_id {
        if !item["arrangements"].as_array().is_some_and(|arrangements| {
            arrangements
                .iter()
                .any(|entry| entry["id"].as_str() == Some(id))
        }) {
            return Err("Arrangement is unavailable in the presentation.".into());
        }
        item["selectedArrangementId"] = serde_json::json!(id);
    }
    Ok(item)
}

/// The presentation as a playlist entry plays it. Like the operator's view, an entry without an arrangement, or
/// whose arrangement no longer exists, plays the master order whatever the presentation itself has selected.
pub(crate) fn playlist_entry_item(item: &Value, entry: &Value) -> Value {
    let mut item = item.clone();
    item["selectedArrangementId"] = entry_arrangement_id(entry).unwrap_or_default().into();
    item
}

pub(crate) fn entry_arrangement_id(entry: &Value) -> Option<&str> {
    entry["arrangementId"].as_str().filter(|id| !id.is_empty())
}

pub(crate) fn arrangement_slides(
    item: &Value,
    arrangement_id: Option<&str>,
) -> Result<Vec<Value>, String> {
    crate::output_arrangement::resolve_live_arrangement_slides(
        &arrangement_item(item, arrangement_id)?,
        None,
        None,
    )
    .ok_or("Presentation arrangement is unavailable.".into())
}

pub(crate) fn cue_summaries(slides: &[Value]) -> Vec<Value> {
    slides.iter().enumerate().map(|(index,slide)|serde_json::json!({"id":slide["id"],"index":index+1,"cueInstanceId":slide.get("arrangementInstanceId"),"title":slide.get("label"),"text":slide.get("content"),"notes":slide.get("notes"),"disabled":slide.get("disabled").and_then(Value::as_bool)==Some(true)})).collect()
}

pub(crate) fn entry_cues(
    item: &Value,
    entry: &Value,
    offset: usize,
    limit: usize,
) -> Result<Value, String> {
    let id = entry["id"]
        .as_str()
        .ok_or("Playlist entry identity is required.")?;
    let selected = playlist_entry_item(item, entry);
    let slides =
        crate::output_arrangement::resolve_live_arrangement_slides(&selected, None, Some(id))
            .ok_or("Playlist arrangement is unavailable.")?;
    let summary = cue_summaries(&slides);
    let end = offset.saturating_add(limit).min(summary.len());
    Ok(serde_json::json!({
        "items":summary.get(offset..end).unwrap_or_default(),
        "total":summary.len(),
        "nextOffset":(end < summary.len()).then_some(end),
        "arrangementId":entry_arrangement_id(entry)
    }))
}

/// The presentation a playlist entry opens: its own, or the one a placeholder is linked to.
pub(crate) fn entry_presentation_id(entry: &Value) -> Option<&str> {
    match entry["type"].as_str()? {
        "presentation" => entry["itemId"].as_str(),
        "placeholder" => entry["linkedItemId"].as_str().filter(|id| !id.is_empty()),
        _ => None,
    }
}

pub(crate) fn playlist_catalog(
    workspace: &(impl crate::WorkspaceRead + ?Sized),
) -> Result<Value, String> {
    let playlists = workspace["playlist"]
        .as_array()
        .ok_or("Workspace playlist must be an array.")?;
    let items = workspace
        .presentation_records()
        .ok_or("Workspace library must be an array.")?;
    let mut result = Vec::new();
    for playlist in playlists {
        let playlist_items = playlist["items"]
            .as_array()
            .ok_or("Playlist items must be an array.")?;
        let mut summaries = Vec::new();
        for entry in playlist_items {
            let Some(item_id) = entry_presentation_id(entry) else {
                continue;
            };
            let id = entry["id"]
                .as_str()
                .ok_or("Playlist entry identity is required.")?;
            // A missing presentation is exposed as a placeholder in the modern catalog.
            let Some(item) = items.iter().find(|item| item["id"] == item_id) else {
                continue;
            };
            let selected = playlist_entry_item(item, entry);
            let slides = crate::output_arrangement::resolve_live_arrangement_slides(
                &selected,
                None,
                Some(id),
            )
            .ok_or("Playlist arrangement is unavailable.")?;
            let arrangement_title = selected["arrangements"]
                .as_array()
                .and_then(|arrangements| {
                    arrangements
                        .iter()
                        .find(|arrangement| arrangement["id"] == selected["selectedArrangementId"])
                })
                .map(|arrangement| &arrangement["name"]);
            summaries.push(serde_json::json!({"id":id,"presentationId":item["id"],"title":item["title"],"arrangementId":entry_arrangement_id(entry),"arrangementTitle":arrangement_title,"slides":cue_summaries(&slides)}));
        }
        result.push(
            serde_json::json!({"id":playlist["id"],"title":playlist["title"],"entries":summaries,"modern":{"type":playlist.get("type"),"parentId":playlist.get("parentId"),"items":modern_playlist_items(playlist_items, &items)?}}),
        );
    }
    Ok(Value::Array(result))
}

fn modern_presentation_source(
    workspace: &(impl crate::WorkspaceRead + ?Sized),
    item: &Value,
) -> Value {
    let composed = crate::workspace::content_themes::compose_item_with(&workspace["themes"], item);
    let source_slides = composed["slides"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let slides = source_slides
        .iter()
        .enumerate()
        .map(|(index, slide)| {
            let section_id = crate::output_arrangement::slide_section_id(source_slides, index);
            let group_source_id =
                crate::output_arrangement::effective_slide_group_id(source_slides, index)
                    .unwrap_or_else(|| {
                        slide
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    });
            let (width, height) = crate::authoring::slide_size(
                slide,
                crate::authoring::slide_theme_from_document(&workspace["themes"], slide),
            );
            serde_json::json!({
                "id": slide.get("id"),
                "groupSourceId": group_source_id,
                "sectionId": section_id,
                "sourceSectionId": slide.get("sectionId"),
                "groupId": slide.get("groupId"),
                "groupName": slide.get("groupName"),
                "groupColor": slide.get("groupColor"),
                "enabled": slide.get("disabled").and_then(Value::as_bool) != Some(true),
                "label": slide.get("label"),
                "notes": slide.get("notes"),
                "size": { "width": width, "height": height },
                "text": slide.get("content"),
                "builds": crate::slide_build_steps(slide, None).len(),
                "badges": crate::slide_badges::slide_badges(workspace, slide)
            })
        })
        .collect::<Vec<_>>();
    let arrangements = item["arrangements"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|arrangement| {
            serde_json::json!({
                "id": arrangement.get("id"),
                "name": arrangement.get("name"),
                "sectionIds": arrangement.get("sectionIds")
            })
        })
        .collect::<Vec<_>>();
    let group_settings = workspace["groupSettings"]
        .as_object()
        .into_iter()
        .flat_map(|settings| settings.iter())
        .filter(|(id, setting)| {
            slides.iter().any(|slide| {
                slide["groupId"].as_str() == Some(id.as_str())
                    || setting.get("name").and_then(Value::as_str) == slide["groupName"].as_str()
            })
        })
        .map(|(id, setting)| {
            serde_json::json!({
                "id": id,
                "name": setting.get("name"),
                "color": setting.get("color"),
                "key": setting.get("key")
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "slides": slides,
        "arrangements": arrangements,
        "groupSettings": group_settings,
        "selectedArrangementId": item.get("selectedArrangementId"),
        "operatorNotes": item.get("operatorNotes"),
        "destination": item.get("destination"),
        "timeline": item.get("timeline")
    })
}

fn modern_playlist_items(
    entries: &[Value],
    presentations: &[&Value],
) -> Result<Vec<Value>, String> {
    entries
        .iter()
        .map(|entry| {
            let item = entry_presentation_id(entry)
                .and_then(|id| presentations.iter().find(|item| item["id"] == id));
            let kind = match entry["type"].as_str() {
                Some("presentation" | "placeholder") if item.is_some() => "presentation".into(),
                Some("presentation") => "placeholder".into(),
                _ => entry["type"].clone(),
            };
            Ok(serde_json::json!({
                "id": entry.get("id"),
                "type": kind,
                "title": item.map_or_else(|| entry.get("title"), |item| item.get("title")),
                "presentationId": item.map(|item| &item["id"]),
                "arrangementId": entry.get("arrangementId"),
                "arrangementTitle": item.and_then(|item| {
                    entry.get("arrangementId").and_then(Value::as_str).and_then(|id| {
                        item["arrangements"].as_array()?.iter().find(|arrangement| arrangement["id"] == id).and_then(|arrangement| arrangement.get("name"))
                    })
                }),
                "headerColor": entry.get("color"),
                "linkedPresentationId": entry.get("linkedItemId"),
                "isHidden": entry.get("hidden").or_else(|| entry.get("isHidden")).cloned().unwrap_or(serde_json::json!(false)),
                "isPco": entry.get("isPco").cloned().unwrap_or(serde_json::json!(false))
            }))
        })
        .collect()
}

pub(crate) fn select_playlist(
    snapshot: &Value,
    workspace: &(impl crate::WorkspaceRead + ?Sized),
    payload: &Value,
) -> Result<(Value, Value), String> {
    select_playlist_entry(snapshot, workspace, payload, false, false, None)
}

pub(crate) fn select_operator_playlist(
    snapshot: &Value,
    workspace: &(impl crate::WorkspaceRead + ?Sized),
    payload: &Value,
    retain_occurrence: bool,
    presentation_preview: Option<&Value>,
) -> Result<(Value, Value), String> {
    select_playlist_entry(
        snapshot,
        workspace,
        payload,
        true,
        retain_occurrence,
        presentation_preview,
    )
}

fn select_playlist_entry(
    snapshot: &Value,
    workspace: &(impl crate::WorkspaceRead + ?Sized),
    payload: &Value,
    operator: bool,
    retain_occurrence: bool,
    presentation_preview: Option<&Value>,
) -> Result<(Value, Value), String> {
    let playlist = workspace["playlist"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["id"] == payload["playlistId"])
        })
        .ok_or("Playlist is unavailable.")?;
    let entry = playlist["items"]
        .as_array()
        .and_then(|items| {
            items.iter().find(|entry| {
                entry["id"] == payload["playlistEntryId"] && entry_presentation_id(entry).is_some()
            })
        })
        .ok_or("Playlist occurrence is unavailable.")?;
    let item_id = if entry["type"] == "placeholder" {
        &entry["linkedItemId"]
    } else {
        &entry["itemId"]
    };
    if item_id != &payload["presentationId"] {
        return Err("The playlist presentation has changed. Refresh the remote.".into());
    }
    let item = workspace
        .presentation(item_id)
        .ok_or("Presentation is unavailable.")?;
    let mut selected = snapshot.clone();
    selected["liveItem"] = playlist_entry_item(item, entry);
    apply_operator_slide_preview(&mut selected["liveItem"], presentation_preview);
    selected["livePlaylistId"] = playlist["id"].clone();
    selected["livePlaylistEntryId"] = entry["id"].clone();
    selected["liveCueInstanceId"] = Value::Null;
    let (next, mut patch) = select_cue(&selected, payload, operator, retain_occurrence)?;
    patch["livePlaylistId"] = playlist["id"].clone();
    patch["livePlaylistEntryId"] = entry["id"].clone();
    Ok((next, patch))
}

pub(crate) fn select_library(
    snapshot: &Value,
    workspace: &(impl crate::WorkspaceRead + ?Sized),
    payload: &Value,
    operator: bool,
    retain_occurrence: bool,
    presentation_preview: Option<&Value>,
) -> Result<(Value, Value), String> {
    let library = workspace["libraries"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == payload["libraryId"]))
        .ok_or("Library is unavailable.")?;
    if !library["itemIds"]
        .as_array()
        .is_some_and(|ids| ids.contains(&payload["presentationId"]))
    {
        return Err("Presentation is unavailable in the selected library.".into());
    }
    let item = workspace
        .presentation(&payload["presentationId"])
        .ok_or("Presentation is unavailable.")?;
    let mut selected = snapshot.clone();
    let arrangement_id = payload
        .get("arrangementId")
        .map(|value| {
            value
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or("Arrangement identity must be a nonempty string when supplied.")
        })
        .transpose()?;
    selected["liveItem"] = arrangement_item(item, arrangement_id)?;
    apply_operator_slide_preview(&mut selected["liveItem"], presentation_preview);
    selected["livePlaylistEntryId"] = Value::Null;
    selected["livePlaylistId"] = Value::Null;
    selected["liveCueInstanceId"] = Value::Null;
    let (mut next, mut patch) = select_cue(&selected, payload, operator, retain_occurrence)?;
    next["livePlaylistId"] = Value::Null;
    patch["livePlaylistId"] = Value::Null;
    patch["livePlaylistEntryId"] = Value::Null;
    Ok((next, patch))
}

pub(crate) fn select(snapshot: &Value, payload: &Value) -> Result<(Value, Value), String> {
    select_cue(snapshot, payload, false, false)
}

fn select_cue(
    snapshot: &Value,
    payload: &Value,
    allow_disabled: bool,
    retain_occurrence: bool,
) -> Result<(Value, Value), String> {
    let item = snapshot
        .get("liveItem")
        .filter(|value| value.is_object())
        .ok_or("No live presentation is available.")?;
    if payload["presentationId"] != item["id"]
        || payload["playlistEntryId"] != snapshot["livePlaylistEntryId"]
    {
        return Err(
            "The live presentation or playlist occurrence has changed. Refresh the remote.".into(),
        );
    }
    let slides = crate::output_arrangement::resolve_live_arrangement_slides(
        item,
        snapshot["liveCueInstanceId"].as_str(),
        snapshot["livePlaylistEntryId"].as_str(),
    )
    .ok_or("The live arrangement is unavailable.")?;
    let operator_master = allow_disabled
        && payload["cueInstanceId"].is_null()
        && !item["arrangements"].as_array().is_some_and(|arrangements| {
            arrangements
                .iter()
                .any(|arrangement| arrangement["id"] == item["selectedArrangementId"])
        });
    let retained_section = retain_occurrence
        .then(|| {
            cue_section_id(
                payload["cueInstanceId"].as_str()?,
                payload["slideId"].as_str()?,
            )
        })
        .flatten();
    let target = slides
        .iter()
        .find(|slide| {
            slide["id"] == payload["slideId"]
                && (operator_master
                    || slide["arrangementInstanceId"] == payload["cueInstanceId"]
                    || retained_section.is_some_and(|section| {
                        slide["arrangementInstanceId"]
                            .as_str()
                            .zip(slide["id"].as_str())
                            .and_then(|(instance, id)| cue_section_id(instance, id))
                            == Some(section)
                    }))
        })
        .ok_or("The requested cue occurrence is unavailable in the live arrangement.")?;
    if !allow_disabled && target["disabled"] == true {
        return Err("The requested cue is disabled.".into());
    }
    crate::select_remote_slide_in_output_snapshot(snapshot, target)?
        .ok_or("The requested cue could not be selected.".into())
}

/// Match an operator's retained slide in the same section occurrence after its position shifts.
fn cue_section_id<'a>(instance: &'a str, slide_id: &str) -> Option<&'a str> {
    let (section, index) = instance
        .strip_suffix(slide_id)?
        .strip_suffix(':')?
        .rsplit_once(':')?;
    index.parse::<usize>().ok()?;
    Some(section)
}
