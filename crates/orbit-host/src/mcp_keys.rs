use super::{Client, Failure};
use crate::Host;
use std::{fs, path::PathBuf};
use uuid::Uuid;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Keys {
    claude: Uuid,
    codex: Uuid,
    antigravity: Uuid,
}

impl Keys {
    pub(super) fn path(host: &Host) -> Result<PathBuf, Failure> {
        host.path()
            .app_data_dir()
            .map(|dir| dir.join("mcp-keys.json"))
            .map_err(|_| Failure::Keys)
    }

    pub(crate) fn initialize(host: &Host) -> Result<(), String> {
        let path = Self::path(host).map_err(|_| "Cannot locate the MCP key file.")?;
        match path.try_exists() {
            Ok(true) => Self::read(host)
                .map(|_| ())
                .map_err(|_| "Cannot read the MCP access keys.".into()),
            Ok(false) => Self {
                claude: Uuid::new_v4(),
                codex: Uuid::new_v4(),
                antigravity: Uuid::new_v4(),
            }
            .save(host, true)
            .map_err(|_| "Cannot create the MCP access keys.".into()),
            Err(_) => Err("Cannot inspect the MCP key file.".into()),
        }
    }

    pub(crate) fn read(host: &Host) -> Result<Self, Failure> {
        let bytes = fs::read(Self::path(host)?).map_err(|_| Failure::Keys)?;
        let keys: Self = serde_json::from_slice(&bytes).map_err(|_| Failure::Keys)?;
        let [a, b, c] = keys.values();
        if a == b
            || a == c
            || b == c
            || keys
                .values()
                .iter()
                .any(|key| key.get_version() != Some(uuid::Version::Random))
        {
            return Err(Failure::Keys);
        }
        Ok(keys)
    }

    fn values(&self) -> [Uuid; 3] {
        [self.claude, self.codex, self.antigravity]
    }

    pub(crate) fn key(&self, client: Client) -> String {
        match client {
            Client::Claude => self.claude,
            Client::Codex => self.codex,
            Client::Antigravity => self.antigravity,
        }
        .to_string()
    }

    pub(super) fn rotate(&mut self, host: &Host, client: Client) -> Result<(), Failure> {
        let slot = match client {
            Client::Claude => &mut self.claude,
            Client::Codex => &mut self.codex,
            Client::Antigravity => &mut self.antigravity,
        };
        *slot = Uuid::new_v4();
        self.save(host, false)
    }

    fn save(&self, host: &Host, create: bool) -> Result<(), Failure> {
        let path = Self::path(host)?;
        let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or(Failure::Keys)?)
            .map_err(|_| Failure::Keys)?;
        serde_json::to_writer(&mut file, self).map_err(|_| Failure::Keys)?;
        file.as_file().sync_all().map_err(|_| Failure::Keys)?;
        if create {
            file.persist_noclobber(path)
        } else {
            file.persist(path)
        }
        .map_err(|_| Failure::Keys)?;
        Ok(())
    }
}
