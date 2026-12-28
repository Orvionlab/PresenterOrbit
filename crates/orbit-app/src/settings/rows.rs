//! `SettingsRows.tsx` and `settings-media.css`: the grouped rows of the Media, Import, Audio, Inputs, Video
//! and Integrations panels, and the header of a subpage.

use std::{cell::Cell, rc::Rc};

use gpui::{div, prelude::*, px, AnyElement, App, Bounds, Div, Pixels, SharedString, Window};
use orbit_ui::controls::{
    ActionButton, ButtonVariant, ContextMenu, IconButton, MenuEntry, MenuItem, Select,
    SelectOption, ToggleSwitch,
};
use orbit_ui::{icon, ActiveTheme};

/// The widest a settings page grows; every panel and subpage is centred at most this wide.
pub const CONTENT_MAX_WIDTH: f32 = 760.;

pub(crate) fn source_menu_trigger(
    id: &'static str,
    label: String,
    open: impl Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> Div {
    menu_trigger(id, label, false, open)
}

#[derive(Default)]
pub(crate) struct ChoiceMenu(Option<(String, Bounds<Pixels>, Option<gpui::FocusHandle>)>);

pub(crate) struct Choices {
    pub id: String,
    pub options: Vec<SelectOption<String>>,
    pub selected: String,
    pub disabled: bool,
    pub extra: Option<MenuItem>,
}

impl ChoiceMenu {
    pub(crate) fn render<V: 'static>(
        &self,
        choices: Choices,
        anchor: fn(&mut V) -> &mut Self,
        change: impl Fn(&mut V, &str, &mut gpui::Context<V>) + 'static,
        cx: &gpui::Context<V>,
    ) -> Div {
        let Choices {
            id,
            options,
            selected,
            disabled,
            extra,
        } = choices;
        let label = options
            .iter()
            .find(|o| o.value == selected)
            .map_or_else(String::new, |o| o.label.to_string());
        let trigger = id.clone();
        menu_trigger(
            SharedString::from(id.clone()),
            label,
            disabled,
            cx.listener(move |view, bounds, window, cx| {
                anchor(view).0 = Some((trigger.clone(), *bounds, window.focused(cx)));
                cx.notify();
            }),
        )
        .children(
            self.0
                .as_ref()
                .filter(|(key, _, _)| key == &id && !disabled)
                .map(|(_, bounds, focus)| {
                    let weak = cx.weak_entity();
                    let change = std::rc::Rc::new(change);
                    let mut entries: Vec<MenuEntry> = options
                        .into_iter()
                        .map(|option| {
                            let weak = weak.clone();
                            let change = change.clone();
                            let checked = option.value == selected;
                            MenuItem::new(option.label)
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    if !checked || option.value.is_empty() {
                                        weak.update(cx, |view, cx| change(view, &option.value, cx))
                                            .ok();
                                    }
                                })
                                .into()
                        })
                        .collect();
                    if let Some(extra) = extra {
                        entries.extend([MenuEntry::Separator, extra.into()]);
                    }
                    let focus = focus.clone();
                    ContextMenu::new(
                        "editor-action-menu",
                        bounds.bottom_left(),
                        entries,
                        move |_, window, cx| {
                            weak.update(cx, |view, cx| {
                                anchor(view).0 = None;
                                cx.notify();
                            })
                            .ok();
                            if let Some(focus) = &focus {
                                focus.focus(window, cx);
                            }
                        },
                    )
                    .attached_to(*bounds)
                    .width(bounds.size.width)
                }),
        )
    }
}

fn menu_trigger(
    id: impl Into<gpui::ElementId>,
    label: String,
    disabled: bool,
    open: impl Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> Div {
    let bounds = Rc::new(Cell::new(None));
    let measured = bounds.clone();
    div()
        .relative()
        .child(
            gpui::canvas(
                move |bounds, _, _| measured.set(Some(bounds)),
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .child(
            ActionButton::new(id, label)
                .compact()
                .variant(ButtonVariant::Secondary)
                .menu_trigger()
                .disabled(disabled)
                .on_click(move |_, window, cx| {
                    if let Some(bounds) = bounds.get() {
                        open(&bounds, window, cx);
                    }
                }),
        )
}

/// `.media-settings`: a panel column at most 760 px wide, centred in the content area.
pub fn column(cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(cx.theme().metrics.control_gap)
        .w_full()
        .max_w(px(CONTENT_MAX_WIDTH))
        .mx_auto()
}

/// `.media-settings-group`: rows on a strong panel fill with a rule between them.
pub fn group(rows: impl IntoIterator<Item = AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    let mut group = div()
        .flex()
        .flex_col()
        .w_full()
        .rounded(theme.metrics.radius_sm)
        .bg(theme.colors.panel_bg_strong);
    for (index, row) in rows.into_iter().enumerate() {
        group = group.child(
            div()
                .when(index > 0, |this| {
                    this.border_t_1().border_color(theme.colors.border)
                })
                .child(row),
        );
    }
    group
}

pub(crate) fn row_frame(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(theme.metrics.space_md)
        .min_h(theme.metrics.control_height + theme.metrics.space_md + theme.metrics.space_2xs)
        .px(theme.metrics.space_md)
        .py(theme.metrics.space_sm)
        .text_size(theme.metrics.font_sm)
        .text_color(theme.colors.text)
}

/// `.media-settings-label`: the label with an optional description under it.
fn label_block(label: SharedString, description: Option<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(theme.metrics.space_2xs)
        .child(div().child(label))
        .children(
            description
                .map(|description| div().text_color(theme.colors.text_muted).child(description)),
        )
}

/// `SettingRow`: a label, an optional description, and a control on the right.
pub fn setting_row(
    label: impl Into<SharedString>,
    description: Option<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    row_frame(cx)
        .child(label_block(label.into(), description, cx))
        .child(div().flex_none().child(control))
        .into_any_element()
}

pub fn setting_field_row(
    id: &'static str,
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    row_frame(cx)
        .child(label_block(label.into(), None, cx))
        .child(
            div()
                .id(id)
                .debug_selector(move || id.into())
                .w(gpui::relative(0.5))
                .flex_none()
                .child(control),
        )
        .into_any_element()
}

pub(crate) fn blur_on_outside(
    field: gpui::Stateful<Div>,
    state: &gpui::Entity<orbit_ui::controls::InputState>,
) -> gpui::Stateful<Div> {
    let state = state.clone();
    field.on_mouse_down_out(move |_, window, cx| {
        use gpui::Focusable as _;
        if state.read(cx).focus_handle(cx).is_focused(window) {
            window.blur(cx);
        }
    })
}

/// `SettingToggle`.
pub fn toggle_row(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    description: Option<SharedString>,
    checked: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let label = label.into();
    setting_row(
        label.clone(),
        description,
        ToggleSwitch::new(id.into(), label, checked)
            .bare()
            .on_change(on_change),
        cx,
    )
}

/// `SettingSelect`: the label on the left and a select that takes the rest of the row.
pub fn select_row<T: Clone + PartialEq + 'static>(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    options: Vec<SelectOption<T>>,
    value: impl Into<Option<T>>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let label = label.into();
    row_frame(cx)
        .child(label_block(label.clone(), None, cx))
        .child(
            div().w(px(290.)).flex_none().child(
                Select::new(id.into(), options, value)
                    .label(label)
                    .on_change(on_change),
            ),
        )
        .into_any_element()
}

/// `SettingLink`: a row that opens a subpage; the whole row is the button.
pub fn link_row(
    id: impl Into<SharedString>,
    glyph: Option<&'static str>,
    label: impl Into<SharedString>,
    on_open: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let hover = theme.colors.accent_soft;
    row_frame(cx)
        .id(id.into())
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .on_click(move |_, window, cx| on_open(window, cx))
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme.metrics.space_sm)
                .children(glyph.map(|glyph| icon(glyph).text_color(theme.colors.text)))
                .child(label.into()),
        )
        .child(
            icon("arrow-right")
                .size(theme.metrics.font_md)
                .text_color(theme.colors.text),
        )
        .into_any_element()
}

/// `SubpageHeader`: a back button and the page title.
pub fn subpage_header(
    id: impl Into<SharedString>,
    back_label: impl Into<SharedString>,
    title: impl Into<SharedString>,
    on_back: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .gap(theme.metrics.control_gap)
        .child(
            IconButton::new(id.into(), "arrow-left", back_label)
                .on_click(move |_, window, cx| on_back(window, cx)),
        )
        .child(super::ui::heading(title, cx))
        .into_any_element()
}

#[derive(Default)]
pub struct InputListState {
    menu: Option<(String, gpui::Point<gpui::Pixels>)>,
    scroll: gpui::ScrollHandle,
    rename: Option<InputRename>,
}

struct InputRename {
    id: String,
    initial: String,
    allow_empty: bool,
    field: gpui::Entity<orbit_ui::controls::InputState>,
    _subscription: gpui::Subscription,
}

pub enum InputListAction {
    Select,
    Rename(String),
}

impl InputListState {
    fn finish_rename(&mut self, cx: &mut gpui::Context<Self>) -> Option<(String, String)> {
        let rename = self.rename.take()?;
        let title = rename.field.read(cx).value().trim().to_owned();
        cx.notify();
        ((rename.allow_empty || !title.is_empty()) && title != rename.initial)
            .then_some((rename.id, title))
    }
}

#[derive(Clone)]
pub struct InputDrag {
    pub list: &'static str,
    pub id: String,
    pub label: SharedString,
    pub position: usize,
}

impl gpui::Render for InputDrag {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .bg(theme.colors.surface_raised_bg)
            .px(theme.metrics.space_sm)
            .h(theme.metrics.row_height)
            .text_size(theme.metrics.font_sm)
            .child(self.label.clone())
    }
}

pub struct InputList {
    pub id: &'static str,
    pub items: Vec<(String, String)>,
    pub selected: String,
    pub empty: SharedString,
    pub glyph: &'static str,
    pub disabled: bool,
    pub allow_empty_name: bool,
}

impl InputList {
    pub fn render(
        self,
        owner: &gpui::Entity<InputListState>,
        on_action: impl Fn(String, InputListAction, &mut Window, &mut App) + 'static,
        add: impl IntoElement,
        on_remove: impl Fn(String, &mut Window, &mut App) + 'static,
        on_move: impl Fn(String, String, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        use gpui::{AppContext, MouseButton};
        use orbit_ui::controls::{
            input_state, list_row, ContextMenu, InputEvent, MenuItem, Scrollbar, TextInput,
        };
        use orbit_ui::Translator;
        use std::rc::Rc;

        let theme = cx.theme();
        let t = cx.global::<Translator>();
        let on_action = Rc::new({
            let owner = owner.downgrade();
            move |id: String, action: InputListAction, window: &mut Window, cx: &mut App| {
                if matches!(action, InputListAction::Select) {
                    if let Ok(Some((id, title))) = owner.update(cx, InputListState::finish_rename) {
                        on_action(id, InputListAction::Rename(title), window, cx);
                    }
                }
                on_action(id, action, window, cx);
            }
        });
        let on_remove = Rc::new(on_remove);
        let on_move = Rc::new(on_move);
        let state = owner.read(cx);
        let scroll = state.scroll.clone();
        let rename = state.rename.as_ref();
        let items = self.items.iter().enumerate().map(|(index, (id, name))| {
            let selected = *id == self.selected;
            let editing = rename.filter(|rename| rename.id == *id);
            let number = format!("{} {}", t.t("inputs.slot"), index + 1);
            let label: SharedString = if name.is_empty() {
                number.clone().into()
            } else {
                format!("{number}: {name}").into()
            };
            let (select_id, menu_id, target) = (id.clone(), id.clone(), id.clone());
            let (pick, reorder, state) = (on_action.clone(), on_move.clone(), owner.clone());
            let list = self.id;
            let key = SharedString::from(format!("{list}-item-{id}"));
            let title_key = SharedString::from(format!("{list}-title-{id}"));
            let allow_empty = self.allow_empty_name;
            let name_area = div()
                .id(title_key.clone())
                .debug_selector(move || title_key.to_string())
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center();
            let name_area = if let Some(rename) = editing {
                let owner = owner.clone();
                let dismiss = owner.clone();
                let commit = on_action.clone();
                name_area
                    .child(
                        blur_on_outside(div().id("inline-name-field"), &rename.field)
                            .w_full()
                            .debug_selector(move || format!("{list}-rename"))
                            .on_mouse_down_out(move |_, window, cx| {
                                if let Some((id, title)) =
                                    dismiss.update(cx, InputListState::finish_rename)
                                {
                                    commit(id, InputListAction::Rename(title), window, cx);
                                }
                            })
                            .child(
                                TextInput::new(
                                    SharedString::from(format!("{list}-rename")),
                                    &rename.field,
                                )
                                .compact()
                                .label(t.t("common.name")),
                            ),
                    )
                    .capture_key_down(move |event, _, cx| {
                        if event.keystroke.key == "escape" {
                            owner.update(cx, |state, cx| {
                                state.rename = None;
                                cx.notify();
                            });
                            cx.stop_propagation();
                        }
                    })
            } else {
                let (owner, action, id, name) =
                    (owner.clone(), on_action.clone(), id.clone(), name.clone());
                name_area
                    .child(div().min_w_0().truncate().italic().child(name.clone()))
                    .when(!self.disabled, |area| {
                        area.on_click(move |event, window, cx| {
                            if event.click_count() < 2 {
                                return;
                            }
                            cx.stop_propagation();
                            action(id.clone(), InputListAction::Select, window, cx);
                            owner.update(cx, |state, cx| {
                                let field = input_state(name.clone(), window, cx);
                                let action = action.clone();
                                let subscription = cx.subscribe_in(
                                    &field,
                                    window,
                                    move |state, field, event, window, cx| {
                                        if !matches!(
                                            event,
                                            InputEvent::PressEnter { .. } | InputEvent::Blur
                                        ) || !state
                                            .rename
                                            .as_ref()
                                            .is_some_and(|rename| &rename.field == field)
                                        {
                                            return;
                                        }
                                        if let Some((id, title)) = state.finish_rename(cx) {
                                            action(id, InputListAction::Rename(title), window, cx);
                                        }
                                    },
                                );
                                field.update(cx, |input, cx| {
                                    input.focus(window, cx);
                                    input.select_all(window, cx);
                                });
                                state.rename = Some(InputRename {
                                    id: id.clone(),
                                    initial: name.clone(),
                                    allow_empty,
                                    field,
                                    _subscription: subscription,
                                });
                                cx.notify();
                            });
                        })
                    })
            };
            list_row(key.clone(), selected, cx)
                .debug_selector(move || key.to_string())
                .aria_label(label.clone())
                .aria_selected(selected)
                .child(icon(self.glyph))
                .child(
                    div()
                        .flex_none()
                        .child(if name.is_empty() && editing.is_none() {
                            number
                        } else {
                            format!("{number}:")
                        }),
                )
                .child(name_area)
                .when(editing.is_none(), |row| {
                    row.on_click(move |_, window, cx| {
                        pick(select_id.clone(), InputListAction::Select, window, cx);
                    })
                })
                .when(!self.disabled && editing.is_none(), |row| {
                    row.on_mouse_down(MouseButton::Right, move |event, _, cx| {
                        state.update(cx, |state, cx| {
                            state.menu = Some((menu_id.clone(), event.position));
                            cx.notify();
                        });
                    })
                    .on_drag(
                        InputDrag {
                            list,
                            id: id.clone(),
                            label,
                            position: index,
                        },
                        |drag, _, _, cx| cx.new(|_| drag.clone()),
                    )
                    .can_drop(move |drag, _, _| {
                        drag.downcast_ref::<InputDrag>()
                            .is_some_and(|drag| drag.list == list)
                    })
                    .drag_over::<InputDrag>(move |style, drag, _, cx| {
                        if drag.position == index || drag.list != list {
                            return style;
                        }
                        let border = style.border_color(cx.theme().colors.accent);
                        if drag.position < index {
                            border.border_b_2()
                        } else {
                            border.border_t_2()
                        }
                    })
                    .on_drop::<InputDrag>(move |drag, _, cx| {
                        if drag.list == list && drag.id != target {
                            reorder(drag.id.clone(), target.clone(), cx);
                        }
                    })
                })
        });
        let menu = owner.read(cx).menu.clone().map(|(target, position)| {
            let close = owner.clone();
            let remove = on_remove.clone();
            ContextMenu::new(
                format!("{}-menu", self.id),
                position,
                vec![MenuItem::new(t.t("inputs.delete"))
                    .icon("trash")
                    .on_click(move |_, window, cx| remove(target.clone(), window, cx))
                    .into()],
                move |_, _, cx| {
                    close.update(cx, |state, cx| {
                        state.menu = None;
                        cx.notify();
                    })
                },
            )
        });
        div()
            .id(self.id)
            .flex()
            .flex_col()
            .w_full()
            .bg(theme.colors.panel_bg_strong)
            .text_size(theme.metrics.font_sm)
            .child(
                div()
                    .relative()
                    .h(theme.metrics.row_height * 4.)
                    .child(
                        div()
                            .id(SharedString::from(format!("{}-items", self.id)))
                            .debug_selector(move || format!("{}-items", self.id))
                            .size_full()
                            .flex()
                            .flex_col()
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .when(self.items.len() > 4, |list| {
                                list.pr(theme.metrics.scrollbar_width())
                            })
                            .children(items)
                            .children(self.items.is_empty().then(|| {
                                div()
                                    .p(theme.metrics.space_sm)
                                    .text_color(theme.colors.text_muted)
                                    .child(self.empty)
                            })),
                    )
                    .child(Scrollbar::vertical(self.id, &scroll)),
            )
            .child(
                div()
                    .flex()
                    .gap(theme.metrics.space_2xs)
                    .p(theme.metrics.space_xs)
                    .border_t_1()
                    .border_color(theme.colors.border)
                    .child(add)
                    .child(
                        IconButton::new(
                            format!("{}-remove", self.id),
                            "minus",
                            t.t("inputs.remove"),
                        )
                        .disabled(self.disabled || self.selected.is_empty())
                        .on_click(move |_, window, cx| {
                            on_remove(self.selected.clone(), window, cx)
                        }),
                    ),
            )
            .children(menu)
            .into_any_element()
    }
}

pub fn move_input(inputs: &[serde_json::Value], id: &str, target: &str) -> Vec<serde_json::Value> {
    let mut next = inputs.to_vec();
    if let (Some(from), Some(to)) = (
        inputs.iter().position(|input| input["id"] == id),
        inputs.iter().position(|input| input["id"] == target),
    ) {
        let input = next.remove(from);
        next.insert(to, input);
    }
    next
}
