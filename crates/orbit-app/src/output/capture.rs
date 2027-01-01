//! Recording of program output. The picture and the program audio exist in the output process, so the recording
//! runs there: this process resolves the preset (from the workspace) and its stream key (from the app data),
//! which only it can read, and sends them over the link. The output process writes only into the preset's
//! recording directory or stream ingest.

use gpui::{App, AppContext, Entity};
use orbit_host::{CaptureCodec, Host};
use serde_json::{json, Value};

use crate::state::runtime::{output_call, Runtime};

#[derive(Default)]
pub struct CaptureState {
    pub status: Value,
    pub error: Option<String>,
    pub busy: bool,
    generation: u64,
}

impl CaptureState {
    pub fn active(&self) -> bool {
        self.status["active"] == true
    }

    pub fn finalizing(&self) -> bool {
        self.status["finalizing"] == true
    }

    pub fn poll(state: &Entity<Self>, host: Host, cx: &mut App) {
        let state = state.downgrade();
        cx.spawn(async move |cx| loop {
            let Ok((busy, generation)) =
                state.update(cx, |state, _| (state.busy, state.generation))
            else {
                break;
            };
            if !busy {
                let host = host.clone();
                let next = cx.background_spawn(async move { poll_status(&host) }).await;
                let _ = state.update(cx, |state, cx| {
                    if let Ok(next) = next {
                        if state.generation == generation && state.status != next {
                            state.status = next;
                            cx.notify();
                        }
                    }
                });
            }
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
        })
        .detach();
    }
}

pub fn active_preset(runtime: &Runtime, cx: &App) -> Option<String> {
    runtime.content.read(cx).workspace["recordingPresets"]
        .as_array()?
        .iter()
        .find(|entry| entry["active"] == true && entry["capture"].is_object())?["id"]
        .as_str()
        .map(str::to_string)
}

pub fn optional_codecs(host: &Host) -> Result<Vec<CaptureCodec>, String> {
    let response = host.invoke("listOptionalCaptureCodecs", vec![])?;
    serde_json::from_value(response).map_err(|error| error.to_string())
}

pub fn saved_stream_key(
    host: &Host,
    workspace: &str,
    preset_id: &str,
) -> Result<Option<String>, String> {
    let value = host.invoke(
        "readCaptureStreamKey",
        vec![json!(workspace), json!(preset_id)],
    )?;
    serde_json::from_value(value).map_err(|_| "The saved stream key could not be read.".into())
}

pub fn run(runtime: &Runtime, start_id: Option<String>, cx: &mut App) {
    let workspace = runtime.content.read(cx).workspace_path.clone();
    let status = &runtime.capture.read(cx).status;
    let path = status["filePath"].as_str().map(str::to_owned);
    let preset = status["presetId"].clone();
    request(
        runtime,
        start_id.is_some(),
        cx,
        move |host| match start_id {
            Some(id) => {
                let status = start(host, &workspace, &id)?;
                if !status["error"].is_string() {
                    let action = json!({"type":"capture","targetId":id,"value":"start"});
                    host.share_action(&workspace, &action)?;
                }
                Ok(status)
            }
            None => {
                // A failed link must not keep this recording running.
                let action = json!({"type":"capture","targetId":preset,"value":"stop"});
                let shared = host.share_action(&workspace, &action);
                let status = stop_if_current(
                    host,
                    &path.ok_or("The current recording path is unavailable.")?,
                )?;
                shared.map(|()| status)
            }
        },
    );
}

pub fn start_draft(runtime: &Runtime, preset: Value, key: String, cx: &mut App) {
    request(runtime, true, cx, move |host| {
        output_call(
            host,
            "startCaptureResolved",
            vec![json!({"preset": preset, "streamKey": key})],
        )
    });
}

fn request(
    runtime: &Runtime,
    start: bool,
    cx: &mut App,
    send: impl FnOnce(&Host) -> Result<Value, String> + Send + 'static,
) {
    let state = runtime.capture.clone();
    let current = state.read(cx);
    if current.busy || current.finalizing() || current.active() == start {
        return;
    }
    state.update(cx, |state, cx| {
        state.busy = true;
        state.error = None;
        state.generation += 1;
        cx.notify();
    });
    let host = runtime.host.clone();
    cx.spawn(async move |cx| {
        let result = cx.background_spawn(async move { send(&host) }).await;
        state.update(cx, |state, cx| {
            state.busy = false;
            match result {
                Ok(status) => state.status = status,
                Err(error) => state.error = Some(error),
            }
            cx.notify();
        });
    })
    .detach();
}

/// `startCapture`: resolves the preset here, then starts the recording where the program output is.
pub fn start(host: &Host, workspace: &str, preset_id: &str) -> Result<Value, String> {
    let resolved = host.invoke(
        "resolveCaptureStart",
        vec![json!(workspace), json!(preset_id)],
    )?;
    output_call(host, "startCaptureResolved", vec![resolved])
}

/// `stopCapture`. A recording ends with its workspace, which the output process does not know about, so a
/// workspace switch calls this too.
pub fn stop(host: &Host) -> Result<Value, String> {
    output_call(host, "stopCapture", Vec::new())
}

/// `stopCapture` for the recording the operator was asked about: it does nothing when another one runs.
pub fn stop_if_current(host: &Host, file_path: &str) -> Result<Value, String> {
    output_call(host, "stopCapture", vec![json!(file_path)])
}

fn poll_status(host: &Host) -> Result<Value, String> {
    let next = status(host)?;
    if host
        .try_state::<crate::output_process::OutputRoute>()
        .is_some()
    {
        host.invoke("acceptCaptureStatus", vec![next.clone()])?;
    }
    Ok(next)
}

/// `getCaptureStatus` of the recording that runs in the output process.
pub fn status(host: &Host) -> Result<Value, String> {
    output_call(host, "getCaptureStatus", Vec::new())
}
