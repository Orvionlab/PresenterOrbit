use std::rc::Rc;

use gpui::{
    div, prelude::*, AnyView, App, ClickEvent, Context, ElementId, Rgba, SharedString, Window,
};
use gpui_base::Button;

use super::focus_ring;
use crate::{icon, ActiveTheme};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
    /// A switched-on mode that puts choices on air.
    Live,
    /// A raised soft fill without a border, as the dialog close button.
    Soft,
}

struct VariantColors {
    background: Option<Rgba>,
    hover: Rgba,
    text: Rgba,
    border: Option<Rgba>,
}

impl ButtonVariant {
    fn colors(self, cx: &App) -> VariantColors {
        let colors = cx.theme().colors;
        match self {
            Self::Primary => VariantColors {
                background: Some(colors.accent),
                hover: colors.accent_hover,
                text: colors.accent_text,
                border: None,
            },
            Self::Secondary => VariantColors {
                background: Some(colors.control_bg),
                hover: colors.control_bg_hover,
                text: colors.text,
                border: Some(colors.control_border),
            },
            Self::Ghost => VariantColors {
                background: None,
                hover: colors.accent_soft,
                text: colors.text,
                border: None,
            },
            Self::Soft => VariantColors {
                background: Some(colors.panel_bg_soft),
                hover: colors.accent_soft,
                text: colors.text,
                border: None,
            },
            Self::Live => VariantColors {
                background: Some(colors.control_bg),
                hover: colors.control_bg_hover,
                text: colors.live,
                border: Some(colors.live),
            },
            Self::Danger => VariantColors {
                background: Some(colors.danger),
                hover: colors.danger,
                text: colors.accent_text,
                border: None,
            },
        }
    }
}

struct Tip {
    text: SharedString,
    spaced: bool,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .when(self.spaced, |tip| tip.pt(theme.metrics.tabbar_height))
            .child(
                div()
                    .px(theme.metrics.space_snug)
                    .py(theme.metrics.space_2xs)
                    .rounded(theme.metrics.radius_sm)
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.popover_bg)
                    .text_color(theme.colors.text)
                    .text_size(theme.metrics.font_sm)
                    .child(self.text.clone()),
            )
    }
}

/// A plain text tooltip for `.tooltip(...)`.
pub fn tooltip_text(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    text_tooltip(text.into(), false)
}

pub(super) fn spaced_tooltip_text(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView {
    text_tooltip(text.into(), true)
}

fn text_tooltip(text: SharedString, spaced: bool) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |_, cx| {
        cx.new(|_| Tip {
            text: text.clone(),
            spaced,
        })
        .into()
    }
}

/// A text action with an optional leading icon. One primary action per view.
#[derive(IntoElement)]
pub struct ActionButton {
    id: ElementId,
    label: SharedString,
    accessibility_label: Option<SharedString>,
    icon: Option<SharedString>,
    variant: ButtonVariant,
    compact: bool,
    square: bool,
    wrapped: bool,
    menu_trigger: MenuTrigger,
    disabled: bool,
    selected: bool,
    on_click: Option<ClickHandler>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuTrigger {
    None,
    FullWidth,
    Picker,
}

pub(super) fn picker_arrows(cx: &App) -> gpui::Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .flex_none()
        .child(
            icon("chevron-up")
                .size(theme.metrics.font_xs)
                .text_color(theme.colors.text),
        )
        .child(
            icon("chevron-down")
                .size(theme.metrics.font_xs)
                .text_color(theme.colors.text),
        )
}

impl ActionButton {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            accessibility_label: None,
            icon: None,
            variant: ButtonVariant::Primary,
            compact: false,
            square: false,
            wrapped: false,
            menu_trigger: MenuTrigger::None,
            disabled: false,
            selected: false,
            on_click: None,
        }
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// A small square for a one-letter toggle in a dense grid.
    pub fn square(mut self) -> Self {
        self.square = true;
        self
    }

    /// Grow to more lines when the label does not fit the available width.
    pub fn wrapped(mut self) -> Self {
        self.wrapped = true;
        self
    }

    /// Fill the available width with a leading label and a trailing menu indicator.
    pub fn menu_trigger(mut self) -> Self {
        self.menu_trigger = MenuTrigger::FullWidth;
        self
    }

    /// Fit a picker to its label and show the stacked collection-picker arrows.
    pub fn picker_trigger(mut self) -> Self {
        self.menu_trigger = MenuTrigger::Picker;
        self
    }

    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(name.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The button shows a value that is switched on, as an icon toggle does.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ActionButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let colors = self.variant.colors(cx);
        let selector = format!("button-{}", self.id);
        Button::new(self.id)
            .debug_selector(move || selector.clone())
            .when_some(self.accessibility_label, |button, label| {
                button.accessibility_label(label)
            })
            .disabled(self.disabled)
            .selected(self.selected)
            .styles(|styles| styles.selected(|style| style.bg(theme.colors.selected)))
            .gap(theme.metrics.space_snug)
            .map(|button| {
                let height = if self.compact {
                    theme.metrics.control_height_compact
                } else {
                    theme.metrics.control_height
                };
                if self.wrapped {
                    button.min_h(height).min_w_0().text_center()
                } else {
                    button.h(height)
                }
            })
            .px(theme.metrics.field_padding_x)
            .flex_none()
            .rounded(theme.metrics.radius_md)
            .text_size(theme.metrics.font_md)
            .text_color(colors.text)
            .when_some(colors.background, |this, color| this.bg(color))
            .when_some(colors.border, |this, color| {
                this.border_1().border_color(color)
            })
            .when(self.disabled, |this| this.opacity(0.55))
            .when(!self.disabled, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(colors.hover))
                    .focus_visible(|style| focus_ring(style, cx))
            })
            .when(self.square, |button| {
                button
                    .size(theme.metrics.control_height_compact - theme.metrics.space_xs)
                    .px_0()
                    .justify_center()
                    .rounded(theme.metrics.radius_sm)
                    .text_size(theme.metrics.font_sm)
            })
            .when_some(self.on_click, |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(self.icon, |this, name| {
                this.child(icon(&name).text_color(colors.text))
            })
            .when(self.menu_trigger == MenuTrigger::FullWidth, |button| {
                button.w_full().justify_between()
            })
            .when(self.menu_trigger == MenuTrigger::Picker, |button| {
                button.min_w_0().max_w_full().px(theme.metrics.space_sm)
            })
            .when_else(
                self.menu_trigger != MenuTrigger::None,
                |button| button.child(div().min_w_0().truncate().child(self.label.clone())),
                |button| {
                    if self.wrapped {
                        button.child(div().min_w_0().child(self.label.clone()))
                    } else {
                        button.child(self.label.clone())
                    }
                },
            )
            .when(self.menu_trigger == MenuTrigger::FullWidth, |button| {
                button.child(
                    icon("chevron-down")
                        .flex_none()
                        .size(theme.metrics.font_sm)
                        .text_color(colors.text),
                )
            })
            .when(self.menu_trigger == MenuTrigger::Picker, |button| {
                button.child(picker_arrows(cx))
            })
    }
}

/// An icon-only action. Its label is both the accessible name and the tooltip.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: SharedString,
    label: SharedString,
    variant: ButtonVariant,
    disabled: bool,
    selected: bool,
    full_height: bool,
    inline: bool,
    scrollbar_arrow: bool,
    large_icon: bool,
    foreground_hover: Option<bool>,
    caption: Option<SharedString>,
    toolbar: bool,
    dropdown: bool,
    tile: Option<(gpui::Pixels, gpui::Pixels)>,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    pub fn new(
        id: impl Into<ElementId>,
        icon: impl Into<SharedString>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon: icon.into(),
            label: label.into(),
            variant: ButtonVariant::Ghost,
            disabled: false,
            selected: false,
            full_height: false,
            inline: false,
            scrollbar_arrow: false,
            large_icon: false,
            foreground_hover: None,
            caption: None,
            toolbar: false,
            dropdown: false,
            tile: None,
            on_click: None,
        }
    }

    /// The 20px icon of the prominent panel headers.
    pub fn large_icon(mut self) -> Self {
        self.large_icon = true;
        self
    }

    /// Highlight only the foreground. An emphasized action uses the strong color at rest.
    pub fn foreground_hover(mut self, emphasized: bool) -> Self {
        self.foreground_hover = Some(emphasized);
        self
    }

    pub fn caption_above(mut self, caption: impl Into<SharedString>) -> Self {
        self.caption = Some(caption.into());
        self
    }

    /// A larger target for an icon-only editing toolbar.
    pub fn toolbar(mut self) -> Self {
        self.toolbar = true;
        self
    }

    pub fn dropdown(mut self) -> Self {
        self.dropdown = true;
        self
    }

    /// A bordered place for a new thumbnail, as large as the thumbnails beside it.
    pub fn tile(mut self, width: gpui::Pixels, height: gpui::Pixels) -> Self {
        self.tile = Some((width, height));
        self
    }

    /// A control-height square instead of the compact one.
    pub fn full_height(mut self) -> Self {
        self.full_height = true;
        self
    }

    pub(super) fn scrollbar_arrow(mut self) -> Self {
        self.scrollbar_arrow = true;
        self
    }

    /// A small secondary action embedded in a label or chip.
    pub fn inline(mut self) -> Self {
        self.inline = true;
        self
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let colors = self.variant.colors(cx);
        let selector = format!("button-{}", self.id);
        let caption_selector = selector.clone();
        let foreground = self.foreground_hover.is_some();
        let text = match self.foreground_hover {
            Some(_) if self.disabled => theme.colors.disabled_text,
            Some(_) if self.selected => theme.colors.accent,
            Some(true) => theme.colors.text_strong,
            Some(false) => theme.colors.text_muted,
            None => colors.text,
        };
        let size = if self.scrollbar_arrow {
            theme.metrics.scrollbar_width()
        } else if self.inline {
            theme.metrics.space_lg
        } else if self.toolbar {
            theme.metrics.control_height + theme.metrics.space_xs
        } else if self.full_height {
            theme.metrics.control_height
        } else {
            theme.metrics.control_height_compact
        };
        Button::new(self.id)
            .debug_selector(move || selector.clone())
            .disabled(self.disabled)
            .selected(self.selected)
            .when(!foreground, |button| {
                button.styles(|styles| styles.selected(|style| style.bg(theme.colors.selected)))
            })
            .accessibility_label(self.label.clone())
            .tooltip(tooltip_text(self.label))
            .size(size)
            .when_some(self.tile, |this, (width, height)| {
                this.w(width)
                    .h(height)
                    .border_1()
                    .border_color(theme.colors.control_border)
            })
            .when(self.caption.is_some(), |this| {
                this.relative()
                    .h(size + theme.metrics.space_snug)
                    .pt(theme.metrics.space_snug)
            })
            .when(foreground, |this| this.group("icon-button-foreground"))
            .when(self.toolbar || self.dropdown, |this| {
                let extra_width = if self.toolbar {
                    theme.metrics.space_lg
                } else {
                    theme.metrics.space_md
                };
                this.w_auto()
                    .min_w(theme.metrics.control_height + extra_width)
                    .px(theme.metrics.space_snug)
                    .gap(theme.metrics.space_2xs)
            })
            .flex_none()
            .rounded(theme.metrics.radius_sm)
            .text_color(text)
            .when_some(colors.background, |this, color| this.bg(color))
            .when_some(colors.border, |this, color| {
                this.border_1().border_color(color)
            })
            .when(self.disabled && !foreground, |this| this.opacity(0.55))
            .when(!self.disabled, |this| {
                this.cursor_pointer()
                    .when(!foreground, |this| {
                        this.hover(|style| style.bg(colors.hover))
                    })
                    .focus_visible(|style| focus_ring(style, cx))
            })
            .when_some(self.on_click, |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(self.caption, |this, caption| {
                this.child(
                    div()
                        .debug_selector({
                            let selector = format!("{caption_selector}-caption-{caption}");
                            move || selector.clone()
                        })
                        .absolute()
                        .top(theme.metrics.space_2xs)
                        .left_0()
                        .w_full()
                        .text_center()
                        .text_size(theme.metrics.font_xs)
                        .text_color(text)
                        .when(foreground && !self.disabled, |label| {
                            label.group_hover("icon-button-foreground", |style| {
                                style.text_color(theme.colors.text_strong)
                            })
                        })
                        .child(caption),
                )
            })
            .child(
                icon(&self.icon)
                    .when(self.large_icon, |icon| icon.size_5())
                    .when(self.tile.is_some(), |icon| {
                        icon.size(theme.metrics.space_lg * 2.)
                    })
                    .when(
                        self.large_icon && self.foreground_hover == Some(true),
                        |icon| icon.size(theme.metrics.space_lg + theme.metrics.space_sm),
                    )
                    .when(self.toolbar, |icon| {
                        icon.size(theme.metrics.space_lg + theme.metrics.space_snug)
                    })
                    .when(self.inline, |icon| icon.size(theme.metrics.space_md))
                    .when(self.scrollbar_arrow, |icon| icon.size(size))
                    .text_color(text)
                    .when(foreground && !self.disabled && !self.selected, |icon| {
                        icon.group_hover("icon-button-foreground", |style| {
                            style.text_color(theme.colors.text_strong)
                        })
                    }),
            )
            .when(self.dropdown, |this| {
                this.child(
                    icon("chevron-down")
                        .size(theme.metrics.space_md)
                        .text_color(colors.text),
                )
            })
    }
}
