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
        let cue_media = self.runtime.ui.read(cx).hovered_cue_media.as_ref();
        let key = json!([
            self.workspace,
            self.preparation.revision,
            self.library,
            self.preparation.hovered,
            self.selected,
            cue_media,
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
        let cue_item = cue_media.and_then(|cue| {
            self.media.iter().find(|item| {
                item["id"] == cue.asset_id && item["type"] == "video" && item["missing"] != true
            })
        });
        let requests: Vec<_> = cue_item
            .into_iter()
            .chain(
                rows[start..]
                    .iter()
                    .chain(&rows[..start])
                    .copied()
                    .filter(|item| cue_item.is_none_or(|cue| cue["id"] != item["id"])),
            )
            .map(|item| {
                let cue = cue_media.filter(|cue| item["id"] == cue.asset_id);
                let transport = cue
                    .and_then(|cue| cue.transport.as_ref())
                    .or_else(|| item.get("mediaTransport"));
                let looping = cue
                    .and_then(|cue| cue.looping)
                    .unwrap_or_else(|| item["backgroundPlayback"] == "loop");
                let start = if item["type"] == "video" {
                    transport.map_or(json!(0), |transport| transport["inSeconds"].clone())
                } else {
                    json!(0)
                };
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
                    });
                }
                request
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
