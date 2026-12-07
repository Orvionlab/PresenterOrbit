use std::{cell::Cell, rc::Rc};

use gpui::{div, prelude::*, AnyElement, Context, Entity, Focusable, WeakEntity, Window};
use orbit_ui::controls::{
    input_state, ActionButton, ButtonVariant, ContextMenu, Dialog, InputState, MenuEntry, MenuItem,
    NumberInput, Select, SelectOption, TextInput,
};
use serde_json::{json, Value};

use super::{
    audio_bitrate, capture_field, has_video_bitrate, ActiveTheme, CaptureCodec, CapturePreset,
    Field, SettingsView, Translator,
};

const FRAME_RATES: &[((u64, bool), &str)] = &[
    ((24, false), "24"),
    ((25, false), "25"),
    ((30, true), "29.97"),
    ((30, false), "30"),
    ((50, false), "50"),
    ((60, true), "59.94"),
    ((60, false), "60"),
];
const VIDEO_RATES: &[u64] = &[
    1000, 1500, 2000, 4000, 6000, 8000, 10000, 12000, 14000, 16000, 18000, 20000, 25000, 30000,
    35000, 40000,
];
const AUDIO_RATES: &[u64] = &[24, 48, 64, 96, 128, 192, 256, 320];

#[derive(Clone)]
pub(super) enum CaptureDialog {
    Encoding(EncodingEdit),
    Name {
        input: Entity<InputState>,
        rename: bool,
    },
    Delete {
        id: String,
        title: String,
    },
}

#[derive(Clone)]
pub(super) struct EncodingEdit {
    width: Entity<InputState>,
    height: Entity<InputState>,
    fps: (u64, bool),
    video: u64,
    audio: u64,
    error: Option<String>,
}

impl SettingsView {
    pub(super) fn capture_preset_picker(
        &self,
        list: &[Value],
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let t = *cx.global::<Translator>();
        let bounds = Rc::new(Cell::new(gpui::Bounds::default()));
        let placed = bounds.clone();
        let label = list
            .iter()
            .find(|entry| entry["id"] == self.capture.selected)
            .and_then(|entry| entry["title"].as_str())
            .map_or_else(|| t.t("capture.noPreset"), str::to_owned);
        capture_field(
            t.t("capture.preset"),
            div()
                .relative()
                .child(
                    gpui::canvas(move |bounds, _, _| placed.set(bounds), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
                .child(
                    ActionButton::new("capture-preset", label)
                        .compact()
                        .menu_trigger()
                        .variant(ButtonVariant::Secondary)
                        .disabled(self.capture.busy || self.capture.draft.is_none())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.capture.preset_menu =
                                view.capture.preset_menu.is_none().then(|| bounds.get());
                            cx.notify();
                        })),
                ),
            cx.theme().metrics.control_height,
        )
    }

    pub(super) fn capture_preset_menu(
        &self,
        list: &[Value],
        cx: &Context<Self>,
    ) -> Option<ContextMenu> {
        let bounds = self.capture.preset_menu?;
        let t = *cx.global::<Translator>();
        let owner = cx.weak_entity();
        let choose = |id: String, title: String| {
            let owner = owner.clone();
            MenuItem::new(title)
                .checked(id == self.capture.selected)
                .on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        if id != view.capture.selected {
                            if id.is_empty() {
                                view.capture_new(cx);
                            } else {
                                view.capture_select(&id, cx);
                            }
                        }
                    });
                })
                .into()
        };
        let mut entries = vec![choose(String::new(), t.t("capture.noPreset"))];
        entries.extend(list.iter().filter_map(|entry| {
            Some(choose(
                entry["id"].as_str()?.to_owned(),
                entry["title"].as_str()?.to_owned(),
            ))
        }));
        entries.push(MenuEntry::Separator);
        let valid = self.capture.draft.as_ref().is_some_and(|draft| {
            serde_json::from_value::<CapturePreset>(draft.clone())
                .is_ok_and(|preset| preset.validate().is_ok())
        });
        let saved = list
            .iter()
            .find(|entry| entry["id"] == self.capture.selected);
        if saved.is_some() {
            let save = owner.clone();
            entries.push(
                MenuItem::new(t.t("common.save"))
                    .disabled(!valid)
                    .on_click(move |_, _, cx| {
                        let _ = save.update(cx, |view, cx| {
                            if let Some(draft) = view.capture.draft.clone() {
                                view.capture_save(draft, false, cx);
                            }
                        });
                    })
                    .into(),
            );
        }
        let save_as = owner.clone();
        entries.push(
            MenuItem::new(t.t("capture.saveAs"))
                .disabled(!valid)
                .on_click(move |_, window, cx| {
                    let _ = save_as
                        .update(cx, |view, cx| view.open_capture_name("", false, window, cx));
                })
                .into(),
        );
        if let Some(entry) = saved {
            let rename = owner.clone();
            let title = entry["title"].as_str().unwrap_or("").to_owned();
            entries.push(
                MenuItem::new(t.t("capture.rename"))
                    .on_click(move |_, window, cx| {
                        let _ = rename.update(cx, |view, cx| {
                            view.open_capture_name(&title, true, window, cx)
                        });
                    })
                    .into(),
            );
            let delete = owner.clone();
            let id = self.capture.selected.clone();
            let title = entry["title"].as_str().unwrap_or("").to_owned();
            let status = self.runtime.capture.read(cx);
            entries.push(
                MenuItem::new(t.t("common.delete"))
                    .disabled(
                        (status.active() || status.finalizing()) && status.status["presetId"] == id,
                    )
                    .on_click(move |_, _, cx| {
                        let _ = delete.update(cx, |view, cx| {
                            view.capture.dialog = Some(CaptureDialog::Delete {
                                id: id.clone(),
                                title: title.clone(),
                            });
                            cx.notify();
                        });
                    })
                    .into(),
            );
        }
        Some(
            ContextMenu::new(
                "capture-preset-menu",
                bounds.bottom_left(),
                entries,
                move |_, _, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        view.capture.preset_menu = None;
                        cx.notify();
                    });
                },
            )
            .attached_to(bounds)
            .width(bounds.size.width),
        )
    }

    fn open_capture_name(
        &mut self,
        title: &str,
        rename: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = input_state(title.to_owned(), window, cx);
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        self.capture.dialog = Some(CaptureDialog::Name { input, rename });
        cx.notify();
    }

    pub(super) fn open_capture_encoding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.capture.draft else {
            return;
        };
        let dimension = |key| {
            draft[key]
                .as_u64()
                .map(|value| value.to_string())
                .unwrap_or_default()
        };
        self.capture.dialog = Some(CaptureDialog::Encoding(EncodingEdit {
            width: input_state(dimension("width"), window, cx),
            height: input_state(dimension("height"), window, cx),
            fps: (
                draft["fps"].as_u64().unwrap_or_default(),
                draft["ntsc"] == true,
            ),
            video: draft["bitrateKbps"].as_u64().unwrap_or_default(),
            audio: audio_bitrate(draft),
            error: None,
        }));
        cx.notify();
    }

    fn apply_capture_encoding(&mut self, cx: &mut Context<Self>) {
        let Some(CaptureDialog::Encoding(edit)) = self.capture.dialog.as_mut() else {
            return;
        };
        let width = edit
            .width
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()
            .unwrap_or_default();
        let height = edit
            .height
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()
            .unwrap_or_default();
        let codec =
            self.capture.draft.as_ref().and_then(|draft| {
                serde_json::from_value::<CaptureCodec>(draft["codec"].clone()).ok()
            });
        if let Err(error) = codec.unwrap_or_default().validate_dimensions(width, height) {
            edit.error = Some(error);
            cx.notify();
            return;
        }
        let (fps, ntsc, video, audio) = (edit.fps.0, edit.fps.1, edit.video, edit.audio);
        self.capture.dialog = None;
        self.capture_edit(
            |draft| {
                draft["width"] = json!(width);
                draft["height"] = json!(height);
                draft["fps"] = json!(fps);
                draft["ntsc"] = json!(ntsc);
                draft["bitrateKbps"] = json!(video);
                draft["audioBitrateKbps"] = json!(audio);
            },
            cx,
        );
    }

    pub(super) fn capture_dialog(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let modal = self.capture.dialog.clone()?;
        let t = *cx.global::<Translator>();
        let height = cx.theme().metrics.control_height;
        let owner = cx.weak_entity();
        let close = move |_, _: &mut Window, cx: &mut gpui::App| {
            let _ = owner.update(cx, |view, cx| {
                view.capture.dialog = None;
                cx.notify();
            });
        };
        let title = match &modal {
            CaptureDialog::Encoding(_) => "capture.customEncoding",
            CaptureDialog::Name { rename: true, .. } => "common.rename",
            CaptureDialog::Name { .. } => "capture.saveAs",
            CaptureDialog::Delete { .. } => "common.delete",
        };
        let dialog = Dialog::new(
            "capture-dialog",
            t.t(title),
            t.t("common.close"),
            close.clone(),
        )
        .width(height * 12.)
        .compact_header()
        .close_on_enter(false)
        .footer(
            ActionButton::new("capture-dialog-cancel", t.t("common.cancel"))
                .variant(ButtonVariant::Secondary)
                .on_click(move |_, window, cx| close((), window, cx)),
        );
        Some(
            match modal {
                CaptureDialog::Encoding(edit) => self.capture_encoding_dialog(dialog, &edit, cx),
                CaptureDialog::Name { input, rename } => {
                    let empty = input.read(cx).value().trim().is_empty();
                    dialog
                        .initial_focus(input.read(cx).focus_handle(cx))
                        .child(Field::new(
                            t.t("capture.name"),
                            TextInput::new("capture-preset-name", &input),
                        ))
                        .footer(
                            ActionButton::new(
                                "capture-name-apply",
                                t.t(if rename {
                                    "common.rename"
                                } else {
                                    "common.save"
                                }),
                            )
                            .disabled(empty)
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    let title = input.read(cx).value().trim().to_owned();
                                    if title.is_empty() {
                                        return;
                                    }
                                    view.capture.dialog = None;
                                    if rename {
                                        let id = view.capture.selected.clone();
                                        view.capture_write(
                                            "renameCapturePreset",
                                            json!({"id": id, "title": title}),
                                            cx,
                                            move |view, cx| {
                                                view.capture_edit(
                                                    |draft| draft["title"] = json!(title),
                                                    cx,
                                                )
                                            },
                                        );
                                    } else if let Some(mut draft) = view.capture.draft.clone() {
                                        draft["id"] =
                                            json!(format!("recording-{}", uuid::Uuid::new_v4()));
                                        draft["title"] = json!(title);
                                        view.capture_save(draft, false, cx);
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                }
                CaptureDialog::Delete { id, title } => dialog
                    .child(t.format("capture.confirmDelete", &[("name", &title)]))
                    .footer(
                        ActionButton::new("capture-delete-confirm", t.t("common.delete"))
                            .variant(ButtonVariant::Danger)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.capture.dialog = None;
                                view.capture_write(
                                    "deleteCapturePreset",
                                    json!(id),
                                    cx,
                                    |view, cx| view.capture_new(cx),
                                );
                                cx.notify();
                            })),
                    ),
            }
            .into_any_element(),
        )
    }

    fn capture_encoding_dialog(
        &self,
        mut dialog: Dialog,
        edit: &EncodingEdit,
        cx: &Context<Self>,
    ) -> Dialog {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let height = theme.metrics.control_height;
        let label_width = height * 4.5;
        let dimensions = |key, label: &'static str, input: &Entity<InputState>, max| {
            let label = t.t(label);
            div().flex_1().min_w_0().child(Field::new(
                label.clone(),
                NumberInput::new(key, input)
                    .label(label)
                    .suffix("px")
                    .range(16., max)
                    .stepper(),
            ))
        };
        let rate_label = |rate: (u64, bool)| {
            FRAME_RATES
                .iter()
                .find(|(value, _)| *value == rate)
                .map_or_else(
                    || format!("{} fps", rate.0),
                    |(_, label)| format!("{label} fps"),
                )
        };
        let frame_options = FRAME_RATES
            .iter()
            .map(|(rate, _)| SelectOption::new(*rate, rate_label(*rate)))
            .collect();
        let fps_owner = cx.weak_entity();
        dialog = dialog
            .initial_focus(edit.width.read(cx).focus_handle(cx))
            .child(
                Field::new(
                    t.t("capture.resolution"),
                    div()
                        .flex()
                        .gap(theme.metrics.control_gap)
                        .child(dimensions(
                            "capture-width",
                            "capture.width",
                            &edit.width,
                            3840.,
                        ))
                        .child(dimensions(
                            "capture-height",
                            "capture.height",
                            &edit.height,
                            2160.,
                        )),
                )
                .inline()
                .label_width(label_width),
            )
            .child(
                Field::new(
                    t.t("capture.fps"),
                    Select::new("capture-frame-rate", frame_options, edit.fps)
                        .compact()
                        .value_label(Some(rate_label(edit.fps)))
                        .on_change(move |fps, _, cx| {
                            update_encoding(&fps_owner, cx, |edit| edit.fps = fps);
                        }),
                )
                .inline()
                .label_width(label_width),
            );
        if self.capture.draft.as_ref().is_some_and(has_video_bitrate) {
            dialog = dialog.child(
                Field::new(
                    t.t("capture.videoBitrate"),
                    bitrate_select(
                        "capture-video-bitrate",
                        VIDEO_RATES,
                        edit.video,
                        |rate| format!("{} Mbps", rate as f64 / 1000.),
                        cx.weak_entity(),
                        |edit, rate| edit.video = rate,
                    ),
                )
                .inline()
                .label_width(label_width),
            );
        }
        dialog
            .child(
                Field::new(
                    t.t("capture.audioBitrate"),
                    bitrate_select(
                        "capture-audio-bitrate",
                        AUDIO_RATES,
                        edit.audio,
                        |rate| format!("{rate} kbps"),
                        cx.weak_entity(),
                        |edit, rate| edit.audio = rate,
                    ),
                )
                .inline()
                .label_width(label_width),
            )
            .children(
                edit.error
                    .clone()
                    .map(|error| div().text_color(theme.colors.warning).child(error)),
            )
            .footer(
                ActionButton::new("capture-encoding-apply", t.t("common.ok"))
                    .on_click(cx.listener(|view, _, _, cx| view.apply_capture_encoding(cx))),
            )
    }
}

fn update_encoding(
    owner: &WeakEntity<SettingsView>,
    cx: &mut gpui::App,
    change: impl FnOnce(&mut EncodingEdit),
) {
    let _ = owner.update(cx, |view, cx| {
        if let Some(CaptureDialog::Encoding(edit)) = &mut view.capture.dialog {
            change(edit);
            cx.notify();
        }
    });
}

fn bitrate_select(
    id: &'static str,
    rates: &[u64],
    current: u64,
    label: impl Fn(u64) -> String,
    owner: WeakEntity<SettingsView>,
    change: impl Fn(&mut EncodingEdit, u64) + 'static,
) -> Select<u64> {
    Select::new(
        id,
        rates
            .iter()
            .map(|&rate| SelectOption::new(rate, label(rate)))
            .collect(),
        current,
    )
    .compact()
    .value_label(Some(label(current)))
    .on_change(move |rate, _, cx| update_encoding(&owner, cx, |edit| change(edit, rate)))
}
