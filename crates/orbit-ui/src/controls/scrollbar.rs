use gpui::{container_query, div, prelude::*, px, ContainerQuery, Pixels, Point, Size};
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
                                .inset(theme.metrics.space_2xs)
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
