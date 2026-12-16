//! Record operations on workspace collections. The UI applies them at once and sends them to the host,
//! which applies the same operations to its current workspace and answers with the confirmed changes.
//! See `docs/workspace-state-design.md`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The collections that are edited with operations.
pub const COLLECTIONS: [&str; 2] = ["media", "mediaLibraries"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Op {
    /// Inserts or replaces the record with the id of `value`, placed after `after`, or first without it.
    /// A missing `after` record places it last.
    // shortcut: whole records only; add a field patch with a base revision for collaboration.
    Put {
        collection: String,
        value: Value,
        after: Option<String>,
    },
    Remove {
        collection: String,
        id: String,
    },
}

impl Op {
    pub fn collection(&self) -> &str {
        match self {
            Op::Put { collection, .. } | Op::Remove { collection, .. } => collection,
        }
    }
}

fn record_id(record: &Value) -> Result<&str, String> {
    record["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "Every record needs an id.".to_string())
}

/// Reads operations from a request and rejects unknown collections and records without an id.
pub fn parse(value: Value) -> Result<Vec<Op>, String> {
    let ops: Vec<Op> =
        serde_json::from_value(value).map_err(|error| format!("Invalid operations: {error}"))?;
    for op in &ops {
        if !COLLECTIONS.contains(&op.collection()) {
            return Err(format!(
                "The collection '{}' is not edited with operations.",
                op.collection()
            ));
        }
        if let Op::Put { value, .. } = op {
            if !value.is_object() {
                return Err("A record must be an object.".into());
            }
            record_id(value)?;
        }
    }
    Ok(ops)
}

/// Applies `op` to the collection array. Applying the same operation again changes nothing.
pub fn apply(collection: &mut Value, op: &Op) -> Result<(), String> {
    let records = collection
        .as_array_mut()
        .ok_or("A workspace collection must be an array.")?;
    match op {
        Op::Remove { id, .. } => records.retain(|record| record["id"] != id.as_str()),
        Op::Put { value, after, .. } => {
            let id = record_id(value)?;
            records.retain(|record| record["id"] != id);
            let index = match after {
                None => 0,
                Some(after) => records
                    .iter()
                    .position(|record| record["id"] == after.as_str())
                    .map_or(records.len(), |index| index + 1),
            };
            records.insert(index, value.clone());
        }
    }
    Ok(())
}

/// The operations that turn `before` into `after`.
pub fn diff(collection: &str, before: &[Value], after: &[Value]) -> Result<Vec<Op>, String> {
    let ids = after.iter().map(record_id).collect::<Result<Vec<_>, _>>()?;
    let mut ops: Vec<Op> = before
        .iter()
        .filter_map(|record| record["id"].as_str())
        .filter(|id| !ids.contains(id))
        .map(|id| Op::Remove {
            collection: collection.into(),
            id: id.into(),
        })
        .collect();
    let position = |id: &str| before.iter().position(|record| record["id"] == id);
    for (index, record) in after.iter().enumerate() {
        let previous = index.checked_sub(1).map(|index| ids[index]);
        let unchanged = position(ids[index]).is_some_and(|at| {
            before[at] == *record
                && at.checked_sub(1).and_then(|at| before[at]["id"].as_str()) == previous
        });
        if !unchanged {
            ops.push(Op::Put {
                collection: collection.into(),
                value: record.clone(),
                after: previous.map(str::to_owned),
            });
        }
    }
    let mut check = Value::Array(before.to_vec());
    for op in &ops {
        apply(&mut check, op)?;
    }
    if check.as_array().is_some_and(|check| check == after) {
        return Ok(ops);
    }
    // A move next to removed records can leave the order ambiguous: place every record explicitly.
    let mut ops: Vec<Op> = ops
        .into_iter()
        .filter(|op| matches!(op, Op::Remove { .. }))
        .collect();
    for (index, record) in after.iter().enumerate() {
        ops.push(Op::Put {
            collection: collection.into(),
            value: record.clone(),
            after: index.checked_sub(1).map(|index| ids[index].to_owned()),
        });
    }
    Ok(ops)
}
