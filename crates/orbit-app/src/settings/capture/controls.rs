use gpui::{div, prelude::*, Context, Entity, Pixels, SharedString, Window};
use orbit_ui::controls::{
    password_state, ActionButton, ButtonVariant, CheckboxField, IconButton, InputState, Popover,
    Select, SelectOption, TextInput,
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
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let auto = !draft["audioMap"].is_array();
        let map = if auto {
            json!([[1], [2]])
        } else {
            draft["audioMap"].clone()
        };
        let channels = map.as_array().map(Vec::as_slice).unwrap_or_default();
        let cell = theme.metrics.control_height_compact;
        let label_width = theme.metrics.control_height * 4.5;
        let heading = |index| match index {
            0 => "L".to_owned(),
            1 => "R".to_owned(),
            _ => (index + 1).to_string(),
        };
        let row = || div().flex().items_center().gap(theme.metrics.space_xs);
        let mut matrix = div()
            .debug_selector(|| "capture-routing-matrix".into())
            .flex()
            .flex_col()
            .gap(theme.metrics.space_xs)
            .p(theme.metrics.panel_padding)
            .bg(theme.colors.popover_bg)
            .border_1()
            .border_color(theme.colors.border)
            .rounded(theme.metrics.radius_md)
            .shadow(theme.shadow_soft())
            .text_size(theme.metrics.font_sm)
            .child(
                row().child(
                    ActionButton::new("capture-routing-auto", t.t("capture.routingAuto"))
                        .compact()
                        .selected(auto)
                        .variant(ButtonVariant::Secondary)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.capture_edit(
                                |draft| {
                                    if let Some(object) = draft.as_object_mut() {
                                        object.remove("audioMap");
                                    }
                                },
                                cx,
                            );
                        })),
                ),
            )
            .child(
                row()
                    .child(
                        div()
                            .flex_none()
                            .w(label_width)
                            .child(t.t("capture.audioMap.recordingChannel")),
                    )
                    .children((0..channels.len()).map(|index| {
                        div()
                            .flex_none()
                            .w(cell)
                            .text_center()
                            .child(heading(index))
                    })),
            );
        for source in [1u64, 2] {
            let label = format!("{} {}", t.t("capture.audioMap.screenChannel"), source);
            let mut channel_row =
                row().child(div().flex_none().w(label_width).child(label.clone()));
            for (channel, sources) in channels.iter().enumerate() {
                let checked = sources
                    .as_array()
                    .is_some_and(|sources| sources.contains(&json!(source)));
                let weak = cx.weak_entity();
                let selector = format!("capture-map-{channel}-{source}");
                channel_row = channel_row.child(
                    div()
                        .flex()
                        .justify_center()
                        .w(cell)
                        .debug_selector({
                            let selector = selector.clone();
                            move || selector.clone()
                        })
                        .child(
                            CheckboxField::new(
                                SharedString::from(selector),
                                format!(
                                    "{label} → {} {}",
                                    t.t("capture.audioMap.recordingChannel"),
                                    heading(channel)
                                ),
                                checked,
                            )
                            .bare()
                            .on_change(move |_, _, cx| {
                                let _ = weak.update(cx, |view, cx| {
                                    view.capture_edit(
                                        |draft| {
                                            if !draft["audioMap"].is_array() {
                                                draft["audioMap"] = json!([[1], [2]]);
                                            }
                                            draft["audioMap"] = toggle_map_source(
                                                &draft["audioMap"],
                                                channel,
                                                source,
                                            );
                                        },
                                        cx,
                                    );
                                });
                            }),
                        ),
                );
            }
            matrix = matrix.child(channel_row);
        }
        matrix
    }
}
