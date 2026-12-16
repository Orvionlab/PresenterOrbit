use super::*;
use gpui::{Pixels, Point, ScrollStrategy};
use orbit_host::workspace_ops;
use std::time::Instant;

const LONG_PRESS: Duration = Duration::from_millis(450);

pub(super) struct GraphicsPress {
    id: String,
    pub ids: Arc<[String]>,
    library: String,
    pub audio: bool,
    workspace: String,
    started: Instant,
    pub active: bool,
    pub position: Point<Pixels>,
}
impl MediaBin {
    /// Audio reorders start with the native drag; graphics retain their hold gesture.
    pub(super) fn graphics_begin(
        &mut self,
        id: String,
        ids: Arc<[String]>,
        position: Point<Pixels>,
        audio: bool,
        cx: &mut Context<Self>,
    ) {
        if (!audio && self.busy) || self.workspace.is_empty() {
            return;
        }
        self.suppress_click = false;
        self.graphics_press = Some(GraphicsPress {
            id,
            ids,
            library: self.library_for(audio).clone(),
            audio,
            workspace: self.workspace.clone(),
            started: Instant::now(),
            active: false,
            position,
        });
        cx.notify();
    }
    pub(super) fn activate_drag(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(press) = self.graphics_press.as_mut().filter(|press| press.id == id) {
            if press.audio || press.ids.len() > 1 || press.started.elapsed() >= LONG_PRESS {
                press.active = true;
                self.suppress_click = true;
                cx.notify();
            }
        }
    }

    pub(super) fn graphics_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(press) = self.graphics_press.as_mut() else {
            return;
        };
        let library = if press.audio {
            &self.audio_library
        } else {
            &self.library
        };
        if &press.library != library || press.workspace != self.workspace {
            self.graphics_cancel(cx);
            return;
        }
        press.position = position;
        let viewport = if press.audio {
            &self.audio_grid_bounds
        } else {
            &self.grid_bounds
        };
        if !viewport
            .borrow()
            .is_some_and(|bounds| bounds.contains(&position))
        {
            if self.graphics_drop.take().is_some() {
                cx.notify();
            }
            return;
        }
        if !press.audio && !press.active && press.started.elapsed() >= LONG_PRESS {
            press.active = true;
            self.suppress_click = true;
        }
        if !press.active {
            return;
        }
        let audio = press.audio;
        let library = press.library.clone();
        let rows = if audio { &self.audio_rows } else { &self.rows };
        let bounds = if audio {
            &self.audio_card_bounds
        } else {
            &self.card_bounds
        }
        .borrow();
        let tiles = rows.iter().enumerate().filter_map(|(index, item)| {
            bounds.get(text(item, "id")).map(|bounds| (index, *bounds))
        });
        let Some(gap) = crate::gap::gap_at(position, tiles, audio || !self.grid) else {
            return;
        };
        let count = rows.len();
        let (target, after) = if gap >= count {
            (count - 1, true)
        } else {
            (gap, false)
        };
        let target = text(&rows[target], "id").to_string();
        self.graphics_drop = Some((target, after, library));
        cx.notify();
    }
    pub(super) fn graphics_tick(&mut self, cx: &mut Context<Self>) {
        let Some(position) = self.graphics_press.as_ref().map(|press| press.position) else {
            return;
        };
        self.graphics_move(position, cx);
        if !self
            .graphics_press
            .as_ref()
            .is_some_and(|press| press.active)
        {
            return;
        }
        let audio = self
            .graphics_press
            .as_ref()
            .is_some_and(|press| press.audio);
        let scroll = if audio {
            &self.audio_scroll
        } else {
            &self.grid_scroll
        };
        let Some(bounds) = *(if audio {
            &self.audio_grid_bounds
        } else {
            &self.grid_bounds
        })
        .borrow() else {
            return;
        };
        if !bounds.contains(&position) {
            return;
        }
        let zone = cx.theme().metrics.control_height;
        let top = scroll.0.borrow().base_handle.logical_scroll_top().0;
        let columns = if !audio && self.grid {
            self.grid_columns
        } else {
            1
        };
        let last = if audio {
            self.audio_visible.len()
        } else {
            self.visible.len()
        }
        .div_ceil(columns)
        .saturating_sub(1);
        if position.y < bounds.top() + zone && position.y >= bounds.top() {
            scroll.scroll_to_item(top.saturating_sub(1), ScrollStrategy::Top);
            cx.notify();
        } else if position.y > bounds.bottom() - zone && position.y <= bounds.bottom() {
            scroll.scroll_to_item((top + 1).min(last), ScrollStrategy::Top);
            cx.notify();
        }
    }
    pub(super) fn graphics_cancel(&mut self, cx: &mut Context<Self>) {
        self.suppress_click |= self
            .graphics_press
            .as_ref()
            .is_some_and(|press| press.active);
        self.graphics_press = None;
        self.graphics_drop = None;
        cx.notify();
    }
    pub(super) fn graphics_finish(&mut self, cx: &mut Context<Self>) {
        let Some(press) = self.graphics_press.take() else {
            return;
        };
        let target = self.graphics_drop.take();
        if !press.active
            || &press.library != self.library_for(press.audio)
            || press.workspace != self.workspace
        {
            cx.notify();
            return;
        }
        self.suppress_click = true;
        if let Some((target, after, library)) =
            target.filter(|(_, _, library)| library == self.library_for(press.audio))
        {
            if let Some((media, libraries)) = model::reorder_media(
                &self.media,
                &self.libraries,
                &library,
                press.audio,
                if press.audio {
                    &self.audio_rows
                } else {
                    &self.rows
                },
                &press.ids,
                (&target, after),
            ) {
                if media != self.media || libraries != self.libraries {
                    self.stage_media_edit(Some(media), Some(libraries), cx);
                }
            }
        }
        cx.notify();
    }
    /// Shows the edited lists at once and saves the change as record operations.
    pub(super) fn stage_media_edit(
        &mut self,
        media: Option<Vec<Value>>,
        libraries: Option<Vec<Value>>,
        cx: &mut Context<Self>,
    ) {
        let edits = [
            ("media", &self.media, media.as_ref()),
            ("mediaLibraries", &self.libraries, libraries.as_ref()),
        ];
        let ops = edits
            .into_iter()
            .filter_map(|(collection, before, after)| {
                Some(workspace_ops::diff(collection, before, after?))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|ops| ops.concat());
        let runtime = self.runtime.clone();
        let token = ops.and_then(|ops| {
            if ops.is_empty() {
                return Ok(None);
            }
            let token = runtime.content.update(cx, |content, cx| {
                let token = content.push_ops(ops.clone());
                cx.notify();
                token
            })?;
            Ok(Some((token, ops)))
        });
        let (token, ops) = match token {
            Ok(Some(pending)) => pending,
            Ok(None) => return,
            Err(error) => {
                self.media_edit_failed(error, cx);
                return;
            }
        };
        if let Some(media) = media {
            self.media = media;
        }
        if let Some(libraries) = libraries {
            self.libraries = libraries;
        }
        self.rebuild();
        cx.notify();
        let (host, path) = (runtime.host.clone(), self.workspace.clone());
        let answer = runtime.lanes.workspace(&path.clone(), move |_| {
            host.invoke("applyWorkspaceOps", vec![json!(path), json!(ops)])
        });
        cx.spawn(async move |this, cx| {
            let confirmed = answer
                .await
                .map_err(|_| "The workspace queue stopped.".to_string())
                .and_then(|value| value)
                .and_then(|mut response| {
                    serde_json::from_value::<Vec<workspace_ops::Op>>(response["ops"].take())
                        .map_err(|error| format!("Invalid confirmed operations: {error}"))
                });
            let _ = this.update(cx, |this, cx| {
                let outcome = runtime.content.update(cx, |content, cx| {
                    let outcome = match confirmed {
                        Ok(confirmed) => content.confirm_ops(token, &confirmed),
                        Err(error) => {
                            content.reject_ops(token);
                            Err(error)
                        }
                    };
                    cx.notify();
                    outcome
                });
                if let Err(error) = outcome {
                    this.media_edit_failed(error, cx);
                }
            });
        })
        .detach();
    }

    /// Reports a media edit that is not saved; the lists show what the host has.
    fn media_edit_failed(&mut self, error: String, cx: &mut Context<Self>) {
        if self.marker_draft.is_some() {
            self.marker_baseline = self.runtime.content.read(cx).workspace["media"]
                .as_array()
                .and_then(|media| media.iter().find(|item| item["id"] == self.selected))
                .map(|item| item.get("markers").cloned().unwrap_or_else(|| json!([])));
        }
        self.source = Default::default();
        self.refresh(cx);
        self.runtime.status.update(cx, |status, cx| {
            status.message = error;
            cx.notify();
        });
    }
}
