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
        deliver: impl Fn(PathBuf) -> bool + Send + 'static,
    ) -> Result<bool, String> {
        let directory = self.path().app_data_dir()?.join("OpenDocuments");
        start(&directory, document, deliver).map_err(|error| error.to_string())
    }
}

fn start(
    directory: &Path,
    document: Option<&Path>,
    deliver: impl Fn(PathBuf) -> bool + Send + 'static,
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
            let Some(path) = document else {
                return Ok(false);
            };
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            serde_json::to_writer(&mut file, path)?;
            file.flush()?;
            file.persist_noclobber(directory.join(format!("{}.open", uuid::Uuid::new_v4())))?;
            return Ok(true);
        }
        Err(fs::TryLockError::Error(error)) => return Err(error),
    }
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

fn receive(directory: &Path, deliver: &impl Fn(PathBuf) -> bool) -> io::Result<bool> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "open") || !entry.file_type()?.is_file() {
            continue;
        }
        let data = fs::read(&path)?;
        fs::remove_file(path)?;
        match serde_json::from_slice::<PathBuf>(&data) {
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
