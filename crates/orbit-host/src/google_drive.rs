//! Google Drive for desktop streams files from its own Windows volume without the file attributes other cloud
//! providers set. Its local database records which contents are on this computer; the layout is undocumented.

use std::{fs::File, os::windows::io::AsRawHandle, path::Path};

use prost::Message;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::GetVolumeInformationByHandleW};

#[derive(Message)]
struct ContentEntry {
    #[prost(uint64, tag = "1")]
    id: u64,
    /// Set on contents that came from the cloud.
    #[prost(bytes = "vec", tag = "2")]
    revision: Vec<u8>,
}

#[derive(Message)]
struct CachedRanges {
    #[prost(uint64, tag = "1")]
    size: u64,
    #[prost(message, repeated, tag = "2")]
    ranges: Vec<CachedRange>,
}

#[derive(Message)]
struct CachedRange {
    #[prost(uint64, tag = "1")]
    start: u64,
    #[prost(uint64, tag = "2")]
    end: u64,
}

/// Whether a file streamed by Google Drive is not completely on this computer. False for files outside its volume.
pub(crate) fn is_cloud_only(path: &Path) -> Result<bool, String> {
    let Some(id) = streamed_file_id(path)? else {
        return Ok(false);
    };
    let accounts = dirs::data_local_dir()
        .ok_or("The local application data folder is unavailable.")?
        .join("Google/DriveFS");
    for account in std::fs::read_dir(accounts).map_err(|error| error.to_string())? {
        let account = account.map_err(|error| error.to_string())?.path();
        let database = account.join("metadata_sqlite_db");
        if !database.is_file() {
            continue;
        }
        // The outer option is the file, the inner one its contents record.
        let entry: Option<Option<Vec<u8>>> = open(&database)?
            .query_row(
                "SELECT (SELECT CAST(value AS BLOB) FROM item_properties
                         WHERE item_stable_id = stable_id AND key = 'content-entry')
                 FROM items WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        match entry {
            None => continue,
            Some(None) => return Ok(true),
            Some(Some(entry)) => {
                return is_incomplete(&account.join("content_cache/chunks.db"), &entry)
            }
        }
    }
    Err("Google Drive has no local record of this file.".into())
}

fn is_incomplete(chunks: &Path, entry: &[u8]) -> Result<bool, String> {
    let entry = ContentEntry::decode(entry).map_err(|error| error.to_string())?;
    let id = i64::try_from(entry.id).map_err(|error| error.to_string())?;
    let ranges: Option<Vec<u8>> = open(chunks)?
        .query_row(
            "SELECT CAST(ranges_proto AS BLOB) FROM ranges WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let Some(ranges) = ranges else {
        // A file added on this computer is complete and has no ranges.
        return Ok(!entry.revision.is_empty());
    };
    let cached = CachedRanges::decode(&*ranges).map_err(|error| error.to_string())?;
    let present: u64 = cached
        .ranges
        .iter()
        .map(|range| range.end.saturating_sub(range.start))
        .sum();
    Ok(present < cached.size)
}

fn open(database: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| error.to_string())
}

/// Google Drive exposes the cloud id of each file as an alternate data stream.
fn streamed_file_id(path: &Path) -> Result<Option<String>, String> {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":user.drive.id");
    let Ok(file) = File::open(stream) else {
        return Ok(None);
    };
    // Mirrored files carry the id too, but are ordinary local files on NTFS.
    let mut name = [0; 32];
    unsafe {
        GetVolumeInformationByHandleW(
            HANDLE(file.as_raw_handle()),
            None,
            None,
            None,
            None,
            Some(&mut name),
        )
    }
    .map_err(|error| error.to_string())?;
    if String::from_utf16_lossy(&name).trim_end_matches('\0') == "NTFS" {
        return Ok(None);
    }
    let id = std::io::read_to_string(file).map_err(|error| error.to_string())?;
    Ok(Some(id.trim_end_matches('\0').trim().to_owned()))
}
