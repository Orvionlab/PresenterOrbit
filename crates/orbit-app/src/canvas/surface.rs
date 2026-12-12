use super::{
    geometry::{self, Point},
    view::SlideCanvas,
};
use gpui::{
    div, prelude::*, px, AnyElement, App, Bounds, Element, ElementId, Entity, GlobalElementId,
    Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollEvent, Window,
};
use orbit_ui::ActiveTheme;

pub(super) const RULER_TOP: f32 = 18.;
pub(super) const RULER_LEFT: f32 = 24.;
pub(super) const TICK_WIDTH: f32 = 2.;

/// True when `p`, relative to the surface, lies under a ruler.
fn on_ruler(p: Point) -> bool {
    p.y < RULER_TOP || p.x < RULER_LEFT
}

/// Both canvas and miniature use slide-relative geometry and the same cached images.
pub(super) fn slide_planes(view: &SlideCanvas, selector: &'static str) -> impl IntoElement {
    let layers = div().relative().size_full().overflow_hidden();
    if !view.planes {
        return layers.child(view.frames[0].clone());
    }
    let slide = view.view.slide;
    let transform = view.plane_transform();
    layers.children((1..4).map(|index| {
        let (position, scale) = if let Some((original, current)) = transform.filter(|_| index == 2)
        {
            let scale = Point::new(
                current.width / original.width,
                current.height / original.height,
            );
            let position = Point::new(
                (current.x - original.x * scale.x) / slide.x,
                (current.y - original.y * scale.y) / slide.y,
            );
            (position, scale)
        } else {
            (Point::default(), Point::new(1., 1.))
        };
        div()
            .absolute()
            .debug_selector(move || format!("{selector}-{index}"))
            .left(gpui::relative(position.x))
            .top(gpui::relative(position.y))
            .w(gpui::relative(scale.x))
            .h(gpui::relative(scale.y))
            .child(view.frames[index].clone())
    }))
}

/// One hit-test surface; content remains FrameView bitmaps, never per-object UI renderers.
pub struct Surface {
    owner: Entity<SlideCanvas>,
    inner: Option<AnyElement>,
}
impl Surface {
    pub fn new(owner: Entity<SlideCanvas>) -> Self {
        Self { owner, inner: None }
    }
}
impl IntoElement for Surface {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for Surface {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;
    fn id(&self) -> Option<ElementId> {
        Some("slide-canvas-surface".into())
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let view = self.owner.read(cx);
        let theme = *cx.theme();
        let origin = view.view.origin();
        let zoom = view.view.zoom;
        let slide = view.view.slide;
        let matte = view.document.as_ref().and_then(|_| {
            orbit_host::native_compositor::opaque_canvas_matte(&view.slide, view.render_kind())
        });
        let checkerboard = view.tools.checkerboard && matte.is_none();
        let mut content = div()
            .absolute()
            .debug_selector(|| "canvas-slide-bounds".into())
            .left(px(origin.x))
            .top(px(origin.y))
            .w(px(slide.x * zoom))
            .h(px(slide.y * zoom))
            .overflow_hidden()
            .bg(if checkerboard {
                theme.colors.preview_matte_bg
            } else {
                theme.colors.canvas_transparent_bg
            })
            .when_some(matte, |content, color| {
                content.bg(orbit_ui::color::opaque_rgb24(color))
            })
            .when(checkerboard, |content| {
                use super::content_document::DocumentKind;
                let id = match view.kind {
                    DocumentKind::Mask => "mask-canvas",
                    DocumentKind::Stage => "stage-canvas",
                    _ => "slide-canvas",
                };
                content.child(crate::media::transparency_background(id, cx))
            });
        content = content.child(slide_planes(view, "canvas-plane"));
        content = content.children(super::guides::overlay(view, cx));
        let mut root = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme.colors.canvas_bg)
            .child(content);
        for (index, layer) in view.slide["layers"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if view.selected != Some(index)
                && view.is_layer_selected(index)
                && layer["hidden"] != true
            {
                let bounds = view.selection_view_bounds(index);
                root = root.child(
                    div()
                        .absolute()
                        .debug_selector(move || format!("canvas-additional-selection-{index}"))
                        .left(px(bounds.x))
                        .top(px(bounds.y))
                        .w(px(bounds.width))
                        .h(px(bounds.height))
                        .border_2()
                        .border_color(theme.colors.selected),
                );
            }
        }
        if let Some(index) = view.selected.filter(|index| {
            view.slide["layers"]
                .as_array()
                .is_some_and(|layers| *index < layers.len() && layers[*index]["hidden"] != true)
        }) {
            let bounds = view.selection_view_bounds(index);
            root = root.child(
                div()
                    .absolute()
                    .debug_selector(|| "canvas-selected-bounds".into())
                    .left(px(bounds.x))
                    .top(px(bounds.y))
                    .w(px(bounds.width))
                    .h(px(bounds.height))
                    .child(
                        div()
                            .absolute()
                            .left(px(-1.))
                            .right(px(-1.))
                            .top(px(-1.))
                            .bottom(px(-1.))
                            .border_2()
                            .border_color(theme.colors.selected),
                    ),
            );
            root = root.children(super::guides::slide_overlay(view, cx));
            for handle in geometry::HANDLES
                .into_iter()
                .filter(|_| !view.has_multiple_layers_selected())
            {
                let p = bounds.handle(handle);
                root = root.child(
                    div()
                        .absolute()
                        .left(px(p.x - 4.))
                        .top(px(p.y - 4.))
                        .size(px(8.))
                        .bg(theme.colors.panel_bg)
                        .border_1()
                        .border_color(theme.colors.selected),
                );
            }
        }
        if let Some((position, _, _)) = view.radius_handle() {
            root = root.child(
                div()
                    .absolute()
                    .debug_selector(|| "canvas-radius-handle".into())
                    .left(px(position.x - 4.))
                    .top(px(position.y - 4.))
                    .size(px(8.))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.colors.panel_bg)
                    .bg(theme.colors.accent),
            );
            if let Some(roundness) = view.gesture.roundness() {
                let metrics = theme.metrics;
                let percentage = (roundness * 100.).round() as u32;
                let width = metrics.font_xs * 4.;
                let height = metrics.font_xs + metrics.space_xs * 2.;
                let gap = px(4.) + metrics.space_xs;
                let visible_left = px(if view.editor.guides_hidden {
                    0.
                } else {
                    RULER_LEFT
                });
                let left = (px(position.x) - width / 2.).clamp(
                    visible_left,
                    (px(view.view.viewport.x) - width).max(visible_left),
                );
                let above = px(position.y) - gap - height;
                let visible_top = if view.editor.guides_hidden {
                    0.
                } else {
                    RULER_TOP
                };
                let top = if above >= px(visible_top) {
                    above
                } else {
                    px(position.y) + gap
                };
                root = root.child(
                    div()
                        .absolute()
                        .debug_selector(move || format!("canvas-radius-value-{percentage}"))
                        .left(left)
                        .top(top)
                        .w(width)
                        .h(height)
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(metrics.radius_sm)
                        .bg(theme.colors.popover_bg)
                        .text_color(theme.colors.text)
                        .text_size(metrics.font_xs)
                        .child(format!("{percentage}%")),
                );
            }
        }
        let mut paths = Vec::new();
        if view.editor.pen.len() > 1 {
            paths.push(
                view.editor
                    .pen
                    .iter()
                    .map(|point| view.view.to_view(*point))
                    .collect(),
            );
        }
        let preview = view
            .editor
            .pen
            .last()
            .copied()
            .zip(view.editor.pen_preview)
            .map(|(start, end)| (view.view.to_view(start), view.view.to_view(end)));
        if view.editor.tab == "object" {
            if let Some(index) = view
                .selected
                .filter(|index| view.slide["layers"][*index]["hidden"] != true)
            {
                let layer = &view.slide["layers"][index];
                let bounds = geometry::layer_bounds(layer, slide);
                let local = layer["pathCoordinateSpace"] == "local";
                for point in layer["pathPoints"].as_array().into_iter().flatten() {
                    let to_view = |point: &serde_json::Value| {
                        let (x, y) = (point["x"].as_f64()?, point["y"].as_f64()?);
                        Some(view.view.to_view(Point::new(
                            x as f32 + if local { bounds.x } else { 0. },
                            y as f32 + if local { bounds.y } else { 0. },
                        )))
                    };
                    if let Some(node) = to_view(point) {
                        root = root.child(
                            div()
                                .absolute()
                                .left(px(node.x - 3.))
                                .top(px(node.y - 3.))
                                .size(px(6.))
                                .bg(theme.colors.accent),
                        );
                        for key in ["q0", "q1"] {
                            if let Some(control) = to_view(&point[key]) {
                                paths.push(vec![node, control]);
                                root = root.child(
                                    div()
                                        .absolute()
                                        .left(px(control.x - 3.))
                                        .top(px(control.y - 3.))
                                        .size(px(6.))
                                        .border_1()
                                        .border_color(theme.colors.accent)
                                        .bg(theme.colors.panel_bg),
                                );
                            }
                        }
                    }
                }
            }
        }
        for point in &view.editor.pen {
            let p = view.view.to_view(*point);
            root = root.child(
                div()
                    .absolute()
                    .left(px(p.x - 3.))
                    .top(px(p.y - 3.))
                    .size(px(6.))
                    .bg(theme.colors.accent),
            );
        }
        let color = theme.colors.accent;
        root = root.child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    for points in paths {
                        let mut builder = gpui::PathBuilder::stroke(px(1.));
                        for (index, point) in points.into_iter().enumerate() {
                            let point = gpui::point(
                                bounds.origin.x + px(point.x),
                                bounds.origin.y + px(point.y),
                            );
                            if index == 0 {
                                builder.move_to(point);
                            } else {
                                builder.line_to(point);
                            }
                        }
                        if let Ok(path) = builder.build() {
                            window.paint_path(path, color);
                        }
                    }
                    if let Some((start, end)) = preview {
                        let delta = end.minus(start);
                        let length = delta.x.hypot(delta.y);
                        let at = |distance: f32| {
                            let t = distance / length;
                            gpui::point(
                                bounds.origin.x + px(start.x + delta.x * t),
                                bounds.origin.y + px(start.y + delta.y * t),
                            )
                        };
                        let mut builder = gpui::PathBuilder::stroke(px(1.));
                        let mut distance = 0.;
                        while distance < length {
                            builder.move_to(at(distance));
                            builder.line_to(at((distance + 3.).min(length)));
                            distance += 6.;
                        }
                        if length > 0. {
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, color);
                            }
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        );
        // Ruler units are slide coordinates; tick/handle sizes stay in logical pixels.
        if !view.editor.guides_hidden {
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(RULER_TOP))
                    .bg(theme.ruler_background()),
            );
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .bottom_0()
                    .w(px(RULER_LEFT))
                    .bg(theme.ruler_background()),
            );
            let minor_step = [10., 20., 50., 100., 200., 500., 1000.]
                .into_iter()
                .find(|step| *step * zoom >= 5.)
                .unwrap_or(1000.);
            let first = view.view.to_slide(Point::new(RULER_LEFT, RULER_TOP));
            let last = view.view.to_slide(view.view.viewport);
            for (horizontal, start, end) in [(true, first.x, last.x), (false, first.y, last.y)] {
                let subdivisions = if minor_step * zoom >= 10. { 5 } else { 10 };
                let mut mark = (start / minor_step).ceil() as i32;
                while mark as f32 * minor_step <= end {
                    let tick = mark as f32 * minor_step;
                    let p = view.view.to_view(Point::new(tick, tick));
                    let major = mark % subdivisions == 0;
                    if major {
                        let label = div()
                            .absolute()
                            .text_size(px(9.))
                            .text_color(theme.colors.text_muted)
                            .child(format!("{}", geometry::round(tick)));
                        root = root.child(if horizontal {
                            label.left(px(p.x + 2.)).top(px(1.))
                        } else {
                            label.left(px(1.)).top(px(p.y + 2.))
                        });
                    }
                    let length = if major { 6. } else { 3. };
                    let tick = div()
                        .absolute()
                        .bg(if major {
                            theme.colors.text_muted
                        } else {
                            theme.colors.text_subtle
                        })
                        .when(!major, |tick| {
                            tick.debug_selector(|| "canvas-ruler-minor-tick".into())
                        });
                    root = root.child(if horizontal {
                        tick.left(px(p.x))
                            .top(px(RULER_TOP - length))
                            .w(px(TICK_WIDTH))
                            .h(px(length))
                    } else {
                        tick.left(px(RULER_LEFT - length))
                            .top(px(p.y))
                            .w(px(length))
                            .h(px(TICK_WIDTH))
                    });
                    mark += 1;
                }
            }
        }
        let mut inner = root.into_any_element();
        let layout = inner.request_layout(window, cx);
        self.inner = Some(inner);
        (layout, ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        self.owner.update(cx, |view, cx| {
            view.layout(
                Point::new(bounds.size.width.into(), bounds.size.height.into()),
                Point::new(bounds.origin.x.into(), bounds.origin.y.into()),
                window.scale_factor(),
                cx,
            )
        });
        self.inner.as_mut().unwrap().prepaint(window, cx);
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner.as_mut().unwrap().paint(window, cx);
        let view = self.owner.read(cx);
        if let Some(cursor) = view.drag_cursor() {
            window.set_window_cursor_style(cursor);
        } else {
            let mouse = window.mouse_position();
            let point = Point::new(mouse.x.into(), mouse.y.into()).minus(view.origin);
            if view.editor.guides_hidden || !on_ruler(point) {
                if let Some(cursor) = view.handle_cursor(point) {
                    window.set_cursor_style(cursor, hitbox);
                }
            }
        }
        let owner = self.owner.clone();
        let hit = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase.bubble() && hit.is_hovered(window) {
                let capture = owner.update(cx, |view, cx| {
                    let p = Point::new(event.position.x.into(), event.position.y.into())
                        .minus(view.origin);
                    if !view.editor.guides_hidden && on_ruler(p) {
                        return true;
                    }
                    if event.button == gpui::MouseButton::Left
                        && event.click_count == 2
                        && view.begin_object_text(p, window, cx)
                    {
                        cx.stop_propagation();
                        return false;
                    }
                    view.down(p, event.button, event.modifiers, window, cx)
                });
                if capture {
                    window.capture_pointer(hit.id);
                    cx.stop_propagation();
                }
            }
        });
        let owner = self.owner.clone();
        let hit = hitbox.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase.capture() {
                let pointer = (hit.bounds.contains(&event.position) && hit.is_hovered(window))
                    .then_some(event.position);
                owner.update(cx, |view, cx| {
                    if view.canvas_pointer != pointer {
                        view.canvas_pointer = pointer;
                        cx.notify();
                    }
                });
            }
            if phase.bubble() && hit.is_hovered(window) {
                owner.update(cx, |view, cx| {
                    let p = Point::new(event.position.x.into(), event.position.y.into())
                        .minus(view.origin);
                    view.motion(p, cx);
                });
            }
        });
        let owner = self.owner.clone();
        window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
            if phase.capture() {
                owner.update(cx, |view, cx| {
                    if view.canvas_pointer.take().is_some() {
                        cx.notify();
                    }
                });
            }
        });
        let owner = self.owner.clone();
        let hit = hitbox.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase.bubble()
                && hit.is_hovered(window)
                && matches!(
                    event.button,
                    gpui::MouseButton::Left | gpui::MouseButton::Middle
                )
            {
                owner.update(cx, |view, cx| {
                    let p = Point::new(event.position.x.into(), event.position.y.into())
                        .minus(view.origin);
                    view.up(p, cx);
                });
                window.release_pointer();
            }
        });
        let owner = self.owner.clone();
        let hit = hitbox.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase.bubble() && hit.is_hovered(window) {
                let delta = event.delta.pixel_delta(px(20.));
                owner.update(cx, |view, cx| {
                    view.wheel(
                        Point::new(delta.x.into(), delta.y.into()),
                        event.modifiers.control || event.modifiers.platform,
                        cx,
                    )
                });
                cx.stop_propagation();
            }
        });
    }
}
