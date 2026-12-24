use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, container_query, div, prelude::*, px, ContainerQuery, MouseButton, MouseMoveEvent,
    Pixels, PlatformInput, Point, Size,
};
use gpui_base::{Scrollbar as Track, ScrollbarHandle, ScrollbarMode};

use super::IconButton;
use crate::{ActiveTheme, Translator};

pub struct Scrollbar;

impl Scrollbar {
    pub fn vertical<H: ScrollbarHandle + Clone>(id: &'static str, handle: &H) -> ContainerQuery {
        Self::overlay(id, handle.clone(), true)
    }

    pub fn horizontal<H: ScrollbarHandle + Clone>(id: &'static str, handle: &H) -> ContainerQuery {
        Self::overlay(id, handle.clone(), false)
    }

    /// Scrolls the list while a drag is held near its top or bottom edge. Goes after the tracked content.
    pub fn scroll_on_drag<H: ScrollbarHandle + Clone>(handle: &H) -> impl IntoElement {
        const PIXELS_PER_SECOND: f32 = 600.;
        let handle = handle.clone();
        canvas(
            move |_, window, cx| {
                let offset = handle.offset();
                let state = window
                    .use_keyed_state("scroll-on-drag", cx, |_, _| {
                        Rc::new(Cell::new((offset, None::<Instant>)))
                    })
                    .read(cx)
                    .clone();
                let (last_offset, last_step) = state.replace((offset, None));
                let bounds = handle.viewport_bounds();
                let mouse = window.mouse_position();
                if !cx.has_active_drag() {
                    return;
                }
                let mut speed = 0.;
                if bounds.contains(&mouse) {
                    let edge = cx.theme().metrics.row_height.min(bounds.size.height / 4.);
                    let above = (bounds.top() + edge - mouse.y).max(px(0.));
                    let below = (mouse.y - bounds.bottom() + edge).max(px(0.));
                    speed = (above - below) / edge * PIXELS_PER_SECOND;
                }
                let end = (bounds.size.height - handle.content_size().height).min(px(0.));
                if speed > 0. && offset.y < px(0.) || speed < 0. && offset.y > end {
                    let now = Instant::now();
                    let elapsed = last_step.map_or(Duration::ZERO, |last| {
                        (now - last).min(Duration::from_millis(32))
                    });
                    let y = (offset.y + px(speed * elapsed.as_secs_f32())).clamp(end, px(0.));
                    handle.set_offset(Point::new(offset.x, y));
                    state.set((offset, Some(now)));
                } else if offset == last_offset {
                    return;
                }
                // The rows moved under a pointer that may be still, so the drop target has to follow.
                window.on_next_frame(move |window, cx| {
                    if cx.has_active_drag() {
                        let event = MouseMoveEvent {
                            position: window.mouse_position(),
                            pressed_button: Some(MouseButton::Left),
                            modifiers: window.modifiers(),
                        };
                        window.dispatch_event(PlatformInput::MouseMove(event), cx);
                    }
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0()
    }

    fn overlay<H: ScrollbarHandle + Clone>(
        id: &'static str,
        handle: H,
        vertical: bool,
    ) -> ContainerQuery {
        container_query(move |size, window, cx| {
            let theme = *cx.theme();
            let width = theme.metrics.scrollbar_width();
            let length = if vertical { size.height } else { size.width };
            let range = handle.content_size() - handle.viewport_bounds().size;
            let overflow = if vertical { range.height } else { range.width };
            let mut overlay = div().size_full();
            if overflow <= px(0.) {
                return overlay;
            }
            let arrows = length > width * 2.;

            let scrollbar = if vertical {
                Track::vertical(&handle)
            } else {
                Track::horizontal(&handle)
            };
            let track_length = if arrows { length - width * 2. } else { length };
            // The arrows shorten the track while the scrollable range stays the same.
            let content_length = track_length + overflow;
            let content_size = if vertical {
                Size::new(width, content_length)
            } else {
                Size::new(content_length, width)
            };
            let axis = if vertical { "vertical" } else { "horizontal" };
            let track = scrollbar
                .id(format!("{id}-{axis}"))
                .scroll_size(content_size)
                .viewport_from_layout()
                .mode(ScrollbarMode::Always)
                .styles(|styles| {
                    styles
                        .track(|track| track.width(width).bg(theme.colors.panel_bg.into()))
                        .thumb(|thumb| {
                            thumb
                                .bg(theme.colors.text_subtle)
                                .width(theme.metrics.space_sm)
                                .inset(theme.metrics.space_xs)
                                .min_length(theme.metrics.control_height)
                        })
                        .thumb_hover(|thumb| thumb.bg(theme.colors.text_muted))
                        .thumb_active(|thumb| thumb.bg(theme.colors.text))
                });
            let t = cx.global::<Translator>();
            let view = window.current_view();
            let arrow = |direction: &str, key, step: Pixels| {
                let handle = handle.clone();
                let target = move |current: Point<_>| {
                    let adjusted = |offset: Pixels| (offset + step).clamp(-overflow, px(0.));
                    if vertical {
                        Point::new(current.x, adjusted(current.y))
                    } else {
                        Point::new(adjusted(current.x), current.y)
                    }
                };
                IconButton::new(
                    format!("{id}-{direction}"),
                    format!("chevron-{direction}"),
                    t.t(key),
                )
                .scrollbar_arrow()
                .disabled(target(handle.offset()) == handle.offset())
                .on_click(move |_, _, cx| {
                    handle.set_offset(target(handle.offset()));
                    cx.notify(view);
                })
            };
            let step = theme.metrics.row_height;
            let [(start, start_key), (end, end_key)] = if vertical {
                [("up", "scrollbar.up"), ("down", "scrollbar.down")]
            } else {
                [("left", "scrollbar.left"), ("right", "scrollbar.right")]
            };
            overlay = overlay.child(
                div()
                    .absolute()
                    .flex()
                    .when(vertical, |bar| {
                        bar.right_0().top_0().w(width).h_full().flex_col()
                    })
                    .when(!vertical, |bar| bar.left_0().bottom_0().w_full().h(width))
                    .block_mouse_except_scroll()
                    .bg(theme.colors.panel_bg)
                    .when(arrows, |bar| bar.child(arrow(start, start_key, step)))
                    .child(div().relative().flex_1().size_full().child(track))
                    .when(arrows, |bar| bar.child(arrow(end, end_key, -step))),
            );
            overlay
        })
        .absolute()
        .inset_0()
        .w_auto()
        .h_auto()
    }
}
