//! Live-control routes: starting whole presentations, groups and playlist entries, moving the selection, the
//! announcements player, screens, recording and the media clocks.

use serde_json::{json, Value};

use super::super::{data, Backend};
use super::catalog::{self, api_uuid, identity};
use super::{focused_resolved, index, live_resolved, trigger};

pub(super) fn handle(
    backend: &dyn Backend,
    method: &str,
    parts: &[&str],
    body: Option<&Value>,
) -> Option<Result<Value, String>> {
    match (method, parts) {
        ("PUT", ["v1", "status", screens @ ("audience_screens" | "stage_screens")]) => {
            return Some(set_screens(backend, screens, body))
        }
        ("PUT", ["v1", "transport", layer, "time"]) => {
            return Some(
                body.and_then(Value::as_f64)
                    .ok_or_else(|| "The body must be a number of seconds.".to_string())
                    .and_then(|seconds| seek(backend, layer, |_, _| seconds)),
            )
        }
        ("GET", _) => {}
        _ => return None,
    }
    Some(match parts {
        ["v1", "trigger", direction @ ("next" | "previous")] => step(backend, direction),
        ["v1", "presentation", direction @ ("next" | "previous"), "focus"] => send(
            backend,
            json!({"command": if *direction == "next" { "nextItem" } else { "previousItem" }}),
        ),
        ["v1", "presentation", id, "focus"] => with_status(backend, |status| {
            focus(backend, status, &presentation(status, id)?.cue)
        }),
        ["v1", "presentation", id, "trigger"] => with_status(backend, |status| {
            trigger_first(backend, status, presentation(status, id)?)
        }),
        ["v1", "presentation", id, "group", group, "trigger"] => with_status(backend, |status| {
            let resolved = presentation(status, id)?;
            let index = catalog::group_cue(status, &resolved, group)?;
            trigger(backend, status, resolved, index)
        }),
        ["v1", "presentation", id, direction @ ("next" | "previous"), "trigger"]
            if *id != "active" =>
        {
            with_status(backend, |status| {
                let resolved = presentation(status, id)?;
                if status["presentation"]["id"] == resolved.cue["presentationId"] {
                    let command = if *direction == "next" {
                        "nextSlide"
                    } else {
                        "previousSlide"
                    };
                    send(backend, json!({ "command": command }))
                } else if *direction == "next" {
                    trigger_first(backend, status, resolved)
                } else {
                    Err("The presentation is not live, so it has no previous slide.".into())
                }
            })
        }
        ["v1", "library", library, id, "trigger"] => with_status(backend, |status| {
            trigger_first(
                backend,
                status,
                catalog::resolve_in_library(status, library, id)?,
            )
        }),
        ["v1", "announcement", "active", "focus"] => with_status(backend, |status| {
            focus(backend, status, &announcement(status)?.cue)
        }),
        ["v1", "announcement", "active", direction @ ("next" | "previous"), "trigger"] => {
            control_announcement(backend, direction)
        }
        ["v1", "announcement", "active", "trigger"] => with_status(backend, |status| {
            let slides = announcement(status)?.slides;
            let first = first_enabled(&slides)?;
            show_announcement(backend, status, &slides, first)
        }),
        ["v1", "announcement", "active", position, "trigger"] => with_status(backend, |status| {
            let slides = announcement(status)?.slides;
            show_announcement(backend, status, &slides, index(position, "cue")?)
        }),
        ["v1", "playlist", "active", "presentation", "focus"] => focus_playlist(backend, "active"),
        ["v1", "playlist", "active", "presentation", "trigger"] => with_status(backend, |status| {
            trigger_entry(backend, status, "active", None)
        }),
        ["v1", "playlist", "active", "presentation", entry, position, "trigger"] => {
            with_status(backend, |status| {
                trigger(
                    backend,
                    status,
                    playlist_entry(status, "active", index(entry, "playlist item")?)?,
                    index(position, "cue")?,
                )
            })
        }
        ["v1", "playlist", "active", "presentation", entry, "trigger"] => {
            with_status(backend, |status| {
                let entry = index(entry, "playlist item")?;
                trigger_entry(backend, status, "active", Some(entry))
            })
        }
        ["v1", "playlist", "focused", entry, position, "trigger"] => {
            with_status(backend, |status| {
                trigger(
                    backend,
                    status,
                    playlist_entry(status, "focused", index(entry, "playlist item")?)?,
                    index(position, "cue")?,
                )
            })
        }
        ["v1", "playlist", direction @ ("next" | "previous"), "focus"] => {
            with_status(backend, |status| {
                let id = catalog::playlist_neighbor(
                    status,
                    status["focusedPlaylistId"].as_str(),
                    *direction == "next",
                )?;
                focus(backend, status, &json!({ "playlistId": id }))
            })
        }
        ["v1", "playlist", id, "focus"] => focus_playlist(backend, id),
        ["v1", "playlist", "focused", direction @ ("next" | "previous")] => {
            with_status(backend, |status| {
                let selector = playlist_selector(status, "focused")?;
                let index = entry_neighbor(status, &selector, *direction == "next")?;
                Ok(catalog::playlist(status, &selector)?["items"][index].take())
            })
        }
        ["v1", "playlist", id, "trigger"] => {
            with_status(backend, |status| trigger_entry(backend, status, id, None))
        }
        ["v1", "playlist", id, direction @ ("next" | "previous"), "trigger"] => {
            with_status(backend, |status| {
                let selector = playlist_selector(status, id)?;
                let index = entry_neighbor(status, &selector, *direction == "next")?;
                trigger_entry(backend, status, id, Some(index))
            })
        }
        ["v1", "playlist", id, entry, "trigger"] => with_status(backend, |status| {
            trigger_entry(backend, status, id, Some(index(entry, "playlist item")?))
        }),
        ["v1", "groups"] => with_status(backend, catalog::groups),
        ["v1", "status", "slide"] => with_status(backend, |status| {
            let slide = |field: &str| {
                let slide = &status[field];
                json!({
                    "text": data::text(slide, "text"),
                    "notes": data::text(slide, "notes"),
                    "uuid": slide["id"].as_str().filter(|id| !id.is_empty())
                        .map_or_else(String::new, |id| api_uuid(id).to_string()),
                })
            };
            Ok(json!({"current": slide("currentSlide"), "next": slide("nextSlide")}))
        }),
        ["v1", "status", "screens"] => with_status(backend, |status| {
            Ok(data::array(status, "outputs")?
                .iter()
                .enumerate()
                .map(|(index, screen)| {
                    json!({
                        "id": identity(data::text(screen, "id"), data::text(screen, "label"), index),
                        "screen_type": screen["type"],
                    })
                })
                .collect())
        }),
        ["v1", "status", screens @ ("audience_screens" | "stage_screens")] => {
            with_status(backend, |status| {
                let kind = screen_type(screens);
                Ok(json!(data::array(status, "outputs")?.iter().any(
                    |screen| screen["type"] == kind && screen["active"] == true
                )))
            })
        }
        ["v1", "capture", "status"] => with_status(backend, |status| {
            let capture = &status["captureStatus"];
            let seconds = capture["elapsedSeconds"]
                .as_f64()
                .ok_or("Recording status is unavailable.")?;
            let error = capture["error"].as_str();
            Ok(json!({
                "status": if error.is_some() { "error" } else if capture["active"] == true { "active" } else { "inactive" },
                "capture_time": data::format_clock((seconds * 1000.) as i64),
                "status_description": error.unwrap_or_default(),
            }))
        }),
        ["v1", "capture", "start"] => with_status(backend, |status| {
            let presets = data::array(status, "recordingPresets")?
                .iter()
                .filter(|preset| preset["enabled"] == true)
                .collect::<Vec<_>>();
            let [preset] = presets.as_slice() else {
                return Err(if presets.is_empty() {
                    "There is no recording preset."
                } else {
                    "There are several recording presets; start one with a macro."
                }
                .into());
            };
            let mut command = json!({"command": "capture", "action": "start"});
            command["id"] = preset["id"].clone();
            send_to_workspace(backend, status, command)
        }),
        ["v1", "capture", "stop"] => with_status(backend, |status| {
            send_to_workspace(
                backend,
                status,
                json!({"command": "capture", "action": "stop"}),
            )
        }),
        ["v1", "transport", "announcement", action @ ("play" | "pause")] => {
            control_announcement(backend, action)
        }
        ["v1", "transport", layer, "time"] => {
            clock(backend, layer).map(|(position, _, _)| json!(position))
        }
        ["v1", "transport", layer, "go_to_end"] => seek(backend, layer, |_, end| end),
        ["v1", "transport", layer, skip @ ("skip_forward" | "skip_backward"), seconds] => seconds
            .parse::<f64>()
            .ok()
            .filter(|seconds| seconds.is_finite())
            .ok_or_else(|| "The time must be a number of seconds.".to_string())
            .and_then(|seconds| {
                let seconds = if *skip == "skip_forward" {
                    seconds
                } else {
                    -seconds
                };
                seek(backend, layer, |position, _| position + seconds)
            }),
        _ => return None,
    })
}

fn with_status(
    backend: &dyn Backend,
    run: impl FnOnce(&Value) -> Result<Value, String>,
) -> Result<Value, String> {
    run(&*backend.full()?)
}

fn send(backend: &dyn Backend, command: Value) -> Result<Value, String> {
    backend.command(&command)?;
    Ok(Value::Null)
}

fn send_to_workspace(
    backend: &dyn Backend,
    status: &Value,
    mut command: Value,
) -> Result<Value, String> {
    command["workspacePath"] = json!(data::workspace_path(status)?);
    send(backend, command)
}

fn presentation(status: &Value, selector: &str) -> Result<data::Resolved, String> {
    match selector {
        "active" => live_resolved(status),
        "focused" => focused_resolved(status),
        _ => catalog::resolve_presentation(status, selector),
    }
}

fn first_enabled(slides: &[Value]) -> Result<usize, String> {
    slides
        .iter()
        .position(|slide| slide["disabled"] != true)
        .ok_or_else(|| "The presentation has no enabled slides.".into())
}

fn trigger_first(
    backend: &dyn Backend,
    status: &Value,
    resolved: data::Resolved,
) -> Result<Value, String> {
    let first = first_enabled(&resolved.slides)?;
    trigger(backend, status, resolved, first)
}

/// The next slide or build, or the next playlist entry when the live presentation has none left.
fn step(backend: &dyn Backend, direction: &str) -> Result<Value, String> {
    let forward = direction == "next";
    let status = backend.full()?;
    let result = backend
        .command(&json!({"command": if forward { "nextSlide" } else { "previousSlide" }}))?;
    if result["changed"] == false && status["presentation"]["playlistEntryId"].is_string() {
        let selector = playlist_selector(&status, "active")?;
        let index = entry_neighbor(&status, &selector, forward)?;
        return trigger_entry(backend, &status, "active", Some(index));
    }
    Ok(Value::Null)
}

fn playlist_selector(status: &Value, selector: &str) -> Result<String, String> {
    let field = match selector {
        "active" => "livePlaylistId",
        "focused" => "focusedPlaylistId",
        _ => return Ok(selector.into()),
    };
    status[field]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(|id| api_uuid(id).to_string())
        .ok_or_else(|| format!("There is no {selector} playlist."))
}

/// The playlist positions that start something: presentations that are not hidden.
fn playable_entries(items: &[Value]) -> impl DoubleEndedIterator<Item = usize> + '_ {
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| item["type"] == "presentation" && item["isHidden"] != true)
        .map(|(index, _)| index)
}

/// Counts from the live entry. A playlist that is not live starts at its first entry.
fn entry_neighbor(status: &Value, selector: &str, forward: bool) -> Result<usize, String> {
    let items = catalog::playlist_entries(status, selector)?;
    let live = status["presentation"]["playlistEntryId"]
        .as_str()
        .and_then(|id| items.iter().position(|item| item["id"] == id));
    let mut entries = playable_entries(items);
    match (live, forward) {
        (Some(live), true) => entries.find(|index| *index > live),
        (Some(live), false) => entries.rfind(|index| *index < live),
        (None, true) => entries.next(),
        (None, false) => None,
    }
    .ok_or_else(|| "The playlist has no further presentation.".into())
}

fn playlist_entry(status: &Value, selector: &str, index: usize) -> Result<data::Resolved, String> {
    catalog::resolve_playlist_presentation(status, &playlist_selector(status, selector)?, index)
}

fn trigger_entry(
    backend: &dyn Backend,
    status: &Value,
    selector: &str,
    index: Option<usize>,
) -> Result<Value, String> {
    let index = match index {
        Some(index) => index,
        None => {
            let selector = playlist_selector(status, selector)?;
            playable_entries(catalog::playlist_entries(status, &selector)?)
                .next()
                .ok_or("The playlist has no presentation.")?
        }
    };
    trigger_first(backend, status, playlist_entry(status, selector, index)?)
}

/// Selects a presentation or playlist in the operator window without changing the output.
fn focus(backend: &dyn Backend, status: &Value, target: &Value) -> Result<Value, String> {
    let mut command = json!({"command": "focus"});
    for field in [
        "libraryId",
        "presentationId",
        "playlistId",
        "playlistEntryId",
    ] {
        command[field] = target[field].clone();
    }
    send_to_workspace(backend, status, command)
}

fn focus_playlist(backend: &dyn Backend, selector: &str) -> Result<Value, String> {
    with_status(backend, |status| {
        let selector = playlist_selector(status, selector)?;
        let id = catalog::playlist_source(status, &selector)?["id"].clone();
        focus(backend, status, &json!({ "playlistId": id }))
    })
}

fn announcement(status: &Value) -> Result<data::Resolved, String> {
    let id = status["announcements"]["item"]["id"]
        .as_str()
        .ok_or("There is no active announcement.")?;
    catalog::resolve_presentation(status, &api_uuid(id).to_string())
}

fn control_announcement(backend: &dyn Backend, action: &str) -> Result<Value, String> {
    with_status(backend, |status| {
        announcement(status)?;
        send_to_workspace(
            backend,
            status,
            json!({"command": "announcement", "action": action}),
        )
    })
}

/// The player may leave out disabled slides, so the slide is named by its id and how often that id came before.
fn show_announcement(
    backend: &dyn Backend,
    status: &Value,
    slides: &[Value],
    index: usize,
) -> Result<Value, String> {
    let slide = slides.get(index).ok_or("The cue index is unavailable.")?;
    if slide["disabled"] == true {
        return Err("The requested cue is disabled.".into());
    }
    let occurrence = slides[..index]
        .iter()
        .filter(|other| other["id"] == slide["id"])
        .count();
    send_to_workspace(
        backend,
        status,
        json!({"command": "announcement", "action": "show", "slideId": slide["id"], "occurrence": occurrence}),
    )
}

fn screen_type(screens: &str) -> &'static str {
    if screens == "stage_screens" {
        "stage"
    } else {
        "audience"
    }
}

fn set_screens(
    backend: &dyn Backend,
    screens: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    let enabled = body
        .and_then(Value::as_bool)
        .ok_or("The body must be true or false.")?;
    with_status(backend, |status| {
        send_to_workspace(
            backend,
            status,
            json!({"command": "screens", "screenType": screen_type(screens), "enabled": enabled}),
        )
    })
}

/// The position, start and end in seconds of the clock that plays on a layer now.
fn clock(backend: &dyn Backend, layer: &str) -> Result<(f64, f64, f64), String> {
    let music = match layer {
        "audio" => true,
        "presentation" => false,
        _ => return Err("This layer has no clock. Use presentation or audio.".into()),
    };
    let clock = backend.playback(music)?;
    let seconds = |field: &str| clock[field].as_f64().filter(|value| value.is_finite());
    let start = if music {
        0.
    } else {
        seconds("inSeconds").unwrap_or(0.)
    };
    Ok((
        seconds("currentTime").ok_or("The playback position is unavailable.")?,
        start,
        seconds("outSeconds")
            .or_else(|| seconds("duration"))
            .filter(|end| *end > start)
            .ok_or("The media duration is unavailable.")?,
    ))
}

fn seek(
    backend: &dyn Backend,
    layer: &str,
    target: impl FnOnce(f64, f64) -> f64,
) -> Result<Value, String> {
    let (position, start, end) = clock(backend, layer)?;
    with_status(backend, |status| {
        let media = &status[if layer == "audio" {
            "audio"
        } else {
            "background"
        }];
        send_to_workspace(
            backend,
            status,
            json!({
                "command": "media",
                "action": "seek",
                "id": media["id"],
                "selectionId": media["selectionId"],
                "position": 0,
                "sourceSeconds": target(position, end).clamp(start, end),
            }),
        )
    })
}
