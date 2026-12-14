use super::{json, Host, Mutex, SharedState, Uuid, Value};
use crate::lyrics::{arrangement, split, Provider, Track};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    lyric_result_id: String,
}

pub(super) fn search(
    app: &Host,
    shared: &Mutex<SharedState>,
    body: &[u8],
) -> Result<Value, String> {
    let Search { query } =
        serde_json::from_slice(body).map_err(|e| format!("Invalid lyric search: {e}"))?;
    let sources = Provider::enabled(&crate::read_settings(app)?);
    if sources.is_empty() {
        return Err("Enable at least one online source in song search.".into());
    }
    let count = sources.len();
    let query = query.as_str();
    let responses = std::thread::scope(|scope| {
        let workers = sources
            .into_iter()
            .map(|provider| (provider, scope.spawn(move || provider.search(query))))
            .collect::<Vec<_>>();
        workers
            .into_iter()
            .map(|(provider, worker)| {
                (
                    provider,
                    worker
                        .join()
                        .map_err(|_| "Search worker failed.".to_string())
                        .and_then(|r| r),
                )
            })
            .collect::<Vec<_>>()
    });
    let mut results = Vec::new();
    let mut errors = Vec::new();
    let mut tracks = Vec::new();
    for (provider, response) in responses {
        match response {
            Ok(items) => {
                for track in items.into_iter().take(5) {
                    let id = Uuid::new_v4();
                    results.push(json!({"lyricResultId":id.to_string(),"source":provider.name(),"title":track.track_name,"artist":track.artist_name}));
                    tracks.push((id, track));
                }
            }
            Err(error) => errors.push(json!({"source":provider.name(),"error":error})),
        }
    }
    if errors.len() == count {
        return Err(format!(
            "All lyric sources failed: {}",
            Value::Array(errors)
        ));
    }
    let mut state = shared.lock().map_err(|_| "Song results unavailable.")?;
    state.lyric_results.extend(tracks);
    while state.lyric_results.len() > 80 {
        state.lyric_results.pop_front();
    }
    Ok(json!({"results":results,"errors":errors}))
}

fn resolve(app: &Host, shared: &Mutex<SharedState>, id: &str) -> Result<(Track, String), String> {
    let id = Uuid::parse_str(id).map_err(|_| "Invalid lyricResultId.")?;
    let track = shared
        .lock()
        .map_err(|_| "Song results unavailable.")?
        .lyric_results
        .iter()
        .find(|(key, _)| *key == id)
        .map(|(_, track)| track.clone())
        .ok_or("Unknown or expired lyricResultId. Run search_lyrics again.")?;
    if !Provider::enabled(&crate::read_settings(app)?).contains(&track.provider) {
        return Err("The selected lyric source is disabled.".into());
    }
    let text = track.lyrics()?;
    if let Some((_, cached)) = shared
        .lock()
        .map_err(|_| "Song results unavailable.")?
        .lyric_results
        .iter_mut()
        .find(|(key, _)| *key == id)
    {
        cached.cache_lyrics(text.clone());
    }
    Ok((track, text))
}

pub(super) fn get(app: &Host, shared: &Mutex<SharedState>, body: &[u8]) -> Result<Value, String> {
    let Selection { lyric_result_id } =
        serde_json::from_slice(body).map_err(|e| format!("Invalid song selection: {e}"))?;
    let (track, text) = resolve(app, shared, &lyric_result_id)?;
    Ok(
        json!({"source":track.provider.name(),"title":track.track_name,"artist":track.artist_name,"lyrics":text}),
    )
}

pub(super) fn prepare(
    app: &Host,
    shared: &Mutex<SharedState>,
    id: &str,
    mutation: &mut Value,
) -> Result<(), String> {
    let (track, text) = resolve(app, shared, id)?;
    let (slides, order) = arrangement(&split(&text, 4, true));
    if slides.is_empty() {
        return Err("No slides found in the selected lyrics.".into());
    }
    let (contents, groups): (Vec<_>, Vec<_>) = slides.into_iter().unzip();
    mutation["slideContents"] = json!(contents);
    mutation["slideGroups"] = json!(groups);
    mutation["arrangement"] = json!({"name":"Default","slideOrder":order});
    mutation["ccli"] = json!({"title":track.track_name,"artistCredits":track.artist_name});
    Ok(())
}
