//! The Collaborate panel: the sharing status of the active workspace, its invitations, and the computers that
//! answer on the local network.

use std::time::Duration;

use gpui::{div, prelude::*, AnyElement, Context, Entity, SharedString, Window};
use orbit_host::collaboration::{Access, Role, MIN_PASSWORD};
use orbit_ui::controls::{
    input_state, ActionButton, ButtonVariant, InputState, Select, SelectOption, TextInput,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::json;

use super::view::SettingsView;
use super::{rows, ui};
use crate::workspaces::collaboration::{role_label, Member};
use crate::workspaces::{request_prompt, Prompt, Workspaces};

pub const SHARE_PAGE: &str = "collabShare";
const JOIN_PAGE: &str = "collabJoin";
const RESUME_PAGE: &str = "collabResume";
const RELAY_GUIDE: &str = "https://docs.iroh.computer/iroh-services/relays/self-hosted";
const CONTROL_WIDTH: f32 = 290.;
const SEARCH_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Default, PartialEq)]
enum Relay {
    #[default]
    Direct,
    Public,
    Custom,
}

impl Relay {
    fn label(self) -> &'static str {
        match self {
            Self::Direct => "collab.relayDirect",
            Self::Public => "collab.relayPublic",
            Self::Custom => "collab.relayCustom",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Direct => "collab.relayDirectHelp",
            Self::Public => "collab.relayPublicHelp",
            Self::Custom => "collab.relayCustomHelp",
        }
    }
}

/// What was typed for the next connection. It is dropped once that connection starts.
struct Form {
    ticket: Entity<InputState>,
    password: Entity<InputState>,
    relay: Entity<InputState>,
}

#[derive(Default)]
pub struct Collaboration {
    form: Option<Form>,
    relay: Relay,
    searching: bool,
}

fn button(id: impl Into<SharedString>, label: String) -> ActionButton {
    ActionButton::new(id.into(), label)
        .compact()
        .variant(ButtonVariant::Secondary)
}

fn roles(t: Translator) -> Vec<SelectOption<Role>> {
    [
        Role::Editor,
        Role::Presentations,
        Role::Playlists,
        Role::Viewer,
    ]
    .into_iter()
    .map(|role| SelectOption::new(role, t.t(role_label(role))))
    .collect()
}

impl SettingsView {
    fn connect_workspace(&mut self, page: &str, cx: &mut Context<Self>) {
        let (Some(form), Some(workspaces)) = (&self.collaboration.form, self.workspaces.clone())
        else {
            return;
        };
        let (join, relay) = if page != SHARE_PAGE {
            // The invitation says which relay it uses.
            let ticket = form.ticket.read(cx).value().to_string();
            (Some((ticket, page == RESUME_PAGE)), String::new())
        } else {
            let relay = match self.collaboration.relay {
                Relay::Direct => String::new(),
                Relay::Public => "test".into(),
                Relay::Custom => {
                    let address = form.relay.read(cx).value().trim().to_owned();
                    // An empty address would silently mean a direct connection.
                    if !address.starts_with("https://") {
                        let message = cx.global::<Translator>().t("collab.relayInvalid");
                        self.fail(message, cx);
                        return;
                    }
                    address
                }
            };
            (None, relay)
        };
        let password = form.password.read(cx).value().trim().to_owned();
        if password.chars().count() < MIN_PASSWORD {
            let message = cx.global::<Translator>().t("collab.passwordShort");
            self.fail(message, cx);
            return;
        }
        self.status = None;
        let access = Access { relay, password };
        workspaces.update(cx, |w, cx| w.connect_workspace(join, access, cx));
        if !workspaces.read(cx).collaboration.can_invite() {
            self.collaboration.form = None;
            self.close_page(cx);
        }
    }

    pub(super) fn collaboration_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let Some(owner) = self.workspaces.clone() else {
            return orbit_ui::controls::EmptyState::new(t.t("shell.region.unavailable"))
                .into_any_element();
        };
        if let Some(page) = self.page.filter(|page| {
            let state = &owner.read(cx).collaboration;
            state.can_invite() && (*page != SHARE_PAGE || !state.joined)
        }) {
            return self.connection_page(page, owner, window, cx);
        }
        self.search_computers(cx);
        let warning = cx.theme().colors.warning;
        let workspaces = owner.read(cx);
        let state = &workspaces.collaboration;
        let active = workspaces.active();
        let disabled = active.is_none() || workspaces.switching.is_some();
        let joined = state.joined;
        let independent = active.filter(|_| joined).map(|item| {
            let (host, path) = (self.runtime.host.clone(), item.path.clone());
            button("collab-independent", t.t("collab.independent"))
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    request_prompt(host.clone(), Prompt::Independent(path.clone()), cx)
                })
        });
        let mut sharing = workspaces
            .collaboration_status()
            .map_or_else(|| t.t("collab.notShared"), str::to_owned);
        if joined {
            let connection = if state.members.is_empty() {
                t.t("collab.notConnected")
            } else {
                sharing
            };
            sharing = format!("{} · {connection}", t.t("collab.joinedCopy"));
        }
        let mut status = vec![rows::setting_row(
            active.map_or_else(|| t.t("workspace.activeLabel"), |item| item.name.clone()),
            Some(sharing.into()),
            div().children(independent),
            cx,
        )];
        let mut invitations = Vec::new();
        for (&id, member) in &state.members {
            if member.hosting && member.pairing {
                invitations.push(invitation_row(&owner, id, member, t, cx));
            } else {
                status.push(member_row(&owner, id, member, t, cx));
            }
        }
        let invitations = (!invitations.is_empty()).then(|| {
            ui::stack(cx)
                .child(ui::subheading(t.t("collab.ticket"), cx))
                .child(rows::group(invitations, cx))
        });
        let mut choices = Vec::new();
        if !disabled && state.can_invite() {
            if !joined {
                let label = if state.members.is_empty() {
                    "collab.share"
                } else {
                    "collab.shareMore"
                };
                choices.push((SHARE_PAGE, label, "send"));
            } else if state.members.is_empty() {
                choices.push((RESUME_PAGE, "collab.resume", "link"));
            }
            if state.members.is_empty() {
                choices.push((JOIN_PAGE, "collab.join", "link"));
            }
        }
        let choices = (!choices.is_empty()).then(|| {
            ui::action_row(cx).children(choices.into_iter().enumerate().map(
                |(index, (page, label, glyph))| {
                    ActionButton::new(page, t.t(label))
                        .icon(glyph)
                        .variant(if index == 0 {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Secondary
                        })
                        .on_click(cx.listener(move |view, _, _, cx| view.open_page(page, cx)))
                },
            ))
        });
        let error = workspaces.error.clone();
        let settings = self.settings(cx);
        let name = self.text_control(
            "collaboration-name",
            settings["generalSettings"]["collaborationName"]
                .as_str()
                .unwrap_or_default(),
            window,
            cx,
            |view, name, cx| view.patch_general(json!({ "collaborationName": name }), cx),
        );
        rows::column(cx)
            .child(ui::title(t.t("collab.title"), cx))
            .children(error.map(|error| div().text_color(warning).child(error)))
            .child(rows::group(status, cx))
            .children(invitations)
            .children(choices)
            .child(rows::group(
                [rows::setting_row(
                    t.t("collab.deviceName"),
                    Some(t.t("collab.deviceNameHelp").into()),
                    div().w(gpui::px(CONTROL_WIDTH)).child(name),
                    cx,
                )],
                cx,
            ))
            .child(self.network_computers(t, cx))
            .into_any_element()
    }

    /// The options of one new connection, on a subpage: inviting someone, or using a received invitation.
    fn connection_page(
        &mut self,
        page: &'static str,
        owner: Entity<Workspaces>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let form = self.collaboration.form.get_or_insert_with(|| Form {
            ticket: input_state(String::new(), window, cx),
            password: input_state(String::new(), window, cx),
            relay: input_state(String::new(), window, cx),
        });
        let relay_kind = self.collaboration.relay;
        let weak = cx.weak_entity();
        let workspaces = owner.read(cx);
        let state = &workspaces.collaboration;
        let sharing = page == SHARE_PAGE;
        let (title, submit) = match page {
            SHARE_PAGE => ("collab.share", "collab.createInvite"),
            RESUME_PAGE => ("collab.resume", "collab.connect"),
            _ => ("collab.join", "collab.connect"),
        };
        let mut options = Vec::new();
        if sharing {
            let (role_owner, hours_owner) = (owner.clone(), owner.clone());
            let durations = [
                (None, "collab.session"),
                (Some(1), "collab.hour"),
                (Some(24), "collab.day"),
                (Some(0), "collab.always"),
            ]
            .into_iter()
            .map(|(hours, key)| SelectOption::new(hours, t.t(key)))
            .collect();
            options.push(rows::select_row(
                "invite-role",
                t.t("collab.role"),
                roles(t),
                state.role,
                move |role, _, cx| {
                    role_owner.update(cx, |w, cx| {
                        w.collaboration.role = role;
                        cx.notify();
                    })
                },
                cx,
            ));
            options.push(rows::select_row(
                "invite-duration",
                t.t("collab.duration"),
                durations,
                Some(state.hours),
                move |hours, _, cx| {
                    hours_owner.update(cx, |w, cx| {
                        w.collaboration.hours = hours;
                        cx.notify();
                    })
                },
                cx,
            ));
        } else {
            options.push(rows::setting_row(
                t.t("collab.ticket"),
                Some(
                    t.t(if page == RESUME_PAGE {
                        "collab.resumeHelp"
                    } else {
                        "collab.joinHelp"
                    })
                    .into(),
                ),
                div()
                    .w(gpui::px(CONTROL_WIDTH))
                    .child(TextInput::new("workspace-ticket", &form.ticket)),
                cx,
            ));
        }
        options.push(rows::setting_row(
            t.t("collab.password"),
            Some(
                t.t(if sharing {
                    "collab.passwordShareHelp"
                } else {
                    "collab.passwordJoinHelp"
                })
                .into(),
            ),
            div()
                .w(gpui::px(CONTROL_WIDTH))
                .child(TextInput::new("workspace-password", &form.password)),
            cx,
        ));
        if sharing {
            options.push(rows::setting_row(
                t.t("collab.relay"),
                Some(t.t(relay_kind.help()).into()),
                div().w(gpui::px(CONTROL_WIDTH)).child(
                    Select::new(
                        "workspace-relay-kind",
                        [Relay::Direct, Relay::Public, Relay::Custom]
                            .into_iter()
                            .map(|kind| SelectOption::new(kind, t.t(kind.label())))
                            .collect(),
                        relay_kind,
                    )
                    .label(t.t("collab.relay"))
                    .on_change({
                        let weak = weak.clone();
                        move |kind, _, cx| {
                            weak.update(cx, |view, cx| {
                                view.collaboration.relay = kind;
                                view.status = None;
                                cx.notify();
                            })
                            .ok();
                        }
                    }),
                ),
                cx,
            ));
        }
        if sharing && relay_kind == Relay::Custom {
            options.push(rows::setting_row(
                t.t("collab.relayAddress"),
                None,
                div()
                    .w(gpui::px(CONTROL_WIDTH))
                    .child(TextInput::new("workspace-relay", &form.relay)),
                cx,
            ));
        }
        if sharing && relay_kind != Relay::Direct {
            options.push(rows::setting_row(
                t.t("collab.relaySetup"),
                Some(t.t("collab.relaySetupHelp").into()),
                button("collab-relay-guide", t.t("collab.relayGuide")).on_click(cx.listener(
                    |view, _, _, cx| {
                        view.host_call(
                            "openExternalUrl",
                            vec![json!(RELAY_GUIDE)],
                            cx,
                            |view, result, cx| {
                                if let Err(error) = result {
                                    view.fail(error, cx);
                                }
                            },
                        )
                    },
                )),
                cx,
            ));
        }
        let warning = cx.theme().colors.warning;
        rows::column(cx)
            .child(rows::subpage_header(
                "collab-back",
                t.t("common.back"),
                t.t(title),
                move |_, cx| {
                    weak.update(cx, |view, cx| {
                        view.status = None;
                        view.close_page(cx)
                    })
                    .ok();
                },
                cx,
            ))
            .children(
                workspaces
                    .error
                    .clone()
                    .map(|error| div().text_color(warning).child(error)),
            )
            .child(rows::group(options, cx))
            .child(
                ui::action_row(cx).child(
                    ActionButton::new("collab-submit", t.t(submit))
                        .icon(if sharing { "send" } else { "link" })
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.connect_workspace(page, cx)),
                        ),
                ),
            )
            .into_any_element()
    }

    /// Repeats Network Link discovery for as long as this panel is on screen.
    fn search_computers(&mut self, cx: &mut Context<Self>) {
        if self.collaboration.searching || !self.inputs_visible {
            return;
        }
        self.collaboration.searching = true;
        cx.spawn(async move |view, cx| loop {
            let visible = view.update(cx, |view, cx| {
                let visible = view.panel == "collaboration" && view.inputs_visible;
                if !visible {
                    view.collaboration.searching = false;
                } else if !view.membership.discovering {
                    view.membership_discover(cx);
                }
                visible
            });
            if !matches!(visible, Ok(true)) {
                return;
            }
            cx.background_executor().timer(SEARCH_INTERVAL).await;
        })
        .detach();
    }

    fn network_computers(&self, t: Translator, cx: &Context<Self>) -> gpui::Div {
        let search = &self.membership;
        let peers: Vec<AnyElement> = search
            .peers
            .iter()
            .map(|peer| {
                rows::setting_row(
                    peer["title"].as_str().unwrap_or_default().to_owned(),
                    None,
                    ui::muted(peer["host"].as_str().unwrap_or_default().to_owned(), cx),
                    cx,
                )
            })
            .collect();
        let empty = peers.is_empty().then(|| {
            t.t(if search.scanned {
                "collab.noComputers"
            } else {
                "networkLink.membership.scanning"
            })
        });
        ui::stack(cx)
            .child(ui::subheading(t.t("collab.computers"), cx))
            .children((!peers.is_empty()).then(|| rows::group(peers, cx)))
            .children(empty.map(|text| ui::muted(text, cx)))
            .children(search.error.as_ref().map(|error| {
                div()
                    .text_color(cx.theme().colors.warning)
                    .child(t.format("networkLink.membership.failed", &[("error", error)]))
            }))
    }
}

/// An invitation nobody used yet: being made, or ready to copy.
fn invitation_row(
    owner: &Entity<Workspaces>,
    id: uuid::Uuid,
    member: &Member,
    t: Translator,
    cx: &gpui::App,
) -> AnyElement {
    let copy = |id_part: &str, label: &str, text: String, variant| {
        let owner = owner.clone();
        let copied = member.copied.as_ref() == Some(&text);
        ActionButton::new(
            SharedString::from(format!("collab-copy-{id_part}-{id}")),
            t.t(if copied { "collab.copied" } else { label }),
        )
        .icon(if copied { "check" } else { "link" })
        .variant(variant)
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
            owner.update(cx, |w, cx| {
                if let Some(member) = w.collaboration.members.get_mut(&id) {
                    member.copied = Some(text.clone());
                    cx.notify();
                }
            });
        })
    };
    let stop = {
        let owner = owner.clone();
        ActionButton::new(
            SharedString::from(format!("collab-cancel-{id}")),
            t.t("common.cancel"),
        )
        .variant(ButtonVariant::Secondary)
        .on_click(move |_, _, cx| owner.update(cx, |w, cx| w.update_device(id, None, cx)))
    };
    let Some(invitation) = &member.invitation else {
        return rows::setting_row(
            t.t("collab.inviteMaking"),
            Some(t.t("collab.inviteMakingHelp").into()),
            stop,
            cx,
        );
    };
    let theme = cx.theme();
    let mut actions = ui::action_row(cx);
    let mut body = div()
        .flex()
        .flex_col()
        .gap(theme.metrics.space_md)
        .p(theme.metrics.space_md);
    let help = if let Some(code) = &invitation.code {
        let code = code
            .as_bytes()
            .chunks(3)
            .map(String::from_utf8_lossy)
            .collect::<Vec<_>>()
            .join(" ");
        body = body.child(
            div()
                .id(SharedString::from(format!("collab-code-{id}")))
                .text_size(theme.metrics.font_2xl)
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme.colors.text_strong)
                .child(code.clone()),
        );
        actions = actions
            .child(copy(
                "code",
                "collab.copyCode",
                code,
                ButtonVariant::Primary,
            ))
            .child(copy(
                "ticket",
                "collab.copy",
                invitation.ticket.clone(),
                ButtonVariant::Secondary,
            ));
        "collab.sendCode"
    } else {
        actions = actions.child(copy(
            "ticket",
            "collab.copy",
            invitation.ticket.clone(),
            ButtonVariant::Primary,
        ));
        "collab.sendInvite"
    };
    body.child(ui::muted(t.t(help), cx))
        .child(actions.child(stop))
        .into_any_element()
}

fn member_row(
    owner: &Entity<Workspaces>,
    id: uuid::Uuid,
    member: &Member,
    t: Translator,
    cx: &gpui::App,
) -> AnyElement {
    let mut label = t.t("collab.peer");
    let mut details = vec![member.status.clone()];
    if let Some(device) = &member.device {
        label = device.peer.to_string().chars().take(8).collect();
        if !device.name.trim().is_empty() {
            label = format!("{} · {label}", device.name);
        }
        if let Some(end) = device
            .expires
            .and_then(|ts| i64::try_from(ts).ok())
            .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
        {
            details.push(
                end.with_timezone(&chrono::Local)
                    .format("%d/%m %H:%M")
                    .to_string(),
            );
        } else if member.remember {
            details.push(t.t("collab.always"));
        }
    }
    let mut controls = ui::action_row(cx).justify_end();
    if member.hosting && member.remember {
        let owner = owner.clone();
        controls = controls.child(
            Select::new(
                SharedString::from(format!("collab-role-{id}")),
                roles(t),
                member.role,
            )
            .label(t.t("collab.role"))
            .on_change(move |role, _, cx| {
                owner.update(cx, |w, cx| w.update_device(id, Some(role), cx))
            }),
        );
    } else if member.hosting || member.device.is_some() {
        details.push(t.t(role_label(member.role)));
    }
    if let Some(key) = member.conflict.clone() {
        details.push(key);
        for (label, local) in [("collab.local", true), ("collab.remote", false)] {
            let owner = owner.clone();
            controls = controls.child(button(format!("{label}-{id}"), t.t(label)).on_click(
                move |_, _, cx| owner.update(cx, |w, cx| w.resolve_workspace(id, local, cx)),
            ));
        }
    }
    let stop = if !member.remember {
        "collab.stop"
    } else if member.hosting {
        "collab.revoke"
    } else {
        "collab.forget"
    };
    let owner = owner.clone();
    controls = controls.child(
        button(format!("collab-stop-{id}"), t.t(stop))
            .on_click(move |_, _, cx| owner.update(cx, |w, cx| w.update_device(id, None, cx))),
    );
    // Conflict buttons are too wide to sit next to the name.
    if member.conflict.is_some() {
        return div()
            .child(rows::setting_row(
                label,
                Some(details.join(" · ").into()),
                div(),
                cx,
            ))
            .child(rows::row_frame(cx).justify_end().child(controls))
            .into_any_element();
    }
    rows::setting_row(label, Some(details.join(" · ").into()), controls, cx)
}
