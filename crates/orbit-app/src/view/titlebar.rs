use gpui::{
    div, prelude::*, CursorStyle, Decorations, Div, MouseButton, ResizeEdge, Window,
    WindowControlArea,
};
use orbit_ui::{icon, theme::Theme};

// Reserve the native AppKit button cluster at the left of the menu.
pub(crate) const TRAFFIC_LIGHTS_WIDTH: f32 = 72.;
/// AppKit positions the native buttons by their top-left corner.
pub(crate) const TRAFFIC_LIGHT_SIZE: f32 = 14.;

pub(crate) fn integrated(window: &Window) -> bool {
    !window.is_fullscreen()
        && (cfg!(any(target_os = "windows", target_os = "macos"))
            || matches!(window.window_decorations(), Decorations::Client { .. }))
}

/// Fills the free width of a title bar and moves the window.
pub(crate) fn drag_area(window: &Window) -> Div {
    let supported = window.window_controls();
    div().flex_1().map(|area| {
        if cfg!(target_os = "windows") {
            return area.window_control_area(WindowControlArea::Drag);
        }
        area.on_mouse_down(MouseButton::Left, move |event, window, _| {
            if event.click_count == 2 {
                if cfg!(target_os = "macos") {
                    window.titlebar_double_click();
                } else if supported.maximize {
                    window.zoom_window();
                }
            } else {
                window.start_window_move();
            }
        })
        .when(
            !cfg!(target_os = "macos") && supported.window_menu,
            |area| {
                area.on_mouse_down(MouseButton::Right, |event, window, _| {
                    window.show_window_menu(event.position);
                })
            },
        )
    })
}

pub(crate) fn controls(window: &Window, theme: &Theme) -> Div {
    use WindowControlArea::{Close, Drag, Max, Min};

    let supported = window.window_controls();
    let bar = div()
        .flex()
        .flex_1()
        .items_stretch()
        .child(drag_area(window));
    if cfg!(target_os = "macos") {
        return bar;
    }

    let Theme {
        colors, metrics, ..
    } = *theme;
    let maximize = if window.is_maximized() {
        "window-restore"
    } else {
        "window-maximize"
    };
    let buttons = [
        supported.minimize.then_some((Min, "window-minimize")),
        supported.maximize.then_some((Max, maximize)),
        Some((Close, "window-close")),
    ];
    bar.children(buttons.into_iter().flatten().map(|(area, name)| {
        let (hover_bg, hover_text) = if area == Close {
            (colors.danger, colors.accent_text)
        } else {
            (colors.surface_raised_bg, colors.text_strong)
        };
        let button = div()
            .id(("window-control", area as usize))
            .group("window-caption-button")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(metrics.space_lg * 3.)
            .hover(move |style| style.bg(hover_bg))
            .child(
                icon(name)
                    .size(metrics.space_lg)
                    .text_color(colors.text)
                    .group_hover("window-caption-button", move |style| {
                        style.text_color(hover_text)
                    }),
            );
        // Windows handles caption clicks natively, including Snap Layouts and WM_CLOSE.
        if cfg!(target_os = "windows") {
            button.window_control_area(area)
        } else {
            button.on_click(move |_, window, _| match area {
                Min => window.minimize_window(),
                Max => window.zoom_window(),
                Close => window.remove_window(),
                Drag => unreachable!(),
            })
        }
    }))
}

pub(crate) fn resize_handles(window: &Window, theme: &Theme) -> Vec<Div> {
    use CursorStyle::*;
    use ResizeEdge::*;

    let Decorations::Client { tiling } = window.window_decorations() else {
        return Vec::new();
    };
    if window.is_maximized() || window.is_fullscreen() || !window.is_resizable() {
        return Vec::new();
    }
    let edge = theme.metrics.space_xs;
    let corner = theme.metrics.space_sm;
    let handle = |side, cursor| {
        div().absolute().occlude().cursor(cursor).on_mouse_down(
            MouseButton::Left,
            move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(side);
            },
        )
    };
    let mut handles = Vec::new();
    if !tiling.top {
        handles.push(handle(Top, ResizeUpDown).top_0().left_0().w_full().h(edge));
    }
    if !tiling.bottom {
        handles.push(
            handle(Bottom, ResizeUpDown)
                .bottom_0()
                .left_0()
                .w_full()
                .h(edge),
        );
    }
    if !tiling.left {
        handles.push(
            handle(Left, ResizeLeftRight)
                .left_0()
                .top_0()
                .h_full()
                .w(edge),
        );
    }
    if !tiling.right {
        handles.push(
            handle(Right, ResizeLeftRight)
                .right_0()
                .top_0()
                .h_full()
                .w(edge),
        );
    }
    if !tiling.top && !tiling.left {
        handles.push(
            handle(TopLeft, ResizeUpLeftDownRight)
                .top_0()
                .left_0()
                .size(corner),
        );
    }
    if !tiling.top && !tiling.right {
        handles.push(
            handle(TopRight, ResizeUpRightDownLeft)
                .top_0()
                .right_0()
                .size(corner),
        );
    }
    if !tiling.bottom && !tiling.left {
        handles.push(
            handle(BottomLeft, ResizeUpRightDownLeft)
                .bottom_0()
                .left_0()
                .size(corner),
        );
    }
    if !tiling.bottom && !tiling.right {
        handles.push(
            handle(BottomRight, ResizeUpLeftDownRight)
                .bottom_0()
                .right_0()
                .size(corner),
        );
    }
    handles
}
