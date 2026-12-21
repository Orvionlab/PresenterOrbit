//! The Manage Workspaces window, a port of `ManageWorkspacesDialog.tsx`: the registered workspaces with the tools
//! of a ProPresenter list footer. Naming and deleting open the prompt window.

use super::collaboration::role_label;
use gpui::{
    div, prelude::*, px, Context, Entity, FontWeight, MouseButton, Pixels, Point, SharedString,
    Subscription, WeakEntity, Window,
};
use orbit_host::collaboration::{Access, Role};
use orbit_host::Host;
use orbit_ui::controls::{input_state, Field, InputState, TextInput};
use orbit_ui::controls::{
    list_row, ActionButton, ButtonVariant, ContextMenu, IconButton, MenuEntry, MenuItem,
};
use orbit_ui::controls::{Select, SelectOption};
use orbit_ui::{icon, ActiveTheme, Translator};

use super::{request_prompt, Item, Prompt, SharedWorkspaces, Workspaces};

#[derive(Clone, Copy, PartialEq)]
enum MenuKind {
    Add,
    Row,
}

struct Menu {
    kind: MenuKind,
    anchor: Point<Pixels>,
}

pub struct ManageView {
    access: Option<(Entity<InputState>, Entity<InputState>)>,
    host: Host,
    workspaces: Entity<Workspaces>,
    selected: String,
    menu: Option<Menu>,
    _observe: Subscription,
}

impl ManageView {
    fn connect(&mut self, resume: Option<bool>, cx: &mut Context<Self>) {
        let Some((code, relay)) = self.access.as_ref() else {
            return;
        };
        let access = Access {
            code: code.read(cx).value().to_string(),
            relay: relay.read(cx).value().trim().to_owned(),
        };
        self.workspaces
            .update(cx, |w, cx| w.connect_workspace(resume, access, cx));
        if !self.workspaces.read(cx).collaboration.can_invite() {
            self.access = None;
        }
    }

    fn collaboration_controls(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = *cx.global::<Translator>();
        let m = cx.theme().metrics;
        let workspaces = self.workspaces.read(cx);
        let state = &workspaces.collaboration;
        let active = workspaces.active().map(|item| item.name.clone());
        let button = |key: &'static str| {
            ActionButton::new(key, t.t(key))
                .compact()
                .variant(ButtonVariant::Secondary)
        };
        let roles = || {
            [
                Role::Editor,
                Role::Presentations,
                Role::Playlists,
                Role::Viewer,
            ]
            .into_iter()
            .map(|r| SelectOption::new(r, t.t(role_label(r))))
            .collect()
        };
        let mut members = div()
            .id("workspace-members")
            .max_h(m.row_height * 5.)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(m.space_xs);
        for (&id, member) in &state.members {
            let owner = self.workspaces.clone();
            let mut row = div()
                .id(SharedString::from(format!("collab-{id}")))
                .flex_none()
                .flex()
                .flex_wrap()
                .gap(m.space_xs)
                .items_center();
            if let Some(device) = &member.device {
                let mut identity = device.peer.to_string().chars().take(8).collect::<String>();
                if !device.name.trim().is_empty() {
                    identity.push_str(&format!(" · {}", device.name));
                }
                row = row.child(div().flex_1().min_w_0().truncate().child(identity));
                if let Some(end) = device
                    .expires
                    .and_then(|ts| i64::try_from(ts).ok())
                    .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
                {
                    row = row.child(
                        end.with_timezone(&chrono::Local)
                            .format("%d/%m %H:%M")
                            .to_string(),
                    );
                } else if member.remember {
                    row = row.child(t.t("collab.always"));
                }
            }
            row = row.child(member.status.clone());
            if member.hosting && member.remember {
                row = row.child(div().flex_1().min_w_0().child(
                    Select::new("role", roles(), member.role).on_change(move |role, _, cx| {
                        owner.update(cx, |w, cx| w.update_device(id, Some(role), cx))
                    }),
                ));
            } else if member.hosting || member.device.is_some() {
                row = row.child(t.t(role_label(member.role)));
            }
            if let Some(ticket) = member.ticket.clone() {
                row = row.child(
                    button(if member.copied {
                        "collab.copied"
                    } else {
                        "collab.copy"
                    })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(ticket.clone()));
                        v.workspaces.update(cx, |w, cx| {
                            if let Some(member) = w.collaboration.members.get_mut(&id) {
                                member.copied = true;
                                cx.notify();
                            }
                        });
                    })),
                );
            }
            if let Some(key) = member.conflict.clone() {
                row = row.child(key);
                for (label, local) in [("collab.local", true), ("collab.remote", false)] {
                    row = row.child(button(label).on_click(cx.listener(move |v, _, _, cx| {
                        v.workspaces
                            .update(cx, |w, cx| w.resolve_workspace(id, local, cx))
                    })));
                }
            }
            let stop = if !member.remember {
                "collab.stop"
            } else if member.hosting {
                "collab.revoke"
            } else {
                "collab.forget"
            };
            members = members.child(row.child(button(stop).on_click(cx.listener(
                move |v, _, _, cx| {
                    v.workspaces
                        .update(cx, |w, cx| w.update_device(id, None, cx))
                },
            ))));
        }
        let disabled = active.is_none() || workspaces.switching.is_some();
        let owner = self.workspaces.clone();
        let duration_owner = self.workspaces.clone();
        let durations = [
            (None, "collab.session"),
            (Some(1), "collab.hour"),
            (Some(24), "collab.day"),
            (Some(0), "collab.always"),
        ]
        .into_iter()
        .map(|(h, key)| SelectOption::new(h, t.t(key)))
        .collect();
        let controls = div()
            .flex()
            .flex_wrap()
            .gap(m.space_xs)
            .items_center()
            .child(div().flex_1().min_w_0().child(
                Select::new("invite-role", roles(), state.role).on_change(move |role, _, cx| {
                    owner.update(cx, |w, cx| {
                        w.collaboration.role = role;
                        cx.notify();
                    })
                }),
            ))
            .child(div().flex_1().min_w_0().child(
                Select::new("invite-duration", durations, Some(state.hours)).on_change(
                    move |hours, _, cx| {
                        duration_owner.update(cx, |w, cx| {
                            w.collaboration.hours = hours;
                            cx.notify();
                        })
                    },
                ),
            ))
            .child(
                button("collab.share")
                    .disabled(disabled)
                    .on_click(cx.listener(|v, _, _, cx| v.connect(None, cx))),
            );
        let join = div()
            .flex()
            .flex_wrap()
            .gap(m.space_xs)
            .items_center()
            .when(state.members.is_empty(), |row| {
                row.child(
                    button("collab.join")
                        .disabled(disabled)
                        .on_click(cx.listener(|v, _, _, cx| v.connect(Some(false), cx))),
                )
                .child(
                    button("collab.resume")
                        .disabled(disabled)
                        .on_click(cx.listener(|v, _, _, cx| v.connect(Some(true), cx))),
                )
            });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .mx(m.panel_padding)
            .mt(m.space_md)
            .gap(m.space_xs)
            .child(
                div()
                    .truncate()
                    .child(t.t("collab.title"))
                    .child(" · ")
                    .children(active),
            )
            .child(members)
            .when_some(
                workspaces.active().filter(|_| {
                    !state.loading
                        && state
                            .members
                            .values()
                            .all(|member| !member.hosting && member.device.is_some())
                }),
                |root, source| {
                    let path = source.path.clone();
                    root.child(
                        div().flex().child(
                            button("collab.independent")
                                .disabled(disabled)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.prompt(Prompt::Independent(path.clone()), cx)
                                })),
                        ),
                    )
                },
            )
            .when_some(
                self.access.as_ref().filter(|_| state.can_invite()),
                |root, (code, relay)| {
                    root.child(
                        div()
                            .flex()
                            .gap(m.space_sm)
                            .child(div().flex_1().min_w_0().child(Field::new(
                                t.t("collab.code"),
                                TextInput::new("workspace-access", code),
                            )))
                            .child(div().flex_1().min_w_0().child(Field::new(
                                t.t("collab.relay"),
                                TextInput::new("workspace-relay", relay),
                            ))),
                    )
                },
            )
            .when(state.can_invite(), |root| {
                root.child(controls)
                    .when(state.members.is_empty(), |root| root.child(join))
            })
    }

    pub fn new(host: Host, cx: &mut Context<Self>) -> Self {
        let workspaces = cx.global::<SharedWorkspaces>().0.clone();
        workspaces.update(cx, |workspaces, cx| workspaces.refresh(cx));
        Self {
            access: None,
            host,
            _observe: cx.observe(&workspaces, |_, _, cx| cx.notify()),
            workspaces,
            selected: String::new(),
            menu: None,
        }
    }

    /// The list is read again whenever the window is shown, as it is when it mounts.
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        self.workspaces
            .update(cx, |workspaces, cx| workspaces.refresh(cx));
    }

    /// The selected row, or the active workspace while nothing is selected.
    fn selection(&self, items: &[Item]) -> Option<Item> {
        items
            .iter()
            .find(|item| item.path == self.selected)
            .or_else(|| items.iter().find(|item| item.active))
            .cloned()
    }

    fn open_menu(&mut self, kind: MenuKind, anchor: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(Menu { kind, anchor });
        cx.notify();
    }

    fn prompt(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
        request_prompt(self.host.clone(), prompt, cx);
    }

    fn menu_entries(
        weak: WeakEntity<Self>,
        kind: MenuKind,
        selection: Option<&Item>,
        t: Translator,
    ) -> Vec<MenuEntry> {
        let item = |label: String, action: fn(&mut Self, Option<String>, &mut Context<Self>)| {
            let weak = weak.clone();
            let path = selection.map(|item| item.path.clone());
            MenuItem::new(label).on_click(move |_, _, cx| {
                let path = path.clone();
                weak.update(cx, |view, cx| action(view, path, cx)).ok();
            })
        };
        match kind {
            MenuKind::Add => vec![
                item(t.t("workspace.newMenu"), |view, _, cx| {
                    view.prompt(Prompt::New, cx)
                })
                .into(),
                item(t.t("workspace.openFolderMenu"), |view, _, cx| {
                    view.menu = None;
                    view.workspaces
                        .update(cx, |workspaces, cx| workspaces.choose_folder(cx));
                    cx.notify();
                })
                .into(),
            ],
            MenuKind::Row => {
                let Some(selection) = selection else {
                    return Vec::new();
                };
                vec![
                    item(t.t("workspace.duplicateMenu"), |view, path, cx| {
                        if let Some(path) = path {
                            view.prompt(Prompt::Duplicate(path), cx)
                        }
                    })
                    .disabled(selection.missing)
                    .into(),
                    item(t.t("common.rename"), |view, path, cx| {
                        if let Some(path) = path {
                            view.prompt(Prompt::Rename(path), cx)
                        }
                    })
                    .into(),
                    item(t.t("workspace.revealMenu"), |view, path, cx| {
                        view.menu = None;
                        if let Some(path) = path {
                            view.workspaces
                                .update(cx, |workspaces, cx| workspaces.reveal(&path, cx));
                        }
                        cx.notify();
                    })
                    .disabled(selection.missing)
                    .into(),
                ]
            }
        }
    }
}

impl Render for ManageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.access.is_none() && self.workspaces.read(cx).collaboration.can_invite() {
            let code = input_state(String::new(), window, cx);
            code.update(cx, |s, cx| s.set_masked(true, window, cx));
            self.access = Some((code, input_state(String::new(), window, cx)));
        }
        let collaboration = self.collaboration_controls(cx);
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let (items, error) = {
            let workspaces = self.workspaces.read(cx);
            (workspaces.items.clone(), workspaces.error.clone())
        };
        let selection = self.selection(&items);
        let list = items.iter().enumerate().map(|(index, item)| {
            let path = item.path.clone();
            let (select, menu) = (path.clone(), path);
            list_row(
                SharedString::from(format!("workspace-row-{index}")),
                item.path == self.selected,
                cx,
            )
            .h_auto()
            .py(theme.metrics.space_xs)
            .on_click(cx.listener(move |view, _, _, cx| {
                view.selected = select.clone();
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                    view.selected = menu.clone();
                    view.open_menu(MenuKind::Row, event.position, cx);
                }),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(38.))
                    .flex()
                    .justify_center()
                    .children(
                        item.active
                            .then(|| icon("check").text_color(theme.colors.text)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(item.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme.metrics.font_sm)
                            .text_color(theme.colors.text_muted)
                            .child(if item.missing {
                                t.t("workspace.missing")
                            } else {
                                item.folder()
                            }),
                    ),
            )
        });
        let removable = selection.as_ref().is_some_and(|item| !item.active);
        let has_selection = selection.is_some();
        let remove_path = selection.as_ref().map(|item| item.path.clone());
        let menu = self.menu.as_ref().map(|menu| {
            ContextMenu::new(
                "workspace-menu",
                menu.anchor,
                Self::menu_entries(cx.weak_entity(), menu.kind, selection.as_ref(), t),
                {
                    let weak = cx.weak_entity();
                    move |_, _, cx| {
                        weak.update(cx, |view, cx| {
                            view.menu = None;
                            cx.notify();
                        })
                        .ok();
                    }
                },
            )
        });
        div()
            .id("manage-workspaces")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .child(collaboration)
            .child(
                div()
                    .id("manage-workspaces-list")
                    .flex()
                    .flex_col()
                    .mt(theme.metrics.space_md)
                    .mx(theme.metrics.panel_padding)
                    .max_h_full()
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.panel_bg_strong)
                    .children(list),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(theme.metrics.control_gap)
                    .mx(theme.metrics.panel_padding)
                    .mb(theme.metrics.space_md)
                    .border_1()
                    .border_t_0()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.panel_bg)
                    .child(
                        IconButton::new("workspace-add", "plus", t.t("workspace.add")).on_click(
                            cx.listener(|view, _, window, cx| {
                                view.open_menu(MenuKind::Add, window.mouse_position(), cx)
                            }),
                        ),
                    )
                    .child(
                        IconButton::new("workspace-remove", "trash", t.t("workspace.remove"))
                            .disabled(!removable)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if let Some(path) = remove_path.clone() {
                                    view.prompt(Prompt::Delete(path), cx);
                                }
                            })),
                    )
                    .child(
                        IconButton::new("workspace-more", "settings", t.t("workspace.more"))
                            .disabled(!has_selection)
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.open_menu(MenuKind::Row, window.mouse_position(), cx)
                            })),
                    ),
            )
            .children(error.map(|error| {
                div()
                    .mx(theme.metrics.panel_padding)
                    .mb(theme.metrics.space_md)
                    .child(error)
            }))
            .children(menu)
    }
}
