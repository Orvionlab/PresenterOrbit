//! The Build tab: the transitions of the selected object and the build order of the slide.
use super::object::take;
use super::*;
use crate::canvas::builds::{self, Entry, Slot};
use crate::collections::selection::{next_id_selection, Modifiers};
use crate::transitions::TransitionDefaults;

#[derive(Clone)]
struct BuildDrag {
    from: usize,
    ids: Vec<String>,
    title: SharedString,
}

impl gpui::Render for BuildDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        div()
            .px(theme.metrics.space_sm)
            .py(theme.metrics.space_2xs)
            .bg(theme.colors.popover_bg)
            .text_color(theme.colors.text)
            .text_size(theme.metrics.font_sm)
            .child(self.title.clone())
    }
}

impl SlideCanvas {
    pub(super) fn build_inspector(
        &mut self,
        mut body: gpui::Stateful<gpui::Div>,
        mut specs: Vec<Spec>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let delivery = [
            take(&mut specs, "buildDelivery"),
            take(&mut specs, "buildFrom"),
        ];
        let (out, mut specs): (Vec<_>, Vec<_>) = specs
            .into_iter()
            .partition(|field| field.key.starts_with("buildOut"));
        specs.extend(delivery.into_iter().flatten());
        for (prefix, fields) in [("build", specs), ("buildOut", out)] {
            let mut section = div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(theme.metrics.space_xs)
                .py(theme.metrics.space_xs)
                .border_b_1()
                .border_color(theme.colors.border)
                .children(self.build_transition(prefix, cx));
            for field in fields {
                section = section.child(self.object_field(field, window, cx));
            }
            body = body.child(section);
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(body)
                    .child(Scrollbar::vertical(
                        "editor-inspector-scroll",
                        &self.editor.inspector_scroll,
                    )),
            )
            .child(self.build_order(window, cx))
            .into_any_element()
    }

    fn build_transition(
        &mut self,
        prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TransitionDefaults>> {
        let layer = &self.slide["layers"][self.selected?];
        let layer_id = layer["id"].as_str()?.to_string();
        let value = builds::transition(&layer[prefix]);
        let slide_id = self.slide_id.clone();
        let id = format!("{}/{slide_id}/{layer_id}/{prefix}", self.theme_id);
        let known = self.editor.build_transitions.get(prefix);
        let transition = match known.filter(|known| known.read(cx).is_for_media(&id)) {
            Some(known) => known.clone(),
            None => {
                let runtime = self.runtime.clone();
                let text = editing::is_text(layer);
                let label = cx.global::<Translator>().t(if prefix == "build" {
                    "build.enabled"
                } else {
                    "build.out.enabled"
                });
                let owner = cx.weak_entity();
                let created = cx.new(|cx| {
                    TransitionDefaults::for_build(
                        runtime,
                        id,
                        label,
                        text,
                        Rc::new(move |value, cx| {
                            let _ = owner.update(cx, |view, cx| {
                                let same = view.slide_id == slide_id
                                    && view.selected.is_some_and(|index| {
                                        view.slide["layers"][index]["id"] == layer_id.as_str()
                                    });
                                if same {
                                    let field = Spec::new(
                                        &format!("{prefix}Transition"),
                                        Target::Build,
                                        Kind::Readonly,
                                        Value::Null,
                                    );
                                    view.patch_inspector(&field, value, cx);
                                }
                            });
                        }),
                        cx,
                    )
                });
                self.editor
                    .build_transitions
                    .insert(prefix, created.clone());
                created
            }
        };
        let disabled = self.document_controls_disabled();
        transition.update(cx, |transition, cx| {
            transition.sync_build(value, disabled, cx)
        });
        Some(transition)
    }

    /// Applies a field of the Build tab. Start and delay belong to the selected rows of the build order.
    pub(super) fn patch_build(
        &mut self,
        key: &str,
        value: Value,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        let selection = &self.editor.build_selection;
        let result = match key {
            "buildStart" => builds::set_start(&self.slide, selection, value.as_str().unwrap_or("")),
            "buildDelay" => builds::set_delay(&self.slide, selection, &value),
            _ => {
                let index = self.selected.ok_or("Select an object.")?;
                self.editor.build_scope.clear();
                if let Some((prefix, name)) = key.split_once("Variable:") {
                    let mut slide = (*self.slide).clone();
                    for layer in builds::members(&self.slide, index) {
                        let transition = &mut slide["layers"][layer][prefix]["transition"];
                        if !transition["variables"].is_object() {
                            transition["variables"] = json!({});
                        }
                        transition["variables"][name] = value.clone();
                    }
                    Ok(slide)
                } else {
                    builds::patch(&self.slide, index, key, value)
                }
            }
        };
        result.map_err(|error| {
            if error == builds::ORDER_INVALID {
                cx.global::<Translator>().t(&error)
            } else {
                error
            }
        })
    }

    fn canvas_selection_key(&self) -> String {
        format!(
            "{}:{:?}:{:?}",
            self.slide_id, self.selected, self.additional_selection
        )
    }

    fn is_build_selected(&self, entry: &Entry) -> bool {
        builds::layers_of(&self.slide, entry.layer, entry.slot)
            .into_iter()
            .any(|layer| self.is_layer_selected(layer))
    }

    fn select_build(
        &mut self,
        order: &[Entry],
        index: usize,
        modifiers: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<_> = order.iter().map(|entry| entry.id.as_str()).collect();
        let selection = next_id_selection(
            &ids,
            std::mem::take(&mut self.editor.build_selection),
            self.editor.build_anchor,
            &order[index].id,
            index,
            Modifiers::from(modifiers),
        );
        if !modifiers.shift || self.editor.build_anchor.is_none() {
            self.editor.build_anchor = Some(index);
        }
        let shown = selection
            .iter()
            .find(|id| **id == order[index].id)
            .or(selection.last());
        let layer = order
            .iter()
            .find(|entry| Some(&entry.id) == shown)
            .map(|entry| entry.layer);
        self.editor.build_selection = selection;
        self.select_only(layer);
        self.editor.tab = "build".into();
        self.editor.build_scope = self.canvas_selection_key();
        self.editor.scope.clear();
        cx.notify();
    }

    pub(in crate::canvas) fn build_order(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let order = Rc::new(builds::order(&self.slide));
        let key = self.canvas_selection_key();
        if self.editor.build_scope != key {
            self.editor.build_selection = order
                .iter()
                .filter(|entry| self.is_build_selected(entry))
                .map(|entry| entry.id.clone())
                .collect();
            self.editor.build_anchor = order.iter().position(|entry| self.is_build_selected(entry));
            self.editor.build_scope = key;
            self.editor.inputs.remove("buildDelay");
        }
        self.editor
            .build_selection
            .retain(|id| order.iter().any(|entry| entry.id == *id));
        let disabled = self.document_controls_disabled();
        let row_height = theme.metrics.control_height_compact;
        let gap = theme.metrics.space_xs;
        let view_height = self.editor.build_scroll.bounds().size.height;
        let scrolls =
            view_height > px(0.) && (row_height + gap) * order.len() as f32 + gap > view_height;
        let mut list = div()
            .id("build-order-list")
            .debug_selector(|| "build-order-list".into())
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.editor.build_scroll)
            .flex()
            .flex_col()
            .gap(gap)
            .py(gap)
            .pl(theme.metrics.space_sm)
            .when(scrolls, |list| list.pr(theme.metrics.scrollbar_width()));
        let first_selected = order
            .iter()
            .position(|entry| self.editor.build_selection.contains(&entry.id))
            .unwrap_or(0);
        for (index, entry) in order.iter().enumerate() {
            let selected = self.editor.build_selection.contains(&entry.id);
            let title: SharedString = builds::title(&self.slide, entry).into();
            let layer = &self.slide["layers"][entry.layer];
            let build = &layer[if entry.slot == Slot::Out {
                "buildOut"
            } else {
                "build"
            }];
            let effect = build["transition"]["effectId"].as_str().and_then(|id| {
                orbit_host::native_transitions::catalog_entry(id).map(|entry| entry.name)
            });
            let cut = t.t("transition.default.cut");
            let effect = t.format(
                if entry.slot == Slot::Out {
                    "build.row.out"
                } else {
                    "build.row.in"
                },
                &[(
                    "effect",
                    effect.filter(|name| *name != "Cut").unwrap_or(&cut),
                )],
            );
            let drag = BuildDrag {
                from: if selected { first_selected } else { index },
                ids: if selected {
                    self.editor.build_selection.clone()
                } else {
                    vec![entry.id.clone()]
                },
                title: title.clone(),
            };
            let target = entry.id.clone();
            let rows = order.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("build-order-{index}")))
                    .debug_selector(move || format!("build-order-{index}"))
                    .role(gpui::Role::Button)
                    .aria_label(format!("{}. {title}, {effect}", index + 1))
                    .aria_selected(selected)
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(row_height)
                    .text_size(theme.metrics.font_sm)
                    .text_color(theme.colors.text)
                    .child(
                        div()
                            .flex_none()
                            .min_w(theme.metrics.space_lg + theme.metrics.space_xs)
                            .child((index + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .items_center()
                            .gap(theme.metrics.space_sm)
                            .px(theme.metrics.space_sm)
                            .border_1()
                            .border_color(theme.colors.border)
                            .rounded(theme.metrics.radius_sm)
                            .when(selected, |row| {
                                row.bg(theme.colors.selected)
                                    .text_color(theme.colors.accent_text)
                            })
                            .when(!selected, |row| {
                                row.hover(|style| style.bg(theme.colors.accent_soft))
                            })
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .child(div().flex_none().child(effect)),
                    )
                    .on_click(cx.listener(move |view, event: &gpui::ClickEvent, _, cx| {
                        view.select_build(&rows, index, event.modifiers(), cx)
                    }))
                    .when(!disabled, |row| {
                        row.on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                            .drag_over::<BuildDrag>(move |style, drag, _, _| {
                                let style = style.border_color(theme.colors.accent);
                                if drag.from < index {
                                    style.border_b_2()
                                } else {
                                    style.border_t_2()
                                }
                            })
                            .on_drop::<BuildDrag>(cx.listener(
                                move |view, drag: &BuildDrag, _, cx| match builds::reorder(
                                    &view.slide,
                                    &drag.ids,
                                    &target,
                                ) {
                                    Ok(slide) if slide != *view.slide => view.draft(slide, cx),
                                    Ok(_) => {}
                                    Err(error) => {
                                        view.status = cx.global::<Translator>().t(&error);
                                        cx.notify();
                                    }
                                },
                            ))
                    }),
            );
        }
        let chosen: Vec<_> = order
            .iter()
            .enumerate()
            .filter(|(_, entry)| self.editor.build_selection.contains(&entry.id))
            .collect();
        let first = chosen.first().map(|(_, entry)| *entry);
        let start = first
            .filter(|first| chosen.iter().all(|(_, entry)| entry.start == first.start))
            .map_or(Value::Null, |entry| json!(entry.start));
        let delay = first
            .filter(|first| chosen.iter().all(|(_, entry)| entry.delay == first.delay))
            .map_or(Value::Null, |entry| editing::numeric(entry.delay));
        // Nothing runs before the first row except the slide itself.
        let options: &[(&str, &str)] = if chosen.iter().all(|(index, _)| *index == 0) {
            &[
                (builds::ON_CLICK, "build.onClick"),
                (builds::AFTER_PREVIOUS, "build.afterTransition"),
                (builds::WITH_SLIDE, "build.withSlide"),
            ]
        } else {
            &[
                (builds::ON_CLICK, "build.onClick"),
                (builds::WITH_PREVIOUS, "build.withPrevious"),
                (builds::AFTER_PREVIOUS, "build.afterPrevious"),
                (builds::WITH_SLIDE, "build.withSlide"),
            ]
        };
        let mut start = Spec::new(
            "buildStart",
            Target::Build,
            catalog::labeled(options),
            start,
        )
        .named(&t.t("build.start"));
        let mut delay = Spec::new(
            "buildDelay",
            Target::Build,
            Kind::Number(0., 100000.),
            delay,
        )
        .named(&t.t("build.delay"));
        start.disabled = chosen.is_empty();
        delay.disabled = chosen.is_empty();
        div()
            .debug_selector(|| "build-order".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(theme.colors.border)
            .child(PanelHeader::new(t.t("theme.inspector.buildOrder")))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(Scrollbar::scroll_on_drag(&self.editor.build_scroll))
                    .child(Scrollbar::vertical(
                        "build-order-scroll",
                        &self.editor.build_scroll,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(theme.metrics.space_sm)
                    .p(theme.metrics.space_sm)
                    .border_t_1()
                    .border_color(theme.colors.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.object_field(start, window, cx)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(theme.metrics.control_height * 3.5)
                            .child(self.object_field(delay, window, cx)),
                    ),
            )
            .into_any_element()
    }
}
