use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    anchored, deferred, div, prelude::*, AnyElement, App, Bounds, ElementId, Pixels, Point, Window,
};
use gpui_base::actions::Cancel;
use gpui_base::{ElementExt, Popup};

use super::{child_id, Handler};
use crate::ActiveTheme;

/// A panel that opens below its trigger. The owner keeps whether it is open and closes it in `on_dismiss`, which
/// runs on a press outside the panel and its trigger (so a press on the trigger can toggle). Keys belong to the content.
#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    trigger: AnyElement,
    content: Option<AnyElement>,
    on_dismiss: Option<Handler<()>>,
    outside_press: Option<Handler<()>>,
    anchor: gpui::Anchor,
    pointer: bool,
}

impl Popover {
    pub fn new(id: impl Into<ElementId>, trigger: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            trigger: trigger.into_any_element(),
            content: None,
            on_dismiss: None,
            outside_press: None,
            anchor: gpui::Anchor::TopLeft,
            pointer: false,
        }
    }

    /// The panel, shown while the owner is open. Leave it out to keep the popover closed.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    /// Which corner of the panel meets the trigger: a top corner opens below it, a bottom corner above it.
    pub fn anchor(mut self, anchor: gpui::Anchor) -> Self {
        self.anchor = anchor;
        self
    }

    /// Draw an arrow from the panel to its trigger.
    pub fn pointer(mut self) -> Self {
        self.pointer = true;
        self
    }

    /// Consume an outside press separately from Escape, e.g. to commit an inline edit.
    pub fn on_outside_press(
        mut self,
        handler: impl Fn((), &mut Window, &mut App) + 'static,
    ) -> Self {
        self.outside_press = Some(Rc::new(handler));
        self
    }

    pub fn on_dismiss(mut self, handler: impl Fn((), &mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let trigger = window
            .use_keyed_state(child_id(&self.id, "trigger-bounds"), cx, |_, _| {
                Rc::new(Cell::new(Bounds::<Pixels>::default()))
            })
            .read(cx)
            .clone();
        let placed = trigger.clone();
        let pointed = trigger.clone();
        let above = matches!(
            self.anchor,
            gpui::Anchor::BottomLeft | gpui::Anchor::BottomCenter | gpui::Anchor::BottomRight
        );
        let arrow = self.pointer.then(|| pointer(pointed, above, &theme));
        let escape = self.on_dismiss.clone();
        let viewport = window.viewport_size();
        let consume = self.outside_press.is_some();
        let backdrop = match (
            self.content.is_some(),
            self.outside_press.or(self.on_dismiss),
        ) {
            (true, Some(dismiss)) => {
                // A nested select or color picker can extend outside the panel. Its hitbox
                // blocks clicks on this backdrop, which sits beneath all popup surfaces.
                Some(
                    deferred(
                        anchored().position(Point::default()).child(
                            div()
                                .id(child_id(&self.id, "dismiss"))
                                .when(consume, |el| el.occlude())
                                .w(viewport.width)
                                .h(viewport.height)
                                .capture_any_mouse_down(move |event, window, cx| {
                                    if !window.has_active_prompt()
                                        && !trigger.get().contains(&event.position)
                                    {
                                        if consume {
                                            cx.stop_propagation();
                                            window.prevent_default();
                                        }
                                        dismiss((), window, cx);
                                    }
                                }),
                        ),
                    )
                    .priority(gpui_base::POPUP_PRIORITY - 1),
                )
            }
            _ => None,
        };
        let popup = Popup::new(
            child_id(&self.id, "popup"),
            div()
                .w_full()
                .on_prepaint(move |bounds, _, _| placed.set(bounds))
                .child(self.trigger),
        )
        .anchor(self.anchor)
        .offset(theme.metrics.space_2xs)
        .when_some(self.content, |this, content| {
            this.content(
                deferred(
                    div()
                        .occlude()
                        // Escape closes the popover and not the dialog around it, and Enter and Space reach the
                        // content's own key handler instead of an enclosing dialog's default action.
                        .key_context("PopoverContent")
                        .on_action(move |_: &Cancel, window, cx| {
                            if let Some(dismiss) = &escape {
                                dismiss((), window, cx);
                            }
                        })
                        .when(self.pointer, |el| {
                            el.flex().when_else(
                                above,
                                |el| el.flex_col_reverse(),
                                |el| el.flex_col(),
                            )
                        })
                        .children(arrow)
                        .child(content),
                )
                .priority(gpui_base::POPUP_PRIORITY),
            )
        });
        div().child(popup).children(backdrop)
    }
}

fn pointer(
    trigger: Rc<Cell<Bounds<Pixels>>>,
    above: bool,
    theme: &crate::Theme,
) -> impl IntoElement {
    let m = theme.metrics;
    let color = theme.colors.popover_bg;
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let inset = m.space_md.min(bounds.size.width / 2.);
            let x = trigger
                .get()
                .center()
                .x
                .clamp(bounds.left() + inset, bounds.right() - inset);
            let (base, tip) = if above {
                (bounds.top(), bounds.bottom())
            } else {
                (bounds.bottom(), bounds.top())
            };
            let mut path = gpui::PathBuilder::fill();
            path.move_to(gpui::point(x - m.space_sm, base));
            path.line_to(gpui::point(x, tip));
            path.line_to(gpui::point(x + m.space_sm, base));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w_full()
    .h(m.space_sm)
}
