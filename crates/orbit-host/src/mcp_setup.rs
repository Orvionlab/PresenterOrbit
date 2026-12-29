#[path = "mcp_activity.rs"]
mod activity;
pub(crate) use activity::Activity;
#[path = "mcp_keys.rs"]
mod keys;
use crate::{AppState, Host};
pub(crate) use keys::Keys;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::SystemTime,
};

#[derive(PartialEq, Eq)]
pub enum Status {
    Off,
    Ready(Result<activity::Times, String>),
    Unavailable,
}

pub fn status(host: &Host) -> Status {
    host.try_state::<AppState>()
        .and_then(|state| state.remote_server.lock().ok())
        .map_or(Status::Unavailable, |server| server.mcp_status(host))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Client {
    Claude,
    Codex,
    Antigravity,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Registration {
    Added,
    Stale,
    DefaultProfile,
    OtherProfile,
    Absent,
    Unknown,
}

#[derive(Clone, Copy)]
pub enum Action {
    Add,
    Reconnect,
    LinkProfile,
    Rotate,
    RotateOnly,
    Remove,
}

pub enum Failure {
    Path,
    Keys,
    Changed,
    Revoked,
    Missing,
    Command,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp(SystemTime, u64);

fn stamp(path: &Path) -> std::io::Result<Stamp> {
    let metadata = path.metadata()?;
    Ok(Stamp(metadata.modified()?, metadata.len()))
}

// Only the settings panel uses cached results. Authentication and CLI actions always read current data.
#[derive(Default)]
pub struct RegistrationCache {
    keys: Option<Stamp>,
    entries: HashMap<Client, (Stamp, Registration)>,
}

impl RegistrationCache {
    pub fn refresh<const N: usize>(
        &mut self,
        host: &Host,
        clients: [Client; N],
    ) -> [Registration; N] {
        let keys = Keys::path(host).ok().and_then(|path| stamp(&path).ok());
        if keys != self.keys {
            self.entries.clear();
            self.keys = keys;
        }
        clients.map(|client| {
            let Some(path) = client.config_path() else {
                return Registration::Unknown;
            };
            let current = match stamp(&path) {
                Ok(current) => current,
                Err(error) => {
                    self.entries.remove(&client);
                    return if error.kind() == std::io::ErrorKind::NotFound {
                        Registration::Absent
                    } else {
                        Registration::Unknown
                    };
                }
            };
            if let Some((previous, registration)) = self.entries.get(&client) {
                if *previous == current {
                    return *registration;
                }
            }
            let registration = client.read_registration(host, &path);
            if registration != Registration::Unknown {
                self.entries.insert(client, (current, registration));
            } else {
                self.entries.remove(&client);
            }
            registration
        })
    }
}

impl Client {
    fn config_path(self) -> Option<PathBuf> {
        let home = dirs::home_dir();
        let path = match self {
            Self::Claude => std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(std::path::PathBuf::from)
                .or(home)
                .map(|dir| dir.join(".claude.json")),
            Self::Codex => std::env::var_os("CODEX_HOME")
                .map(std::path::PathBuf::from)
                .or_else(|| home.map(|dir| dir.join(".codex")))
                .map(|dir| dir.join("config.toml")),
            Self::Antigravity => home.map(|dir| dir.join(".gemini/config/mcp_config.json")),
        };
        path.filter(|path| path.is_absolute())
    }

    pub fn registration(self, host: &Host) -> Registration {
        self.config_path().map_or(Registration::Unknown, |path| {
            self.read_registration(host, &path)
        })
    }

    fn read_registration(self, host: &Host, path: &Path) -> Registration {
        let content = match std::fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Registration::Absent
            }
            Err(_) => return Registration::Unknown,
        };
        self.parse_registration(host, &content)
    }

    fn parse_registration(self, host: &Host, content: &str) -> Registration {
        let (config, key) = match self {
            Self::Codex => (
                toml::from_str::<serde_json::Value>(content).ok(),
                "mcp_servers",
            ),
            Self::Claude | Self::Antigravity => (serde_json::from_str(content).ok(), "mcpServers"),
        };
        let Some(root) = config.as_ref().and_then(serde_json::Value::as_object) else {
            return Registration::Unknown;
        };
        let Some(servers) = root.get(key) else {
            return Registration::Absent;
        };
        let Some(servers) = servers.as_object() else {
            return Registration::Unknown;
        };
        match servers.get("presenter_orbit") {
            Some(entry @ serde_json::Value::Object(_)) => {
                let Some(args) = entry["args"].as_array() else {
                    return Registration::Unknown;
                };
                let default_profile = matches!(args.as_slice(), [flag] if flag == "--mcp")
                    && entry["command"]
                        .as_str()
                        .and_then(|path| Path::new(path).file_stem())
                        .is_some_and(|stem| stem == "orbit-app" || stem == "Presenter Orbit");
                if !default_profile {
                    let Some(directory) = args
                        .windows(2)
                        .find(|pair| pair[0] == "--data-dir")
                        .and_then(|pair| pair[1].as_str())
                        .filter(|directory| !directory.is_empty())
                    else {
                        return Registration::Unknown;
                    };
                    let Ok(profile) = host.path().app_data_dir() else {
                        return Registration::Unknown;
                    };
                    if Path::new(directory) != profile {
                        return Registration::OtherProfile;
                    }
                }
                let Ok(keys) = Keys::read(host) else {
                    return Registration::Unknown;
                };
                if entry["env"]["PRESENTER_ORBIT_MCP_PASSWORD"] == keys.key(self) {
                    Registration::Added
                } else if default_profile {
                    Registration::DefaultProfile
                } else {
                    Registration::Stale
                }
            }
            Some(_) => Registration::Unknown,
            None => Registration::Absent,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn program(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "agy",
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::Claude => "mcp add --transport stdio --scope user presenter_orbit --env",
            Self::Codex => "mcp add presenter_orbit --env",
            Self::Antigravity => "mcp add --env",
        }
    }

    fn separator(self) -> &'static str {
        if self == Self::Antigravity {
            "presenter_orbit --"
        } else {
            "--"
        }
    }

    pub fn access_key(self, host: &Host) -> Result<String, Failure> {
        Ok(Keys::read(host)?.key(self))
    }

    pub fn run(self, host: &Host, action: Action) -> Result<(), Failure> {
        static EDIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = EDIT.try_lock().map_err(|_| Failure::Changed)?;
        let registration = self.registration(host);
        let mut keys = Keys::read(host)?;
        match (action, registration) {
            (Action::Add, Registration::Absent) => self.command(host, Some(keys.key(self))),
            (Action::LinkProfile, Registration::DefaultProfile) => {
                if self == Self::Claude {
                    Launch::resolve(host)?.check()?;
                    self.command(host, None)?;
                }
                self.command(host, Some(keys.key(self)))?;
                if self.registration(host) != Registration::Added {
                    return Err(Failure::Changed);
                }
                Ok(())
            }
            (Action::Remove, Registration::Added | Registration::Stale) => {
                keys.rotate(host, self)?;
                self.command(host, None).map_err(|_| Failure::Revoked)
            }
            (Action::RotateOnly, _) => keys.rotate(host, self),
            (Action::Rotate, Registration::Added) | (Action::Reconnect, Registration::Stale) => {
                Launch::resolve(host)?.check()?;
                if matches!(action, Action::Rotate) {
                    keys.rotate(host, self)?;
                }
                self.command(host, None)
                    .and_then(|()| self.command(host, Some(keys.key(self))))
                    .map_err(|error| {
                        if matches!(action, Action::Rotate) {
                            Failure::Revoked
                        } else {
                            error
                        }
                    })
            }
            _ => Err(Failure::Changed),
        }
    }

    fn command(self, host: &Host, key: Option<String>) -> Result<(), Failure> {
        let mut command = Command::new(self.program());
        if cfg!(unix) {
            command.env("PATH", search_path()?);
        }
        if self == Self::Codex {
            let config = self.config_path().ok_or(Failure::Path)?;
            command.env("CODEX_HOME", config.parent().ok_or(Failure::Path)?);
        }
        match key {
            Some(password) => {
                let launch = Launch::resolve(host)?;
                launch.check()?;
                command
                    .args(self.prefix().split_ascii_whitespace())
                    .arg(format!("PRESENTER_ORBIT_MCP_PASSWORD={password}"))
                    .args(self.separator().split_ascii_whitespace())
                    .arg(launch.path);
                if launch.app_image {
                    command.arg("--mcp");
                }
                command.arg("--data-dir").arg(launch.directory);
            }
            None => {
                command.args(["mcp", "remove"]);
                if self == Self::Claude {
                    command.args(["--scope", "user"]);
                }
                command.arg("presenter_orbit");
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let result = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    Failure::Missing
                } else {
                    Failure::Command
                }
            })?;
        if result.success() {
            Ok(())
        } else {
            Err(Failure::Command)
        }
    }

    pub fn copy_command(self, host: &Host, prompt: &str) -> Result<String, Failure> {
        let launch = Launch::resolve(host)?;
        let quote = |value: &str| {
            if cfg!(windows) {
                format!("'{}'", value.replace('\'', "''"))
            } else {
                format!("'{}'", value.replace('\'', "'\\''"))
            }
        };
        let prompt = quote(prompt);
        let password = if cfg!(windows) {
            format!("(\"PRESENTER_ORBIT_MCP_PASSWORD=\" + (Read-Host -MaskInput {prompt}))")
        } else {
            "\"PRESENTER_ORBIT_MCP_PASSWORD=$orbit_password\"".to_string()
        };
        let flag = if launch.app_image { " --mcp" } else { "" };
        let command = format!(
            "{} {} {password} {} {}{flag} --data-dir {}",
            self.program(),
            self.prefix(),
            self.separator(),
            quote(&launch.path),
            quote(&launch.directory)
        );
        Ok(if cfg!(windows) {
            command
        } else {
            format!("(printf '%s ' {prompt} && IFS= read -rs orbit_password && printf '\\n' && {command})")
        })
    }
}

// Apps opened from Finder or a Linux desktop do not inherit the PATH set by the user's shell.
// shortcut: covers standard install locations only, query the login shell if nvm or fnm installs must work.
fn search_path() -> Result<std::ffi::OsString, Failure> {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let home = dirs::home_dir().ok_or(Failure::Path)?;
    let installs = [
        home.join(".local/bin"),
        home.join(".claude/local"),
        home.join(".npm-global/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    std::env::join_paths(std::env::split_paths(&inherited).chain(installs))
        .map_err(|_| Failure::Path)
}

struct Launch {
    path: String,
    directory: String,
    app_image: bool,
}

impl Launch {
    fn check(&self) -> Result<(), Failure> {
        if std::path::Path::new(&self.path).is_file() {
            Ok(())
        } else {
            Err(Failure::Path)
        }
    }

    fn resolve(host: &Host) -> Result<Self, Failure> {
        let image = cfg!(target_os = "linux")
            .then(|| std::env::var_os("APPIMAGE"))
            .flatten();
        let dev = cfg!(debug_assertions)
            .then(|| std::env::var_os("PRESENTER_ORBIT_DEV_MCP_EXECUTABLE"))
            .flatten();
        let app_image = image.is_some();
        let name = if cfg!(windows) {
            "orbit-mcp.exe"
        } else if cfg!(debug_assertions) {
            "orbit-mcp"
        } else {
            "Presenter Orbit - MCP bridge"
        };
        let path = image
            .or(dev)
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .map(|path| path.with_file_name(name))
            })
            .ok_or(Failure::Path)?;
        let directory = host.path().app_data_dir().map_err(|_| Failure::Path)?;
        if !path.is_absolute() || !directory.is_absolute() {
            return Err(Failure::Path);
        }
        Ok(Self {
            path: path
                .into_os_string()
                .into_string()
                .map_err(|_| Failure::Path)?,
            directory: directory
                .into_os_string()
                .into_string()
                .map_err(|_| Failure::Path)?,
            app_image,
        })
    }
}
