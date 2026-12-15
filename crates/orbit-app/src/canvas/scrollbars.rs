use std::{cell::Cell, rc::Rc};

use gpui::{div, prelude::*, px, Bounds, Context, Div, Pixels, Point, Size};
use orbit_ui::{
    controls::{Scrollbar, ScrollbarHandle},
    ActiveTheme,
};

use super::{
    geometry::{CanvasView, Point as CanvasPoint},
    view::SlideCanvas,
};

#[derive(Clone, Default)]
pub(super) struct CanvasScrollbars(Rc<Cell<Option<Point<Pixels>>>>);

impl CanvasScrollbars {
    pub fn render(&self, view: CanvasView, inset: Point<Pixels>, cx: &Context<SlideCanvas>) -> Div {
        let metrics = cx.theme().metrics;
        let colors = cx.theme().colors;
        let limits = view.pan_limits();
        let width = metrics.scrollbar_width();
        let handle = CanvasScrollHandle {
            viewport: gpui::size(
                (px(view.viewport.x) - inset.x).max(px(0.)),
                (px(view.viewport.y) - inset.y).max(px(0.)),
            ),
            limits: gpui::point(px(limits.x), px(limits.y)),
            pan: gpui::point(px(view.pan.x), px(view.pan.y)),
            pending_pan: self.0.clone(),
        };
        div()
            .absolute()
            .size_full()
            .child(Scrollbar::horizontal("canvas-scroll", &handle).right(width))
            .child(Scrollbar::vertical("canvas-scroll", &handle).bottom(width))
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .size(width)
                    .occlude()
                    .bg(colors.panel_bg),
            )
    }

    pub fn apply_pan(&self, view: &mut CanvasView) {
        // The scrollbar invalidates the canvas after pointer input. Consume its pan before layout.
        if let Some(pan) = self.0.take() {
            let pan = CanvasPoint::new(pan.x.into(), pan.y.into());
            if view.pan != pan {
                view.pan = pan;
                view.fit = false;
                view.clamp_pan();
            }
        }
    }
}

#[derive(Clone)]
struct CanvasScrollHandle {
    viewport: Size<Pixels>,
    limits: Point<Pixels>,
    pan: Point<Pixels>,
    pending_pan: Rc<Cell<Option<Point<Pixels>>>>,
}

impl ScrollbarHandle for CanvasScrollHandle {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        Bounds::new(Point::default(), self.viewport)
    }

    fn content_size(&self) -> Size<Pixels> {
        self.viewport + (self.limits * 2.).into()
    }

    fn offset(&self) -> Point<Pixels> {
        self.pending_pan.get().unwrap_or(self.pan) - self.limits
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.pending_pan.set(Some(offset + self.limits));
    }
}
