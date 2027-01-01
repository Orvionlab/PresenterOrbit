//! The change history of a workspace, for Undo, Redo and the History window. Every save ends in
//! `WorkspaceIoState::advance_revision`, which records here what that save changed. Each workspace has its own
//! database in the application data folder, outside the workspace, so the history is not copied or shared with it.

use super::{
    active_workspace, answer_workspace, argument, lock_workspace_io, native_ticker, workspace,
    workspace_document::{is_record_key, same, same_records, WorkspaceDocument},
    AppState,
};
use chrono::{DateTime, Local, Utc};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const VERSION: i64 = 1;
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// The stored versions of one workspace together; the oldest changes go first.
const MAX_BYTES: i64 = 200 * 1024 * 1024;
/// Edits of the same records this many milliseconds after each other become one change, up to `MERGE_SPAN` in total.
const MERGE_GAP: i64 = 3_000;
const MERGE_SPAN: i64 = 30_000;

/// The content Undo covers, most telling first: the first changed key names the change. Screens, inputs, devices,
/// bindings and the live stage message are left out, so Undo never changes the routing or a live command.
const KEYS: [&str; 27] = [
    "themes",
    "libraries",
    "library",
    "mediaLibraries",
    "media",
    "playlist",
    "propFolders",
    "props",
    "masks",
    "stageLayouts",
    "macroCollections",
    "macros",
    "messages",
    "countdownTimers",
    "tickers",
    "clearGroups",
    "groupSettings",
    "groups",
    "slideLabels",
    "scheduledEvents",
    "plans",
    "audienceLooks",
    "layerTransitions",
    "transitionPresets",
    "mediaEffectPresets",
    "recordingPresets",
    "ccliTemplate",
];

type Side = Option<Arc<Value>>;

/// One record of a list, or a whole key when `id` is `None`, with its content.
struct Edit {
    key: &'static str,
    id: Option<String>,
    before: Side,
    after: Side,
}

/// The ids of a list whose order or members changed.
struct Move {
    key: &'static str,
    before: Vec<String>,
    after: Vec<String>,
}

/// An [`Edit`] as kept: its two versions by hash, `None` where the record did not exist.
#[derive(Clone, Serialize, Deserialize)]
struct Change {
    key: String,
    id: Option<String>,
    before: Option<String>,
    after: Option<String>,
    /// The file of added or removed media, which Undo can need again.
    file: Option<PathBuf>,
}

impl Change {
    /// The version the workspace holds now and the one it gets.
    fn sides(&self, undo: bool) -> (Option<&str>, Option<&str>) {
        let (before, after) = (self.before.as_deref(), self.after.as_deref());
        if undo {
            (after, before)
        } else {
            (before, after)
        }
    }
}

/// A [`Move`] as kept: its two id lists by hash.
#[derive(Clone, Serialize, Deserialize)]
struct Order {
    key: String,
    before: String,
    after: String,
    /// Only the order changed, without added or removed records.
    moved: bool,
}

impl Order {
    fn sides(&self, undo: bool) -> (&str, &str) {
        if undo {
            (&self.after, &self.before)
        } else {
            (&self.before, &self.after)
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    #[serde(skip)]
    id: i64,
    /// The times of its first and last edit, in milliseconds.
    first: i64,
    at: i64,
    /// When it was undone: Redo takes the latest.
    undone: Option<i64>,
    /// Only the content of records changed, so an edit that follows can join it.
    content: bool,
    changes: Vec<Change>,
    orders: Vec<Order>,
    /// What the History window shows.
    summary: Value,
}

struct Store {
    connection: Connection,
    entries: Vec<Entry>,
    /// The stored size of each version by hash.
    versions: HashMap<String, i64>,
}

pub(crate) struct History {
    directory: PathBuf,
    /// Undo and Redo without a chosen change stay within what happened since the app started.
    started: i64,
    path: PathBuf,
    base: Option<WorkspaceDocument>,
    /// Read when the first change or request needs it. The output process never does.
    store: Option<Store>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            directory: PathBuf::new(),
            started: now(),
            path: PathBuf::new(),
            base: None,
            store: None,
        }
    }
}

fn now() -> i64 {
    Utc::now().timestamp_millis()
}

/// Identifies a value whatever its key order, with decimals rounded: reading one back from storage can change the last digit.
fn hash(value: &Value) -> String {
    fn feed(digest: &mut Sha256, value: &Value) {
        match value {
            Value::Object(fields) => {
                let mut fields: Vec<_> = fields.iter().collect();
                fields.sort_unstable_by_key(|(key, _)| *key);
                digest.update(format!("{{{}:", fields.len()));
                for (key, value) in fields {
                    digest.update(format!("{}:{key}", key.len()));
                    feed(digest, value);
                }
            }
            Value::Array(values) => {
                digest.update(format!("[{}:", values.len()));
                values.iter().for_each(|value| feed(digest, value));
            }
            Value::String(text) => digest.update(format!("\"{}:{text}", text.len())),
            Value::Number(number) if number.is_f64() => {
                digest.update(format!("f{:.9e};", number.as_f64().unwrap_or_default()))
            }
            value => digest.update(format!("{value};")),
        }
    }
    let mut digest = Sha256::new();
    feed(&mut digest, value);
    format!("{digest:x}", digest = digest.finalize())
}

fn pack(value: &Value) -> Result<Vec<u8>, String> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    archive
        .start_file("v", zip::write::SimpleFileOptions::default())
        .map_err(|error| error.to_string())?;
    archive
        .write_all(value.to_string().as_bytes())
        .map_err(|error| error.to_string())?;
    Ok(archive
        .finish()
        .map_err(|error| error.to_string())?
        .into_inner())
}

fn unpack(data: Vec<u8>) -> Result<Value, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|error| error.to_string())?;
    let mut text = String::new();
    archive
        .by_index(0)
        .map_err(|error| error.to_string())?
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    serde_json::from_str(&text).map_err(|error| error.to_string())
}

fn failed(error: rusqlite::Error) -> String {
    format!("Change history: {error}")
}

/// The history database of the workspace at `path`, which must be canonical.
fn database(directory: &Path, path: &Path) -> PathBuf {
    directory.join(format!(
        "{:x}.sqlite3",
        Sha256::digest(path.as_os_str().as_encoded_bytes())
    ))
}

/// Deletes the history of a workspace that is being deleted.
pub(crate) fn forget(directory: &Path, path: &Path) -> Result<(), String> {
    match std::fs::remove_file(database(directory, path)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(()),
    }
}

/// Deletes the histories nothing was added to for so long that every change in them expired.
fn remove_expired(directory: &Path) -> std::io::Result<()> {
    for file in std::fs::read_dir(directory)? {
        let file = file?;
        let age = file.metadata()?.modified()?.elapsed().unwrap_or_default();
        if age > KEPT
            && file
                .path()
                .extension()
                .is_some_and(|kind| kind == "sqlite3")
        {
            std::fs::remove_file(file.path())?;
        }
    }
    Ok(())
}

fn records(document: &WorkspaceDocument, key: &str) -> Option<Vec<(String, Arc<Value>)>> {
    let records: Vec<(String, Arc<Value>)> = if is_record_key(key) {
        document
            .collection(key)
            .iter()
            .map(|record| Some((record["id"].as_str()?.to_string(), record.clone())))
            .collect::<Option<_>>()?
    } else {
        document
            .fields()
            .get(key)?
            .as_array()?
            .iter()
            .map(|record| Some((record["id"].as_str()?.to_string(), Arc::new(record.clone()))))
            .collect::<Option<_>>()?
    };
    let ids: HashSet<&str> = records.iter().map(|(id, _)| id.as_str()).collect();
    (ids.len() == records.len()).then_some(records)
}

fn diff(before: &WorkspaceDocument, after: &WorkspaceDocument) -> (Vec<Edit>, Vec<Move>) {
    let (mut changes, mut orders) = (Vec::new(), Vec::new());
    for name in KEYS {
        let unchanged = if is_record_key(name) {
            same_records(before.collection(name), after.collection(name))
        } else {
            before.fields().get(name) == after.fields().get(name)
        };
        if unchanged {
            continue;
        }
        let (Some(old), Some(new)) = (records(before, name), records(after, name)) else {
            let whole = |document: &WorkspaceDocument| document.get(name).cloned().map(Arc::new);
            changes.push(Edit {
                key: name,
                id: None,
                before: whole(before),
                after: whole(after),
            });
            continue;
        };
        let ids = |list: &[(String, Arc<Value>)]| -> Vec<String> {
            list.iter().map(|(id, _)| id.clone()).collect()
        };
        let (old_ids, new_ids) = (ids(&old), ids(&new));
        let mut old: HashMap<String, Arc<Value>> = old.into_iter().collect();
        for (id, value) in new {
            let previous = old.remove(&id);
            if !previous.as_ref().is_some_and(|old| same(old, &value)) {
                changes.push(Edit {
                    key: name,
                    id: Some(id),
                    before: previous,
                    after: Some(value),
                });
            }
        }
        changes.extend(old.into_iter().map(|(id, value)| Edit {
            key: name,
            id: Some(id),
            before: Some(value),
            after: None,
        }));
        if old_ids != new_ids {
            orders.push(Move {
                key: name,
                before: old_ids,
                after: new_ids,
            });
        }
    }
    let rank = |key: &str| KEYS.iter().position(|name| *name == key);
    changes.sort_by(|a, b| (rank(a.key), &a.id).cmp(&(rank(b.key), &b.id)));
    (changes, orders)
}

impl Entry {
    fn new(edits: &[Edit], moves: &[Move]) -> Self {
        let now = now();
        let version = |side: &Side| side.as_ref().map(|value| hash(value));
        Self {
            id: 0,
            first: now,
            at: now,
            undone: None,
            content: moves.is_empty()
                && edits.iter().all(|edit| {
                    edit.before
                        .as_ref()
                        .zip(edit.after.as_ref())
                        .is_some_and(|(before, after)| shape(before) == shape(after))
                }),
            changes: edits
                .iter()
                .map(|edit| Change {
                    key: edit.key.into(),
                    id: edit.id.clone(),
                    before: version(&edit.before),
                    after: version(&edit.after),
                    file: match (&edit.before, &edit.after) {
                        (Some(media), None) | (None, Some(media)) if edit.key == "media" => {
                            media["sourcePath"].as_str().map(PathBuf::from)
                        }
                        _ => None,
                    },
                })
                .collect(),
            orders: moves
                .iter()
                .map(|change| Order {
                    key: change.key.into(),
                    before: hash(&json!(change.before)),
                    after: hash(&json!(change.after)),
                    moved: change.before.len() == change.after.len()
                        && change.before.iter().collect::<HashSet<_>>()
                            == change.after.iter().collect(),
                })
                .collect(),
            summary: describe(edits, moves),
        }
    }

    /// Whether `other` does exactly what undoing (or redoing) this entry does.
    fn equals(&self, undo: bool, other: &Self) -> bool {
        self.changes.len() == other.changes.len()
            && self.orders.len() == other.orders.len()
            && self.changes.iter().zip(&other.changes).all(|(own, other)| {
                (&own.key, &own.id) == (&other.key, &other.id)
                    && own.sides(undo) == other.sides(false)
            })
            && self
                .orders
                .iter()
                .zip(&other.orders)
                .all(|(own, other)| own.key == other.key && own.sides(undo) == other.sides(false))
    }

    /// Whether `next` continues this edit: the same records, without added, removed or moved parts.
    fn continues(&self, next: &Self) -> bool {
        (0..=MERGE_GAP).contains(&(next.at - self.at))
            && (0..=MERGE_SPAN).contains(&(next.at - self.first))
            && self.content
            && next.content
            && self.changes.len() == next.changes.len()
            && self
                .changes
                .iter()
                .zip(&next.changes)
                .all(|(own, next)| (&own.key, &own.id) == (&next.key, &next.id))
    }

    fn versions(&self) -> impl Iterator<Item = &str> {
        self.changes
            .iter()
            .flat_map(|change| [change.before.as_deref(), change.after.as_deref()])
            .flatten()
            .chain(
                self.orders
                    .iter()
                    .flat_map(|order| [order.before.as_str(), order.after.as_str()]),
            )
    }
}

/// The slides or items inside a record.
fn children(record: &Value) -> Option<(&'static str, &Vec<Value>)> {
    ["slides", "items", "itemIds", "itemFiles", "actions"]
        .into_iter()
        .find_map(|key| Some((key, record[key].as_array()?)))
}

fn child_id(child: &Value) -> Option<&str> {
    child["id"].as_str().or_else(|| child.as_str())
}

fn shape(record: &Value) -> Vec<(Option<&str>, usize)> {
    let objects = |slide: &Value| slide["layers"].as_array().map_or(0, Vec::len);
    let mut shape = vec![(None, objects(&record["slide"]))];
    if let Some((_, children)) = children(record) {
        shape.extend(
            children
                .iter()
                .map(|child| (child_id(child), objects(child))),
        );
    }
    shape
}

impl Store {
    fn open(directory: &Path, path: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
        remove_expired(directory).map_err(|error| error.to_string())?;
        let connection = Connection::open(database(directory, path)).map_err(failed)?;
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(failed)?;
        match version {
            0 => connection
                .execute_batch(&format!(
                    "BEGIN;
                     CREATE TABLE changes (id INTEGER PRIMARY KEY, entry TEXT NOT NULL);
                     CREATE TABLE versions (hash TEXT PRIMARY KEY NOT NULL, data BLOB NOT NULL);
                     PRAGMA user_version = {VERSION};
                     COMMIT;"
                ))
                .map_err(failed)?,
            VERSION => {}
            _ => return Err("The change history was written by another app version.".into()),
        }
        connection
            .pragma_update(None, "synchronous", "NORMAL")
            .map_err(failed)?;
        let entries = connection
            .prepare("SELECT id, entry FROM changes ORDER BY id")
            .map_err(failed)?
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(failed)?
            .map(|row| {
                let (id, entry) = row.map_err(failed)?;
                let mut entry: Entry =
                    serde_json::from_str(&entry).map_err(|error| error.to_string())?;
                entry.id = id;
                Ok(entry)
            })
            .collect::<Result<_, String>>()?;
        let versions = connection
            .prepare("SELECT hash, length(data) FROM versions")
            .map_err(failed)?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)?;
        let mut store = Self {
            connection,
            entries,
            versions,
        };
        store.transaction(Self::prune)?;
        Ok(store)
    }

    /// Writes as one step. After an error the caller drops this store, which takes back what was written.
    fn transaction<T>(
        &mut self,
        write: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        self.connection.execute_batch("BEGIN").map_err(failed)?;
        let written = write(self)?;
        self.connection.execute_batch("COMMIT").map_err(failed)?;
        Ok(written)
    }

    fn version(&self, hash: &str) -> Result<Value, String> {
        unpack(
            self.connection
                .query_row("SELECT data FROM versions WHERE hash = ?1", [hash], |row| {
                    row.get(0)
                })
                .map_err(failed)?,
        )
    }

    fn put_version(&mut self, hash: &str, value: &Value) -> Result<(), String> {
        if !self.versions.contains_key(hash) {
            let data = pack(value)?;
            self.connection
                .execute(
                    "INSERT INTO versions(hash, data) VALUES (?1, ?2)",
                    params![hash, data],
                )
                .map_err(failed)?;
            self.versions.insert(hash.to_string(), data.len() as i64);
        }
        Ok(())
    }

    fn save(&self, entry: &Entry) -> Result<(), String> {
        self.connection
            .execute(
                "INSERT OR REPLACE INTO changes(id, entry) VALUES (?1, ?2)",
                params![
                    entry.id,
                    serde_json::to_string(entry).map_err(|error| error.to_string())?
                ],
            )
            .map(drop)
            .map_err(failed)
    }

    fn delete(&self, id: i64) -> Result<(), String> {
        self.connection
            .execute("DELETE FROM changes WHERE id = ?1", [id])
            .map(drop)
            .map_err(failed)
    }

    /// Drops the changes that are too old or too much, and every version no change needs.
    fn prune(&mut self) -> Result<(), String> {
        let oldest = now() - KEPT.as_millis() as i64;
        let mut expired = self
            .entries
            .iter()
            .take_while(|entry| entry.at < oldest)
            .count();
        let mut uses: HashMap<&str, usize> = HashMap::new();
        for hash in self.entries[expired..].iter().flat_map(Entry::versions) {
            *uses.entry(hash).or_default() += 1;
        }
        let size = |hash: &str| self.versions.get(hash).copied().unwrap_or_default();
        let mut total: i64 = uses.keys().map(|hash| size(hash)).sum();
        while total > MAX_BYTES && expired < self.entries.len() {
            for hash in self.entries[expired].versions() {
                if let Some(count) = uses.get_mut(hash) {
                    *count -= 1;
                    if *count == 0 {
                        uses.remove(hash);
                        total -= size(hash);
                    }
                }
            }
            expired += 1;
        }
        let unused: Vec<String> = self
            .versions
            .keys()
            .filter(|hash| !uses.contains_key(hash.as_str()))
            .cloned()
            .collect();
        for hash in unused {
            self.connection
                .execute("DELETE FROM versions WHERE hash = ?1", [&hash])
                .map_err(failed)?;
            self.versions.remove(&hash);
        }
        for entry in self.entries.drain(..expired).collect::<Vec<_>>() {
            self.delete(entry.id)?;
        }
        Ok(())
    }

    fn undo_time(&self) -> i64 {
        let last = self.entries.iter().filter_map(|entry| entry.undone).max();
        now().max(last.unwrap_or_default() + 1)
    }

    /// Marks the last change as undone when `next` takes it back, as the editors' own Undo does.
    fn cancels(&mut self, next: &Entry) -> Result<bool, String> {
        let Some(index) = self
            .entries
            .iter()
            .rposition(|entry| entry.undone.is_none())
            .filter(|index| self.entries[*index].equals(true, next))
        else {
            return Ok(false);
        };
        self.entries[index].undone = Some(self.undo_time());
        self.save(&self.entries[index])?;
        Ok(true)
    }

    fn push(&mut self, edits: Vec<Edit>, moves: Vec<Move>) -> Result<(), String> {
        let mut next = Entry::new(&edits, &moves);
        let last_undone = (0..self.entries.len())
            .filter(|index| self.entries[*index].undone.is_some())
            .max_by_key(|index| self.entries[*index].undone);
        if let Some(index) = last_undone.filter(|index| self.entries[*index].equals(false, &next)) {
            self.entries[index].undone = None;
            return self.save(&self.entries[index]);
        }
        if self.cancels(&next)? {
            return Ok(());
        }
        for entry in self.entries.iter().filter(|entry| entry.undone.is_some()) {
            self.delete(entry.id)?;
        }
        self.entries.retain(|entry| entry.undone.is_none());
        next.id = self.entries.last().map_or(1, |entry| entry.id + 1);
        if let Some(last) = self.entries.pop_if(|last| last.continues(&next)) {
            let joined = edits
                .iter()
                .zip(&last.changes)
                .map(|(edit, own)| {
                    Ok(Edit {
                        key: edit.key,
                        id: edit.id.clone(),
                        before: own
                            .before
                            .as_deref()
                            .map(|hash| self.version(hash).map(Arc::new))
                            .transpose()?,
                        after: edit.after.clone(),
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            next = Entry {
                id: last.id,
                first: last.first,
                ..Entry::new(&joined, &[])
            };
            if self.cancels(&next)? {
                self.delete(next.id)?;
                return self.prune();
            }
        }
        for (edit, change) in edits.iter().zip(&next.changes) {
            for (side, hash) in [(&edit.before, &change.before), (&edit.after, &change.after)] {
                if let (Some(value), Some(hash)) = (side, hash) {
                    // The first version of a joined edit is stored already.
                    self.put_version(hash, value)?;
                }
            }
        }
        for (ids, order) in moves.iter().zip(&next.orders) {
            self.put_version(&order.before, &json!(ids.before))?;
            self.put_version(&order.after, &json!(ids.after))?;
        }
        self.save(&next)?;
        self.entries.push(next);
        self.prune()
    }
}

impl History {
    /// Starts at the workspace as it is now.
    pub(crate) fn open(&mut self, path: &Path, directory: PathBuf) {
        if self.path != path {
            self.store = None;
            self.path = path.to_path_buf();
        }
        self.directory = directory;
        self.base = workspace::shared_workspace(path).ok();
    }

    fn store(&mut self) -> Result<&mut Store, String> {
        if self.store.is_none() {
            self.store = Some(Store::open(&self.directory, &self.path)?);
        }
        self.store
            .as_mut()
            .ok_or_else(|| "The change history is unavailable.".to_string())
    }

    /// Writes to the history; after an error it is read again from storage.
    fn write(
        &mut self,
        write: impl FnOnce(&mut Store) -> Result<(), String>,
    ) -> Result<(), String> {
        let written = self.store()?.transaction(write);
        if written.is_err() {
            self.store = None;
        }
        written
    }

    /// Takes over a save that is not an edit of this computer's operator.
    pub(crate) fn skip(&mut self, path: &Path) {
        if self.path == path {
            self.base = workspace::shared_workspace(path).ok();
        }
    }

    pub(crate) fn record(&mut self, path: &Path) {
        if self.path != path {
            return;
        }
        let next = workspace::shared_workspace(path).ok();
        let previous = std::mem::replace(&mut self.base, next);
        let (Some(before), Some(after)) = (previous, &self.base) else {
            return;
        };
        let (edits, moves) = diff(&before, after);
        if edits.is_empty() && moves.is_empty() {
            return;
        }
        // The content itself is saved: a history that cannot be written must not fail the save.
        if let Err(error) = self.write(|store| store.push(edits, moves)) {
            eprintln!("Could not record a change for Undo: {error}");
        }
    }
}

/// The key of a record's list and its id.
type RecordKey = (String, Option<String>);

/// The records of a document by key and id, without copying them.
struct Index<'a> {
    document: &'a WorkspaceDocument,
    records: HashMap<&'static str, HashMap<&'a str, &'a Value>>,
    /// Many changes can touch the same record.
    hashes: RefCell<HashMap<RecordKey, Option<String>>>,
}

impl<'a> Index<'a> {
    fn new(document: &'a WorkspaceDocument) -> Self {
        let records = KEYS
            .into_iter()
            .map(|key| {
                let records = document
                    .records(key)
                    .into_iter()
                    .flatten()
                    .filter_map(|record| Some((record["id"].as_str()?, record)))
                    .collect();
                (key, records)
            })
            .collect();
        Self {
            document,
            records,
            hashes: RefCell::default(),
        }
    }

    fn get(&self, change: &Change) -> Option<&'a Value> {
        match &change.id {
            Some(id) => self
                .records
                .get(change.key.as_str())?
                .get(id.as_str())
                .copied(),
            None => self.document.get(&change.key),
        }
    }

    fn holds(&self, change: &Change, version: Option<&str>) -> bool {
        self.hashes
            .borrow_mut()
            .entry((change.key.clone(), change.id.clone()))
            .or_insert_with(|| self.get(change).map(hash))
            .as_deref()
            == version
    }
}

/// Why this change cannot be taken back on its own now.
fn blocked(entry: &Entry, undo: bool, current: &Index) -> Option<&'static str> {
    let changed = entry
        .changes
        .iter()
        .any(|change| !current.holds(change, change.sides(undo).0))
        || entry
            .orders
            .iter()
            .filter(|order| order.moved)
            .any(|order| {
                let ids: Vec<_> = current
                    .document
                    .records(&order.key)
                    .into_iter()
                    .flatten()
                    .map(|record| &record["id"])
                    .collect();
                hash(&json!(ids)) != order.sides(undo).0
            });
    if changed {
        return Some("changed");
    }
    // Deleting media can move its file to the trash.
    let missing = entry.changes.iter().any(|change| {
        change.sides(undo).0.is_none()
            && change
                .file
                .as_ref()
                .is_some_and(|file| file.is_absolute() && !file.exists())
    });
    missing.then_some("missing")
}

/// Whether the value names one of `ids`, also as the theme in `theme::layout`.
fn mentions(value: &Value, ids: &HashSet<&str>) -> bool {
    match value {
        Value::String(text) => {
            ids.contains(text.as_str())
                || text
                    .split_once("::")
                    .is_some_and(|(theme, _)| ids.contains(theme))
        }
        Value::Array(values) => values.iter().any(|value| mentions(value, ids)),
        Value::Object(fields) => fields.values().any(|value| mentions(value, ids)),
        _ => false,
    }
}

/// Whether other changes use what this one removes, or removed what this one brings back.
fn dependent(store: &Store, index: usize, undo: bool, current: &Index) -> Result<bool, String> {
    let entries = &store.entries;
    let entry = &entries[index];
    let own: HashSet<_> = entry
        .changes
        .iter()
        .map(|change| (&change.key, &change.id))
        .collect();
    let others: Vec<&Change> = entries
        .iter()
        .enumerate()
        .filter(|(other, _)| *other != index)
        .flat_map(|(_, entry)| &entry.changes)
        .filter(|change| !own.contains(&(&change.key, &change.id)))
        .collect();
    let removed: HashSet<&str> = entry
        .changes
        .iter()
        .filter(|change| change.sides(undo).1.is_none())
        .filter_map(|change| change.id.as_deref())
        .collect();
    let gone: HashSet<&str> = others
        .iter()
        .filter(|change| current.get(change).is_none())
        .filter_map(|change| change.id.as_deref())
        .collect();
    if !removed.is_empty()
        && others
            .iter()
            .filter_map(|change| current.get(change))
            .any(|value| mentions(value, &removed))
    {
        return Ok(true);
    }
    if !gone.is_empty() {
        for change in &entry.changes {
            if let Some(version) = change.sides(undo).1 {
                if mentions(&store.version(version)?, &gone) {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

/// The workspace with this change taken back or done again.
fn applied(
    store: &Store,
    entry: &Entry,
    undo: bool,
    document: &WorkspaceDocument,
) -> Result<WorkspaceDocument, String> {
    let mut next = document.clone();
    let keys: HashSet<&str> = entry
        .changes
        .iter()
        .map(|change| change.key.as_str())
        .chain(entry.orders.iter().map(|order| order.key.as_str()))
        .collect();
    for name in keys {
        let changes = entry.changes.iter().filter(|change| change.key == name);
        if let Some(whole) = changes.clone().find(|change| change.id.is_none()) {
            match whole.sides(undo).1 {
                Some(version) => next.set_key(name, store.version(version)?)?,
                None => {
                    next.fields_mut().shift_remove(name);
                }
            }
            continue;
        }
        let mut list = records(document, name)
            .ok_or_else(|| format!("Workspace {name} can no longer be undone."))?;
        let ids = |version: &str| {
            serde_json::from_value::<Vec<String>>(store.version(version)?)
                .map_err(|error| error.to_string())
        };
        let (from, order) = match entry.orders.iter().find(|order| order.key == name) {
            Some(order) => {
                let (from, to) = order.sides(undo);
                (Some(ids(from)?), ids(to)?)
            }
            None => (None, Vec::new()),
        };
        let exact = from.is_some_and(|from| list.iter().map(|(id, _)| id).eq(from.iter()));
        let mut targets: HashMap<&str, Option<Arc<Value>>> = HashMap::new();
        for change in changes {
            if let Some(id) = &change.id {
                let target = change
                    .sides(undo)
                    .1
                    .map(|version| store.version(version).map(Arc::new))
                    .transpose()?;
                targets.insert(id, target);
            }
        }
        list.retain_mut(|(id, value)| match targets.remove(id.as_str()) {
            Some(Some(target)) => {
                *value = target;
                true
            }
            Some(None) => false,
            None => true,
        });
        for (at, id) in order.iter().enumerate() {
            if let Some(Some(value)) = targets.remove(id.as_str()) {
                let position = order[..at]
                    .iter()
                    .rev()
                    .find_map(|before| list.iter().position(|(id, _)| id == before))
                    .map_or(0, |index| index + 1);
                list.insert(position, (id.clone(), value));
            }
        }
        if exact {
            let positions: HashMap<&str, usize> = order
                .iter()
                .enumerate()
                .map(|(index, id)| (id.as_str(), index))
                .collect();
            list.sort_by_key(|(id, _)| positions.get(id.as_str()).copied());
        }
        let values = list.into_iter().map(|(_, value)| value);
        if is_record_key(name) {
            next.set_collection(name, values.collect());
        } else {
            next.set_key(name, values.map(|value| (*value).clone()).collect())?;
        }
    }
    // A changed theme refreshes the presentations only when their list was touched as well.
    next.presentations_mut();
    Ok(next)
}

fn name(record: &Value) -> Option<&str> {
    ["title", "name", "label"]
        .into_iter()
        .find_map(|key| record[key].as_str().filter(|name| !name.is_empty()))
}

/// What the History window shows: the kind and name of the content, and what happened to it.
fn describe(edits: &[Edit], moves: &[Move]) -> Value {
    let action = |change: &Edit| match (&change.before, &change.after) {
        (None, _) => "added",
        (_, None) => "removed",
        _ => "changed",
    };
    // The edits are in the order of `KEYS`, and the first of equal ones counts.
    let Some(main) = edits
        .iter()
        .min_by_key(|change| action(change) == "changed")
    else {
        let key = moves.first().map(|order| order.key);
        return json!({ "key": key, "action": "moved", "count": 0 });
    };
    let count = edits
        .iter()
        .filter(|change| change.key == main.key && action(change) == action(main))
        .count();
    let mut described = json!({
        "key": main.key,
        "action": action(main),
        "name": main.after.as_ref().or(main.before.as_ref()).and_then(|record| name(record)),
        "count": count,
    });
    if let (1, Some(before), Some(after)) = (count, &main.before, &main.after) {
        if name(before) != name(after) {
            described["renamed"] = json!(name(before));
        }
        if let (Some((kind, old)), Some((_, new))) = (children(before), children(after)) {
            let old_ids: Vec<_> = old.iter().filter_map(child_id).collect();
            let new_ids: Vec<_> = new.iter().filter_map(child_id).collect();
            let known: HashMap<_, _> = old
                .iter()
                .filter_map(|child| Some((child_id(child)?, child)))
                .collect();
            let changed: Vec<usize> = new
                .iter()
                .enumerate()
                .filter(|(_, child)| {
                    child_id(child)
                        .and_then(|id| known.get(id))
                        .is_some_and(|old| old != child)
                })
                .map(|(index, _)| index + 1)
                .collect();
            let missing = |ids: &[&str], from: &[&str]| {
                let from: HashSet<_> = from.iter().collect();
                ids.iter().filter(|id| !from.contains(id)).count()
            };
            let (added, removed) = (missing(&new_ids, &old_ids), missing(&old_ids, &new_ids));
            described["slides"] = json!(kind == "slides" && main.key == "library");
            described["added"] = json!(added);
            described["removed"] = json!(removed);
            described["moved"] = json!(added + removed == 0 && old_ids != new_ids);
            described["changed"] = json!(changed);
        }
    }
    described
}

pub(crate) fn list(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let path = active_workspace(state, argument(args, 0)?)?;
    // Comparing the changes with the workspace can take a while; saves go on meanwhile.
    let (document, entries) = {
        let mut io = lock_workspace_io(state)?;
        io.require_active(&path)?;
        (
            workspace::shared_workspace(&path)?,
            io.history.store()?.entries.clone(),
        )
    };
    let current = Index::new(&document);
    let entries: Vec<Value> = entries
        .into_iter()
        .rev()
        .map(|mut entry| {
            let undone = entry.undone.is_some();
            let blocked = blocked(&entry, !undone, &current);
            let mut shown = entry.summary.take();
            shown["id"] = json!(entry.id);
            shown["at"] = json!(DateTime::<Utc>::from_timestamp_millis(entry.at)
                .map(|at| at.with_timezone(&Local).to_rfc3339()));
            shown["undone"] = json!(undone);
            shown["blocked"] = json!(blocked);
            shown
        })
        .collect();
    Ok(json!({ "entries": entries }))
}

/// Takes one change back (`undo`) or does it again. Without an id this is the last one since the app started that
/// can be.
pub(crate) fn change(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let path = active_workspace(state, argument(args, 0)?)?;
    let undo = argument(args, 1)?
        .as_bool()
        .ok_or("A history change needs a direction.")?;
    let id = match argument(args, 2)? {
        Value::Null => None,
        id => Some(id.as_i64().ok_or("A history change id must be a number.")?),
    };
    let mut io = lock_workspace_io(state)?;
    io.require_active(&path)?;
    let before = workspace::shared_workspace(&path)?;
    let current = Index::new(&before);
    let started = io.history.started;
    let store = io.history.store()?;
    let entries = &store.entries;
    let fits = |entry: &Entry| entry.undone.is_none() == undo;
    let found = match id {
        Some(id) => entries
            .iter()
            .position(|entry| entry.id == id && fits(entry)),
        None => (0..entries.len())
            .filter(|index| {
                let entry = &entries[*index];
                fits(entry) && entry.undone.unwrap_or(entry.at) >= started
            })
            .filter(|index| blocked(&entries[*index], undo, &current).is_none())
            .max_by_key(|index| (entries[*index].undone, *index)),
    };
    let reason = match found {
        None => Some("empty"),
        Some(index) => match blocked(&entries[index], undo, &current) {
            None => dependent(store, index, undo, &current)?.then_some("dependent"),
            reason => reason,
        },
    };
    let (Some(index), None) = (found, reason) else {
        return Ok(json!({ "changed": false, "blocked": reason, "revision": io.revision(&path) }));
    };
    let next = applied(store, &entries[index], undo, &before)?;
    let tickers = (next["tickers"] != before["tickers"])
        .then(|| native_ticker::validate_collection(&next["tickers"]))
        .transpose()?;
    drop(current);
    let saved = workspace::save_read_document(&path, next, &json!({}))?;
    if let Some(tickers) = tickers {
        native_ticker::runtime()
            .lock()
            .map_err(|_| "Ticker service is unavailable.")?
            .reconcile(&path, &tickers);
    }
    let revision = io.advance_revision_unrecorded(&path);
    let mut summary = Value::Null;
    let marked = io.history.write(|store| {
        let mut entry = store.entries[index].clone();
        entry.undone = undo.then(|| store.undo_time());
        // A save can normalize what it stores; the way back starts from what is stored.
        let current = Index::new(&saved);
        for change in &mut entry.changes {
            if current.holds(change, change.sides(undo).1) {
                continue;
            }
            let stored = current.get(change);
            let version = stored.map(hash);
            if let (Some(hash), Some(stored)) = (&version, stored) {
                store.put_version(hash, stored)?;
            }
            if undo {
                change.before = version;
            } else {
                change.after = version;
            }
        }
        store.save(&entry)?;
        summary = entry.summary.clone();
        store.entries[index] = entry;
        Ok(())
    });
    if let Err(error) = marked {
        eprintln!("Could not record an undone change: {error}");
    }
    let mut response = json!({ "changed": true, "entry": summary, "revision": revision });
    answer_workspace(&mut response, Some(before), true, &saved);
    drop(io);
    super::remote_controls::prime_workspace_cache(&path, revision)?;
    Ok(response)
}
