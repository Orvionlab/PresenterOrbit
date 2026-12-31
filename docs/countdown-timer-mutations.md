# Countdown timer definition mutations

Persisted countdown timer definitions are owned by the Rust workspace writer.
The timer panel sends one semantic mutation at a time to the host method
`mutateCountdownTimers` through `Host::invoke`:

- `create` accepts a base name and the native host allocates a collision-free
  `timer-*` id. The requested name is preserved exactly after trimming.
- `update` applies a validated definition patch by stable timer id.
- `reorder` moves one timer before or after another stable id.
- `delete` removes one definition by stable id.

Every mutation carries the workspace revision the UI last accepted. Rust rejects
a stale revision before writing. After a successful SQLite transaction it
answers with the changed keys and the new revision. Mutations run one at a time
in the workspace queue (`crates/orbit-app/src/automation/save.rs`). On a revision
conflict the UI reads the workspace again once and replays the same intent, so a
retry never sends an outdated list of timers.

Delete and timer-type changes also report `removedTimerIds`. Rust clears the
corresponding in-memory run only after the workspace commit succeeds; a failed
write therefore leaves both the definition and its active run intact. Loading
or switching workspaces resets the timer runs to prevent a run
from one workspace being applied to a timer with the same id in another.
Runtime controls validate their timer against the persisted definition under
the same workspace-to-timer lock order. The UI additionally rejects a
late run response when its definition was deleted or changed in the meantime.

The host still accepts `saveProps`, which writes timer definitions only when a
timer array is supplied. The app itself does not call it.
