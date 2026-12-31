use super::*;
use gpui::{App, Bounds};
use orbit_ui::controls::{input_state, ContextMenu, MenuEntry, MenuItem, TextInput};

fn message_title(title: &str, t: Translator) -> String {
    if title.trim().is_empty() {
        t.t("automation.messages.new")
    } else {
        title.to_owned()
    }
}

const DURATIONS: [u8; 7] = [5, 10, 15, 20, 30, 45, 60];

fn dismiss_label(seconds: f64, t: Translator) -> String {
    t.format(
        "automation.messages.dismissSeconds",
        &[("seconds", &seconds.to_string())],
    )
}

fn dismiss_mode(draft: &Value) -> &str {
    draft["clearType"].as_str().unwrap_or_else(|| {
        if dismiss_duration(draft).is_some() {
            "after-time"
        } else {
            "manual"
        }
    })
}

fn dismiss_duration(draft: &Value) -> Option<f64> {
    draft["clearAfterSeconds"]
        .as_f64()
        .filter(|seconds| *seconds > 0.)
}

#[derive(Clone, Copy)]
enum MessageAction {
    Rename,
    Cut,
    Copy,
    Paste,
    Duplicate,
    Delete,
}
use MessageAction::*;

impl Panels {
    pub(super) fn message_picker_trigger(
        &self,
        rows: &[(String, String)],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let t = Runtime::translator(cx);
        let label = rows
            .iter()
            .find(|(id, _)| self.form.draft["id"] == id.as_str())
            .map_or_else(
                || t.t("automation.messages.title"),
                |(_, title)| message_title(title, t),
            );
        let bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::default()));
        let placed = bounds.clone();
        div().flex().flex_col().items_start().child(
            div()
                .relative()
                .min_w_0()
                .max_w_full()
                .child(
                    gpui::canvas(move |area, _, _| placed.set(area), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
                .child(
                    ActionButton::new("message-picker", label)
                        .compact()
                        .variant(ButtonVariant::Ghost)
                        .picker_trigger()
                        .disabled(rows.is_empty())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.message_picker =
                                this.message_picker.is_none().then(|| bounds.get());
                            cx.notify();
                        })),
                ),
        )
    }

    pub(super) fn message_picker_menu(
        &self,
        rows: &[(String, String)],
        cx: &Context<Self>,
    ) -> Option<ContextMenu> {
        let bounds = self.message_picker?;
        let metrics = cx.theme().metrics;
        let t = Runtime::translator(cx);
        let owner = cx.weak_entity();
        let entries = rows
            .iter()
            .map(|(id, title)| {
                let selected = self.form.draft["id"] == id.as_str();
                let (owner, id) = (owner.clone(), id.clone());
                MenuItem::new(message_title(title, t))
                    .checked(selected)
                    .on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.select_message(&id, Default::default(), cx);
                        });
                    })
                    .into()
            })
            .collect();
        Some(
            ContextMenu::new(
                "message-picker-menu",
                bounds.bottom_left(),
                entries,
                move |_, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.message_picker = None;
                        cx.notify();
                    });
                },
            )
            .attached_to(bounds)
            .max_height(metrics.control_height_compact * 12. + metrics.space_sm),
        )
    }

    pub(super) fn message_dismiss_field(
        &self,
        draft: &Value,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let t = Runtime::translator(cx);
        let metrics = cx.theme().metrics;
        let label = match dismiss_mode(draft) {
            "after-time" => dismiss_duration(draft)
                .map(|seconds| {
                    t.format(
                        "automation.messages.dismissAfterSeconds",
                        &[("seconds", &seconds.to_string())],
                    )
                })
                .unwrap_or_else(|| t.t("automation.messages.afterTime")),
            "after-timers" => t.t("automation.messages.afterTimers"),
            _ => t.t("automation.messages.manual"),
        };
        let bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::default()));
        let placed = bounds.clone();
        let initial = dismiss_duration(draft).unwrap_or(5.).to_string();
        Field::new(
            t.t("automation.messages.dismiss"),
            div()
                .relative()
                .flex()
                .min_w_0()
                .w(metrics.control_height * 5.)
                .child(
                    gpui::canvas(move |bounds, _, _| placed.set(bounds), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
                .child(
                    ActionButton::new("message-dismiss", label)
                        .compact()
                        .variant(ButtonVariant::Secondary)
                        .menu_trigger()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.message_dismiss.is_some() {
                                this.message_dismiss = None;
                            } else {
                                let input = input_state(initial.clone(), window, cx);
                                cx.subscribe_in(
                                    &input,
                                    window,
                                    |this, input, event: &InputEvent, _, cx| {
                                        if matches!(event, InputEvent::PressEnter { .. }) {
                                            let value = input.read(cx).value();
                                            if let Ok(seconds) =
                                                value.trim().replace(',', ".").parse::<f64>()
                                            {
                                                if seconds > 0.
                                                    && std::time::Duration::try_from_secs_f64(
                                                        seconds,
                                                    )
                                                    .is_ok()
                                                {
                                                    this.apply_message_dismiss(
                                                        "after-time",
                                                        Some(seconds),
                                                        cx,
                                                    );
                                                }
                                            }
                                        }
                                    },
                                )
                                .detach();
                                this.message_dismiss = Some((bounds.get(), input));
                            }
                            cx.notify();
                        })),
                ),
        )
        .inline()
    }

    fn apply_message_dismiss(&mut self, mode: &str, seconds: Option<f64>, cx: &mut Context<Self>) {
        editors::set_message_dismiss(&mut self.form, mode, seconds);
        self.message_dismiss = None;
        cx.notify();
    }

    pub(super) fn message_dismiss_menu(&self, cx: &Context<Self>) -> Option<ContextMenu> {
        let (bounds, input) = self.message_dismiss.as_ref()?;
        let t = Runtime::translator(cx);
        let owner = cx.weak_entity();
        let mode = dismiss_mode(&self.form.draft);
        let duration = dismiss_duration(&self.form.draft);
        let option = |label: String, kind: &'static str, seconds: Option<f64>| {
            let owner = owner.clone();
            MenuItem::new(label)
                .checked(mode == kind && (kind != "after-time" || seconds == duration))
                .on_click(move |_, _, cx| {
                    let _ =
                        owner.update(cx, |this, cx| this.apply_message_dismiss(kind, seconds, cx));
                })
                .into()
        };
        let label = t.t("automation.messages.seconds");
        let mut timed = DURATIONS
            .into_iter()
            .map(|seconds| {
                option(
                    dismiss_label(f64::from(seconds), t),
                    "after-time",
                    Some(f64::from(seconds)),
                )
            })
            .collect::<Vec<_>>();
        let button =
            MenuItem::new(t.t("automation.messages.afterTime")).checked(mode == "after-time");
        timed.push(MenuEntry::Separator);
        timed.push(MenuEntry::Control {
            label: label.clone().into(),
            control: div()
                .w(cx.theme().metrics.control_height * 2.5)
                .debug_selector(|| "message-dismiss-seconds".into())
                .child(
                    TextInput::new("message-dismiss-seconds", input)
                        .compact()
                        .label(label),
                )
                .into_any_element(),
        });
        let mut entries = vec![
            option(t.t("automation.messages.manual"), "manual", None),
            MenuEntry::SelectableSubmenu {
                item: button,
                entries: timed,
            },
        ];
        if mode == "after-timers" {
            entries.push(option(
                t.t("automation.messages.afterTimers"),
                "after-timers",
                None,
            ));
        }
        Some(
            ContextMenu::new(
                "message-dismiss-menu",
                bounds.bottom_left(),
                entries,
                move |_, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.message_dismiss = None;
                        cx.notify();
                    });
                },
            )
            .width(bounds.size.width)
            .submenu_width(cx.theme().metrics.control_height * 7.)
            .attached_to(*bounds),
        )
    }

    pub(super) fn select_message(
        &mut self,
        id: &str,
        modifiers: crate::collections::selection::Modifiers,
        cx: &mut Context<Self>,
    ) {
        let (rows, _) = self.rows(cx);
        let ids = rows.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>();
        let Some(index) = ids.iter().position(|candidate| *candidate == id) else {
            return;
        };
        let anchor = self
            .message_anchor
            .as_deref()
            .and_then(|anchor| ids.iter().position(|id| *id == anchor));
        let current = std::mem::take(&mut self.message_selected)
            .into_iter()
            .filter(|id| ids.contains(&id.as_str()))
            .collect();
        self.message_selected = crate::collections::selection::next_id_selection(
            &ids, current, anchor, id, index, modifiers,
        );
        if !modifiers.range || anchor.is_none() {
            self.message_anchor = Some(id.to_owned());
        }
        let active = if self.message_selected.iter().any(|selected| selected == id) {
            id.to_owned()
        } else {
            self.message_selected.last().cloned().unwrap_or_default()
        };
        self.edit(&active, cx);
        cx.notify();
    }

    pub(super) fn message_targets(&self, id: &str) -> Vec<String> {
        if self.message_selected.iter().any(|selected| selected == id) {
            self.message_selected.clone()
        } else {
            vec![id.to_owned()]
        }
    }

    fn invoke_message_action(
        &mut self,
        action: MessageAction,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.message_targets(id);
        if matches!(action, Delete) {
            self.delete_messages(&targets, cx);
            return;
        }
        // An open inline name field or debounced body edit can have a newer value than the list.
        let workspace = self.workspace(cx);
        let path = self.runtime.content.read(cx).workspace_path.clone();
        let target_ids = targets
            .iter()
            .map(String::as_str)
            .collect::<std::collections::HashSet<_>>();
        let selected = || {
            let rows = workspace["messages"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let draft_id = self.form.draft["id"]
                .as_str()
                .filter(|id| target_ids.contains(id));
            let mut selected = rows
                .iter()
                .filter_map(|row| {
                    let id = row["id"].as_str().filter(|id| target_ids.contains(id))?;
                    Some(if Some(id) == draft_id {
                        editors::message_to_save(&self.form.draft)
                    } else {
                        row.clone()
                    })
                })
                .collect::<Vec<_>>();
            if let Some(id) = draft_id {
                if !rows.iter().any(|row| row["id"] == id) {
                    selected.push(editors::message_to_save(&self.form.draft));
                }
            }
            selected
        };
        match action {
            Rename if targets.len() == 1 => self.rename_message(id, window, cx),
            Copy | Cut => {
                let entries = selected();
                if !entries.is_empty() {
                    self.message_clipboard = Some((path, entries));
                    if matches!(action, Cut) {
                        self.delete_messages(&targets, cx);
                    }
                }
            }
            Duplicate | Paste => {
                let mut copies = if matches!(action, Duplicate) {
                    selected()
                } else {
                    self.message_clipboard
                        .as_ref()
                        .filter(|(source, _)| source == &path)
                        .map(|(_, copies)| copies.clone())
                        .unwrap_or_default()
                };
                if copies.is_empty() {
                    return;
                }
                for copy in &mut copies {
                    copy["id"] = json!(uuid::Uuid::new_v4().to_string());
                    if let Some(tokens) = copy["tokens"].as_array_mut() {
                        for token in tokens {
                            token["id"] = json!(uuid::Uuid::new_v4().to_string());
                        }
                    }
                    if let Some(error) = validate::message_error(&workspace, copy) {
                        self.status = error;
                        cx.notify();
                        return;
                    }
                }
                if let Some(mut messages) = workspace["messages"].as_array().cloned() {
                    let index = messages
                        .iter()
                        .rposition(|row| {
                            row["id"].as_str().is_some_and(|id| target_ids.contains(id))
                        })
                        .map_or(messages.len(), |index| index + 1);
                    messages.splice(index..index, copies);
                    self.save_messages(messages, None, cx);
                }
            }
            Rename | Delete => {}
        }
        cx.notify();
    }

    pub(super) fn message_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.message_rename.is_some() {
            return;
        }
        let mods = event.keystroke.modifiers;
        let primary = mods.control || mods.platform;
        let id = self.form.draft["id"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| self.message_selected.first().cloned());
        let action = match (event.keystroke.key.as_str(), primary) {
            ("x", true) => Cut,
            ("c", true) => Copy,
            ("v", true) => Paste,
            ("d", true) => Duplicate,
            ("delete", false) => Delete,
            _ => return,
        };
        cx.stop_propagation();
        window.prevent_default();
        if let Some(id) = id.or_else(|| matches!(action, Paste).then(String::new)) {
            self.invoke_message_action(action, &id, window, cx);
        }
    }

    pub(super) fn message_context_menu(&self, cx: &Context<Self>) -> Option<ContextMenu> {
        let (id, position) = self.message_context.as_ref()?;
        let owner = cx.weak_entity();
        let t = Runtime::translator(cx);
        let paste = self
            .message_clipboard
            .as_ref()
            .is_some_and(|(path, _)| *path == self.runtime.content.read(cx).workspace_path);
        let multiple = self.message_targets(id).len() > 1;
        let command = |action, key, shortcut: &str| {
            let target = id.clone();
            let owner = owner.clone();
            let mut item = MenuItem::new(t.t(key)).disabled(
                (matches!(action, Paste) && !paste) || (matches!(action, Rename) && multiple),
            );
            if !shortcut.is_empty() {
                item = item.meta(if matches!(action, Delete) {
                    shortcut.to_owned()
                } else {
                    super::macro_menu::primary_shortcut(shortcut)
                });
            }
            item.on_click(move |_, window, cx: &mut App| {
                let _ = owner.update(cx, |this, cx| {
                    this.invoke_message_action(action, &target, window, cx)
                });
            })
            .into()
        };
        Some(ContextMenu::new(
            "message-context",
            *position,
            vec![
                command(Rename, "common.rename", ""),
                MenuEntry::Separator,
                command(Cut, "common.cut", "X"),
                command(Copy, "common.copy", "C"),
                command(Paste, "common.paste", "V"),
                command(Duplicate, "common.duplicate", "D"),
                MenuEntry::Separator,
                command(Delete, "common.delete", "Delete"),
            ],
            move |_, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.message_context = None;
                    this.message_focus.focus(window, cx);
                    cx.notify();
                });
            },
        ))
    }
}
