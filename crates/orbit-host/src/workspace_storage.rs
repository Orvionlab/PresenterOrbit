use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use rusqlite::{params, Connection, OpenFlags, Transaction, TransactionBehavior};
use serde_json::{Map, Value};

const APPLICATION_ID: u32 = 0x4f524254;
const COLLECTIONS: [(&str, &str); 6] = [
    ("libraries", "libraries"),
    ("library", "presentations"),
    ("playlist", "playlists"),
    ("themes", "themes"),
    ("stageLayouts", "stage_layouts"),
    ("media", "media"),
];

const SCHEMA: &str = "
CREATE TABLE workspace_metadata (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    payload TEXT NOT NULL CHECK(json_valid(payload))
);
CREATE TABLE routing_commit (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    token TEXT NOT NULL
);
CREATE TABLE presentations (
    id TEXT PRIMARY KEY NOT NULL,
    position INTEGER NOT NULL,
    payload TEXT NOT NULL CHECK(json_valid(payload))
);
CREATE TABLE playlists (
    id TEXT PRIMARY KEY NOT NULL,
    position INTEGER NOT NULL,
    payload TEXT NOT NULL CHECK(json_valid(payload))
);
CREATE TABLE themes (
    id TEXT PRIMARY KEY NOT NULL,
    position INTEGER NOT NULL,
    payload TEXT NOT NULL CHECK(json_valid(payload))
);
CREATE TABLE libraries (
    id TEXT PRIMARY KEY NOT NULL,
    position INTEGER NOT NULL,
    payload TEXT NOT NULL CHECK(json_valid(payload))
);
CREATE TABLE stage_layouts (
    id TEXT PRIMARY KEY NOT NULL,
    position INTEGER NOT NULL,
    payload TEXT NOT NULL CHECK(json_valid(payload))
);
CREATE TABLE media (
    id TEXT PRIMARY KEY NOT NULL,
    position INTEGER NOT NULL,
    payload TEXT NOT NULL CHECK(json_valid(payload))
);
";

fn error(error: rusqlite::Error) -> String {
    format!("Workspace database: {error}")
}

pub(super) fn open(path: &Path, write: bool) -> Result<Connection, String> {
    // The UI's reads must be able to recover a hot rollback journal after interruption.
    let connection =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(error)?;
    let format: u32 = connection
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .map_err(error)?;
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(error)?;
    if format != APPLICATION_ID || u64::try_from(version).ok() != Some(super::WORKSPACE_VERSION) {
        return Err(format!(
            "Unsupported Presenter Orbit workspace database ({})",
            path.display()
        ));
    }
    if write {
        connection
            .pragma_update(None, "synchronous", "FULL")
            .map_err(error)?;
    }
    Ok(connection)
}

pub(super) fn create(path: &Path, document: &Value) -> Result<(), String> {
    let mut connection = Connection::open(path).map_err(error)?;
    connection
        .execute_batch("PRAGMA journal_mode = DELETE; PRAGMA synchronous = FULL;")
        .map_err(error)?;
    let transaction = begin(&mut connection)?;
    transaction.execute_batch(SCHEMA).map_err(error)?;
    transaction
        .pragma_update(None, "application_id", APPLICATION_ID)
        .map_err(error)?;
    transaction
        .pragma_update(None, "user_version", super::WORKSPACE_VERSION as i64)
        .map_err(error)?;
    write(&transaction, document, |_| None, &Value::Null)?;
    commit(transaction)
}

pub(super) fn read(path: &Path) -> Result<Value, String> {
    let mut connection = open(path, false)?;
    let transaction = connection.transaction().map_err(error)?;
    let document = read_document(&transaction)?;
    commit(transaction)?;
    Ok(document)
}

pub(super) fn export_snapshot(path: &Path) -> Result<(Value, HashMap<String, String>), String> {
    let mut connection = open(path, false)?;
    let transaction = connection.transaction().map_err(error)?;
    let document = read_document(&transaction)?;
    let ids = read_record_ids(&transaction)?;
    commit(transaction)?;
    Ok((document, ids))
}

// JSON parsing grows containers incrementally. Size each long-lived record to its actual
// contents while only one row is in flight. Ordered maps have no shrink_to_fit method.
fn compact_record(value: &mut Value) {
    match value {
        Value::Array(values) => {
            values.shrink_to_fit();
            values.iter_mut().for_each(compact_record);
        }
        Value::Object(fields) => {
            *fields = std::mem::take(fields).into_iter().collect();
            fields.values_mut().for_each(compact_record);
        }
        _ => {}
    }
}

/// Parses records on worker threads while this thread keeps reading rows. The bounded queues keep only a few
/// unparsed rows in memory, and the results come back in row order with the first failing row's error.
fn parse_records(
    field: &str,
    rows: impl Iterator<Item = Result<(String, String), String>>,
) -> Result<Vec<Value>, String> {
    let workers = std::thread::available_parallelism().map_or(1, |count| count.get().clamp(1, 8));
    std::thread::scope(|scope| {
        let (senders, handles): (Vec<_>, Vec<_>) = (0..workers)
            .map(|_| {
                let (sender, receiver) =
                    std::sync::mpsc::sync_channel::<(usize, String, String)>(4);
                let handle = scope.spawn(move || {
                    receiver
                        .into_iter()
                        .map(|(index, id, payload)| {
                            let parsed = serde_json::from_str::<Value>(&payload)
                                .map_err(|error| error.to_string())
                                .and_then(|mut value| {
                                    if value.get("id").and_then(Value::as_str) != Some(id.as_str())
                                    {
                                        return Err(format!(
                                            "Workspace {field} record '{id}' has a mismatched ID."
                                        ));
                                    }
                                    compact_record(&mut value);
                                    Ok(value)
                                });
                            (index, parsed)
                        })
                        .collect::<Vec<_>>()
                });
                (sender, handle)
            })
            .unzip();
        let mut count = 0;
        let mut fetch_error = None;
        for (index, row) in rows.enumerate() {
            match row {
                Ok((id, payload)) => {
                    count = index + 1;
                    if senders[index % workers].send((index, id, payload)).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    fetch_error = Some(error);
                    break;
                }
            }
        }
        drop(senders);
        let mut values: Vec<Option<Result<Value, String>>> = (0..count).map(|_| None).collect();
        for handle in handles {
            for (index, parsed) in handle
                .join()
                .map_err(|_| "A workspace record parser failed.")?
            {
                values[index] = Some(parsed);
            }
        }
        let mut records = Vec::with_capacity(count);
        for parsed in values {
            records.push(parsed.ok_or("A workspace record was not parsed.")??);
        }
        match fetch_error {
            Some(error) => Err(error),
            None => Ok(records),
        }
    })
}

fn read_document(transaction: &Connection) -> Result<Value, String> {
    let metadata: String = transaction
        .query_row(
            "SELECT payload FROM workspace_metadata WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(error)?;
    let mut document: Map<String, Value> =
        serde_json::from_str(&metadata).map_err(|error| error.to_string())?;
    for (field, table) in COLLECTIONS {
        let mut statement = transaction
            .prepare(&format!(
                "SELECT id, payload FROM {table} ORDER BY position, id"
            ))
            .map_err(error)?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(error)?;
        let values = parse_records(field, rows.map(|row| row.map_err(error)))?;
        if field == "media" {
            document
                .get_mut("mediaIndex")
                .and_then(Value::as_object_mut)
                .ok_or("Workspace media index is required.")?
                .insert(field.into(), Value::Array(values));
        } else {
            document.insert(field.into(), Value::Array(values));
        }
    }
    Ok(Value::Object(document))
}

pub(super) fn begin(connection: &mut Connection) -> Result<Transaction<'_>, String> {
    connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(error)
}

pub(super) fn commit(transaction: Transaction<'_>) -> Result<(), String> {
    transaction.commit().map_err(error)
}

pub(super) fn write_routing_commit(
    transaction: &Transaction<'_>,
    token: &str,
) -> Result<(), String> {
    transaction
        .execute(
            "INSERT INTO routing_commit(id, token) VALUES (1, ?1)
         ON CONFLICT(id) DO UPDATE SET token = excluded.token",
            [token],
        )
        .map_err(error)?;
    Ok(())
}

pub(super) fn has_routing_commit(path: &Path, token: &str) -> Result<bool, String> {
    let connection = open(path, false)?;
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM routing_commit WHERE id = 1 AND token = ?1)",
            [token],
            |row| row.get(0),
        )
        .map_err(error)
}

pub(super) fn write<'a>(
    transaction: &Transaction<'_>,
    document: &Value,
    record_snapshots: impl Fn(&str) -> Option<Snapshot<'a>>,
    identities: &Value,
) -> Result<(), String> {
    index_records(transaction, document, &record_snapshots, identities)?;
    let document = document.as_object().ok_or("Workspace must be an object.")?;
    let media_index = document
        .get("mediaIndex")
        .and_then(Value::as_object)
        .ok_or("Workspace media index is required.")?;
    let mut metadata: Map<_, _> = document
        .iter()
        .filter(|(key, _)| {
            key.as_str() != "mediaIndex" && !COLLECTIONS.iter().any(|(field, _)| field == key)
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    metadata.insert(
        "mediaIndex".into(),
        Value::Object(
            media_index
                .iter()
                .filter(|(key, _)| key.as_str() != "media")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        ),
    );
    for (field, table) in COLLECTIONS {
        let values = if field == "media" {
            media_index.get(field)
        } else {
            document.get(field)
        }
        .and_then(Value::as_array)
        .ok_or_else(|| format!("Workspace {field} must be an array."))?;
        let snapshots = record_snapshots(field);
        write_table(transaction, field, table, values, snapshots.as_ref())?;
    }
    transaction
        .execute(
            "INSERT INTO workspace_metadata(id, payload) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET payload = excluded.payload
             WHERE payload != excluded.payload",
            [Value::Object(metadata).to_string()],
        )
        .map_err(error)?;
    Ok(())
}

fn write_table(
    tx: &Transaction<'_>,
    field: &str,
    table: &str,
    values: &[Value],
    snapshots: Option<&Snapshot<'_>>,
) -> Result<(), String> {
    if snapshots.is_some_and(Snapshot::same) {
        return Ok(());
    }
    let mut get = tx
        .prepare(&format!("SELECT id, position FROM {table}"))
        .map_err(error)?;
    let old_positions = get
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(error)?
        .collect::<Result<HashMap<_, _>, _>>()
        .map_err(error)?;
    let unchanged = Unchanged::new(snapshots);
    let mut move_row = tx
        .prepare(&format!("UPDATE {table} SET position = ?2 WHERE id = ?1"))
        .map_err(error)?;
    let mut put = tx
        .prepare(&format!(
            "INSERT INTO {table}(id, position, payload) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET position = excluded.position, payload = excluded.payload
             WHERE position != excluded.position OR payload != excluded.payload"
        ))
        .map_err(error)?;
    let order = values
        .iter()
        .map(|value| {
            value
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| format!("Workspace {field} record requires an ID."))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let positions = stored_positions(&order, &old_positions);
    let mut ids = HashSet::new();
    for (index, ((value, id), position)) in values.iter().zip(&order).zip(positions).enumerate() {
        if !ids.insert(*id) {
            return Err(format!("Workspace {field} has duplicate ID '{id}'."));
        }
        if unchanged.at(id, index) {
            let stored = old_positions.get(*id).ok_or_else(|| {
                format!("Workspace {field} record '{id}' is missing from storage.")
            })?;
            if *stored != position {
                move_row.execute(params![id, position]).map_err(error)?;
            }
            continue;
        }
        put.execute(params![id, position, value.to_string()])
            .map_err(error)?;
    }
    let mut delete = tx
        .prepare(&format!("DELETE FROM {table} WHERE id = ?1"))
        .map_err(error)?;
    for id in old_positions.keys().filter(|id| !ids.contains(id.as_str())) {
        delete.execute([id]).map_err(error)?;
    }
    Ok(())
}

/// The stored position of each record of `order`. A record keeps its stored position while the positions stay
/// increasing, so removing or appending records moves no other record. Positions need not be contiguous: readers
/// sort by them.
fn stored_positions(order: &[&str], stored: &HashMap<String, i64>) -> Vec<i64> {
    let mut last = -1;
    order
        .iter()
        .map(|id| {
            last = stored
                .get(*id)
                .copied()
                .filter(|position| *position > last)
                .unwrap_or(last + 1);
            last
        })
        .collect()
}

/// Writes only the media index: the media table, the index metadata and their record index.
pub(super) fn write_media_index(
    tx: &Transaction<'_>,
    before: &Value,
    after: &Value,
) -> Result<(), String> {
    fn records<'a>(index: &'a Value, key: &str) -> Result<&'a [Value], String> {
        index[key]
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| format!("Workspace media index {key} must be an array."))
    }
    let (media, libraries) = (records(after, "media")?, records(after, "libraries")?);
    let snapshot = Snapshot {
        before: records(before, "media")?.iter().collect(),
        after: media.iter().collect(),
    };
    write_table(tx, "media", "media", media, Some(&snapshot))?;
    let index = after
        .as_object()
        .ok_or("Workspace media index must be an object.")?;
    // Keep the slot for swap removal so the serialized key order stays unchanged.
    let mut metadata: Map<_, _> = index
        .iter()
        .map(|(key, value)| {
            let value = if key == "media" {
                Value::Null
            } else {
                value.clone()
            };
            (key.clone(), value)
        })
        .collect();
    metadata.remove("media");
    tx.execute(
        "UPDATE workspace_metadata SET payload = json_set(payload, '$.mediaIndex', json(?1)) WHERE id = 1",
        [Value::Object(metadata).to_string()],
    )
    .map_err(error)?;
    if !ensure_record_index(tx)? {
        return Err("The workspace record index is missing.".into());
    }
    index_field(
        tx,
        "media",
        media,
        &Value::Null,
        true,
        &Value::Null,
        Some(&snapshot),
    )?;
    index_field(
        tx,
        "mediaLibraries",
        libraries,
        &Value::Null,
        true,
        &Value::Null,
        None,
    )
}

/// A collection's runtime records before and after a save, by position.
pub(super) struct Snapshot<'a> {
    pub before: Vec<&'a Value>,
    pub after: Vec<&'a Value>,
}

impl Snapshot<'_> {
    fn same(&self) -> bool {
        self.before.len() == self.after.len()
            && self
                .before
                .iter()
                .zip(&self.after)
                .all(|(before, after)| crate::workspace_document::same(before, after))
    }
}

struct Unchanged<'a, 'b> {
    before: HashMap<&'a str, &'a Value>,
    after: &'b [&'a Value],
}

impl<'a, 'b> Unchanged<'a, 'b> {
    fn new(snapshots: Option<&'b Snapshot<'a>>) -> Self {
        let Some(Snapshot { before, after }) = snapshots else {
            return Self {
                before: HashMap::new(),
                after: &[],
            };
        };
        let after = after.as_slice();
        Self {
            before: before
                .iter()
                .filter_map(|record| Some((record["id"].as_str()?, *record)))
                .collect(),
            after,
        }
    }

    /// Whether the record `id` saved at `position` did not change. Its stored form is then unchanged too, and the
    /// value to save may hold only its id.
    fn at(&self, id: &str, position: usize) -> bool {
        self.after.get(position).is_some_and(|after| {
            after["id"] == id
                && self
                    .before
                    .get(id)
                    .is_some_and(|before| crate::workspace_document::same(before, after))
        })
    }
}

const SAVE_RECORD: &str = "INSERT INTO workspace_records(collection,local_id,uuid,revision,position,content_hash,payload)
        VALUES(?1,?2,?3,1,?4,?5,?6)
        ON CONFLICT(collection,local_id) DO UPDATE SET revision=revision+1, position=excluded.position,
            payload=excluded.payload,content_hash=excluded.content_hash,updated_at=CURRENT_TIMESTAMP
        WHERE payload IS NULL OR position!=excluded.position OR content_hash!=excluded.content_hash";

/// Writes one presentation in its current position, the changed metadata keys and its record index entry.
pub(super) fn write_presentation(
    tx: &Transaction<'_>,
    stored: &Value,
    metadata: &Map<String, Value>,
) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let id = stored["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("Workspace library record requires an ID.")?;
    let payload = stored.to_string();
    let position: i64 = tx
        .query_row(
            "SELECT position FROM presentations WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .map_err(|_| format!("Presentation '{id}' is not stored."))?;
    tx.execute(
        "UPDATE presentations SET payload = ?2 WHERE id = ?1",
        params![id, payload],
    )
    .map_err(error)?;
    for (key, value) in metadata {
        tx.execute(
            "UPDATE workspace_metadata SET payload = json_set(payload, ?1, json(?2)) WHERE id = 1",
            params![format!("$.\"{key}\""), value.to_string()],
        )
        .map_err(error)?;
    }
    if !ensure_record_index(tx)? {
        return Err("The workspace record index is missing.".into());
    }
    tx.execute(
        SAVE_RECORD,
        params![
            "library",
            id,
            uuid::Uuid::new_v4().to_string(),
            position,
            format!("{:x}", Sha256::digest(payload.as_bytes())),
            payload
        ],
    )
    .map_err(error)?;
    Ok(())
}

pub(super) fn media_index(transaction: &Transaction<'_>) -> Result<Value, String> {
    let payload: String = transaction
        .query_row(
            "SELECT json_extract(payload, '$.mediaIndex') FROM workspace_metadata WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(error)?;
    let mut index: Map<String, Value> =
        serde_json::from_str(&payload).map_err(|error| error.to_string())?;
    let mut statement = transaction
        .prepare("SELECT payload FROM media ORDER BY position, id")
        .map_err(error)?;
    let payloads = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(error)?;
    let mut records = Vec::new();
    for payload in payloads {
        records.push(
            serde_json::from_str(&payload.map_err(error)?).map_err(|error| error.to_string())?,
        );
    }
    index.insert("media".into(), Value::Array(records));
    Ok(Value::Object(index))
}

pub(super) fn duplicate(source: &Path, target: &Path, id: &str) -> Result<(), String> {
    let source = open(source, false)?;
    let target_text = target
        .to_str()
        .ok_or("Workspace database path must be valid UTF-8.")?;
    source
        .execute("VACUUM INTO ?1", [target_text])
        .map_err(error)?;
    let mut target = open(target, true)?;
    let transaction = begin(&mut target)?;
    transaction
        .execute(
            "UPDATE workspace_metadata SET payload = json_set(payload, '$.id', ?1) WHERE id = 1",
            [id],
        )
        .map_err(error)?;
    transaction
        .execute("DELETE FROM routing_commit", [])
        .map_err(error)?;
    commit(transaction)
}

// Keep the strict v1 document readable while indexing independently editable records.
// Both the index and its change log commit in the same transaction as the document.
fn index_records<'a>(
    tx: &Transaction<'_>,
    document: &Value,
    snapshots: &impl Fn(&str) -> Option<Snapshot<'a>>,
    identities: &Value,
) -> Result<(), String> {
    let initialized = ensure_record_index(tx)?;
    for field in [
        "libraries",
        "library",
        "playlist",
        "themes",
        "stageLayouts",
        "media",
        "mediaLibraries",
        "props",
        "propFolders",
        "macros",
        "macroCollections",
        "messages",
        "countdownTimers",
        "masks",
        "audienceLooks",
        "mediaEffectPresets",
        "transitionPresets",
        "clearGroups",
    ] {
        if initialized
            && field != "mediaLibraries"
            && snapshots(field).is_some_and(|snapshot| snapshot.same())
        {
            continue;
        }
        let values = match field {
            "media" => &document["mediaIndex"]["media"],
            "mediaLibraries" => &document["mediaIndex"]["libraries"],
            _ => &document[field],
        }
        .as_array()
        .ok_or_else(|| format!("Workspace {field} must be an array."))?;
        let snapshots = snapshots(field).filter(|_| field != "mediaLibraries");
        index_field(
            tx,
            field,
            values,
            identities,
            initialized,
            document,
            snapshots.as_ref(),
        )?;
    }
    Ok(())
}

/// Whether `field` is stored in its own table rather than in the metadata payload.
pub(super) fn is_record_table(field: &str) -> bool {
    field != "media"
        && COLLECTIONS
            .iter()
            .any(|(collection, _)| *collection == field)
}

/// Whether the record index exists and is populated, so a save indexes only changed collections.
pub(super) fn record_index_ready(tx: &Transaction<'_>) -> Result<bool, String> {
    ensure_record_index(tx)
}

/// Creates the record index tables if needed and tells whether the index was already populated.
fn ensure_record_index(tx: &Transaction<'_>) -> Result<bool, String> {
    tx.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS workspace_records (
            collection TEXT NOT NULL, local_id TEXT NOT NULL, uuid TEXT UNIQUE NOT NULL,
            revision INTEGER NOT NULL, position INTEGER NOT NULL,
            content_hash TEXT NOT NULL, payload TEXT CHECK(json_valid(payload) OR payload IS NULL),
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY(collection, local_id)
        );
        CREATE TABLE IF NOT EXISTS change_log (
            sequence INTEGER PRIMARY KEY, uuid TEXT NOT NULL, revision INTEGER NOT NULL,
            operation TEXT NOT NULL, changed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(uuid, revision)
        );
        CREATE TRIGGER IF NOT EXISTS record_added AFTER INSERT ON workspace_records BEGIN
            INSERT INTO change_log(uuid,revision,operation) VALUES(NEW.uuid,NEW.revision,'create');
        END;
        CREATE TRIGGER IF NOT EXISTS record_changed AFTER UPDATE ON workspace_records BEGIN
            INSERT INTO change_log(uuid,revision,operation) VALUES(NEW.uuid,NEW.revision,
                CASE WHEN NEW.payload IS NULL THEN 'delete' ELSE 'update' END);
        END;
    ",
    )
    .map_err(error)?;
    tx.query_row("SELECT EXISTS(SELECT 1 FROM change_log)", [], |r| r.get(0))
        .map_err(error)
}

fn index_field(
    tx: &Transaction<'_>,
    field: &str,
    values: &[Value],
    identities: &Value,
    initialized: bool,
    document: &Value,
    snapshots: Option<&Snapshot<'_>>,
) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let mut existing = tx
        .prepare(
            "SELECT local_id, position FROM workspace_records WHERE collection=? AND payload IS NOT NULL",
        )
        .map_err(error)?;
    let mut save = tx.prepare(SAVE_RECORD).map_err(error)?;
    let mut remove = tx.prepare("UPDATE workspace_records SET payload=NULL,revision=revision+1,updated_at=CURRENT_TIMESTAMP WHERE collection=? AND local_id=?").map_err(error)?;
    // What SAVE_RECORD does for a record whose payload did not change, without serializing and hashing it.
    let mut move_record = tx
        .prepare(
            "UPDATE workspace_records SET revision=revision+1,position=?3,updated_at=CURRENT_TIMESTAMP
             WHERE collection=?1 AND local_id=?2 AND payload IS NOT NULL AND position!=?3",
        )
        .map_err(error)?;
    let unchanged = Unchanged::new(snapshots.filter(|_| initialized));
    let mut old = existing
        .query_map([field], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(error)?
        .collect::<Result<HashMap<_, _>, _>>()
        .map_err(error)?;
    let order = values
        .iter()
        .map(|value| {
            if field == "propFolders" {
                value
            } else {
                &value["id"]
            }
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| format!("Missing {field} identity."))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let positions = stored_positions(&order, &old);
    let mut seen = HashSet::new();
    for (index, ((value, id), position)) in values.iter().zip(order).zip(positions).enumerate() {
        if !seen.insert(id) {
            return Err(format!("Duplicate {field} identity '{id}'."));
        }
        let indexed = old.remove(id);
        if unchanged.at(id, index) {
            let Some(stored) = indexed else {
                return Err(format!("The record index has no {field} record '{id}'."));
            };
            if stored != position {
                move_record
                    .execute(params![field, id, position])
                    .map_err(error)?;
            }
            continue;
        }
        let payload = value.to_string();
        let hash = format!("{:x}", Sha256::digest(payload.as_bytes()));
        save.execute(params![
            field,
            id,
            match identities.get(record_key(field, id)) {
                Some(value) => uuid::Uuid::parse_str(value.as_str().ok_or("Invalid record UUID.")?)
                    .map_err(|e| e.to_string())?,
                None if !initialized => initial_uuid(document, field, id)?,
                None => uuid::Uuid::new_v4(),
            }
            .to_string(),
            position,
            hash,
            payload
        ])
        .map_err(error)?;
    }
    for id in old.into_keys() {
        remove.execute(params![field, id]).map_err(error)?;
    }
    Ok(())
}

pub(crate) fn record_key(field: &str, id: &str) -> String {
    format!("{field}:{id}")
}

pub(crate) fn initial_uuid(document: &Value, field: &str, id: &str) -> Result<uuid::Uuid, String> {
    let namespace = uuid::Uuid::parse_str(document["id"].as_str().ok_or("Missing workspace ID.")?)
        .map_err(|e| e.to_string())?;
    Ok(uuid::Uuid::new_v5(
        &namespace,
        record_key(field, id).as_bytes(),
    ))
}

pub(crate) fn record_ids(path: &Path) -> Result<HashMap<String, String>, String> {
    read_record_ids(&open(path, false)?)
}

fn read_record_ids(db: &Connection) -> Result<HashMap<String, String>, String> {
    if !db.table_exists(None, "workspace_records").map_err(error)? {
        return Ok(HashMap::new());
    }
    let mut statement = db
        .prepare("SELECT collection,local_id,uuid FROM workspace_records WHERE payload IS NOT NULL")
        .map_err(error)?;
    let rows = statement
        .query_map([], |r| {
            Ok((
                record_key(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?),
                r.get(2)?,
            ))
        })
        .map_err(error)?;
    rows.collect::<Result<_, _>>().map_err(error)
}
