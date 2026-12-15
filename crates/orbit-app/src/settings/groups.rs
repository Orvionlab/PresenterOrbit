//! `GroupsSettingsPanel.tsx`, `group-settings-utils.ts`, `group-settings-mutation-persistence.ts`, and the group
//! half of `settings-actions.ts`. Every edit is one `mutateGroupSettings` intent; the host owns naming and ids.

use gpui::{
    div, prelude::*, AnyElement, Context, Entity, MouseButton, MouseDownEvent, Pixels, Point,
    ScrollHandle, SharedString, Subscription, Window,
};
use orbit_ui::controls::{
    input_state, ActionButton, ColorPicker, ContextMenu, InputEvent, InputState, MenuItem,
    Scrollbar, TextInput,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::persist;
use super::view::SettingsView;
use crate::collections::model::slug_id;
use crate::keys::normalize_shortcut_key;

const COLOR_COLUMN: Pixels = gpui::px(72.);
const KEY_COLUMN: Pixels = gpui::px(54.);
pub const DEFAULT_COLOR: &str = "#0f7db7";

pub(crate) fn create_group(
    runtime: &crate::state::runtime::Runtime,
    name: &str,
    color: &str,
    slide: Option<(&str, &str)>,
    cx: &mut gpui::App,
) -> gpui::Task<Result<Value, String>> {
    let mut mutation = json!({"type":"add","baseName":name,"color":color,"key":""});
    if let Some((item, slide)) = slide {
        mutation["assignment"] = json!({"itemId":item,"slideId":slide});
    }
    persist::mutate(runtime, cx, "mutateGroupSettings", mutation)
}
const NO_GROUP: &str = "no-group";

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub color: String,
    pub key: String,
}

fn trimmed(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_string(),
        Value::Null => String::new(),
        Value::Bool(false) => String::new(),
        other => other.to_string().trim().to_string(),
    }
}

/// `normalizeGroupSettings`: entries without a usable id are dropped; a
/// missing colour or key takes its default.
pub fn normalize_group_settings(value: &Value) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let Some(entries) = value.as_object() else {
        return groups;
    };
    for (key, group) in entries {
        let data = group.as_object().cloned().unwrap_or_default();
        let name = {
            let named = data.get("name").map(trimmed).unwrap_or_default();
            if named.is_empty() {
                key.trim().to_string()
            } else {
                named
            }
        };
        let source = data
            .get("id")
            .map(trimmed)
            .filter(|id| !id.is_empty())
            .or_else(|| (!key.is_empty()).then(|| key.clone()))
            .unwrap_or_else(|| name.clone());
        let id = slug_id(&source);
        if id.is_empty() || id == NO_GROUP {
            continue;
        }
        let color = data
            .get("color")
            .and_then(Value::as_str)
            .filter(|color| !color.is_empty())
            .unwrap_or(DEFAULT_COLOR)
            .to_string();
        let key = data
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let group = Group {
            id: id.clone(),
            name,
            color,
            key,
        };
        match groups.iter_mut().find(|existing| existing.id == id) {
            Some(existing) => *existing = group,
            None => groups.push(group),
        }
    }
    groups
}

pub struct Rename {
    id: String,
    input: Entity<InputState>,
    _subscription: Subscription,
}

#[derive(Clone)]
struct GroupDrag {
    id: String,
    title: String,
    generation: u64,
}

impl Render for GroupDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .bg(theme.colors.popover_bg)
            .text_color(theme.colors.text)
            .text_size(theme.metrics.font_sm)
            .px(theme.metrics.space_sm)
            .py(theme.metrics.space_2xs)
            .child(self.title.clone())
    }
}

#[derive(Default)]
pub struct Groups {
    pub renaming: Option<Rename>,
    pub menu: Option<(String, Point<Pixels>)>,
    scroll: ScrollHandle,
    focus: Option<gpui::FocusHandle>,
    selection: crate::collections::selection::RowSelection,
    order: Vec<String>,
    drop_target: Option<(String, bool)>,
    workspace_generation: u64,
}

impl SettingsView {
    fn sync_group_workspace(&mut self, cx: &gpui::App) {
        let generation = self.runtime.content.read(cx).load_generation;
        if self.groups.workspace_generation != generation {
            self.groups = Groups {
                workspace_generation: generation,
                ..Default::default()
            };
        }
    }

    fn group_rows(&self, cx: &gpui::App) -> Vec<Group> {
        normalize_group_settings(&self.settings(cx)["groupSettings"])
    }

    pub(super) fn mutate_groups(
        &mut self,
        mutation: Value,
        cx: &mut Context<Self>,
    ) -> gpui::Task<Result<Value, String>> {
        persist::mutate(&self.runtime, cx, "mutateGroupSettings", mutation)
    }

    pub(super) fn update_group(&mut self, id: &str, patch: Value, cx: &mut Context<Self>) {
        let task = self.mutate_groups(json!({"type": "update", "groupId": id, "patch": patch}), cx);
        self.report(task, cx);
    }

    pub(super) fn add_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.global::<Translator>().t("settings.groups.defaultName");
        let task = create_group(&self.runtime, &name, DEFAULT_COLOR, None, cx);
        self.groups.menu = None;
        cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            view.update_in(cx, |view, window, cx| {
                match &result {
                    Ok(accepted) => {
                        if let Some(id) = accepted["createdGroupId"].as_str() {
                            view.begin_group_rename(id, window, cx);
                        }
                        view.status = None;
                    }
                    Err(error) => {
                        let t = *cx.global::<Translator>();
                        view.status = Some(
                            t.format("status.workspace.saveFailed", &[("error", error)])
                                .into(),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn begin_group_rename(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_group_workspace(cx);
        let Some((index, group)) = self
            .group_rows(cx)
            .into_iter()
            .enumerate()
            .find(|(_, group)| group.id == id)
        else {
            return;
        };
        self.groups.scroll.scroll_to_item(index);
        let input = input_state(group.name.clone(), window, cx);
        let owner = id.to_string();
        let subscription = cx.subscribe_in(
            &input,
            window,
            move |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. })
                    && this
                        .groups
                        .renaming
                        .as_ref()
                        .is_some_and(|rename| rename.id == owner)
                {
                    let name = input.read(cx).value().to_string();
                    this.commit_group_rename(&owner, &name, cx);
                }
            },
        );
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        self.groups.menu = None;
        self.groups.renaming = Some(Rename {
            id: id.to_string(),
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// `renameGroupSetting`: an empty, unchanged, or unknown name only ends the edit.
    pub(super) fn commit_group_rename(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        self.groups.renaming = None;
        let name = name.trim().to_string();
        let current = self.group_rows(cx).into_iter().find(|group| group.id == id);
        if name.is_empty() || current.is_none_or(|group| group.name == name) {
            cx.notify();
            return;
        }
        let task = self.mutate_groups(json!({"type": "rename", "groupId": id, "name": name}), cx);
        self.report(task, cx);
        cx.notify();
    }

    fn delete_groups(&mut self, ids: &[String], cx: &mut Context<Self>) {
        self.groups.menu = None;
        self.groups.renaming = None;
        let task = self.mutate_groups(json!({"type": "delete", "groupIds": ids}), cx);
        self.report(task, cx);
        cx.notify();
    }

    fn drop_groups(&mut self, drag: &GroupDrag, row: &str, cx: &mut Context<Self>) {
        let Some((target, after)) = self.groups.drop_target.take() else {
            return;
        };
        cx.notify();
        if target != row || drag.generation != self.runtime.content.read(cx).load_generation {
            return;
        }
        let ids = self.groups.selection.targets(&drag.id, &self.groups.order);
        if ids.contains(&target) {
            return;
        }
        let task = self.mutate_groups(
            json!({
                "type":"reorder", "groupIds":ids, "target":target, "after":after
            }),
            cx,
        );
        self.report(task, cx);
    }

    fn group_row(
        &mut self,
        group: &Group,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let id = group.id.clone();
        let name: AnyElement = match &self.groups.renaming {
            Some(rename) if rename.id == group.id => {
                let owner = id.clone();
                div()
                    .flex_1()
                    .on_key_down(cx.listener(move |view, event: &gpui::KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape"
                            && view.groups.renaming.as_ref().is_some_and(|r| r.id == owner)
                        {
                            view.groups.renaming = None;
                            cx.notify();
                        }
                    }))
                    .child(TextInput::new(
                        SharedString::from(format!("group-rename-{id}")),
                        &rename.input,
                    ))
                    .into_any_element()
            }
            _ => {
                let rename_id = id.clone();
                let selected_id = id.clone();
                div()
                    .id(SharedString::from(format!("group-name-{id}")))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .truncate()
                    .child(group.name.clone())
                    .on_drag(
                        GroupDrag {
                            id: id.clone(),
                            title: group.name.clone(),
                            generation: self.groups.workspace_generation,
                        },
                        |drag, _, _, cx| cx.new(|_| drag.clone()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                            if let Some(focus) = &view.groups.focus {
                                focus.focus(window, cx);
                            }
                            view.groups.drop_target = None;
                            let keys = event.modifiers;
                            if keys.shift
                                || keys.control
                                || keys.platform
                                || !view.groups.selection.contains(&selected_id)
                            {
                                view.groups.selection.select(
                                    &view.groups.order,
                                    &selected_id,
                                    keys,
                                );
                            }
                            cx.notify();
                        }),
                    )
                    .on_click(
                        cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                            let keys = event.modifiers();
                            if !keys.shift && !keys.control && !keys.platform {
                                view.groups.selection.select_all(vec![rename_id.clone()]);
                                cx.notify();
                            }
                            if event.click_count() >= 2 {
                                view.begin_group_rename(&rename_id, window, cx);
                            }
                        }),
                    )
                    .into_any_element()
            }
        };
        let (color_id, key_id) = (id.clone(), id.clone());
        let weak = cx.weak_entity();
        let key_state = self.group_key_input(&group.id, &group.key, window, cx);
        let menu_id = id.clone();
        let hover_id = id.clone();
        let drop_id = id.clone();
        let marker = self
            .groups
            .drop_target
            .as_ref()
            .filter(|(target, _)| target == &id && cx.has_active_drag())
            .map(|(_, after)| *after);
        div()
            .id(SharedString::from(format!("group-row-{id}")))
            .relative()
            .on_drag_move::<GroupDrag>(cx.listener(
                move |view, event: &gpui::DragMoveEvent<GroupDrag>, _, cx| {
                    let inside = event.bounds.contains(&event.event.position);
                    if !inside
                        && !view
                            .groups
                            .drop_target
                            .as_ref()
                            .is_some_and(|(target, _)| target == &hover_id)
                    {
                        return;
                    }
                    let next = (inside
                        && !view.groups.selection.contains(&hover_id)
                        && event.drag(cx).generation == view.groups.workspace_generation)
                        .then(|| {
                            (
                                hover_id.clone(),
                                event.event.position.y > event.bounds.center().y,
                            )
                        });
                    if view.groups.drop_target != next {
                        view.groups.drop_target = next;
                        cx.notify();
                    }
                },
            ))
            .on_drop::<GroupDrag>(cx.listener(move |view, drag: &GroupDrag, _, cx| {
                view.drop_groups(drag, &drop_id, cx);
            }))
            .flex()
            .flex_none()
            .items_center()
            .gap(theme.metrics.space_sm)
            .min_h(theme.metrics.control_height)
            .px(theme.metrics.space_sm)
            .rounded(theme.metrics.radius_sm)
            .bg(if self.groups.selection.contains(&id) {
                theme.colors.selected
            } else {
                theme.colors.panel_bg_soft
            })
            .text_size(theme.metrics.font_sm)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                    view.groups.selection.context(&menu_id);
                    view.groups.menu = Some((menu_id.clone(), event.position));
                    cx.notify();
                }),
            )
            .child(name)
            .child(
                div().w(COLOR_COLUMN).flex().justify_center().child(
                    div().w(gpui::px(54.)).child(
                        ColorPicker::new(
                            SharedString::from(format!("group-color-{color_id}")),
                            group.name.clone(),
                            group.color.clone(),
                        )
                        .on_change(move |color, _, cx| {
                            weak.update(cx, |view, cx| {
                                view.update_group(&color_id, json!({"color": color}), cx)
                            })
                            .ok();
                        }),
                    ),
                ),
            )
            .child(
                div().w(KEY_COLUMN).flex().justify_center().child(
                    div().w(gpui::px(42.)).child(
                        TextInput::new(
                            SharedString::from(format!("group-key-{key_id}")),
                            &key_state,
                        )
                        .compact(),
                    ),
                ),
            )
            .when_some(marker, |row, after| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .h(theme.metrics.space_2xs)
                        .bg(theme.colors.accent)
                        .when(after, |line| line.bottom_0())
                        .when(!after, |line| line.top_0()),
                )
            })
            .into_any_element()
    }

    fn group_key_input(
        &mut self,
        id: &str,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let owner = id.to_string();
        let generation = self.groups.workspace_generation;
        let commit = std::rc::Rc::new(
            move |view: &mut SettingsView, text: String, cx: &mut Context<SettingsView>| {
                if view.runtime.content.read(cx).load_generation != generation {
                    return;
                }
                let key = normalize_shortcut_key(&text);
                view.update_group(&owner, json!({"key": key}), cx);
            },
        );
        self.field_state(
            &format!("group-key-{generation}-{id}"),
            key,
            window,
            cx,
            commit,
            false,
        )
    }

    pub(super) fn groups_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        self.sync_group_workspace(cx);
        let focus = self
            .groups
            .focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        let groups = self.group_rows(cx);
        self.groups.order = groups.iter().map(|group| group.id.clone()).collect();
        self.groups
            .selection
            .retain(|id| self.groups.order.iter().any(|row| row == id));
        let rows: Vec<AnyElement> = groups
            .iter()
            .map(|group| self.group_row(group, window, cx))
            .collect();
        let menu = self.groups.menu.clone().map(|(id, position)| {
            let targets = self.groups.selection.targets(&id, &self.groups.order);
            let title = if targets.len() > 1 {
                t.format(
                    "settings.groups.deleteMany",
                    &[("count", &targets.len().to_string())],
                )
            } else {
                t.t("settings.groups.delete")
            };
            let (weak, close) = (cx.weak_entity(), cx.weak_entity());
            ContextMenu::new(
                "group-menu",
                position,
                vec![MenuItem::new(title)
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |view, cx| view.delete_groups(&targets, cx))
                            .ok();
                    })
                    .into()],
                move |_, _, cx| {
                    let close = close.clone();
                    cx.defer(move |cx| {
                        close
                            .update(cx, |view, cx| {
                                view.groups.menu = None;
                                cx.notify();
                            })
                            .ok();
                    });
                },
            )
        });
        let header = |label: String, width: Option<Pixels>| {
            div()
                .when_some(width, |this, width| {
                    this.w(width).flex().justify_center().flex_none()
                })
                .when(width.is_none(), |this| this.flex_1().min_w_0())
                .child(label.to_uppercase())
        };
        div()
            .id("settings-groups")
            .flex()
            .flex_col()
            .size_full()
            .gap(theme.metrics.panel_gap)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme.metrics.space_sm)
                    .min_h(theme.metrics.header_height)
                    .px(theme.metrics.space_sm)
                    .text_size(theme.metrics.font_xs)
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme.colors.text_strong)
                    .child(header(t.t("settings.groups.name"), None))
                    .child(header(t.t("settings.groups.color"), Some(COLOR_COLUMN)))
                    .child(header(t.t("settings.groups.key"), Some(KEY_COLUMN))),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .pr(theme.metrics.scrollbar_width())
                    .child(
                        div()
                            .id("settings-groups-list")
                            .track_focus(&focus)
                            .tab_stop(true)
                            .on_key_down(cx.listener(
                                move |view, event: &gpui::KeyDownEvent, window, cx| {
                                    let key = &event.keystroke;
                                    if focus.is_focused(window)
                                        && (key.modifiers.control || key.modifiers.platform)
                                        && !key.modifiers.alt
                                        && !key.modifiers.shift
                                        && key.key == "a"
                                    {
                                        view.groups.selection.select_all(view.groups.order.clone());
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                },
                            ))
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.groups.scroll)
                            .flex()
                            .flex_col()
                            .gap(gpui::px(1.))
                            .children(rows),
                    )
                    .child(Scrollbar::vertical(
                        "settings-groups-scroll",
                        &self.groups.scroll,
                    )),
            )
            .child(
                ActionButton::new("groups-add", t.t("settings.groups.add"))
                    .on_click(cx.listener(|view, _, window, cx| view.add_group(window, cx))),
            )
            .children(menu)
            .into_any_element()
    }
}
