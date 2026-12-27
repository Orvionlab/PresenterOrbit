use gpui::{div, prelude::*, Context, Entity, Pixels, Window};
use orbit_ui::controls::{
    password_state, ActionButton, ButtonVariant, IconButton, InputState, Popover, Select,
    SelectOption, TextInput,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::{capture_field, toggle_map_source, SettingsView};

impl SettingsView {
    pub(crate) fn mask_capture_key(&mut self, cx: &mut Context<Self>) {
        self.capture.key_revealed = false;
        cx.notify();
    }

    fn toggle_capture_key(
        &mut self,
        key: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture.key_revealed = !self.capture.key_revealed;
        if self.capture.key_revealed
            && !self.capture.selected.is_empty()
            && key.read(cx).value().is_empty()
        {
            let id = self.capture.selected.clone();
            let path = self.capture.workspace.clone();
            let (host, key) = (self.runtime.host.clone(), key.clone());
            cx.spawn_in(window, async move |view, cx| {
                let (workspace, preset_id) = (path.clone(), id.clone());
                let result = cx
                    .background_spawn(async move {
                        crate::output::capture::saved_stream_key(&host, &workspace, &preset_id)
                    })
                    .await;
                let _ = view.update_in(cx, |view, window, cx| {
                    if !view.capture.key_revealed
                        || view.capture.selected != id
                        || view.runtime.content.read(cx).workspace_path != path
                        || view.capture.key.as_ref() != Some(&key)
                        || !key.read(cx).value().is_empty()
                    {
                        return;
                    }
                    match result {
                        Ok(Some(saved)) => {
                            key.update(cx, |key, cx| key.set_value(saved, window, cx));
                        }
                        Ok(None) => {}
                        Err(error) => view.capture.error = Some(error),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn capture_key_field(
        &mut self,
        height: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = *cx.global::<Translator>();
        let key = self
            .capture
            .key
            .get_or_insert_with(|| password_state("", window, cx))
            .clone();
        let visible = self.capture.key_revealed;
        key.update(cx, |state, cx| state.set_masked(!visible, window, cx));
        let reveal = key.clone();
        capture_field(
            t.t("capture.streamKey"),
            div()
                .flex()
                .items_center()
                .gap(cx.theme().metrics.space_xs)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(TextInput::new("capture-stream-key", &key).compact()),
                )
                .child(
                    IconButton::new(
                        "capture-stream-key-reveal",
                        if visible { "eye-off" } else { "eye" },
                        t.t(if visible {
                            "capture.hideStreamKey"
                        } else {
                            "capture.showStreamKey"
                        }),
                    )
                    .selected(visible)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.toggle_capture_key(&reveal, window, cx);
                    })),
                ),
            height,
        )
        .into_any_element()
    }

    pub(super) fn capture_directory_field(
        &self,
        draft: &Value,
        disabled: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let t = *cx.global::<Translator>();
        let workspace = self.capture.workspace.clone();
        let id = draft["id"].clone();
        let folder = draft["outputDirectory"]
            .as_str()
            .filter(|folder| !folder.is_empty());
        let owner = cx.weak_entity();
        let select = Select::new(
            "capture-choose-directory",
            [
                ("documents", "capture.documents"),
                ("desktop", "capture.desktop"),
                ("videos", "capture.videos"),
                ("other", "capture.otherLocation"),
            ]
            .into_iter()
            .map(|(value, label)| SelectOption::new(value, t.t(label)))
            .collect(),
            None,
        )
        .compact()
        .disabled(disabled)
        .value_label(Some(
            folder.map_or_else(|| t.t("capture.choose"), str::to_owned),
        ))
        .on_change(move |value, _, cx| {
            let (workspace, id) = (workspace.clone(), id.clone());
            let _ = owner.update(cx, |view, cx| {
                let args = if value == "other" {
                    Vec::new()
                } else {
                    vec![json!(value)]
                };
                view.host_call(
                    "selectCaptureDirectory",
                    args,
                    cx,
                    move |view, result, cx| {
                        if view.runtime.content.read(cx).workspace_path != workspace
                            || view
                                .capture
                                .draft
                                .as_ref()
                                .is_none_or(|draft| draft["id"] != id)
                        {
                            return;
                        }
                        match result {
                            Ok(path) if path.is_string() => {
                                view.capture_edit(|d| d["outputDirectory"] = path, cx)
                            }
                            Ok(_) => {}
                            Err(error) => {
                                view.capture.error = Some(error);
                                cx.notify();
                            }
                        }
                    },
                );
            });
        });
        capture_field(
            t.t("capture.directory"),
            select,
            cx.theme().metrics.control_height,
        )
    }

    pub(super) fn capture_routing_field(
        &self,
        draft: &Value,
        height: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let t = *cx.global::<Translator>();
        let open = self.capture.routing_open;
        let owner = cx.weak_entity();
        let popover = Popover::new(
            "capture-routing",
            ActionButton::new("capture-routing", t.t("capture.routing"))
                .compact()
                .variant(ButtonVariant::Secondary)
                .menu_trigger()
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.capture.routing_open = !open;
                    cx.notify();
                })),
        )
        .on_dismiss(move |_, _, cx| {
            let _ = owner.update(cx, |view, cx| {
                view.capture.routing_open = false;
                cx.notify();
            });
        });
        capture_field(
            t.t("capture.audio"),
            if open {
                popover.content(self.capture_routing_matrix(draft, cx))
            } else {
                popover
            },
            height,
        )
    }

    fn capture_routing_matrix(&self, draft: &Value, cx: &Context<Self>) -> impl IntoElement {
        let t = cx.global::<Translator>();
        let auto = !draft["audioMap"].is_array();
        let map = if auto {
            json!([[1], [2]])
        } else {
            draft["audioMap"].clone()
        };
        let channels = map.as_array().map(Vec::as_slice).unwrap_or_default();
        let reset = cx.weak_entity();
        let edit = reset.clone();
        crate::settings::routing_matrix::RoutingMatrix {
            id: "capture-routing-matrix",
            cell_id: "capture-map",
            auto,
            controls: Vec::new(),
            source_controls: Vec::new(),
            destination_controls: Vec::new(),
            destination_label: t.t("capture.audioMap.recordingChannel"),
            destinations: (0..channels.len())
                .map(|index| match index {
                    0 => "L".to_owned(),
                    1 => "R".to_owned(),
                    _ => (index + 1).to_string(),
                })
                .collect(),
            sources: (1..=2)
                .map(|source| format!("{} {source}", t.t("capture.audioMap.screenChannel")))
                .collect(),
            selected: (1..=2)
                .map(|source| {
                    channels
                        .iter()
                        .map(|sources| {
                            sources
                                .as_array()
                                .is_some_and(|sources| sources.contains(&json!(source)))
                        })
                        .collect()
                })
                .collect(),
        }
        .render(
            move |cx| {
                let _ = reset.update(cx, |view, cx| {
                    view.capture_edit(
                        |draft| {
                            if let Some(object) = draft.as_object_mut() {
                                object.remove("audioMap");
                            }
                        },
                        cx,
                    );
                });
            },
            move |source, destination, cx| {
                let _ = edit.update(cx, |view, cx| {
                    view.capture_edit(
                        |draft| {
                            if !draft["audioMap"].is_array() {
                                draft["audioMap"] = json!([[1], [2]]);
                            }
                            draft["audioMap"] = toggle_map_source(
                                &draft["audioMap"],
                                destination,
                                (source + 1) as u64,
                            );
                        },
                        cx,
                    );
                });
            },
            cx,
        )
    }
}
