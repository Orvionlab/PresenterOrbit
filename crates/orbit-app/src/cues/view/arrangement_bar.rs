use super::*;

/// A group chip being dragged: from the Groups row (`from` is `None`) or out of the arrangement bar.
#[derive(Clone)]
struct SectionDrag {
    id: String,
    name: SharedString,
    color: gpui::Rgba,
    from: Option<usize>,
}
struct SectionDragPreview(SharedString, gpui::Rgba);
impl Render for SectionDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px(theme.metrics.space_sm)
            .py(theme.metrics.space_2xs)
            .rounded(theme.metrics.radius_sm)
            .bg(self.1)
            .text_color(theme.colors.accent_text)
            .text_size(theme.metrics.font_sm)
            .child(self.0.clone())
    }
}
enum ArrangementMenu {
    Select(Point<Pixels>),
    Chip(Point<Pixels>, usize),
}

type ChipBounds = Rc<RefCell<Vec<(usize, gpui::Bounds<Pixels>)>>>;
#[derive(Default)]
pub(crate) struct ArrangementBar {
    arr_menu: Option<ArrangementMenu>,
    arr_chips: ChipBounds,
    arr_bar: Rc<RefCell<Option<gpui::Bounds<Pixels>>>>,
    arr_picker: Rc<std::cell::Cell<gpui::Bounds<Pixels>>>,
    arr_gap: Option<usize>,
}
impl ArrangementBar {
    pub(crate) fn dismiss(&mut self) -> bool {
        self.arr_menu.take().is_some()
    }
}

pub(crate) trait ArrangementSurface: Sized + 'static {
    fn bar(&self) -> &ArrangementBar;
    fn bar_mut(&mut self) -> &mut ArrangementBar;
    fn runtime(&self) -> &Runtime;
    fn current(&self, cx: &App) -> Option<model::DocumentSeed>;
    fn choose(&mut self, id: &str, cx: &mut Context<Self>);
    fn edit_order(&mut self, id: &str, edit: SectionEdit, cx: &mut Context<Self>);
    fn request_name(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>);
    fn show_manager(&mut self, cx: &mut Context<Self>);
    /// The arrangement picker and the context menu of an order chip.
    fn arrangement_menu_element(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.bar().arr_menu.as_ref()?;
        let document = self.current(cx)?;
        let t = *cx.global::<Translator>();
        let id = document.arrangement.clone();
        let item = document.item.clone();
        let (position, entries): (Point<Pixels>, Vec<MenuEntry>) = match *menu {
            ArrangementMenu::Chip(position, index) => {
                let weak = cx.weak_entity();
                let entry =
                    MenuItem::new(t.t("arrangements.removeSection")).on_click(move |_, _, cx| {
                        weak.update(cx, |view, cx| {
                            view.bar_mut().arr_menu = None;
                            view.edit_order(&id, SectionEdit::Remove(index), cx);
                            cx.notify();
                        })
                        .ok();
                    });
                (position, vec![entry.into()])
            }
            ArrangementMenu::Select(position) => {
                let choice = |label: String, target: String| -> MenuEntry {
                    let weak = cx.weak_entity();
                    MenuItem::new(label)
                        .checked(target == id)
                        .on_click(move |_, _, cx| {
                            weak.update(cx, |view, cx| view.choose(&target, cx)).ok();
                        })
                        .into()
                };
                let mut entries = vec![choice(t.t("arrangements.master"), String::new())];
                entries.extend(
                    item.arrangements.iter().map(|arrangement| {
                        choice(arrangement.name.clone(), arrangement.id.clone())
                    }),
                );
                entries.push(MenuEntry::Separator);
                let weak = cx.weak_entity();
                entries.push(
                    MenuItem::new(t.t("arrangements.add"))
                        .on_click(move |_, window, cx| {
                            weak.update(cx, |view, cx| {
                                view.request_name(None, window, cx);
                            })
                            .ok();
                        })
                        .into(),
                );
                let weak = cx.weak_entity();
                entries.push(
                    MenuItem::new(t.t("arrangements.edit"))
                        .on_click(move |_, _, cx| {
                            weak.update(cx, |view, cx| view.show_manager(cx)).ok();
                        })
                        .into(),
                );
                (position, entries)
            }
        };
        let weak = cx.weak_entity();
        Some(
            ContextMenu::new(
                "cue-arrangement-menu",
                position,
                entries,
                move |_, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.bar_mut().arr_menu = None;
                        cx.notify();
                    })
                    .ok();
                },
            )
            .into_any_element(),
        )
    }

    /// ProPresenter's arrangement area: the groups to drag from, the arrangement picker, and the order bar.
    fn arrangement_bar(
        &self,
        current: model::DocumentSeed,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let item = current.item;
        let id = current.arrangement;
        let arrangement = item
            .arrangements
            .iter()
            .find(|arrangement| arrangement.id == id);
        let sections = arrangements::presentation_sections(&item);
        let settings = self
            .runtime()
            .output
            .read(cx)
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot["groupSettings"].clone())
            .unwrap_or(Value::Null);
        let group = |section: &arrangements::Section| -> (SharedString, gpui::Rgba) {
            let setting = &settings[&section.name];
            let (name, configured) = model::group_style(
                &section.name,
                setting,
                item.value["slides"].as_array().map_or(&[], Vec::as_slice),
                cx,
            );
            let color = if section
                .id
                .strip_prefix("section-")
                .is_some_and(|id| id.parse::<usize>().is_ok())
            {
                orbit_ui::theme::CUE_UNGROUPED
            } else {
                configured
            };
            (SharedString::from(name.to_string()), color)
        };
        let chip = |id: SharedString, name: SharedString, color: gpui::Rgba| {
            div()
                .id(id)
                .relative()
                .flex_none()
                .min_h(theme.metrics.row_height)
                .px(theme.metrics.space_sm)
                .py(theme.metrics.space_2xs)
                .flex()
                .items_center()
                .rounded(theme.metrics.radius_sm)
                .bg(color)
                .text_color(theme.colors.accent_text)
                .text_size(theme.metrics.font_sm)
                .line_height(theme.metrics.font_sm + theme.metrics.space_sm)
                .cursor_pointer()
                .child(name)
        };
        let label_width = theme.metrics.control_height * 4.;
        let editable = arrangement.is_some();

        let mut groups = div()
            .id("cue-arrangement-groups")
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme.metrics.space_xs)
            .flex_1()
            .min_w_0()
            .when(editable, |el| {
                el.on_drop::<SectionDrag>(cx.listener(|view, drag: &SectionDrag, _, cx| {
                    // Dragging a chip out of the bar onto the groups removes it.
                    if let (Some(from), Some(document)) = (drag.from, view.current(cx)) {
                        let id = document.arrangement.clone();
                        view.edit_order(&id, SectionEdit::Remove(from), cx);
                    }
                }))
            });
        for section in &sections {
            let (name, color) = group(section);
            let drag = SectionDrag {
                id: section.id.clone(),
                name: name.clone(),
                color,
                from: None,
            };
            let (section_id, arrangement_id) = (section.id.clone(), id.clone());
            groups = groups.child(
                chip(
                    SharedString::from(format!("cue-drag-section-{}", section.id)),
                    name,
                    color,
                )
                .on_drag(drag, |drag, _, _, cx| {
                    cx.new(|_| SectionDragPreview(drag.name.clone(), drag.color))
                })
                .when(editable, |el| {
                    el.on_click(cx.listener(move |view, _, _, cx| {
                        view.edit_order(&arrangement_id, SectionEdit::Add(section_id.clone()), cx)
                    }))
                }),
            );
        }

        let picker = {
            let weak = cx.weak_entity();
            let name = arrangement
                .map(|arrangement| arrangement.name.clone())
                .unwrap_or_else(|| t.t("arrangements.master"));
            let bounds = self.bar().arr_picker.clone();
            let placed = bounds.clone();
            div().flex_none().w(label_width).child(
                div()
                    .relative()
                    .child(
                        ActionButton::new("cue-arrangement", name)
                            .variant(ButtonVariant::Ghost)
                            .compact()
                            .icon("chevron-down")
                            .on_click(move |_, _, cx| {
                                let position = bounds.get().bottom_left();
                                weak.update(cx, |view, cx| {
                                    view.bar_mut().arr_menu =
                                        Some(ArrangementMenu::Select(position));
                                    cx.notify();
                                })
                                .ok();
                            }),
                    )
                    .child(
                        gpui::canvas(move |area, _, _| placed.set(area), |_, _, _, _| {})
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                    ),
            )
        };

        let marker = self
            .bar()
            .arr_gap
            .filter(|_| cx.has_active_drag())
            .and_then(|gap| {
                let bar = (*self.bar().arr_bar.borrow())?;
                let chips = self.bar().arr_chips.borrow();
                let half = theme.metrics.space_xs / 2.;
                let (x, y, height) = match (chips.get(gap), chips.last()) {
                    (Some((_, bounds)), _) => {
                        (bounds.left() - half, bounds.top(), bounds.size.height)
                    }
                    (None, Some((_, bounds))) => {
                        (bounds.right() + half, bounds.top(), bounds.size.height)
                    }
                    (None, None) => (
                        bar.left() + theme.metrics.space_xs,
                        bar.top() + theme.metrics.space_xs,
                        theme.metrics.row_height,
                    ),
                };
                Some((x - bar.left(), y - bar.top(), height))
            });
        let chips = self.bar().arr_chips.clone();
        let bar_bounds = self.bar().arr_bar.clone();
        chips.borrow_mut().clear();
        let mut bar = div()
            .id("cue-arrangement-bar")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h(theme.metrics.control_height)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme.metrics.space_xs)
            .p(theme.metrics.space_xs)
            .bg(theme.colors.field_bg)
            .border_1()
            .border_color(theme.colors.border)
            .child(
                gpui::canvas(
                    move |bounds, _, _| *bar_bounds.borrow_mut() = Some(bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        match arrangement {
            None => {
                bar = bar.child(
                    div()
                        .text_color(theme.colors.text_muted)
                        .text_size(theme.metrics.font_sm)
                        .child(t.t("arrangements.masterHint")),
                );
            }
            Some(arrangement) => {
                for (index, section) in arrangement.section_ids.iter().enumerate() {
                    let (name, color) = sections
                        .iter()
                        .find(|candidate| candidate.id == *section)
                        .map(group)
                        .unwrap_or_else(|| {
                            (
                                SharedString::from(t.t("arrangements.missingSection")),
                                theme.colors.panel_bg_soft,
                            )
                        });
                    let drag = SectionDrag {
                        id: section.clone(),
                        name: name.clone(),
                        color,
                        from: Some(index),
                    };
                    let chips = chips.clone();
                    bar = bar.child(
                        chip(
                            SharedString::from(format!("cue-order-{index}")),
                            name,
                            color,
                        )
                        .gap(theme.metrics.space_xs)
                        .child(
                            IconButton::new(
                                format!("cue-arrangement-remove-{index}"),
                                "x",
                                t.t("arrangements.removeSection"),
                            )
                            .inline()
                            .on_click({
                                let id = id.clone();
                                cx.listener(move |view, _, _, cx| {
                                    cx.stop_propagation();
                                    view.edit_order(&id, SectionEdit::Remove(index), cx);
                                })
                            }),
                        )
                        .on_drag(drag, |drag, _, _, cx| {
                            cx.new(|_| SectionDragPreview(drag.name.clone(), drag.color))
                        })
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                                view.bar_mut().arr_menu =
                                    Some(ArrangementMenu::Chip(event.position, index));
                                cx.notify();
                            }),
                        )
                        .child(
                            gpui::canvas(
                                move |bounds, _, _| chips.borrow_mut().push((index, bounds)),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        ),
                    );
                }
                if let Some((x, y, height)) = marker {
                    bar = bar.child(
                        div()
                            .absolute()
                            .left(x - px(1.))
                            .top(y)
                            .w(px(2.))
                            .h(height)
                            .bg(theme.colors.selected),
                    );
                }
                bar = bar.when(editable, |el| {
                    el.on_drag_move::<SectionDrag>(cx.listener(
                        |view, event: &gpui::DragMoveEvent<SectionDrag>, _, cx| {
                            let from = event.drag(cx).from;
                            let gap = event
                                .bounds
                                .contains(&event.event.position)
                                .then(|| {
                                    let chips = view.bar().arr_chips.borrow();
                                    if chips.is_empty() {
                                        Some(0)
                                    } else {
                                        crate::gap::gap_at(
                                            event.event.position,
                                            chips.iter().copied(),
                                            false,
                                        )
                                    }
                                })
                                .flatten()
                                .filter(|gap| arrangements::drop_edit(from, "", *gap).is_some());
                            if gap != view.bar_mut().arr_gap {
                                view.bar_mut().arr_gap = gap;
                                cx.notify();
                            }
                        },
                    ))
                    .on_drop::<SectionDrag>(cx.listener(
                        |view, drag: &SectionDrag, _, cx| {
                            let gap = view.bar_mut().arr_gap.take();
                            cx.notify();
                            let (Some(gap), Some(document)) = (gap, view.current(cx)) else {
                                return;
                            };
                            if let Some(edit) = arrangements::drop_edit(drag.from, &drag.id, gap) {
                                let id = document.arrangement.clone();
                                view.edit_order(&id, edit, cx);
                            }
                        },
                    ))
                });
            }
        }

        let label = |text: String| {
            div()
                .flex_none()
                .w(label_width)
                .px(theme.metrics.space_sm)
                .text_color(theme.colors.text_muted)
                .text_size(theme.metrics.font_sm)
                .child(text)
        };
        Some(
            div()
                .id("cue-arrangement-panel")
                .flex_none()
                .flex()
                .flex_col()
                .gap(theme.metrics.space_xs)
                .p(theme.metrics.space_xs)
                .border_b_1()
                .border_color(theme.colors.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(label(t.t("arrangements.groups")))
                        .child(groups),
                )
                .child(div().flex().items_start().child(picker).child(bar))
                .into_any_element(),
        )
    }
}

impl ArrangementSurface for CueView {
    fn bar(&self) -> &ArrangementBar {
        &self.arrangements_bar
    }
    fn bar_mut(&mut self) -> &mut ArrangementBar {
        &mut self.arrangements_bar
    }
    fn runtime(&self) -> &Runtime {
        &self.runtime
    }
    fn current(&self, cx: &App) -> Option<model::DocumentSeed> {
        self.arrangement_document(cx)
    }
    fn choose(&mut self, id: &str, cx: &mut Context<Self>) {
        self.select_arrangement(id, cx)
    }
    fn edit_order(&mut self, id: &str, edit: SectionEdit, cx: &mut Context<Self>) {
        self.edit_arrangement(id, edit, cx)
    }
    fn request_name(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(document) = self.arrangement_document(cx) {
            self.open_item_form(
                id.map_or(FormKind::NewArrangement, FormKind::RenameArrangement),
                &document.item,
                window,
                cx,
            );
        }
    }
    fn show_manager(&mut self, cx: &mut Context<Self>) {
        self.open_arrangement_manager(cx)
    }
}
