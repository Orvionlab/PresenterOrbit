use std::cell::Cell;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, div, img, point, prelude::*, px, App, Bounds, ClickEvent, ElementId, Image,
    MouseButton, PathBuilder, Pixels, Rgba, Role, SharedString, Window,
};
use gpui_base::Button;

use super::{child_id, focus_ring, Handler};
use crate::{icon, ActiveTheme};

type BoundsHandler = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;

const TOOL_BUTTON_MIN_WIDTH: Pixels = px(62.);
const TOOL_ICON_SIZE: Pixels = px(26.);
/// Leaves a gap inside the ring of the `circle` icon.
const TOOL_FILL_RADIUS: Pixels = px(6.5);

/// A toolbar action: an icon above its label. `primary` and `active` share one look.
#[derive(IntoElement)]
pub struct ToolButton {
    id: ElementId,
    icon: SharedString,
    label: SharedString,
    primary: bool,
    active: bool,
    live: bool,
    fill: f32,
    on_context_menu: Option<BoundsHandler>,
    disabled: bool,
    on_click: Option<Handler<()>>,
    on_click_bounds: Option<BoundsHandler>,
}

impl ToolButton {
    pub fn new(
        id: impl Into<ElementId>,
        icon: impl Into<SharedString>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon: icon.into(),
            label: label.into(),
            primary: false,
            active: false,
            live: false,
            fill: 0.,
            on_context_menu: None,
            disabled: false,
            on_click: None,
            on_click_bounds: None,
        }
    }

    /// Like a click, but reports the button's bounds so the owner can open a menu below it.
    pub fn on_click_bounds(
        mut self,
        handler: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click_bounds = Some(Rc::new(handler));
        self
    }

    pub fn primary(mut self, primary: bool) -> Self {
        self.primary = primary;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn live(mut self, live: bool) -> Self {
        self.live = live;
        self
    }

    /// Fills this share (0 to 1) of a disc inside the `circle` icon, clockwise from the top.
    pub fn fill(mut self, share: f32) -> Self {
        self.fill = share;
        self
    }

    pub fn on_context_menu(
        mut self,
        handler: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_context_menu = Some(Rc::new(handler));
        self
    }

    pub fn on_click(mut self, handler: impl Fn((), &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ToolButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let bounds = window
            .use_keyed_state(child_id(&self.id, "bounds"), cx, |_, _| {
                Rc::new(Cell::new(Bounds::<Pixels>::default()))
            })
            .read(cx)
            .clone();
        let recorded = bounds.clone();
        let lit = self.primary || self.active;
        let (rest, lit_color) = (
            if self.live {
                theme.colors.output_live
            } else {
                theme.colors.text_muted
            },
            if self.live {
                theme.colors.output_live
            } else {
                theme.colors.text
            },
        );
        Button::new(self.id)
            .disabled(self.disabled)
            .accessibility_label(self.label.clone())
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme.metrics.space_xs)
            .min_w(TOOL_BUTTON_MIN_WIDTH)
            .py(theme.metrics.space_xs)
            .px(theme.metrics.space_snug)
            .rounded(theme.metrics.radius_md)
            .text_size(theme.metrics.font_sm)
            .text_color(if lit { lit_color } else { rest })
            .when(lit, |this| this.bg(theme.colors.accent_soft))
            .when(self.disabled, |this| this.opacity(0.55))
            .when(!self.disabled, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(theme.colors.accent_soft).text_color(lit_color))
                    .focus_visible(|style| focus_ring(style, cx))
            })
            .when_some(self.on_click, |this, handler| {
                this.on_click(move |_, window, cx| handler((), window, cx))
            })
            .when_some(self.on_click_bounds, |this, handler| {
                let bounds = bounds.clone();
                this.on_click(move |_: &ClickEvent, window, cx| handler(bounds.get(), window, cx))
            })
            .when(!self.disabled, |this| {
                this.when_some(self.on_context_menu, |this, handler| {
                    this.on_mouse_down(MouseButton::Right, move |_, window, cx| {
                        handler(bounds.get(), window, cx);
                        cx.stop_propagation();
                    })
                })
            })
            .relative()
            .child(
                canvas(move |area, _, _| recorded.set(area), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .size(TOOL_ICON_SIZE)
                    .child(icon(&self.icon).size(TOOL_ICON_SIZE).text_color(if lit {
                        lit_color
                    } else {
                        rest
                    }))
                    .when(self.fill > 0., |this| {
                        this.child(pie(self.fill, theme.colors.output_live))
                    }),
            )
            .child(self.label)
    }
}

fn pie(share: f32, color: Rgba) -> impl IntoElement {
    const STEPS: u8 = 48;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let center = bounds.center();
            let mut path = PathBuilder::fill();
            path.move_to(center);
            for step in 0..=STEPS {
                let angle = TAU * share * f32::from(step) / f32::from(STEPS);
                path.line_to(
                    center
                        + point(
                            TOOL_FILL_RADIUS * angle.sin(),
                            TOOL_FILL_RADIUS * -angle.cos(),
                        ),
                );
            }
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .inset_0()
}

/// The application logo with a badge identifying the action behind it.
#[derive(IntoElement)]
pub struct BrandButton {
    id: ElementId,
    title: SharedString,
    logo: Arc<Image>,
    icon: SharedString,
    on_click: Option<Handler<()>>,
}

impl BrandButton {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        logo: Arc<Image>,
        icon: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            logo,
            icon: icon.into(),
            on_click: None,
        }
    }

    pub fn on_click(mut self, handler: impl Fn((), &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for BrandButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        Button::new(self.id)
            .accessibility_label(self.title)
            .relative()
            .flex_none()
            .size(theme.metrics.control_height)
            .rounded(theme.metrics.radius_md)
            .text_color(theme.colors.text)
            .cursor_pointer()
            .group("brand-button")
            .focus_visible(|style| focus_ring(style, cx))
            .when_some(self.on_click, |this, handler| {
                this.on_click(move |_, window, cx| handler((), window, cx))
            })
            .child(
                img(self.logo)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(theme.metrics.control_height_compact + theme.metrics.space_2xs),
            )
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(theme.metrics.font_lg)
                    .child(
                        icon(&self.icon)
                            .size(theme.metrics.font_sm)
                            .text_color(theme.colors.text)
                            .group_hover("brand-button", |style| {
                                style.text_color(theme.colors.text_strong)
                            }),
                    ),
            )
    }
}

/// A flat button in the application menu bar. It reports its bounds so the owner can open a menu below it.
#[derive(IntoElement)]
pub struct BarButton {
    id: ElementId,
    label: SharedString,
    active: bool,
    on_click: Option<BoundsHandler>,
}

impl BarButton {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            active: false,
            on_click: None,
        }
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for BarButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let bounds = window
            .use_keyed_state(child_id(&self.id, "bounds"), cx, |_, _| {
                Rc::new(Cell::new(Bounds::<Pixels>::default()))
            })
            .read(cx)
            .clone();
        let recorded = bounds.clone();
        Button::new(self.id)
            .role(Role::MenuItem)
            .relative()
            .h_full()
            .min_w_0()
            .px(theme.metrics.field_padding_x)
            .text_size(theme.metrics.font_sm)
            .text_color(if self.active {
                theme.colors.text_strong
            } else {
                theme.colors.text
            })
            .when(self.active, |this| this.bg(theme.colors.surface_raised_bg))
            .cursor_pointer()
            .hover(|style| {
                style
                    .bg(theme.colors.surface_raised_bg)
                    .text_color(theme.colors.text_strong)
            })
            .focus_visible(|style| focus_ring(style, cx))
            .when_some(self.on_click, move |this, handler| {
                this.on_click(move |_: &ClickEvent, window, cx| handler(bounds.get(), window, cx))
            })
            .child(
                canvas(move |area, _, _| recorded.set(area), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(self.label)
    }
}
