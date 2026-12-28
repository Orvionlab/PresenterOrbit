use std::rc::Rc;

use gpui::{
    deferred, div, prelude::*, px, Anchor, App, Bounds, ElementId, MouseButton, Pixels, Role,
    ScrollHandle, SharedString, Window,
};
use gpui_base::actions::{SelectDown, SelectUp};
use gpui_base::{ElementExt, Popup};

use super::{child_id, focus_ring, Handler, Scrollbar};
use crate::{icon, ActiveTheme};

const MAX_MENU_HEIGHT: Pixels = px(320.);

type Thumbnail = Rc<dyn Fn(bool, &mut Window, &mut App) -> gpui::AnyElement>;

#[derive(Clone)]
pub struct SelectOption<T> {
    pub value: T,
    pub label: SharedString,
    pub disabled: bool,
    preview_icon: Option<SharedString>,
    thumbnail: Option<Thumbnail>,
    group_start: bool,
}

impl<T> SelectOption<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            label: label.into(),
            disabled: false,
            preview_icon: None,
            thumbnail: None,
            group_start: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// Start a group without adding a selectable row to the keyboard order.
    pub fn separator_before(mut self) -> Self {
        self.group_start = true;
        self
    }

    /// Build a wide sample only when visible. The flag distinguishes the trigger from a menu row.
    pub fn thumbnail(
        mut self,
        render: impl Fn(bool, &mut Window, &mut App) -> gpui::AnyElement + 'static,
    ) -> Self {
        self.thumbnail = Some(Rc::new(render));
        self
    }

    /// Show a graphical sample in the trigger and alongside the label in the list.
    pub fn preview_icon(mut self, name: impl Into<SharedString>) -> Self {
        self.preview_icon = Some(name.into());
        self
    }
}

/// The next enabled option in a direction, staying put at the ends, as a native select does.
pub fn next_enabled(disabled: &[bool], current: usize, forward: bool) -> usize {
    let mut index = current;
    loop {
        index = if forward {
            index + 1
        } else if index == 0 {
            return current;
        } else {
            index - 1
        };
        match disabled.get(index) {
            None => return current,
            Some(false) => return index,
            Some(true) => {}
        }
    }
}

#[derive(Default)]
struct SelectState {
    open: bool,
    highlighted: usize,
    keyboard_navigation: bool,
    scroll: ScrollHandle,
    /// Where the trigger is, so that pressing it while open toggles instead of closing and reopening.
    trigger: Bounds<Pixels>,
}

/// A dropdown choice. The owner keeps the value.
#[derive(IntoElement)]
pub struct Select<T: Clone + PartialEq + 'static> {
    id: ElementId,
    options: Vec<SelectOption<T>>,
    value: Option<T>,
    multiple: Option<Vec<T>>,
    label: Option<SharedString>,
    value_label: Option<SharedString>,
    disabled: bool,
    compact: bool,
    icon_options: bool,

    max_visible_rows: Option<u16>,
    on_change: Option<Handler<T>>,
}

impl<T: Clone + PartialEq + 'static> Select<T> {
    pub fn new(
        id: impl Into<ElementId>,
        options: Vec<SelectOption<T>>,
        value: impl Into<Option<T>>,
    ) -> Self {
        Self {
            id: id.into(),
            options,
            value: value.into(),
            multiple: None,
            label: None,
            value_label: None,
            disabled: false,
            compact: false,
            icon_options: false,

            max_visible_rows: None,
            on_change: None,
        }
    }

    /// Keep the list open and report each toggled value to the owner.
    pub fn multiple(mut self, checked: Vec<T>) -> Self {
        self.multiple = Some(checked);
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn value_label(mut self, label: Option<String>) -> Self {
        self.value_label = label.map(Into::into);
        self
    }

    /// The inspector and toolbar size.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Display graphical samples on their own while retaining their accessible names.
    pub fn icon_options(mut self) -> Self {
        self.icon_options = true;
        self
    }

    /// Limit the option list and show a scrollbar when it overflows.
    pub fn scrollbar(mut self, max_visible_rows: u16) -> Self {
        self.max_visible_rows = Some(max_visible_rows.max(1));
        self
    }

    pub fn on_change(mut self, handler: impl Fn(T, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl<T: Clone + PartialEq + 'static> RenderOnce for Select<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let state = window.use_keyed_state(child_id(&self.id, "state"), cx, |_, _| {
            SelectState::default()
        });
        let trigger_focus = window
            .use_keyed_state(child_id(&self.id, "focus"), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let selected = self
            .options
            .iter()
            .position(|option| Some(&option.value) == self.value.as_ref());
        let current = self
            .value_label
            .or_else(|| selected.map(|index| self.options[index].label.clone()));
        let current_icon = selected.and_then(|index| self.options[index].preview_icon.clone());
        let open = state.read(cx).open;
        let show_scrollbar = self.max_visible_rows.is_some();
        let highlighted = state
            .read(cx)
            .keyboard_navigation
            .then_some(state.read(cx).highlighted);
        let disabled_flags: Rc<Vec<bool>> =
            Rc::new(self.options.iter().map(|option| option.disabled).collect());
        let values: Rc<Vec<T>> = Rc::new(
            self.options
                .iter()
                .map(|option| option.value.clone())
                .collect(),
        );

        let thumbnail = selected.and_then(|index| self.options[index].thumbnail.as_ref());
        let sample_width = theme.metrics.space_lg * 5.;
        let sample = || {
            div()
                .flex_none()
                .w(sample_width)
                .h(sample_width * (9. / 16.))
                .overflow_hidden()
                .rounded(theme.metrics.radius_xs)
                .bg(theme.colors.preview_matte_bg)
        };
        let height = if thumbnail.is_some() {
            sample_width * (9. / 16.) + theme.metrics.space_sm
        } else if self.compact {
            theme.metrics.control_height_compact
        } else {
            theme.metrics.control_height
        };
        let (press_state, place_state, press_focus) =
            (state.clone(), state.clone(), trigger_focus.clone());
        let disabled = self.disabled;
        let selector = format!("select-{}-trigger", self.id);
        let trigger = div()
            .id(child_id(&self.id, "trigger"))
            .debug_selector(move || selector.clone())
            .on_prepaint(move |bounds, _, cx| {
                if place_state.read(cx).trigger != bounds {
                    place_state.update(cx, |state, _| state.trigger = bounds);
                }
            })
            .when(!disabled, |this| {
                this.on_click(move |_, window, cx| {
                    press_focus.focus(window, cx);
                    press_state.update(cx, |state, cx| {
                        state.open = !state.open;
                        state.keyboard_navigation = false;
                        state.highlighted = selected.unwrap_or_default();
                        if state.open && show_scrollbar {
                            state.scroll.scroll_to_item(state.highlighted);
                        }
                        cx.notify();
                    });
                })
            })
            .flex()
            .items_center()
            .justify_between()
            .gap(if thumbnail.is_some() {
                theme.metrics.space_sm
            } else {
                theme.metrics.space_xs
            })
            .w_full()
            .min_w_0()
            .h(height)
            .px(if self.compact {
                theme.metrics.space_snug
            } else {
                theme.metrics.field_padding_x
            })
            .border_1()
            .border_color(theme.colors.control_border)
            .rounded(if self.compact {
                theme.metrics.radius_sm
            } else {
                theme.metrics.radius_md
            })
            .bg(theme.colors.control_bg)
            .text_size(if self.compact {
                theme.metrics.font_sm
            } else {
                theme.metrics.font_md
            })
            .text_color(theme.colors.text)
            .when(trigger_focus.is_focused(window) && !open, |this| {
                focus_ring(this, cx)
            })
            .when_some(thumbnail, |row, render| {
                row.child(sample().child(render(true, window, cx)))
            })
            .child(div().flex_1().min_w_0().truncate().map(|label| {
                if let Some(name) = current_icon {
                    label.child(icon(&name).w_full().text_color(theme.colors.text))
                } else {
                    label.children(current.clone())
                }
            }))
            .child(icon("chevron-down").text_color(theme.colors.text));

        let multiple = self.multiple.is_some();
        let menu = open.then(|| {
            let rows = self
                .options
                .iter()
                .enumerate()
                .map(|(index, option)| {
                    let chosen = self
                        .multiple
                        .as_ref()
                        .map_or(Some(index) == selected, |values| {
                            values.contains(&option.value)
                        });
                    let close_state = state.clone();
                    let handler = self.on_change.clone();
                    let value = option.value.clone();
                    let focus = trigger_focus.clone();
                    let label_color = if option.disabled {
                        theme.colors.disabled_text
                    } else if Some(index) == highlighted {
                        theme.colors.accent_text
                    } else {
                        theme.colors.text
                    };
                    let row = div()
                        .id(child_id(&self.id, format!("option-{index}")))
                        .role(Role::ListBoxOption)
                        .aria_label(option.label.clone())
                        .debug_selector(move || format!("select-option-{index}"))
                        .flex()
                        .flex_none()
                        .items_center()
                        .min_h(theme.metrics.control_height_compact)
                        .pr(theme.metrics.space_sm)
                        .text_size(theme.metrics.font_sm)
                        .text_color(label_color)
                        .child(super::menu::icon_column().when(chosen, |slot| {
                            slot.child(super::menu::checkmark(label_color))
                        }))
                        .when(Some(index) == highlighted && !option.disabled, |this| {
                            this.bg(theme.colors.accent_hover)
                                .text_color(theme.colors.accent_text)
                        })
                        .when(!option.disabled, |this| {
                            this.cursor_pointer()
                                .hover(|style| {
                                    style
                                        .bg(theme.colors.accent_hover)
                                        .text_color(theme.colors.accent_text)
                                })
                                .on_click(move |_, window, cx| {
                                    close_state.update(cx, |state, cx| {
                                        state.open = multiple;
                                        cx.notify();
                                    });
                                    focus.focus(window, cx);
                                    if let Some(handler) = &handler {
                                        handler(value.clone(), window, cx);
                                    }
                                })
                        })
                        .when_some(option.thumbnail.as_ref(), |row, render| {
                            row.gap(theme.metrics.space_xs)
                                .py(theme.metrics.space_xs)
                                .child(sample().child(render(false, window, cx)))
                        })
                        .when_some(option.preview_icon.as_ref(), |row, name| {
                            row.child(
                                icon(name)
                                    .w(theme.metrics.control_height)
                                    .text_color(label_color)
                                    .debug_selector(move || format!("select-option-icon-{index}")),
                            )
                        })
                        .when(!self.icon_options || option.preview_icon.is_none(), |row| {
                            row.child(
                                div()
                                    .when(option.thumbnail.is_some(), |label| {
                                        label.min_w_0().truncate()
                                    })
                                    .child(option.label.clone()),
                            )
                        });
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .when(index > 0 && option.group_start, |group| {
                            group.child(super::menu::group_rule(cx))
                        })
                        .child(row)
                })
                .collect::<Vec<_>>();
            let close_state = state.clone();
            let edge = px(8.) + window.client_inset().unwrap_or_default();
            let max_height = (window.viewport_size().height - edge * 2.)
                .max(theme.metrics.row_height)
                .min(MAX_MENU_HEIGHT);
            let max_height = self.max_visible_rows.map_or(max_height, |rows| {
                max_height
                    .min(theme.metrics.row_height * f32::from(rows) + theme.metrics.space_2xs * 2.)
            });
            let scroll = state.read(cx).scroll.clone();
            let rows = div()
                .id(child_id(&self.id, "rows"))
                .flex()
                .flex_col()
                .max_h(max_height)
                .overflow_y_scroll()
                .py(theme.metrics.space_2xs)
                .when(show_scrollbar, |list| {
                    list.track_scroll(&scroll)
                        .pr(theme.metrics.scrollbar_width())
                })
                .children(rows);
            deferred(
                div()
                    .id(child_id(&self.id, "menu"))
                    .role(Role::ListBox)
                    .occlude()
                    .relative()
                    .min_w(if thumbnail.is_some() {
                        theme.metrics.space_lg * 20.
                    } else {
                        theme.metrics.space_lg * 10.
                    })
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.popover_bg)
                    .shadow(theme.shadow_soft())
                    .on_mouse_down_out(move |event, _, cx| {
                        close_state.update(cx, |state, cx| {
                            if !state.trigger.contains(&event.position) {
                                state.open = false;
                                cx.notify();
                            }
                        });
                    })
                    .child(super::menu::column_rule(cx))
                    .child(rows)
                    .when(show_scrollbar, |menu| {
                        menu.child(Scrollbar::vertical("select-menu-scroll", &scroll))
                    }),
            )
            .priority(gpui_base::POPUP_PRIORITY)
        });

        let toggle_state = state.clone();
        let accessible_value = current.unwrap_or_default();
        let (up, down) = (state.clone(), state.clone());
        let (up_flags, down_flags) = (disabled_flags.clone(), disabled_flags.clone());
        let dismiss_state = state.clone();
        let confirm_state = state;
        let confirm_handler = self.on_change.clone();
        let confirm_focus = trigger_focus.clone();
        let mut root = gpui_base::Select::new(self.id.clone())
            .open(open)
            .disabled(self.disabled)
            .focus_handle(&trigger_focus)
            .accessibility_value(accessible_value)
            .on_dismiss(move |_, cx| {
                dismiss_state.update(cx, |state, cx| {
                    state.open = false;
                    cx.notify();
                })
            })
            .on_open_change(move |open, _, cx| {
                toggle_state.update(cx, |state, cx| {
                    state.open = open;
                    state.keyboard_navigation = false;
                    state.highlighted = selected.unwrap_or_default();
                    if open && show_scrollbar {
                        state.scroll.scroll_to_item(state.highlighted);
                    }
                    cx.notify();
                })
            })
            .on_confirm(move |window, cx| {
                let index = confirm_state.read(cx).highlighted;
                if disabled_flags.get(index) == Some(&true) {
                    return;
                }
                confirm_state.update(cx, |state, cx| {
                    state.open = multiple;
                    cx.notify();
                });
                confirm_focus.focus(window, cx);
                if let (Some(handler), Some(value)) = (&confirm_handler, values.get(index)) {
                    handler(value.clone(), window, cx);
                }
            });
        if let Some(label) = self.label {
            root = root.accessibility_label(label);
        }
        div()
            .w_full()
            .min_w_0()
            .when(!self.disabled, |this| {
                this.cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            })
            .when(self.disabled, |this| this.opacity(0.55))
            .on_action(move |_: &SelectUp, _, cx| {
                up.update(cx, |state, cx| {
                    state.keyboard_navigation = true;
                    state.highlighted = next_enabled(&up_flags, state.highlighted, false);
                    if show_scrollbar {
                        state.scroll.scroll_to_item(state.highlighted);
                    }
                    cx.notify();
                })
            })
            .on_action(move |_: &SelectDown, _, cx| {
                down.update(cx, |state, cx| {
                    state.keyboard_navigation = true;
                    state.highlighted = next_enabled(&down_flags, state.highlighted, true);
                    if show_scrollbar {
                        state.scroll.scroll_to_item(state.highlighted);
                    }
                    cx.notify();
                })
            })
            .child(
                root.child(
                    Popup::new(child_id(&self.id, "popup"), trigger)
                        .anchor(Anchor::TopLeft)
                        .offset(theme.metrics.space_2xs)
                        .when_some(menu, |this, menu| this.content(menu)),
                ),
            )
    }
}
