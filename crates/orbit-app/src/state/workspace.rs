//! The active workspace as shared top-level slots. Cloning shares every slot; changing one key copies only
//! that key, so an edit never deep-copies the whole workspace.

use orbit_host::workspace_document::Presentations;
use serde_json::Value;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::{Index, IndexMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);
/// The last workspace the UI adopted. Parsing a host answer reuses its unchanged keys.
static ADOPTED: Mutex<Option<Workspace>> = Mutex::new(None);

fn next_version() -> u64 {
    NEXT_VERSION.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone)]
enum SlotValue {
    Value(Arc<Value>),
    /// The presentations as shared records, which the host's document holds too. The list is built only for a
    /// reader that asks for the whole `library` value.
    Records(Presentations, Arc<OnceLock<Value>>),
}

impl SlotValue {
    fn get(&self) -> &Value {
        match self {
            Self::Value(value) => value,
            Self::Records(records, list) => list.get_or_init(|| {
                Value::Array(records.iter().map(|item| (**item).clone()).collect())
            }),
        }
    }
}

#[derive(Clone)]
struct Slot {
    key: Arc<str>,
    value: SlotValue,
    /// Never repeats: the same version always means the same value.
    version: u64,
}

impl Slot {
    fn new(key: &str, value: Value) -> Self {
        Self::with_value(key, SlotValue::Value(Arc::new(value)))
    }

    fn with_value(key: &str, value: SlotValue) -> Self {
        Self {
            key: key.into(),
            value,
            version: next_version(),
        }
    }

    fn records(records: Presentations) -> Self {
        Self::with_value(
            "library",
            SlotValue::Records(records, Arc::new(OnceLock::new())),
        )
    }
}

/// The presentations of a host document as records. Each one equal to a record of `adopted` or of the host's
/// document shares that record instead of keeping a copy.
fn records_by_id(records: Option<&Presentations>) -> HashMap<&Value, &Arc<Value>> {
    records
        .into_iter()
        .flat_map(|records| records.iter())
        .map(|record| (&record["id"], record))
        .collect()
}

fn library_records(items: &[Value], adopted: Option<&Presentations>, path: &str) -> Presentations {
    let host = orbit_host::cached_presentations(std::path::Path::new(path));
    // The host's record first, so the two share it.
    let (host, adopted) = (records_by_id(host.as_ref()), records_by_id(adopted));
    Arc::new(
        items
            .iter()
            .map(|item| {
                [host.get(&item["id"]), adopted.get(&item["id"])]
                    .into_iter()
                    .flatten()
                    .find(|record| ****record == *item)
                    .map_or_else(|| Arc::new(item.clone()), |record| Arc::clone(record))
            })
            .collect(),
    )
}

/// `records` with `item` in place of the record with its id, shared with the host's document when that holds the
/// same presentation.
pub fn put_record(
    records: &Presentations,
    index: usize,
    item: Value,
    path: &str,
) -> Option<Presentations> {
    if records.get(index)?["id"] != item["id"] {
        return None;
    }
    let mut next = (**records).clone();
    next[index] = shared_record(item, path);
    Some(Arc::new(next))
}

/// `item` as a record, shared with the host's document when that holds the same presentation.
pub fn shared_record(item: Value, path: &str) -> Arc<Value> {
    orbit_host::cached_presentations(std::path::Path::new(path))
        .and_then(|host| {
            host.iter()
                .find(|record| record["id"] == item["id"] && ***record == item)
                .cloned()
        })
        .unwrap_or_else(|| Arc::new(item))
}

#[derive(Clone, Default)]
pub struct Workspace {
    // Host document order; group order depends on object key order.
    slots: Arc<Vec<Slot>>,
}

impl Workspace {
    pub fn from_document(document: &orbit_host::workspace_document::WorkspaceDocument) -> Self {
        let slots = document
            .ordered_keys()
            .map(|key| {
                if key == "library" {
                    Slot::records(document.presentations().clone())
                } else {
                    Slot::new(key, document.copy_value(key))
                }
            })
            .collect();
        Self {
            slots: Arc::new(slots),
        }
    }

    /// Moves the top-level keys of a host document into slots. A non-object document has no keys.
    pub fn from_value(value: Value) -> Self {
        let Value::Object(map) = value else {
            return Self::default();
        };
        let path = map
            .get("workspacePath")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        Self {
            slots: Arc::new(
                map.into_iter()
                    .map(|(key, value)| match value {
                        Value::Array(items) if key == "library" => {
                            Slot::records(library_records(&items, None, &path))
                        }
                        value => Slot::new(&key, value),
                    })
                    .collect(),
            ),
        }
    }

    /// Like [`Self::from_value`], but a key equal to the adopted workspace keeps that value and its
    /// version, so only changed keys are copied and views see only those as changed.
    pub fn from_value_shared(value: &Value) -> Self {
        let Some(map) = value.as_object() else {
            return Self::default();
        };
        let adopted = ADOPTED
            .lock()
            .ok()
            .and_then(|adopted| adopted.clone())
            .unwrap_or_default();
        let path = map
            .get("workspacePath")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Self {
            slots: Arc::new(
                map.iter()
                    .map(|(key, value)| {
                        let known = adopted.position(key).map(|index| &adopted.slots[index]);
                        if let (Some(items), true) = (value.as_array(), key == "library") {
                            let records = known.and_then(|slot| match &slot.value {
                                SlotValue::Records(records, _) => Some(records),
                                SlotValue::Value(_) => None,
                            });
                            if let (Some(slot), Some(records)) = (known, records) {
                                if records.len() == items.len()
                                    && records
                                        .iter()
                                        .zip(items)
                                        .all(|(record, item)| **record == *item)
                                {
                                    return slot.clone();
                                }
                            }
                            return Slot::records(library_records(items, records, path));
                        }
                        known
                            .filter(|slot| *slot.value.get() == *value)
                            .cloned()
                            .unwrap_or_else(|| Slot::new(key, value.clone()))
                    })
                    .collect(),
            ),
        }
    }

    /// Makes this the workspace that later host answers share their unchanged keys with.
    pub fn adopt(&self) {
        if let Ok(mut adopted) = ADOPTED.lock() {
            *adopted = Some(self.clone());
        }
    }

    fn position(&self, key: &str) -> Option<usize> {
        self.slots.iter().position(|slot| &*slot.key == key)
    }

    /// The key's value. For `library` this builds the whole list once; read [`Self::presentations`] instead.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.position(key)
            .map(|index| self.slots[index].value.get())
    }

    /// The key's value without copying it, to hand to another thread. `None` for the `library` records: read
    /// [`Self::presentations`].
    pub fn shared(&self, key: &str) -> Option<Arc<Value>> {
        match &self.slots[self.position(key)?].value {
            SlotValue::Value(value) => Some(value.clone()),
            SlotValue::Records(..) => None,
        }
    }

    /// Every top-level value, with the presentations one by one in place of the `library` list.
    pub fn values(&self) -> impl Iterator<Item = &Value> {
        self.slots
            .iter()
            .flat_map(|slot| -> Box<dyn Iterator<Item = &Value> + '_> {
                match &slot.value {
                    SlotValue::Value(value) => Box::new(std::iter::once(&**value)),
                    SlotValue::Records(records, _) => {
                        Box::new(records.iter().map(|record| &**record))
                    }
                }
            })
    }

    /// The presentations in library order, without building the library list.
    pub fn presentation_records(&self) -> Option<Vec<&Value>> {
        match self.presentations() {
            Some(records) => Some(records.iter().map(|record| &**record).collect()),
            None => Some(self["library"].as_array()?.iter().collect()),
        }
    }

    /// The presentation with this id, without building the library list.
    pub fn presentation(&self, id: &Value) -> Option<&Value> {
        match self.presentations() {
            Some(records) => records
                .iter()
                .find(|record| &record["id"] == id)
                .map(|record| &**record),
            None => self["library"]
                .as_array()?
                .iter()
                .find(|item| &item["id"] == id),
        }
    }

    /// The presentations as records shared with the host's document.
    pub fn presentations(&self) -> Option<&Presentations> {
        match &self.slots[self.position("library")?].value {
            SlotValue::Records(records, _) => Some(records),
            SlotValue::Value(_) => None,
        }
    }

    /// Puts `records` in the library slot and answers the records it held, so the caller can free them elsewhere.
    pub fn replace_presentations(&mut self, records: Presentations) -> Option<Presentations> {
        let slots = Arc::make_mut(&mut self.slots);
        let slot = Slot::records(records);
        match slots.iter().position(|current| current.key == slot.key) {
            Some(index) => match std::mem::replace(&mut slots[index], slot).value {
                SlotValue::Records(records, _) => Some(records),
                SlotValue::Value(_) => None,
            },
            None => {
                slots.push(slot);
                None
            }
        }
    }

    /// Changes whenever the key's value changes; 0 for a missing key.
    pub fn version(&self, key: &str) -> u64 {
        self.position(key)
            .map_or(0, |index| self.slots[index].version)
    }

    /// Identifies the content: equal revisions mean every key has the same value.
    pub fn revision(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for slot in self.slots.iter() {
            (&*slot.key, slot.version).hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Puts `value` in the key's slot and answers the value it held, so the caller can free it elsewhere.
    pub fn replace(&mut self, key: &str, value: impl Into<Arc<Value>>) -> Option<Arc<Value>> {
        let slots = Arc::make_mut(&mut self.slots);
        let slot = Slot::with_value(key, SlotValue::Value(value.into()));
        match slots.iter().position(|current| current.key == slot.key) {
            Some(index) => match std::mem::replace(&mut slots[index], slot).value {
                SlotValue::Value(value) => Some(value),
                SlotValue::Records(..) => None,
            },
            None => {
                slots.push(slot);
                None
            }
        }
    }

    pub fn set(&mut self, key: &str, value: Value) {
        *self.slot_mut(key) = value;
    }

    /// The key's value for editing; inserts `null` for a missing key. Copies only this key when it is shared.
    pub fn slot_mut(&mut self, key: &str) -> &mut Value {
        let slots = Arc::make_mut(&mut self.slots);
        let index = match slots.iter().position(|slot| &*slot.key == key) {
            Some(index) => index,
            None => {
                slots.push(Slot::new(key, Value::Null));
                slots.len() - 1
            }
        };
        let slot = &mut slots[index];
        slot.version = next_version();
        if let SlotValue::Records(..) = slot.value {
            // An edit of the whole list: it becomes a value of its own.
            slot.value = SlotValue::Value(Arc::new(slot.value.get().clone()));
        }
        match &mut slot.value {
            SlotValue::Value(value) => Arc::make_mut(value),
            SlotValue::Records(..) => unreachable!("the records were replaced by a value"),
        }
    }
}

impl Index<&str> for Workspace {
    type Output = Value;

    fn index(&self, key: &str) -> &Value {
        static NULL: Value = Value::Null;
        self.get(key).unwrap_or(&NULL)
    }
}

impl IndexMut<&str> for Workspace {
    fn index_mut(&mut self, key: &str) -> &mut Value {
        self.slot_mut(key)
    }
}

impl std::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workspace")
            .field("revision", &self.revision())
            .field(
                "keys",
                &self.slots.iter().map(|slot| &*slot.key).collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl orbit_host::WorkspaceRead for Workspace {
    fn get(&self, key: &str) -> Option<&Value> {
        Workspace::get(self, key)
    }

    fn presentation_records(&self) -> Option<Vec<&Value>> {
        Workspace::presentation_records(self)
    }

    fn presentation(&self, id: &Value) -> Option<&Value> {
        Workspace::presentation(self, id)
    }
}
