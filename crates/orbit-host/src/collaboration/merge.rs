use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Only resolve the conflicting leaves. Taking either side must preserve unrelated edits.
pub(super) fn reconcile(
    base: &Value,
    here: &Value,
    there: &Value,
    choice: Option<bool>,
) -> Result<Value, String> {
    combine(Some(base), Some(here), Some(there), "", choice)?
        .ok_or_else(|| "Empty workspace".into())
}

fn combine(
    base: Option<&Value>,
    here: Option<&Value>,
    there: Option<&Value>,
    path: &str,
    choice: Option<bool>,
) -> Result<Option<Value>, String> {
    if here == there || there == base {
        return Ok(here.cloned());
    }
    if here == base {
        return Ok(there.cloned());
    }
    match (base, here, there) {
        (Some(Value::Object(b)), Some(Value::Object(h)), Some(Value::Object(t))) => {
            let mut merged = Map::new();
            for key in b
                .keys()
                .chain(h.keys())
                .chain(t.keys())
                .collect::<BTreeSet<_>>()
            {
                if let Some(value) = combine(
                    b.get(key),
                    h.get(key),
                    t.get(key),
                    &format!("{path}/{key}"),
                    choice,
                )? {
                    merged.insert(key.clone(), value);
                }
            }
            return Ok(Some(Value::Object(merged)));
        }
        (Some(Value::Array(b)), Some(Value::Array(h)), Some(Value::Array(t))) => {
            if let (Some(bi), Some(hi), Some(ti)) = (index(b), index(h), index(t)) {
                let order = |rows: &[Value]| {
                    rows.iter()
                        .filter(|row| {
                            hi.contains_key(&row["id"])
                                && ti.contains_key(&row["id"])
                                && bi.contains_key(&row["id"])
                        })
                        .map(|row| row["id"].clone())
                        .collect::<Vec<_>>()
                };
                let (old, local, remote) = (order(b), order(h), order(t));
                let (first, second) = if local == old {
                    (t, h)
                } else if remote == old || local == remote || choice == Some(true) {
                    (h, t)
                } else if choice == Some(false) {
                    (t, h)
                } else {
                    return Err(format!("{path}/order"));
                };
                let mut seen = HashSet::new();
                let mut rows = Vec::new();
                for row in first.iter().chain(second.iter()) {
                    let id = &row["id"];
                    if seen.insert(id) {
                        if let Some(item) = combine(
                            bi.get(id).copied(),
                            hi.get(id).copied(),
                            ti.get(id).copied(),
                            &format!("{path}/{}", id.as_str().ok_or("Invalid ID")?),
                            choice,
                        )? {
                            rows.push(item);
                        }
                    }
                }
                return Ok(Some(Value::Array(rows)));
            }
        }
        _ => {}
    }
    match choice {
        Some(true) => Ok(here.cloned()),
        Some(false) => Ok(there.cloned()),
        None => Err(path.to_owned()),
    }
}

fn index(rows: &[Value]) -> Option<HashMap<&Value, &Value>> {
    let mut map = HashMap::new();
    for row in rows {
        let id = row.get("id")?;
        if !id.is_string() || map.insert(id, row).is_some() {
            return None;
        }
    }
    Some(map)
}
