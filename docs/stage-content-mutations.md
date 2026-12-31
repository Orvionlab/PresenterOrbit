# Stage content mutations

Stage layouts and the stage message are persisted through semantic workspace
mutations. The UI owns editing intent and immediate feedback; the host owns
validation, stable identifiers, revision checks, and the SQLite transaction.

`mutateStageContent` supports:

- creating a layout with a native collision-free layout and slide identifier;
- replacing one layout by its stable identifier;
- deleting one layout, together with the stage-screen assignments that point to it;
- changing message text without replacing message visibility;
- changing message visibility without replacing message text;
- clearing the message atomically.

Apart from that cleanup, stage-screen assignments are deliberately outside this contract. They remain
owned by the native screen-configuration mutation, which commits the hardware
configuration and assignment together.

The UI sends these mutations through the workspace queue. The host answers with
the keys that changed, and the UI replaces only those keys. After a revision
conflict the stage message panel reads the workspace again and replays the same
intent once. The layout editor instead reports the error. Before it saves a
layout it reads the stored one and replaces only the parts that were edited.

The host still accepts `saveStage`, which saves the whole stage document. The
app itself does not call it.
