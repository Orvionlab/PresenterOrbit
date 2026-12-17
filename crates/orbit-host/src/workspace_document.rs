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

    /// The records of `document`, sharing each presentation that `unchanged` reports equal to the record with its id
    /// in `previous` instead of copying it.
    pub fn derived(
        document: &Value,
        previous: &WorkspaceDocument,
        unchanged: impl Fn(usize) -> bool,
    ) -> Result<Self, String> {
        let object = document.as_object().ok_or("Workspace must be an object.")?;
        let library = object
            .get("library")
            .and_then(Value::as_array)
            .ok_or("Workspace library must be an array.")?;
        let known: HashMap<&Value, &Arc<Value>> = previous
            .presentations
            .iter()
            .map(|item| (&item["id"], item))
            .collect();
        let presentations = library
            .iter()
            .enumerate()
            .map(|(index, item)| {
                known
                    .get(&item["id"])
                    .filter(|_| unchanged(index))
                    .map_or_else(|| Arc::new(item.clone()), |shared| Arc::clone(shared))
            })
            .collect();
        Ok(Self {
            keys: Arc::new(
                object
                    .iter()
                    .filter(|(key, _)| *key != "library")
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            ),
            library_position: object
                .keys()
                .position(|key| key == "library")
                .ok_or("Workspace library must be an array.")?,
            presentations: Arc::new(presentations),
            library: OnceLock::new(),
        })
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
                    .all(|(item, shared)| **shared == *item)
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
                self.presentations = Arc::new(items.into_iter().map(Arc::new).collect());
                self.library = OnceLock::new();
            }
            return;
        }
        Arc::make_mut(&mut self.keys).insert(key.into(), value);
    }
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
