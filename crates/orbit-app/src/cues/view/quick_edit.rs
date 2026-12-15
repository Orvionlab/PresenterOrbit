use super::*;
use orbit_ui::controls::{CheckboxField, ColorPicker};

#[derive(Clone)]
pub(crate) enum Target {
    Labels(String, Vec<String>),
    Group {
        item: String,
        slide: String,
        id: String,
        name: String,
        color: String,
    },
    NewGroup(String, String),
}

#[derive(Clone)]
pub(crate) struct Preset {
    id: String,
    name: String,
    color: String,
}

pub(crate) struct Editor {
    local_id: String,
    global: bool,
    confirmed: bool,
    dropdown: Option<gpui::Bounds<Pixels>>,
    picked: Option<Preset>,
    target: Target,
    anchor: Point<Pixels>,
    name: Entity<InputState>,
    color: String,
    _subscription: Subscription,
}

pub(super) fn settings_item<V: SlideEditor>(panel: &'static str, cx: &Context<V>) -> MenuEntry {
    let owner = cx.weak_entity();
    MenuItem::new(cx.global::<Translator>().t("settings.title"))
        .on_click(move |_, _, cx| {
            let _ = owner.update(cx, |_, cx| cx.emit(SlideMenuRequest::Settings(panel)));
        })
        .into()
}

pub(super) fn new_group_item<V: SlideEditor>(
    item: &str,
    slide: &str,
    anchor: Point<Pixels>,
    cx: &Context<V>,
) -> MenuEntry {
    let name = cx.global::<Translator>().t("settings.groups.defaultName");
    editor_item(
        name.clone(),
        Target::NewGroup(item.into(), slide.into()),
        name,
        crate::settings::DEFAULT_GROUP_COLOR.into(),
        anchor,
        cx,
    )
}

pub(super) fn edit_item<V: SlideEditor>(
    target: Target,
    name: &str,
    color: &str,
    anchor: Point<Pixels>,
    cx: &Context<V>,
) -> MenuEntry {
    let key = if matches!(target, Target::Labels(..)) {
        "cue.menu.editLabel"
    } else {
        "cue.menu.editGroups"
    };
    editor_item(
        cx.global::<Translator>().t(key),
        target,
        name.into(),
        color.into(),
        anchor,
        cx,
    )
}

fn editor_item<V: SlideEditor>(
    title: String,
    target: Target,
    name: String,
    color: String,
    anchor: Point<Pixels>,
    cx: &Context<V>,
) -> MenuEntry {
    let owner = cx.weak_entity();
    MenuItem::new(title)
        .on_click(move |_, window, cx| {
            let _ = owner.update(cx, |view, cx| {
                let input = input_state(name.clone(), window, cx);
                let subscription =
                    cx.subscribe_in(&input, window, |view, _, event: &InputEvent, window, cx| {
                        match event {
                            InputEvent::PressEnter { .. } => {
                                view.apply_quick_edit(true, window, cx)
                            }
                            InputEvent::Change => {
                                if let Some(editor) = view.editor_mut() {
                                    editor.confirmed = false;
                                }
                                cx.notify()
                            }
                            _ => {}
                        }
                    });
                input.update(cx, |state, cx| {
                    state.focus(window, cx);
                    state.select_all(window, cx);
                });
                *view.editor_mut() = Some(Editor {
                    target: target.clone(),
                    local_id: match &target {
                        Target::Group { id, .. } if orbit_host::authoring::is_local_group(id) => {
                            id.clone()
                        }
                        _ => {
                            orbit_host::authoring::local_group_id(&uuid::Uuid::new_v4().to_string())
                        }
                    },
                    global: false,
                    confirmed: false,
                    dropdown: None,
                    picked: None,
                    anchor,
                    name: input,
                    color: color.clone(),
                    _subscription: subscription,
                });
                cx.notify();
            });
        })
        .into()
}

impl SlideEditor for CueView {
    fn editor(&self) -> &Option<Editor> {
        &self.quick_edit
    }
    fn editor_mut(&mut self) -> &mut Option<Editor> {
        &mut self.quick_edit
    }
    fn runtime(&self) -> &Runtime {
        &self.runtime
    }
    fn restore_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }
    fn assign_labels(
        &mut self,
        item: &str,
        slides: Vec<String>,
        label: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        actions::set_slide_labels(&self.runtime, cx, item, slides, label);
    }
    fn assign_group(&mut self, item: &str, slide: &str, id: Option<&str>, cx: &mut Context<Self>) {
        actions::set_slide_group(&self.runtime, item, slide, id, cx);
    }
    fn assign_local(
        &mut self,
        item: &str,
        slide: &str,
        id: &str,
        name: &str,
        color: &str,
        cx: &mut Context<Self>,
    ) {
        actions::set_local_slide_group(&self.runtime, item, slide, id, name, color, cx);
    }
    fn create_quick_group(
        &mut self,
        item: &str,
        slide: &str,
        name: &str,
        color: &str,
        cx: &mut Context<Self>,
    ) {
        let task =
            crate::settings::create_group(&self.runtime, name, color, Some((item, slide)), cx);
        self.report_quick_edit(task, cx);
    }
}

pub(crate) trait SlideEditor:
    Sized + 'static + gpui::EventEmitter<SlideMenuRequest>
{
    fn editor(&self) -> &Option<Editor>;
    fn editor_mut(&mut self) -> &mut Option<Editor>;
    fn runtime(&self) -> &Runtime;
    fn restore_focus(&self, window: &mut Window, cx: &mut Context<Self>);
    fn assign_labels(
        &mut self,
        item: &str,
        slides: Vec<String>,
        label: Option<(String, String)>,
        cx: &mut Context<Self>,
    );
    fn assign_group(&mut self, item: &str, slide: &str, id: Option<&str>, cx: &mut Context<Self>);
    fn assign_local(
        &mut self,
        item: &str,
        slide: &str,
        id: &str,
        name: &str,
        color: &str,
        cx: &mut Context<Self>,
    );
    fn create_quick_group(
        &mut self,
        item: &str,
        slide: &str,
        name: &str,
        color: &str,
        cx: &mut Context<Self>,
    );

    fn dismiss_quick_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        *self.editor_mut() = None;
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn apply_quick_edit(&mut self, close: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor_mut().as_mut() else {
            return;
        };
        let name = editor.name.read(cx).value().trim().to_owned();
        if editor.confirmed || name.is_empty() {
            if editor.confirmed || !close {
                self.dismiss_quick_edit(window, cx);
            }
            return;
        }
        let local_id = editor.local_id.clone();
        let (target, color, picked, global) = (
            editor.target.clone(),
            editor.color.clone(),
            editor.picked.clone(),
            editor.global,
        );
        if close {
            self.dismiss_quick_edit(window, cx);
        } else {
            editor.confirmed = true;
            cx.notify();
        }

        match target {
            Target::Labels(item, slides) => {
                if global {
                    self.save_global_label(&name, &color, cx);
                }
                self.assign_labels(&item, slides, Some((name, color)), cx)
            }
            Target::Group {
                name: ref old_name,
                color: ref old_color,
                ..
            } if !global && picked.is_none() && old_name == &name && old_color == &color => {}
            Target::NewGroup(item, slide) | Target::Group { item, slide, .. } => {
                if global {
                    self.create_quick_group(&item, &slide, &name, &color, cx);
                } else if let Some(preset) =
                    picked.filter(|p| p.name == name && p.color.eq_ignore_ascii_case(&color))
                {
                    self.assign_group(&item, &slide, Some(&preset.id), cx);
                } else {
                    self.assign_local(&item, &slide, &local_id, &name, &color, cx);
                }
            }
        }
    }

    fn save_global_label(&self, name: &str, color: &str, cx: &mut Context<Self>) {
        let settings = crate::settings::persist::shown(self.runtime(), cx);
        let mut labels = crate::settings::slide_labels(&settings["generalSettings"]);
        if let Some(existing) = labels.iter_mut().find(|label| label.name == name) {
            if existing.color == color {
                return;
            }
            existing.color = color.into();
        } else {
            labels = crate::settings::add_label(&labels, name);
            if let Some(label) = labels.last_mut() {
                label.name = name.into();
                label.color = color.into();
            }
        }
        let payload = crate::settings::persist::general_payload(
            &settings,
            &json!({"slideLabels":crate::settings::labels_json(&labels)}),
        );
        self.report_quick_edit(
            crate::settings::persist::save(self.runtime(), cx, payload),
            cx,
        );
    }

    fn report_quick_edit(&self, task: gpui::Task<Result<Value, String>>, cx: &mut Context<Self>) {
        let runtime = self.runtime().clone();
        cx.spawn(async move |_, cx| {
            if let Err(error) = task.await {
                cx.update(|cx| actions::error(&runtime, cx, error));
            }
        })
        .detach();
    }

    fn quick_presets(&self, target: &Target, cx: &App) -> Vec<Preset> {
        let output = self.runtime().output.read(cx);
        if matches!(target, Target::Labels(..)) {
            return crate::settings::slide_labels(&output.settings["generalSettings"])
                .into_iter()
                .map(|label| Preset {
                    id: label.id,
                    name: label.name,
                    color: label.color,
                })
                .collect();
        }
        let groups = output
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot["groupSettings"].as_object());
        slide_menu::ordered_groups(groups)
            .into_iter()
            .map(|(id, group)| Preset {
                id: id.clone(),
                name: group["name"].as_str().unwrap_or(id).into(),
                color: group["color"]
                    .as_str()
                    .unwrap_or(crate::settings::DEFAULT_GROUP_COLOR)
                    .into(),
            })
            .collect()
    }

    fn quick_name_field(
        &self,
        editor: &Editor,
        label: String,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let m = cx.theme().metrics;
        let bounds = Rc::new(Cell::new(None));
        let measured = bounds.clone();
        let presets = self.quick_presets(&editor.target, cx);
        let empty = presets.is_empty();
        let menu = editor.dropdown.map(|anchor| {
            let name = editor.name.read(cx).value();
            let entries = presets
                .into_iter()
                .map(|preset| {
                    slide_menu::colored_choice(&preset.name, parse_hex_color(&preset.color), cx)
                        .checked(
                            name.as_ref() == preset.name
                                && editor.color.eq_ignore_ascii_case(&preset.color),
                        )
                        .on_click(cx.processor(move |view, _, window, cx| {
                            if let Some(editor) = view.editor_mut() {
                                editor.name.update(cx, |state, cx| {
                                    state.set_value(preset.name.clone(), window, cx);
                                    state.select_all(window, cx);
                                });
                                editor.confirmed = false;
                                editor.color = preset.color.clone();
                                editor.picked = Some(preset.clone());
                                cx.notify();
                            }
                        }))
                        .into()
                })
                .collect();
            ContextMenu::new(
                "cue-edit-presets",
                anchor.bottom_left(),
                entries,
                cx.processor(|view, _, window, cx| {
                    if let Some(editor) = view.editor_mut() {
                        editor.dropdown = None;
                        editor.name.read(cx).focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }
                }),
            )
            .attached_to(anchor)
            .width(anchor.size.width)
            .max_height(m.row_height * 10.)
        });
        div()
            .relative()
            .flex()
            .items_center()
            .child(
                gpui::canvas(move |rect, _, _| measured.set(Some(rect)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div().w(m.control_height * 6.).child(
                    TextInput::new("cue-edit-name", &editor.name)
                        .label(label.clone())
                        .compact(),
                ),
            )
            .child(
                IconButton::new("cue-edit-dropdown", "chevron-down", label)
                    .variant(ButtonVariant::Secondary)
                    .selected(menu.is_some())
                    .disabled(empty)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(editor) = view.editor_mut() {
                            editor.dropdown = bounds.get();
                            cx.notify();
                        }
                    })),
            )
            .children(menu)
    }

    fn quick_editor(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let editor = self.editor().as_ref()?;
        let theme = *cx.theme();
        let m = theme.metrics;
        let t = cx.global::<Translator>();
        let (name, color) = match editor.target {
            Target::Labels(..) => ("settings.slideLabels.name", "settings.slideLabels.color"),
            _ => ("settings.groups.name", "settings.groups.color"),
        };
        let row = div()
            .flex()
            .items_center()
            .gap(m.space_xs)
            .child(self.quick_name_field(editor, t.t(name), cx))
            .child(
                ColorPicker::new("cue-edit-color", t.t(color), editor.color.clone())
                    .compact()
                    .close_on_selection()
                    .on_change(cx.processor(|view, value, _, cx| {
                        if let Some(editor) = view.editor_mut() {
                            editor.confirmed = false;
                            editor.color = value;
                            cx.notify();
                        }
                    })),
            );
        let panel = div()
            .flex()
            .flex_col()
            .gap(m.space_xs)
            .p(m.space_snug)
            .bg(theme.colors.popover_bg)
            .border_1()
            .border_color(theme.colors.border)
            .rounded(m.radius_md)
            .child(row)
            .child(
                CheckboxField::new(
                    "cue-edit-global",
                    t.t(if matches!(editor.target, Target::Labels(..)) {
                        "cue.saveGlobalLabel"
                    } else {
                        "cue.saveGlobalGroup"
                    }),
                    editor.global,
                )
                .compact()
                .on_change(cx.processor(|view, checked, window, cx| {
                    if let Some(editor) = view.editor_mut() {
                        editor.global = checked;
                        editor.confirmed = false;
                        editor.name.read(cx).focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }
                })),
            );
        let anchor = editor.anchor;
        let pointer = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let inset = m.space_md.min(bounds.size.width / 2.);
                let x = anchor
                    .x
                    .clamp(bounds.left() + inset, bounds.right() - inset);
                let mut path = gpui::PathBuilder::fill();
                path.move_to(gpui::point(x - m.space_sm, bounds.bottom()));
                path.line_to(gpui::point(x, bounds.top()));
                path.line_to(gpui::point(x + m.space_sm, bounds.bottom()));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, theme.colors.popover_bg);
                }
            },
        )
        .w_full()
        .h(m.space_sm);
        let popup = Popover::new("cue-quick-edit", div().size_0())
            .anchor(gpui::Anchor::TopCenter)
            .content(div().flex().flex_col().child(pointer).child(panel))
            .on_outside_press(
                cx.processor(|view, _, window, cx| view.apply_quick_edit(false, window, cx)),
            )
            .on_dismiss(cx.processor(|view, _, window, cx| view.dismiss_quick_edit(window, cx)));
        Some(
            gpui::anchored()
                .position(editor.anchor)
                .child(popup)
                .into_any_element(),
        )
    }
}
