use super::{
    merge::reconcile,
    trust::{self, Trust},
    Device, Event, Result, Role, Session, LIMIT,
};
use crate::{
    lock_workspace_io, workspace, workspace_registry,
    workspace_sync::{
        self,
        shared::{self, Cache, Portable},
    },
    AppState, Host,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, SyncSender},
    sync::Arc,
    time::Duration,
};
use tokio::sync::oneshot;
use uuid::Uuid;

pub enum Mode {
    Restore {
        id: Uuid,
        name: String,
    },
    Share {
        name: String,
        role: Role,
        permanent: bool,
        lifetime: Option<Duration>,
    },
    Join {
        ticket: String,
        resume: bool,
    },
}

pub enum Notice {
    Invitation(super::Invitation),
    Transferring,
    Activated(Value),
    Asset(usize, usize),
    Ready {
        path: String,
        device: Device,
        remember: bool,
    },
    Changed(String),
    Conflict(String),
    Text(Vec<u8>),
    Failed(String),
}

pub enum Resolution {
    Local,
    Remote,
}

pub struct Link {
    notices: mpsc::Receiver<Notice>,
    frames: tokio::sync::mpsc::Sender<Vec<u8>>,
    decisions: SyncSender<Resolution>,
    _cancel: oneshot::Sender<()>,
}

impl Link {
    pub fn start(
        app: Host,
        path: String,
        mode: Mode,
        access: super::Access,
    ) -> std::io::Result<Self> {
        let (tx, notices) = mpsc::sync_channel(128);
        let (decisions, choices) = mpsc::sync_channel(1);
        let (cancel, stop) = oneshot::channel();
        let (frames, inbox) = tokio::sync::mpsc::channel(16);
        let outgoing = frames.clone();
        std::thread::Builder::new()
            .name("orbit-workspace-sync".into())
            .spawn(move || {
                let result = (|| -> Result<()> {
                    let path = PathBuf::from(path).canonicalize()?;
                    lock_workspace_io(app.state::<AppState>())?.require_active(&path)?;
                    let (known, mode, access) = match mode {
                        Mode::Restore { id, name } => {
                            let record = trust::load(&app, &path, id)?;
                            let mode = if record.device.hosting {
                                Mode::Share {
                                    name,
                                    role: record.device.role,
                                    permanent: true,
                                    lifetime: None,
                                }
                            } else {
                                Mode::Join {
                                    ticket: String::new(),
                                    resume: true,
                                }
                            };
                            let access = super::Access {
                                relay: record.relay.clone(),
                                password: String::new(),
                            };
                            (Some(record), mode, access)
                        }
                        Mode::Share { .. } if checkpoint(&app, &path)?.try_exists()? => {
                            return Err("Only the owner of this workspace can invite others".into())
                        }
                        _ if !(super::MIN_PASSWORD..=256)
                            .contains(&access.password.chars().count()) =>
                        {
                            return Err("Invalid workspace invitation password".into())
                        }
                        mode => (None, mode, access),
                    };
                    let ticket = match &mode {
                        Mode::Join { ticket, .. } => Some(ticket.clone()),
                        _ => None,
                    };
                    let lifetime = match &mode {
                        Mode::Share { lifetime, .. } => *lifetime,
                        _ => None,
                    };
                    let previous = known.as_ref().map(|record| record.device.clone());
                    let settings = crate::read_settings(&app)?;
                    let name = crate::settings::collaboration_name(
                        settings["generalSettings"].get("collaborationName"),
                    );
                    let session = Session::start(
                        super::Options {
                            ticket,
                            known,
                            access,
                            lifetime,
                            name,
                        },
                        tx.clone(),
                        stop,
                        outgoing,
                        inbox,
                    )?;
                    let mut peer = Peer {
                        app,
                        session,
                        tx: tx.clone(),
                        choices,
                        path,
                        cache: Cache::default(),
                        local: None,
                        revision: None,
                    };
                    peer.sync(mode, previous)
                })();
                if let Err(error) = result {
                    let _ = tx.send(Notice::Failed(error.to_string()));
                }
            })?;
        Ok(Self {
            notices,
            frames,
            decisions,
            _cancel: cancel,
        })
    }

    pub fn poll(&self) -> Option<Notice> {
        self.notices.try_recv().ok()
    }
    pub fn resolve(&self, choice: Resolution) -> bool {
        self.decisions.try_send(choice).is_ok()
    }
    pub fn editor(&self, mut payload: Vec<u8>) -> bool {
        if payload.len() >= LIMIT {
            return false;
        }
        payload.insert(0, 1);
        self.frames.try_send(payload).is_ok()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    id: Uuid,
    name: String,
    role: Role,
    remember: bool,
    expires: Option<u64>,
}

struct Peer {
    app: Host,
    session: Session,
    tx: SyncSender<Notice>,
    choices: mpsc::Receiver<Resolution>,
    path: PathBuf,
    cache: Cache,
    local: Option<Portable>,
    revision: Option<u64>,
}

impl Session {
    fn send(&self, chunk: &[u8]) -> Result<()> {
        if chunk.len() >= LIMIT {
            return Err("Workspace frame too large".into());
        }
        let mut frame = Vec::with_capacity(chunk.len() + 1);
        frame.push(0);
        frame.extend_from_slice(chunk);
        self.outgoing.blocking_send(frame)?;
        Ok(())
    }
    fn receive(&mut self) -> Result<Vec<u8>> {
        match self.events.blocking_recv() {
            Some(Event::Update(bytes)) => Ok(bytes),
            _ => Err("Workspace disconnected".into()),
        }
    }
    fn send_document(&self, value: &Value) -> Result<()> {
        let data = serde_json::to_vec(value)?;
        if data.len() as u64 > workspace_sync::MAX_SNAPSHOT_BYTES {
            return Err("Workspace too large".into());
        }
        self.send(&(data.len() as u64).to_be_bytes())?;
        for chunk in data.chunks(LIMIT - 1) {
            self.send(chunk)?;
        }
        Ok(())
    }
    fn receive_document(&mut self) -> Result<Value> {
        let header: [u8; 8] = self
            .receive()?
            .try_into()
            .map_err(|_| "Invalid workspace length")?;
        let size = u64::from_be_bytes(header);
        if size == 0 || size > workspace_sync::MAX_SNAPSHOT_BYTES {
            return Err("Invalid workspace size".into());
        }
        let mut data = Vec::new();
        while data.len() < size as usize {
            let frame = self.receive()?;
            if frame.is_empty() || frame.len() > size as usize - data.len() {
                return Err("Invalid workspace frame".into());
            }
            data.extend(frame);
        }
        Ok(serde_json::from_slice(&data)?)
    }
}

impl Peer {
    fn refresh(&mut self) -> Result<()> {
        let state = self.app.state::<AppState>();
        let (revision, doc, ids) = {
            let mut io = lock_workspace_io(state)?;
            io.require_active(&self.path)?;
            let revision = io.revision(&self.path);
            if Some(revision) == self.revision {
                return Ok(());
            }
            (
                revision,
                workspace::read_workspace(&self.path)?,
                workspace::record_ids(&self.path)?,
            )
        };
        self.local = Some(shared::capture(&self.path, &doc, &ids, &mut self.cache)?);
        self.revision = Some(revision);
        Ok(())
    }

    fn send(&mut self, base: Option<&Arc<Value>>, role: Role) -> Result<Arc<Value>> {
        self.refresh()?;
        let local = self.local.as_ref().ok_or("Missing workspace snapshot")?;
        if let Some(base) = base.filter(|v| v.as_ref() == &local.content) {
            self.session.send(&[0])?;
            return Ok(Arc::clone(base));
        }
        let projected;
        let content = if role == Role::Editor {
            &local.content
        } else {
            let original = base.ok_or("Missing permissions baseline")?;
            projected = role.project(original, &local.content)?;
            if **original == projected {
                self.session.send(&[0])?;
                return Ok(original.clone());
            }
            &projected
        };
        self.session.send(&[1])?;
        if let Some(base) = base {
            let delta = content
                .as_object()
                .ok_or("Invalid workspace")?
                .iter()
                .filter(|(key, value)| base.get(*key) != Some(*value))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            self.session.send_document(&Value::Object(delta))?;
        } else {
            self.session.send_document(content)?;
        }
        let requested: Vec<String> = serde_json::from_value(self.session.receive_document()?)?;
        let mut seen = std::collections::HashSet::new();
        for key in requested {
            if !seen.insert(key.clone()) {
                return Err("Duplicate asset request".into());
            }
            let path = local.assets.get(&key).ok_or("Unshared asset")?;
            workspace_sync::reject_symlink_components(path)?;
            let mut file = File::open(path)?;
            let mut buf = vec![0; LIMIT - 1];
            loop {
                let read = file.read(&mut buf)?;
                self.session.send(&buf[..read])?;
                if read == 0 {
                    break;
                }
            }
        }
        Ok(Arc::new(content.clone()))
    }

    fn receive(
        &mut self,
        base: Option<&Arc<Value>>,
        new: Option<&Hello>,
        role: Role,
    ) -> Result<Arc<Value>> {
        let mut content = match self.session.receive()?.as_slice() {
            [0] => {
                return base
                    .cloned()
                    .ok_or_else(|| "Missing initial snapshot".into())
            }
            [1] if role != Role::Viewer => self.session.receive_document()?,
            _ => return Err("Unexpected workspace update".into()),
        };
        if !content.is_object() {
            return Err("Invalid workspace update".into());
        }
        if let Some(base) = base {
            for (key, value) in base.as_object().ok_or("Invalid baseline")? {
                if content.get(key).is_none() {
                    content[key] = value.clone();
                }
            }
        }
        shared::validate(&content)?;
        if let Some(base) = base {
            if role != Role::Editor && role.project(base, &content)? != content {
                return Err("Workspace role does not allow this edit".into());
            }
        }
        let folder = tempfile::tempdir()?;
        let mut assets = HashMap::new();
        let mut requests = Vec::new();
        for marker in shared::markers(&content) {
            if let Some(path) = self
                .local
                .as_ref()
                .and_then(|snapshot| snapshot.assets.get(&marker))
            {
                assets.insert(marker, path.clone());
            } else {
                asset_size(&marker)?;
                requests.push(marker);
            }
        }
        self.session.send_document(&json!(requests))?;
        for (index, marker) in requests.iter().enumerate() {
            self.tx.send(Notice::Asset(index + 1, requests.len()))?;
            let mut left = asset_size(marker)?;
            let path = folder
                .path()
                .join(workspace_sync::marker_file_name(marker)?);
            let mut file = File::create_new(&path)?;
            loop {
                let chunk = self.session.receive()?;
                if chunk.is_empty() {
                    break;
                }
                left = left
                    .checked_sub(chunk.len() as u64)
                    .ok_or("Asset exceeds declared size")?;
                file.write_all(&chunk)?;
            }
            drop(file);
            if left != 0 {
                return Err("Incomplete workspace media".into());
            }
            workspace_sync::verify_asset(&path, marker)?;
            assets.insert(marker.clone(), path);
        }
        if let Some(hello) = new {
            self.create(hello, &content, &assets)?;
        } else {
            self.apply(base.ok_or("Missing workspace baseline")?, &content, &assets)?;
        }
        Ok(Arc::new(content))
    }

    fn create(
        &mut self,
        hello: &Hello,
        content: &Value,
        assets: &HashMap<String, PathBuf>,
    ) -> Result<()> {
        let state = self.app.state::<AppState>();
        let name = workspace_registry::validate_name(&hello.name)?;
        let id = Uuid::new_v4();
        let folder = crate::reserve_managed_workspace(&self.app, id)?;
        let path = workspace::workspace_path(&folder);
        let mut registered = false;
        let result = (|| -> Result<Value> {
            workspace::ensure_workspace_with_id(&path, id)?;
            shared::install(
                &path,
                workspace::read_workspace(&path)?,
                content.clone(),
                assets,
                &HashMap::new(),
            )?;
            if self.session.outgoing.is_closed() {
                return Err("Connection cancelled".into());
            }
            lock_workspace_io(state)?.require_active(&self.path)?;
            Ok(crate::activate_orbit_workspace(
                &self.app,
                state,
                path.clone(),
                None,
                || registered = true,
                |registry, path| {
                    let mut display = name.clone();
                    let mut n = 2;
                    while registry
                        .iter()
                        .any(|entry| entry.name.eq_ignore_ascii_case(&display))
                    {
                        display = format!("{name} ({n})");
                        n += 1;
                    }
                    workspace_registry::add(registry, &display, path)
                },
            )?)
        })();
        if result.is_err()
            && !registered
            && lock_workspace_io(state)?.require_active(&path).is_err()
        {
            fs::remove_dir_all(&folder)?;
        }
        let activated = result?;
        self.path = PathBuf::from(
            activated["workspace"]["workspacePath"]
                .as_str()
                .ok_or("Missing workspace path")?,
        );
        self.tx.send(Notice::Activated(activated))?;
        Ok(())
    }

    fn apply(
        &mut self,
        base: &Value,
        remote: &Value,
        assets: &HashMap<String, PathBuf>,
    ) -> Result<()> {
        loop {
            self.refresh()?;
            let local = self.local.as_ref().ok_or("Missing local document")?;
            let merged = match reconcile(base, &local.content, remote, None) {
                Ok(doc) => doc,
                Err(key) => {
                    self.tx.send(Notice::Conflict(key))?;
                    let here = matches!(self.choices.recv()?, Resolution::Local);
                    reconcile(base, &local.content, remote, Some(here))?
                }
            };
            if merged == local.content {
                return Ok(());
            }
            let state = self.app.state::<AppState>();
            let mut io = lock_workspace_io(state)?;
            io.require_active(&self.path)?;
            if self.session.outgoing.is_closed() {
                return Err("Connection cancelled".into());
            }
            if self.revision != Some(io.revision(&self.path)) {
                continue;
            }
            let current = workspace::read_workspace(&self.path)?;
            shared::install(&self.path, current, merged, assets, &local.assets)?;
            let revision = io.advance_revision_unrecorded(&self.path);
            drop(io);
            crate::remote_controls::prime_workspace_cache(&self.path, revision)?;
            self.tx
                .send(Notice::Changed(self.path.to_string_lossy().into_owned()))?;
            return Ok(());
        }
    }

    fn sync(&mut self, mode: Mode, previous: Option<Device>) -> Result<()> {
        let identity = loop {
            match self.session.events.blocking_recv() {
                Some(Event::Invitation(ticket)) => self.tx.send(Notice::Invitation(ticket))?,
                Some(Event::Connected(identity)) => break identity,
                _ => return Err("Workspace invitation expired or connection failed".into()),
            }
        };
        self.tx.send(Notice::Transferring)?;
        let host = matches!(mode, Mode::Share { .. });
        let (hello, mut base) = match mode {
            Mode::Restore { .. } => return Err("Device not initialized".into()),
            Mode::Share {
                name,
                role,
                permanent,
                lifetime,
            } => {
                self.refresh()?;
                let doc = workspace::shared_workspace(&self.path)?;
                let hello = Hello {
                    id: Uuid::parse_str(doc["id"].as_str().ok_or("Missing workspace id")?)?,
                    name,
                    role,
                    remember: permanent || lifetime.is_some(),
                    expires: match &previous {
                        Some(device) => device.expires,
                        None => lifetime
                            .map(|d| trust::now().map(|n| n + d.as_secs()))
                            .transpose()?,
                    },
                };
                self.session.send(&serde_json::to_vec(&hello)?)?;
                let base = self.send(None, Role::Editor)?;
                (hello, base)
            }
            Mode::Join { resume, .. } => {
                let hello: Hello = serde_json::from_slice(&self.session.receive()?)?;
                let base = if resume {
                    let saved: Value =
                        serde_json::from_reader(File::open(checkpoint(&self.app, &self.path)?)?)?;
                    if saved["origin"] != json!(hello.id) {
                        return Err("This copy belongs to a different workspace".into());
                    }
                    shared::validate(&saved["content"])?;
                    self.refresh()?;
                    self.receive(
                        Some(&Arc::new(saved["content"].clone())),
                        None,
                        Role::Editor,
                    )?
                } else {
                    self.receive(None, Some(&hello), Role::Editor)?
                };
                (hello, base)
            }
        };
        let path = self.path.to_string_lossy().into_owned();
        let device = Device {
            id: previous.as_ref().map_or_else(Uuid::new_v4, |p| p.id),
            peer: identity.peer,
            name: identity.name,
            hosting: host,
            role: hello.role,
            expires: hello.expires,
        };
        if device.expired() {
            return Err("Workspace access expired".into());
        }
        let mut ready = Some((
            device,
            identity.key,
            identity.address,
            identity.port,
            identity.relay,
        ));
        let mut saved = None;
        loop {
            if !host && saved.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &base)) {
                let target = checkpoint(&self.app, &self.path)?;
                let dir = target.parent().ok_or("Invalid checkpoint path")?;
                fs::create_dir_all(dir)?;
                let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
                serde_json::to_writer(
                    &mut tmp,
                    &json!({"origin":hello.id,"content":base.as_ref()}),
                )?;
                tmp.persist(target)?;
                saved = Some(base.clone());
            }
            if let Some((device, key, address, port, relay)) = ready.take() {
                if hello.remember && previous.is_none() {
                    if self.session.outgoing.is_closed() {
                        return Err("Connection cancelled".into());
                    }
                    Trust {
                        device: device.clone(),
                        key,
                        address,
                        port,
                        relay,
                    }
                    .save(&self.app, &self.path)?;
                }
                self.tx.send(Notice::Ready {
                    path: path.clone(),
                    device,
                    remember: hello.remember,
                })?;
            }
            if host {
                base = self.receive(Some(&base), None, hello.role)?;
            }
            std::thread::sleep(Duration::from_millis(300));
            if host || hello.role != Role::Viewer {
                base = self.send(Some(&base), if host { Role::Editor } else { hello.role })?;
            } else {
                self.refresh()?;
                self.session.send(&[0])?;
            }
            if !host {
                base = self.receive(Some(&base), None, Role::Editor)?;
            }
        }
    }
}

fn checkpoint(app: &Host, path: &Path) -> Result<PathBuf> {
    let doc = workspace::shared_workspace(path)?;
    let id = Uuid::parse_str(doc["id"].as_str().ok_or("Missing workspace id")?)?;
    Ok(app
        .path()
        .app_data_dir()?
        .join("Collaboration")
        .join(format!("{id}.json")))
}

/// Whether this workspace is a copy of someone else's: only a joined copy has a checkpoint.
pub fn joined(app: &Host, path: &str) -> Result<bool> {
    Ok(checkpoint(app, Path::new(path))?.try_exists()?)
}

fn asset_size(marker: &str) -> Result<u64> {
    let name = workspace_sync::marker_file_name(marker)?;
    let (size, rest) = name.split_once('-').ok_or("Invalid asset marker")?;
    let (hash, extension) = rest.split_once('.').ok_or("Missing asset extension")?;
    if hash.len() != 64
        || !hash.bytes().all(|c| c.is_ascii_hexdigit())
        || extension.is_empty()
        || !extension.bytes().all(|c| c.is_ascii_alphanumeric())
    {
        return Err("Invalid asset marker".into());
    }
    Ok(size.parse()?)
}
