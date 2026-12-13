use crate::{workspace, workspace_sync};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Debug)]
pub enum PackageProgress {
    Reading,
    Checking(usize),
    Writing(u8),
    Finishing,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: String,
    files: BTreeMap<String, String>,
}

fn is_snapshot(schema: &str, name: &str) -> bool {
    schema == PACKAGE
        && name
            .strip_prefix("generations/")
            .and_then(|path| path.strip_suffix("/snapshot.json"))
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
}

fn compress_entry(schema: &str, name: &str) -> bool {
    (schema == BACKUP && name == workspace::WORKSPACE_FILE_NAME) || is_snapshot(schema, name)
}

fn archive_folder(
    root: &Path,
    folder: &Path,
    zip: &mut ZipWriter<File>,
    manifest: &mut Manifest,
) -> Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            let name = path
                .strip_prefix(root)?
                .to_str()
                .ok_or("Non-UTF8 directory")?
                .replace('\\', "/");
            zip.add_directory(&name, SimpleFileOptions::default())?;
            manifest.files.insert(format!("{name}/"), String::new());
            archive_folder(root, &path, zip, manifest)?;
        } else if entry.file_type()?.is_file() {
            let name = path
                .strip_prefix(root)?
                .to_str()
                .ok_or("Non-UTF8 filename")?
                .replace('\\', "/");
            let mut file = File::open(&path)?;
            let method = if compress_entry(&manifest.schema, &name) {
                CompressionMethod::Deflated
            } else {
                CompressionMethod::Stored
            };
            zip.start_file(
                &name,
                SimpleFileOptions::default()
                    .compression_method(method)
                    .large_file(file.metadata()?.len() >= u32::MAX as u64),
            )?;
            let hash = copy_hash(&mut file, zip)?;
            if manifest.files.insert(name, hash).is_some() {
                return Err("Duplicate archive path".into());
            }
        } else {
            return Err("Workspace contains a link or special file".into());
        }
    }
    Ok(())
}

fn copy_hash(input: &mut impl Read, output: &mut impl Write) -> Result<String> {
    copy_hash_progress(input, output, |_| {})
}

fn copy_hash_progress(
    input: &mut impl Read,
    output: &mut impl Write,
    mut progress: impl FnMut(u64),
) -> Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        output.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
        progress(n as u64);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn write_assets(
    source: &workspace_sync::PackageSource,
    zip: &mut ZipWriter<File>,
    manifest: &mut Manifest,
    progress: &mut dyn FnMut(PackageProgress),
) -> Result<()> {
    let total = source
        .assets
        .values()
        .try_fold(0_u64, |total, path| -> Result<u64> {
            Ok(total
                .checked_add(path.metadata()?.len())
                .ok_or("Package size overflow.")?)
        })?;
    let mut done = 0_u64;
    let mut previous = 0;
    progress(PackageProgress::Writing(0));
    for (marker, path) in &source.assets {
        workspace_sync::reject_symlink_components(path)?;
        let file_name = workspace_sync::marker_file_name(marker)?;
        let name = format!("generations/{}/assets/{file_name}", source.generation);
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        zip.start_file(
            &name,
            SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .large_file(size >= u32::MAX as u64),
        )?;
        let hash = copy_hash_progress(&mut file, zip, |n| {
            done = done.saturating_add(n);
            let percent = (done.saturating_mul(100) / total.max(1)).min(100) as u8;
            if percent != previous {
                previous = percent;
                progress(PackageProgress::Writing(percent));
            }
        })?;
        if !file_name.starts_with(&format!("{size}-{hash}.")) {
            return Err(format!(
                "Media changed during export: {}. Export again.",
                path.display()
            )
            .into());
        }
        if manifest.files.insert(name, hash).is_some() {
            return Err("Duplicate media entry.".into());
        }
    }
    progress(PackageProgress::Finishing);
    Ok(())
}

fn pack(
    folder: &Path,
    target: &Path,
    schema: &str,
    replace: bool,
    source: Option<&workspace_sync::PackageSource>,
    progress: &mut dyn FnMut(PackageProgress),
) -> Result<()> {
    let tmp =
        tempfile::NamedTempFile::new_in(target.parent().ok_or("Missing destination folder")?)?;
    let mut zip = ZipWriter::new(tmp.reopen()?);
    let mut manifest = Manifest {
        schema: schema.to_owned(),
        files: BTreeMap::new(),
    };
    archive_folder(folder, folder, &mut zip, &mut manifest)?;
    if let Some(source) = source {
        write_assets(source, &mut zip, &mut manifest, progress)?;
    }
    zip.start_file(
        "manifest.json",
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
    )?;
    serde_json::to_writer(&mut zip, &manifest)?;
    zip.finish()?.sync_all()?;
    if replace {
        tmp.persist(target)?;
    } else {
        tmp.persist_noclobber(target)?;
    }
    Ok(())
}

fn unpack(source: &Path, folder: &Path, schema: &str) -> Result<()> {
    let mut zip = ZipArchive::new(File::open(source)?)?;
    let mut manifest: Manifest = {
        let file = zip.by_name("manifest.json")?;
        if file.size() > 32 * 1024 * 1024 || file.compression() != CompressionMethod::Stored {
            return Err("Invalid manifest".into());
        }
        serde_json::from_reader(file)?
    };
    if manifest.schema != schema || manifest.files.len() + 1 != zip.len() {
        return Err("Invalid package type or file count".into());
    }
    let mut snapshot_seen = false;
    for i in 0..zip.len() {
        let file = zip.by_index(i)?;
        if file.name() == "manifest.json" {
            continue;
        }
        let expected = manifest
            .files
            .remove(file.name())
            .ok_or("Unexpected file")?;
        let relative = file.enclosed_name().ok_or("Unsafe archive path")?;
        if file.is_dir()
            && expected.is_empty()
            && !file.name().contains([':', '\\'])
            && file
                .name()
                .trim_end_matches('/')
                .split('/')
                .all(|p| !matches!(p, "" | "." | ".."))
        {
            fs::create_dir_all(folder.join(relative))?;
            continue;
        }
        if file.name().contains([':', '\\'])
            || file.name().split('/').any(|p| matches!(p, "" | "." | ".."))
        {
            return Err("Invalid archive entry".into());
        }
        let size = file.size();
        let snapshot = is_snapshot(schema, file.name());
        if snapshot {
            if snapshot_seen || size > workspace_sync::MAX_SNAPSHOT_BYTES {
                return Err("Invalid package snapshot count or size.".into());
            }
            snapshot_seen = true;
        }
        match file.compression() {
            CompressionMethod::Stored if size == file.compressed_size() => {}
            CompressionMethod::Deflated if compress_entry(schema, file.name()) => {}
            _ => return Err("Invalid archive compression.".into()),
        }
        let target = folder.join(relative);
        fs::create_dir_all(target.parent().ok_or("Missing entry parent")?)?;
        let mut output = File::create_new(target)?;
        let hash = copy_hash(&mut file.take(size.saturating_add(1)), &mut output)?;
        if output.metadata()?.len() != size || hash != expected {
            return Err("Package checksum mismatch".into());
        }
        output.sync_all()?;
    }
    if !manifest.files.is_empty() {
        return Err("Incomplete package".into());
    }
    Ok(())
}

const BACKUP: &str = "presenter-orbit.backup.v1";
const PACKAGE: &str = "presenter-orbit.package.v1";

pub(super) fn backup(db: &Path, target: &Path) -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let current = workspace::read_workspace(db)?;
    let id = uuid::Uuid::parse_str(current["id"].as_str().ok_or("Missing workspace ID")?)?;
    let folder = scratch.path().join("backup");
    workspace::duplicate_workspace(db, &workspace::workspace_path(&folder), id)?;
    pack(&folder, target, BACKUP, false, None, &mut |_| {})
}

pub(super) fn restore(source: &Path, target: &Path) -> Result<()> {
    if target.try_exists()? {
        return Err("Restore requires a new folder".into());
    }
    let stage = tempfile::tempdir_in(target.parent().ok_or("Missing restore parent")?)?;
    unpack(source, stage.path(), BACKUP)?;
    for entry in fs::read_dir(stage.path())? {
        let entry = entry?;
        if entry.file_name() != "Media" && entry.file_name() != workspace::WORKSPACE_FILE_NAME {
            return Err("Unexpected backup content".into());
        }
    }
    if !stage.path().join("Media").is_dir() {
        return Err("Missing backup media folder".into());
    }
    workspace::read_workspace(&workspace::workspace_path(stage.path()))?;
    fs::rename(stage.path(), target)?;

    Ok(())
}

pub(super) fn export(
    db: &Path,
    target: &Path,
    selection: &[String],
    replace: bool,
    progress: &mut dyn FnMut(PackageProgress),
) -> Result<serde_json::Value> {
    progress(PackageProgress::Reading);
    let scratch = tempfile::tempdir()?;
    let scopes = workspace_sync::export_scopes(selection)?;
    let mut last = std::time::Instant::now();
    let source = workspace_sync::package_source(db, scratch.path(), &scopes, &mut |count| {
        if count == 1 || last.elapsed() >= std::time::Duration::from_millis(150) {
            progress(PackageProgress::Checking(count));
            last = std::time::Instant::now();
        }
    })?;
    pack(
        scratch.path(),
        target,
        PACKAGE,
        replace,
        Some(&source),
        progress,
    )?;
    Ok(source.report)
}

pub(crate) fn open_package(source: &Path) -> std::result::Result<tempfile::TempDir, String> {
    let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
    unpack(source, scratch.path(), PACKAGE).map_err(|e| e.to_string())?;
    Ok(scratch)
}
