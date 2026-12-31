use super::*;
use gpui::{point, px, size, Bounds, CursorStyle, DispatchPhase, MouseButton, Pixels, Point};

pub(super) const CROP_SIDES: [&str; 4] = [
    "mediaCropTop",
    "mediaCropRight",
    "mediaCropBottom",
    "mediaCropLeft",
];

/// Pixels cut from the top, right, bottom and left of the picture as it is shown.
type Crop = [f64; 4];

/// The sides that follow the pointer, in the order of `CROP_SIDES`.
type Sides = [bool; 4];

pub(super) struct CropDrag {
    sides: Sides,
    origin: Point<Pixels>,
    /// Picture pixels per window pixel.
    scale: f64,
    picture: (f64, f64),
    initial: Crop,
    current: Crop,
    /// Let go, and shown until the item holds the new values.
    released: bool,
}

/// Keeps at least one pixel of the picture.
fn within([top, right, bottom, left]: Crop, (width, height): (f64, f64)) -> Crop {
    let top = top.clamp(0., height - 1.);
    let left = left.clamp(0., width - 1.);
    [
        top,
        right.clamp(0., width - 1. - left),
        bottom.clamp(0., height - 1. - top),
        left,
    ]
}

impl CropDrag {
    fn follow(&mut self, position: Point<Pixels>) {
        let [top, right, bottom, left] = self.initial;
        let (width, height) = self.picture;
        let moved = |length: Pixels| (f64::from(f32::from(length)) * self.scale).round();
        let (x, y) = (
            moved(position.x - self.origin.x),
            moved(position.y - self.origin.y),
        );
        self.current = if self.sides == [true; 4] {
            let (x, y) = (x.clamp(-left, right), y.clamp(-top, bottom));
            [top + y, right - x, bottom - y, left + x]
        } else {
            let side = |index: usize, value: f64, most: f64| {
                if self.sides[index] {
                    value.clamp(0., most)
                } else {
                    self.initial[index]
                }
            };
            [
                side(0, top + y, height - 1. - bottom),
                side(1, right - x, width - 1. - left),
                side(2, bottom - y, height - 1. - top),
                side(3, left + x, width - 1. - right),
            ]
        };
    }
}

/// The whole picture in its own shape, because the scaling depends on the screen and the crop frame shows what falls
/// outside it.
pub(super) fn whole_picture(mut item: Value) -> Value {
    if !item["mediaScale"].is_null() {
        item["mediaScale"] = json!(orbit_host::video_input_media_scale("fit"));
    }
    if item["mediaCrop"] == true {
        item["mediaCrop"] = json!(false);
        item["mediaAlignment"] = json!("Middle Center");
        if item["mediaRotation"].as_f64().unwrap_or(0.) % 90. != 0. {
            item["mediaRotation"] = json!(0);
        }
    }
    item
}

/// The areas of the frame that take a drag, with the sides they move. Later areas lie on top.
fn grips(frame: Bounds<Pixels>, reach: Pixels) -> Vec<(Bounds<Pixels>, Sides, CursorStyle)> {
    let (left, top, right, bottom) = (frame.left(), frame.top(), frame.right(), frame.bottom());
    let area = |x: Pixels, y: Pixels, to_x: Pixels, to_y: Pixels| {
        Bounds::from_corners(
            point(x - reach, y - reach),
            point(to_x + reach, to_y + reach),
        )
    };
    let grip = |bounds, sides: [u8; 4], cursor| (bounds, sides.map(|side| side == 1), cursor);
    vec![
        (frame, [true; 4], CursorStyle::OpenHand),
        grip(
            area(left, top, right, top),
            [1, 0, 0, 0],
            CursorStyle::ResizeUpDown,
        ),
        grip(
            area(right, top, right, bottom),
            [0, 1, 0, 0],
            CursorStyle::ResizeLeftRight,
        ),
        grip(
            area(left, bottom, right, bottom),
            [0, 0, 1, 0],
            CursorStyle::ResizeUpDown,
        ),
        grip(
            area(left, top, left, bottom),
            [0, 0, 0, 1],
            CursorStyle::ResizeLeftRight,
        ),
        grip(
            area(left, top, left, top),
            [1, 0, 0, 1],
            CursorStyle::ResizeUpLeftDownRight,
        ),
        grip(
            area(right, top, right, top),
            [1, 1, 0, 0],
            CursorStyle::ResizeUpRightDownLeft,
        ),
        grip(
            area(right, bottom, right, bottom),
            [0, 1, 1, 0],
            CursorStyle::ResizeUpLeftDownRight,
        ),
        grip(
            area(left, bottom, left, bottom),
            [0, 0, 1, 1],
            CursorStyle::ResizeUpRightDownLeft,
        ),
    ]
}

impl MediaBin {
    pub(super) fn displayed_crop(&self, item: &Value) -> Crop {
        self.crop_drag.as_ref().map_or_else(
            || CROP_SIDES.map(|side| item[side].as_f64().unwrap_or(0.)),
            |drag| drag.current,
        )
    }

    fn move_crop(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.crop_drag.as_mut().filter(|drag| !drag.released) else {
            return;
        };
        drag.follow(position);
        // The fields are made again with the dragged values.
        for (side, _) in CROP_SIDES
            .iter()
            .zip(drag.sides)
            .filter(|(_, moves)| *moves)
        {
            self.inputs.remove(*side);
        }
        cx.notify();
    }

    fn finish_crop(&mut self, cx: &mut Context<Self>) {
        let blocked = self.edits_blocked();
        let Some(drag) = self.crop_drag.as_mut().filter(|drag| !drag.released) else {
            return;
        };
        cx.notify();
        if blocked || drag.current == drag.initial {
            self.reset_crop_drag();
            return;
        }
        drag.released = true;
        // All sides, because an earlier drag may still be on its way to the workspace.
        let sides = CROP_SIDES
            .into_iter()
            .zip(drag.current.map(|side| json!(side)));
        self.patch_fields(sides.collect(), cx);
    }

    fn reset_crop_drag(&mut self) {
        self.crop_drag = None;
        for side in CROP_SIDES {
            self.inputs.remove(side);
        }
    }

    /// Saving takes a moment, so the frame stays where it was let go until the item has the new values.
    pub(super) fn settle_crop(&mut self, item: &Value) {
        if self.crop_drag.as_ref().is_some_and(|drag| {
            drag.released
                && CROP_SIDES.map(|side| item[side].as_f64().unwrap_or(0.)) == drag.current
        }) {
            self.crop_drag = None;
        }
    }

    /// Another edit or a failed save replaces what was let go.
    pub(super) fn drop_released_crop(&mut self) {
        if self.crop_drag.as_ref().is_some_and(|drag| drag.released) {
            self.reset_crop_drag();
        }
    }

    /// Dims what the crop cuts off and draws a frame whose edges, corners and inside can be dragged.
    pub(super) fn crop_frame(
        &self,
        item: &Value,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        if item["mediaCrop"] != true {
            return None;
        }
        let metadata = &self.inspector_details()?.metadata;
        let mut picture = (metadata["width"].as_f64()?, metadata["height"].as_f64()?);
        if picture.0 < 1. || picture.1 < 1. {
            return None;
        }
        if item["mediaRotation"]
            .as_f64()
            .unwrap_or(0.)
            .rem_euclid(180.)
            == 90.
        {
            picture = (picture.1, picture.0);
        }
        let crop = within(self.displayed_crop(item), picture);
        let theme = *cx.theme();
        let handle = theme.metrics.space_sm;
        let shade = theme.colors.overlay_bg;
        let [dark, light] = orbit_ui::theme::CANVAS_CARET_COLORS;
        let blocked = self.edits_blocked();
        let dragging = self.crop_drag.as_ref().is_some_and(|drag| !drag.released);
        let view = cx.weak_entity();
        Some(
            gpui::canvas(
                move |area, window, _| {
                    let shown = (f64::from(f32::from(area.size.width)) / picture.0)
                        .min(f64::from(f32::from(area.size.height)) / picture.1);
                    let length = |pixels: f64| px((pixels * shown) as f32);
                    let whole = Bounds::centered_at(
                        area.center(),
                        size(length(picture.0), length(picture.1)),
                    );
                    let [top, right, bottom, left] = crop.map(length);
                    let frame = Bounds::from_corners(
                        whole.origin + point(left, top),
                        whole.bottom_right() - point(right, bottom),
                    );
                    let grips = if blocked || shown <= 0. {
                        Vec::new()
                    } else {
                        grips(frame, handle)
                            .into_iter()
                            .map(|(bounds, sides, cursor)| {
                                let behavior = gpui::HitboxBehavior::Normal;
                                (window.insert_hitbox(bounds, behavior), sides, cursor)
                            })
                            .collect()
                    };
                    (area, whole, frame, grips, shown)
                },
                move |_, (area, whole, frame, grips, shown), window, _| {
                    for part in [
                        Bounds::from_corners(whole.origin, point(whole.right(), frame.top())),
                        Bounds::from_corners(
                            point(whole.left(), frame.bottom()),
                            whole.bottom_right(),
                        ),
                        Bounds::from_corners(point(whole.left(), frame.top()), frame.bottom_left()),
                        Bounds::from_corners(
                            frame.top_right(),
                            point(whole.right(), frame.bottom()),
                        ),
                    ] {
                        window.paint_quad(gpui::fill(part, shade));
                    }
                    let solid = gpui::BorderStyle::Solid;
                    // The lines lie around the frame, but stay visible at the edge of the preview.
                    for (width, color) in [(2., dark), (1., light)] {
                        let line = frame.dilate(px(width)).intersect(&area);
                        window.paint_quad(gpui::outline(line, color, solid));
                    }
                    let middle = frame.center() - point(handle / 2., handle / 2.);
                    for x in [frame.left(), middle.x, frame.right() - handle] {
                        for y in [frame.top(), middle.y, frame.bottom() - handle] {
                            if point(x, y) == middle {
                                continue;
                            }
                            let bounds = Bounds::new(point(x, y), size(handle, handle));
                            window.paint_quad(gpui::fill(bounds, dark));
                            window.paint_quad(gpui::outline(bounds, light, solid));
                        }
                    }
                    for (hitbox, _, cursor) in &grips {
                        window.set_cursor_style(*cursor, hitbox);
                    }
                    let (press, follow, release) = (view.clone(), view.clone(), view);
                    window.on_mouse_event(
                        move |event: &gpui::MouseDownEvent, phase, window, cx| {
                            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                                return;
                            }
                            let grip = grips
                                .iter()
                                .rev()
                                .find(|(area, ..)| area.is_hovered(window));
                            let Some((_, sides, _)) = grip else {
                                return;
                            };
                            press
                                .update(cx, |this, cx| {
                                    this.crop_drag = Some(CropDrag {
                                        sides: *sides,
                                        origin: event.position,
                                        scale: 1. / shown,
                                        picture,
                                        initial: crop,
                                        current: crop,
                                        released: false,
                                    });
                                    cx.notify();
                                })
                                .ok();
                        },
                    );
                    if !dragging {
                        return;
                    }
                    window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            follow
                                .update(cx, |this, cx| {
                                    if event.pressed_button == Some(MouseButton::Left) {
                                        this.move_crop(event.position, cx);
                                    } else {
                                        this.finish_crop(cx);
                                    }
                                })
                                .ok();
                        }
                    });
                    window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                            release.update(cx, |this, cx| this.finish_crop(cx)).ok();
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
    }
}
