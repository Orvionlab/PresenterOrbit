//! The active workspace as shared top-level slots. Cloning shares every slot; changing one key copies only
//! that key, so an edit never deep-copies the whole workspace.

use serde_json::Value;
use std::ops::{Index, IndexMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

fn next_version() -> u64 {
    NEXT_VERSION.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone)]
struct Slot {
    key: Arc<str>,
    value: Arc<Value>,
}

#[derive(Clone, Default)]
pub struct Workspace {
    // Host document order; group order depends on object key order.
    slots: Arc<Vec<Slot>>,
    revision: u64,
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
                    .map(|(key, value)| Slot {
                        key: key.into(),
                        value: Arc::new(value),
                    })
                    .collect(),
            ),
            revision: next_version(),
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

    /// Changes with every edit of any key; never repeats, so it identifies this exact content.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether no other workspace shares these slots, so dropping this one frees them.
    pub fn is_unique(&self) -> bool {
        Arc::strong_count(&self.slots) == 1
    }

    pub fn set(&mut self, key: &str, value: Value) {
        *self.slot_mut(key) = value;
    }

    /// The key's value for editing; inserts `null` for a missing key. Copies only this key when it is shared.
    pub fn slot_mut(&mut self, key: &str) -> &mut Value {
        self.revision = next_version();
        let slots = Arc::make_mut(&mut self.slots);
        let index = match slots.iter().position(|slot| &*slot.key == key) {
            Some(index) => index,
            None => {
                slots.push(Slot {
                    key: key.into(),
                    value: Arc::new(Value::Null),
                });
                slots.len() - 1
            }
        };
        Arc::make_mut(&mut slots[index].value)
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
            .field("revision", &self.revision)
            .field(
                "keys",
                &self.slots.iter().map(|slot| &*slot.key).collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl orbit_host::WorkspaceRead for Workspace {}
