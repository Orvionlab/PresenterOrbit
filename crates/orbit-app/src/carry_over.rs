//! Application data paths and the one-time transfer from the former app data folders.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

fn platform_data_directory() -> Result<PathBuf, String> {
    dirs::data_dir().ok_or_else(|| "The application data directory is unavailable.".to_string())
}

fn profile_directory(base: &Path, development: bool) -> PathBuf {
    base.join("Orvionlab").join(if development {
        "OrbitPresenterDev"
    } else {
        "OrbitPresenter"
    })
}

pub fn data_directory() -> Result<PathBuf, String> {
    Ok(profile_directory(
        &platform_data_directory()?,
        cfg!(debug_assertions),
    ))
}

pub fn import_for_first_start() -> Result<bool, String> {
    import_previous_profile(&platform_data_directory()?, cfg!(debug_assertions))
}

pub(crate) fn import_previous_profile(base: &Path, development: bool) -> Result<bool, String> {
    let target = profile_directory(base, development);
    let source = base.join(if development {
        "com.presenterorbit.gpui"
    } else {
        "com.presenterorbit.desktop"
    });
    if target.try_exists().map_err(|error| error.to_string())?
        || !source.try_exists().map_err(|error| error.to_string())?
    {
        return Ok(false);
    }

    let parent = base.join("Orvionlab");
    let staging = parent.join(format!(".orbit-profile-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&parent)
        .and_then(|()| fs::create_dir(&staging))
        .map_err(|error| error.to_string())?;
    let result = (|| {
        // Workspace paths in settings still point to their original locations.
        for entry in [
            "Bibles",
            "layout.json",
            "network-link.json",
            "settings.json",
            "timecode-input.json",
            "workspace-selection.json",
        ] {
            copy_profile_entry(&source.join(entry), &staging.join(entry))?;
        }
        match fs::rename(&staging, &target) {
            Ok(()) => Ok(true),
            Err(_) if target.try_exists()? => Ok(false),
            Err(error) => Err(error),
        }
    })();
    if !matches!(result, Ok(true)) {
        let _ = fs::remove_dir_all(&staging);
    }
    result.map_err(|error| {
        format!(
            "Could not transfer application data from {} to {}: {error}",
            source.display(),
            target.display(),
        )
    })
}

fn copy_profile_entry(source: &Path, target: &Path) -> io::Result<()> {
    let kind = match fs::symlink_metadata(source) {
        Ok(metadata) => metadata.file_type(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if kind.is_dir() {
        fs::create_dir(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_profile_entry(&entry.path(), &target.join(entry.file_name()))?;
        }
    } else if kind.is_file() {
        fs::copy(source, target)?;
    } else {
        return Err(io::Error::other(format!(
            "Unsupported profile entry: {}",
            source.display(),
        )));
    }
    Ok(())
}
