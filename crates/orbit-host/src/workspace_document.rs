//! A resolved workspace document whose presentations are shared records. Cloning it, or changing one presentation,
//! copies pointers instead of presentation trees, so the host's document cache and the UI can hold the same
//! presentations.

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::ops::Index;
use std::sync::{Arc, OnceLock};

pub type Presentations = Arc<Vec<Arc<Value>>>;

pub struct WorkspaceDocument {
    /// Every top-level key except `library`, in document order.
    keys: Arc<Map<String, Value>>,
    /// Where `library` sits among the keys; group order depends on key order.
    library_position: usize,
    presentations: Presentations,
    /// The library as one array, built on the first read that needs it. Never shared between clones, so a
    /// whole-list reader pays for the copy without keeping it alive in the cache.
    library: OnceLock<Value>,
}

impl Clone for WorkspaceDocument {
    fn clone(&self) -> Self {
        Self {
            keys: self.keys.clone(),
            library_position: self.library_position,
            presentations: self.presentations.clone(),
            library: OnceLock::new(),
        }
    }
}

impl WorkspaceDocument {
    /// Moves a resolved document into records without copying its presentations.
    pub fn from_value(document: Value) -> Result<Self, String> {
        let Value::Object(mut keys) = document else {
            return Err("Workspace must be an object.".into());
        };
        let library_position = keys
            .keys()
            .position(|key| key == "library")
            .ok_or("Workspace library must be an array.")?;
        let Some(Value::Array(library)) = keys.shift_remove("library") else {
            return Err("Workspace library must be an array.".into());
        };
        Ok(Self {
            keys: Arc::new(keys),
            library_position,
            presentations: Arc::new(library.into_iter().map(Arc::new).collect()),
            library: OnceLock::new(),
        })
    }

    /// This document with each presentation that equals the one with its id in `previous` replaced by that
    /// shared record, so later comparisons with `previous` are pointer comparisons.
    pub fn rebased(mut self, previous: &WorkspaceDocument) -> Self {
        if !Arc::ptr_eq(&self.presentations, &previous.presentations) {
            let records = previous.shared(self.presentations.iter().map(|item| &**item));
            let records = records
                .into_iter()
                .zip(self.presentations.iter())
                .map(|(shared, own)| shared.unwrap_or_else(|| own.clone()))
                .collect();
            self.set_presentations(records);
        }
        self
    }

    /// For each of `items`, this document's record with the same id when it holds the same presentation.
    fn shared<'a>(&self, items: impl Iterator<Item = &'a Value>) -> Vec<Option<Arc<Value>>> {
        let known: HashMap<&Value, &Arc<Value>> = self
            .presentations
            .iter()
            .map(|item| (&item["id"], item))
            .collect();
        items
            .map(|item| {
                known
                    .get(&item["id"])
                    .filter(|shared| same(shared, item))
                    .map(|shared| Arc::clone(shared))
            })
            .collect()
    }

    /// The whole document as one value. Copies every presentation.
    pub fn to_value(&self) -> Value {
        let mut document = Map::with_capacity(self.keys.len() + 1);
        for (position, (key, value)) in self.keys.iter().enumerate() {
            if position == self.library_position {
                document.insert("library".into(), self.library_value());
            }
            document.insert(key.clone(), value.clone());
        }
        if self.library_position >= self.keys.len() {
            document.insert("library".into(), self.library_value());
        }
        Value::Object(document)
    }

    fn library_value(&self) -> Value {
        Value::Array(
            self.presentations
                .iter()
                .map(|item| (**item).clone())
                .collect(),
        )
    }

    /// The value of a top-level key. Reading `library` builds the whole array once for this clone; read
    /// [`Self::presentations`] instead where possible.
    pub fn get(&self, key: &str) -> Option<&Value> {
        if key == "library" {
            return Some(self.library.get_or_init(|| self.library_value()));
        }
        self.keys.get(key)
    }

    /// Every top-level key except `library`.
    pub fn keys(&self) -> &Map<String, Value> {
        &self.keys
    }

    pub fn presentations(&self) -> &Presentations {
        &self.presentations
    }

    /// Whether the key holds `value`, comparing the library record by record without building it.
    pub fn holds(&self, key: &str, value: &Value) -> bool {
        if key != "library" {
            return self.keys.get(key) == Some(value);
        }
        value.as_array().is_some_and(|items| {
            items.len() == self.presentations.len()
                && items
                    .iter()
                    .zip(self.presentations.iter())
                    .all(|(item, shared)| same(shared, item))
        })
    }

    /// The records of an array key by position: the presentations for `library`.
    pub fn records(&self, key: &str) -> Option<Vec<&Value>> {
        if key == "library" {
            return Some(self.presentations.iter().map(|item| &**item).collect());
        }
        Some(self.keys.get(key)?.as_array()?.iter().collect())
    }

    pub fn set_presentation(&mut self, index: usize, item: Value) {
        if let Some(slot) = Arc::make_mut(&mut self.presentations).get_mut(index) {
            *slot = Arc::new(item);
            self.library = OnceLock::new();
        }
    }

    pub fn set_key(&mut self, key: &str, value: Value) {
        if key == "library" {
            if let Value::Array(items) = value {
                self.set_presentations(items.into_iter().map(Arc::new).collect());
            }
            return;
        }
        Arc::make_mut(&mut self.keys).insert(key.into(), value);
    }

    /// Every top-level key except `library`, to change.
    pub fn keys_mut(&mut self) -> &mut Map<String, Value> {
        Arc::make_mut(&mut self.keys)
    }

    pub fn set_presentations(&mut self, records: Vec<Arc<Value>>) {
        self.presentations = Arc::new(records);
        self.library = OnceLock::new();
    }

    /// The presentations to change one by one: `Arc::make_mut` on a record copies only that presentation.
    pub fn presentations_mut(&mut self) -> &mut Vec<Arc<Value>> {
        self.library = OnceLock::new();
        Arc::make_mut(&mut self.presentations)
    }

    /// Replaces the presentations with `items`, keeping the record of `previous` for each item it already holds.
    pub fn set_library(&mut self, items: &[Value], previous: &WorkspaceDocument) {
        let records = previous
            .shared(items.iter())
            .into_iter()
            .zip(items)
            .map(|(shared, item)| shared.unwrap_or_else(|| Arc::new(item.clone())))
            .collect();
        self.set_presentations(records);
    }

    /// Record `index` of the array key `key`: a presentation for `library`.
    pub fn record(&self, key: &str, index: usize) -> Option<&Value> {
        if key == "library" {
            return self.presentations.get(index).map(|item| &**item);
        }
        self.keys.get(key)?.get(index)
    }
}

/// Whether `shared` holds `item`, by pointer first: records shared with an earlier document need no deep comparison.
pub fn same(shared: &Value, item: &Value) -> bool {
    std::ptr::eq(shared, item) || shared == item
}

impl Index<&str> for WorkspaceDocument {
    type Output = Value;

    fn index(&self, key: &str) -> &Value {
        static NULL: Value = Value::Null;
        self.get(key).unwrap_or(&NULL)
    }
}

impl crate::WorkspaceRead for WorkspaceDocument {
    fn get(&self, key: &str) -> Option<&Value> {
        WorkspaceDocument::get(self, key)
    }

    fn presentation_records(&self) -> Option<Vec<&Value>> {
        self.records("library")
    }

    fn presentation(&self, id: &Value) -> Option<&Value> {
        self.presentations
            .iter()
            .find(|item| &item["id"] == id)
            .map(|item| &**item)
    }
}
