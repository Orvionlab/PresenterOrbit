# Architecture and data flow

This guide describes the boundaries between the GPUI app, shared UI controls,
native host services, and program output. See the [design system](design-system.md)
for UI conventions and the [maintenance guide](maintenance-guide.md) for
contributor checks.

## Runtime ownership

```text
GPUI views (crates/orbit-app/src/<feature>/)
    │ state entities, intents
    ▼
Controllers and pure helpers (crates/orbit-app/src/state/, <feature>/)
    │ Host::invoke(method, args) off the UI thread, canonical result back
    ▼
Host (crates/orbit-host/)
    ├── workspace/settings storage and revisions
    ├── persisted settings validation and normalization
    ├── presentation timer and automation scheduling clocks
    ├── native output RSS fetching, caching, and scene resolution
    ├── output windows and screen routing (WindowSystem trait)
    ├── audio and native NDI output
    └── native dialogs and shell integration (DesktopIntegration trait)
```

Program output runs in a separate process (`crates/orbit-app/src/output_process/`); the UI process
is the host's `OutputRole::Controller` and is the only writer of workspace and settings files.

- GPUI views own rendering, focus, and direct user interaction. They never call storage or
  output services directly and keep domain rules out of `Render` implementations.
- Controllers own selection, state normalization, persistence decisions, and cross-state
  behavior. Rust owns normalization at native persistence and network boundaries.
- UI state is a set of GPUI entities (`orbit-app/src/state/`); a change re-renders only the
  views that observe that entity.
- Host calls block, so the UI calls them from `cx.background_spawn` and drops stale results.
- The program monitor uses a separate authenticated loopback connection to the output
  process. Each active surface retains the latest submitted layers after video delay,
  before display HDR encoding. NDI retains the BGRA buffer handed to its sender.
  The monitor thread scales the newest picture outside the presentation lock.
  A framed BGRA reply carries one picture, a single zero byte signals an unchanged
  picture, and an empty packet requests local composition. A hidden display with
  a video background uses the output process's program clock and decoder at the
  configured canvas resolution. Live and inactive previews use the same Lanczos2
  filter to scale the composed canvas to the monitor size. The UI composes
  other inactive screens and combined canvases locally. Mirrored layouts use the first assigned device.
- Freeze holds the scenes on air, not the last picture. Windows, NDI, recording and program audio keep
  composing the held scenes with their own playback clocks, so media continues, while new scenes and
  transport commands reach only the preview. A changed `freezeReset` count returns the preview clocks to
  the held ones.
  The preview keeps showing the program monitor until its own scene differs from the held one. When the
  local compositor takes over, the last program picture stays until its first video frame is decoded.
- Imported fonts live in `Fonts` in the application data folder (`crates/orbit-host/src/native_fonts.rs`). Only the UI
  process writes there. The output process checks the folder when it receives a scene.
- The host keeps its `Value`-based dispatcher (`Host::invoke`, `crates/orbit-host/src/host_api.rs`);
  it validates every payload.
- Native settings responses are normalized before they cross the bridge. The
  theme editor may request an explicit RSS preview through the typed bridge;
  program output instead resolves selected theme-slide RSS in Rust through a
  bounded last-good cache and never mutates the accepted raw snapshot.
- `updateOutputScene` is the single accepted state boundary for program output
  and remote status. Rust owns the v2 session/sequence protocol, full/patch
  cache, native revision, canonical hash, scene construction, and derives the
  `/api/v1/status` payload and automation cue targets from that same accepted
  snapshot. The UI only collects state and computes cheap top-level
  patches. Rust executes remote clear and live-slide navigation commands under
  that same coordinator and sends revisioned patches back to a connected
  authoring store. Document/playlist item navigation remains UI-owned;
  the UI does not construct or push a second remote-status projection.
  The coordinator captures each live prop definition at take time and reuses
  it for scene rebuilds until the prop is cleared. Macro media settings are
  scoped to the current media selection.
  The controller also keeps the settings that media, music and video input items had
  at their take in `heldMedia`. Edits in the media bin reach the outputs at the next
  take. Relinking a file and applying a motion design do reach media on air.
  Audience scenes composite active announcements over the main slide when
  the look enables announcements. A manual announcement also enables its
  layer on the previewed audience screen for that take. Clearing the player
  leaves saved looks intact. Announcement-only screens use the same player
  as their base scene. Direct takes during a destination-only save resolve
  against the committed workspace cache and the active output snapshot.
  The announcement video transport reads the output process clock and scopes
  seeks to the active announcement selection across both forms of audience
  output. Slide rotation remains on the announcement player clock.
- The motion background editor uses the host renderer for its preview, video loops,
  and live backgrounds. The controller saves rendered video or a live design with
  a PNG cover through the workspace revision lane. Audience scenes carry the live
  design of the selected background to the native compositor, which renders it at
  up to 30 frames per second with a 1920-pixel long edge and scales it to the output
  on the graphics card. Outputs of the same size share one finished picture, which is at most
  20 ms old for a design that follows sound. Outputs of other sizes share the drawing when it runs
  at the same shader size, and each scales and reads it for itself. Effects and color adjustments on moving media, in
  backgrounds and in slides, are computed once per picture and shared by the display and NDI
  compositors (`shared_background.rs`);
  media effect chains run on the graphics card (`native_media_effects/effects.wgsl`), and on
  the processor for small pictures, without a usable adapter, or until the shader is ready, so a change
  to an effect goes in both; photos with a moving effect are first reduced to what the largest output needs;
  all per-pixel work runs on one group of threads (`worker_pool.rs`). Applying edits replaces
  the saved design on the same media ID, so the active selection stays in place.
  The gallery uses native adaptations of the Peek MBG Designer shaders and preset data.
  WGPU renders the GLSL into an offscreen texture, with reduced-resolution optics when
  enabled. The preview, video encoder, and native compositor consume the same BGRA frames.
  The UI starts shader compilation in the background when its main window opens, and the output
  process does so once a workspace holds a live design. The compositor
  holds the outgoing picture if a shader is still compiling at the time of a take.
  No browser runtime is needed to edit or play these designs.
  A video save reports the number of frames submitted to FFmpeg, then finalizes the asset
  and commits it to the workspace. PNG stills use the current preview position.
  A background is a chain: up to six ordered layers, up to three ordered filters, then the
  palette and output size. A layer is a scene, an effect, or a media file or live video input,
  with its own blend mode, warp, filter, position, speed and, for scenes, an optional palette.
  Lighten, Overlay and Difference read the picture below the layer, so they draw into a second
  picture. The layer shader prepares Over, Mask and Cut for a plain mix. `CATALOG` and
  `FINISHES` in `presets.rs` list what the pickers offer. Designs from before the chain keep
  their stored form; `Design::chained` turns their base look into the first layer and their
  finish into the first filter when they are opened or rendered. It also moves the angle of the
  design to the rotation of its scenes. Such a design can hold more than
  six layers, and all of them still render.
  The design also stores its folder, favorite flag, light and subject positions, caption,
  audio response, and timer settings. Gallery filters,
  pinned factory presets, recent choices and generated alternatives belong
  to the current editor session. Each saved design supplies a reusable palette.
  The gallery generates thumbnails in batches and animates the hovered preset.
  Each visible layer renders into its own texture and the graphics card blends those in order.
  Each visible filter is one more pass over the picture so far. Lens processing and color grading
  follow, and timer graphics are drawn last. The host rasterizes the caption once per renderer and composites
  its glyphs over the frame. Surface projection uses local luminance to modulate and
  displace the caption. Optional live slide projection uses the underlying image to
  warp the slide before the compositor draws foreground video and later overlays.
  Image, video and live input layers store workspace IDs. The editor, save worker and scene
  builder resolve those references for rendering. The shader samples a texture array
  in layer order. The words of a text layer are rasterized into the same array. A live video
  input requires live mode and shares the capture of the process that renders it. Video frames come from the native decoder without an audio player.
  An independent timer uses the preview position, the encoded frame index or the
  elapsed time since the live selection first rendered. A timed video plays once.
  A linked timer requires live mode and reads the existing timer run from the scene's
  linked text context. Scrubbing in the editor never controls the live clock. The
  controller arms an optional end macro for the selected live media ID and selection
  generation. A different selection or timer definition cancels the pending action.
  The independent macro clock starts at selection and rendering starts on the first frame.
- Audio visualizers read eight smoothed bands from the output process. Each band is scaled to
  its own recent quiet and loud levels, updated every 10 ms, and falls back quickly after a
  beat. A live design that follows sound renders at up to 60 pictures per second. Its program
  preview always comes from the output process, also without an open output. Routed playback
  supplies program, music and individual track readings. Each configured, active input
  supplies separate readings on its capture bus. An input that plays on the main output also
  counts toward the program reading and the program meters. Selecting a live input opens
  its capture silently, in the editor and while the background is live. It does not
  change routing or make the input audible. The editor also reacts to auditions. The output allow-list includes the
  read-only `getMotionSpectrum` method. It accepts a single validated source and returns
  eight levels, with silent or stale channels at zero. The editor can substitute a
  synthetic spectrum for preview only. A BPM pulse uses a whole number of beats per loop.
- RSS fetch completion rebuilds effective scenes from the latest accepted raw
  snapshot. It does not advance the UI session, client sequence,
  canonical snapshot hash, or native snapshot revision.
- The UI registers only its automation session through the typed
  automation bridge. Rust derives the live timeline,
  atomic cue-start clock, secondary live-cue actions, builds, and completion
  directly from the accepted output snapshot and owns all due-time evaluation
  plus delayed action/media-marker/auto-clear queues and session/sequence
  idempotence. Presentation and delayed-action deadlines are converted to
  native monotonic deadlines when accepted. A replacement UI session cannot
  use presentation state until a fresh output snapshot has been accepted.
  Timeline and completion events include the
  exact native-resolved slide and arrangement-occurrence ids; the UI
  receives secondary cue actions exactly once per activation, consumes those
  typed due events, and applies their interactive store effects. Native MIDI
  input (`midi_input.rs`) opens only while MIDI is enabled in the settings and
  a binding has a MIDI note or the binding editor is learning an input, and emits
  note-on events that the UI dispatches through the binding runtime. OSC input
  (`remote_osc.rs`) is a UDP listener with its own switch, independent of Network; it emits
  `osc-message` events that take the same route. Input that cannot run a binding
  arrives as `trigger-input-ignored`, so the settings can show the last input.
  External-presentation actions start through `external_presentation.rs`,
  which drives PowerPoint (COM on a dedicated STA thread) or Keynote and
  PowerPoint (AppleScript on macOS); the UI routes next/previous slide
  commands to a running slideshow and polls its status.
  The authored timeline transport (generation, nullable running anchor,
  position) is the single clock for the timeline soundtrack: Rust derives the
  playhead from it (`native_timeline.rs`), `native_soundtrack.rs` follows it on
  the main audio output from the 25 ms ticker (seek on a new generation, drift
  correction, loop wrap, unload on a stopped or retired transport) and reports
  playback errors as `timeline-soundtrack-status`. Timecode (`timecode_input.rs`
  with the LTC decoder in `timecode_ltc.rs`) is decoded on its own native
  thread and published as `timecode-reading` and `timecode-status` events.
  The UI changes the transport for the configured playlist or presentation,
  so the soundtrack and cue clock follow timecode through the
  same transport. The LTC audition taps the active audio input, or opens a
  temporary input while timecode is disengaged, and plays the selected channel
  through the Inspector audio route. Audition samples stay in the UI process
  and never enter the timeline or program audio. Waveform overviews are
  computed and cached natively on request.
- Accepted raw output, UI protocol metadata, and the native snapshot
  revision share one Rust coordinator lock. Cache invalidation preserves both
  protocol ordering and the monotone revision. Every incremental UI
  patch names its accepted native base revision; Rust rejects a mismatch as a
  cache miss. Full reconnect snapshots are revision-guarded too. A cache miss
  returns the current native snapshot so the UI can preserve independent
  native clears/playback changes while rebasing only its newer local fields.
- Standalone due output actions for clearing audio, backgrounds, props, or
  messages, visual or audio media selection without markers/effects, and media
  transport pause/play are executed inside that native coordinator. Rust
  updates the raw selection, message state, or playback snapshot, rebuilds all
  output consumers, advances the snapshot revision, and emits a typed
  UI-state patch. Message identity and a per-display instance id travel
  with the native snapshot so a delayed clear cannot erase a newer display and
  cache recovery can reconcile the UI selection too. The commit holds
  the output and automation boundaries together and rejects due events from a retired session
  or replaced live cue. Interactive media and music pause/play commands use
  the same revision boundary and return their patch to the current UI
  bridge. Absolute seek and relative skip mutate only the Rust-owned playback
  clock, but now
  advance the same cached native revision and return an empty typed patch so
  the UI can re-anchor and replay an in-flight authoring intent without
  inventing a browser-owned output clock. A failed output fan-out invalidates
  the staged cache while retaining its monotone revision, forcing the UI
  to re-anchor with a full snapshot. Toggle reads the current native clock, including natural
  end, instead of trusting the older authored paused flag. Changed seek/skip
  commands reset queued NDI audio before resynchronizing the fallback decoder;
  no-op commands do not interrupt that decoder. Mixed action batches keep their
  authored execution order.
- Dynamic native-audio ticks, audio/screen settings application, NDI content
  updates, and output creation use that coordinator before reading or replacing
  output content. An older playback clone therefore cannot overwrite a newer
  native pause/play commit.

## State update flow

For a normal command such as selecting an output display:

1. A GPUI view emits an intent to its controller.
2. The output controller validates the command and creates the next screen
   configuration.
3. The state entity update notifies the views that observe it.
4. The controller sends a semantic screen mutation through the combined
   settings/workspace host queue. The mutation contains a stable screen
   identity and field patch (or an add/delete, group-toggle, look-layer, or
   stage-assignment intent), never a UI-owned full snapshot.
5. Rust revision-checks the current global/effective workspace map, owns
   screen IDs and canonical defaults, and commits the accepted map together
   with any stage-assignment change. It returns that canonical result before
   the UI accepts a later mutation; runtime output synchronization is
   gated to fields that affect native windows or NDI.

Keep steps 2–4 in a controller. A view should not reproduce
normalization or persistence behavior.

Media-library duplicate/delete commands are an exception to the generic
controller-computes-next-state pattern: Rust reads the revision-accepted
workspace, applies the complete library/media mutation, persists both indexes,
and returns the canonical arrays. The media persistence lane applies that
response before executing later snapshots and refreshes stale revisions before
retrying this idempotent intent. The UI owns only menu and selection state.

Regular and smart media-library create, duplicate, rename, reorder/reparent,
collapse, and asset-add actions use the same semantic mutation lane. Rust
allocates the final title and ID for creates and duplicates, validates stable IDs
and hierarchy/media-type intent, persists authored metadata and the canonical
asset index, and reports `changed` so a no-op does not advance the workspace
revision. Smart-library duplicates persist only their metadata and source path;
their media rows remain derived by the native scanner and are absent from
the `media` table, with source-path keyed settings applied after every reload.
The UI keeps only transient prompts and clipboard/selection state.

Presentation-library rename and reorder commands use the same semantic native
boundary. Rust applies the ID-relative intent to the revision-accepted
workspace, returns the canonical workspace, and leaves UI selection state
alone. A stale revision is reloaded and stable-ID intents are replayed once;
position-based arrangement/section intents stop on the refreshed canonical
workspace because replaying an old index could mutate a different occurrence.
Validation and disk errors are never retried. Create allocates its
localized title and collision-free ID against that accepted workspace. Bulk
delete removes the selected libraries, their global presentation items, shared
library references, and playlist presentation entries in one Rust transaction.
Rust returns deterministic deleted IDs so the UI updates only transient
selection and live-cue state.

Presentation document lifecycle mutations use the same revision-guarded
`mutatePresentationLibrary` transaction. `copyItems` deep-copies canonical
items or explicit clipboard snapshots, allocates globally collision-free copy
IDs and titles, and inserts their library references at an optional stable
anchor. `moveItems` validates every item and target before removing all stale
memberships and appending one canonical target membership. `deleteItems`
removes the documents, every library membership, and every presentation
playlist occurrence together while preserving headers, placeholders, and
placeholder links. Rust returns copied, moved, and deleted IDs. The UI applies selection and live cleanup after confirmation.

Text-import presentation creation is one native lifecycle mutation too. The
UI sends the target library, source text, split configuration, optional
metadata, and optional playlist title. Rust derives the canonical slides,
document identity, library membership, and import playlist in one persisted
generation and returns the allocated IDs for UI-only selection state.

Edits within a presentation document cross the same bridge as a nested
`mutateItem` operation. Rust validates and persists item titles, operator notes,
batched slide contents, enabled state, media/theme/group assignment, reorder,
deletion, split, merge, paste, blank-slide insertion, and media-slide insertion, then
returns the canonical workspace. Rust allocates structural slide IDs and returns
created/selected metadata for selection after the write. Stable field
edits may be replayed after a revision refresh; content, structural, delete, and
position-based reorder intents stop on the refreshed workspace so stale content
or anchors cannot be applied to a different slide. The UI retains
selection, editor cursors, group-menu state, and drop targeting.

Presentation-theme assignment for libraries and playlist nodes is a native
stable-ID batch mutation. The bridge sends all selected collection IDs plus an
explicit theme, `null` for no theme, or `inherit`; Rust validates the complete
batch against the accepted theme collection and writes it in one revision.
The UI updates the context menu and selection after the host confirms the change.

Presentation arrangements and their ordered section occurrences use this same
transaction. Create, duplicate, rename, reorder, default selection, delete,
and section add/insert/remove/reorder are validated and persisted in Rust.
Native create/duplicate allocate canonical arrangement IDs and names, while
authored duplicate, unknown, and empty section IDs remain lossless. Deleting an
arrangement clears its matching default and every matching playlist-entry
override together in one workspace generation; headers, placeholders, links,
and unrelated overrides are preserved. Playlist-entry arrangement selection
uses the entry mutation boundary instead of a full workspace snapshot.

Top-level presentation-playlist creation, rename, tree reorder/reparent,
collapsed state, duplication, and descendant deletion use the same semantic
intent boundary. Rust allocates collision-free identities against the accepted
workspace, applies the tree mutation transactionally, and returns canonical
playlist data plus created/deleted IDs. The UI uses those IDs for selection and inline rename after the save.

Presentation-playlist entries use that native semantic boundary as well.
`mutatePresentationPlaylist` handles `createEntry`, `renameEntry`, `addEntry`,
`copyEntry`, `deleteEntry`, `reorderEntries`, `setEntryArrangement`, and
`setPlaceholderLink`. Rust validates the entry/playlist targets, allocates
collision-free entry identities and titles, persists the ordered entries, keeps
`itemIds` derived from presentation entries, and returns the canonical playlist
snapshot with operation-specific entry IDs. `addEntry` validates referenced
library items and its skip-existing intent; `copyEntry` can copy a native source
entry or a UI clipboard snapshot.

The UI retains transient selection and anchors, live-cue cleanup state,
context/create/link popups, and inline-rename state around the native response;
the persisted playlist data remains Rust-owned. If a legacy playlist contains
duplicate entry IDs, rename supplies the entry index and expected current title
as an occurrence anchor. Delete supplies the index, ID, and complete expected
entry snapshot for every selected occurrence. Arrangement selection likewise
carries the index and complete expected entry. Reorder, placeholder-link, and
copy mutations carry exact source/target occurrence indexes where the intent
addresses an existing entry. Rust validates these anchors before changing the
playlist, so a stale retry cannot rename, delete, link, reorder, or copy from
or into a different occurrence. Deleting an entry removes only that playlist
occurrence. Removing an
arrangement object or section is handled by the presentation-library mutation
transaction described above.

Props collection CRUD uses the same revision-guarded semantic boundary through
mutateProps. Native Rust owns prop and folder creation, canonical prop IDs,
collision-free names for newly-created entries, duplicate/paste ID allocation,
folder moves, auto-clear validation, rename, and deletion. Each accepted
operation returns the canonical props/folders workspace snapshot. Prop creation
and theme-editor document updates also use this boundary: paste allocates native
identities for a new authored snapshot, while `updateDocument` validates the
stable prop and slide IDs and replaces only its authored slide. No-op moves
and unchanged auto-clear values do not advance the workspace revision. The
native create path preserves the UI's complete default theme-text style,
while duplicate and paste preserve the authored snapshot title and slide name
and allocate only new identities. The UI retains only prompts,
clipboard snapshots, selection, and live-prop cleanup. Every prop edit goes
through `mutateProps`.

Mask documents follow the same boundary through `mutateMasks`. Native create
owns mask and slide identity; native layer insertion owns the final layer ID.
Document edits carry only the changed title, size, and/or slide fields, and
Rust validates the stable mask/slide targets plus unique layer IDs before one
workspace transaction. The UI keeps a per-mask debounce and operation
lane for editor drafts and response ordering. The persisted
mask collection and its identities remain Rust-owned. Conflict recovery uses a
non-activating native workspace snapshot, so an old request cannot reactivate a
workspace after the user switches.

All semantic workspace mutation conflict handlers use the same
`readWorkspaceSnapshot` boundary. `loadWorkspace` is reserved for explicit
workspace activation and initial loading; background settings events and
revision recovery therefore cannot change the active workspace as a side
effect. `getSettings` activates the configured workspace only while none is
active, because every window and revision recovery calls it.

## Workspace records and exchange

The version 1 document remains the source for loading a workspace. The first
save indexes the supported collections in `workspace_records` in the same
SQLite transaction. Each record has a UUID, collection, local ID, position,
revision, timestamps, JSON payload and SHA-256 digest. The initial UUID derives
from the workspace UUID, collection and local ID so an export before the first
save and the first save agree. Later additions get random UUIDs or retain the
UUID supplied by an incoming package. Updates preserve the destination UUID.
Deletion clears the indexed payload and appends a deletion to `change_log`.
The log records operations, not historical copies. Revisions are local.

Shared content version 2 carries record UUIDs and SHA-256 asset references.
The compact snapshot streams through buffered JSON readers and writers. Its
512 MiB limit applies to workspace data alone. Separate media files do not
count toward it. The small manifest retains its own 32 MiB read limit. Matching still uses collection
and local ID. An operator reviews conflicts before replacing destination data.
Deletions do not propagate. The seven scopes exclude physical routing, settings,
live output, active timer runs and device credentials.

File export reads the workspace and its record IDs in one SQLite transaction.
The transaction ends before asset scanning, compression and file copying.
The host releases the workspace lock before export and reports progress to
the settings view. Export caches hashes by canonical path and writes media
directly into the temporary ZIP. It checks each file against the original
fingerprint as it writes. Only a complete archive is published. Later edits
are left in the live workspace. Previews also release the workspace lock.
Applying a file uses the workspace write queue.

The desktop controller receives document paths through macOS open URLs or
a positional path on Windows and Linux. A profile lock and temporary requests
under `OpenDocuments` forward shell opens to the running controller on Windows
and Linux. An `.orbitworkspace` prompts to restore a new copy, an
`.orbitbundle` asks for the destination library, and an `.orbitpackage`
opens the sharing preview. Opening a document alone never applies it.
A manual package export can replace the file confirmed in the save dialog
after the new archive has been synced. Backup creation always requires a new file.

In Settings → Share content, package exports and imports follow referenced
records recursively, including indirect actions and playlist membership. Only
referenced records from unselected categories are included. Cycles are visited
once. Missing links remain intact and appear by category and affected title in
the preview and package export report. Workspace validation errors prevent apply. An `.orbitpackage` contains a checked content snapshot. ZIP Deflate compresses
the snapshot only. Media entries stay stored, and the snapshot size limit applies
after decompression. Readers also accept stored snapshots.
Opening it previews the included scopes. Applying it
revalidates the package and preview token. Package export automatically include referenced media when the
whole media library is unchecked. ProPresenter actions resolve the original URL
against the imported source ID and use the Orbit ID in the shared copy. A direct
file URL without a library item becomes a managed media record on import.
Media references using a workspace record UUID resolve to the local media ID
before selection. Unresolved IDs stay in the shared content. The preview counts
each unresolved ID once, separately from unavailable files, and lists affected item titles when available.
Smart playlists travel as definitions with relative file names and
media IDs. The shared folder path is a hint. Downloads prefer an existing local
binding, then try the same readable local directory. Network paths and symlinks
require manual linking from the media bin. Scanned files stay local.
Missing media records remain available for relinking and never replace playable media.
Layer references prefer a working paired path or URL. Unavailable layer assets
use a portable missing-file marker, counted in the preview and mapped to
a workspace-local path under Media/Missing on download. Files at matching relative paths keep their cue identities.

Settings → Backup stores a local plan and file history in `backups.json` in
the app data directory. One schedule covers all registered workspaces or a
selection. Each run produces a separate file per workspace. Full backups
(`.orbitworkspace`) use ZIP Deflate for the SQLite snapshot and store managed
Media files unchanged. Restore accepts both stored and deflated databases.
External files and machine settings remain separate. Partial backups use the
same dependency checks and `.orbitpackage` format as Share content.

The UI host checks for due backups on startup and every five minutes while
running. It uses local calendar dates and makes one catch-up copy when overdue.
The configured retention applies separately per workspace, backup folder and
full or partial format. Only recorded copies with matching checksums are pruned
after a successful replacement. Restore validates the selection in staging,
assigns fresh workspace IDs and registers copies under unique names. It keeps
the current workspace active. The native file picker also accepts multiple
backup files from a different computer. It accepts the `.zip` suffix that
browsers and cloud storage add. A smart playlist whose folder path belongs to
another operating system opens unlinked, with its file identities kept. Linked
files with such a path open as missing media.

## Workspace write flow

```text
Controller
  └── shared bridge request
       └── Host command validation
            └── workspace store
                 ├── normalize version 1 data
                 ├── verify and publish newly managed assets
                 ├── resolve relative asset paths in the saved response
                 ├── commit changed records in a SQLite transaction
                 └── return the validated workspace from memory
```

The current development workspace format remains strict version 1. Do not
introduce version 2 merely to prepare for future compatibility. When a real
schema change is required, add its migration, backup behavior, old-version
fixture, and idempotency tests together.

Global settings have a separate Rust-owned operation coordinator and monotonic
in-process revision. `getSettings` returns the current revision; every UI
save, audio apply, and screen-config apply supplies it as the base revision.
Rust rejects stale callers before writing or touching native runtime state, and
advances the revision only after a successful settings write. UI queues
preserve invocation order inside each window, while the Rust revision remains
the correctness boundary across windows.

Physical screen destinations and program audio outputs belong to the computer's
settings. Workspace records keep logical screen IDs, stage-layout assignments,
and Looks. The host combines them when producing effective routing. Physical
audio capture bindings are scoped by workspace ID in the computer's settings.

Reusable groups and slide labels belong to the active workspace. SQLite stores
`groupSettings` and `slideLabels` in the workspace metadata. New workspaces
start with their own editable copies of the built-in groups and slide labels.
Deleting the last entry leaves an empty collection. Group order follows the
stored object key order, and dragging moves IDs without changing assignments. Individual slide labels and presentation-local
groups remain on the presentation. Opening a workspace never populates its
presets from the computer settings or from slide text.

The UI queues `mutateGroupSettings` and `mutateSlideLabels` on the workspace
lane. The host checks the active path and revisions, validates the requested
change, and returns the canonical workspace and its revision. Adding a group
can also assign it to a slide. A delete validates the entire selection before
removing the groups, their slide assignments, and group trigger bindings in
one transaction. It preserves independent slide labels.

ProPresenter import merges selected group definitions and, when settings are
selected, slide labels into the destination workspace by name and color.
The first matching entry in workspace order wins. Export reads
both collections from that workspace.

Shortcut edits use the typed `mutateKeyMappings` intent instead of replacing a
UI-computed settings snapshot. Rust validates the command identity,
unbinds every conflicting command, and applies the intent independently to
global settings and the active workspace under their respective revision
guards. Scope-specific entries remain intact; an inherited empty workspace
override is materialized only by a real edit. If the workspace write fails
synchronously, the settings write is rolled back. Generic settings persistence
omits key mappings, group settings, countdown timers, and screen configuration
whenever their semantic native bridges are available, preventing a stale broad
save from overwriting a newer Rust-owned mutation.

## Failure boundaries

- Recoverable startup tasks become translated application status.
- Startup failures become a translated failure surface with technical details; a panic is
  logged by the panic hook and not swallowed.
- Host commands reject malformed requests before they reach storage or output
  services.
- SQLite makes each workspace save visible as one transaction. Newly managed
  files are published before their references commit. If a save stops before
  commit, the previous records still resolve and media cleanup can remove
  unreferenced files.
- Hardware-dependent display, audio, media, and NDI behavior remains part of
  the operator release checklist.

## Adding a host capability

1. Add and validate the method in the host dispatcher (`crates/orbit-host/src/host_api.rs`) or a
   focused Rust module in `crates/orbit-host/`.
2. Add a typed wrapper in `orbit-app` next to the feature that needs it, and call it from a
   controller off the UI thread. If the output process needs it, add it to the output invoke
   allow-list only when it is not a workspace or settings writer, and record the decision in this guide.

3. Do not add an unstructured settings or workspace dictionary; use typed payloads.
4. Reject malformed payloads explicitly. Check that rejection by hand and describe the check in the
   change summary; the [five-workflow policy](e2e-testing.md) does not add a test per method.
5. Run `npm run verify`; manually test hardware-dependent behavior when applicable.

Video input settings use the UI host's `previewAudioInput` command for live input
meters and optional Inspector playback. The capture expires when the visible
settings stop refreshing it. The command is local to the UI host and keeps its
state in memory.

## Relevant verification

- `npm run check` is the quick gate: toolchain and workflow-pin checks, the orbit-app color-literal
  check, locale consistency, version agreement, workspace compatibility, formatting of scripts, `cargo fmt`,
  and Clippy (`scripts/check-clippy.mts` denies warnings across the workspace).
- `npm run verify` adds the [operator end-to-end tests](e2e-testing.md).
- `node scripts/gpui-smoke.mts --dir <unpacked package>` starts a packaged build on a private data folder.

## Undo history

Every workspace save ends in `WorkspaceIoState::advance_revision`, which records the changed records in `crates/orbit-host/src/workspace_history.rs`. Undo, Redo and the History window (Edit > History) use this list.

- Each workspace has its own database under `History/` in the application data folder, named after the hash of the workspace path. It keeps 30 days, up to 200 MB of compressed versions; the oldest changes go first. Each version of a record is stored once, by hash. The database is opened on the first change or request, so the output process never touches it. Deleting a workspace deletes its history.
- Undo and Redo without a chosen change only cover what happened since the app started. The History window can take back older changes.
- It covers the content in `KEYS`. Screens, inputs, devices, trigger bindings, key mappings, settings, the live stage message and changes received from a collaborator are not recorded.
- Edits of the same records within 3 seconds of each other become one change, up to 30 seconds. Added, removed or moved slides and items stay separate changes.
- A change that exactly takes back the previous one marks that one as undone. A new change drops the undone ones.
- One older change can be undone on its own while nothing later changed the same records or depends on it. Deleted media can come back only while its file exists.

The slide canvas, Reflow and the motion editor keep their own steps. The canvas passes Undo on to this history when it has no step left.
