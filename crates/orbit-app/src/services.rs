//! Controller-side feature calls. Workspace writers use the revision lane; output clocks stay in the output process.
use crate::state::runtime::Runtime;

/// Forward the controller ticker status to the output process.
pub fn start(runtime: Runtime, cx: &mut gpui::App) {
    cx.spawn(async move |cx| loop {
        let path = cx.update(|cx| runtime.content.read(cx).workspace_path.clone());
        let host = runtime.host.clone();
        let request_path = path.clone();
        let result = cx
            .background_spawn(async move {
                if request_path.is_empty() {
                    Ok(Value::Null)
                } else {
                    host.invoke("getTickerStatus", vec![json!(request_path)])
                }
            })
            .await;
        match result {
            Ok(ticker) => {
                if cx.update(|cx| runtime.content.read(cx).workspace_path == path) {
                    let host = runtime.host.clone();
                    if let Err(error) = cx
                        .background_spawn(async move {
                            if host
                                .try_state::<crate::output_process::OutputRoute>()
                                .is_some_and(|route| {
                                    route.0.get().is_none_or(|link| !link.attached())
                                })
                            {
                                // The next tick will pick up a new connection.
                                return Ok(Value::Null);
                            }
                            crate::state::runtime::output_call(
                                &host,
                                "acceptLinkedServiceState",
                                vec![json!({"ticker":ticker})],
                            )
                        })
                        .await
                    {
                        cx.update(|cx| {
                            runtime.status.update(cx, |status, cx| {
                                status.message = error;
                                cx.notify();
                            })
                        });
                    }
                }
            }
            Err(error) => cx.update(|cx| {
                runtime.status.update(cx, |status, cx| {
                    status.message = error;
                    cx.notify();
                })
            }),
        }
        cx.background_executor()
            .timer(std::time::Duration::from_millis(250))
            .await;
    })
    .detach();
}
use gpui::{AppContext, AsyncApp};
use serde_json::{json, Value};

pub async fn call(
    runtime: &Runtime,
    cx: &AsyncApp,
    method: &'static str,
    args: Vec<Value>,
    write: bool,
) -> Result<Value, String> {
    call_after(runtime, cx, method, args, write, Vec::new()).await
}

/// [`call`] with arguments that follow the revision a write carries, such as the duplicate choice of a bundle
/// import.
pub async fn call_after(
    runtime: &Runtime,
    cx: &AsyncApp,
    method: &'static str,
    mut args: Vec<Value>,
    write: bool,
    trailing: Vec<Value>,
) -> Result<Value, String> {
    call_operation(runtime, cx, write, move |host, revision| {
        if write {
            args.push(json!(revision));
            args.extend(trailing);
        }
        host.invoke(method, args)
    })
    .await
}

pub async fn call_workspace(
    runtime: &Runtime,
    cx: &AsyncApp,
    operation: impl FnOnce(orbit_host::Host, u64) -> Result<Value, String> + Send + 'static,
) -> Result<Value, String> {
    call_operation(runtime, cx, true, operation).await
}

async fn call_operation(
    runtime: &Runtime,
    cx: &AsyncApp,
    write: bool,
    operation: impl FnOnce(orbit_host::Host, u64) -> Result<Value, String> + Send + 'static,
) -> Result<Value, String> {
    let path = cx.update(|cx| runtime.content.read(cx).workspace_path.clone());
    let retired = std::rc::Rc::new(std::cell::Cell::new(false));
    let watching = retired.clone();
    let scope = path.clone();
    let _subscription = cx.update(|cx| {
        cx.observe(&runtime.content, move |content, cx| {
            if content.read(cx).workspace_path != scope {
                watching.set(true);
            }
        })
    });
    let host = runtime.host.clone();
    let mut answer = if write {
        runtime
            .lanes
            .workspace(&path, move |revision| operation(host, revision))
            .await
            .map_err(|_| "The workspace queue stopped.".to_string())?
    } else {
        cx.background_spawn(async move { operation(host, 0) }).await
    }?;
    if retired.get() || cx.update(|cx| runtime.content.read(cx).workspace_path != path) {
        return Err("The workspace changed while the request was running.".into());
    }
    if let Some(error) = answer["snapshotError"].as_str() {
        return Err(error.to_string());
    }
    if write && answer.get("keys").is_some() {
        runtime.apply_changed_keys(cx, &path, &answer).await?;
        if retired.get() {
            return Err("The workspace changed while the request was running.".into());
        }
        return Ok(answer);
    }
    // A batch can have committed earlier files before pausing for a duplicate.
    if write
        && (answer.get("workspaceSnapshot").is_some()
            || (answer["duplicates"].is_null() && answer["unchanged"] != true))
    {
        let snapshot = match answer.get_mut("workspaceSnapshot") {
            Some(workspace) => {
                let workspace = workspace.take();
                cx.background_spawn(async move {
                    crate::collections::model::Snapshot::parse(&workspace)
                })
                .await?
            }
            None => runtime.read_snapshot(cx, &path).await?,
        };
        if retired.get() {
            return Err("The workspace changed while the request was running.".into());
        }
        cx.update(|cx| {
            if !retired.get() && runtime.content.read(cx).workspace_path == path {
                runtime.content.update(cx, |content, cx| {
                    content.apply_canonical(snapshot);
                    cx.notify();
                });
            }
        });
    }
    Ok(answer)
}

pub fn entries(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}
pub fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or("").to_string()
}
/// The presentations as `(id, title)` choices, without copying the library.
pub fn presentation_choices(workspace: &impl orbit_host::WorkspaceRead) -> Vec<(String, String)> {
    workspace
        .presentation_records()
        .unwrap_or_default()
        .into_iter()
        .map(|item| (text(item, "id"), text(item, "title")))
        .collect()
}

pub fn choices(value: &Value, label: &str) -> Vec<(String, String)> {
    entries(value)
        .iter()
        .map(|v| (text(v, "id"), text(v, label)))
        .collect()
}
