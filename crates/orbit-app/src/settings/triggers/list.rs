//! The list of trigger bindings: one row per binding, with its title, target and inputs. The editor of the
//! selected binding is below it.

use super::super::rows::{blur_on_outside, move_input, InputDrag};
use super::super::ui::muted;
use super::super::view::SettingsView;
use super::{target_options, validation_error};
use gpui::{
    div, prelude::*, px, AnyElement, Context, Div, Entity, FontWeight, MouseButton, MouseDownEvent,
    Pixels, SharedString, Subscription, Window,
};
use orbit_ui::controls::{
    input_state, list_row, ContextMenu, InputEvent, InputState, MenuItem, TextInput,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

const LIST: &str = "trigger-bindings";
const MIDI_COLUMN: Pixels = px(88.);
const SHORTCUT_COLUMN: Pixels = px(112.);

pub(super) struct Rename {
    id: String,
    input: Entity<InputState>,
    _subscription: Subscription,
}

/// What one row shows.
struct Line {
    title: String,
    target: String,
    midi: String,
    osc: String,
    shortcut: String,
}

impl Line {
    fn new(binding: &Value, targets: &[(String, String)], t: &Translator) -> Self {
        let text = |key: &str| binding[key].as_str().unwrap_or("").to_string();
        let name = binding["targetId"].as_str().map(|target| {
            targets
                .iter()
                .find(|(id, _)| id == target)
                .map_or(target, |(_, name)| name)
                .to_string()
        });
        Self {
            title: binding["title"]
                .as_str()
                .map(str::to_string)
                .or_else(|| name.clone())
                .unwrap_or_else(|| t.t("automation.bindings.new")),
            target: name.map_or_else(String::new, |name| format!("{}: {name}", text("type"))),
            midi: binding["midi"].as_object().map_or_else(String::new, |m| {
                format!("{} / {}", m["channel"], m["pitch"])
            }),
            osc: text("osc"),
            shortcut: text("shortcut"),
        }
    }

    fn matches(&self, query: &str) -> bool {
        [
            &self.title,
            &self.target,
            &self.midi,
            &self.osc,
            &self.shortcut,
        ]
        .iter()
        .any(|text| text.to_lowercase().contains(query))
    }
}

fn wide(content: impl IntoElement) -> Div {
    div().flex_1().min_w_0().truncate().child(content)
}

fn narrow(width: Pixels, content: impl IntoElement) -> Div {
    div().w(width).flex_none().truncate().child(content)
}

impl SettingsView {
    fn begin_trigger_rename(
        &mut self,
        id: &str,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = input_state(title.clone(), window, cx);
        let owner = id.to_string();
        let subscription = cx.subscribe_in(
            &input,
            window,
            move |view, input, event: &InputEvent, _, cx| {
                if !matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. })
                    || !view
                        .triggers
                        .renaming
                        .as_ref()
                        .is_some_and(|rename| &rename.input == input)
                {
                    return;
                }
                view.triggers.renaming = None;
                cx.notify();
                let next = input.read(cx).value().trim().to_string();
                if next == title {
                    return;
                }
                // Without a title the row shows the name of its target.
                view.trigger_edit(
                    &owner,
                    |binding| {
                        if !next.is_empty() {
                            binding["title"] = json!(next);
                        } else if let Some(binding) = binding.as_object_mut() {
                            binding.remove("title");
                        }
                    },
                    cx,
                );
            },
        );
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        self.triggers.renaming = Some(Rename {
            id: id.to_string(),
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn trigger_move(&mut self, id: &str, target: &str, cx: &mut Context<Self>) {
        let list = self.trigger_bindings(cx);
        let next = move_input(&list, id, target);
        if next != list {
            self.triggers_persist(next, cx);
        }
    }

    fn trigger_row(
        &self,
        index: usize,
        binding: &Value,
        line: Line,
        invalid: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let id = binding["id"].as_str().unwrap_or("").to_string();
        let selected = self
            .triggers
            .draft
            .as_ref()
            .is_some_and(|draft| draft["id"] == id);
        let editing = self.triggers.renaming.as_ref().filter(|r| r.id == id);
        let key = SharedString::from(format!("trigger-row-{index}"));
        let label = SharedString::from(line.title.clone());
        let title: AnyElement = match editing {
            Some(rename) => blur_on_outside(
                div().id("trigger-rename-field").flex_1().min_w_0(),
                &rename.input,
            )
            .capture_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    view.triggers.renaming = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                TextInput::new("trigger-rename", &rename.input)
                    .compact()
                    .label(cx.global::<Translator>().t("common.name")),
            )
            .into_any_element(),
            None => wide(line.title.clone())
                .font_weight(FontWeight::SEMIBOLD)
                .into_any_element(),
        };
        let (opened, menu_id, target) = (binding.clone(), id.clone(), id.clone());
        let row = list_row(key.clone(), selected, cx)
            .debug_selector(move || key.to_string())
            .aria_label(label.clone())
            .aria_selected(selected)
            .child(title)
            .child(wide(line.target).when(invalid && !selected, |this| {
                this.text_color(theme.colors.warning)
            }))
            .child(narrow(MIDI_COLUMN, line.midi))
            .child(wide(line.osc))
            .child(narrow(SHORTCUT_COLUMN, line.shortcut));
        if editing.is_some() {
            return row.into_any_element();
        }
        row.on_click(
            cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                let id = opened["id"].as_str().unwrap_or("");
                if event.click_count() >= 2 {
                    view.begin_trigger_rename(id, line.title.clone(), window, cx);
                } else if view.triggers.draft.as_ref().is_none_or(|d| d["id"] != id) {
                    view.trigger_open(Some(opened.clone()), cx);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                view.triggers.menu = Some((menu_id.clone(), event.position));
                cx.notify();
            }),
        )
        .on_drag(
            InputDrag {
                list: LIST,
                id,
                label,
                position: index,
            },
            |drag, _, _, cx| cx.new(|_| drag.clone()),
        )
        .can_drop(|drag, _, _| {
            drag.downcast_ref::<InputDrag>()
                .is_some_and(|drag| drag.list == LIST)
        })
        .drag_over::<InputDrag>(move |style, drag, _, cx| {
            if drag.position == index || drag.list != LIST {
                return style;
            }
            let border = style.border_color(cx.theme().colors.accent);
            if drag.position < index {
                border.border_b_2()
            } else {
                border.border_t_2()
            }
        })
        .on_drop::<InputDrag>(cx.listener(move |view, drag: &InputDrag, _, cx| {
            if drag.list == LIST {
                view.trigger_move(&drag.id, &target, cx);
            }
        }))
        .into_any_element()
    }

    fn trigger_menu(
        &self,
        rows: &[(String, String)],
        cx: &mut Context<Self>,
    ) -> Option<ContextMenu> {
        let (id, position) = self.triggers.menu.clone()?;
        let title = rows.iter().find(|(row, _)| *row == id)?.1.clone();
        let t = *cx.global::<Translator>();
        let (rename, delete, close) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let rename_id = id.clone();
        Some(ContextMenu::new(
            "trigger-menu",
            position,
            vec![
                MenuItem::new(t.t("common.rename"))
                    .on_click(move |_, window, cx| {
                        let (rename, id, title) =
                            (rename.clone(), rename_id.clone(), title.clone());
                        // The closing menu gives the focus back first.
                        window.defer(cx, move |window, cx| {
                            rename
                                .update(cx, |view, cx| {
                                    view.begin_trigger_rename(&id, title, window, cx)
                                })
                                .ok();
                        });
                    })
                    .into(),
                MenuItem::new(t.t("common.delete"))
                    .on_click(move |_, _, cx| {
                        delete
                            .update(cx, |view, cx| view.trigger_delete(&id, cx))
                            .ok();
                    })
                    .into(),
            ],
            move |_, _, cx| {
                let close = close.clone();
                cx.defer(move |cx| {
                    close
                        .update(cx, |view, cx| {
                            view.triggers.menu = None;
                            cx.notify();
                        })
                        .ok();
                });
            },
        ))
    }

    /// The rows, and below them the editor of the selected binding.
    pub(super) fn trigger_list(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let (workspace, groups, keys) = self.trigger_context(cx);
        let query = self.triggers.query.to_lowercase();
        let mut bindings = self.trigger_bindings(cx);
        let draft = self.triggers.draft.clone();
        if let Some(draft) = &draft {
            match bindings.iter_mut().find(|b| b["id"] == draft["id"]) {
                Some(slot) => *slot = draft.clone(),
                None => bindings.insert(0, draft.clone()),
            }
        }
        let (mut rows, mut titles, mut editor) = (Vec::new(), Vec::new(), None);
        for (index, binding) in bindings.iter().enumerate() {
            let open = draft.as_ref().is_some_and(|d| d["id"] == binding["id"]);
            let error = validation_error(&workspace, &groups, &keys, binding);
            let targets =
                target_options(&workspace, &groups, binding["type"].as_str().unwrap_or(""));
            let line = Line::new(binding, &targets, &t);
            if !open
                && (!line.matches(&query)
                    || (self.triggers.conflicts_only
                        && error != Some("automation.bindings.conflict")))
            {
                continue;
            }
            titles.push((
                binding["id"].as_str().unwrap_or("").to_string(),
                line.title.clone(),
            ));
            rows.push(self.trigger_row(index, binding, line, error.is_some(), cx));
            if open {
                editor = Some((binding, targets, error));
            }
        }
        let editor = editor.map(|(binding, targets, error)| {
            div()
                .flex()
                .flex_col()
                .gap(theme.metrics.control_gap)
                .children(error.map(|error| muted(t.t(error), cx)))
                .child(self.trigger_editor(binding, targets, error.is_some(), window, cx))
        });
        let head = |key: &str| t.t(key).to_uppercase();
        div()
            .flex()
            .flex_col()
            .gap(theme.metrics.panel_gap)
            .child(
                div()
                    .id(LIST)
                    .flex()
                    .flex_col()
                    .bg(theme.colors.panel_bg_strong)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.metrics.space_xs)
                            .h(theme.metrics.header_height)
                            .px(theme.metrics.space_sm)
                            .border_b_1()
                            .border_color(theme.colors.border)
                            .text_size(theme.metrics.font_xs)
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.colors.text_strong)
                            .child(wide(head("common.name")))
                            .child(wide(head("automation.macros.target")))
                            .child(narrow(MIDI_COLUMN, head("automation.bindings.midi")))
                            .child(wide(head("automation.bindings.osc")))
                            .child(narrow(SHORTCUT_COLUMN, head("settings.keys.shortcut"))),
                    )
                    .children(bindings.is_empty().then(|| {
                        muted(t.t("automation.bindings.empty"), cx).p(theme.metrics.space_sm)
                    }))
                    .children(rows),
            )
            .children(editor)
            .children(self.trigger_menu(&titles, cx))
            .into_any_element()
    }
}
