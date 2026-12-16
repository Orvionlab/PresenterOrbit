use crate::ActiveTheme;
use gpui::{
    div, prelude::*, App, Bounds, Context, Div, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels,
    Point,
};

pub fn thumbnail_selection(offset: Pixels, cx: &App) -> Div {
    let theme = cx.theme();
    let extent = theme.metrics.space_snug;
    div()
        .absolute()
        .top(-extent)
        .bottom(-extent)
        .left(-extent)
        .right(-extent)
        .border(extent - offset)
        .border_color(theme.colors.selected)
}

pub fn paint_selection_box(area: Bounds<Pixels>, window: &mut gpui::Window, cx: &App) {
    let color = cx.theme().colors.text_muted;
    window.paint_quad(gpui::quad(
        area,
        gpui::px(0.),
        color.opacity(0.28),
        gpui::px(1.),
        color.opacity(0.65),
        gpui::BorderStyle::Solid,
    ));
}

#[derive(Clone, Copy)]
pub struct Marquee {
    start: Point<Pixels>,
    area: Option<Bounds<Pixels>>,
}

impl Marquee {
    pub fn new(start: Point<Pixels>) -> Self {
        Self { start, area: None }
    }

    fn update(
        &mut self,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        threshold: Pixels,
    ) -> Option<Bounds<Pixels>> {
        let end = position.clamp(&bounds.origin, &bounds.bottom_right());
        let delta = end - self.start;
        if self.area.is_none() && delta.x.abs().max(delta.y.abs()) < threshold {
            return None;
        }
        self.area = Some(Bounds::from_corners(
            self.start.min(&end),
            self.start.max(&end),
        ));
        self.area
    }

    pub fn overlay<V: 'static>(
        current: Option<Self>,
        cx: &Context<V>,
        state: fn(&mut V) -> &mut Option<Self>,
        select: fn(&mut V, Bounds<Pixels>),
    ) -> impl IntoElement {
        let owner = cx.entity();
        let threshold = cx.theme().metrics.space_xs;
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let drag = current;
                if let Some(area) = drag.and_then(|drag| drag.area) {
                    paint_selection_box(area.intersect(&bounds), window, cx);
                }
                // Listen before the first repaint so a fast drag can finish in one frame.
                let moving = owner.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if !phase.capture()
                        || (drag.is_none() && event.pressed_button != Some(MouseButton::Left))
                    {
                        return;
                    }
                    moving.update(cx, |view, cx| {
                        let Some(drag) = state(view) else { return };
                        if event.pressed_button != Some(MouseButton::Left) {
                            *state(view) = None;
                            cx.notify();
                        } else if let Some(area) = drag.update(event.position, bounds, threshold) {
                            select(view, area);
                            cx.notify();
                            cx.stop_propagation();
                        }
                    });
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && event.button == MouseButton::Left {
                        owner.update(cx, |view, cx| {
                            if let Some(mut drag) = state(view).take() {
                                if let Some(area) = drag.update(event.position, bounds, threshold) {
                                    select(view, area);
                                    cx.stop_propagation();
                                }
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}
