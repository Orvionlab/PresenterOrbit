use std::{cmp::Ordering, ops::Range, rc::Rc};

use gpui::{
    anchored, deferred, div, prelude::*, px, relative, Anchor, AnyElement, App, Bounds, Context,
    ElementId, Entity, FocusHandle, MouseButton, Pixels, Point, Render, Role, ScrollHandle,
    SharedString, Subscription, Window,
};

use gpui_base::{Align, Button, Placement, Positioner};

use super::{child_id, Handler, Scrollbar};
use crate::{icon, ActiveTheme};

const MENU_WIDTH: Pixels = px(224.);
const ICON_COLUMN: Pixels = px(38.);
/// The vertical separator's offset inside the icon column.
const SEPARATOR_OFFSET: Pixels = px(31.);
const WINDOW_MARGIN: Pixels = px(8.);

pub struct MenuItem {
    label: SharedString,
    icon: Option<SharedString>,
    label_icon: Option<SharedString>,
    icon_element: Option<AnyElement>,
    checked: bool,
    meta: Option<SharedString>,
    disabled: bool,
    on_click: Option<Handler<()>>,
    content: Option<AnyElement>,
    reorder: Option<Reorder>,
}

/// The position of a row among the rows it can swap places with, and what moves the first position to the second.
type Reorder = (usize, Rc<dyn Fn(usize, usize, &mut App)>);

struct MenuDrag {
    index: usize,
    label: SharedString,
}

struct MenuDragPreview(SharedString);

impl Render for MenuDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px(theme.metrics.space_sm)
            .py(theme.metrics.space_2xs)
            .bg(theme.colors.popover_bg)
            .text_color(theme.colors.text)
            .text_size(theme.metrics.font_sm)
            .child(self.0.clone())
    }
}

/// A dragged row takes the place of the row it is dropped on; a line shows the side it lands on.
fn reorder_row(row: Button, label: SharedString, reorder: Option<Reorder>, cx: &App) -> Button {
    let Some((index, move_to)) = reorder else {
        return row;
    };
    let line = cx.theme().colors.accent;
    row.on_drag(MenuDrag { index, label }, |drag, _, _, cx| {
        let label = drag.label.clone();
        cx.new(|_| MenuDragPreview(label))
    })
    .drag_over::<MenuDrag>(move |style, drag, _, _| {
        let style = style.border_color(line);
        match drag.index.cmp(&index) {
            Ordering::Greater => style.border_t_2(),
            Ordering::Less => style.border_b_2(),
            Ordering::Equal => style,
        }
    })
    .on_drop::<MenuDrag>(move |drag, _, cx| {
        cx.stop_propagation();
        if drag.index != index {
            move_to(drag.index, index, cx);
        }
    })
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            label_icon: None,
            icon_element: None,
            checked: false,
            meta: None,
            disabled: false,
            on_click: None,
            content: None,
            reorder: None,
        }
    }

    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(name.into());
        self
    }

    /// Place the icon beside the label, leaving the marker column free for a check.
    pub fn label_icon(mut self, name: impl Into<SharedString>) -> Self {
        self.label_icon = Some(name.into());
        self
    }

    fn render_label_icon(&self, cx: &App) -> Option<gpui::Div> {
        let theme = cx.theme();
        self.label_icon.as_ref().map(|name| {
            div()
                .flex_none()
                .mr(theme.metrics.space_sm)
                .child(icon(name).text_color(if self.disabled {
                    theme.colors.disabled_text
                } else {
                    theme.colors.text
                }))
        })
    }

    pub fn icon_element(mut self, icon: impl IntoElement) -> Self {
        self.icon_element = Some(icon.into_any_element());
        self
    }

    fn marker(&mut self, color: gpui::Rgba) -> Option<AnyElement> {
        if self.checked {
            return Some(checkmark(color).into_any_element());
        }
        self.icon_element.take().or_else(|| {
            self.icon
                .as_ref()
                .map(|name| icon(name).text_color(color).into_any_element())
        })
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Secondary text at the end of the row, such as a shortcut.
    pub fn meta(mut self, meta: impl Into<SharedString>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Rich row content, retaining the label for accessibility and the normal menu action.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    pub fn on_click(mut self, handler: impl Fn((), &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

pub enum MenuEntry {
    Header(SharedString),
    Control {
        label: SharedString,
        control: AnyElement,
    },
    Item(MenuItem),
    Submenu {
        label: SharedString,
        disabled: bool,
        entries: Vec<MenuEntry>,
    },
    SelectableSubmenu {
        item: MenuItem,
        entries: Vec<MenuEntry>,
    },
    Separator,
}

impl MenuEntry {
    /// Let the row be dragged to the place of another row that has a position in the same menu.
    pub fn reorder(
        mut self,
        index: usize,
        move_to: impl Fn(usize, usize, &mut App) + 'static,
    ) -> Self {
        if let Self::Item(item) | Self::SelectableSubmenu { item, .. } = &mut self {
            item.reorder = Some((index, Rc::new(move_to)));
        }
        self
    }
}

impl From<MenuItem> for MenuEntry {
    fn from(item: MenuItem) -> Self {
        Self::Item(item)
    }
}

fn fit_menu_x(x: Pixels, width: Pixels, viewport_width: Pixels, edge: Pixels) -> Pixels {
    x.max(edge).min((viewport_width - width - edge).max(edge))
}

/// Whether the submenu at `path` is open. Opening one replaces its siblings and their descendants.
fn path_is_open(open: &[usize], path: &[usize]) -> bool {
    open.starts_with(path)
}

struct MenuContext {
    open_path: Entity<Vec<usize>>,
    close: Handler<()>,
    viewport_width: Pixels,
    edge: Pixels,
    max_height: Pixels,
    submenu_width: Pixels,
}

struct MenuFocus {
    focus: FocusHandle,
    close: Handler<()>,
    _activation: Subscription,
}

/// One context menu at a window position. The owner keeps whether it exists and closes it in `on_close`.
#[derive(IntoElement)]
pub struct ContextMenu {
    id: ElementId,
    position: Point<Pixels>,
    trigger: Option<Bounds<Pixels>>,
    entries: Vec<MenuEntry>,
    width: Pixels,
    submenu_width: Option<Pixels>,
    max_height: Option<Pixels>,
    on_close: Handler<()>,
}

impl ContextMenu {
    pub fn new(
        id: impl Into<ElementId>,
        position: Point<Pixels>,
        entries: Vec<MenuEntry>,
        on_close: impl Fn((), &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            position,
            trigger: None,
            entries,
            width: MENU_WIDTH,
            submenu_width: None,
            max_height: None,
            on_close: Rc::new(on_close),
        }
    }

    /// A wider menu, such as the application menus that show a shortcut column.
    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    /// Keep a trigger visible by opening on the other side when there is too little space below it.
    pub fn attached_to(mut self, bounds: Bounds<Pixels>) -> Self {
        self.position = bounds.bottom_left();
        self.trigger = Some(bounds);
        self
    }

    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }

    pub fn submenu_width(mut self, width: Pixels) -> Self {
        self.submenu_width = Some(width);
        self
    }
}

fn row_base(id: ElementId, disabled: bool, cx: &App) -> Button {
    let theme = *cx.theme();
    Button::new(id)
        .role(Role::MenuItem)
        .disabled(disabled)
        .relative()
        .flex_none()
        .justify_start()
        .min_h(theme.metrics.control_height_compact)
        .pr(theme.metrics.space_sm)
        .text_size(theme.metrics.font_sm)
        .line_height(relative(1.25))
        .text_color(if disabled {
            theme.colors.disabled_text
        } else {
            theme.colors.text
        })
        .when(!disabled, |this| {
            this.cursor_pointer().hover(|style| {
                style
                    .bg(theme.colors.accent_hover)
                    .text_color(theme.colors.accent_text)
            })
        })
}

pub(super) fn checkmark(color: gpui::Rgba) -> gpui::Svg {
    // GPUI only paints SVGs with an explicit foreground color.
    icon("check").text_color(color)
}

pub(super) fn icon_column() -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(ICON_COLUMN)
        .pr(ICON_COLUMN - SEPARATOR_OFFSET)
}

pub(super) fn column_rule(cx: &App) -> gpui::Div {
    let theme = cx.theme();
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(SEPARATOR_OFFSET)
        .w(px(1.))
        .bg(theme.colors.menu_separator)
}

pub(super) fn group_rule(cx: &App) -> gpui::Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .h(px(1.))
        .ml(SEPARATOR_OFFSET)
        .my(theme.metrics.space_2xs)
        .bg(theme.colors.menu_separator)
}

fn row_label(label: SharedString) -> gpui::Div {
    div()
        .debug_selector({
            let label = label.clone();
            move || format!("menu-label-{label}")
        })
        .flex_1()
        .min_w_0()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(label)
}

#[derive(IntoElement)]
struct MenuPanel {
    id: ElementId,
    width: Pixels,
    max_height: Pixels,
    entries: Vec<AnyElement>,
    focus: Option<(FocusHandle, Handler<()>)>,
}

impl RenderOnce for MenuPanel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let MenuPanel {
            id,
            width,
            max_height,
            entries,
            focus,
        } = self;
        let theme = *cx.theme();
        let max_rows_height = max_height - px(8.);
        let scroll = window
            .use_keyed_state(child_id(&id, "scroll"), cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let estimated_height = theme.metrics.control_height_compact * entries.len() as f32;
        let reserve_scrollbar = estimated_height > max_rows_height;
        div()
            .id(id)
            .role(Role::Menu)
            .when_some(focus, |menu, (focus, close)| {
                menu.track_focus(&focus)
                    .on_key_down(move |event, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            close((), window, cx);
                        }
                    })
            })
            .occlude()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(width)
            .py(px(3.))
            .border_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.popover_bg)
            .text_color(theme.colors.text)
            .shadow(theme.shadow_soft())
            .child(column_rule(cx))
            .child(
                div()
                    .id("menu-rows")
                    .flex()
                    .flex_col()
                    .flex_none()
                    .min_h_0()
                    .max_h(max_rows_height)
                    .track_scroll(&scroll)
                    .when(reserve_scrollbar, |rows| {
                        rows.pr(theme.metrics.scrollbar_width())
                    })
                    .overflow_y_scroll()
                    .children(entries),
            )
            .child(Scrollbar::vertical("context-menu-scroll", &scroll))
    }
}

fn render_entries(
    id: &ElementId,
    entries: Vec<MenuEntry>,
    path: &[usize],
    menu: Range<Pixels>,
    occupied: Range<Pixels>,
    context: &Rc<MenuContext>,
    cx: &App,
) -> Vec<gpui::AnyElement> {
    let theme = *cx.theme();
    let open = context.open_path.read(cx).clone();
    entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let row_id = child_id(id, index.to_string());
            let mut row_path = path.to_vec();
            row_path.push(index);
            match entry {
                MenuEntry::Control { label, control } => {
                    let open_path = context.open_path.clone();
                    let parent = path.to_vec();
                    div()
                        .id(row_id)
                        .debug_selector({
                            let label = label.clone();
                            move || format!("menu-control-{label}")
                        })
                        .flex()
                        .items_center()
                        .flex_none()
                        .min_h(theme.metrics.control_height_compact)
                        .pr(theme.metrics.space_sm)
                        .text_size(theme.metrics.font_sm)
                        .on_hover(move |hovered, _, cx| {
                            if *hovered && *open_path.read(cx) != parent {
                                open_path.update(cx, |open, cx| {
                                    *open = parent.clone();
                                    cx.notify();
                                });
                            }
                        })
                        .child(icon_column())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(theme.metrics.space_sm)
                                .child(label)
                                .child(control),
                        )
                        .into_any_element()
                }
                MenuEntry::Header(label) => div()
                    .debug_selector({
                        let label = label.clone();
                        move || format!("menu-header-{label}")
                    })
                    .flex_none()
                    .pl(ICON_COLUMN)
                    .pr(theme.metrics.space_sm)
                    .min_h(theme.metrics.header_height)
                    .flex()
                    .items_center()
                    .text_size(theme.metrics.font_sm)
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme.colors.text_muted)
                    .child(label)
                    .into_any_element(),
                MenuEntry::Separator => group_rule(cx).into_any_element(),
                MenuEntry::Item(mut item) => {
                    let label = item.label.clone();
                    let (open_path, parent) = (context.open_path.clone(), path.to_vec());
                    let row_text = if item.disabled {
                        theme.colors.disabled_text
                    } else {
                        theme.colors.text
                    };
                    let close = context.close.clone();
                    let marker = item.marker(row_text);
                    let label_icon = item.render_label_icon(cx);
                    let body = match item.content {
                        Some(content) => div()
                            .flex()
                            .w_full()
                            .items_center()
                            .child(icon_column().children(marker))
                            .child(div().flex_1().min_w_0().child(content))
                            .into_any_element(),
                        None => div()
                            .flex()
                            .w_full()
                            .items_center()
                            .child(icon_column().children(marker))
                            .children(label_icon)
                            .child(row_label(item.label))
                            .when_some(item.meta, |row, meta| {
                                row.child(div().flex_none().text_xs().child(meta))
                            })
                            .into_any_element(),
                    };
                    reorder_row(
                        row_base(row_id, item.disabled, cx),
                        label.clone(),
                        item.reorder,
                        cx,
                    )
                    .accessibility_label(label.clone())
                    .debug_selector(move || format!("menu-item-{label}"))
                    .on_hover(move |hovered, _, cx| {
                        if *hovered {
                            open_path.update(cx, |open, cx| {
                                if *open != parent {
                                    *open = parent.clone();
                                    cx.notify();
                                }
                            });
                        }
                    })
                    .when(!item.disabled, |this| {
                        let on_click = item.on_click;
                        this.on_click(move |_, window, cx| {
                            close((), window, cx);
                            if let Some(handler) = &on_click {
                                handler((), window, cx);
                            }
                        })
                    })
                    .child(body)
                    .into_any_element()
                }
                entry @ (MenuEntry::Submenu { .. } | MenuEntry::SelectableSubmenu { .. }) => {
                    let (mut item, entries) = match entry {
                        MenuEntry::Submenu {
                            label,
                            disabled,
                            entries,
                        } => (MenuItem::new(label).disabled(disabled), entries),
                        MenuEntry::SelectableSubmenu { item, entries } => (item, entries),
                        _ => unreachable!(),
                    };
                    let marker = item.marker(if item.disabled {
                        theme.colors.disabled_text
                    } else {
                        theme.colors.text
                    });
                    let label_icon = item.render_label_icon(cx);
                    let MenuItem {
                        label,
                        disabled,
                        on_click,
                        reorder,
                        ..
                    } = item;
                    let opened = path_is_open(&open, &row_path);
                    let open_path = context.open_path.clone();
                    let target = row_path.clone();
                    let child = opened.then(|| {
                        let viewport_right = context.viewport_width - context.edge;
                        // Keep deeper menus outside the whole open chain when an outer edge is reachable.
                        let room_left = if menu.start == occupied.start {
                            menu.start - context.edge
                        } else {
                            px(0.)
                        };
                        let room_right = if menu.end == occupied.end {
                            viewport_right - menu.end
                        } else {
                            px(0.)
                        };
                        let (room_left, room_right) =
                            if room_left.max(room_right) >= context.submenu_width / 2. {
                                (room_left, room_right)
                            } else {
                                (menu.start - context.edge, viewport_right - menu.end)
                            };
                        let opens_left =
                            room_right < context.submenu_width && room_left > room_right;
                        let room = if opens_left { room_left } else { room_right };
                        let width = context.submenu_width.min(room.max(px(1.)));
                        let next = if opens_left {
                            menu.start - width..menu.start
                        } else {
                            menu.end..menu.end + width
                        };
                        let occupied = occupied.start.min(next.start)..occupied.end.max(next.end);
                        let inner = render_entries(
                            &row_id, entries, &row_path, next, occupied, context, cx,
                        );
                        div()
                            .absolute()
                            .top_0()
                            .when(opens_left, |this| this.left(px(-1.)))
                            .when(!opens_left, |this| this.right(px(-1.)))
                            .child(
                                deferred(
                                    anchored()
                                        .anchor(if opens_left {
                                            Anchor::TopRight
                                        } else {
                                            Anchor::TopLeft
                                        })
                                        .snap_to_window_with_margin(WINDOW_MARGIN)
                                        .child(MenuPanel {
                                            id: child_id(&row_id, "menu"),
                                            width,
                                            max_height: context.max_height,
                                            entries: inner,
                                            focus: None,
                                        }),
                                )
                                .priority(gpui_base::POPUP_PRIORITY + row_path.len()),
                            )
                    });
                    let click_path = open_path.clone();
                    let click_target = target.clone();
                    let close = context.close.clone();
                    reorder_row(row_base(row_id, disabled, cx), label.clone(), reorder, cx)
                        .debug_selector({
                            let label = label.clone();
                            move || format!("menu-item-{label}")
                        })
                        .when(!disabled, |this| {
                            this.on_click(move |_, window, cx| {
                                if let Some(handler) = &on_click {
                                    close((), window, cx);
                                    handler((), window, cx);
                                    return;
                                }
                                click_path.update(cx, |open, cx| {
                                    *open = click_target.clone();
                                    cx.notify();
                                });
                            })
                            .on_hover(move |hovered, _, cx| {
                                if *hovered && !cx.has_active_drag() {
                                    open_path.update(cx, |open, cx| {
                                        if !open.starts_with(&target) {
                                            *open = target.clone();
                                            cx.notify();
                                        }
                                    });
                                }
                            })
                        })
                        .child(icon_column().children(marker))
                        .children(label_icon)
                        .child(row_label(label))
                        .child(icon("chevron-right").text_color(if disabled {
                            theme.colors.disabled_text
                        } else {
                            theme.colors.text
                        }))
                        .children(child)
                        .into_any_element()
                }
            }
        })
        .collect()
}

impl RenderOnce for ContextMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let viewport = window.viewport_size();
        let edge = WINDOW_MARGIN + window.client_inset().unwrap_or_default();
        let max_width = (viewport.width - edge * 2.).max(px(1.));
        let width = self.width.min(max_width);
        let x = fit_menu_x(self.position.x, width, viewport.width, edge);
        let open_path =
            window.use_keyed_state(child_id(&self.id, "open-path"), cx, |_, _| Vec::new());
        let close = self.on_close.clone();
        let focus = window
            .use_keyed_state(child_id(&self.id, "focus"), cx, |window, cx| {
                let activation =
                    cx.observe_window_activation(window, |state: &mut MenuFocus, window, cx| {
                        if !window.is_window_active() {
                            (state.close)((), window, cx);
                        }
                    });
                MenuFocus {
                    focus: cx.focus_handle(),
                    close,
                    _activation: activation,
                }
            })
            .update(cx, |state, _| {
                state.close = self.on_close.clone();
                state.focus.clone()
            });
        if !focus.contains_focused(window, cx) {
            let handle = focus.clone();
            window.defer(cx, move |window, cx| handle.focus(window, cx));
        }
        let context = Rc::new(MenuContext {
            open_path,
            close: self.on_close.clone(),
            viewport_width: viewport.width,
            edge,
            max_height: (viewport.height - edge * 2.).max(px(16.)),
            submenu_width: self.submenu_width.unwrap_or(self.width).min(max_width),
        });
        let menu = x..x + width;
        let entries = render_entries(
            &self.id,
            self.entries,
            &[],
            menu.clone(),
            menu,
            &context,
            cx,
        );
        let (backdrop_close, secondary_close, key_close) = (
            self.on_close.clone(),
            self.on_close.clone(),
            self.on_close.clone(),
        );
        let positioner = self.trigger.map_or_else(
            || Positioner::corner(Anchor::TopLeft, gpui::point(x, self.position.y)),
            |bounds| {
                Positioner::side(bounds)
                    .placement(Placement::Bottom)
                    .align(Align::Start)
                    .offset(cx.theme().metrics.space_2xs)
            },
        );
        deferred(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_0()
                .child(
                    anchored().position(Point::default()).child(
                        div()
                            .id(child_id(&self.id, "backdrop"))
                            .occlude()
                            .w(viewport.width)
                            .h(viewport.height)
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                backdrop_close((), window, cx)
                            })
                            .on_mouse_down(MouseButton::Right, move |_, window, cx| {
                                secondary_close((), window, cx)
                            }),
                    ),
                )
                .child(
                    positioner.margin(WINDOW_MARGIN).child(MenuPanel {
                        id: self.id,
                        width,
                        max_height: self
                            .max_height
                            .map_or(context.max_height, |height| height.min(context.max_height)),
                        entries,
                        focus: Some((focus, key_close)),
                    }),
                ),
        )
        .priority(gpui_base::POPUP_PRIORITY)
    }
}
