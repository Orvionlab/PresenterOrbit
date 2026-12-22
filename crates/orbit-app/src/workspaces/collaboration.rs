pub(crate) use super::room::{Focus, Room};
use super::Workspaces;
use gpui::{App, AppContext, Context, Task};
use orbit_host::collaboration::{
    self, Access, Device, Invitation, Link, Mode, Notice, Resolution, Role,
};
use orbit_ui::Translator;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc, time::Duration};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct Collaboration {
    pub(crate) members: BTreeMap<Uuid, Member>,
    pub(crate) role: Role,
    pub(crate) hours: Option<u64>,
    pub(crate) path: String,
    pub(crate) loading: bool,
    /// The workspace is a copy of someone else's, so only its owner may invite.
    pub(crate) joined: bool,
    room: Option<Rc<RefCell<Room>>>,
}
pub(crate) struct Member {
    pub(crate) invitation: Option<Invitation>,
    /// What was last copied: the code or the long invitation.
    pub(crate) copied: Option<String>,
    pub(crate) conflict: Option<String>,
    pub(crate) status: String,
    pub(crate) hosting: bool,
    pub(crate) device: Option<Device>,
    pub(crate) remember: bool,
    pub(crate) role: Role,
    pub(crate) online: bool,
    /// No other computer has connected through this invitation yet.
    pub(crate) pairing: bool,
    link: Option<Rc<Link>>,
    task: Option<Task<()>>,
}

impl Collaboration {
    pub(crate) fn can_invite(&self) -> bool {
        !self.loading
            && self
                .members
                .values()
                .all(|m| m.hosting && m.device.is_some())
    }
    fn detach(&mut self, id: Uuid) {
        if let Some(room) = &self.room {
            room.borrow_mut().detach(id);
            if !self.members.values().any(|m| m.online && m.role.text()) {
                self.room = None;
            }
        }
    }
}

pub(crate) fn role_label(role: Role) -> &'static str {
    match role {
        Role::Editor => "collab.editor",
        Role::Presentations => "collab.presentations",
        Role::Playlists => "collab.playlists",
        Role::Viewer => "collab.viewer",
    }
}

pub(crate) fn room(path: &str, cx: &App) -> Option<Rc<RefCell<Room>>> {
    let state = cx.try_global::<super::SharedWorkspaces>()?.0.read(cx);
    state
        .collaboration
        .room
        .as_ref()
        .filter(|room| room.borrow().path == path)
        .cloned()
}

impl Workspaces {
    pub(crate) fn collaboration_status(&self) -> Option<&str> {
        self.collaboration
            .members
            .values()
            .min_by_key(|m| (m.conflict.is_none(), m.online))
            .map(|m| m.status.as_str())
    }

    pub(super) fn restore_devices(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.active() else { return };
        let path = active.path.clone();
        if self.collaboration.path == path {
            return;
        }
        self.collaboration = Collaboration {
            path: path.clone(),
            loading: true,
            ..Default::default()
        };
        let host = self.runtime.host.clone();
        cx.spawn(async move |this, cx| {
            let requested = path.clone();
            let list = cx
                .background_spawn(async move {
                    collaboration::devices(&host, &requested)
                        .and_then(|devices| {
                            Ok((devices, collaboration::joined(&host, &requested)?))
                        })
                        .map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |this, cx| {
                if this.collaboration.path != path {
                    return;
                }
                this.collaboration.loading = false;
                match list {
                    Ok((devices, joined)) => {
                        this.collaboration.joined = joined;
                        for device in devices {
                            this.restore_device(device, cx);
                        }
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn restore_device(&mut self, device: Device, cx: &mut Context<Self>) {
        if device.expired() {
            return;
        }
        let Some(active) = self.active() else { return };
        let mode = Mode::Restore {
            id: device.id,
            name: active.name.clone(),
        };
        self.launch(device.id, mode, Access::default(), Some(device), cx);
    }

    pub(crate) fn connect_workspace(
        &mut self,
        join: Option<(String, bool)>,
        access: Access,
        cx: &mut Context<Self>,
    ) {
        if !self.collaboration.can_invite() || self.switching.is_some() {
            return;
        }
        let Some(active) = self.active() else { return };
        let mode = if let Some((ticket, resume)) = join {
            if !self.collaboration.members.is_empty() {
                return;
            }
            if !collaboration::is_invitation(&ticket) {
                self.error = Some(cx.global::<Translator>().t("collab.invalid"));
                cx.notify();
                return;
            }
            Mode::Join { ticket, resume }
        } else {
            Mode::Share {
                name: active.name.clone(),
                role: self.collaboration.role,
                permanent: self.collaboration.hours == Some(0),
                lifetime: self
                    .collaboration
                    .hours
                    .filter(|h| *h > 0)
                    .map(|h| Duration::from_secs(h * 3600)),
            }
        };
        self.launch(Uuid::new_v4(), mode, access, None, cx);
    }

    fn launch(
        &mut self,
        id: Uuid,
        mode: Mode,
        access: Access,
        device: Option<Device>,
        cx: &mut Context<Self>,
    ) {
        let hosting = device
            .as_ref()
            .map_or(matches!(mode, Mode::Share { .. }), |d| d.hosting);
        let role = device.as_ref().map_or(self.collaboration.role, |d| d.role);
        let path = self.collaboration.path.clone();
        let link = match Link::start(self.runtime.host.clone(), path, mode, access) {
            Ok(link) => Rc::new(link),
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let weak = Rc::downgrade(&link);
        let task = cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(30))
                .await;
            let Some(link) = weak.upgrade() else { return };
            while let Some(notice) = link.poll() {
                if !matches!(
                    this.update(cx, |this, cx| this.workspace_notice(id, notice, cx)),
                    Ok(true)
                ) {
                    return;
                }
            }
        });
        self.error = None;
        self.collaboration.members.insert(
            id,
            Member {
                remember: device.is_some(),
                pairing: device.is_none(),
                status: cx.global::<Translator>().t("collab.connecting"),
                conflict: None,
                copied: None,
                invitation: None,
                link: Some(link),
                task: Some(task),
                device,
                role,
                hosting,
                online: false,
            },
        );
        cx.notify();
    }

    pub(crate) fn update_device(
        &mut self,
        id: Uuid,
        new_role: Option<Role>,
        cx: &mut Context<Self>,
    ) {
        let Some(member) = self.collaboration.members.remove(&id) else {
            return;
        };
        self.collaboration.detach(id);
        cx.notify();
        if !member.remember {
            return;
        }
        let Some(device) = member.device else { return };
        let path = self.collaboration.path.clone();
        let host = self.runtime.host.clone();
        cx.spawn(async move |this, cx| {
            let requested = path.clone();
            let result = cx
                .background_spawn(async move {
                    match new_role {
                        Some(role) => {
                            collaboration::change_role(&host, &requested, device.id, role).map(Some)
                        }
                        None => collaboration::forget(&host, &requested, device.id).map(|_| None),
                    }
                    .map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |this, cx| {
                if this.collaboration.path != path {
                    return;
                }
                match result {
                    Ok(Some(updated)) => this.restore_device(updated, cx),
                    Ok(None) => {}
                    Err(error) => {
                        this.error = Some(error);
                        this.collaboration.path.clear();
                        this.restore_devices(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn workspace_notice(&mut self, id: Uuid, notice: Notice, cx: &mut Context<Self>) -> bool {
        let t = *cx.global::<Translator>();
        let state = &mut self.collaboration;
        let Some(member) = state.members.get_mut(&id) else {
            return false;
        };
        match notice {
            Notice::Invitation(invitation) => {
                member.invitation = Some(invitation);
                member.status = t.t("collab.waiting");
            }
            Notice::Transferring => {
                member.invitation = None;
                member.pairing = false;
                member.status = t.t("collab.syncing");
            }
            Notice::Activated(result) => {
                if let Some(path) = result["workspace"]["workspacePath"].as_str() {
                    state.path = path.to_owned();
                }
                self.activated(result, cx);
                self.refresh(cx);
            }
            Notice::Asset(n, total) => {
                member.status = format!("{} {n}/{total}", t.t("collab.media"))
            }
            Notice::Ready {
                path,
                device,
                remember,
            } => {
                member.status = t.t("collab.online");
                member.role = device.role;
                member.remember = remember;
                member.online = true;
                state.joined |= !member.hosting;
                member.device = Some(device);
                if let Some(link) = member.link.as_ref().filter(|_| member.role.text()) {
                    let room = state.room.get_or_insert_with(|| {
                        Rc::new(RefCell::new(Room::new(member.hosting, path)))
                    });
                    room.borrow_mut().attach(id, Rc::downgrade(link));
                }
            }
            Notice::Changed(path) => {
                member.status = t.t("collab.online");
                let runtime = self.runtime.clone();
                cx.spawn(async move |this, cx| {
                    let host = runtime.host.clone();
                    let requested = path.clone();
                    let loaded = cx
                        .background_spawn(async move {
                            let response = host.invoke(
                                "readWorkspaceSnapshot",
                                vec![serde_json::json!(requested)],
                            )?;
                            let revision = response["revision"]
                                .as_u64()
                                .ok_or("Missing workspace revision")?;
                            let snapshot = super::Snapshot::parse(&response["workspace"])?;
                            Ok::<_, String>((revision, snapshot))
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        if runtime.content.read(cx).workspace_path != path {
                            return;
                        }
                        match loaded {
                            Ok((revision, snapshot)) => {
                                let revisions = runtime.lanes.revisions();
                                if revision < revisions.workspace(&path) {
                                    return;
                                }
                                revisions.remember_workspace(
                                    &path,
                                    &serde_json::json!({"revision":revision}),
                                );
                                runtime.content.update(cx, |content, cx| {
                                    content.apply_document(snapshot);
                                    cx.notify();
                                });
                            }
                            Err(e) => {
                                this.error = Some(e);
                                cx.notify();
                            }
                        }
                    })
                    .ok();
                })
                .detach();
            }

            Notice::Conflict(key) => {
                member.status = t.t("collab.conflict");
                member.conflict = Some(key);
                self.runtime.status.update(cx, |status, cx| {
                    status.message = t.t("collab.conflict");
                    cx.notify();
                });
            }
            Notice::Text(frame) => {
                if member.role.text() && member.online {
                    if let Some(room) = &state.room {
                        let result = room.borrow_mut().receive(id, &frame);
                        if let Err(e) = result {
                            self.error = Some(e);
                            state.members.remove(&id);
                            state.detach(id);
                            cx.notify();
                            return false;
                        }
                    }
                }
                return true;
            }
            Notice::Failed(error) => {
                let saved = member
                    .device
                    .clone()
                    .filter(|device| member.remember && !device.expired());
                if let Some(device) = saved {
                    member.link = None;
                    member.online = false;
                    member.conflict = None;
                    member.status = t.t("collab.retry");
                    member.task = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(4)).await;
                        this.update(cx, |this, cx| {
                            if this.collaboration.members.remove(&id).is_some() {
                                this.restore_device(device, cx);
                                cx.notify();
                            }
                        })
                        .ok();
                    }));
                } else {
                    self.error = Some(match (member.pairing, member.hosting) {
                        (true, true) if member.invitation.is_some() => t.t("collab.inviteExpired"),
                        (true, true) => t.t("collab.inviteFailed"),
                        (true, false) => t.t("collab.joinFailed"),
                        (false, _) => format!("{} {error}", t.t("collab.failed")),
                    });
                    eprintln!("[collaboration] {error}");
                    state.members.remove(&id);
                }
                state.detach(id);
                cx.notify();
                return false;
            }
        }
        cx.notify();
        true
    }

    pub(crate) fn resolve_workspace(&mut self, id: Uuid, local: bool, cx: &mut Context<Self>) {
        let Some(member) = self.collaboration.members.get_mut(&id) else {
            return;
        };
        if member.link.as_ref().is_some_and(|link| {
            link.resolve(if local {
                Resolution::Local
            } else {
                Resolution::Remote
            })
        }) {
            member.conflict = None;
            member.status = cx.global::<Translator>().t("collab.online");
            cx.notify();
        }
    }
}
