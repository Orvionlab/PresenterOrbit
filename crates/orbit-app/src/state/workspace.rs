//! The active workspace as shared top-level slots. Cloning shares every slot; changing one key copies only
//! that key, so an edit never deep-copies the whole workspace.

use serde_json::Value;
use std::hash::{Hash, Hasher};
use std::ops::{Index, IndexMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);
/// The last workspace the UI adopted. Parsing a host answer reuses its unchanged keys.
static ADOPTED: Mutex<Option<Workspace>> = Mutex::new(None);

fn next_version() -> u64 {
    NEXT_VERSION.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone)]
struct Slot {
    key: Arc<str>,
    value: Arc<Value>,
    /// Never repeats: the same version always means the same value.
    version: u64,
}

impl Slot {
    fn new(key: &str, value: Value) -> Self {
        Self {
            key: key.into(),
            value: Arc::new(value),
            version: next_version(),
        }
    }
}

#[derive(Clone, Default)]
pub struct Workspace {
    // Host document order; group order depends on object key order.
    slots: Arc<Vec<Slot>>,
}

impl Workspace {
    /// Moves the top-level keys of a host document into slots. A non-object document has no keys.
    pub fn from_value(value: Value) -> Self {
        let Value::Object(map) = value else {
            return Self::default();
        };
        Self {
            slots: Arc::new(
                map.into_iter()
                    .map(|(key, value)| Slot::new(&key, value))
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
        Self {
            slots: Arc::new(
                map.iter()
                    .map(|(key, value)| {
                        adopted
                            .position(key)
                            .map(|index| &adopted.slots[index])
                            .filter(|slot| *slot.value == *value)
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

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.position(key).map(|index| &*self.slots[index].value)
    }

    /// The key's value without copying it, to hand to another thread.
    pub fn shared(&self, key: &str) -> Option<Arc<Value>> {
        self.position(key)
            .map(|index| self.slots[index].value.clone())
    }

    pub fn values(&self) -> impl Iterator<Item = &Value> {
        self.slots.iter().map(|slot| &*slot.value)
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

    /// Whether no other workspace shares these slots, so dropping this one frees them.
    pub fn is_unique(&self) -> bool {
        Arc::strong_count(&self.slots) == 1
    }

    /// Takes `key` exactly as `other` has it, version included.
    pub fn keep(&mut self, other: &Workspace, key: &str) {
        let Some(slot) = other.position(key).map(|index| other.slots[index].clone()) else {
            return;
        };
        let slots = Arc::make_mut(&mut self.slots);
        match slots.iter().position(|current| current.key == slot.key) {
            Some(index) => slots[index] = slot,
            None => slots.push(slot),
        }
    }

    /// Puts `value` in the key's slot and answers the value it held, so the caller can free it elsewhere.
    pub fn replace(&mut self, key: &str, value: Value) -> Option<Arc<Value>> {
        let slots = Arc::make_mut(&mut self.slots);
        let slot = Slot::new(key, value);
        match slots.iter().position(|current| current.key == slot.key) {
            Some(index) => Some(std::mem::replace(&mut slots[index], slot).value),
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
        Arc::make_mut(&mut slot.value)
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

impl orbit_host::WorkspaceRead for Workspace {}
