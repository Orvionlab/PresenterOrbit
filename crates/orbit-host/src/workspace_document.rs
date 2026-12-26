//! A resolved workspace document whose large collections are shared records. Cloning it, or changing one record,
//! copies pointers instead of record trees, so the host's document cache and the UI can hold the same records.

use serde_json::{Map, Value};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Index;
use std::sync::{Arc, OnceLock};

/// Library display order compares titles case-insensitively and digit runs numerically.
pub fn natural_cmp(first: &str, second: &str) -> Ordering {
    let mut a = first.chars().flat_map(char::to_lowercase).peekable();
    let mut b = second.chars().flat_map(char::to_lowercase).peekable();
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut left = String::new();
                while let Some(digit) = a.next_if(char::is_ascii_digit) {
                    left.push(digit);
                }
                let mut right = String::new();
                while let Some(digit) = b.next_if(char::is_ascii_digit) {
                    right.push(digit);
                }
                let (left, right) = (left.trim_start_matches('0'), right.trim_start_matches('0'));
                let order = left.len().cmp(&right.len()).then_with(|| left.cmp(right));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                a.next();
                b.next();
                let order = x.cmp(&y);
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

/// The records of one collection, in order.
pub type Records = Arc<Vec<Arc<Value>>>;
pub type Presentations = Records;

/// The top-level keys kept as records: presentations, themes and media.
pub const RECORD_KEYS: [&str; 3] = ["library", "themes", "media"];

struct Collection {
    records: Records,
    /// The collection as one array, built on the first read that needs it. Never shared between clones, so a
    /// whole-list reader pays for the copy without keeping it alive in the cache.
    list: OnceLock<Value>,
}

impl Clone for Collection {
    fn clone(&self) -> Self {
        Self {
            records: self.records.clone(),
            list: OnceLock::new(),
        }
    }
}

impl Collection {
    fn new(records: Vec<Arc<Value>>) -> Self {
        Self {
            records: Arc::new(records),
            list: OnceLock::new(),
        }
    }

    fn list(&self) -> &Value {
        self.list.get_or_init(|| {
            Value::Array(self.records.iter().map(|item| (**item).clone()).collect())
        })
    }
}

pub struct WorkspaceDocument {
    /// Every top-level key except the record collections.
    fields: Arc<Map<String, Value>>,
    /// The order of the top-level keys as read; group order depends on key order.
    order: Arc<Vec<String>>,
    collections: [Collection; 3],
    /// [`Self::keys`]: the fields with the themes and media as arrays, built on first read like a collection list.
    keys: OnceLock<Map<String, Value>>,
}

impl Clone for WorkspaceDocument {
    fn clone(&self) -> Self {
        Self {
            fields: self.fields.clone(),
            order: self.order.clone(),
            collections: self.collections.clone(),
            keys: OnceLock::new(),
        }
    }
}

fn slot(key: &str) -> Option<usize> {
    RECORD_KEYS.iter().position(|record_key| *record_key == key)
}

/// Whether `key` is kept as records.
pub fn is_record_key(key: &str) -> bool {
    slot(key).is_some()
}

impl WorkspaceDocument {
    /// Moves a resolved document into records without copying them.
    pub fn from_value(document: Value) -> Result<Self, String> {
        let Value::Object(mut fields) = document else {
            return Err("Workspace must be an object.".into());
        };
        let order = Arc::new(fields.keys().cloned().collect());
        let mut take = |key: &str| match fields.shift_remove(key) {
            Some(Value::Array(items)) => {
                Ok(Collection::new(items.into_iter().map(Arc::new).collect()))
            }
            _ => Err(format!("Workspace {key} must be an array.")),
        };
        let collections = [take("library")?, take("themes")?, take("media")?];
        Ok(Self {
            fields: Arc::new(fields),
            order,
            collections,
            keys: OnceLock::new(),
        })
    }

    /// This document with each record that equals the one with its id in `previous` replaced by that shared record,
    /// so later comparisons with `previous` are pointer comparisons.
    pub fn rebased(mut self, previous: &WorkspaceDocument) -> Self {
        for key in RECORD_KEYS {
            let own = self.collection(key).clone();
            if Arc::ptr_eq(&own, previous.collection(key)) {
                continue;
            }
            let records = previous
                .shared(key, own.iter().map(|item| &**item))
                .into_iter()
                .zip(own.iter())
                .map(|(shared, own)| shared.unwrap_or_else(|| own.clone()))
                .collect();
            self.set_collection(key, records);
        }
        self
    }

    /// For each of `items`, this document's record of `key` with the same id when it holds the same record.
    fn shared<'a>(
        &self,
        key: &str,
        items: impl Iterator<Item = &'a Value>,
    ) -> Vec<Option<Arc<Value>>> {
        let known: HashMap<&Value, &Arc<Value>> = self
            .collection(key)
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

    /// Visit keys in document order without materializing any collection arrays.
    pub fn ordered_keys(&self) -> impl Iterator<Item = &str> {
        let mut seen = HashSet::with_capacity(self.order.len());
        self.order
            .iter()
            .map(String::as_str)
            .filter(|key| is_record_key(key) || self.fields.contains_key(*key))
            .chain(RECORD_KEYS)
            .chain(self.fields.keys().map(String::as_str))
            .filter(move |key| seen.insert(*key))
    }

    /// Copy one key without retaining a second copy in the collection list cache.
    pub fn copy_value(&self, key: &str) -> Value {
        if is_record_key(key) {
            Value::Array(
                self.collection(key)
                    .iter()
                    .map(|item| (**item).clone())
                    .collect(),
            )
        } else {
            self[key].clone()
        }
    }

    /// The whole document as one value. Copies every record once.
    pub fn to_value(&self) -> Value {
        let mut document = Map::with_capacity(self.fields.len() + RECORD_KEYS.len());
        for key in self.ordered_keys() {
            document.insert(key.to_owned(), self.copy_value(key));
        }
        Value::Object(document)
    }

    fn collection_list(&self, key: &str) -> &Value {
        self.collections[slot(key).expect("a record key")].list()
    }

    /// The value of a top-level key. Reading a record collection builds its whole array once for this clone; read
    /// [`Self::collection`] instead where possible.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match slot(key) {
            Some(index) => Some(self.collections[index].list()),
            None => self.fields.get(key),
        }
    }

    /// Every top-level key except `library`, with the themes and media as arrays, built once for this clone on first
    /// read. Read [`Self::fields`] and [`Self::collection`] instead where possible.
    pub fn keys(&self) -> &Map<String, Value> {
        self.keys.get_or_init(|| {
            let mut keys = (*self.fields).clone();
            for key in ["themes", "media"] {
                keys.insert(key.into(), self.collection_list(key).clone());
            }
            keys
        })
    }

    /// Every top-level key except the record collections.
    pub fn fields(&self) -> &Map<String, Value> {
        &self.fields
    }

    /// Every top-level key except the record collections, to change.
    pub fn fields_mut(&mut self) -> &mut Map<String, Value> {
        self.keys = OnceLock::new();
        Arc::make_mut(&mut self.fields)
    }

    /// The records of a record collection: `library`, `themes` or `media`.
    pub fn collection(&self, key: &str) -> &Records {
        &self.collections[slot(key).expect("a record key")].records
    }

    pub fn presentations(&self) -> &Records {
        self.collection("library")
    }

    /// Whether the key holds `value`, comparing a record collection record by record without building it.
    pub fn holds(&self, key: &str, value: &Value) -> bool {
        if slot(key).is_none() {
            return self.fields.get(key) == Some(value);
        }
        let records = self.collection(key);
        value.as_array().is_some_and(|items| {
            items.len() == records.len()
                && items
                    .iter()
                    .zip(records.iter())
                    .all(|(item, shared)| same(shared, item))
        })
    }

    /// The records of an array key by position.
    pub fn records(&self, key: &str) -> Option<Vec<&Value>> {
        if slot(key).is_some() {
            return Some(self.collection(key).iter().map(|item| &**item).collect());
        }
        Some(self.fields.get(key)?.as_array()?.iter().collect())
    }

    /// Record `index` of the array key `key`.
    pub fn record(&self, key: &str, index: usize) -> Option<&Value> {
        if slot(key).is_some() {
            return self.collection(key).get(index).map(|item| &**item);
        }
        self.fields.get(key)?.get(index)
    }

    /// Replaces record `index` of the array key `key`.
    pub fn set_record(&mut self, key: &str, index: usize, item: Value) -> Result<(), String> {
        let missing = || format!("Workspace record {key} {index} is missing.");
        if slot(key).is_some() {
            *self
                .collection_mut(key)
                .get_mut(index)
                .ok_or_else(missing)? = Arc::new(item);
        } else {
            *self
                .fields_mut()
                .get_mut(key)
                .and_then(|records| records.get_mut(index))
                .ok_or_else(missing)? = item;
        }
        Ok(())
    }

    pub fn set_presentation(&mut self, index: usize, item: Value) {
        if let Some(slot) = self.collection_mut("library").get_mut(index) {
            *slot = Arc::new(item);
        }
    }

    pub fn set_key(&mut self, key: &str, value: Value) -> Result<(), String> {
        if slot(key).is_some() {
            let Value::Array(items) = value else {
                return Err(format!("Workspace {key} must be an array."));
            };
            self.set_collection(key, items.into_iter().map(Arc::new).collect());
        } else {
            self.fields_mut().insert(key.into(), value);
        }
        Ok(())
    }

    pub fn set_collection(&mut self, key: &str, records: Vec<Arc<Value>>) {
        self.keys = OnceLock::new();
        self.collections[slot(key).expect("a record key")] = Collection::new(records);
    }

    pub fn set_presentations(&mut self, records: Vec<Arc<Value>>) {
        self.set_collection("library", records);
    }

    /// The records of a collection to change one by one: `Arc::make_mut` on a record copies only that record.
    pub fn collection_mut(&mut self, key: &str) -> &mut Vec<Arc<Value>> {
        self.keys = OnceLock::new();
        let collection = &mut self.collections[slot(key).expect("a record key")];
        collection.list = OnceLock::new();
        Arc::make_mut(&mut collection.records)
    }

    pub fn presentations_mut(&mut self) -> &mut Vec<Arc<Value>> {
        self.collection_mut("library")
    }

    /// Replaces the records of `key` with `items`, keeping the record of `previous` for each item it already holds.
    pub fn set_list(&mut self, key: &str, items: &[Value], previous: &WorkspaceDocument) {
        let records = previous
            .shared(key, items.iter())
            .into_iter()
            .zip(items)
            .map(|(shared, item)| shared.unwrap_or_else(|| Arc::new(item.clone())))
            .collect();
        self.set_collection(key, records);
    }
}

/// Whether `shared` holds `item`, by pointer first: records shared with an earlier document need no deep comparison.
pub fn same(shared: &Value, item: &Value) -> bool {
    std::ptr::eq(shared, item) || shared == item
}

/// Whether two record lists hold the same records in the same order.
pub fn same_records(left: &[Arc<Value>], right: &[Arc<Value>]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| same(left, right))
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
        self.presentations()
            .iter()
            .find(|item| &item["id"] == id)
            .map(|item| &**item)
    }
}
