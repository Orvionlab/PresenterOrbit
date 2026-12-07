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
    write(&transaction, document, |_| None)?;
    commit(transaction)
}

pub(super) fn read(path: &Path) -> Result<Value, String> {
    let mut connection = open(path, false)?;
    let transaction = connection.transaction().map_err(error)?;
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
        let mut values = Vec::new();
        for row in rows {
            let (id, payload) = row.map_err(error)?;
            let value: Value = serde_json::from_str(&payload).map_err(|error| error.to_string())?;
            if value.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                return Err(format!(
                    "Workspace {field} record '{id}' has a mismatched ID."
                ));
            }
            values.push(value);
        }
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
    commit(transaction)?;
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
    record_snapshots: impl Fn(&str) -> Option<(&'a Value, &'a Value)>,
) -> Result<(), String> {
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
        let snapshots = record_snapshots(field)
            .and_then(|(before, after)| Some((before.as_array()?, after.as_array()?)));
        if snapshots.is_some_and(|(before, after)| before == after) {
            continue;
        }
        let mut get = transaction
            .prepare(&format!("SELECT id, position FROM {table}"))
            .map_err(error)?;
        let old_positions = get
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(error)?
            .collect::<Result<HashMap<_, _>, _>>()
            .map_err(error)?;
        let mut ids = HashSet::new();
        let mut put = transaction
            .prepare(&format!(
                "INSERT INTO {table}(id, position, payload) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET position = excluded.position, payload = excluded.payload
                 WHERE position != excluded.position OR payload != excluded.payload"
            ))
            .map_err(error)?;
        for (position, value) in values.iter().enumerate() {
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| format!("Workspace {field} record requires an ID."))?;
            if !ids.insert(id) {
                return Err(format!("Workspace {field} has duplicate ID '{id}'."));
            }
            if old_positions.get(id) == Some(&(position as i64))
                && snapshots
                    .is_some_and(|(before, after)| before.get(position) == after.get(position))
            {
                continue;
            }
            put.execute(params![id, position as i64, value.to_string()])
                .map_err(error)?;
        }
        let mut delete = transaction
            .prepare(&format!("DELETE FROM {table} WHERE id = ?1"))
            .map_err(error)?;
        for id in old_positions.keys().filter(|id| !ids.contains(id.as_str())) {
            delete.execute([id]).map_err(error)?;
        }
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
