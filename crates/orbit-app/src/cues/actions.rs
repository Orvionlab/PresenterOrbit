use super::model::{self, Document};
use crate::state::runtime::{Kind, Persist, Runtime};
use gpui::{App, AppContext};
use serde_json::{json, Value};

pub fn error(runtime: &Runtime, cx: &mut App, error: String) {
    runtime.status.update(cx, |status, cx| {
        status.message = error.clone();
        cx.notify();
    });
    runtime.output.update(cx, |output, cx| {
        output.error = Some(error);
        cx.notify();
    });
}

pub(super) fn prepare_cue_media(runtime: &Runtime, cue: &Value, cx: &mut App) {
    let workspace = &runtime.content.read(cx).workspace;
    let mut candidate = Vec::new();
    for (asset, action) in orbit_host::slide_badges::connected_media(workspace, cue) {
        if asset["missing"] == true
            || action.is_some_and(|action| action["enabled"] == false)
            || !matches!(asset["type"].as_str(), Some("image" | "video"))
        {
            continue;
        }
        let own = match action {
            Some(_) => std::borrow::Cow::Borrowed(asset),
            None => orbit_host::slide_media_asset(cue, asset),
        };
        let asset = &*own;
        let mut item = json!({
            "sourcePath": asset["sourcePath"], "type": asset["type"],
            "mediaHardwareDecoding": orbit_host::motion_background::media_decoding_mode(asset),
            "backgroundPlayback": asset["backgroundPlayback"]
        });
        if let Some(transport) = asset.get("mediaTransport") {
            item["mediaTransport"] = transport.clone();
        }
        if let Some(action) = action.filter(|_| asset["type"] == "video") {
            let Some((transport, looping)) = orbit_host::media_action_video_preparation(action)
            else {
                continue;
            };
            if let Some(transport) = transport {
                item["mediaTransport"] = transport;
            }
            item["backgroundPlayback"] = json!(if looping { "loop" } else { "stop" });
        }
        candidate.push(item);
    }
    candidate.extend(orbit_host::native_compositor::slide_fill_media(cue));
    if runtime.ui.read(cx).hovered_cue_media != candidate {
        runtime.ui.update(cx, |ui, cx| {
            ui.hovered_cue_media = candidate;
            cx.notify();
        });
    }
}

pub fn take(
    runtime: &Runtime,
    document: &Document,
    index: usize,
    reorder_pending: bool,
    advance_builds: bool,
    cx: &mut App,
) {
    if document.cues.get(index).is_none() {
        return;
    }
    if runtime.output.read(cx).committed_revision == 0 {
        return;
    }
    let content = runtime.content.read(cx);
    let announcing = content
        .items
        .get(&document.item.id)
        .is_some_and(|item| super::flow::announces(&item.value));
    if announcing {
        announce(runtime, document, index, cx);
        return;
    }
    let library = runtime
        .content
        .read(cx)
        .library_id_for_item(&document.item.id)
        .to_string();
    let (command, mut payload) = cue_payload(document, index, &library);
    payload["advanceBuilds"] = json!(advance_builds);
    let timing = if reorder_pending {
        // Master cues are unique by slide ID. Their playlist occurrence IDs contain a position.
        if document.arrangement.is_empty() {
            payload["cueInstanceId"] = Value::Null;
        }
        CueTiming::Reordering
    } else {
        CueTiming::Latest
    };
    run_native(runtime, cx, command, payload, false, timing);
}

/// Takes a slide of a presentation that is not stored in the workspace.
pub fn take_unsaved(
    runtime: &Runtime,
    item: &crate::collections::model::Item,
    index: usize,
    cx: &mut App,
) {
    let Some(slide) = item.value["slides"][index]["id"]
        .as_str()
        .map(str::to_owned)
    else {
        return;
    };
    if runtime.output.read(cx).committed_revision == 0 {
        return;
    }
    let path = runtime.content.read(cx).workspace_path.clone();
    let (host, workspace, item) = (runtime.host.clone(), path.clone(), item.clone());
    let answer = runtime.lanes.latest_cue(&path, true, move || {
        host.show_unsaved_slide(&workspace, &item.value, &slide)
    });
    let runtime = runtime.clone();
    cx.spawn(async move |cx| {
        let result = answer
            .await
            .unwrap_or_else(|_| Err("The cue command worker stopped.".into()));
        cx.update(|cx| {
            if runtime.content.read(cx).workspace_path != path {
                return;
            }
            match result {
                Ok(Some(response)) => accept_response(&runtime, &response, cx),
                Ok(None) => {}
                Err(failure) => error(&runtime, cx, failure),
            }
        });
    })
    .detach();
}

fn accept_response(runtime: &Runtime, response: &Value, cx: &mut App) {
    runtime.output.update(cx, |output, cx| {
        if response["revision"]
            .as_u64()
            .is_some_and(|revision| revision >= output.committed_revision)
        {
            if let Err(error) = output.accept_native_patch(response) {
                output.error = Some(error);
            }
            cx.notify();
        }
    });
}

/// A presentation whose destination is announcements goes to the independent announcements player, timed by
/// its own auto advance.
fn announce(runtime: &Runtime, document: &Document, index: usize, cx: &mut App) {
    use crate::automation::announcements as player;
    let cue = &document.cues[index];
    let mut shown = (*document.item.value).clone();
    shown["selectedArrangementId"] = json!("");
    shown["arrangements"] = json!([]);
    match player::select_operator_slide(
        &shown,
        &document.cues,
        cue["id"].as_str().unwrap_or_default(),
        &cue["arrangementInstanceId"],
        player::now_ms(),
        uuid::Uuid::new_v4().to_string(),
        player::next_revision(),
    ) {
        Ok(mut started) => {
            started["playlistId"] = json!(document.playlist);
            if player::linked(cx) {
                // The computer that started the announcement sends every next slide.
                started["player"]["intervalSeconds"] = Value::Null;
                started["player"]["loop"] = json!(false);
            }
            runtime.output.update(cx, |output, cx| {
                output.announcement_origin = player::origin(document);
                if let Some((id, _)) = output.snapshot.as_ref().and_then(|snapshot| {
                    let screens = crate::output::view::screens(snapshot);
                    crate::output::view::selected_screen(&screens, output.preview.primary())
                        .filter(|(_, config)| config["type"] != "stage")
                        .cloned()
                }) {
                    started["visibleScreenId"] = json!(id);
                }
                output.edit_live(|live| live["announcements"] = started);
                cx.notify();
            });
            player::tick(runtime, cx);
            player::share(runtime, true, cx);
        }
        Err(failure) => error(runtime, cx, failure),
    }
}

pub fn take_editor_slide(runtime: &Runtime, item_id: &str, index: usize, cx: &mut App) {
    let content = runtime.content.read(cx);
    let Some(item) = content.items.get(item_id) else {
        return;
    };
    let Some(slide) = item.value["slides"]
        .as_array()
        .and_then(|slides| slides.get(index))
    else {
        return;
    };
    let payload = json!({"presentationId":item_id,"slideId":slide["id"],"libraryId":content.library_id_for_item(item_id),"cueInstanceId":null});
    run_native(runtime, cx, "libraryCue", payload, false, CueTiming::Latest);
}

fn cue_payload(document: &Document, index: usize, library: &str) -> (&'static str, Value) {
    let cue = &document.cues[index];
    let mut payload = json!({"presentationId":document.item.id,"slideId":cue["id"],"cueInstanceId":cue.get("arrangementInstanceId").cloned().unwrap_or(Value::Null)});
    let command = if document.entry.is_empty() {
        payload["libraryId"] = json!(library);
        if !document.arrangement.is_empty() {
            payload["arrangementId"] = json!(document.arrangement);
        }
        "libraryCue"
    } else {
        payload["playlistId"] = json!(document.playlist);
        payload["playlistEntryId"] = json!(document.entry);
        "playlistCue"
    };
    (command, payload)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CueTiming {
    Ordered,
    Latest,
    Reordering,
}

pub(crate) fn run_native(
    runtime: &Runtime,
    cx: &mut App,
    command: &'static str,
    payload: Value,
    cross_documents: bool,
    timing: CueTiming,
) {
    let content = runtime.content.read(cx);
    let path = content.workspace_path.clone();
    let selection = runtime.ui.read(cx).selected_library_item_id.clone();
    let before_save = timing == CueTiming::Reordering || runtime.mutation_pending();
    let workspace_revision = runtime.lanes.revisions().workspace(&path);
    let host = runtime.host.clone();
    let occurrence = selected_occurrence(runtime, cx);
    let fallback = cross_documents
        .then(|| model::seed(runtime.content.read(cx), runtime.ui.read(cx)))
        .flatten();
    let library = fallback
        .as_ref()
        .map(|seed| {
            runtime
                .content
                .read(cx)
                .library_id_for_item(&seed.item.id)
                .to_string()
        })
        .unwrap_or_default();
    let expected = path.clone();
    let publish = !cx
        .try_global::<crate::automation::remote::Suppressed>()
        .is_some_and(|s| s.0);
    let lanes = runtime.lanes.clone();
    let execute = move || {
        let mut payload = payload;
        payload["workspacePath"] = json!(expected);
        let mut response = if before_save {
            host.execute_operator_cue_before_save(
                command,
                &payload,
                workspace_revision,
                None,
                None,
            )?
        } else {
            host.execute_cue_command(command, &payload)?
        };
        if cross_documents && response["status"] == "not-ready" {
            let Some(seed) = fallback else {
                return Err("Select a presentation to navigate.".into());
            };
            let document = seed.resolve()?;
            let target = navigation_target(
                &document.cues,
                &document.item.id,
                &response["presentationNextAnchor"],
                command == "nextSlide",
            );
            if let Some(index) = target {
                let (command, mut payload) = cue_payload(&document, index, &library);
                payload["workspacePath"] = json!(expected);
                response = if before_save {
                    host.execute_operator_cue_before_save(
                        command,
                        &payload,
                        workspace_revision,
                        Some(document.item.value.as_ref()),
                        None,
                    )?
                } else {
                    host.execute_cue_command(command, &payload)?
                };
            } else {
                return Ok(json!({"ok":true,"changed":false,"revision":response["revision"]}));
            }
        }
        if response["changed"] == true && publish {
            if before_save {
                drop(lanes.command(&expected, move || {
                    host.share_live_slide().map(|()| Value::Null)
                }));
            } else {
                host.share_live_slide()?;
            }
        }
        Ok(response)
    };
    let answer = if timing != CueTiming::Ordered {
        runtime.lanes.latest_cue(&path, before_save, execute)
    } else if before_save {
        runtime.lanes.operator(move || execute().map(Some))
    } else {
        runtime.lanes.task(&path, move || execute().map(Some))
    };
    let runtime = runtime.clone();
    cx.spawn(async move |cx| {
        let result = answer
            .await
            .unwrap_or_else(|_| Err("The cue command worker stopped.".into()));
        cx.update(|cx| {
            if runtime.content.read(cx).workspace_path != path {
                return;
            }
            match result {
                Ok(Some(response)) => {
                    if response["patch"].is_object() {
                        accept_response(&runtime, &response, cx);
                    }
                    if cross_documents
                        && occurrence.is_some()
                        && response["changed"] == false
                        && response["revision"].as_u64()
                            == Some(runtime.output.read(cx).committed_revision)
                        && runtime.ui.read(cx).selected_library_item_id == selection
                        && selected_occurrence(&runtime, cx) == occurrence
                    {
                        cross_document(&runtime, if command == "nextSlide" { 1 } else { -1 }, cx);
                    }
                }
                Ok(None) => {}
                Err(failure) => error(&runtime, cx, failure),
            }
        });
    })
    .detach();
}

pub fn navigate(runtime: &Runtime, direction: i8, cx: &mut App) {
    if crate::external::step(runtime, direction, cx) {
        return;
    }
    // Browsing to another row must not interrupt the live presentation.
    if direction > 0
        && runtime.output.read(cx).live["liveItemId"].is_null()
        && step_from_playlist_header(runtime, cx)
    {
        return;
    }
    run_native(
        runtime,
        cx,
        if direction > 0 {
            "nextSlide"
        } else {
            "previousSlide"
        },
        json!({}),
        true,
        CueTiming::Ordered,
    );
}

fn selected_occurrence(runtime: &Runtime, cx: &App) -> Option<(String, usize)> {
    let ui = runtime.ui.read(cx);
    Some((
        ui.selected_playlist_id.clone(),
        ui.selected_documents.first()?.index?,
    ))
}

pub(super) fn continuous(runtime: &Runtime, cx: &App) -> bool {
    crate::settings::persist::shown(runtime, cx)["generalSettings"]["useContinuousPlaylist"] == true
}

fn step_from_playlist_header(runtime: &Runtime, cx: &mut App) -> bool {
    let Some((playlist, index)) = selected_occurrence(runtime, cx) else {
        return false;
    };
    let content = runtime.content.read(cx);
    let ui = runtime.ui.read(cx);
    let Some(entry) = content
        .playlist(&playlist)
        .and_then(|list| list.entries.get(index))
        .filter(|entry| entry.raw["hidden"] != true)
    else {
        return false;
    };
    let live = &runtime.output.read(cx).live;
    if live["liveItem"]["unsaved"] == true {
        return false;
    }
    let live_playlist = live["livePlaylistId"]
        .as_str()
        .or_else(|| live["presentationNextAnchor"]["playlistId"].as_str());
    let live_entry = live["livePlaylistEntryId"]
        .as_str()
        .or_else(|| live["presentationNextAnchor"]["playlistEntryId"].as_str());
    if live_playlist == Some(playlist.as_str()) && live_entry == Some(entry.id.as_str()) {
        return false;
    }
    let seed = entry
        .linked_document()
        .and_then(|_| model::seed(content, ui));
    if let Some(seed) = seed {
        take_document_edge(runtime, seed, 1, true, cx);
    } else {
        reveal_next_playlist_header(runtime, &playlist, index, cx);
    }
    true
}

fn reveal_next_playlist_header(runtime: &Runtime, playlist: &str, current: usize, cx: &mut App) {
    runtime.edit_ui(cx, |content, ui| {
        let next = content.playlist(playlist).and_then(|list| {
            list.entries
                .iter()
                .enumerate()
                .skip(current + 1)
                .find(|(_, entry)| entry.raw["hidden"] != true)
        });
        if let Some((index, entry)) = next {
            ui.selected_playlist_id = playlist.into();
            if crate::collections::selection::click_entry_row(
                content,
                ui,
                &entry.id,
                index,
                Default::default(),
            ) {
                ui.playlist_reveal = Some((playlist.into(), entry.id.clone()));
            }
        }
    });
}
/// The cue after (or before) the retained next anchor, or the first (last) enabled cue when the anchor
/// is not in this document.
pub(super) fn navigation_target(
    cues: &[Value],
    item_id: &str,
    anchor: &Value,
    forward: bool,
) -> Option<usize> {
    let start = (anchor["itemId"] == item_id)
        .then(|| {
            cues.iter().position(|cue| {
                if !anchor["cueInstanceId"].is_null() {
                    cue["arrangementInstanceId"] == anchor["cueInstanceId"]
                } else {
                    cue["id"] == anchor["slideId"]
                }
            })
        })
        .flatten();
    let enabled = cues
        .iter()
        .enumerate()
        .filter(|(_, cue)| cue["disabled"] != true)
        .map(|(index, _)| index);
    if forward {
        enabled
            .into_iter()
            .find(|index| start.is_none_or(|start| *index > start))
    } else {
        enabled
            .rev()
            .find(|index| start.is_none_or(|start| *index < start))
    }
}
fn cross_document(runtime: &Runtime, direction: i8, cx: &mut App) {
    if direction > 0 {
        if step_from_playlist_header(runtime, cx) {
            return;
        }
        let live = &runtime.output.read(cx).live;
        let playlist = live["livePlaylistId"]
            .as_str()
            .or_else(|| live["presentationNextAnchor"]["playlistId"].as_str());
        let entry = live["livePlaylistEntryId"]
            .as_str()
            .or_else(|| live["presentationNextAnchor"]["playlistEntryId"].as_str());
        if let Some((playlist, index)) = playlist.zip(entry).and_then(|(playlist, id)| {
            let list = runtime.content.read(cx).playlist(playlist)?;
            list.entries
                .iter()
                .position(|entry| entry.id == id)
                .map(|index| (playlist.to_string(), index))
        }) {
            reveal_next_playlist_header(runtime, &playlist, index, cx);
            return;
        }
    }
    let Some((id, index, playlist, library)) = model::adjacent_document(runtime, cx, direction)
    else {
        return;
    };
    runtime.edit_ui(cx, |content, ui| {
        ui.selected_playlist_id = playlist;
        ui.selected_library_id = library;
        if let Some(index) = index {
            if let Some(entry) = content
                .playlist(&ui.selected_playlist_id)
                .and_then(|playlist| playlist.entries.get(index))
            {
                crate::collections::selection::click_entry_row(
                    content,
                    ui,
                    &entry.id,
                    index,
                    Default::default(),
                );
            }
        } else if let Some(library) = content.library(&ui.selected_library_id) {
            if let Some(index) = content
                .sorted_document_ids(library)
                .iter()
                .position(|item| item == &id)
            {
                crate::collections::selection::click_document_row(
                    content,
                    ui,
                    &id,
                    false,
                    index,
                    Default::default(),
                );
            }
        }
    });
    let Some(seed) = model::seed(runtime.content.read(cx), runtime.ui.read(cx)) else {
        return;
    };
    take_document_edge(runtime, seed, direction, false, cx);
}

fn take_document_edge(
    runtime: &Runtime,
    seed: model::DocumentSeed,
    direction: i8,
    header_step: bool,
    cx: &mut App,
) {
    let workspace = runtime.content.read(cx).workspace_path.clone();
    let revision = runtime.output.read(cx).committed_revision;
    let id = seed.item.id.clone();
    let occurrence = selected_occurrence(runtime, cx);
    let runtime = runtime.clone();
    cx.spawn(async move |cx| {
        let result = cx.background_spawn(async move { seed.resolve() }).await;
        cx.update(|cx| {
            if runtime.content.read(cx).workspace_path != workspace
                || runtime.ui.read(cx).selected_library_item_id != id
                || selected_occurrence(&runtime, cx) != occurrence
                || runtime.output.read(cx).committed_revision != revision
            {
                return;
            }
            match result {
                Ok(document) => {
                    let index = if direction > 0 {
                        document.cues.iter().position(|cue| cue["disabled"] != true)
                    } else {
                        document
                            .cues
                            .iter()
                            .rposition(|cue| cue["disabled"] != true)
                    };
                    if let Some(index) = index {
                        take(&runtime, &document, index, false, false, cx);
                    } else if header_step {
                        if let Some((playlist, index)) = &occurrence {
                            reveal_next_playlist_header(&runtime, playlist, *index, cx);
                        }
                    }
                }
                Err(failure) => error(&runtime, cx, failure),
            }
        });
    })
    .detach();
}

pub use orbit_host::clear_groups::clear_patch;

/// Repeats the slide on air on the linked computers, after every edit that is already queued.
pub(crate) fn share_live_slide(runtime: &Runtime, cx: &mut App) {
    share(runtime, cx, orbit_host::Host::share_live_slide);
}

/// Runs the action of a cue, on the timeline on air, on the linked computers.
pub(crate) fn share_timeline_action(runtime: &Runtime, cue_id: String, cx: &mut App) {
    share(runtime, cx, move |host| host.share_timeline_action(&cue_id));
}

/// Repeats an operator's action, such as a macro or media, on the linked computers.
pub(crate) fn share_action(runtime: &Runtime, action: Value, cx: &mut App) {
    let path = runtime.content.read(cx).workspace_path.clone();
    share(runtime, cx, move |host| host.share_action(&path, &action));
}

fn share(
    runtime: &Runtime,
    cx: &mut App,
    send: impl FnOnce(&orbit_host::Host) -> Result<(), String> + Send + 'static,
) {
    let path = runtime.content.read(cx).workspace_path.clone();
    let host = runtime.host.clone();
    let answer = runtime
        .lanes
        .command(&path, move || send(&host).map(|()| Value::Null));
    let runtime = runtime.clone();
    cx.spawn(async move |cx| {
        let result = answer
            .await
            .unwrap_or_else(|_| Err("The output command worker stopped.".into()));
        if let Err(failure) = result {
            cx.update(|cx| error(&runtime, cx, failure));
        }
    })
    .detach();
}

pub(crate) fn edit_native(
    runtime: &Runtime,
    cx: &mut App,
    edit: impl FnOnce(&mut Value) -> Result<(), String> + Send + 'static,
) {
    edit_live(runtime, cx, false, None, edit);
}

pub(crate) fn edit_native_before_save(
    runtime: &Runtime,
    cx: &mut App,
    edit: impl FnOnce(&mut Value) -> Result<(), String> + Send + 'static,
) {
    edit_live(runtime, cx, true, None, edit);
}

fn edit_live(
    runtime: &Runtime,
    cx: &mut App,
    before_save: bool,
    shared: Option<Value>,
    edit: impl FnOnce(&mut Value) -> Result<(), String> + Send + 'static,
) {
    let path = runtime.content.read(cx).workspace_path.clone();
    let expected = path.clone();
    let (host, lanes) = (runtime.host.clone(), runtime.lanes.clone());
    let execute = move || {
        let response = if before_save {
            host.edit_operator_output_before_save(&expected, edit)?
        } else {
            host.edit_operator_output(&expected, edit)?
        };
        // Queued here, so the linked computers get a slide and its clear in the order they ran.
        let sent = shared.map(|action| {
            let scope = expected.clone();
            lanes.command(&expected, move || {
                host.share_action(&scope, &action).map(|()| Value::Null)
            })
        });
        Ok((response, sent))
    };
    let answer = if before_save {
        runtime.lanes.operator(execute)
    } else {
        runtime.lanes.task(&path, execute)
    };
    let runtime = runtime.clone();
    cx.spawn(async move |cx| {
        let result = answer
            .await
            .unwrap_or_else(|_| Err("The output command worker stopped.".into()));
        let (result, sent) = match result {
            Ok((response, sent)) => (Ok(response), sent),
            Err(failure) => (Err(failure), None),
        };
        cx.update(|cx| {
            if runtime.content.read(cx).workspace_path != path {
                return;
            }
            match result {
                Ok(response) => accept_response(&runtime, &response, cx),
                Err(failure) => error(&runtime, cx, failure),
            }
        });
        if let Some(sent) = sent {
            let result = sent
                .await
                .unwrap_or_else(|_| Err("The output command worker stopped.".into()));
            if let Err(failure) = result {
                cx.update(|cx| error(&runtime, cx, failure));
            }
        }
    })
    .detach();
}

/// An operator's clear, unless a linked computer asked for it.
fn shared_clear(action: Value, cx: &App) -> Option<Value> {
    (!crate::automation::announcements::linked(cx)).then_some(action)
}

pub fn clear(runtime: &Runtime, layer: &str, cx: &mut App) {
    let shared = shared_clear(json!({"type":"clear","targetLayer":layer}), cx);
    clear_layer(runtime, layer, shared, cx);
}

/// Takes a slide off air because its presentation is gone; the linked computers keep theirs.
pub fn clear_removed_slide(runtime: &Runtime, cx: &mut App) {
    clear_layer(runtime, "slide", None, cx);
}

fn clear_layer(runtime: &Runtime, layer: &str, shared: Option<Value>, cx: &mut App) {
    if layer == "announcements" {
        edit_live(runtime, cx, true, shared, |live| {
            live["announcements"] = Value::Null;
            Ok(())
        });
        return;
    }
    if layer == "props" {
        let layer_name = layer.to_string();
        edit_live(runtime, cx, true, shared, move |live| {
            clear_patch(live, &layer_name);
            Ok(())
        });
        crate::output::windows::mutate_config(
            runtime,
            json!({"type":"clearLookLayer","layerId":layer}),
            cx,
        );
        return;
    }
    if layer == "all" {
        let group = runtime.content.read(cx).workspace["clearGroups"]
            .as_array()
            .and_then(|groups| orbit_host::clear_groups::builtin(groups));
        if let Some(id) = group
            .and_then(|group| group["id"].as_str())
            .map(str::to_owned)
        {
            clear_group(runtime, &id, cx);
        }
        return;
    }
    if layer == "slide" {
        runtime.lanes.cancel_pending_cues();
    }
    let layer = layer.to_string();
    edit_live(runtime, cx, true, shared, move |live| {
        clear_patch(live, &layer);
        if layer == "slide" {
            live["presentationNextAnchor"] = Value::Null;
        }
        Ok(())
    });
}

pub use orbit_host::clear_groups::apply_group as clear_group_patch;

pub fn clear_group(runtime: &Runtime, id: &str, cx: &mut App) {
    let groups = runtime.content.read(cx).workspace["clearGroups"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let Some(group) = groups.iter().find(|group| group["id"] == id) else {
        error(runtime, cx, "The clear group is unavailable.".into());
        return;
    };
    let all = Some(group) == orbit_host::clear_groups::builtin(groups);
    let group = group.clone();
    if orbit_host::clear_groups::clears_presentation(&group) {
        runtime.lanes.cancel_pending_cues();
    }
    let shared = shared_clear(json!({"type":"clear-group","targetId":id}), cx);
    edit_live(runtime, cx, true, shared, move |live| {
        if all {
            orbit_host::clear_groups::apply_all(live, &group)
        } else {
            clear_group_patch(live, &group)
        }
    });
}

pub fn set_slide_labels(
    runtime: &Runtime,
    cx: &mut App,
    item: &str,
    slides: Vec<String>,
    label: Option<(String, String)>,
) {
    let value = label
        .as_ref()
        .map(|(name, color)| json!({"name":name,"color":color}));
    let mutation = json!({
        "type":"mutateItem","itemId":item,
        "operation":{"type":"setSlidesLabel","slideIds":slides,"label":value}
    });
    runtime.save_mutation(cx, Kind::Library, mutation).detach();
}

pub fn set_local_slide_group(
    runtime: &Runtime,
    item: &str,
    slide: &str,
    id: &str,
    name: &str,
    color: &str,
    cx: &mut App,
) {
    save_context_edit(
        runtime,
        item,
        json!({"type":"setLocalSlideGroup","slideId":slide,"groupId":id,"name":name,"color":color}),
        cx,
    )
    .detach();
}

pub fn set_slide_group(
    runtime: &Runtime,
    item: &str,
    slide: &str,
    group: Option<&str>,
    cx: &mut App,
) {
    let operation = match group {
        Some(group) => json!({"type":"setSlideGroup","slideId":slide,"groupId":group}),
        None => json!({"type":"ungroupSlide","slideId":slide}),
    };
    save_context_edit(runtime, item, operation, cx).detach();
}

pub fn delete_selected(runtime: &Runtime, item: &str, ids: Vec<String>, cx: &mut App) {
    save_context_edit(
        runtime,
        item,
        json!({"type":"deleteSlides","slideIds":ids}),
        cx,
    )
    .detach();
}

pub fn set_selected_enabled(
    runtime: &Runtime,
    item: &str,
    ids: Vec<String>,
    enabled: bool,
    cx: &mut App,
) {
    let operation = match ids.as_slice() {
        [id] => json!({"type":"setSlideEnabled","slideId":id,"enabled":enabled}),
        _ => json!({"type":"setSlidesEnabled","slideIds":ids,"enabled":enabled}),
    };
    let item = item.to_string();
    let mutation = json!({"type":"mutateItem","itemId":item,"operation":operation});
    runtime.save_mutation(cx, Kind::Library, mutation).detach();
}

pub fn drop_media(runtime: &Runtime, item_id: &str, operation: Value, cx: &mut App) {
    let saved = save_context_edit(runtime, item_id, operation.clone(), cx);
    if operation["type"] != "setSlideMedia" {
        saved.detach();
        return;
    }
    let runtime = runtime.clone();
    let item = item_id.to_string();
    cx.spawn(async move |cx| {
        if saved.await {
            cx.update(|cx| {
                edit_live(&runtime, cx, false, None, move |live| {
                    orbit_host::show_live_slide_media(live, &item, &operation)
                });
            });
        }
    })
    .detach();
}

pub fn add_blank_slide(runtime: &Runtime, item_id: &str, after: Option<&str>, cx: &mut App) {
    let id = format!("new-slide-{}", uuid::Uuid::new_v4());
    let mut operation = json!({"type":"insertBlankSlide","newSlideId":id});
    if let Some(after) = after {
        operation["afterSlideId"] = json!(after);
    }
    runtime
        .save_checked(
            cx,
            Kind::Library,
            json!({"type":"mutateItem","itemId":item_id,"operation":operation}),
        )
        .detach();
}

pub fn paste_operation(after: &Value, slides: &[Value]) -> Value {
    let ids = (0..slides.len())
        .map(|_| format!("slide-{}", uuid::Uuid::new_v4()))
        .collect::<Vec<_>>();
    json!({"type":"pasteSlides","afterSlideId":after,"slides":slides,"newSlideIds":ids})
}

pub fn save_context_edit(
    runtime: &Runtime,
    item: &str,
    operation: Value,
    cx: &mut App,
) -> gpui::Task<bool> {
    runtime.save_checked(
        cx,
        Kind::Library,
        json!({"type":"mutateItem","itemId":item,"operation":operation}),
    )
}

pub fn mutate(runtime: &Runtime, item_id: &str, operation: Value, cx: &mut App) {
    mutate_checked(runtime, item_id, operation, cx).detach();
}

/// `None` when the host rejected the mutation or the workspace changed meanwhile.
pub fn mutate_checked(
    runtime: &Runtime,
    item_id: &str,
    operation: Value,
    cx: &mut App,
) -> gpui::Task<Option<Value>> {
    let id = item_id.to_string();
    let request = Persist::new(
        Kind::Library,
        json!({"type":"mutateItem","itemId":id,"operation":operation}),
        |_, _| {},
    );
    let runtime = runtime.clone();
    cx.spawn(async move |cx| runtime.persist(cx, request).await)
}
