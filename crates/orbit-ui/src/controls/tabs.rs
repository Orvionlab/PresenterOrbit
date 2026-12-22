use std::rc::Rc;

use gpui::{div, prelude::*, App, ElementId, FocusHandle, Role, SharedString, Window};
use gpui_base::Button;

use super::{button::spaced_tooltip_text, child_id, focus_ring, tooltip_text, Handler};
use crate::{icon, ActiveTheme};

/// Which tab a key moves to, wrapping at the ends, as `handleTabKeyDown` does. `None` for any other key.
pub fn tab_key_target(key: &str, index: usize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match key {
        "right" => Some((index + 1) % count),
        "left" => Some((index + count - 1) % count),
        "home" => Some(0),
        "end" => Some(count - 1),
        _ => None,
    }
}

#[derive(Clone)]
pub struct TabItem<T> {
    pub value: T,
    pub label: SharedString,
    pub icon: Option<SharedString>,
    pub disabled: bool,
    pub show_label: bool,
}

impl<T> TabItem<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            label: label.into(),
            icon: None,
            disabled: false,
            show_label: false,
        }
    }

    /// An icon-only tab; the label stays as its accessible name and tooltip.
    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(name.into());
        self
    }

    /// A leading icon and visible text, as the inspector tab strips.
    pub fn leading_icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(name.into());
        self.show_label = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Tabs with roving focus: arrow keys, Home, and End move and activate.
#[derive(IntoElement)]
pub struct TabList<T: Clone + PartialEq + 'static> {
    id: ElementId,
    label: SharedString,
    tabs: Vec<TabItem<T>>,
    active: T,
    on_change: Option<Handler<T>>,
    equal_width: bool,
    centered_icons: bool,
    arrow_navigation: bool,
}

impl<T: Clone + PartialEq + 'static> TabList<T> {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        tabs: Vec<TabItem<T>>,
        active: T,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            tabs,
            active,
            on_change: None,
            equal_width: false,
            centered_icons: false,
            arrow_navigation: true,
        }
    }

    /// Divide the available width equally among the tabs.
    pub fn equal_width(mut self) -> Self {
        self.equal_width = true;
        self
    }

    /// Center the tabs and indicate selection with the icon color.
    pub fn centered_icons(mut self) -> Self {
        self.centered_icons = true;
        self
    }

    pub fn arrow_navigation(mut self, enabled: bool) -> Self {
        self.arrow_navigation = enabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(T, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl<T: Clone + PartialEq + 'static> RenderOnce for TabList<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let enabled: Rc<Vec<(usize, T)>> = Rc::new(
            self.tabs
                .iter()
                .enumerate()
                .filter(|(_, tab)| !tab.disabled)
                .map(|(index, tab)| (index, tab.value.clone()))
                .collect(),
        );
        let handles: Rc<Vec<FocusHandle>> = Rc::new(
            (0..self.tabs.len())
                .map(|index| {
                    window
                        .use_keyed_state(
                            child_id(&self.id, format!("focus-{index}")),
                            cx,
                            |_, cx| cx.focus_handle(),
                        )
                        .read(cx)
                        .clone()
                })
                .collect(),
        );
        let mut tabs = Vec::with_capacity(self.tabs.len());
        for (index, tab) in self.tabs.into_iter().enumerate() {
            let active = tab.value == self.active;
            let (keys, focus, click, key) = (
                enabled.clone(),
                handles.clone(),
                self.on_change.clone(),
                self.on_change.clone(),
            );
            let value = tab.value.clone();
            let selector = format!("{}-{index}", self.id);
            let button = Button::new(child_id(&self.id, index.to_string()))
                .debug_selector(move || selector.clone())
                .role(Role::Tab)
                .selected(active)
                .disabled(tab.disabled)
                .track_focus(&handles[index])
                .tab_stop(active || (!self.arrow_navigation && !tab.disabled))
                .accessibility_label(tab.label.clone())
                .gap(theme.metrics.space_xs)
                .min_w_0()
                .when(self.equal_width && !self.centered_icons, |this| {
                    this.flex_1().justify_center()
                })
                .text_size(theme.metrics.font_sm)
                .text_color(theme.colors.text_muted)
                .when(self.centered_icons, |tab| tab.group("centered-icon-tab"))
                .styles(|styles| {
                    styles
                        .selected(|style| {
                            if self.centered_icons {
                                style.text_color(theme.colors.accent)
                            } else {
                                style
                                    .bg(theme.colors.selected)
                                    .text_color(theme.colors.accent_text)
                            }
                        })
                        .disabled(|style| style.text_color(theme.colors.disabled_text))
                })
                .when(!tab.disabled, |this| {
                    this.cursor_pointer()
                        .when(!active && !self.centered_icons, |this| {
                            this.hover(|style| {
                                style
                                    .bg(theme.colors.accent_soft)
                                    .text_color(theme.colors.text_strong)
                            })
                        })
                        .focus_visible(|style| focus_ring(style, cx))
                })
                .when_some(click, |this, handler| {
                    this.on_click(move |_, window, cx| handler(value.clone(), window, cx))
                })
                .on_key_down(move |event, window, cx| {
                    if !self.arrow_navigation
                        && matches!(
                            event.keystroke.key.as_str(),
                            "left" | "right" | "up" | "down"
                        )
                    {
                        cx.stop_propagation();
                        return;
                    }
                    let Some(position) = keys.iter().position(|(tab, _)| *tab == index) else {
                        return;
                    };
                    let Some(target) = tab_key_target(&event.keystroke.key, position, keys.len())
                    else {
                        return;
                    };
                    cx.stop_propagation();
                    let (tab, value) = &keys[target];
                    focus[*tab].focus(window, cx);
                    if let Some(handler) = &key {
                        handler(value.clone(), window, cx);
                    }
                });
            tabs.push(match tab.icon {
                Some(name) if self.centered_icons => button
                    .w(theme.metrics.control_height)
                    .h(theme.metrics.tabbar_height)
                    .tooltip(spaced_tooltip_text(tab.label))
                    .child(
                        icon(&name)
                            .size(theme.metrics.tabbar_height - theme.metrics.space_snug)
                            .text_color(if tab.disabled {
                                theme.colors.disabled_text
                            } else if active {
                                theme.colors.accent
                            } else {
                                theme.colors.text_muted
                            })
                            .when(!tab.disabled && !active, |icon| {
                                icon.group_hover("centered-icon-tab", |style| {
                                    style.text_color(theme.colors.text_strong)
                                })
                            }),
                    )
                    .into_any_element(),
                Some(name) if tab.show_label => button
                    .min_w(theme.metrics.space_lg * 5.)
                    .text_size(theme.metrics.font_xs)
                    .font_weight(gpui::FontWeight::BOLD)
                    .border_r_1()
                    .border_color(theme.colors.border)
                    .h(theme.metrics.tabbar_height)
                    .px(theme.metrics.space_sm)
                    .child(icon(&name).text_color(if active {
                        theme.colors.accent_text
                    } else {
                        theme.colors.text_muted
                    }))
                    .child(tab.label)
                    .into_any_element(),
                Some(name) if self.id == ElementId::from("utility-tabs") => button
                    .flex_1()
                    .h(theme.metrics.tabbar_height)
                    .border_r_1()
                    .border_color(theme.colors.border)
                    .tooltip(tooltip_text(tab.label))
                    .child(icon(&name).text_color(if active {
                        theme.colors.accent_text
                    } else {
                        theme.colors.text_muted
                    }))
                    .into_any_element(),
                Some(name) => button
                    .size(theme.metrics.control_height_compact)
                    .tooltip(tooltip_text(tab.label))
                    .child(icon(&name).text_color(if active {
                        theme.colors.accent_text
                    } else {
                        theme.colors.text_muted
                    }))
                    .into_any_element(),
                None => button
                    .h(theme.metrics.tabbar_height)
                    .px(theme.metrics.space_sm)
                    .child(tab.label)
                    .into_any_element(),
            });
        }
        div()
            .id(self.id.clone())
            .role(Role::TabList)
            .aria_label(self.label)
            .flex()
            .items_stretch()
            .min_w_0()
            .when(self.centered_icons, |list| list.justify_center())
            .when(!self.centered_icons, |list| {
                list.bg(theme.colors.panel_bg_soft)
            })
            .map(|list| {
                if self.id == ElementId::from("utility-tabs") {
                    list.border_b_2().border_color(theme.colors.border)
                } else {
                    list.border_b_1().border_color(theme.colors.border_strong)
                }
            })
            .text_color(theme.colors.text)
            .children(tabs)
    }
}
