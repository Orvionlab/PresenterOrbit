//! Hand a shell-open request to the controller already using this profile.
use crate::Host;
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

impl Host {
    pub fn forward_document(
        &self,
        document: Option<&Path>,
        deliver: impl Fn(Option<PathBuf>) -> bool + Send + 'static,
    ) -> Result<bool, String> {
        let directory = self.path().app_data_dir()?.join("OpenDocuments");
        start(&directory, document, deliver).map_err(|error| error.to_string())
    }
}

fn start(
    directory: &Path,
    document: Option<&Path>,
    deliver: impl Fn(Option<PathBuf>) -> bool + Send + 'static,
) -> io::Result<bool> {
    fs::create_dir_all(directory)?;
    let owner = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(directory.join("controller.lock"))?;
    match owner.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            #[cfg(windows)]
            grant_foreground(directory);
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            serde_json::to_writer(&mut file, &document)?;
            file.flush()?;
            file.persist_noclobber(directory.join(format!("{}.open", uuid::Uuid::new_v4())))?;
            return Ok(true);
        }
        Err(fs::TryLockError::Error(error)) => return Err(error),
    }
    #[cfg(windows)]
    fs::write(
        directory.join("controller.pid"),
        std::process::id().to_string(),
    )?;
    let directory = directory.to_owned();
    std::thread::Builder::new()
        .name("document-open".into())
        .spawn(move || {
            let _owner = owner;
            loop {
                match receive(&directory, &deliver) {
                    Ok(true) => std::thread::sleep(Duration::from_millis(500)),
                    Ok(false) => break,
                    Err(error) => {
                        eprintln!("Opening document failed: {error}");
                        break;
                    }
                }
            }
        })?;
    Ok(false)
}

// Only the process launched by the user may have permission to bring a window forward.
#[cfg(windows)]
fn grant_foreground(directory: &Path) {
    use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    let pid = fs::read_to_string(directory.join("controller.pid"))
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .filter(|pid| *pid != 0 && *pid != u32::MAX);
    if let Some(pid) = pid {
        // SAFETY: this API accepts a numeric process ID and checks it against running processes.
        if let Err(error) = unsafe { AllowSetForegroundWindow(pid) } {
            eprintln!("Cannot grant window activation: {error}");
        }
    }
}

fn receive(directory: &Path, deliver: &impl Fn(Option<PathBuf>) -> bool) -> io::Result<bool> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "open") || !entry.file_type()?.is_file() {
            continue;
        }
        let data = fs::read(&path)?;
        fs::remove_file(path)?;
        match serde_json::from_slice::<Option<PathBuf>>(&data) {
            Ok(path) => {
                if !deliver(path) {
                    return Ok(false);
                }
            }
            Err(error) => eprintln!("Invalid document request: {error}"),
        }
    }
    Ok(true)
}
