use gpui::{div, AnyElement, ClipboardItem, Context, IntoElement, ParentElement, Styled, Window};
use gpui::{prelude::*, AppContext};
use orbit_host::mcp_setup::{self, Action, Client, Failure, Registration, Status};
use orbit_ui::controls::{
    ActionButton, ButtonVariant, Disclosure, SegmentedControl, SegmentedOption, ToggleSwitch,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::json;

use super::{persist, rows, ui, SettingsView};

const PERMISSIONS: [(&str, &str, &str); 7] = [
    (
        "mcp-read-status",
        "settings.remote.mcp.readStatus",
        "readStatus",
    ),
    (
        "mcp-read-catalog",
        "settings.remote.mcp.readCatalog",
        "readCatalog",
    ),
    (
        "mcp-create-presentations",
        "settings.remote.mcp.createPresentations",
        "createPresentations",
    ),
    (
        "mcp-manage-playlists",
        "settings.remote.mcp.managePlaylists",
        "managePlaylists",
    ),
    (
        "mcp-edit-content",
        "settings.remote.mcp.editContent",
        "editContent",
    ),
    (
        "mcp-control-live",
        "settings.remote.mcp.controlLive",
        "controlLive",
    ),
    (
        "mcp-configure-outputs",
        "settings.remote.mcp.configureOutputs",
        "configureOutputs",
    ),
];

#[derive(Clone, Copy)]
struct PermissionScope {
    client: Option<Client>,
    field: Option<&'static str>,
}

impl PermissionScope {
    fn state(self, permissions: &serde_json::Value) -> Option<bool> {
        let mut values = self
            .targets()
            .map(|(client, key)| permissions[client.id()][key] == true);
        let first = values.next()?;
        values.all(|value| value == first).then_some(first)
    }

    fn targets(self) -> impl Iterator<Item = (Client, &'static str)> {
        CLIENTS
            .into_iter()
            .filter(move |(client, _)| self.client.is_none_or(|selected| selected == *client))
            .flat_map(move |(client, _)| {
                PERMISSIONS
                    .into_iter()
                    .filter(move |(_, _, field)| {
                        self.field.is_none_or(|selected| selected == *field)
                    })
                    .map(move |(_, _, field)| (client, field))
            })
    }
}

#[derive(Clone, Copy)]
enum Change {
    Enabled(bool),
    Permission(PermissionScope, bool),
}

impl Change {
    fn apply(self, remote: &mut serde_json::Value) -> Result<(), String> {
        match self {
            Self::Enabled(enabled) => {
                if !remote["mcpEnabled"].is_boolean() {
                    return Err("Invalid MCP setting.".into());
                }
                remote["mcpEnabled"] = json!(enabled);
            }
            Self::Permission(scope, enabled) => {
                for (client, field) in scope.targets() {
                    let permission = &mut remote["mcpPermissions"][client.id()][field];
                    if !permission.is_boolean() {
                        return Err("Invalid MCP permission.".into());
                    }
                    *permission = json!(enabled);
                }
            }
        }
        Ok(())
    }
}

impl SettingsView {
    fn change_mcp(&mut self, change: Change, cx: &mut Context<Self>) {
        self.mcp.next_change += 1;
        let id = self.mcp.next_change;
        self.mcp.pending.push((id, change));
        if matches!(change, Change::Enabled(_)) {
            self.mcp.status = None;
            self.mcp.revealed = None;
            self.mcp.confirming = false;
        }
        cx.notify();

        // Apply each click to the latest saved settings, even if a previous click failed.
        let task = persist::run(&self.runtime, cx, true, move |host, revision| {
            let mut settings = host.invoke("getSettings", vec![])?;
            let remote = &mut settings["remoteSettings"];
            if matches!(change, Change::Permission(..)) && remote["mcpEnabled"] != true {
                return Err("Local MCP is disabled.".into());
            }
            change.apply(remote)?;
            host.invoke(
                "saveSettings",
                vec![json!({"remoteSettings":remote}), json!(revision)],
            )
        });
        let task = cx.spawn(async move |view, cx| {
            let result = task.await;
            view.update(cx, |view, cx| {
                let switching = view.mcp.switching();
                // A successful save includes every earlier write in the settings queue.
                view.mcp
                    .pending
                    .retain(|(other, _)| *other > id || (*other < id && result.is_err()));
                if switching && !view.mcp.switching() && view.panel == "mcp" {
                    // Cancel the sleeping poll and read the actual listener state immediately.
                    view.mcp.polling = None;
                    view.poll_mcp(cx);
                }
                cx.notify();
            })
            .ok();
            result
        });
        self.report(task, cx);
    }

    pub(super) fn mcp_panel(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.poll_mcp(cx);
        let t = *cx.global::<Translator>();
        let settings = &self.runtime.output.read(cx).settings;
        let mut remote = settings["remoteSettings"].clone();
        for (_, change) in &self.mcp.pending {
            if let Err(error) = change.apply(&mut remote) {
                return ui::muted(error, cx)
                    .text_color(cx.theme().colors.warning)
                    .into_any_element();
            }
        }
        let weak = cx.weak_entity();
        rows::column(cx)
            .child(ui::title(t.t("settings.remote.mcp.title"), cx))
            .when(
                matches!(self.mcp.status, Some(Status::Unavailable))
                    && !settings["localMcpError"].is_string(),
                |panel| {
                    panel.child(
                        ui::muted(t.t("settings.remote.mcp.unavailable"), cx)
                            .text_color(cx.theme().colors.warning),
                    )
                },
            )
            .when_some(self.mcp.activity_error(), |panel, error| {
                panel.child(
                    ui::muted(
                        t.format("settings.remote.mcp.activityError", &[("error", error)]),
                        cx,
                    )
                    .text_color(cx.theme().colors.warning),
                )
            })
            .children(settings["localMcpError"].as_str().map(|error| {
                div()
                    .text_color(cx.theme().colors.warning)
                    .child(t.format("settings.remote.mcp.startError", &[("error", error)]))
            }))
            .child(rows::group(
                [rows::toggle_row(
                    "mcp-enabled",
                    t.t("settings.remote.mcp.enabled"),
                    None,
                    remote["mcpEnabled"] == true,
                    move |enabled, _, cx| {
                        weak.update(cx, |view, cx| view.change_mcp(Change::Enabled(enabled), cx))
                            .ok();
                    },
                    cx,
                )],
                cx,
            ))
            .child(self.mcp_setup(&t, cx))
            .child(ui::subheading(t.t("settings.remote.mcp.permissions"), cx))
            .child(self.mcp_permissions(&remote, &t, cx))
            .into_any_element()
    }

    fn mcp_permissions(
        &self,
        remote: &serde_json::Value,
        t: &Translator,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let disabled = remote["mcpEnabled"] != true;
        let selected = self.mcp.permission_client;
        let mut options = vec![SegmentedOption::text(
            None,
            t.t("settings.remote.mcp.allClients"),
        )];
        options.extend(CLIENTS.map(|(client, name)| SegmentedOption::text(Some(client), name)));
        let weak = cx.weak_entity();
        let picker = SegmentedControl::new(
            "mcp-permissions-client",
            t.t("settings.remote.mcp.permissions"),
            options,
            selected,
        )
        .on_change(move |client, _, cx| {
            weak.update(cx, |view, cx| {
                view.mcp.permission_client = client;
                cx.notify();
            })
            .ok();
        });
        let rows = std::iter::once((
            "mcp-all-permissions",
            "settings.remote.mcp.allPermissions",
            None,
        ))
        .chain(PERMISSIONS.map(|(id, label, field)| (id, label, Some(field))))
        .map(|(id, label, field)| {
            let scope = PermissionScope {
                client: selected,
                field,
            };
            let state = scope.state(&remote["mcpPermissions"]);
            let weak = cx.weak_entity();
            let label = t.t(label);
            let control = ToggleSwitch::new(id, label.clone(), state == Some(true))
                .bare()
                .disabled(disabled)
                .when(state.is_none(), |switch| {
                    switch.mixed(t.t("settings.remote.mcp.mixed"))
                })
                .on_change(move |value, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.change_mcp(Change::Permission(scope, value), cx)
                    })
                    .ok();
                });
            rows::setting_row(label, None, control, cx)
        });
        ui::stack(cx).child(picker).child(rows::group(rows, cx))
    }
}

const CLIENTS: [(Client, &str); 3] = [
    (Client::Claude, "Claude Code"),
    (Client::Codex, "Codex"),
    (Client::Antigravity, "Antigravity"),
];

#[derive(Default)]
pub(super) struct Panel {
    polling: Option<gpui::Task<()>>,
    next_change: u64,
    pending: Vec<(u64, Change)>,
    advanced: bool,
    permission_client: Option<Client>,
    selected: usize,
    revealed: Option<String>,
    confirming: bool,
    status: Option<Status>,
    registrations: Option<[Registration; CLIENTS.len()]>,
    revision: u64,
    busy: bool,
    feedback: Option<(Client, &'static str, bool)>,
}

impl Panel {
    fn switching(&self) -> bool {
        self.pending
            .iter()
            .any(|(_, change)| matches!(change, Change::Enabled(_)))
    }

    fn activity_error(&self) -> Option<&str> {
        match &self.status {
            Some(Status::Ready(Err(error))) => Some(error),
            _ => None,
        }
    }

    fn client_status(
        &self,
        t: &Translator,
        client: Client,
        registration: Option<Registration>,
        label: &str,
    ) -> String {
        let status = t.t(label);
        let Some(Status::Ready(Ok(activity))) = &self.status else {
            return status;
        };
        let message = match activity.get(&client) {
            Some(date) => {
                let time = date
                    .with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string();
                t.format("settings.remote.mcp.activity", &[("time", &time)])
            }
            None if registration == Some(Registration::Added) => {
                t.t("settings.remote.mcp.noActivity")
            }
            None => return status,
        };
        t.format(
            "settings.remote.mcp.feedback",
            &[("status", &status), ("message", &message)],
        )
    }
}

#[derive(Clone, Copy)]
enum Operation {
    Manage(Action),
    CopyCommand,
    Reveal,
    CopyKey,
}

impl SettingsView {
    fn poll_mcp(&mut self, cx: &mut Context<Self>) {
        if self.mcp.polling.is_some() {
            return;
        }
        let host = self.runtime.host.clone();
        let mut cache = mcp_setup::RegistrationCache::default();
        self.mcp.polling = Some(cx.spawn(async move |view, cx| loop {
            let app = host.clone();
            let Ok(revision) = view.read_with(cx, |view, _| view.mcp.revision) else {
                break;
            };
            let (status, registrations, updated) = cx
                .background_spawn(async move {
                    let registrations = cache.refresh(&app, CLIENTS.map(|(client, _)| client));
                    (mcp_setup::status(&app), registrations, cache)
                })
                .await;
            cache = updated;
            let keep = view.update(cx, |view, cx| {
                if view.panel != "mcp" {
                    view.mcp.advanced = false;
                    view.mcp.revealed = None;
                    view.mcp.confirming = false;
                    view.mcp.polling = None;
                    view.mcp.status = None;
                    view.mcp.registrations = None;
                    return false;
                }
                if !view.mcp.busy
                    && view.mcp.revision == revision
                    && view.mcp.registrations != Some(registrations)
                {
                    view.mcp.feedback = None;
                    view.mcp.revealed = None;
                    view.mcp.confirming = false;
                    view.mcp.registrations = Some(registrations);
                    cx.notify();
                }
                if !view.mcp.switching() && view.mcp.status.as_ref() != Some(&status) {
                    if !matches!(status, Status::Ready(_)) {
                        view.mcp.revealed = None;
                        view.mcp.confirming = false;
                    }
                    view.mcp.status = Some(status);
                    cx.notify();
                }
                true
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
        }));
    }

    fn configure_mcp(&mut self, client: Client, operation: Operation, cx: &mut Context<Self>) {
        if self.mcp.busy {
            return;
        }
        let host = self.runtime.host.clone();
        let prompt = cx
            .global::<Translator>()
            .t("settings.remote.mcp.passwordPrompt");
        self.mcp.busy = true;
        self.mcp.confirming = false;
        self.mcp.revealed = None;
        self.mcp.feedback = Some((client, "settings.remote.mcp.working", false));
        cx.notify();
        cx.spawn(async move |view, cx| {
            let (result, registrations) = cx
                .background_spawn(async move {
                    let result = match operation {
                        Operation::CopyCommand => client.copy_command(&host, &prompt).map(Some),
                        Operation::Reveal | Operation::CopyKey => {
                            client.access_key(&host).map(Some)
                        }
                        Operation::Manage(action) => client.run(&host, action).map(|_| None),
                    };
                    (
                        result,
                        CLIENTS.map(|(client, _)| client.registration(&host)),
                    )
                })
                .await;
            view.update(cx, |view, cx| {
                view.mcp.revision += 1;
                view.mcp.busy = false;
                view.mcp.registrations = Some(registrations);
                let failed = result.is_err();
                let key = match result {
                    Ok(Some(key)) if matches!(operation, Operation::Reveal) => {
                        if view.panel == "mcp"
                            && view.mcp.advanced
                            && matches!(view.mcp.status, Some(Status::Ready(_)))
                            && CLIENTS[view.mcp.selected].0 == client
                        {
                            view.mcp.revealed = Some(key);
                        }
                        view.mcp.feedback = None;
                        cx.notify();
                        return;
                    }
                    Ok(Some(value)) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(value));
                        if matches!(operation, Operation::CopyKey) {
                            "settings.remote.mcp.keyCopied"
                        } else {
                            "settings.remote.mcp.copied"
                        }
                    }
                    Ok(None) if matches!(operation, Operation::Manage(Action::RotateOnly)) => {
                        "settings.remote.mcp.rotated"
                    }
                    Ok(None) => "settings.remote.mcp.restart",
                    Err(Failure::Keys) => "settings.remote.mcp.keysError",
                    Err(Failure::Changed) => "settings.remote.mcp.changed",
                    Err(Failure::Revoked) => "settings.remote.mcp.revoked",
                    Err(Failure::Missing) => "settings.remote.mcp.missing",
                    Err(Failure::Command) => "settings.remote.mcp.failed",
                    Err(Failure::Path) => "settings.remote.mcp.pathError",
                };
                view.mcp.feedback = Some((client, key, failed));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn mcp_button(
        &self,
        client: Client,
        operation: Operation,
        key: &'static str,
        cx: &Context<Self>,
    ) -> ActionButton {
        let weak = cx.weak_entity();
        let destructive = matches!(
            operation,
            Operation::Manage(Action::Remove | Action::Rotate | Action::RotateOnly)
        );
        ActionButton::new(
            gpui::SharedString::from(format!("mcp-{}-{key}", client.program())),
            cx.global::<Translator>().t(key),
        )
        .compact()
        .variant(if destructive {
            ButtonVariant::Danger
        } else {
            ButtonVariant::Secondary
        })
        .disabled(
            self.mcp.busy
                || (!matches!(
                    operation,
                    Operation::Manage(Action::Remove) | Operation::CopyCommand
                ) && !matches!(self.mcp.status, Some(Status::Ready(_)))),
        )
        .on_click(move |_, _, cx| {
            weak.update(cx, |view, cx| view.configure_mcp(client, operation, cx))
                .ok();
        })
    }

    fn mcp_setup(&self, t: &Translator, cx: &Context<Self>) -> gpui::Div {
        let rows = CLIENTS
            .into_iter()
            .enumerate()
            .map(|(index, (client, name))| {
                let registration = self.mcp.registrations.map(|values| values[index]);
                let button =
                    |action, key| self.mcp_button(client, Operation::Manage(action), key, cx);
                let actions = ui::action_row(cx);
                let (label, actions) = match registration {
                    None => ("settings.remote.mcp.checking", actions),
                    Some(Registration::Unknown) => {
                        ("settings.remote.mcp.registrationUnknown", actions)
                    }
                    Some(Registration::DefaultProfile) => (
                        "settings.remote.mcp.defaultProfile",
                        actions.child(button(
                            Action::LinkProfile,
                            "settings.remote.mcp.linkProfile",
                        )),
                    ),
                    Some(Registration::OtherProfile) => {
                        ("settings.remote.mcp.otherProfile", actions)
                    }
                    Some(Registration::Added) => (
                        "settings.remote.mcp.registered",
                        actions.child(button(Action::Remove, "settings.remote.mcp.remove")),
                    ),
                    Some(Registration::Stale) => (
                        "settings.remote.mcp.stale",
                        actions
                            .child(button(Action::Reconnect, "settings.remote.mcp.reconnect"))
                            .child(button(Action::Remove, "settings.remote.mcp.remove")),
                    ),
                    Some(Registration::Absent) => (
                        "settings.remote.mcp.notRegistered",
                        actions.child(button(Action::Add, "settings.remote.mcp.add")),
                    ),
                };
                let feedback = self.mcp.feedback.filter(|(target, _, _)| *target == client);
                let status = self.mcp.client_status(t, client, registration, label);
                let description = match feedback {
                    Some((_, key, false)) => t.format(
                        "settings.remote.mcp.feedback",
                        &[
                            ("status", &status),
                            ("message", &t.format(key, &[("client", name)])),
                        ],
                    ),
                    _ => status,
                };
                let row = rows::setting_row(name, Some(description.into()), actions, cx);
                if let Some((_, key, true)) = feedback {
                    div()
                        .child(row)
                        .child(
                            ui::muted(t.t(key), cx)
                                .px(cx.theme().metrics.space_md)
                                .pb(cx.theme().metrics.space_sm)
                                .text_color(cx.theme().colors.warning),
                        )
                        .into_any_element()
                } else {
                    row
                }
            });
        let weak = cx.weak_entity();
        ui::stack(cx)
            .child(ui::subheading(t.t("settings.remote.mcp.setup"), cx))
            .child(ui::muted(t.t("settings.remote.mcp.setupIntro"), cx))
            .child(rows::group(rows, cx))
            .child(
                Disclosure::new(
                    "mcp-advanced",
                    t.t("settings.remote.mcp.advanced"),
                    self.mcp.advanced,
                )
                .on_toggle(move |open, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.mcp.advanced = open;
                        view.mcp.revealed = None;
                        view.mcp.confirming = false;
                        cx.notify();
                    })
                    .ok();
                })
                .when(self.mcp.advanced, |section| {
                    section.child(self.mcp_advanced(t, cx))
                }),
            )
    }

    fn mcp_client_picker(
        &self,
        id: &'static str,
        label: &'static str,
        t: &Translator,
        cx: &Context<Self>,
    ) -> SegmentedControl<&'static str> {
        let weak = cx.weak_entity();
        SegmentedControl::new(
            id,
            t.t(label),
            CLIENTS
                .map(|(item, label)| SegmentedOption::text(item.program(), label))
                .to_vec(),
            CLIENTS[self.mcp.selected].0.program(),
        )
        .on_change(move |value, _, cx| {
            if let Some(index) = CLIENTS.iter().position(|(item, _)| item.program() == value) {
                weak.update(cx, |view, cx| {
                    view.mcp.selected = index;
                    view.mcp.revealed = None;
                    view.mcp.confirming = false;
                    cx.notify();
                })
                .ok();
            }
        })
    }

    fn mcp_advanced(&self, t: &Translator, cx: &Context<Self>) -> gpui::Div {
        let (client, name) = CLIENTS[self.mcp.selected];
        let button = |operation, key| self.mcp_button(client, operation, key, cx);
        let local = |key: &'static str, confirm| {
            let weak = cx.weak_entity();
            ActionButton::new(key, t.t(key))
                .compact()
                .variant(ButtonVariant::Secondary)
                .disabled(self.mcp.busy)
                .on_click(move |_, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.mcp.revealed = None;
                        view.mcp.confirming = confirm;
                        cx.notify();
                    })
                    .ok();
                })
        };
        let ready = matches!(self.mcp.status, Some(Status::Ready(_)));
        let added = self
            .mcp
            .registrations
            .is_some_and(|r| r[self.mcp.selected] == Registration::Added);
        ui::stack(cx)
            .child(self.mcp_client_picker("mcp-key-client", "settings.remote.mcp.key", t, cx))
            .when(self.mcp.confirming && ready, |panel| {
                panel
                    .child(
                        ui::muted(
                            t.format("settings.remote.mcp.rotateWarning", &[("client", name)]),
                            cx,
                        )
                        .text_color(cx.theme().colors.warning),
                    )
                    .child(
                        ui::action_row(cx)
                            .child(local("settings.remote.mcp.cancel", false))
                            .child(button(
                                Operation::Manage(Action::RotateOnly),
                                "settings.remote.mcp.rotateOnly",
                            ))
                            .when(added, |row| {
                                row.child(button(
                                    Operation::Manage(Action::Rotate),
                                    "settings.remote.mcp.rotateUpdate",
                                ))
                            }),
                    )
            })
            .when(!self.mcp.confirming || !ready, |panel| {
                panel
                    .child(rows::setting_row(
                        t.t("settings.remote.mcp.key"),
                        self.mcp.revealed.clone().map(Into::into),
                        ui::action_row(cx)
                            .child(if self.mcp.revealed.is_some() {
                                local("settings.remote.mcp.hide", false)
                            } else {
                                button(Operation::Reveal, "settings.remote.mcp.show")
                            })
                            .child(button(Operation::CopyKey, "settings.remote.mcp.copyKey"))
                            .child(
                                local("settings.remote.mcp.rotate", true)
                                    .disabled(!ready || self.mcp.busy),
                            ),
                        cx,
                    ))
                    .child(ui::muted(t.t("settings.remote.mcp.setupVerify"), cx))
                    .child(ui::action_row(cx).child(button(
                        Operation::CopyCommand,
                        "settings.remote.mcp.copyCommand",
                    )))
            })
    }
}
