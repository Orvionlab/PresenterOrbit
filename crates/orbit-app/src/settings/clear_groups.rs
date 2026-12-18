use std::rc::Rc;

use crate::output::clear_icons::{self, ClearIcon};
use gpui::{
    div, prelude::*, AnyElement, Context, FocusHandle, MouseButton, Pixels, Point, SharedString,
    Window,
};
use orbit_host::clear_groups as model;
use orbit_ui::controls::{data_color, tooltip_text, Field, NativeButton, Popover};
use orbit_ui::controls::{
    list_row, rgb_to_hex, ActionButton, ButtonVariant, CheckboxField, ColorPicker, ContextMenu,
    EmptyState, IconButton, MenuEntry, MenuItem, PanelHeader, Rgb,
};
use orbit_ui::{icon, ActiveTheme, Translator};
use serde_json::{json, Value};

use super::{
    ui::{action_row, stack},
    view::SettingsView,
};

const LAYERS: [(&str, &str); 8] = [
    ("audio", "music"),
    ("audio-effects", "audio-waveform"),
    ("messages", "send"),
    ("prop", "stack-front"),
    ("announcements", "speakerphone"),
    ("slide", "notes"),
    ("background", "polaroid"),
    ("video-input", "video"),
];

#[derive(Default)]
pub struct ClearGroups {
    active: String,
    error: Option<String>,
    request: u64,
    workspace_generation: u64,
    menu: Option<(String, Point<Pixels>)>,
    drop: Option<(String, bool)>,
    clipboard: Option<ClearClipboard>,
    focus: Option<FocusHandle>,
    popup: Option<(String, &'static str)>,
}

#[derive(Clone)]
enum ClearClipboard {
    Copy(Value),
    Cut(Value),
}

const CLEAR_ACTIONS: [(&str, &str, &str); 5] = [
    ("cut", "common.cut", "X"),
    ("copy", "common.copy", "C"),
    ("paste", "common.paste", "V"),
    ("duplicate", "common.duplicate", "D"),
    ("delete", "common.delete", "Delete"),
];

fn clear_shortcut(key: &str) -> String {
    if key == "Delete" {
        return key.to_owned();
    }
    let modifier = if cfg!(target_os = "macos") {
        "Meta"
    } else {
        "Ctrl"
    };
    format!("{modifier}+{key}")
}

#[derive(Clone)]
struct ClearDrag {
    id: String,
    title: String,
}

impl Render for ClearDrag {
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

fn unique_title(groups: &[Value], base: &str) -> String {
    std::iter::once(base.to_owned())
        .chain((2..).map(|number| format!("{base} {number}")))
        .find(|title| {
            !groups.iter().any(|group| {
                group["title"]
                    .as_str()
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case(title))
            })
        })
        .unwrap_or_else(|| base.to_owned())
}

impl SettingsView {
    fn clear_list(&self, cx: &gpui::App) -> Vec<Value> {
        self.runtime.content.read(cx).workspace["clearGroups"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn clear_edit(
        &mut self,
        change: impl FnOnce(&mut Vec<Value>, &mut String),
        cx: &mut Context<Self>,
    ) {
        let mut groups = self.clear_list(cx);
        let before = groups.clone();
        let before_active = self.clear_groups.active.clone();
        let mut active = before_active.clone();
        change(&mut groups, &mut active);
        if groups == before {
            return;
        }
        let state = &mut self.clear_groups;
        state.error = None;
        state.request += 1;
        let request = state.request;
        let runtime = self.runtime.clone();
        if let Err(error) = crate::automation::save::save_content(
            &runtime,
            json!({"clearGroups": groups}),
            cx,
            move |view, result, cx| {
                if view.clear_groups.request == request {
                    if result.is_ok() && view.clear_groups.active == before_active {
                        view.clear_groups.active = active;
                    }
                    view.clear_groups.error = result.err();
                    cx.notify();
                }
            },
        ) {
            self.clear_groups.error = Some(error);
        }
        cx.notify();
    }

    fn clear_add(&mut self, cx: &mut Context<Self>) {
        let base = cx.global::<Translator>().t("clearGroups.new");
        self.clear_edit(
            |groups, active| {
                let (number, title) = (1..=groups.len() + 1)
                    .map(|number| (number, format!("{base} {number}")))
                    .find(|(_, title)| {
                        !groups.iter().any(|group| {
                            group["title"]
                                .as_str()
                                .is_some_and(|name| name.trim().eq_ignore_ascii_case(title))
                        })
                    })
                    .unwrap_or_else(|| (groups.len() + 1, format!("{base} {}", groups.len() + 1)));
                let id = uuid::Uuid::new_v4().to_string();
                let (icon, _, _) = clear_icons::PRESETS[number % 10];
                groups.push(json!({"id": id, "title": title, "layers": model::LAYERS,
                    "imageType": format!("ImageType{icon}"), "isClearAll": false}));
                *active = id;
            },
            cx,
        );
    }

    fn clear_insert(&mut self, after_id: &str, clipboard: ClearClipboard, cx: &mut Context<Self>) {
        let copy = cx.global::<Translator>().t("common.copy");
        self.clear_edit(
            |groups, active| {
                let group = match clipboard {
                    ClearClipboard::Copy(mut group) => {
                        let Some(title) = group["title"].as_str() else {
                            return;
                        };
                        let title = unique_title(groups, &format!("{title} {copy}"));
                        group["id"] = json!(uuid::Uuid::new_v4().to_string());
                        group["title"] = json!(title);
                        group["isClearAll"] = json!(false);
                        group
                    }
                    ClearClipboard::Cut(group) => {
                        if groups.iter().any(|entry| entry["id"] == group["id"]) {
                            return;
                        }
                        group
                    }
                };
                let Some(id) = group["id"].as_str() else {
                    return;
                };
                *active = id.to_owned();
                let index = groups
                    .iter()
                    .position(|entry| entry["id"] == after_id)
                    .map_or(groups.len(), |index| index + 1);
                groups.insert(index, group);
            },
            cx,
        );
    }

    fn clear_action(&mut self, id: &str, action: &str, cx: &mut Context<Self>) {
        if action == "paste" {
            if let Some(clipboard) = self.clear_groups.clipboard.clone() {
                if matches!(clipboard, ClearClipboard::Cut(_)) {
                    self.clear_groups.clipboard = None;
                }
                self.clear_insert(id, clipboard, cx);
            }
            return;
        }
        let Some(group) = self
            .clear_list(cx)
            .into_iter()
            .find(|group| group["id"] == id)
        else {
            return;
        };
        match action {
            "cut" => {
                self.clear_groups.clipboard = Some(ClearClipboard::Cut(group));
                self.clear_delete(id, cx);
            }
            "copy" => self.clear_groups.clipboard = Some(ClearClipboard::Copy(group)),
            "duplicate" => self.clear_insert(id, ClearClipboard::Copy(group), cx),
            "delete" => self.clear_delete(id, cx),
            _ => {}
        }
        cx.notify();
    }

    fn clear_delete(&mut self, id: &str, cx: &mut Context<Self>) {
        self.clear_edit(
            |groups, active| {
                if let Some(at) = groups.iter().position(|g| g["id"] == id) {
                    groups.remove(at);
                    if active == id {
                        *active = groups
                            .get(at)
                            .or_else(|| groups.last())
                            .and_then(|g| g["id"].as_str())
                            .unwrap_or("")
                            .to_owned();
                    }
                }
            },
            cx,
        );
    }

    fn clear_reorder(&mut self, source: &str, target: &str, after: bool, cx: &mut Context<Self>) {
        self.clear_edit(
            |groups, _| {
                let from = groups.iter().position(|group| group["id"] == source);
                let to = groups.iter().position(|group| group["id"] == target);
                if let Some((from, to)) = from.zip(to).filter(|(from, to)| from != to) {
                    let gap = to + usize::from(after);
                    let group = groups.remove(from);
                    groups.insert(gap - usize::from(from < gap), group);
                }
            },
            cx,
        );
    }

    fn clear_update(&mut self, id: &str, change: impl FnOnce(&mut Value), cx: &mut Context<Self>) {
        self.clear_edit(
            |groups, _| {
                if let Some(group) = groups.iter_mut().find(|group| group["id"] == id) {
                    change(group);
                }
            },
            cx,
        );
    }

    fn clear_group_change<T: 'static>(
        &self,
        id: &str,
        cx: &Context<Self>,
        change: impl Fn(&mut Value, T) + 'static,
    ) -> impl Fn(T, &mut Window, &mut gpui::App) + 'static {
        let id = id.to_owned();
        let weak = cx.weak_entity();
        let generation = self.runtime.content.read(cx).load_generation;
        move |value, _, cx| {
            weak.update(cx, |view, cx| {
                if view.runtime.content.read(cx).load_generation == generation {
                    view.clear_update(&id, |group| change(group, value), cx);
                }
            })
            .ok();
        }
    }

    fn clear_name_input(
        &mut self,
        id: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<orbit_ui::controls::InputState> {
        let id = id.to_owned();
        let generation = self.runtime.content.read(cx).load_generation;
        self.field_state(
            &format!("clear-title-{generation}-{id}"),
            title,
            window,
            cx,
            Rc::new(move |view, title, cx| {
                if view.runtime.content.read(cx).load_generation != generation {
                    return;
                }
                let title = title.trim();
                if title.is_empty() {
                    view.clear_groups.error =
                        Some(cx.global::<Translator>().t("clearGroups.nameRequired"));
                    cx.notify();
                    return;
                }
                let groups = view.clear_list(cx);
                let is_all = model::builtin(&groups).is_some_and(|group| group["id"] == id);
                view.clear_update(
                    &id,
                    |group| {
                        group["isClearAll"] = json!(is_all);
                        group["title"] = json!(title);
                    },
                    cx,
                );
            }),
            false,
        )
    }

    fn clear_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let groups = self.clear_list(cx);
        let Some(group) = groups.iter().find(|group| group["id"] == id) else {
            return;
        };
        let title = clear_icons::title(group, cx.global::<Translator>());
        self.clear_groups.active = id.to_owned();
        self.clear_groups.menu = None;
        let input = self.clear_name_input(id, &title, window, cx);
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    pub(super) fn clear_groups_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let content = self.runtime.content.read(cx);
        if content.workspace_path.is_empty() {
            return EmptyState::new(t.t("clearGroups.workspaceRequired")).into_any_element();
        }
        if self.clear_groups.workspace_generation != content.load_generation {
            self.clear_groups = ClearGroups {
                workspace_generation: content.load_generation,
                ..ClearGroups::default()
            };
        }
        let groups = self.clear_list(cx);
        let selected = groups
            .iter()
            .find(|g| g["id"] == self.clear_groups.active)
            .or_else(|| groups.first());
        let focus = self
            .clear_groups
            .focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        let mut list = div()
            .id("clear-group-list")
            .track_focus(&focus)
            .tab_stop(true)
            .min_h(theme.metrics.row_height)
            .when(
                groups.is_empty() && self.clear_groups.clipboard.is_some(),
                |list| {
                    list.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|view, event: &gpui::MouseDownEvent, _, cx| {
                            view.clear_groups.menu = Some((String::new(), event.position));
                            cx.notify();
                        }),
                    )
                },
            )
            .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, _, cx| {
                let Some(shortcut) = crate::keys::shortcut_from_keystroke(&event.keystroke) else {
                    return;
                };
                if let Some((action, _, _)) = CLEAR_ACTIONS
                    .iter()
                    .find(|(_, _, key)| clear_shortcut(key) == shortcut)
                {
                    let id = view.clear_groups.active.clone();
                    view.clear_action(&id, action, cx);
                    cx.stop_propagation();
                }
            }))
            .max_h(theme.metrics.row_height * 12.)
            .overflow_y_scroll()
            .flex()
            .flex_col();
        for group in &groups {
            let Some(id) = group["id"].as_str() else {
                continue;
            };
            let id = SharedString::from(id.to_owned());
            let title = clear_icons::title(group, &t);
            let marker = self
                .clear_groups
                .drop
                .as_ref()
                .filter(|(target, _)| target == id.as_ref())
                .map(|(_, after)| *after);
            let mut row = list_row(id.clone(), Some(group) == selected, cx)
                .relative()
                .flex_none()
                .debug_selector({
                    let id = id.clone();
                    move || format!("clear-group-row-{id}")
                })
                .child(ClearIcon::new(
                    group,
                    "circle".into(),
                    if Some(group) == selected {
                        theme.colors.accent_text
                    } else {
                        theme.colors.text_muted
                    },
                    theme.metrics.space_lg,
                ))
                .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                .when(group["hiddenInPreview"] == true, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .debug_selector({
                                let id = id.clone();
                                move || format!("clear-group-hidden-{id}")
                            })
                            .child(icon("eye-off").text_color(theme.colors.text_muted)),
                    )
                })
                .on_click(cx.listener({
                    let id = id.clone();
                    move |view, event: &gpui::ClickEvent, window, cx| {
                        if event.click_count() >= 2 {
                            view.clear_rename(&id, window, cx);
                        } else {
                            if let Some(focus) = &view.clear_groups.focus {
                                focus.focus(window, cx);
                            }
                            view.clear_groups.active = id.to_string();
                            cx.notify();
                        }
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener({
                        let id = id.clone();
                        move |view, event: &gpui::MouseDownEvent, window, cx| {
                            if let Some(focus) = &view.clear_groups.focus {
                                focus.focus(window, cx);
                            }
                            view.clear_groups.active = id.to_string();
                            view.clear_groups.menu = Some((id.to_string(), event.position));
                            cx.notify();
                        }
                    }),
                )
                .on_drag(
                    ClearDrag {
                        id: id.to_string(),
                        title,
                    },
                    |drag, _, _, cx| cx.new(|_| drag.clone()),
                )
                .on_drag_move::<ClearDrag>(cx.listener({
                    let id = id.clone();
                    move |view, event: &gpui::DragMoveEvent<ClearDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let next = (event.drag(cx).id != id.as_ref()).then(|| {
                            (
                                id.to_string(),
                                event.event.position.y > event.bounds.center().y,
                            )
                        });
                        if view.clear_groups.drop != next {
                            view.clear_groups.drop = next;
                            cx.notify();
                        }
                    }
                }))
                .on_drop::<ClearDrag>(cx.listener(move |view, drag: &ClearDrag, _, cx| {
                    let drop = view.clear_groups.drop.take();
                    if let Some((target, after)) = drop.filter(|(target, _)| target == id.as_ref())
                    {
                        view.clear_reorder(&drag.id, &target, after, cx);
                    }
                    cx.notify();
                }));
            if let Some(after) = marker.filter(|_| cx.has_active_drag()) {
                row = row.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .h(theme.metrics.space_2xs)
                        .bg(theme.colors.accent)
                        .debug_selector(|| "clear-group-drop".into())
                        .when(after, |line| line.bottom_0())
                        .when(!after, |line| line.top_0()),
                );
            }
            list = list.child(row);
        }
        let menu = self.clear_group_menu(&groups, cx);
        let details = selected.map(|group| self.clear_group_details(group, window, cx));
        stack(cx)
            .id("settings-clear-groups")
            .debug_selector(|| "settings-clear-groups".into())
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(theme.metrics.panel_gap)
                    .child(
                        div()
                            .flex_none()
                            .w(theme.metrics.space_lg * 13.)
                            .border_r_1()
                            .border_color(theme.colors.border_soft)
                            .pr(theme.metrics.space_sm)
                            .child(
                                PanelHeader::new(t.t("clearGroups.title")).action(
                                    IconButton::new("clear-add", "plus", t.t("clearGroups.add"))
                                        .on_click(cx.listener(|view, _, _, cx| view.clear_add(cx))),
                                ),
                            )
                            .child(list),
                    )
                    .child(div().flex_1().min_w_0().children(details)),
            )
            .children(menu)
            .children(self.clear_groups.error.clone().map(|error| {
                div()
                    .id("clear-groups-error")
                    .role(gpui::Role::Alert)
                    .text_color(theme.colors.warning)
                    .child(error)
            }))
            .into_any_element()
    }

    fn clear_group_menu(&self, groups: &[Value], cx: &mut Context<Self>) -> Option<ContextMenu> {
        let (id, position) = self.clear_groups.menu.clone()?;
        let t = *cx.global::<Translator>();
        let index = groups.iter().position(|group| group["id"] == id);
        let mut items = Vec::new();
        if let Some(index) = index {
            let hidden = groups[index]["hiddenInPreview"] == true;
            items.push(
                MenuItem::new(t.t("common.rename"))
                    .on_click(clear_menu_listener(cx, {
                        let id = id.clone();
                        move |view, window, cx| view.clear_rename(&id, window, cx)
                    }))
                    .into(),
            );
            items.push(
                MenuItem::new(t.t(if hidden {
                    "toolbar.show"
                } else {
                    "theme.object.hide"
                }))
                .on_click(clear_menu_listener(cx, {
                    let id = id.clone();
                    move |view, _, cx| {
                        view.clear_update(
                            &id,
                            |group| group["hiddenInPreview"] = json!(!hidden),
                            cx,
                        )
                    }
                }))
                .into(),
            );
            items.push(MenuEntry::Separator);
        }
        for (action, label, key) in CLEAR_ACTIONS {
            if index.is_none() && action != "paste" {
                continue;
            }
            let target = id.clone();
            items.push(
                MenuItem::new(t.t(label))
                    .disabled(action == "paste" && self.clear_groups.clipboard.is_none())
                    .meta(crate::keys::format_shortcut_label(&clear_shortcut(key)))
                    .on_click(clear_menu_listener(cx, move |view, _, cx| {
                        view.clear_action(&target, action, cx)
                    }))
                    .into(),
            );
        }
        Some(ContextMenu::new(
            "clear-group-menu",
            position,
            items,
            clear_menu_listener(cx, |view, _, cx| {
                view.clear_groups.menu = None;
                cx.notify();
            }),
        ))
    }

    fn clear_group_details(
        &mut self,
        group: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let id = group["id"].as_str().unwrap_or("");
        let title = clear_icons::title(group, &t);
        let input = self.clear_name_input(id, &title, window, cx);
        let name = div().debug_selector(|| "clear-group-name".into()).child(
            orbit_ui::controls::TextInput::new("clear-group-name", &input),
        );
        let mut panel = stack(cx)
            .child(Field::new(t.t("clearGroups.name"), name))
            .child(self.clear_icon_fields(group, id, cx));
        let layers = group["layers"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for (layer, glyph) in LAYERS {
            let on = layers.iter().any(|item| item == layer);
            let options: &[&str] = match layer {
                "slide" => &["stopPresentationTimeline", "clearPresentationNext"],
                "announcements" => &["stopAnnouncementsTimeline"],
                _ => &[],
            };
            let label = t.t(&format!("clearGroups.layer.{layer}"));
            let row =
                div()
                    .flex()
                    .items_center()
                    .gap(theme.metrics.space_xs)
                    .child(icon(glyph).text_color(theme.colors.text_muted))
                    .child(
                        div()
                            .debug_selector(move || format!("clear-layer-toggle-{layer}"))
                            .child(
                                CheckboxField::new(
                                    SharedString::from(format!("clear-layer-{layer}")),
                                    label.clone(),
                                    on,
                                )
                                .on_change(
                                    self.clear_group_change(id, cx, move |group, checked: bool| {
                                        if let Some(layers) = group["layers"].as_array_mut() {
                                            if !checked {
                                                layers.retain(|item| item != layer);
                                            }
                                            if checked && !layers.iter().any(|item| item == layer) {
                                                layers.push(json!(layer));
                                            }
                                        }
                                    }),
                                ),
                            ),
                    );
            panel = panel.child(if options.is_empty() {
                row
            } else {
                let key = format!("clear-options-{layer}");
                let title = t.format("clearGroups.layerOptions", &[("layer", &label)]);
                let tint = clear_icons::tint(group)
                    .map(data_color)
                    .unwrap_or(theme.colors.text_muted);
                let trigger = NativeButton::new(SharedString::from(key.clone()))
                    .debug_selector(move || key.clone())
                    .size(theme.metrics.control_height_compact)
                    .accessibility_label(title.clone())
                    .tooltip(tooltip_text(title))
                    .bg(theme.colors.control_bg)
                    .rounded(theme.metrics.radius_sm)
                    .hover(|style| style.bg(theme.colors.control_bg_hover))
                    .focus_visible(|style| style.border_1().border_color(theme.colors.focus_ring))
                    .child(icon("settings").text_color(tint))
                    .on_click(cx.listener(self.clear_popup_toggle(id, layer)));
                let mut popover = self.clear_popup(trigger, id, layer, cx);
                if self.clear_popup_open(id, layer) {
                    let mut controls = clear_popup_panel(cx);
                    for &flag in options {
                        let enabled = if flag == "clearPresentationNext" {
                            group[flag] == true
                        } else {
                            group[flag] != false
                        };
                        controls = controls.child(
                            div()
                                .debug_selector(move || format!("clear-layer-option-{flag}"))
                                .child(
                                    CheckboxField::new(
                                        SharedString::from(format!("clear-flag-{flag}")),
                                        t.t(&format!("clearGroups.{flag}")),
                                        enabled,
                                    )
                                    .on_change(
                                        self.clear_group_change(id, cx, move |group, enabled| {
                                            group[flag] = json!(enabled)
                                        }),
                                    ),
                                ),
                        );
                    }
                    popover = popover.content(controls);
                }
                row.child(popover)
            });
        }
        panel.into_any_element()
    }

    fn clear_icon_fields(&self, group: &Value, id: &str, cx: &Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let label = t.t("clearGroups.icon");
        let fallback = "circle";
        let trigger = NativeButton::new("clear-icon-picker")
            .debug_selector(|| "clear-icon-picker".into())
            .accessibility_label(label.clone())
            .tooltip(tooltip_text(label.clone()))
            .h(theme.metrics.control_height_compact)
            .px(theme.metrics.space_sm)
            .gap(theme.metrics.space_xs)
            .rounded(theme.metrics.radius_sm)
            .bg(theme.colors.control_bg)
            .hover(|style| style.bg(theme.colors.control_bg_hover))
            .focus_visible(|style| style.border_1().border_color(theme.colors.focus_ring))
            .child(ClearIcon::new(
                group,
                fallback.into(),
                theme.colors.text,
                theme.metrics.space_lg,
            ))
            .child(icon("chevron-down").text_color(theme.colors.text_muted))
            .on_click(cx.listener(self.clear_popup_toggle(id, "icon")));
        let mut popover = self.clear_popup(trigger, id, "icon", cx);
        if self.clear_popup_open(id, "icon") {
            let mut presets = div()
                .debug_selector(|| "clear-icon-presets".into())
                .grid()
                .grid_cols(4)
                .gap(theme.metrics.space_xs);
            for (name, _, description) in clear_icons::PRESETS {
                let kind = format!("ImageType{name}");
                let selected = group["imageType"] == kind.as_str();
                let mut sample = json!({"imageType": kind});
                if let Some(tint) = clear_icons::tint(group) {
                    sample["iconTinted"] = json!(true);
                    sample["iconTint"] = json!(tint);
                }
                let description = clear_icons::preset_label(description, &t);
                presets = presets.child(
                    NativeButton::new(SharedString::from(format!("clear-icon-{name}")))
                        .debug_selector(move || format!("clear-icon-option-{name}"))
                        .accessibility_label(description.clone())
                        .tooltip(tooltip_text(description))
                        .size(theme.metrics.control_height)
                        .rounded(theme.metrics.radius_sm)
                        .bg(if selected {
                            theme.colors.selected
                        } else {
                            theme.colors.control_bg
                        })
                        .hover(|style| {
                            style.bg(if selected {
                                theme.colors.selected
                            } else {
                                theme.colors.control_bg_hover
                            })
                        })
                        .focus_visible(|style| {
                            style.border_1().border_color(theme.colors.focus_ring)
                        })
                        .child(ClearIcon::new(
                            &sample,
                            fallback.into(),
                            theme.colors.text,
                            theme.metrics.space_lg,
                        ))
                        .on_click(cx.listener({
                            let id = id.to_owned();
                            move |view, _, _, cx| {
                                view.clear_groups.popup = None;
                                view.clear_update(
                                    &id,
                                    |group| {
                                        group["imageType"] = json!(kind);
                                        if let Some(fields) = group.as_object_mut() {
                                            fields.remove("imageData");
                                        }
                                    },
                                    cx,
                                );
                                cx.notify();
                            }
                        })),
                );
            }
            let id = id.to_owned();
            popover = popover.content(
                clear_popup_panel(cx).child(presets).child(
                    ActionButton::new("clear-icon-import", t.t("clearGroups.importIcon"))
                        .variant(ButtonVariant::Secondary)
                        .compact()
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.clear_import_icon(&id, cx)),
                        ),
                ),
            );
        }
        let default = rgb_to_hex(
            Rgb {
                red: 255,
                green: 255,
                blue: 255,
            },
            255,
        );
        let tinted = group["iconTinted"] == true;
        let row = action_row(cx)
            .child(popover)
            .child(
                div()
                    .debug_selector(|| "clear-icon-tint-toggle".into())
                    .child(
                        CheckboxField::new("clear-icon-tinted", t.t("clearGroups.tint"), tinted)
                            .compact()
                            .on_change(self.clear_group_change(id, cx, {
                                let default = default.clone();
                                move |group, on: bool| {
                                    group["iconTinted"] = json!(on);
                                    if on && group.get("iconTint").is_none() {
                                        group["iconTint"] = json!(default);
                                    }
                                }
                            })),
                    ),
            )
            .child(
                div().debug_selector(|| "clear-icon-color".into()).child(
                    ColorPicker::new(
                        "clear-icon-tint",
                        t.t("clearGroups.tint"),
                        group["iconTint"].as_str().unwrap_or(&default).to_owned(),
                    )
                    .compact()
                    .close_on_selection()
                    .disabled(!tinted)
                    .on_change(self.clear_group_change(
                        id,
                        cx,
                        |group, color: String| {
                            if color == "transparent" {
                                group["iconTinted"] = json!(false);
                            } else {
                                group["iconTint"] = json!(color);
                            }
                        },
                    )),
                ),
            );
        Field::new(label, row).inline().into_any_element()
    }

    fn clear_import_icon(&mut self, id: &str, cx: &mut Context<Self>) {
        self.clear_groups.popup = None;
        let content = self.runtime.content.read(cx);
        let generation = content.load_generation;
        let path = content.workspace_path.clone();
        let id = id.to_owned();
        self.host_call(
            "selectMacroImage",
            vec![json!(path)],
            cx,
            move |view, result, cx| {
                if view.runtime.content.read(cx).load_generation != generation {
                    return;
                }
                match result {
                    Ok(icon) if icon["imageData"].is_string() => view.clear_update(
                        &id,
                        |group| {
                            group["imageType"] = icon["imageType"].clone();
                            group["imageData"] = icon["imageData"].clone();
                        },
                        cx,
                    ),
                    Ok(_) => {}
                    Err(error) => {
                        view.clear_groups.error = Some(error);
                        cx.notify();
                    }
                }
            },
        );
        cx.notify();
    }

    fn clear_popup_open(&self, id: &str, part: &'static str) -> bool {
        self.clear_groups
            .popup
            .as_ref()
            .is_some_and(|(group, pane)| group == id && *pane == part)
    }

    fn clear_popup_toggle(
        &self,
        id: &str,
        part: &'static str,
    ) -> impl Fn(&mut Self, &gpui::ClickEvent, &mut Window, &mut Context<Self>) + 'static {
        let id = id.to_owned();
        move |view, _, _, cx| {
            view.clear_groups.popup =
                (!view.clear_popup_open(&id, part)).then(|| (id.clone(), part));
            cx.notify();
        }
    }

    fn clear_popup(
        &self,
        trigger: impl IntoElement,
        id: &str,
        part: &'static str,
        cx: &Context<Self>,
    ) -> Popover {
        let id = id.to_owned();
        Popover::new(SharedString::from(format!("clear-popup-{part}")), trigger).on_dismiss(
            clear_menu_listener(cx, move |view, _, cx| {
                if view.clear_popup_open(&id, part) {
                    view.clear_groups.popup = None;
                    cx.notify();
                }
            }),
        )
    }
}

fn clear_popup_panel(cx: &gpui::App) -> gpui::Div {
    let theme = cx.theme();
    stack(cx)
        .p(theme.metrics.space_sm)
        .border_1()
        .border_color(theme.colors.border)
        .rounded(theme.metrics.radius_sm)
        .bg(theme.colors.popover_bg)
}

fn clear_menu_listener(
    cx: &Context<SettingsView>,
    handle: impl Fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>) + 'static,
) -> impl Fn((), &mut Window, &mut gpui::App) + 'static {
    let owner = cx.weak_entity();
    move |(), window, cx| {
        owner.update(cx, |view, cx| handle(view, window, cx)).ok();
    }
}
