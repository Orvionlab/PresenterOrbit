use super::*;
use crate::automation::slide_authoring::{self, DraftSlides, SlideAuthoring, SlideSource, Start};
use crate::transitions::TransitionDefaults;
enum SlideTool {
    Transition(Entity<TransitionDefaults>),
    Timer(Entity<SlideAuthoring>),
    Shortcut(Entity<crate::cues::SlideShortcut>),
}

use crate::collections::model::Arrangement;
use crate::collections::{
    arrangements::{presentation_sections, unique_arrangement_name, SectionEdit},
    document_actions, names, song_metadata,
};
use crate::cues::quick_edit::{Editor, SlideEditor};
use crate::cues::{
    model::DocumentSeed, ArrangementBar, ArrangementSurface, Manager, ManagerSurface,
};
use crate::state::slices::NewPresentation;
use gpui::{MouseButton, Pixels, Point};
use orbit_host::authoring::preview_slide_group;
use orbit_ui::controls::{CheckboxField, Field, NumberInput, Select, SelectOption};
use orbit_ui::controls::{ContextMenu, Dialog, MenuEntry, MenuItem};

use super::lyrics::{arrangement, Slide};

#[derive(Default)]
pub(super) struct ImportUi {
    pub(super) quick_edit: Option<Editor>,
    bar: ArrangementBar,
    tool: Option<SlideTool>,
    manager: Option<Manager>,
    name: Option<(Option<String>, Entity<InputState>)>,
}

impl ArrangementSurface for SearchView {
    fn bar(&self) -> &ArrangementBar {
        &self.arr_ui.bar
    }
    fn bar_mut(&mut self) -> &mut ArrangementBar {
        &mut self.arr_ui.bar
    }
    fn runtime(&self) -> &Runtime {
        &self.runtime
    }
    fn current(&self, _: &App) -> Option<DocumentSeed> {
        let r = self.review.as_ref()?;
        Some(DocumentSeed {
            item: r.item(),
            arrangement: r.active.clone(),
            playlist: String::new(),
            entry: String::new(),
        })
    }
    fn choose(&mut self, id: &str, cx: &mut Context<Self>) {
        self.bar_mut().dismiss();
        self.edit_review(cx, |r| {
            r.active = id.into();
            r.dirty = true;
        });
    }
    fn edit_order(&mut self, id: &str, edit: SectionEdit, cx: &mut Context<Self>) {
        self.edit_review(cx, |r| {
            if let Some(order) = r.orders.iter_mut().find(|a| a.id == id) {
                order.section_ids = edit.apply(&order.section_ids);
                r.dirty = true;
            }
        });
    }
    fn request_name(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.bar_mut().dismiss();
        let name = self
            .review
            .as_ref()
            .and_then(|r| r.orders.iter().find(|a| Some(&a.id) == id.as_ref()))
            .map(|a| a.name.clone())
            .unwrap_or_default();
        let input = input_state(name, window, cx);
        self.arr_ui.name = Some((id, input));
        cx.notify();
    }
    fn show_manager(&mut self, cx: &mut Context<Self>) {
        self.bar_mut().dismiss();
        let Some(r) = &self.review else {
            return;
        };
        let selected = if r.active.is_empty() {
            r.orders.first().map(|a| a.id.clone()).unwrap_or_default()
        } else {
            r.active.clone()
        };
        self.arr_ui.manager = Some(Manager {
            item: r.item().id,
            selected,
            drop: None,
        });
        cx.notify();
    }
}

impl ManagerSurface for SearchView {
    fn dim_manager_backdrop(&self) -> bool {
        false
    }
    fn manager(&self) -> &Option<Manager> {
        &self.arr_ui.manager
    }
    fn manager_mut(&mut self) -> &mut Option<Manager> {
        &mut self.arr_ui.manager
    }
    fn manager_item(&self, _: &App) -> Option<Item> {
        self.review.as_ref().map(Review::item)
    }
    fn manager_name(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.request_name(id, window, cx)
    }
    fn manager_remove(&mut self, cx: &mut Context<Self>) {
        let (Some(manager), Some(r)) = (&mut self.arr_ui.manager, &mut self.review) else {
            return;
        };
        if let Some(i) = r.orders.iter().position(|a| a.id == manager.selected) {
            r.orders.remove(i);
            if r.active == manager.selected {
                r.active.clear();
            }
            manager.selected = r
                .orders
                .get(i)
                .or_else(|| r.orders.last())
                .map(|a| a.id.clone())
                .unwrap_or_default();
            r.dirty = true;
            cx.notify();
        }
    }
    fn manager_drop(&mut self, source: &str, target: &str, cx: &mut Context<Self>) {
        let (Some(manager), Some(r)) = (&mut self.arr_ui.manager, &mut self.review) else {
            return;
        };
        let Some((_, after)) = manager.drop.take().filter(|(id, _)| id == target) else {
            return;
        };
        let index = |id: &str| r.orders.iter().position(|a| a.id == id);
        if let (Some(from), Some(to)) = (index(source), index(target)) {
            let gap = to + usize::from(after);
            let order = r.orders.remove(from);
            r.orders.insert(gap - usize::from(from < gap), order);
            manager.selected = source.into();
            r.dirty = true;
            cx.notify();
        }
    }
    fn manager_duplicate(&mut self, cx: &mut Context<Self>) {
        let (Some(manager), Some(r)) = (&mut self.arr_ui.manager, &mut self.review) else {
            return;
        };
        if let Some(mut copy) = r.orders.iter().find(|a| a.id == manager.selected).cloned() {
            copy.id = uuid::Uuid::new_v4().to_string();
            copy.name = unique_arrangement_name(&r.item(), &format!("{} Copy", copy.name));
            manager.selected = copy.id.clone();
            r.orders.push(copy);
            r.dirty = true;
            cx.notify();
        }
    }
}

impl SearchView {
    fn submit_order_name(&mut self, cx: &mut Context<Self>) {
        let (Some((id, field)), Some(r)) = (&self.arr_ui.name, &mut self.review) else {
            return;
        };
        let name = field.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        if let Some(id) = id {
            if let Some(order) = r.orders.iter_mut().find(|a| &a.id == id) {
                order.name = name;
            }
        } else {
            let item = r.item();
            let id = uuid::Uuid::new_v4().to_string();
            let section_ids = presentation_sections(&item)
                .into_iter()
                .map(|s| s.id)
                .collect();
            r.orders.push(Arrangement {
                id: id.clone(),
                name: unique_arrangement_name(&item, &name),
                section_ids,
            });
            if let Some(manager) = &mut self.arr_ui.manager {
                manager.selected = id;
            } else {
                r.active = id;
            }
        }
        r.dirty = true;
        self.arr_ui.name = None;
        cx.notify();
    }

    pub(super) fn order_dialog(&self, t: Translator, cx: &mut Context<Self>) -> Option<AnyElement> {
        use gpui::Focusable;
        let Some((id, input)) = &self.arr_ui.name else {
            return self.arrangement_manager_element(cx);
        };
        let owner = cx.weak_entity();
        let cancel = move |_: (), _: &mut Window, cx: &mut App| {
            owner
                .update(cx, |view, cx| {
                    view.arr_ui.name = None;
                    cx.notify();
                })
                .ok();
        };
        Some(
            Dialog::new(
                "import-order",
                t.t(if id.is_some() {
                    "arrangements.name"
                } else {
                    "arrangements.add"
                }),
                t.t("common.close"),
                cancel.clone(),
            )
            .dim_backdrop(false)
            .initial_focus(input.read(cx).focus_handle(cx))
            .child(TextInput::new("order-name", input).label(t.t("arrangements.name")))
            .footer(
                ActionButton::new("order-cancel", t.t("common.cancel"))
                    .on_click(move |_, w, cx| cancel((), w, cx)),
            )
            .footer(
                ActionButton::new("order-save", t.t("common.done"))
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|v, _, _, cx| v.submit_order_name(cx))),
            )
            .into_any_element(),
        )
    }

    pub(super) fn dismiss_review_overlay(&mut self, cx: &mut Context<Self>) -> bool {
        if self.arr_ui.tool.take().is_some()
            || self.arr_ui.name.take().is_some()
            || self.arr_ui.manager.take().is_some()
            || self.bar_mut().dismiss()
            || self
                .review
                .as_mut()
                .is_some_and(|r| r.menu.take().is_some())
        {
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn review_tile(
        &self,
        tile: gpui::Div,
        index: usize,
        page: &Value,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let master = page["masterIndex"].as_u64().map_or(index, |v| v as usize);
        let section = page["orderIndex"].as_u64().map(|v| v as usize);
        let selected = self
            .review
            .as_ref()
            .is_some_and(|r| r.selection.contains(&master));
        let theme = *cx.theme();
        let gap = self
            .review
            .as_ref()
            .and_then(|r| r.gap)
            .filter(|_| cx.has_active_drag());
        tile.id(("import-slide", index))
            .debug_selector(move || format!("import-slide-{index}"))
            .cursor_pointer()
            .when(selected, |tile| {
                tile.child(crate::cues::selection_frame(cx))
            })
            .when_some(gap.filter(|g| *g == index || *g == index + 1), |tile, g| {
                tile.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(theme.metrics.space_2xs)
                        .bg(theme.colors.accent)
                        .when(g == index, |el| {
                            el.left(-(theme.metrics.panel_padding + theme.metrics.space_2xs) / 2.)
                        })
                        .when(g != index, |el| {
                            el.right(-(theme.metrics.panel_padding + theme.metrics.space_2xs) / 2.)
                        }),
                )
            })
            .on_click(cx.listener(move |v, e: &gpui::ClickEvent, window, cx| {
                v.focus.focus(window, cx);
                v.edit_review(cx, |r| {
                    r.select(index, master, e.modifiers().into());
                    r.menu = None;
                })
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &gpui::MouseDownEvent, window, cx| {
                    v.focus.focus(window, cx);
                    cx.stop_propagation();
                    v.edit_review(cx, |r| {
                        if r.selection.contains(&master) {
                            r.selected = master;
                        } else {
                            r.single(master);
                            r.anchor = index;
                        }
                        r.menu = Some(e.position);
                    });
                }),
            )
            .on_drag(
                Drag {
                    index,
                    master,
                    section,
                    text: (index + 1).to_string(),
                },
                |d, _, _, cx| cx.new(|_| d.clone()),
            )
            .on_drag_move::<Drag>(cx.listener(move |v, e: &gpui::DragMoveEvent<Drag>, _, cx| {
                let p = e.event.position;
                if !e.bounds.contains(&p) {
                    return;
                }
                let from = e.drag(cx).index;
                let gap = index + usize::from(p.x > e.bounds.center().x);
                let gap = (gap != from && gap != from + 1).then_some(gap);
                if let Some(r) = &mut v.review {
                    if r.gap != gap {
                        r.gap = gap;
                        cx.notify();
                    }
                }
            }))
            .on_drop::<Drag>(cx.listener(move |v, d: &Drag, _, cx| {
                v.edit_review(cx, |r| {
                    let Some(gap) = r.gap.take().filter(|g| *g == index || *g == index + 1) else {
                        return;
                    };
                    let after = gap > index;
                    if let (Some(from), Some(target)) = (d.section, section) {
                        if from != target {
                            if let Some(a) = r.orders.iter_mut().find(|a| a.id == r.active) {
                                if let Some(edit) = crate::collections::arrangements::drop_edit(
                                    Some(from),
                                    "",
                                    target + usize::from(after),
                                ) {
                                    a.section_ids = edit.apply(&a.section_ids);
                                    r.dirty = true;
                                    r.single(d.master);
                                }
                            }
                            return;
                        }
                    }
                    if d.master >= r.pages.len() || master >= r.pages.len() {
                        return;
                    }
                    let gap = master + usize::from(after);
                    if !r.selection.contains(&d.master) {
                        r.single(d.master);
                    }
                    let mut indices = r.selection.clone();
                    indices.sort_unstable();
                    let to = gap - indices.iter().filter(|i| **i < gap).count();
                    r.change_pages(|pages| {
                        let moved = indices
                            .iter()
                            .rev()
                            .map(|&i| pages.remove(i))
                            .collect::<Vec<_>>();
                        pages.splice(to..to, moved.into_iter().rev());
                    });
                    r.single(to);
                    r.selection = (to..to + indices.len()).collect();
                })
            }))
    }

    pub(super) fn select_all_review(&mut self, cx: &mut Context<Self>) -> bool {
        if self.arr_ui.tool.is_some() || self.arr_ui.manager.is_some() || self.arr_ui.name.is_some()
        {
            return false;
        }
        self.edit_review(cx, |r| {
            r.selection = r.visible();
            r.selection.sort_unstable();
            r.selection.dedup();
            if let Some(&first) = r.selection.first() {
                r.selected = first;
            }
            r.anchor = 0;
        });
        true
    }
    fn open_tool(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &mut self.review else { return };
        r.menu = None;
        let Some(slide) = r.pages[r.selected]["id"].as_str().map(str::to_owned) else {
            return;
        };
        let ids = r.ids();
        let runtime = self.runtime.clone();
        let owner = cx.weak_entity();
        let close = move |cx: &mut App| {
            let _ = owner.update(cx, |v, cx| {
                v.arr_ui.tool = None;
                cx.notify();
            });
        };
        let owner = cx.weak_entity();
        let draft = DraftSlides {
            item: (*r.item().value).clone(),
            apply: std::rc::Rc::new(move |pages, cx| {
                let _ = owner.update(cx, |v, cx| {
                    v.edit_review(cx, |r| {
                        r.pages = pages;
                        r.dirty = true;
                    })
                });
            }),
        };
        self.arr_ui.tool = Some(match key {
            "cue.menu.shortcut" => SlideTool::Shortcut(cx.new(|cx| {
                crate::cues::SlideShortcut::draft(runtime, slide, draft, close, window, cx)
            })),
            "cue.menu.completion" | "cue.menu.removeCompletion" => SlideTool::Timer(cx.new(|cx| {
                SlideAuthoring::new(
                    runtime,
                    SlideSource::Draft(draft),
                    slide,
                    Start::Menu(Some(if key == "cue.menu.removeCompletion" {
                        "remove-completion"
                    } else {
                        "completion"
                    })),
                    ids,
                    close,
                    cx,
                )
            })),
            _ => {
                let owner = cx.weak_entity();
                SlideTool::Transition(cx.new(|cx| {
                    let mut picker =
                        TransitionDefaults::new(crate::transitions::Kind::Slide, runtime, cx);
                    picker.preview = Some(r.pages[r.selected]["transition"].clone());
                    picker.on_change = Some(std::rc::Rc::new(move |value, cx| {
                        let _ = owner.update(cx, |v, cx| {
                            v.edit_review(cx, |r| {
                                for &i in &r.selection {
                                    r.pages[i]["transition"] = value.clone();
                                }
                                r.dirty = true;
                            })
                        });
                    }));
                    picker.open_slide("import-preview".into(), slide, ids, window, cx);
                    picker
                }))
            }
        });
        cx.notify();
    }
    pub(super) fn tool_element(&self, t: Translator, cx: &mut Context<Self>) -> Option<AnyElement> {
        let owner = cx.weak_entity();
        Some(match self.arr_ui.tool.as_ref()? {
            SlideTool::Timer(view) => view.clone().into_any_element(),
            SlideTool::Shortcut(view) => view.clone().into_any_element(),
            SlideTool::Transition(picker) => Dialog::new(
                "slide-transition-dialog",
                t.t("transition.title"),
                t.t("common.close"),
                move |_, _, cx| {
                    let _ = owner.update(cx, |v, cx| {
                        v.arr_ui.tool = None;
                        cx.notify();
                    });
                },
            )
            .dim_backdrop(false)
            .close_on_enter(false)
            .flush()
            .width(cx.theme().metrics.control_height * 30.)
            .child(picker.clone())
            .into_any_element(),
        })
    }
    fn page_menu(&self, r: &Review, t: Translator, cx: &mut Context<Self>) -> Option<AnyElement> {
        let position = r.menu?;
        let i = r.selected;
        let page = &r.pages[i];
        let entry = |item: MenuItem, edit: Box<dyn Fn(&mut Review)>| {
            let owner = cx.weak_entity();
            MenuEntry::from(item.on_click(move |_, _, cx| {
                owner
                    .update(cx, |v, cx| {
                        v.edit_review(cx, |r| {
                            r.menu = None;
                            edit(r);
                        })
                    })
                    .ok();
            }))
        };
        let tool = |key| {
            let owner = cx.weak_entity();
            MenuItem::new(t.t(key))
                .on_click(move |_, window, cx| {
                    let _ = owner.update(cx, |v, cx| v.open_tool(key, window, cx));
                })
                .into()
        };
        let mut entries = vec![
            tool("cue.menu.transitions"),
            tool("cue.menu.shortcut"),
            tool("cue.menu.completion"),
        ];
        if r.selection
            .iter()
            .any(|&i| slide_authoring::timer_seconds(&r.pages[i]).is_some())
        {
            entries.push(tool("cue.menu.removeCompletion"));
        }
        entries.push(MenuEntry::Separator);
        entries.extend(crate::cues::slide_menus(
            self,
            &r.item(),
            page,
            r.ids(),
            position,
            cx,
        ));
        entries.extend([
            MenuEntry::Separator,
            entry(
                MenuItem::new(t.t("common.duplicate")),
                Box::new(|r| {
                    let mut selection = r.selection.clone();
                    selection.sort_unstable();
                    let at = selection[selection.len() - 1] + 1;
                    r.change_pages(|pages| {
                        let copies = selection
                            .iter()
                            .map(|&i| {
                                let mut copy = pages[i].clone();
                                copy["id"] = json!(uuid::Uuid::new_v4().to_string());
                                if let Some(obj) = copy.as_object_mut() {
                                    obj.remove("shortcut");
                                }
                                copy
                            })
                            .collect::<Vec<_>>();
                        pages.splice(at..at, copies);
                    });
                    r.single(at);
                    r.selection = (at..at + selection.len()).collect();
                }),
            ),
            entry(
                MenuItem::new(t.t("common.delete")).disabled(r.selection.len() == r.pages.len()),
                Box::new(move |r| {
                    if r.selection.len() >= r.pages.len() {
                        return;
                    }
                    let mut selection = r.selection.clone();
                    selection.sort_unstable();
                    r.change_pages(|pages| {
                        for &i in selection.iter().rev() {
                            let removed = pages.remove(i);
                            if let Some(next) = pages.get_mut(i).filter(|p| p["groupId"].is_null())
                            {
                                if let Some(group) = removed.get("groupId") {
                                    next["groupId"] = group.clone();
                                }
                            }
                        }
                    });
                    r.single(i.min(r.pages.len() - 1));
                }),
            ),
        ]);
        let owner = cx.weak_entity();
        Some(
            ContextMenu::new("import-slide-menu", position, entries, move |_, _, cx| {
                owner
                    .update(cx, |v, cx| v.edit_review(cx, |r| r.menu = None))
                    .ok();
            })
            .into_any_element(),
        )
    }

    pub(super) fn review_page(
        &self,
        width: Pixels,
        t: Translator,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(r) = &self.review else {
            return div().into_any_element();
        };
        let theme = *cx.theme();
        let m = theme.metrics;
        let last = self.tab == 4;
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(m.space_sm)
            .border_t_1()
            .border_color(theme.colors.border)
            .pt(m.space_sm)
            .child(
                ActionButton::new("review-back", t.t("common.back"))
                    .variant(ButtonVariant::Secondary)
                    .disabled(r.saving)
                    .on_click(cx.listener(|v, _, w, cx| v.back_to_song(w, cx))),
            )
            .child(div().flex_1())
            .children((!last).then(|| {
                div()
                    .w(m.control_height * 4.)
                    .child(RangeInput::new(&self.zoom).label(t.t("cue.reflowPreviewSize")))
            }))
            .child(
                ActionButton::new(
                    if last { "review-create" } else { "review-next" },
                    t.t(if last {
                        "newPresentation.create"
                    } else {
                        "common.next"
                    }),
                )
                .variant(ButtonVariant::Primary)
                .disabled(r.saving)
                .on_click(cx.listener(move |v, _, window, cx| {
                    if last {
                        v.save_review(window, cx);
                    } else {
                        v.tab = 4;
                        v.focus.focus(window, cx);
                        cx.notify();
                    }
                })),
            );
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(m.space_sm)
            .child(
                div()
                    .flex_none()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .pb(m.space_xs)
                    .border_b_1()
                    .border_color(theme.colors.border)
                    .child(r.draft.title.clone()),
            )
            .children(
                r.error
                    .map(|key| div().text_color(theme.colors.warning).child(t.t(key))),
            );
        if last {
            let owner = cx.weak_entity();
            let metadata = div()
                .flex()
                .flex_col()
                .gap(m.space_sm)
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(t.t("search.metadata")),
                )
                .children(
                    [
                        "clipboardImport.title",
                        "clipboardImport.artist",
                        "songMetadata.author",
                        "clipboardImport.publisher",
                        "songMetadata.copyrightYear",
                        "songMetadata.songNumber",
                    ]
                    .into_iter()
                    .zip(&r.metadata)
                    .map(|(key, input)| {
                        Field::new(
                            t.t(key),
                            TextInput::new(key, input).compact().disabled(r.saving),
                        )
                        .inline()
                        .label_width(m.control_height * 3.8)
                    }),
                )
                .child(
                    CheckboxField::new(
                        "import-display",
                        t.t("clipboardImport.displayCopyright"),
                        r.display,
                    )
                    .disabled(r.saving)
                    .on_change(move |display, _, cx| {
                        owner
                            .update(cx, |v, cx| v.edit_review(cx, |r| r.display = display))
                            .ok();
                    }),
                );
            let fields = div()
                .id("import-fields")
                .track_scroll(&r.scroll)
                .overflow_y_scroll()
                .min_h_0()
                .flex_1()
                .p(m.space_sm)
                .child(
                    div().flex().gap(m.space_lg).child(metadata).child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(m.space_sm)
                            .child(self.destination(r, t, cx)),
                    ),
                );
            return body
                .child(scroll_panel(
                    fields,
                    Scrollbar::vertical("review-scroll", &r.scroll),
                ))
                .child(footer)
                .into_any_element();
        }
        let layout = orbit_host::authoring::slide_theme(
            &self.runtime.content.read(cx).workspace,
            &json!({"presentationThemeId":r.draft.theme_id}),
        );
        let grid = match r.preview_item() {
            Ok(item) if item.value["slides"].as_array().is_some_and(Vec::is_empty) => {
                EmptyState::new(t.t("search.emptyOrder")).into_any_element()
            }
            Ok(item) => self.grid(item, layout, width - m.space_sm * 2. - m.space_xs, cx),
            Err(_) => EmptyState::new(t.t("arrangements.missingSection")).into_any_element(),
        };
        body.children(
            self.current(cx)
                .and_then(|seed| self.arrangement_bar(seed, cx)),
        )
        .child(grid)
        .child(footer)
        .children(self.page_menu(r, t, cx))
        .children(self.quick_editor(cx))
        .children(self.arrangement_menu_element(cx))
        .into_any_element()
    }
}

pub(super) struct Review {
    source: (Vec<Slide>, bool),
    draft: NewPresentation,
    pages: Vec<Value>,
    orders: Vec<Arrangement>,
    active: String,
    metadata: [Entity<InputState>; 6],
    display: bool,
    dirty: bool,
    menu: Option<Point<Pixels>>,
    gap: Option<usize>,
    custom: Option<Dimensions>,
    selected: usize,
    selection: Vec<usize>,
    anchor: usize,
    scroll: ScrollHandle,
    saving: bool,
    error: Option<&'static str>,
}

struct Dimensions {
    fields: [Entity<InputState>; 2],
    _subscriptions: Vec<Subscription>,
}

impl Dimensions {
    fn new(size: (u32, u32), window: &mut Window, cx: &mut Context<SearchView>) -> Self {
        let fields = [size.0, size.1].map(|n| input_state(n.to_string(), window, cx));
        let subscriptions = fields
            .iter()
            .map(|field| {
                cx.subscribe(field, |view, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let size = view
                            .review
                            .as_ref()
                            .and_then(|r| r.custom.as_ref())
                            .and_then(|custom| custom.value(cx));
                        if let Some(size) = size {
                            view.edit_review(cx, |r| r.update_size(size));
                        }
                    }
                })
            })
            .collect();
        Self {
            fields,
            _subscriptions: subscriptions,
        }
    }

    fn value(&self, cx: &App) -> Option<(u32, u32)> {
        let [w, h] = self.fields.each_ref().map(|field| {
            field
                .read(cx)
                .value()
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=16384).contains(n))
        });
        w.zip(h)
    }
}

#[derive(Clone)]
struct Drag {
    master: usize,
    section: Option<usize>,
    index: usize,
    text: String,
}
impl Render for Drag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .bg(theme.colors.selected)
            .text_color(theme.colors.text)
            .p(theme.metrics.space_sm)
            .child(self.text.clone())
    }
}

impl Review {
    pub(super) fn saving(&self) -> bool {
        self.saving
    }

    fn single(&mut self, master: usize) {
        self.selected = master;
        self.selection = vec![master];
        self.anchor = master;
    }
    fn visible(&self) -> Vec<usize> {
        let Ok(item) = self.preview_item() else {
            return vec![];
        };
        item.value["slides"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, page)| page["masterIndex"].as_u64().map_or(i, |n| n as usize))
            .collect()
    }
    fn select(&mut self, index: usize, master: usize, mods: Modifiers) {
        if mods.range {
            let visible = self.visible();
            if !mods.toggle {
                self.selection.clear();
            }
            for &i in visible
                .iter()
                .take(index.max(self.anchor) + 1)
                .skip(index.min(self.anchor))
            {
                if !self.selection.contains(&i) {
                    self.selection.push(i);
                }
            }
        } else {
            self.anchor = index;
            if !mods.toggle {
                self.selection.clear();
            }
            if let Some(pos) = self.selection.iter().position(|i| *i == master) {
                self.selection.remove(pos);
            } else {
                self.selection.push(master);
            }
        }
        self.selected = if self.selection.contains(&master) {
            master
        } else {
            self.selection.last().copied().unwrap_or(master)
        };
    }
    fn ids(&self) -> Vec<String> {
        self.selection
            .iter()
            .filter_map(|&i| self.pages[i]["id"].as_str().map(str::to_owned))
            .collect()
    }
    fn item(&self) -> Item {
        Item {
            id: "import-preview".into(),
            title: self.draft.title.clone(),
            arrangements: self.orders.clone(),
            value: Arc::new(json!({"slides":self.pages})),
        }
    }

    fn preview_item(&self) -> Result<Item, String> {
        let mut item = self.item();
        let Some(active) = self.orders.iter().find(|a| a.id == self.active) else {
            return Ok(item);
        };
        let pages = self
            .pages
            .iter()
            .enumerate()
            .map(|(i, page)| {
                let mut page = page.clone();
                page["masterIndex"] = json!(i);
                page
            })
            .collect::<Vec<_>>();
        let source = json!({"slides":pages,"arrangements":[{"id":active.id,"sectionIds":active.section_ids}]});
        let mut cues = orbit_host::Host::presentation_cues(&source, &active.id, None)?;
        let sections = presentation_sections(&item);
        let mut start = 0;
        for (index, id) in active.section_ids.iter().enumerate() {
            let count = sections
                .iter()
                .find(|s| &s.id == id)
                .ok_or("Unknown arrangement section")?
                .slide_count;
            let range = start..start + count;
            start += count;
            for page in cues.get_mut(range).ok_or("Missing arrangement section")? {
                page["orderIndex"] = json!(index);
            }
        }
        item.value = Arc::new(json!({"slides":cues}));
        Ok(item)
    }

    fn set_pages(&mut self, source: (Vec<Slide>, bool), t: Translator) {
        let (slides, order) = if source.1 {
            arrangement(&source.0)
        } else {
            (source.0.clone(), vec![])
        };
        self.orders.clear();
        self.active.clear();
        self.dirty = false;
        self.source = source;
        self.pages = slides
            .into_iter()
            .enumerate()
            .map(|(i, (text, group))| {
                let mut page = json!({"id":format!("slide-{}",i+1),"content":text});
                if let Some(id) = group {
                    page["groupId"] = json!(id);
                }
                page
            })
            .collect();
        self.update_size(self.draft.size);
        let sections = presentation_sections(&self.item());
        if !order.is_empty() {
            self.active = uuid::Uuid::new_v4().to_string();
            self.orders.push(Arrangement {
                id: self.active.clone(),
                name: t.t("search.defaultArrangement"),
                section_ids: order
                    .into_iter()
                    .map(|n| sections[n - 1].id.clone())
                    .collect(),
            });
        }
        self.single(0);
        self.menu = None;
        self.gap = None;
    }

    fn update_size(&mut self, size: (u32, u32)) {
        self.draft.size = size;
        for page in &mut self.pages {
            page["width"] = json!(size.0);
            page["height"] = json!(size.1);
        }
    }

    fn change_pages(&mut self, edit: impl FnOnce(&mut Vec<Value>)) {
        let before = presentation_sections(&self.item());
        edit(&mut self.pages);
        let after = presentation_sections(&self.item());
        // Keep repeats when a group is renamed, and insert new sections next to their neighbours.
        self.dirty = true;
        for a in &mut self.orders {
            let mut order = std::mem::take(&mut a.section_ids);
            for (i, old) in before.iter().enumerate() {
                if after.iter().any(|s| s.id == old.id) {
                    continue;
                }
                if let Some(new) = after
                    .get(i)
                    .filter(|s| !before.iter().any(|b| b.id == s.id))
                {
                    for id in &mut order {
                        if *id == old.id {
                            *id = new.id.clone();
                        }
                    }
                } else {
                    order.retain(|id| *id != old.id);
                }
            }
            for (i, s) in after.iter().enumerate() {
                if !before.iter().any(|old| old.id == s.id) && !order.contains(&s.id) {
                    let pos = after[i + 1..]
                        .iter()
                        .find_map(|next| order.iter().position(|id| *id == next.id))
                        .unwrap_or(order.len());
                    order.insert(pos, s.id.clone());
                }
            }
            a.section_ids = order;
        }
    }

    fn prepared(&self, cx: &App) -> Result<NewPresentation, &'static str> {
        let mut draft = self.draft.clone();
        if let Some(size) = &self.custom {
            draft.size = size.value(cx).ok_or("resolution.invalid")?;
        }
        let [title, artist, author, publisher, copyright_year, song_number] = self
            .metadata
            .each_ref()
            .map(|v| v.read(cx).value().to_string());
        let meta = song_metadata::Draft {
            title,
            author,
            publisher,
            copyright_year,
            song_number,
        };
        draft.lyric_metadata = song_metadata::apply(&json!({}), &meta)?["ccli"].clone();
        draft.lyric_metadata["artistCredits"] = json!(artist.trim());
        draft.lyric_metadata["display"] = json!(self.display);
        for page in &self.pages {
            draft.lyrics.push((
                page["content"].as_str().unwrap_or_default().to_owned(),
                orbit_host::authoring::slide_group_id(page),
            ));
            let mut completion = slide_authoring::read_completion(page);
            if let Some(target) = page["completionTargetCueId"].as_str() {
                let index = self
                    .pages
                    .iter()
                    .position(|p| p["id"] == target)
                    .ok_or("completion.targetInvalid")?;
                completion["completionTargetCueId"] = json!(format!("slide-{}", index + 1));
            }
            let mut options = json!({"transition":page["transition"],"shortcut":page["shortcut"],"completion":completion});
            if page["groupId"]
                .as_str()
                .is_some_and(orbit_host::authoring::is_local_group)
            {
                options["localGroup"] =
                    json!({"name":page["groupName"],"color":page["groupColor"]});
            }
            draft.lyric_options.push(options);
            draft.lyric_labels.push(if page["label"].is_string() {
                json!({"name":page["label"],"color":page["labelColor"]})
            } else {
                Value::Null
            });
        }
        draft.lyric_arrangements = self
            .orders
            .iter()
            .map(|a| json!({"name":a.name,"sectionIds":a.section_ids,"selected":a.id==self.active}))
            .collect();
        Ok(draft)
    }
}

impl SearchView {
    pub(super) fn next_song(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.lyrics else {
            return;
        };
        let source = editor.source(cx);
        let title = editor.title.read(cx).value().trim().to_owned();
        if title.is_empty() || source.0.is_empty() {
            return;
        }
        let content = self.runtime.content.read(cx);
        let theme_id = editor
            .theme_id
            .as_ref()
            .or(content.last_used_theme.as_ref())
            .cloned()
            .unwrap_or_default();
        let library = content
            .library(&self.runtime.ui.read(cx).selected_library_id)
            .or_else(|| content.libraries.first())
            .map(|l| l.id.clone())
            .unwrap_or_default();
        if self
            .review
            .as_ref()
            .is_some_and(|r| r.dirty && r.source != source)
        {
            let t = Runtime::translator(cx);
            let result = window.prompt(
                gpui::PromptLevel::Warning,
                &t.t("search.rebuild"),
                Some(&t.t("search.resetReview")),
                &[
                    gpui::PromptButton::new(t.t("search.rebuild")),
                    gpui::PromptButton::cancel(t.t("common.cancel")),
                ],
                cx,
            );
            cx.spawn_in(window, async move |owner, cx| {
                if matches!(result.await, Ok(0)) {
                    owner
                        .update_in(cx, |v, window, cx| {
                            if let Some(r) = &mut v.review {
                                r.dirty = false;
                            }
                            v.next_song(window, cx);
                        })
                        .ok();
                }
            })
            .detach();
            return;
        }
        let old = self.review.take();
        let mut review = old.unwrap_or_else(|| Review {
            source: (vec![], false),
            draft: NewPresentation {
                title: title.clone(),
                library_id: library,
                playlist_id: String::new(),
                placeholder_id: None,
                theme_id: theme_id.clone(),
                size: crate::resolution::COMMON[0],
                lyrics: vec![],
                lyric_labels: vec![],
                lyric_options: vec![],
                lyric_metadata: Value::Null,
                lyric_arrangements: vec![],
            },
            pages: vec![],
            orders: vec![],
            active: String::new(),
            display: false,
            dirty: false,
            menu: None,
            gap: None,
            custom: None,
            metadata: [title.as_str(), editor.artist.as_str(), "", "", "", ""]
                .map(|v| input_state(v, window, cx)),
            selected: 0,
            selection: vec![0],
            anchor: 0,
            scroll: ScrollHandle::new(),
            saving: false,
            error: None,
        });
        if review.source != source {
            review.set_pages(source, Runtime::translator(cx));
        }
        if review.metadata[0].read(cx).value().as_ref() == review.draft.title {
            review.metadata[0].update(cx, |field, cx| field.set_value(title.clone(), window, cx));
        }
        review.draft.title = title;
        review.draft.theme_id = theme_id;
        review.error = None;
        self.review = Some(review);
        self.arr_ui = Default::default();
        self.tab = 3;
        self.grid_scroll = UniformListScrollHandle::new();
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn back_to_song(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.as_ref().is_some_and(|r| r.saving) {
            return;
        }
        if self.tab == 4 {
            self.tab = 3;
        } else {
            self.tab = 2;
        }
        self.grid_scroll = UniformListScrollHandle::new();
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn edit_review(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Review)) {
        if let Some(review) = self.review.as_mut().filter(|r| !r.saving) {
            review.error = None;
            edit(review);
            cx.notify();
        }
    }

    fn save_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.review.as_mut().filter(|r| !r.saving) else {
            return;
        };
        let draft = match review.prepared(cx) {
            Ok(draft) => draft,
            Err(error) => {
                review.error = Some(error);
                cx.notify();
                return;
            }
        };
        if let Some(error) =
            document_actions::new_presentation_error(self.runtime.content.read(cx), &draft)
        {
            review.error = Some(error);
            cx.notify();
            return;
        }
        review.saving = true;
        cx.notify();
        let runtime = self.runtime.clone();
        let workspace = runtime.content.read(cx).workspace_path.clone();
        let decision = names::resolve(&runtime, &draft.library_id, &draft.title, window, cx);
        cx.spawn(async move |weak, cx| {
            let decision = decision.await;
            weak.update(cx, |view, cx| {
                if runtime.content.read(cx).workspace_path != workspace || decision.is_none() {
                    if let Some(r) = &mut view.review {
                        r.saving = false;
                    }
                    cx.notify();
                    return;
                }
                let Some(duplicate) = decision else {
                    return;
                };
                let owner = cx.weak_entity();
                let review = view.review.take();
                let lyrics = view.lyrics.take();
                runtime.search.update(cx, |search, cx| {
                    search.open = false;
                    cx.notify();
                });
                document_actions::create_presentation(
                    &runtime,
                    cx,
                    draft,
                    duplicate,
                    move |saved, cx| {
                        if saved {
                            return;
                        }
                        let _ = owner.update(cx, |view, cx| {
                            if view.runtime.content.read(cx).workspace_path != workspace
                                || view.review.is_some()
                                || view.lyrics.is_some()
                            {
                                return;
                            }
                            view.review = review;
                            view.lyrics = lyrics;
                            if let Some(r) = &mut view.review {
                                r.saving = false;
                                r.error = Some("newPresentation.saveFailed");
                            }
                            view.tab = 4;
                            view.runtime.search.update(cx, |search, cx| {
                                search.open = true;
                                cx.notify();
                            });
                            cx.notify();
                        });
                    },
                )
                .detach();
            })
            .ok();
        })
        .detach();
    }

    fn destination(&self, r: &Review, t: Translator, cx: &mut Context<Self>) -> gpui::Div {
        let m = cx.theme().metrics;
        let content = self.runtime.content.read(cx);
        let libraries = content
            .libraries
            .iter()
            .map(|l| SelectOption::new(l.id.clone(), l.title.clone()))
            .collect();
        let mut playlists = vec![SelectOption::new(
            String::new(),
            t.t("newPresentation.noPlaylist"),
        )];
        playlists.extend(
            content
                .playlists
                .iter()
                .filter(|p| !p.is_folder())
                .map(|p| SelectOption::new(p.id.clone(), p.title.clone())),
        );
        let field = |key, id, options, value, apply: fn(&mut Review, String)| {
            let weak = cx.weak_entity();
            Field::new(
                t.t(key),
                Select::new(id, options, value)
                    .checked_options()
                    .compact()
                    .label(t.t(key))
                    .disabled(r.saving)
                    .scrollbar(8)
                    .on_change(move |value, _, cx| {
                        weak.update(cx, |view, cx| view.edit_review(cx, |r| apply(r, value)))
                            .ok();
                    }),
            )
        };
        let owner = cx.weak_entity();
        let size = crate::resolution::select("review-size", Some(r.draft.size), &self.runtime, cx)
            .checked_options()
            .scrollbar(8)
            .disabled(r.saving)
            .on_change(move |size, window, cx| {
                owner
                    .update(cx, |view, cx| {
                        let custom = if size == crate::resolution::CUSTOM {
                            view.review
                                .as_ref()
                                .map(|r| r.draft.size)
                                .map(|size| Dimensions::new(size, window, cx))
                        } else {
                            None
                        };
                        view.edit_review(cx, |r| {
                            r.custom = custom;
                            if size != crate::resolution::CUSTOM {
                                r.update_size(size);
                            }
                        });
                    })
                    .ok();
            });
        div()
            .flex()
            .flex_col()
            .gap(m.space_sm)
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(t.t("theme.size")),
            )
            .child(size)
            .children(r.custom.as_ref().map(|custom| {
                div().flex().gap(m.space_sm).children(
                    ["capture.width", "capture.height"]
                        .into_iter()
                        .zip(&custom.fields)
                        .map(|(key, input)| {
                            div().flex_1().min_w_0().child(Field::new(
                                t.t(key),
                                NumberInput::new(key, input)
                                    .label(t.t(key))
                                    .range(1., 16384.)
                                    .step(1.)
                                    .stepper()
                                    .disabled(r.saving),
                            ))
                        }),
                )
            }))
            .child(
                div()
                    .mt(m.space_sm)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(t.t("clipboardImport.destination")),
            )
            .child(field(
                "collections.menu.library",
                "review-library",
                libraries,
                r.draft.library_id.clone(),
                |r, v| r.draft.library_id = v,
            ))
            .child(field(
                "collections.menu.playlist",
                "review-playlist",
                playlists,
                r.draft.playlist_id.clone(),
                |r, v| r.draft.playlist_id = v,
            ))
    }
}

impl gpui::EventEmitter<crate::cues::SlideMenuRequest> for SearchView {}

impl SlideEditor for SearchView {
    fn editor(&self) -> &Option<Editor> {
        &self.arr_ui.quick_edit
    }
    fn editor_mut(&mut self) -> &mut Option<Editor> {
        &mut self.arr_ui.quick_edit
    }
    fn runtime(&self) -> &Runtime {
        &self.runtime
    }
    fn restore_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }
    fn assign_labels(
        &mut self,
        _: &str,
        slides: Vec<String>,
        label: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.edit_review(cx, |r| {
            for page in &mut r.pages {
                if !slides.iter().any(|id| page["id"] == *id) {
                    continue;
                }
                if let Some((name, color)) = &label {
                    page["label"] = json!(name);
                    page["labelColor"] = json!(color);
                } else if let Some(obj) = page.as_object_mut() {
                    obj.remove("label");
                    obj.remove("labelColor");
                }
            }
            r.dirty = true;
        });
    }
    fn assign_group(&mut self, _: &str, slide: &str, id: Option<&str>, cx: &mut Context<Self>) {
        let op = match id {
            Some(id) => json!({"type":"setSlideGroup","slideId":slide,"groupId":id}),
            None => json!({"type":"ungroupSlide","slideId":slide}),
        };
        self.apply_review_group(op, cx);
    }
    fn assign_local(
        &mut self,
        _: &str,
        slide: &str,
        id: &str,
        name: &str,
        color: &str,
        cx: &mut Context<Self>,
    ) {
        self.apply_review_group(json!({"type":"setLocalSlideGroup","slideId":slide,"groupId":id,"name":name,"color":color}),cx);
    }
    fn create_quick_group(
        &mut self,
        item: &str,
        slide: &str,
        name: &str,
        color: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(review) = self.review.as_mut().filter(|r| !r.saving) else {
            return;
        };
        // The global preset must have its host-assigned ID before the song can be saved.
        review.saving = true;
        cx.notify();
        let task = crate::settings::create_group(&self.runtime, name, color, None, cx);
        let (item, slide) = (item.to_owned(), slide.to_owned());
        cx.spawn(async move |owner, cx| {
            let result = task.await;
            let _ = owner.update(cx, |view, cx| {
                let Some(review) = view.review.as_mut() else {
                    return;
                };
                review.saving = false;
                if let Some(id) = result
                    .as_ref()
                    .ok()
                    .and_then(|v| v["createdGroupId"].as_str())
                {
                    view.assign_group(&item, &slide, Some(id), cx);
                } else {
                    view.edit_review(cx, |r| r.error = Some("search.groupFailed"));
                }
            });
        })
        .detach();
    }
}

impl SearchView {
    fn apply_review_group(&mut self, op: Value, cx: &mut Context<Self>) {
        self.edit_review(cx, |r| {
            let mut item = json!({"slides":r.pages});
            if preview_slide_group(&mut item, &op).is_err() {
                r.error = Some("search.groupFailed");
                return;
            }
            if let Some(pages) = item["slides"].as_array() {
                r.change_pages(|p| p.clone_from(pages));
            }
        });
    }
}
