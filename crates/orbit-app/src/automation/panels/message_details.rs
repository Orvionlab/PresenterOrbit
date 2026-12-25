use super::*;
use gpui::Focusable;
use orbit_ui::controls::{input_state, ContextMenu, MenuEntry, MenuItem, TextInput};

gpui::actions!(message_title, [NextField, CancelRename]);

const TIMER_FORMAT_UNITS: [(&str, char); 4] = [
    ("hour", 'h'),
    ("minute", 'm'),
    ("second", 's'),
    ("millisecond", 'f'),
];
const TIMER_FORMAT_STYLES: [&str; 5] = ["none", "short", "long", "remove_short", "remove_long"];

fn timer_format_sample(symbol: char, style: &str) -> String {
    match style {
        "short" | "remove_short" => symbol.to_string(),
        "long" | "remove_long" => format!("{symbol}{symbol}"),
        _ => "–".to_owned(),
    }
}

pub(super) struct MessageRename {
    title: Value,
    input: Entity<InputState>,
    _change: gpui::Subscription,
    _blur: gpui::Subscription,
}

impl Panels {
    pub(in crate::automation) fn bind_message_title_keys(cx: &mut gpui::App) {
        cx.bind_keys([
            gpui::KeyBinding::new("tab", NextField, Some("MessageTitle > Input")),
            gpui::KeyBinding::new("escape", CancelRename, Some("MessageTitle > Input")),
        ]);
    }

    pub(super) fn rename_message(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(id, cx);
        if self.form.draft["id"] != id || self.message_rename.is_some() {
            return;
        }
        let title = self.form.draft["title"].clone();
        let input = input_state(title.as_str().unwrap_or(""), window, cx);
        let change = cx.subscribe_in(
            &input,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let title = input.read(cx).value();
                    this.form.set("title", json!(title.trim()));
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.finish_message_rename(false, true, window, cx)
                }
                _ => {}
            },
        );
        let focus = input.read(cx).focus_handle(cx);
        let blur = cx.on_blur(&focus, window, |this, window, cx| {
            this.finish_message_rename(false, false, window, cx);
        });
        self.message_rename = Some(MessageRename {
            title,
            input: input.clone(),
            _change: change,
            _blur: blur,
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    pub(super) fn finish_message_rename(
        &mut self,
        cancel: bool,
        body_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rename) = self.message_rename.take() else {
            return;
        };
        if cancel || self.form.draft["title"].as_str().is_none_or(str::is_empty) {
            self.form.set("title", rename.title);
        }
        if body_focus {
            self.details_open = true;
            self.form.focus_textarea("text", window, cx);
        }
        self.autosave_message(cx);
        cx.notify();
    }

    pub(super) fn message_title_field(&self, cx: &Context<Self>) -> impl IntoElement {
        let input = self.message_rename.as_ref().map(|rename| {
            TextInput::new("message-inline-rename", &rename.input)
                .label(Runtime::translator(cx).t("automation.messages.name"))
                .inline_rename()
        });
        div()
            .id("message-inline-title")
            .debug_selector(|| "message-inline-title".into())
            .flex_1()
            .min_w_0()
            .children(input)
            .key_context("MessageTitle")
            .on_action(cx.listener(|this, _: &NextField, window, cx| {
                this.finish_message_rename(false, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CancelRename, window, cx| {
                this.finish_message_rename(true, false, window, cx);
                this.message_focus.focus(window, cx);
            }))
    }

    pub(super) fn message_details(
        &mut self,
        mut body: gpui::Stateful<gpui::Div>,
        workspace: &impl orbit_host::WorkspaceRead,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        use crate::theme_picker::{assignment, ThemePicker};
        let t = Runtime::translator(cx);
        let draft = self.form.draft.clone();
        let fields = |this: &mut Self,
                      body: gpui::Stateful<gpui::Div>,
                      specs: &[super::super::form::Spec],
                      window: &mut Window,
                      cx: &mut Context<Self>| {
            specs.iter().fold(body, |body, spec| {
                let selector = format!("message-field-{}", spec.path);
                body.child(
                    div()
                        .debug_selector(move || selector.clone())
                        .child(
                            this.form
                                .field("message-detail", spec, draft_form, window, cx),
                        ),
                )
            })
        };
        body = fields(self, body, &[editors::message_text_spec(t)], window, cx);
        let theme = *cx.theme();
        let bounds =
            std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::<gpui::Pixels>::default()));
        let placed = bounds.clone();
        let label = t.t("automation.messages.addToken");
        let input = self
            .message_token_input
            .get_or_insert_with(|| {
                let input = input_state("", window, cx);
                input.update(cx, |input, cx| {
                    input.set_placeholder(t.t("automation.messages.tokenPlaceholder"), window, cx);
                });
                cx.subscribe_in(
                    &input,
                    window,
                    |this, input, event: &InputEvent, window, cx| {
                        if !matches!(event, InputEvent::PressEnter { .. }) {
                            return;
                        }
                        let name = input.read(cx).value().trim().to_owned();
                        if name.is_empty() {
                            return;
                        }
                        if name.contains(['{', '}']) {
                            this.status = "automation.messages.tokensInvalid".into();
                            cx.notify();
                            return;
                        }
                        editors::add_quick_token(&mut this.form, &name, "text", None);
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                        this.status.clear();
                        cx.notify();
                    },
                )
                .detach();
                input
            })
            .clone();
        body = body.child(
            div()
                .relative()
                .flex()
                .items_center()
                .child(
                    gpui::canvas(move |bounds, _, _| placed.set(bounds), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
                .child(
                    div()
                        .debug_selector(|| "message-token-input".into())
                        .flex_1()
                        .min_w_0()
                        .child(
                            TextInput::new("message-token-input", &input)
                                .label(label)
                                .compact(),
                        ),
                )
                .child(
                    IconButton::new(
                        "message-token-quick",
                        "chevron-down",
                        t.t("automation.messages.quickTokens"),
                    )
                    .variant(ButtonVariant::Secondary)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.message_token_menu = Some(bounds.get().bottom_left());
                        cx.notify();
                    })),
                )
                .gap(theme.metrics.space_2xs),
        );
        let content = self.runtime.content.read(cx);
        let value = assignment(
            &content.themes,
            draft["themeId"].as_str().unwrap_or(""),
            draft["themeSlideId"].as_str(),
        );
        let picker = ThemePicker::inline(&self.runtime, "message-theme", window, cx);
        let owner = cx.weak_entity();
        let id = draft["id"].clone();
        picker.update(cx, |picker, _| {
            picker.compact();
            picker.sync(&value, false, move |assignment, _, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if this.form.draft["id"] == id {
                        editors::choose_message_theme(&mut this.form, &assignment);
                        cx.notify();
                    }
                });
            });
        });
        body = body.child(Field::new(t.t("automation.messages.theme"), picker).inline());
        body = body.child(self.message_dismiss_field(&draft, cx));
        let tokens = draft["tokens"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let active = super::super::validate::placeholders(draft["text"].as_str().unwrap_or(""));
        let mut shown = std::collections::HashSet::new();
        for name in active.into_iter().filter(|name| shown.insert(*name)) {
            let index = tokens.iter().position(|token| token["name"] == name);
            let specs = if let Some(index) = index {
                editors::message_token_specs(index, tokens, workspace, t)
            } else if draft["tokenValues"][name].is_string() {
                vec![editors::message_value_spec(name, t)]
            } else {
                continue;
            };
            let section = div()
                .id(gpui::SharedString::from(format!(
                    "message-token-values-{name}"
                )))
                .flex()
                .flex_col()
                .gap(theme.metrics.space_xs)
                .border_t_1()
                .border_color(theme.colors.border_soft)
                .pt(theme.metrics.space_xs)
                .child(name.to_owned());
            let section = fields(self, section, &specs, window, cx);
            body = body.child(
                section.children(
                    index
                        .filter(|&index| tokens[index]["timer"]["format"]["hour"].is_string())
                        .map(|index| {
                            self.message_timer_format_row(
                                index,
                                &tokens[index]["timer"]["format"],
                                cx,
                            )
                        }),
                ),
            );
        }
        body
    }

    fn message_timer_format_row(
        &self,
        index: usize,
        format: &Value,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let t = Runtime::translator(cx);
        let theme = *cx.theme();
        let mut row = div().flex().items_center().gap(theme.metrics.space_2xs);
        for (unit, symbol) in TIMER_FORMAT_UNITS {
            let style = format[unit].as_str().unwrap_or("none");
            let label = t.t(&format!("theme.linkedText.timerFormat.{unit}"));
            let description = t.t(&format!("theme.linkedText.timerFormat.{style}"));
            let accessibility_label = format!("{label} · {description}");
            if unit != "hour" {
                row = row.child(if unit == "millisecond" { "." } else { ":" });
            }
            let bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
            let placed = bounds.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!(
                        "message-timer-format-{index}-{unit}"
                    )))
                    .relative()
                    .when(style.starts_with("remove_"), |cell| cell.line_through())
                    .tooltip(orbit_ui::controls::tooltip_text(
                        accessibility_label.clone(),
                    ))
                    .child(
                        gpui::canvas(move |area, _, _| placed.set(area), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    .child(
                        ActionButton::new(
                            format!("message-timer-unit-{index}-{unit}"),
                            timer_format_sample(symbol, style),
                        )
                        .accessibility_label(accessibility_label)
                        .variant(ButtonVariant::Secondary)
                        .compact()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let open = this
                                .message_timer_format
                                .is_some_and(|(active, field, _)| active == index && field == unit);
                            this.message_timer_format =
                                (!open).then(|| (index, unit, bounds.get()));
                            cx.notify();
                        })),
                    ),
            );
        }
        row
    }

    pub(super) fn message_timer_format_menu(&self, cx: &Context<Self>) -> Option<ContextMenu> {
        let (index, unit, bounds) = self.message_timer_format?;
        if !self.details_open {
            return None;
        }
        let (_, symbol) = TIMER_FORMAT_UNITS.iter().find(|(key, _)| *key == unit)?;
        let token = self.form.draft["tokens"].as_array()?.get(index)?;
        let selected = token["timer"]["format"][unit].as_str()?;
        let t = Runtime::translator(cx);
        let owner = cx.weak_entity();
        let entries = TIMER_FORMAT_STYLES
            .into_iter()
            .map(|style| {
                let owner = owner.clone();
                MenuItem::new(t.t(&format!("theme.linkedText.timerFormat.{style}")))
                    .checked(style == selected)
                    .content(
                        div()
                            .when(style.starts_with("remove_"), |sample| sample.line_through())
                            .child(timer_format_sample(*symbol, style)),
                    )
                    .on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.form
                                .set(&format!("tokens.{index}.timer.format.{unit}"), json!(style));
                            cx.notify();
                        });
                    })
                    .into()
            })
            .collect();
        Some(
            ContextMenu::new(
                "message-timer-format-menu",
                bounds.bottom_left(),
                entries,
                move |_, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.message_timer_format = None;
                        cx.notify();
                    });
                },
            )
            .attached_to(bounds)
            .width(cx.theme().metrics.space_lg * 4.),
        )
    }

    pub(super) fn message_tokens_menu(
        &self,
        workspace: &impl orbit_host::WorkspaceRead,
        cx: &Context<Self>,
    ) -> Option<ContextMenu> {
        let point = self.message_token_menu?;
        let t = Runtime::translator(cx);
        let owner = cx.weak_entity();
        let entry = |name: String, kind: &'static str, timer: Option<String>| {
            let owner = owner.clone();
            MenuItem::new(name.clone())
                .on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        editors::add_quick_token(&mut this.form, &name, kind, timer.as_deref());
                        cx.notify();
                    });
                })
                .into()
        };
        let mut entries = [
            ("automation.messages.quickName", "text"),
            ("automation.messages.quickMessage", "text"),
            ("automation.messages.quickRoom", "text"),
            ("automation.messages.quickClock", "clock"),
        ]
        .into_iter()
        .map(|(key, kind)| entry(t.t(key), kind, None))
        .collect::<Vec<_>>();
        let timers = workspace["countdownTimers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|timer| {
                let name = timer["name"]
                    .as_str()
                    .filter(|name| !name.trim().is_empty() && !name.contains(['{', '}']))?;
                let id = timer["id"].as_str()?;
                Some(entry(name.to_owned(), "timer", Some(id.to_owned())))
            })
            .collect::<Vec<MenuEntry>>();
        entries.push(MenuEntry::Submenu {
            label: t.t("timer.countdowns").into(),
            disabled: timers.is_empty(),
            entries: timers,
        });
        Some(ContextMenu::new(
            "message-token-menu",
            point,
            entries,
            move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.message_token_menu = None;
                    cx.notify();
                });
            },
        ))
    }
}
