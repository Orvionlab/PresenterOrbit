use std::{cell::Cell, rc::Rc};

use gpui::{px, App, Bounds, Pixels, Point, Size};
use orbit_ui::{
    controls::{Scrollbar, ScrollbarHandle, ScrollbarMode},
    ActiveTheme,
};

use super::geometry::{CanvasView, Point as CanvasPoint};

#[derive(Clone, Default)]
pub(super) struct CanvasScrollbars(Rc<Cell<Option<Point<Pixels>>>>);

impl CanvasScrollbars {
    pub fn render(&self, view: CanvasView, inset: Point<Pixels>, cx: &App) -> Scrollbar {
        let metrics = cx.theme().metrics;
        let colors = cx.theme().colors;
        let limits = view.pan_limits();
        let handle = CanvasScrollHandle {
            viewport: gpui::size(
                (px(view.viewport.x) - inset.x).max(px(0.)),
                (px(view.viewport.y) - inset.y).max(px(0.)),
            ),
            limits: gpui::point(px(limits.x), px(limits.y)),
            pan: gpui::point(px(view.pan.x), px(view.pan.y)),
            pending_pan: self.0.clone(),
        };
        Scrollbar::new(&handle)
            .id("canvas-scrollbars")
            .viewport_from_layout()
            .mode(ScrollbarMode::Always)
            .styles(|styles| {
                styles
                    .track(|track| track.width(metrics.space_md).bg(colors.panel_bg.into()))
                    .thumb(|thumb| {
                        thumb
                            .bg(colors.text_subtle)
                            .width(metrics.space_sm)
                            .inset(metrics.space_2xs)
                            .min_length(metrics.control_height)
                    })
                    .thumb_hover(|thumb| thumb.bg(colors.text_muted).width(metrics.space_sm))
                    .thumb_active(|thumb| thumb.bg(colors.text).width(metrics.space_sm))
            })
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
