//! One live MCP listener per application data directory.
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const LOCK: &str = "mcp.lock";
const ENDPOINT: &str = "mcp.endpoint";

pub(crate) struct Registration {
    _lock: File,
    path: PathBuf,
}

impl Registration {
    pub(crate) fn publish(directory: &Path, port: u16, session: Uuid) -> Result<Self, String> {
        fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(LOCK))
            .map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => {
                "Another Presenter Orbit instance is already serving Local MCP for this profile."
                    .to_owned()
            }
            std::fs::TryLockError::Error(e) => e.to_string(),
        })?;
        let path = directory.join(ENDPOINT);
        fs::write(&path, format!("{port} {session}")).map_err(|e| e.to_string())?;
        Ok(Self { _lock: lock, path })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn discover(directory: &Path) -> Result<(u16, Uuid), String> {
    let offline = "Open Presenter Orbit and enable Local MCP for this profile.";
    let lock = File::open(directory.join(LOCK)).map_err(|e| format!("{offline} {e}"))?;
    // The OS releases this lock even when Orbit crashes and leaves its endpoint behind.
    match lock.try_lock_shared() {
        Ok(()) => return Err(offline.into()),
        Err(std::fs::TryLockError::Error(e)) => return Err(e.to_string()),
        Err(std::fs::TryLockError::WouldBlock) => {}
    }
    let record =
        fs::read_to_string(directory.join(ENDPOINT)).map_err(|e| format!("{offline} {e}"))?;
    let invalid = "Invalid Presenter Orbit MCP endpoint.";
    let (port, session) = record.split_once(' ').ok_or(invalid)?;
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0)
        .ok_or(invalid)?;
    Ok((port, Uuid::parse_str(session).map_err(|_| invalid)?))
}

// A reused loopback port must never receive the configured password.
pub fn authorization(session: Uuid, password: &str) -> String {
    let digest = Sha256::new()
        .chain_update(session.as_bytes())
        .chain_update(password)
        .finalize();
    format!("Bearer {digest:x}")
}
