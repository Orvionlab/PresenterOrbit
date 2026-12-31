//! An update for an application that does not start. A start that does not get far enough leaves a mark, and the
//! next start then offers an update before it opens a window or touches the graphics driver, in system dialogs.

use std::fs::{File, TryLockError};
use std::io::{Seek, Write};
use std::path::Path;
use std::time::Duration;

use orbit_ui::Translator;
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use serde_json::Value;

use super::{install, AppUpdater, Config};

/// How long the application must run before its start counts as a success.
pub const STARTED_AFTER: Duration = Duration::from_secs(10);
/// The operator sees no window while this check runs.
const CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// The running start. The file is locked while the application runs, and holds a mark until the start succeeded.
pub struct StartAttempt(File);

impl StartAttempt {
    /// Marks a start, and tells whether the previous one failed. `None` while another instance runs.
    fn begin(data_directory: &Path) -> std::io::Result<Option<(Self, bool)>> {
        std::fs::create_dir_all(data_directory)?;
        let mut file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(data_directory.join("startup.lock"))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error),
        }
        let failed = file.metadata()?.len() > 0;
        file.rewind()?;
        file.write_all(b"starting")?;
        Ok(Some((Self(file), failed)))
    }

    pub fn succeeded(&self) {
        if let Err(error) = self.0.set_len(0) {
            eprintln!("[startup] {error}");
        }
    }
}

pub enum Start {
    Continue(Option<StartAttempt>),
    /// The installer runs and needs this process to end.
    Updating,
}

pub fn begin_start(data_directory: &Path) -> Start {
    let attempt = match StartAttempt::begin(data_directory) {
        Ok(attempt) => attempt,
        Err(error) => {
            eprintln!("[startup] {error}");
            None
        }
    };
    if let Some((attempt, true)) = &attempt {
        if offer(data_directory) {
            attempt.succeeded();
            return Start::Updating;
        }
    }
    Start::Continue(attempt.map(|(attempt, _)| attempt))
}

fn general_settings(data_directory: &Path) -> Value {
    std::fs::read(data_directory.join("settings.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .map_or(Value::Null, |settings| settings["generalSettings"].clone())
}

/// The startup check for a host that did not start and so has no settings to give. On unless turned off.
pub fn check_enabled(data_directory: &Path) -> bool {
    !cfg!(debug_assertions) && general_settings(data_directory)["checkForUpdatesOnStartup"] != false
}

fn dialog(t: &Translator, level: MessageLevel, text: String) -> MessageDialog {
    MessageDialog::new()
        .set_level(level)
        .set_title(t.t("updates.recovery.title"))
        .set_description(text)
}

fn confirmed(t: &Translator, text: String) -> bool {
    dialog(t, MessageLevel::Warning, text)
        .set_buttons(MessageButtons::YesNo)
        .show()
        == MessageDialogResult::Yes
}

/// Returns whether an installer was started.
fn offer(data_directory: &Path) -> bool {
    let Some(config) = Config::from_build() else {
        return false;
    };
    let general = general_settings(data_directory);
    let t = Translator::for_setting(general["appLanguage"].as_str());
    if general["checkForUpdatesOnStartup"] == false && !confirmed(&t, t.t("updates.recovery.check"))
    {
        return false;
    }
    let updater = AppUpdater::new(Some(config));
    let status = match updater.check_now(true, CHECK_TIMEOUT) {
        Ok(status) => status,
        Err(error) => {
            eprintln!("[app-updates] {error}");
            return false;
        }
    };
    let Some(version) = status["version"].as_str() else {
        return false;
    };
    if !confirmed(
        &t,
        t.format("updates.recovery.install", &[("version", version)]),
    ) {
        return false;
    }
    let error = match updater.install_now(install::launch) {
        Ok(status) => status["error"].as_str().map(str::to_string),
        Err(error) => Some(error),
    };
    if let Some(error) = &error {
        dialog(
            &t,
            MessageLevel::Error,
            t.format("updates.recovery.failed", &[("error", error)]),
        )
        .show();
    }
    error.is_none()
}
