//! The change history of the open workspace, for Undo, Redo and the History window. Every save ends in
//! `WorkspaceIoState::advance_revision`, which records here what that save changed. The history lives in memory:
//! it ends when another workspace opens or the app closes.

use super::{
    active_workspace, answer_workspace, argument, lock_workspace_io, native_ticker, workspace,
    workspace_document::{is_record_key, same, same_records, WorkspaceDocument},
    AppState,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const LIMIT: usize = 100;
/// Edits of the same records this soon after each other become one change, up to `MERGE_SPAN` in total.
const MERGE_GAP: Duration = Duration::from_secs(3);
const MERGE_SPAN: Duration = Duration::from_secs(30);

/// The content Undo covers, most telling first: the first changed key names the change. Screens, inputs, devices,
/// bindings and the live stage message are left out, so Undo never changes the routing or a live command.
const KEYS: [&str; 27] = [
    "themes",
    "libraries",
    "library",
    "mediaLibraries",
    "media",
    "playlist",
    "propFolders",
    "props",
    "masks",
    "stageLayouts",
    "macroCollections",
    "macros",
    "messages",
    "countdownTimers",
    "tickers",
    "clearGroups",
    "groupSettings",
    "groups",
    "slideLabels",
    "scheduledEvents",
    "plans",
    "audienceLooks",
    "layerTransitions",
    "transitionPresets",
    "mediaEffectPresets",
    "recordingPresets",
    "ccliTemplate",
];

type Side = Option<Arc<Value>>;

/// One record of a list, or a whole key when `id` is `None`.
#[derive(Clone)]
struct Change {
    key: usize,
    id: Option<String>,
    before: Side,
    after: Side,
}

impl Change {
    /// The value the workspace holds now and the one it gets.
    fn sides(&self, undo: bool) -> (&Side, &Side) {
        if undo {
            (&self.after, &self.before)
        } else {
            (&self.before, &self.after)
        }
    }
}

#[derive(Clone)]
struct Order {
    key: usize,
    before: Vec<String>,
    after: Vec<String>,
}

impl Order {
    fn sides(&self, undo: bool) -> (&[String], &[String]) {
        if undo {
            (&self.after, &self.before)
        } else {
            (&self.before, &self.after)
        }
    }

    /// Whether only the order changed, without added or removed records.
    fn moved(&self) -> bool {
        self.before.len() == self.after.len()
            && self.before.iter().collect::<HashSet<_>>() == self.after.iter().collect()
    }
}

struct Entry {
    id: u64,
    time: String,
    first: Instant,
    last: Instant,
    changes: Vec<Change>,
    orders: Vec<Order>,
    /// When it was undone, as a counter: Redo takes the highest.
    undone: Option<u64>,
}

#[derive(Default)]
pub(crate) struct History {
    path: PathBuf,
    base: Option<WorkspaceDocument>,
    entries: Vec<Entry>,
    counter: u64,
}

fn records(document: &WorkspaceDocument, key: &str) -> Option<Vec<(String, Arc<Value>)>> {
    let records: Vec<(String, Arc<Value>)> = if is_record_key(key) {
        document
            .collection(key)
            .iter()
            .map(|record| Some((record["id"].as_str()?.to_string(), record.clone())))
            .collect::<Option<_>>()?
    } else {
        document
            .fields()
            .get(key)?
            .as_array()?
            .iter()
            .map(|record| Some((record["id"].as_str()?.to_string(), Arc::new(record.clone()))))
            .collect::<Option<_>>()?
    };
    let ids: HashSet<&str> = records.iter().map(|(id, _)| id.as_str()).collect();
    (ids.len() == records.len()).then_some(records)
}

fn diff(before: &WorkspaceDocument, after: &WorkspaceDocument) -> (Vec<Change>, Vec<Order>) {
    let (mut changes, mut orders) = (Vec::new(), Vec::new());
    for (key, name) in KEYS.into_iter().enumerate() {
        let unchanged = if is_record_key(name) {
            same_records(before.collection(name), after.collection(name))
        } else {
            before.fields().get(name) == after.fields().get(name)
        };
        if unchanged {
            continue;
        }
        let (Some(old), Some(new)) = (records(before, name), records(after, name)) else {
            let whole = |document: &WorkspaceDocument| document.get(name).cloned().map(Arc::new);
            changes.push(Change {
                key,
                id: None,
                before: whole(before),
                after: whole(after),
            });
            continue;
        };
        let ids = |list: &[(String, Arc<Value>)]| -> Vec<String> {
            list.iter().map(|(id, _)| id.clone()).collect()
        };
        let (old_ids, new_ids) = (ids(&old), ids(&new));
        let mut old: HashMap<String, Arc<Value>> = old.into_iter().collect();
        for (id, value) in new {
            let previous = old.remove(&id);
            if !previous.as_ref().is_some_and(|old| same(old, &value)) {
                changes.push(Change {
                    key,
                    id: Some(id),
                    before: previous,
                    after: Some(value),
                });
            }
        }
        changes.extend(old.into_iter().map(|(id, value)| Change {
            key,
            id: Some(id),
            before: Some(value),
            after: None,
        }));
        if old_ids != new_ids {
            orders.push(Order {
                key,
                before: old_ids,
                after: new_ids,
            });
        }
    }
    changes.sort_by(|a, b| (a.key, &a.id).cmp(&(b.key, &b.id)));
    (changes, orders)
}

impl Entry {
    /// Whether these changes do exactly what undoing (or redoing) this entry does.
    fn equals(&self, undo: bool, changes: &[Change], orders: &[Order]) -> bool {
        self.changes.len() == changes.len()
            && self.orders.len() == orders.len()
            && self.changes.iter().zip(changes).all(|(own, other)| {
                (own.key, &own.id) == (other.key, &other.id)
                    && own.sides(undo) == other.sides(false)
            })
            && self
                .orders
                .iter()
                .zip(orders)
                .all(|(own, other)| own.key == other.key && own.sides(undo) == other.sides(false))
    }

    /// Whether `changes` continue this edit: the same records, without added, removed or moved parts.
    fn continues(&self, changes: &[Change], orders: &[Order], now: Instant) -> bool {
        let content = |change: &Change| match (&change.before, &change.after) {
            (Some(before), Some(after)) => shape(before) == shape(after),
            _ => false,
        };
        now - self.last <= MERGE_GAP
            && now - self.first <= MERGE_SPAN
            && self.orders.is_empty()
            && orders.is_empty()
            && self.changes.len() == changes.len()
            && self.changes.iter().zip(changes).all(|(own, other)| {
                (own.key, &own.id) == (other.key, &other.id) && content(own) && content(other)
            })
    }
}

/// The slides or items inside a record.
fn children(record: &Value) -> Option<(&'static str, &Vec<Value>)> {
    ["slides", "items", "itemIds", "itemFiles", "actions"]
        .into_iter()
        .find_map(|key| Some((key, record[key].as_array()?)))
}

fn child_id(child: &Value) -> Option<&str> {
    child["id"].as_str().or_else(|| child.as_str())
}

fn shape(record: &Value) -> Vec<(Option<&str>, usize)> {
    let objects = |slide: &Value| slide["layers"].as_array().map_or(0, Vec::len);
    let mut shape = vec![(None, objects(&record["slide"]))];
    if let Some((_, children)) = children(record) {
        shape.extend(
            children
                .iter()
                .map(|child| (child_id(child), objects(child))),
        );
    }
    shape
}

impl History {
    /// Starts at the workspace as it is now. Opening the same workspace again keeps its history.
    pub(crate) fn open(&mut self, path: &Path) {
        if self.path != path {
            self.entries.clear();
            self.path = path.to_path_buf();
        }
        self.base = workspace::shared_workspace(path).ok();
    }

    /// Takes over a save that is not an edit of this computer's operator.
    pub(crate) fn skip(&mut self, path: &Path) {
        if self.path == path {
            self.base = workspace::shared_workspace(path).ok();
        }
    }

    pub(crate) fn record(&mut self, path: &Path) {
        if self.path != path {
            return;
        }
        let next = workspace::shared_workspace(path).ok();
        let previous = std::mem::replace(&mut self.base, next);
        let (Some(before), Some(after)) = (previous, &self.base) else {
            return;
        };
        let (changes, orders) = diff(&before, after);
        if !changes.is_empty() || !orders.is_empty() {
            self.push(changes, orders);
        }
    }

    fn count(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    fn last_undone(&self) -> Option<usize> {
        (0..self.entries.len())
            .filter(|index| self.entries[*index].undone.is_some())
            .max_by_key(|index| self.entries[*index].undone)
    }

    /// Marks the last change as undone when `changes` take it back, as the editors' own Undo does.
    fn cancels(&mut self, changes: &[Change], orders: &[Order]) -> bool {
        let Some(index) = self
            .entries
            .iter()
            .rposition(|entry| entry.undone.is_none())
            .filter(|index| self.entries[*index].equals(true, changes, orders))
        else {
            return false;
        };
        self.entries[index].undone = Some(self.count());
        true
    }

    fn push(&mut self, changes: Vec<Change>, orders: Vec<Order>) {
        if let Some(index) = self
            .last_undone()
            .filter(|index| self.entries[*index].equals(false, &changes, &orders))
        {
            self.entries[index].undone = None;
            return;
        }
        if self.cancels(&changes, &orders) {
            return;
        }
        self.entries.retain(|entry| entry.undone.is_none());
        let now = Instant::now();
        let time = chrono::Local::now().format("%H:%M:%S").to_string();
        if let Some(mut last) = self
            .entries
            .pop_if(|last| last.continues(&changes, &orders, now))
        {
            for (own, next) in last.changes.iter_mut().zip(changes) {
                own.after = next.after;
            }
            if !self.cancels(&last.changes, &last.orders) {
                last.last = now;
                last.time = time;
                self.entries.push(last);
            }
            return;
        }
        let id = self.count();
        self.entries.push(Entry {
            id,
            time,
            first: now,
            last: now,
            changes,
            orders,
            undone: None,
        });
        if self.entries.len() > LIMIT {
            self.entries.remove(0);
        }
    }
}

/// The records of a document by key and id, without copying them.
struct Index<'a> {
    document: &'a WorkspaceDocument,
    records: Vec<HashMap<&'a str, &'a Value>>,
}

impl<'a> Index<'a> {
    fn new(document: &'a WorkspaceDocument) -> Self {
        let records = KEYS
            .into_iter()
            .map(|key| {
                document
                    .records(key)
                    .into_iter()
                    .flatten()
                    .filter_map(|record| Some((record["id"].as_str()?, record)))
                    .collect()
            })
            .collect();
        Self { document, records }
    }

    fn get(&self, change: &Change) -> Option<&'a Value> {
        match &change.id {
            Some(id) => self.records[change.key].get(id.as_str()).copied(),
            None => self.document.get(KEYS[change.key]),
        }
    }

    fn holds(&self, change: &Change, side: &Side) -> bool {
        match (self.get(change), side) {
            (Some(current), Some(side)) => same(side, current),
            (None, None) => true,
            _ => false,
        }
    }
}

/// Why this change cannot be taken back on its own now.
fn blocked(entry: &Entry, undo: bool, current: &Index) -> Option<&'static str> {
    let changed = entry
        .changes
        .iter()
        .any(|change| !current.holds(change, change.sides(undo).0))
        || entry
            .orders
            .iter()
            .filter(|order| order.moved())
            .any(|order| {
                let ids = current
                    .document
                    .records(KEYS[order.key])
                    .unwrap_or_default();
                !ids.iter()
                    .map(|record| record["id"].as_str().unwrap_or_default())
                    .eq(order.sides(undo).0.iter().map(String::as_str))
            });
    if changed {
        return Some("changed");
    }
    // Deleting media can move its file to the trash.
    let missing = entry.changes.iter().any(|change| {
        let (from, to) = change.sides(undo);
        KEYS[change.key] == "media"
            && from.is_none()
            && to
                .as_ref()
                .and_then(|media| media["sourcePath"].as_str())
                .map(Path::new)
                .is_some_and(|file| file.is_absolute() && !file.exists())
    });
    missing.then_some("missing")
}

/// Whether the value names one of `ids`, also as the theme in `theme::layout`.
fn mentions(value: &Value, ids: &HashSet<&str>) -> bool {
    match value {
        Value::String(text) => {
            ids.contains(text.as_str())
                || text
                    .split_once("::")
                    .is_some_and(|(theme, _)| ids.contains(theme))
        }
        Value::Array(values) => values.iter().any(|value| mentions(value, ids)),
        Value::Object(fields) => fields.values().any(|value| mentions(value, ids)),
        _ => false,
    }
}

/// Whether other changes use what this one removes, or removed what this one brings back.
fn dependent(entries: &[Entry], index: usize, undo: bool, current: &Index) -> bool {
    let entry = &entries[index];
    let own: HashSet<_> = entry
        .changes
        .iter()
        .map(|change| (change.key, &change.id))
        .collect();
    let others: Vec<&Change> = entries
        .iter()
        .enumerate()
        .filter(|(other, _)| *other != index)
        .flat_map(|(_, entry)| &entry.changes)
        .filter(|change| !own.contains(&(change.key, &change.id)))
        .collect();
    let removed: HashSet<&str> = entry
        .changes
        .iter()
        .filter(|change| change.sides(undo).1.is_none())
        .filter_map(|change| change.id.as_deref())
        .collect();
    let gone: HashSet<&str> = others
        .iter()
        .filter(|change| current.get(change).is_none())
        .filter_map(|change| change.id.as_deref())
        .collect();
    !removed.is_empty()
        && others
            .iter()
            .filter_map(|change| current.get(change))
            .any(|value| mentions(value, &removed))
        || !gone.is_empty()
            && entry
                .changes
                .iter()
                .filter_map(|change| change.sides(undo).1.as_deref())
                .any(|value| mentions(value, &gone))
}

/// The workspace with this change taken back or done again.
fn applied(
    entry: &Entry,
    undo: bool,
    document: &WorkspaceDocument,
) -> Result<WorkspaceDocument, String> {
    let mut next = document.clone();
    let keys: HashSet<usize> = entry
        .changes
        .iter()
        .map(|change| change.key)
        .chain(entry.orders.iter().map(|order| order.key))
        .collect();
    for key in keys {
        let name = KEYS[key];
        let changes = entry.changes.iter().filter(|change| change.key == key);
        if let Some(whole) = changes.clone().find(|change| change.id.is_none()) {
            match whole.sides(undo).1 {
                Some(value) => next.set_key(name, (**value).clone())?,
                None => {
                    next.fields_mut().shift_remove(name);
                }
            }
            continue;
        }
        let mut list = records(document, name)
            .ok_or_else(|| format!("Workspace {name} can no longer be undone."))?;
        let in_place = entry
            .orders
            .iter()
            .find(|order| order.key == key)
            .map(|order| order.sides(undo));
        let exact = in_place.is_some_and(|(from, _)| list.iter().map(|(id, _)| id).eq(from.iter()));
        let mut targets: HashMap<&str, Option<Arc<Value>>> = changes
            .filter_map(|change| Some((change.id.as_deref()?, change.sides(undo).1.clone())))
            .collect();
        list.retain_mut(|(id, value)| match targets.remove(id.as_str()) {
            Some(Some(target)) => {
                *value = target;
                true
            }
            Some(None) => false,
            None => true,
        });
        let order = in_place.map_or(&[][..], |(_, to)| to);
        for (at, id) in order.iter().enumerate() {
            if let Some(Some(value)) = targets.remove(id.as_str()) {
                let position = order[..at]
                    .iter()
                    .rev()
                    .find_map(|before| list.iter().position(|(id, _)| id == before))
                    .map_or(0, |index| index + 1);
                list.insert(position, (id.clone(), value));
            }
        }
        if exact {
            let positions: HashMap<&str, usize> = order
                .iter()
                .enumerate()
                .map(|(index, id)| (id.as_str(), index))
                .collect();
            list.sort_by_key(|(id, _)| positions.get(id.as_str()).copied());
        }
        let values = list.into_iter().map(|(_, value)| value);
        if is_record_key(name) {
            next.set_collection(name, values.collect());
        } else {
            next.set_key(name, values.map(|value| (*value).clone()).collect())?;
        }
    }
    // A changed theme refreshes the presentations only when their list was touched as well.
    next.presentations_mut();
    Ok(next)
}

fn name(record: &Value) -> Option<&str> {
    ["title", "name", "label"]
        .into_iter()
        .find_map(|key| record[key].as_str().filter(|name| !name.is_empty()))
}

/// What the History window shows: the kind and name of the content, and what happened to it.
fn describe(entry: &Entry) -> Value {
    let action = |change: &Change| match (&change.before, &change.after) {
        (None, _) => "added",
        (_, None) => "removed",
        _ => "changed",
    };
    let Some(main) = entry
        .changes
        .iter()
        .min_by_key(|change| (action(change) == "changed", change.key))
    else {
        let key = entry.orders.first().map(|order| KEYS[order.key]);
        return json!({ "key": key, "action": "moved", "count": 0 });
    };
    let count = entry
        .changes
        .iter()
        .filter(|change| change.key == main.key && action(change) == action(main))
        .count();
    let mut described = json!({
        "key": KEYS[main.key],
        "action": action(main),
        "name": main.after.as_ref().or(main.before.as_ref()).and_then(|record| name(record)),
        "count": count,
    });
    if let (1, Some(before), Some(after)) = (count, &main.before, &main.after) {
        if name(before) != name(after) {
            described["renamed"] = json!(name(before));
        }
        if let (Some((kind, old)), Some((_, new))) = (children(before), children(after)) {
            let old_ids: Vec<_> = old.iter().filter_map(child_id).collect();
            let new_ids: Vec<_> = new.iter().filter_map(child_id).collect();
            let known: HashMap<_, _> = old
                .iter()
                .filter_map(|child| Some((child_id(child)?, child)))
                .collect();
            let changed: Vec<usize> = new
                .iter()
                .enumerate()
                .filter(|(_, child)| {
                    child_id(child)
                        .and_then(|id| known.get(id))
                        .is_some_and(|old| old != child)
                })
                .map(|(index, _)| index + 1)
                .collect();
            let missing = |ids: &[&str], from: &[&str]| {
                let from: HashSet<_> = from.iter().collect();
                ids.iter().filter(|id| !from.contains(id)).count()
            };
            let (added, removed) = (missing(&new_ids, &old_ids), missing(&old_ids, &new_ids));
            described["slides"] = json!(kind == "slides" && KEYS[main.key] == "library");
            described["added"] = json!(added);
            described["removed"] = json!(removed);
            described["moved"] = json!(added + removed == 0 && old_ids != new_ids);
            described["changed"] = json!(changed);
        }
    }
    described
}

pub(crate) fn list(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let path = active_workspace(state, argument(args, 0)?)?;
    let io = lock_workspace_io(state)?;
    io.require_active(&path)?;
    let document = workspace::shared_workspace(&path)?;
    let current = Index::new(&document);
    let entries: Vec<Value> = io
        .history
        .entries
        .iter()
        .rev()
        .map(|entry| {
            let undone = entry.undone.is_some();
            let mut described = describe(entry);
            described["id"] = json!(entry.id);
            described["time"] = json!(entry.time);
            described["undone"] = json!(undone);
            described["blocked"] = json!(blocked(entry, !undone, &current));
            described
        })
        .collect();
    Ok(json!({ "entries": entries }))
}

/// Takes one change back (`undo`) or does it again. Without an id this is the last one that can be.
pub(crate) fn change(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let path = active_workspace(state, argument(args, 0)?)?;
    let undo = argument(args, 1)?
        .as_bool()
        .ok_or("A history change needs a direction.")?;
    let id = match argument(args, 2)? {
        Value::Null => None,
        id => Some(id.as_u64().ok_or("A history change id must be a number.")?),
    };
    let mut io = lock_workspace_io(state)?;
    io.require_active(&path)?;
    let before = workspace::shared_workspace(&path)?;
    let current = Index::new(&before);
    let entries = &io.history.entries;
    let fits = |entry: &Entry| entry.undone.is_none() == undo;
    let found = match id {
        Some(id) => entries
            .iter()
            .position(|entry| entry.id == id && fits(entry)),
        None => (0..entries.len())
            .filter(|index| fits(&entries[*index]))
            .filter(|index| blocked(&entries[*index], undo, &current).is_none())
            .max_by_key(|index| (entries[*index].undone, *index)),
    };
    let reason = match found {
        None => Some("empty"),
        Some(index) => blocked(&entries[index], undo, &current)
            .or_else(|| dependent(entries, index, undo, &current).then_some("dependent")),
    };
    let (Some(index), None) = (found, reason) else {
        return Ok(json!({ "changed": false, "blocked": reason, "revision": io.revision(&path) }));
    };
    let next = applied(&entries[index], undo, &before)?;
    let tickers = (next["tickers"] != before["tickers"])
        .then(|| native_ticker::validate_collection(&next["tickers"]))
        .transpose()?;
    drop(current);
    let saved = workspace::save_read_document(&path, next, &json!({}))?;
    if let Some(tickers) = tickers {
        native_ticker::runtime()
            .lock()
            .map_err(|_| "Ticker service is unavailable.")?
            .reconcile(&path, &tickers);
    }
    let revision = io.advance_revision_unrecorded(&path);
    let undone = undo.then(|| io.history.count());
    let entry = &mut io.history.entries[index];
    entry.undone = undone;
    // A save can normalize what it stores; the way back starts from what is stored.
    let current = Index::new(&saved);
    for change in &mut entry.changes {
        let stored = current.get(change);
        let side = if undo {
            &mut change.before
        } else {
            &mut change.after
        };
        if !side
            .as_ref()
            .zip(stored)
            .is_some_and(|(side, stored)| same(side, stored))
        {
            *side = stored.cloned().map(Arc::new);
        }
    }
    let mut response = json!({ "changed": true, "entry": describe(entry), "revision": revision });
    answer_workspace(&mut response, Some(before), true, &saved);
    drop(io);
    super::remote_controls::prime_workspace_cache(&path, revision)?;
    Ok(response)
}
