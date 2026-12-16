use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

use gpui::{div, prelude::*, Bounds, Context, Div, DragMoveEvent, Pixels, Point, Stateful};
use orbit_ui::ActiveTheme;
use serde_json::Value;

use crate::{gap::closest_tile, media::AssetDrag};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Target {
    Item(String),
    Insert { anchor: String, after: bool },
    End,
}

pub(super) fn asset<'a>(
    drag: &AssetDrag,
    path: &str,
    workspace: &'a impl orbit_host::WorkspaceRead,
    allow_audio: bool,
) -> Option<&'a Value> {
    if path.is_empty() || drag.workspace != path {
        return None;
    }
    workspace["media"].as_array()?.iter().find(|asset| {
        asset["id"] == drag.id
            && match asset["type"].as_str() {
                Some("image" | "video") => true,
                Some("audio") => allow_audio,
                _ => false,
            }
    })
}

#[derive(Clone, Default)]
pub(super) struct List {
    viewport: Rc<Cell<Option<Bounds<Pixels>>>>,
    rows: Rc<RefCell<RowBounds>>,
    vertical: bool,
}

type RowBounds = BTreeMap<usize, (String, Bounds<Pixels>)>;

impl List {
    pub(super) fn new(vertical: bool) -> Self {
        Self {
            vertical,
            ..Self::default()
        }
    }

    pub(super) fn insertion(&self, position: Point<Pixels>) -> Option<(String, bool)> {
        let viewport = self.viewport.get()?;
        if !viewport.contains(&position) {
            return None;
        }
        let rows = self.rows.borrow();
        let (index, bounds) = closest_tile(
            position,
            rows.iter()
                .filter(|(_, (_, bounds))| bounds.intersects(&viewport))
                .map(|(index, (_, bounds))| (*index, *bounds)),
        )?;
        let after = if self.vertical {
            position.y > bounds.center().y
        } else {
            position.x > bounds.center().x
        };
        Some((rows[&index].0.clone(), after))
    }

    fn target(&self, position: Point<Pixels>, edge: Pixels) -> Option<Target> {
        let viewport = self.viewport.get()?;
        if !viewport.contains(&position) {
            return None;
        }
        let rows = self.rows.borrow();
        let visible = || {
            rows.iter()
                .filter(|(_, (_, bounds))| bounds.intersects(&viewport))
        };
        if let Some((_, (last, bounds))) = visible().next_back() {
            if position.y > bounds.bottom()
                && visible().all(|(_, (_, bounds))| position.y > bounds.bottom())
            {
                return Some(Target::Insert {
                    anchor: last.clone(),
                    after: true,
                });
            }
        }
        let Some((index, bounds)) = closest_tile(
            position,
            visible().map(|(index, (_, bounds))| (*index, *bounds)),
        ) else {
            return rows.is_empty().then_some(Target::End);
        };
        let (value, start, end) = if self.vertical {
            (position.y, bounds.top(), bounds.bottom())
        } else {
            (position.x, bounds.left(), bounds.right())
        };
        // Grid cards have real gaps for insertion. Contiguous table rows use their edges.
        let edge = edge.min((end - start) / 4.);
        let id = rows[&index].0.clone();
        if bounds.contains(&position)
            && (!self.vertical || (value > start + edge && value < end - edge))
        {
            Some(Target::Item(id))
        } else {
            Some(Target::Insert {
                anchor: id,
                after: value > (start + end) / 2.,
            })
        }
    }

    pub(super) fn row(
        &self,
        row: Stateful<Div>,
        index: usize,
        id: &str,
        marker: Option<&Target>,
        cx: &gpui::App,
    ) -> Stateful<Div> {
        let rows = self.rows.clone();
        let id = id.to_owned();
        let theme = *cx.theme();
        let line = || div().absolute().bg(theme.colors.accent);
        let row = match marker.filter(|_| cx.has_active_drag()) {
            Some(Target::Item(target)) if target == &id => row.child(
                div()
                    .debug_selector(|| "asset-drop-item".into())
                    .absolute()
                    .inset_0()
                    .border_2()
                    .border_color(theme.colors.accent),
            ),
            Some(Target::Insert { anchor, after }) if anchor == &id => row.child(
                line()
                    .debug_selector(|| "asset-drop-insert".into())
                    .when(self.vertical, |line| {
                        line.left_0()
                            .right_0()
                            .h(theme.metrics.space_2xs)
                            .when(*after, |line| line.bottom_0())
                            .when(!*after, |line| line.top_0())
                    })
                    .when(!self.vertical, |line| {
                        line.top_0()
                            .bottom_0()
                            .w(theme.metrics.space_2xs)
                            .when(*after, |line| line.right_0())
                            .when(!*after, |line| line.left_0())
                    }),
            ),
            _ => row,
        };
        row.child(
            gpui::canvas(
                move |bounds, _, _| {
                    rows.borrow_mut().insert(index, (id, bounds));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }

    pub(super) fn attach<T: 'static>(
        &self,
        list: Stateful<Div>,
        empty_target: bool,
        marker: fn(&mut T) -> &mut Option<Target>,
        current_asset: fn(&T, &AssetDrag, &gpui::App) -> bool,
        apply: fn(&mut T, Target, &AssetDrag, &mut Context<T>),
        cx: &Context<T>,
    ) -> Stateful<Div> {
        let viewport = self.viewport.clone();
        let moving = self.clone();
        let dropping = self.clone();
        let edge = cx.theme().metrics.space_md;
        list.relative()
            .child(
                gpui::canvas(
                    move |bounds, _, _| viewport.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .when(empty_target, |list| {
                let theme = cx.theme();
                list.child(
                    div()
                        .debug_selector(|| "asset-drop-empty".into())
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(theme.metrics.space_2xs)
                        .bg(theme.colors.accent),
                )
            })
            .on_drag_move::<AssetDrag>(cx.listener(
                move |view, event: &DragMoveEvent<AssetDrag>, _, cx| {
                    let next = if event.bounds.contains(&event.event.position)
                        && current_asset(view, event.drag(cx), cx)
                    {
                        moving.target(event.event.position, edge)
                    } else {
                        None
                    };
                    let marker = marker(view);
                    if *marker != next {
                        *marker = next;
                        cx.notify();
                    }
                },
            ))
            .on_drop::<AssetDrag>(cx.listener(move |view, drag: &AssetDrag, window, cx| {
                marker(view).take();
                if current_asset(view, drag, cx) {
                    if let Some(target) = dropping.target(window.mouse_position(), edge) {
                        apply(view, target, drag, cx);
                        cx.stop_propagation();
                    }
                }
                cx.notify();
            }))
    }
}
