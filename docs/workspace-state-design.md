# Workspace state design

Status on 2026-12-31: phases 1 and 2 are implemented (`crates/orbit-app/src/state/workspace.rs`), phase 3
is partly implemented, and later phases are proposals. The implementation differs from the plan below:

- `Snapshot::parse` compares each key with the last adopted workspace on the background thread and
  reuses equal keys with their version, so only changed keys are copied and marked as changed. Media
  saves apply their own answer instead of reading the workspace again. Most mutations answer with the
  changed keys only; phase 3 lists the calls that still answer with the whole workspace.
- `Workspace::revision()` is a fingerprint of the key versions, so an answer equal to what is shown
  does not rebuild the output scene. The media bin and theme picker compare the versions of their keys.
- `WorkspaceRead` is a marker over `Index<&str>`, so the helpers kept their `workspace["key"]` bodies.
  It is implemented for `Value` and `Workspace` only: a `serde_json::Map` panics on a missing key.
- The slide-edit previews in `orbit_host::authoring` copy the two or three keys they read into a map,
  because the host functions they call still take a `Map`.

## Problem

The UI keeps the active workspace as one `Arc<serde_json::Value>` in
`Content.workspace` (`crates/orbit-app/src/state/slices.rs`). Dozens of views,
the scene builder, the raster cache and the automation runner hold clones of
that `Arc`. Any edit therefore deep-copies the whole tree (`Arc::make_mut`),
and replacing it frees the whole old tree.

Measured in a debug build on a real workspace:

- one `make_mut` after a screen toggle: ~430 ms on the UI thread;
- dropping the old tree plus the response: ~150–200 ms.

Commit `6babaecc` moved both off the UI thread (`set_workspace_keys`,
`key_edits`, background drop in `apply_canonical`). The UI no longer stalls,
but a saved value now appears a little later (up to ~0.4 s in debug), and every
reader that should show a pending value must call `workspace_key` instead of
indexing the workspace. That is a rule every future feature must remember.

There are two more problems:

- **No change detection.** Views can tell *that* the workspace changed (a new
  `Arc`), not *what* changed. The scene builder keys its cache on
  `Arc::as_ptr(&content.workspace)`, so a timer edit invalidates scene, media
  and cue work alike.
- **Whole-list writes.** Several saves send a complete collection
  (`saveMediaSettings`, `saveMediaLibraries`, array patches through
  `saveWorkspaceContent`) and the UI reconciles with a three-way merge
  (`media::model::merge_media`). That works for one operator. With two editors
  it is the main source of lost updates.

## Goals

1. Any workspace edit costs microseconds on the UI thread, so edits apply
   synchronously again and the background helper can be removed.
2. Views can see which top-level key, and later which record, changed.
3. Edits are expressed as small operations on records with stable IDs, so the
   same path can later carry edits from other operators.

## Non-goals

- No change to the SQLite format or the workspace schema version.
- No collaboration protocol in this project. It only has to keep that path open
  (see "Toward collaboration").
- No new dependency. `Arc`, `HashMap` and `serde_json` are enough at our data
  sizes. `im` or `rpds` would only matter for collections with tens of
  thousands of records.

## What already exists

- **Host storage is already per record.** SQLite has one table per collection,
  plus `workspace_records`: a UUID, a per-record revision, a position, a content
  hash and the payload. A `change_log` records create, update and delete
  operations (`crates/orbit-host/src/workspace_storage.rs`). Unchanged
  collections are not rewritten.
- **Many writes are already semantic intents**: `mutateScreenConfig`,
  `mutateCountdownTimers`, `mutateProps`, `mutateStageContent`,
  `mutateGroupSettings`, `mutateMediaLibrary`. The host validates and applies
  them under a revision check.
- **`Snapshot` derives typed views** (`collections::model::Snapshot`):
  libraries, `Items` (already an `Arc` list with an index), playlists and
  themes. The raw tree stays available as `Snapshot.raw`.
- **Readers.** About 163 sites in 59 files read `workspace[...]` directly.
  The most read keys are `media` (21), `library` (17), `countdownTimers` (16),
  `videoInputs` (12) and `macros` (11). Host helpers such as
  `effective_workspace_screens`, `slide_theme` and `plan_props_mutation` take
  `&Value`.
- `serde_json` is built with `preserve_order` (feature unification through
  `orbit-host`). Object key order matters: group order follows it.

## Target model

### Layer 1: a workspace of shared slots

```rust
// orbit-app/src/state/workspace.rs
#[derive(Clone)]
pub struct Workspace(Arc<Inner>);

struct Inner {
    path: String,
    revision: u64,
    slots: IndexMap<String, Slot>,   // preserves the key order of the host document
}

#[derive(Clone)]
struct Slot {
    value: Arc<Value>,
    version: u64,                    // bumps when this key changes
}
```

- Cloning a `Workspace` is one refcount.
- Changing one key copies the slot map (about 40 entries of an `Arc` and a
  `u64`) and swaps one `Arc`. The other keys are shared with the previous
  version.
- `impl Index<&str> for Workspace` returns `&Value` (`&Value::Null` for a
  missing key, like `Value`). Existing `workspace["media"]` reads therefore keep
  compiling. Only the type of `Content.workspace` and of the few holders
  (`runner::Facts`, `canvas::raster`, `output::scene`, `theme_picker`) changes.
- `workspace.version(key)` replaces pointer comparisons. The scene builder and
  views compare the versions of the keys they actually use.
- `IndexMap` comes from `serde_json`'s own `preserve_order` map type, so no new
  dependency is needed. Otherwise a `Vec<(String, Slot)>` is enough for
  ~40 keys.

The host helpers that take a whole workspace get a small read trait in
`orbit-host`. The host stays free of UI types:

```rust
pub trait WorkspaceRead {
    fn key(&self, key: &str) -> &Value;
}
impl WorkspaceRead for Value { fn key(&self, key: &str) -> &Value { &self[key] } }
```

`effective_workspace_screens`, `effective_workspace_audio_inputs`,
`slide_theme`, `slide_theme_ref`, `plan_props_mutation` and `ccli_slide` switch
from `&Value` to `&impl WorkspaceRead`. Their bodies change from
`workspace["x"]` to `workspace.key("x")`.

### Layer 2: records inside large collections

The collections that are big or edited by more than one person become
record maps:

| Key | Record ID | Why |
| --- | --- | --- |
| `library` (presentations) | item id | largest data; slide edits |
| `media` | asset id | most-read key; whole-list saves today |
| `mediaLibraries`, `libraries`, `playlist` | id | tree edits, drag and drop |
| `themes` | id | heavy, edited apart from content |

```rust
struct Collection {
    order: Arc<Vec<Id>>,
    records: Arc<HashMap<Id, Record>>,   // Record { value: Arc<Value>, revision: u64 }
    version: u64,
}
```

- Changing one record clones the map of `Arc`s: a pointer copy per record,
  tens of microseconds for thousands of records. No JSON is copied.
- Readers of these keys move to `workspace.records("media")`, `.get(id)` and
  `.ordered()`. During the move, `Index` still serves a lazily built array
  (`OnceLock<Value>`, rebuilt only when that collection changed). Readers keep
  working, and each migrated reader stops paying for that array.
- `Snapshot` and `Items` read from the record map directly instead of
  re-parsing the whole tree.

Small keys (`countdownTimers`, `props`, `macros`, settings-like objects) stay
layer-1 slots until a reason appears.

### Write path: operations instead of trees

```rust
pub enum Op {
    SetKey   { key: String, value: Value },
    Put      { collection: String, id: Id, value: Value, after: Option<Id> },
    Patch    { collection: String, id: Id, fields: Map<String, Value>, base: u64 },
    Remove   { collection: String, id: Id, base: u64 },
    Move     { collection: String, id: Id, after: Option<Id> },
}
```

- The host keeps its semantic intents. It validates them, expands them into
  `Op`s, commits them in one transaction (which already feeds
  `workspace_records` and `change_log`) and returns
  `{ revision, ops }` instead of the whole workspace.
- The UI applies the returned ops to its `Workspace`. This is the only way
  confirmed data enters the UI. Full documents are read only on load and on
  workspace switch.
- `base` is the record revision the editor saw. A `Patch` or `Remove` against a
  newer record is a conflict for that record only, not a stale-revision error
  for the whole workspace.

### Optimistic edits

```rust
struct Content {
    confirmed: Workspace,
    pending: Vec<(Token, Vec<Op>)>,
    shown: Workspace,                 // confirmed + pending, rebuilt in microseconds
}
```

- A local edit pushes ops to `pending` and rebuilds `shown` at once. The host
  call runs on the workspace lane as today.
- A response removes its token, applies the confirmed ops to `confirmed` and
  rebuilds `shown`. A failure drops the token, so the edit visibly rolls back,
  and reports the error.
- This replaces `key_edits`, `workspace_key`, `set_workspace_keys(_then)`, the
  background clone, the retire thread in `apply_canonical`, the media bin's
  `Reorder` baseline and `merge_media`.

## Toward collaboration

This design does not build collaboration. It makes sure the step after it does
not need another rewrite:

- **One way in.** Local confirmations and remote edits arrive as the same
  `Op`s. A remote op is a host event, applied to `confirmed`, after which the
  pending local ops are re-applied on top. This is the usual "rebase pending
  on confirmed" model.
- **Record UUIDs** in `workspace_records` are already stable across machines.
  Ops on shared workspaces use those UUIDs, not local IDs.
- **Ordering authority.** The recommendation is a central sequencer: the
  session host or a server orders ops and assigns revisions. Conflicts are
  resolved per field with last writer wins, and a rejected `base` makes
  the editor rebase. This fits presentations, playlists and media, where
  conflicts are rare and coarse.
- **Rich text.** When two people must type in the same slide text at once, use
  a CRDT for that text only. `loro` is already a dependency of `orbit-host`
  (for ProPresenter 22 parsing), so this adds nothing new.
- **Out of the workspace.** Live state (takes, timer runs, outputs) and
  machine settings stay outside the op stream, as today.

## Phases

Each phase ships on its own and keeps `npm run check` and `npm run test:e2e`
green.

0. **Measure in release.** Time `make_mut`, the response clone and the drop
   on a large scratch workspace. If the visible delay is one or two frames, the
   urgency of phase 1 drops, but phases 1–3 are still the way toward
   collaboration.
1. **Slot workspace.**
   - Add `Workspace`, `Index`, `version(key)` and `WorkspaceRead`.
   - Switch `Content`, `Snapshot.raw`, the scene builder, the raster cache,
     the runner `Facts` and the theme picker to it.
   - Make edits synchronous again.
   - Remove `key_edits`, `workspace_key`, `set_workspace_keys(_then)`, the
     `acknowledge_screens` fast path in `output/windows.rs` and the retire
     thread.

   Mostly mechanical. The readers keep their syntax.
2. **Changed keys only.**
   - Host responses carry the keys a mutation changed instead of the whole
     workspace. The host already knows which collections it wrote.
   - ~~Remove the extra `readWorkspaceSnapshot` after non-light media saves.~~ Done.
   - The scene builder and views compare key versions.
3. **Records and ops.**
   - Started. `orbit_host::workspace_ops` has `Op` (`Put` of a whole record and
     `Remove`), `apply` and `diff`. The host method `applyWorkspaceOps`
     applies ops to the current workspace and answers with the confirmed ops.
     `Content` keeps pending ops over confirmed keys (`push_ops`,
     `confirm_ops`, `reject_ops`, `set_confirmed_key`). Every media bin list
     edit is sent as ops; the bin's `Reorder` baseline and its list merging are
     gone. `applyWorkspaceOps` stores media through `save_media_records`, which
     reads and writes only the media index (the `media` table, `mediaIndex` in
     the metadata and their record index) instead of the whole workspace:
     about 60 ms instead of 5 s on a 130 MB workspace. It reads the whole
     workspace only to validate audio marker targets.
   - Whole-workspace saves (every library and playlist intent) validate object
     links only on changed records and no longer re-read and re-resolve the
     saved document: the changed records are resolved from their stored form.
     `read_workspace` keeps the last read or saved document in memory, keyed by
     the database file and SQLite's file change counter, so an edit does not
     read the workspace again. On a 130 MB workspace a presentation edit went
     from about 7 s to 3.7 s in release. What remains is mostly whole-document
     copies (the read copy, `previous`, the patch, the stored form, the cache
     and the response), which only record maps in the host remove.
   - Presentation edits (`mutateItem`) are saved as one record: the host edits
     the presentation from the cached document without copying it, writes its
     `presentations` row, its record index entry and the changed metadata keys
     (`updatedAt`, theme assignment) and updates the cached document in place.
     With the `"records"` answer argument the host answers with only
     `{record: {index, item}, keys}`; the UI swaps that presentation into its
     confirmed library and parses only that item. About 0.3 s instead of 3.7 s
     on a 130 MB workspace. Arrangement edits take the same path (about
     70 ms), unless deleting an arrangement changes playlist entries; then the
     host answers with the whole workspace. The UI sends `"records"` with every
     library mutation and reads whichever answer comes back. It still copies
     the whole library array per edit until it keeps records itself.
   - Whole-workspace saves take the stored document from memory as their
     `previous` instead of copying it, build no stored form for record tables
     whose records did not change, and write only changed rows and record
     index entries: a record that only moved gets a position update instead
     of being serialized and hashed again. Renaming a library went from 2.0 s
     to 1.0 s, deleting a presentation from 5.2 s to 3.5 s. A deletion still
     rewrites every following row, because SQLite rewrites a whole row to
     change its position.
   - Library and playlist mutations sent with `"records"` answer with the
     top-level `keys` the save changed instead of the whole workspace, with
     the library as its `order` and the presentations it `put`. The UI applies
     them to its confirmed workspace off the UI thread and parses only the
     presentations that changed; an answer built on a confirmed workspace that
     changed meanwhile reads the workspace instead. Answering with the whole
     workspace remains for callers that do not ask for records and for saves
     that remove a key.
   - Memory: the Remote control cache shares the document the workspace keeps
     in memory, the search index gets one search text per presentation
     instead of copies of all documents, and the UI's presentations
     point into the confirmed library instead of holding their own copies. On
     a 130 MB workspace the UI process went from about 2.3 GB to 1.4 GB at rest.
   - Presentations are shared records. The host keeps its document as
     `WorkspaceDocument`: the other keys, plus the presentations as
     `Arc<Vec<Arc<Value>>>`, with the `library` list built only when a caller
     reads it. The UI's `library` slot holds the same records (taken from the
     host's cache when they are equal), and `Items` share them. A saved record
     replaces one `Arc`; a library answer builds a new list of `Arc`s that keeps
     the unchanged records. Remote control, cue paths and app dialogs look up
     presentations through `WorkspaceRead::presentation` and
     `presentation_records`, so neither side builds the library list in normal
     use. Live heap at rest went from about 1.0 GB to 0.65 GB on the same
     workspace. Still built: the list once at load and by any reader of
     `workspace["library"]` (until the next library change).
   - Whole-workspace saves work on a `WorkspaceDocument` too. The library and
     playlist intents, `saveWorkspaceContent` and the other partial saves start
     from the cached document, replace only the records they change, and get
     the saved document back. Change detection, storage snapshots and the theme
     refresh compare records by pointer first, so unchanged presentations cost
     nothing; with the record index ready, storage receives only the id of an
     unchanged presentation. Object links, stage previews and charts are
     validated on changed records only, like object links before. On the
     130 MB workspace renaming a library went from 0.87 s to 0.10 s, moving
     presentations from 1.24 s to 0.07 s, copying them from 2.4 s to 0.11 s and
     creating a playlist from 0.70 s to 0.06 s. Callers of `save_workspace`
     that answer with the whole workspace still copy it once.
   - Stored positions only order records; they need not be contiguous. A save
     keeps a record's stored position while the order stays increasing, so
     removing or appending records rewrites no other row, record index entry
     or change log entry. Deleting presentations went from 3.0 s to 0.09 s.
     A one-presentation save keeps the position it finds.
   - In the host, `themes` and `media` are records too, like `library`.
     Change detection, the theme refresh and storage compare them by pointer
     and copy only changed ones; validators and theme lookups read the
     records through `ThemeList` and record slices instead of a list. The
     whole-document map (`keys()`) is built only for the presentation edits
     that read themes or media through a map. On the same workspace a small
     save went from 53 ms to 16 ms, a presentation edit from 49 ms to 10 ms
     and renaming a library from 0.10 s to 0.05 s. The UI still keeps
     `themes` and `media` as one shared value each, separate from the host's
     records.
   - A save that changes the media rebuilds only the media and media
     libraries from the new media index; the other records do not depend on
     it, so it no longer resolves the whole stored document (1.3 s to 0.03 s).
     A theme save refreshes only presentations that changed or have assigned
     slides without a theme snapshot (0.38 s to 0.10 s).
   - Countdown timers, props, masks, stage content, media libraries, theme
     and mask saves, theme deletes and single library item saves start from
     the cached document instead of reading the workspace as one value, and
     save it as a document. Each took about 0.95 s (read 0.3 s, save 0.5 s,
     free 0.13 s) and now takes 0.02 to 0.1 s. Media library saves and
     mutations answer with `media` and `mediaLibraries` only.
   - `save_workspace` answers with the saved `WorkspaceDocument`. Tickers,
     Bible presentations, Keynote, PowerPoint, bundle and archive imports,
     group settings, slide labels and key mappings answer with the `keys` and
     `library` they changed (`answer_workspace`); the UI applies those to its
     confirmed workspace (`Runtime::apply_changed_keys`), also for writes
     through `services::call`, which read the whole workspace again before.
     Imports that add one presentation put that record and theme instead of
     replacing the lists. Capture presets answer with the presets and media
     relinking, forgetting and thumbnails with the media; those edits read only
     the media. A ticker save went from about 0.95 s plus a second whole read
     in the UI to 0.05 s.
   - Mask mutations and theme deletes answer with the keys they changed too.
     Views that write and then read the workspace (the canvas editors for
     themes, slides, masks, props, stage layouts and the CCLI template,
     transition favorites, chord charts, song metadata, triggers, media
     edits) read only the keys and the one presentation they check
     (`readWorkspaceKeys`, 26 ms instead of 265 ms for the whole workspace)
     and apply the answer to the confirmed workspace
     (`Runtime::answered_snapshot`) instead of reading the whole workspace
     again. Routing saves (screen configuration, audio and video inputs) save from
     the cached document too (about 0.8 s to 0.06 s), and `readWorkspaceKeys`
     gives `screenConfig` and `audioInputs` with this computer's routing.
     Still whole: bundle export, the bundle, PowerPoint and archive import
     saves, and the full read after a revision conflict.
   - Still open: `Patch` with a base revision, record maps for the other
     collections, theme and media records in the UI, and the other library
     and playlist intents.
   - Introduce `Op` and record collections for `media` and `mediaLibraries`
     first, then `library`, `playlist` and `themes`.
   - Convert whole-list saves (`saveMediaSettings`, `saveMediaLibraries`,
     array patches in `saveWorkspaceContent`, `automation::save::content`) to
     ops.
   - Add the `pending`/`confirmed` model.
4. **Collaboration.** A separate project that builds on the op stream.

## Risks and checks

- **Key order.** The slot map must keep the host document order. Groups and
  the slide labels depend on it.
- **`Index` on a missing key** must keep returning `Null`, not panic. A missing
  required key is still an error where it is parsed (`Snapshot::parse`), not a
  default.
- **Hidden whole-tree consumers.** Some code serializes or forwards the full
  workspace: imports, remote MCP and the output-process scene. Phase 1 must list
  them and give them an explicit `to_value()` that is clearly expensive, not an
  implicit conversion.
- **E2E coverage.** The five workflows rename a presentation, add slides, import
  media, copy a workspace and present live. They do not reorder or delete media
  or edit screens and timers; check those by hand after changing phases 1–3.
  Collaboration will need its own decision on test scope.

## Open questions

- Should `Workspace` live in `orbit-host`? Then host and UI share the type, and
  the host can return a `Workspace` without a JSON round trip. That would also
  remove the `WorkspaceRead` trait.
- Which collections are big enough on real customer workspaces to justify
  layer 2 now? Measure the record counts in phase 0.
- Will the remote MCP and Companion APIs expose ops? That would give external
  tools the same fine-grained events.
