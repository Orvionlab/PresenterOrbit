//! The media inspector in a window of its own, with the window buttons of the platform.

use super::*;
use crate::view::titlebar;
use gpui::{px, size, AnyWindowHandle, Bounds, WindowBounds, WindowOptions};
use orbit_ui::controls::{ContextMenu, MenuItem};
use std::{cell::Cell, rc::Rc};

#[derive(Default)]
pub(super) enum InspectorWindowState {
    #[default]
    Closed,
    Opening,
    Open(AnyWindowHandle),
}

struct InspectorWindow {
    bin: Entity<MediaBin>,
    title: String,
    focus: gpui::FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl MediaBin {
    /// Opens the window, or brings it to the front when it already exists.
    pub(super) fn show_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector_open = true;
        cx.notify();
        match self.inspector_window {
            InspectorWindowState::Opening => return,
            InspectorWindowState::Open(window) => {
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, _| window.activate_window());
                });
                return;
            }
            InspectorWindowState::Closed => {}
        }
        self.inspector_window = InspectorWindowState::Opening;
        let bin = cx.entity();
        cx.spawn(async move |this, cx| {
            let opening = cx.update(|cx| {
                let display = cx.active_window().and_then(|window| {
                    window
                        .update(cx, |_, window, cx| window.display(cx))
                        .ok()
                        .flatten()
                });
                let options = inspector_window_options(display.as_deref(), cx);
                cx.open_window(options, move |window, cx| {
                    let view = cx.new(|cx| InspectorWindow::new(bin, window, cx));
                    cx.new(|cx| orbit_ui::controls::Root::new(view, window, cx))
                })
            });
            if let Err(error) = opening.await {
                let _ = this.update(cx, |this, cx| {
                    this.close_inspector(cx);
                    this.runtime.status.update(cx, |status, cx| {
                        status.message = error.to_string();
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    fn close_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector_window = InspectorWindowState::Closed;
        self.clear_macro_inspector();
        self.inspector_open = false;
        self.stop_video_inspection(cx);
        self.marker_menu = None;
        self.inspector_picker = None;
        self.marker_editor = None;
        self.effect_menu = None;
        self.effect_preset_dialog = None;
        self.routing_open = false;
        self.inspector_transition = None;
        self.preview_trim_drag = None;
        self.preview_marker_drag = None;
        self.crop_drag = None;
        self.effect_preview_key = Value::Null;
        self.audition(false, cx);
        cx.notify();
    }

    /// The selected items of the bin, when the inspector shows one of them.
    fn inspector_choices(&self, item: &Value) -> Vec<Value> {
        if !self.inspects_library() || self.inspector_video_input {
            return Vec::new();
        }
        let choices: Vec<_> = self
            .selected_items_in(item["type"] == "audio")
            .filter(|choice| choice["type"] != "background")
            .cloned()
            .collect();
        if choices.len() > 1 && choices.iter().any(|choice| choice["id"] == item["id"]) {
            choices
        } else {
            Vec::new()
        }
    }

    /// The title as a menu that switches between the selected items, or nothing when there is only one.
    pub(super) fn inspector_title_picker(
        &self,
        item: &Value,
        title: &str,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let choices = self.inspector_choices(item);
        if choices.is_empty() {
            return None;
        }
        let theme = *cx.theme();
        let menu = self.inspector_picker.clone().map(|(bounds, focus)| {
            let entries = choices
                .iter()
                .map(|choice| {
                    let owner = cx.weak_entity();
                    let id = text(choice, "id").to_owned();
                    let name = inspector::inspector_title(choice);
                    MenuItem::new(name.clone())
                        .checked(choice["id"] == item["id"])
                        .content(
                            div()
                                .flex()
                                .items_center()
                                .gap(theme.metrics.space_sm)
                                .py(theme.metrics.space_2xs)
                                .child(
                                    div()
                                        .flex_none()
                                        .w(theme.metrics.control_height * 16. / 9.)
                                        .child(self.item_picture(choice, cx)),
                                )
                                .child(div().flex_1().min_w_0().truncate().child(name)),
                        )
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |this, cx| this.select_asset(&id, cx));
                        })
                        .into()
                })
                .collect();
            let owner = cx.weak_entity();
            ContextMenu::new(
                "media-inspector-picker-menu",
                bounds.bottom_left(),
                entries,
                move |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.inspector_picker = None;
                        cx.notify();
                    });
                    if let Some(focus) = &focus {
                        focus.focus(window, cx);
                    }
                },
            )
            .attached_to(bounds)
            .width(theme.metrics.control_height * 10.)
        });
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let placed = bounds.clone();
        Some(
            div()
                .relative()
                .min_w_0()
                .child(
                    gpui::canvas(move |area, _, _| placed.set(area), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
                .child(
                    ActionButton::new("media-inspector-picker", title.to_owned())
                        .compact()
                        .variant(ButtonVariant::Ghost)
                        .picker_trigger()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            // Selected items that were never scrolled into view have no thumbnail yet.
                            for choice in &choices {
                                this.request_details(choice, cx);
                            }
                            this.inspector_picker = Some((bounds.get(), window.focused(cx)));
                            cx.notify();
                        })),
                )
                .children(menu),
        )
    }

    /// Fields save when they lose focus, which a closing window never tells them.
    fn save_focused_field(&self, window: &Window, cx: &mut Context<Self>) {
        for (input, _) in self.inputs.values() {
            if input.read(cx).focus_handle(cx).is_focused(window) {
                input.update(cx, |_, cx| cx.emit(orbit_ui::controls::InputEvent::Blur));
            }
        }
    }
}

fn inspector_window_options(
    display: Option<&dyn gpui::PlatformDisplay>,
    cx: &gpui::App,
) -> WindowOptions {
    let metrics = cx.theme().metrics;
    let header = metrics.control_height;
    let mut bounds = size(header * 40., header + metrics.row_height * 23.);
    if let Some(display) = display {
        let available = display.bounds().size;
        bounds.width = bounds.width.min(available.width * 0.94);
        bounds.height = bounds.height.min(available.height * 0.8);
    }
    let display_id = display.map(|display| display.id());
    WindowOptions {
        display_id,
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            display_id, bounds, cx,
        ))),
        window_min_size: Some(size(inspector::settings_width(&metrics), header * 12.)),
        titlebar: Some(gpui::TitlebarOptions {
            title: None,
            appears_transparent: cfg!(any(target_os = "windows", target_os = "macos")),
            traffic_light_position: cfg!(target_os = "macos")
                .then(|| gpui::point(px(10.), (header - px(titlebar::TRAFFIC_LIGHT_SIZE)) / 2.)),
        }),
        app_owns_titlebar_drag: cfg!(target_os = "macos"),
        window_decorations: Some(gpui::WindowDecorations::Client),
        ..Default::default()
    }
}

impl InspectorWindow {
    fn new(bin: Entity<MediaBin>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = window.window_handle();
        bin.update(cx, |bin, _| {
            bin.inspector_window = InspectorWindowState::Open(handle);
        });
        let closing = bin.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = closing.update(cx, |bin, cx| bin.save_focused_field(window, cx));
            true
        });
        let released = cx.on_release(|this, cx| {
            this.bin.update(cx, |bin, cx| bin.close_inspector(cx));
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let [theme, appearance] = orbit_ui::follow_theme(window, cx);
        Self {
            bin,
            title: String::new(),
            focus,
            _subscriptions: [released, theme, appearance],
        }
    }
}

impl Render for InspectorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let content = self.bin.update(cx, |bin, cx| bin.inspector(window, cx));
        let content = match content {
            Some((title, content)) => {
                if self.title != title {
                    window.set_window_title(&title);
                    self.title = title;
                }
                Some(content)
            }
            None => {
                let bin = self.bin.clone();
                window.defer(cx, move |window, cx| {
                    if !bin.read(cx).inspector_open {
                        window.remove_window();
                    }
                });
                None
            }
        };
        div()
            .id("media-inspector-window")
            .relative()
            .track_focus(&self.focus)
            .size_full()
            .bg(theme.colors.surface_bg)
            .text_color(theme.colors.text)
            .text_size(theme.metrics.font_sm)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.bin
                        .update(cx, |bin, cx| bin.save_focused_field(window, cx));
                    window.defer(cx, |window, _| window.remove_window());
                }
            }))
            .children(content)
            .children(titlebar::resize_handles(window, &theme))
    }
}
