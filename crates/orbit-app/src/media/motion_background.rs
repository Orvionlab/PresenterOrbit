use super::MediaBin;
use gpui::{div, prelude::*, AnyElement, Context, Entity, Focusable, Window};
use orbit_host::motion_background::{Design, LIBRARY_ID, PREVIEW_SIZE};
use orbit_host::motion_designer::{Labels, Session};
use orbit_ui::controls::{
    hex_to_rgb, input_state, range_state, rgb_to_hex, ActionButton, ColorPicker, ContextMenu,
    Dialog, Field, IconButton, InputState, MenuItem, RangeInput, SliderState, TextInput,
};
use orbit_ui::{ActiveTheme, FrameSize, FrameView, Translator};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(super) const SAVE: &str = "saveMotionBackground";

pub(super) struct MotionEditor {
    id: Option<String>,
    title: Entity<InputState>,
    design: Design,
    speed: Entity<SliderState>,
    intensity: Entity<SliderState>,
    preview: Entity<FrameView>,
    started: Instant,
    preview_pending: bool,
    pub(super) error: String,
}

impl MotionEditor {
    fn design(&self, cx: &gpui::App) -> Design {
        Design {
            speed: self.speed.read(cx).value().end(),
            intensity: self.intensity.read(cx).value().end(),
            ..self.design.clone()
        }
    }
}

impl MediaBin {
    pub(super) fn preset_designer_enabled(&self, cx: &gpui::App) -> bool {
        orbit_host::motion_designer::enabled(&self.runtime.output.read(cx).settings)
    }

    pub(super) fn can_edit_background(&self, item: &Value, cx: &gpui::App) -> bool {
        item["motionBackground"].is_object()
            && (item["motionBackground"]["engine"] != "peek-mbg"
                || self.preset_designer_enabled(cx))
    }

    pub(super) fn motion_menu_button(&self, cx: &Context<Self>) -> impl IntoElement {
        let bounds = std::rc::Rc::new(std::cell::Cell::new(None));
        let painted = bounds.clone();
        div()
            .relative()
            .child(
                gpui::canvas(
                    move |bounds, _, _| painted.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                IconButton::new(
                    "orbit-content-menu",
                    "plus",
                    cx.global::<Translator>().t("media.orbitContent.actions"),
                )
                .dropdown()
                .selected(self.motion_menu_anchor.is_some())
                .disabled(self.workspace.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu_position = None;
                    this.library_menu = None;
                    this.motion_menu_anchor = bounds.get();
                    cx.notify();
                })),
            )
    }

    pub(super) fn motion_menu(&self, cx: &Context<Self>) -> Option<ContextMenu> {
        let bounds = self
            .motion_menu_anchor
            .filter(|_| self.library == LIBRARY_ID)?;
        let t = *cx.global::<Translator>();
        let edit = self
            .rows
            .iter()
            .any(|item| item["id"] == self.selected && self.can_edit_background(item, cx));
        let mut entries = Vec::new();
        if self.preset_designer_enabled(cx) {
            entries.push(
                MenuItem::new(t.t("media.orbitContent.presets"))
                    .on_click(cx.processor(|this, (), _, cx| {
                        let title = cx
                            .global::<Translator>()
                            .t("media.orbitContent.presetTitle");
                        this.open_preset_editor(None, None, title, cx);
                    }))
                    .into(),
            );
        }
        entries.push(
            MenuItem::new(t.t("media.orbitContent.new"))
                .disabled(self.busy)
                .on_click(
                    cx.processor(|this, (), window, cx| this.open_motion_editor(false, window, cx)),
                )
                .into(),
        );
        entries.push(
            MenuItem::new(t.t("media.orbitContent.editSelected"))
                .disabled(self.busy || !edit)
                .on_click(
                    cx.processor(|this, (), window, cx| this.open_motion_editor(true, window, cx)),
                )
                .into(),
        );
        let weak = cx.weak_entity();
        Some(
            ContextMenu::new(
                "orbit-content-actions",
                bounds.bottom_left(),
                entries,
                move |(), _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.motion_menu_anchor = None;
                        cx.notify();
                    });
                },
            )
            .attached_to(bounds)
            .width(cx.theme().metrics.space_lg * 16.),
        )
    }

    pub(super) fn open_motion_editor(
        &mut self,
        edit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu_position = None;
        if self.busy || self.workspace.is_empty() {
            cx.notify();
            return;
        }
        let (id, title, design) = if edit {
            let Some(item) = self.rows.iter().find(|item| item["id"] == self.selected) else {
                return;
            };
            if item["motionBackground"]["engine"] == "peek-mbg" {
                let Some(code) = item["motionBackground"]["code"].as_str() else {
                    self.runtime.status.update(cx, |status, cx| {
                        status.message = cx.global::<Translator>().t("media.orbitContent.invalid");
                        cx.notify();
                    });
                    return;
                };
                self.open_preset_editor(
                    Some(self.selected.clone()),
                    Some(code.to_owned()),
                    super::text(item, "title").to_owned(),
                    cx,
                );
                return;
            }
            let Ok(design) = serde_json::from_value(item["motionBackground"].clone()) else {
                self.runtime.status.update(cx, |status, cx| {
                    status.message = cx.global::<Translator>().t("media.orbitContent.invalid");
                    cx.notify();
                });
                return;
            };
            (
                Some(self.selected.clone()),
                super::text(item, "title").to_owned(),
                design,
            )
        } else {
            (
                None,
                cx.global::<Translator>().t("media.orbitContent.wave"),
                Design::default(),
            )
        };
        let preview = cx.new(|cx| FrameView::new(|_, _| {}, cx));
        preview.update(cx, |preview, cx| {
            preview.set_source(Some(preview_size()), cx)
        });
        self.motion_editor = Some(MotionEditor {
            id,
            title: input_state(title, window, cx),
            speed: range_state(0.5, 2.0, 0.05, design.speed, cx),
            intensity: range_state(0.0, 1.0, 0.01, design.intensity, cx),
            design,
            preview,
            started: Instant::now(),
            preview_pending: false,
            error: String::new(),
        });
        self.audio = false;
        self.motion_preview_tick(cx);
        cx.notify();
    }

    fn open_preset_editor(
        &mut self,
        mut id: Option<String>,
        code: Option<String>,
        title: String,
        cx: &mut Context<Self>,
    ) {
        if !self.preset_designer_enabled(cx) || self.workspace.is_empty() {
            return;
        }
        let t = *cx.global::<Translator>();
        let runtime = self.runtime.clone();
        let workspace = self.workspace.clone();
        let host = runtime.host.clone();
        self.preset_editor = Some(cx.spawn(async move |this, cx| {
            let session = cx
                .background_spawn(async move {
                    let session = Session::start(
                        &title,
                        code.as_deref(),
                        &Labels {
                            name: &t.t("common.name"),
                            save: &t.t("media.orbitContent.savePreset"),
                            save_live: &t.t("media.orbitContent.saveLive"),
                            saving_live: &t.t("media.orbitContent.savingLive"),
                            preview_error: &t.t("media.orbitContent.livePreviewError"),
                            saved: &t.t("media.orbitContent.savedPreset"),
                            saving: &t.t("media.orbitContent.savingPreset"),
                            retry: &t.t("media.orbitContent.retryPreset"),
                            download: &t.t("media.orbitContent.downloadPreset"),
                            unreachable: &t.t("media.orbitContent.unreachable"),
                        },
                    )?;
                    host.invoke("openExternalUrl", vec![json!(session.url())])?;
                    Ok::<_, String>(session)
                })
                .await;
            let session = match session {
                Ok(session) => session,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        crate::cues::actions::error(&this.runtime, cx, error);
                    });
                    return;
                }
            };
            loop {
                let upload = match session.uploads.try_recv() {
                    Ok(upload) => upload,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        continue;
                    }
                };
                let host = runtime.host.clone();
                let path = workspace.clone();
                let asset = id.clone();
                let result = runtime
                    .lanes
                    .workspace(&workspace, move |_| {
                        upload.save(&host, &path, asset.as_deref())
                    })
                    .await;
                let Ok(Ok(response)) = result else {
                    continue;
                };
                id = response["motionBackgroundId"].as_str().map(str::to_owned);
                let Ok(()) = this.update(cx, |this, cx| {
                    if this.workspace != workspace {
                        return;
                    }
                    runtime.content.update(cx, |content, cx| {
                        let source = std::sync::Arc::make_mut(&mut content.workspace);
                        source["media"] = response["workspace"]["media"].clone();
                        source["mediaLibraries"] = response["workspace"]["mediaLibraries"].clone();
                        cx.notify();
                    });
                    this.refresh(cx);
                    cx.notify();
                }) else {
                    return;
                };
            }
        }));
        cx.notify();
    }

    pub(super) fn motion_preview_tick(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self
            .motion_editor
            .as_mut()
            .filter(|editor| !editor.preview_pending)
        else {
            return;
        };
        editor.preview_pending = true;
        let preview = editor.preview.clone();
        let design = editor.design(cx);
        let seconds = editor.started.elapsed().as_secs_f32();
        cx.spawn(async move |this, cx| {
            let image = cx
                .background_spawn(async move {
                    orbit_ui::bgra_image(preview_size(), design.preview(seconds)?)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(editor) = this
                    .motion_editor
                    .as_mut()
                    .filter(|editor| editor.preview == preview)
                else {
                    return;
                };
                editor.preview_pending = false;
                match image {
                    Ok(image) => preview.update(cx, |frame, cx| frame.set_image(image, cx)),
                    Err(error) => {
                        editor.error = error;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn save_motion_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.motion_editor.as_mut() else {
            return;
        };
        let title = editor.title.read(cx).value().trim().to_owned();
        if title.is_empty() || title.chars().count() > 100 {
            editor.error = cx.global::<Translator>().t("media.orbitContent.nameError");
            cx.notify();
            return;
        }
        editor.error.clear();
        let request = orbit_host::motion_background::SaveRequest {
            id: editor.id.clone(),
            title,
            design: editor.design(cx),
        };
        self.mutate_saved(SAVE, vec![json!(request)], cx);
    }

    pub(super) fn motion_dialog(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let editor = self.motion_editor.as_ref()?;
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let weak = cx.weak_entity();
        let color = |dark| {
            let weak = cx.weak_entity();
            let (id, label, value) = if dark {
                (
                    "orbit-content-dark",
                    "media.orbitContent.dark",
                    &editor.design.dark_color,
                )
            } else {
                (
                    "orbit-content-light",
                    "media.orbitContent.light",
                    &editor.design.light_color,
                )
            };
            ColorPicker::new(id, t.t(label), value.clone())
                .disabled(self.busy)
                .close_on_selection()
                .on_change(move |color, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if let Some(editor) = this.motion_editor.as_mut() {
                            let channel = if dark {
                                &mut editor.design.dark_color
                            } else {
                                &mut editor.design.light_color
                            };
                            *channel = rgb_to_hex(hex_to_rgb(&color), 255);
                            cx.notify();
                        }
                    });
                })
        };
        Some(
            Dialog::new(
                "orbit-content-editor",
                t.t("media.orbitContent.editor"),
                t.t("common.cancel"),
                move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if !this.busy {
                            this.motion_editor = None;
                            cx.notify();
                        }
                    });
                },
            )
            .width(theme.metrics.space_lg * 28.)
            .close_on_enter(false)
            .close_on_backdrop(false)
            .initial_focus(editor.title.read(cx).focus_handle(cx))
            .child(
                div()
                    .w_full()
                    .h(theme.metrics.space_lg * 13.)
                    .child(editor.preview.clone()),
            )
            .child(Field::new(
                t.t("common.name"),
                TextInput::new("orbit-content-title", &editor.title)
                    .label(t.t("common.name"))
                    .disabled(self.busy),
            ))
            .child(
                div()
                    .flex()
                    .gap(theme.metrics.control_gap)
                    .child(color(true))
                    .child(color(false)),
            )
            .child(Field::new(
                t.t("media.orbitContent.speed"),
                RangeInput::new(&editor.speed)
                    .label(t.t("media.orbitContent.speed"))
                    .disabled(self.busy),
            ))
            .child(Field::new(
                t.t("media.orbitContent.intensity"),
                RangeInput::new(&editor.intensity)
                    .label(t.t("media.orbitContent.intensity"))
                    .disabled(self.busy),
            ))
            .when(!editor.error.is_empty(), |dialog| {
                dialog.child(
                    div()
                        .text_color(theme.colors.warning)
                        .child(editor.error.clone()),
                )
            })
            .footer(
                ActionButton::new(
                    "orbit-content-save",
                    t.t(if self.busy {
                        "media.orbitContent.rendering"
                    } else {
                        "common.save"
                    }),
                )
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, _, cx| this.save_motion_editor(cx))),
            )
            .into_any_element(),
        )
    }
}

fn preview_size() -> FrameSize {
    FrameSize {
        width: PREVIEW_SIZE.0,
        height: PREVIEW_SIZE.1,
    }
}
