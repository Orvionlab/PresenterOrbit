use super::*;

#[derive(Default)]
pub(super) struct Preparation {
    pub hovered: String,
    pub key: Value,
    pub revision: u64,
    busy: bool,
}

/// Both the UI previews and the detached program process need their own process-local pixels.
fn prepare(host: &orbit_host::Host, requests: Value) -> Result<(), String> {
    host.invoke("prepareMedia", vec![requests.clone()])?;
    if let Some(route) = host
        .try_state::<crate::output_process::OutputRoute>()
        .and_then(|route| route.0.get())
    {
        if route.attached() {
            crate::state::runtime::output_call(host, "prepareMedia", vec![requests])?;
        }
    }
    Ok(())
}

impl MediaBin {
    pub(super) fn prepare_media(&mut self, cx: &mut Context<Self>) {
        if self.preparation.busy {
            return;
        }
        let cue_media = &self.runtime.ui.read(cx).hovered_cue_media;
        let upcoming = self
            .next_cue
            .as_ref()
            .and_then(|taken| taken.prepared.as_deref())
            .and_then(|id| self.media.iter().find(|item| item["id"] == id))
            .filter(|item| item["missing"] != true);
        let key = json!([
            self.workspace,
            self.preparation.revision,
            self.library,
            self.preparation.hovered,
            self.selected,
            cue_media,
            upcoming,
            self.runtime.output.read(cx).media_preparation_epoch
        ]);
        if self.preparation.key == key {
            return;
        }
        let rows: Vec<_> = self
            .rows
            .iter()
            .filter(|item| {
                matches!(item["type"].as_str(), Some("image" | "video")) && item["missing"] != true
            })
            .collect();
        let start = rows
            .iter()
            .position(|item| item["id"] == self.preparation.hovered)
            .or_else(|| rows.iter().position(|item| item["id"] == self.selected))
            .unwrap_or(0);
        let mut standby = true;
        let mut seen = std::collections::HashSet::new();
        let requests: Vec<_> = upcoming.into_iter()
            .chain(cue_media)
            .chain(rows[start..].iter().chain(&rows[..start]).copied())
            .filter_map(|item| {
                let transport = item.get("mediaTransport");
                let looping = item["backgroundPlayback"] == "loop";
                let start = if item["type"] == "video" {
                    transport.map_or(json!(0), |transport| transport["inSeconds"].clone())
                } else {
                    json!(0)
                };
                if !seen.insert((&item["sourcePath"], &item["type"], start.clone())) {
                    return None;
                }
                let mut request =
                    json!({"path":item["sourcePath"],"kind":item["type"],"startSeconds":start});
                if item["type"] == "video"
                    && transport
                        .and_then(|transport| transport["rate"].as_f64())
                        .is_none_or(|rate| rate > 0.0)
                    && std::mem::take(&mut standby)
                {
                    request["standby"] = json!({
                        "loopInput": looping
                            && start.as_f64() == Some(0.0)
                            && transport.is_none_or(|transport| {
                                transport["outSeconds"].is_null() && transport["loopOptions"].is_null()
                            }),
                        "hardwareDisabled": orbit_host::motion_background::media_decoding_mode(item)
                            == Some("disabled"),
                        "turned": orbit_host::native_compositor::quarter_turned(item.get("mediaRotation")),
                    });
                }
                Some(request)
            })
            .collect();
        self.preparation.key = key;
        self.preparation.busy = true;
        let host = self.runtime.host.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { prepare(&host, json!(requests)) })
                .await;
            this.update(cx, |this, cx| {
                this.preparation.busy = false;
                if let Err(error) = result {
                    this.runtime.status.update(cx, |status, cx| {
                        status.message = error;
                        cx.notify();
                    });
                }
                this.prepare_media(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
