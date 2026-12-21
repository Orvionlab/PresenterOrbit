pub(crate) use super::room::{Focus, Room};
use super::Workspaces;
use gpui::{App, AppContext, Context, Task};
use orbit_host::collaboration::{
    self, Access, Device, Link, Mode, Notice, Resolution, Role, PREFIX,
};
use orbit_ui::Translator;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc, time::Duration};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Collaboration {
    pub(super) members: BTreeMap<Uuid, Member>,
    pub(super) role: Role,
    pub(super) hours: Option<u64>,
    pub(super) path: String,
    pub(super) loading: bool,
    room: Option<Rc<RefCell<Room>>>,
}
pub(super) struct Member {
    pub(super) ticket: Option<String>,
    pub(super) copied: bool,
    pub(super) conflict: Option<String>,
    pub(super) status: String,
    pub(super) hosting: bool,
    pub(super) device: Option<Device>,
    pub(super) remember: bool,
    pub(super) role: Role,
    pub(super) online: bool,
    link: Option<Rc<Link>>,
    task: Option<Task<()>>,
}

impl Collaboration {
    pub(super) fn can_invite(&self) -> bool {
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

pub(super) fn role_label(role: Role) -> &'static str {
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
                    collaboration::devices(&host, &requested).map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |this, cx| {
                if this.collaboration.path != path {
                    return;
                }
                this.collaboration.loading = false;
                match list {
                    Ok(devices) => {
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

    pub(super) fn connect_workspace(
        &mut self,
        join: Option<bool>,
        access: Access,
        cx: &mut Context<Self>,
    ) {
        if !self.collaboration.can_invite() || self.switching.is_some() {
            return;
        }
        let Some(active) = self.active() else { return };
        let mode = if let Some(resume) = join {
            if !self.collaboration.members.is_empty() {
                return;
            }
            let Some(ticket) = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .filter(|s| s.trim().starts_with(PREFIX) && s.len() < 8250)
            else {
                self.error = Some(cx.global::<Translator>().t("collab.invalid"));
                cx.notify();
                return;
            };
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
                status: cx.global::<Translator>().t("collab.connecting"),
                conflict: None,
                copied: false,
                ticket: None,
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

    pub(super) fn update_device(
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
            Notice::Invitation(ticket) => {
                member.ticket = Some(ticket);
                member.status = t.t("collab.waiting");
            }
            Notice::Transferring => {
                member.ticket = None;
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
                    state.members.remove(&id);
                    self.error = Some(format!("{} {error}", t.t("collab.failed")));
                }
                state.detach(id);
                cx.notify();
                return false;
            }
        }
        cx.notify();
        true
    }

    pub(super) fn resolve_workspace(&mut self, id: Uuid, local: bool, cx: &mut Context<Self>) {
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
