use super::{EndpointAddr, Result};
use crate::{lock_workspace_io, AppState, Host};
use iroh::EndpointId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    Viewer,
    Playlists,
    Presentations,
    #[default]
    Editor,
}
impl Role {
    pub fn text(self) -> bool {
        matches!(self, Self::Presentations | Self::Editor)
    }
    fn allows(self, key: &str) -> bool {
        match self {
            Self::Viewer => false,
            Self::Playlists => key == "playlist",
            Self::Presentations => matches!(key, "libraries" | "library"),
            Self::Editor => true,
        }
    }

    /// Keep disallowed local changes on this computer. The receiver repeats this check.
    pub(super) fn project(self, base: &Value, candidate: &Value) -> Result<Value> {
        if self == Self::Editor {
            return Ok(candidate.clone());
        }
        let mut result = base.clone();
        for (key, value) in candidate.as_object().ok_or("Malformed document")? {
            if self.allows(key) {
                result[key] = value.clone();
            }
        }
        let allowed = |key: &str| {
            key.split_once(':')
                .is_some_and(|(field, _)| self.allows(field))
        };
        let ids = result["recordIds"]
            .as_object_mut()
            .ok_or("Missing record IDs")?;
        ids.retain(|key, _| !allowed(key));
        for (key, value) in candidate["recordIds"]
            .as_object()
            .ok_or("Invalid record IDs")?
        {
            if allowed(key) {
                ids.insert(key.clone(), value.clone());
            }
        }
        Ok(result)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub id: Uuid,
    pub peer: EndpointId,
    pub name: String,
    pub hosting: bool,
    pub role: Role,
    pub expires: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Trust {
    pub device: Device,
    pub key: [u8; 32],
    pub address: EndpointAddr,
    pub port: u16,
    pub relay: String,
}

pub(super) fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
impl Device {
    pub fn expired(&self) -> bool {
        self.expires
            .is_some_and(|end| !now().is_ok_and(|time| time < end))
    }
}

fn dir(app: &Host, path: &Path) -> Result<PathBuf> {
    let path = path.canonicalize()?;
    let state = app.state::<AppState>();
    let io = lock_workspace_io(state)?;
    io.require_active(&path)?;
    let document = crate::workspace::shared_workspace(&path)?;
    let id = Uuid::parse_str(document["id"].as_str().ok_or("Missing workspace ID")?)?;
    Ok(app
        .path()
        .app_data_dir()?
        .join("Collaboration")
        .join("Devices")
        .join(id.to_string()))
}
fn read(root: &Path, id: Uuid) -> Result<Trust> {
    let file = root.join(format!("{id}.json"));
    let record: Trust = serde_json::from_reader(fs::File::open(file)?)?;
    if record.device.id != id || (!record.device.hosting && record.address.id != record.device.peer)
    {
        return Err("Mismatched device pairing".into());
    }
    Ok(record)
}
pub(super) fn load(app: &Host, path: &Path, id: Uuid) -> Result<Trust> {
    let record = read(&dir(app, path)?, id)?;
    if record.device.expired() {
        return Err("Device access expired".into());
    }
    Ok(record)
}
impl Trust {
    pub(super) fn save(&self, app: &Host, path: &Path) -> Result<()> {
        let root = dir(app, path)?;
        fs::create_dir_all(&root)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&root)?;
        serde_json::to_writer(&mut tmp, self)?;
        tmp.as_file().sync_all()?;
        tmp.persist(root.join(format!("{}.json", self.device.id)))?;
        Ok(())
    }
}

pub fn devices(app: &Host, path: &str) -> Result<Vec<Device>> {
    let root = dir(app, Path::new(path))?;
    if !root.try_exists()? {
        return Ok(Vec::new());
    }
    let mut list = Vec::new();
    for file in fs::read_dir(&root)? {
        let file = file?.path();
        if file.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let id = Uuid::parse_str(
            file.file_stem()
                .and_then(|s| s.to_str())
                .ok_or("Invalid device file")?,
        )?;
        let device = read(&root, id)?.device;
        if device.expired() {
            fs::remove_file(file)?;
        } else {
            list.push(device);
        }
    }
    Ok(list)
}

pub fn forget(app: &Host, path: &str, id: Uuid) -> Result<()> {
    let file = dir(app, Path::new(path))?.join(format!("{id}.json"));
    if file.try_exists()? {
        fs::remove_file(file)?;
    }
    Ok(())
}

pub fn change_role(app: &Host, path: &str, id: Uuid, role: Role) -> Result<Device> {
    let path = Path::new(path);
    let mut record = load(app, path, id)?;
    if !record.device.hosting {
        return Err("Only the workspace host can grant permissions".into());
    }
    record.device.role = role;
    record.save(app, path)?;
    Ok(record.device)
}
