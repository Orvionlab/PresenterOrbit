use super::view::SlideCanvas;
use crate::workspaces::collaboration::{room, Focus, Room};
use gpui::{Context, Task, Window};
use orbit_host::collaboration::{Replica, Selection};
use orbit_ui::{controls::RunDocument, Translator};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

pub(super) struct RemoteCursor {
    pub(super) selection: Selection,
    pub(super) label: Option<String>,
    token: String,
    seen: Instant,
}

pub(super) struct Sharing {
    room: Weak<RefCell<Room>>,
    focus: Focus,
    original: Value,
    tokens: Vec<String>,
    replica: Option<Replica>,
    last_input: Option<(u64, Selection)>,
    pub(super) cursors: Vec<RemoteCursor>,
    _task: Task<()>,
}
impl Drop for Sharing {
    fn drop(&mut self) {
        if let Some(room) = self.room.upgrade() {
            room.borrow_mut().leave(&self.focus.token);
        }
    }
}

impl SlideCanvas {
    pub(super) fn sharing(&self) -> bool {
        self.editor
            .object_text
            .as_ref()
            .is_some_and(|e| e.session.is_some())
    }
    pub(super) fn follow_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind != super::content_document::DocumentKind::Slide {
            return;
        }
        let Some(room) = room(&self.workspace, cx) else {
            return;
        };
        let Some(editor) = &mut self.editor.object_text else {
            return;
        };
        let name = self.runtime.output.read(cx).settings["generalSettings"]["collaborationName"]
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| cx.global::<Translator>().t("collab.peer"));
        let focus = Focus {
            object: [
                self.theme_id.clone(),
                self.slide_id.clone(),
                editor.layer.clone(),
            ],
            name,
            token: uuid::Uuid::new_v4().to_string(),
        };
        if !room.borrow_mut().enter(focus.clone()) {
            self.status = cx.global::<Translator>().t("collab.failed");
            return;
        }
        self.editor.live_edit = false;
        let task = cx.spawn_in(window, async move |view, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(40))
                .await;
            if !matches!(
                view.update_in(cx, |view, window, cx| {
                    if let Err(key) = view.exchange(window, cx) {
                        if let Some(editor) = &mut view.editor.object_text {
                            editor.session = None;
                            editor.text.update(cx, |text, _| text.share_history(false));
                        }
                        if !key.is_empty() {
                            view.status = cx.global::<Translator>().t(key);
                        }
                        cx.notify();
                        return false;
                    }
                    true
                }),
                Ok(true)
            ) {
                break;
            }
        });
        editor.session = Some(Sharing {
            room: Rc::downgrade(&room),
            focus,
            original: editor.text.read(cx).value(),
            tokens: Vec::new(),
            replica: None,
            last_input: None,
            cursors: Vec::new(),
            _task: task,
        });
    }

    fn exchange(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let failed = "collab.failed";
        let editor = self.editor.object_text.as_mut().ok_or("")?;
        let s = editor.session.as_mut().ok_or("")?;
        let channel = s.room.upgrade().ok_or("")?;
        let mut room = channel.borrow_mut();
        let peers: Vec<_> = room
            .roster
            .iter()
            .filter(|p| p.object == s.focus.object)
            .cloned()
            .collect();
        let tokens: Vec<_> = peers.iter().map(|p| p.token.clone()).collect();
        if peers.len() < 2 || !tokens.contains(&s.focus.token) {
            if s.replica.take().is_some() {
                editor.text.update(cx, |text, _| text.share_history(false));
                s.cursors.clear();
                s.tokens.clear();
                s.last_input = None;
                cx.notify();
            }
            return Ok(());
        }
        let changed = s.tokens != tokens;
        let leader = &peers[0].token;
        for cursor in &mut s.cursors {
            if cursor.label.is_some() && cursor.seen.elapsed() > Duration::from_secs(3) {
                cursor.label = None;
                cx.notify();
            }
        }
        let field = editor.text.read(cx);
        if self.saving || field.composing() {
            return Ok(());
        }
        let range = field.canvas_selection(cx);
        let head = field.canvas_caret(cx).0;
        let mut selection = [
            if head == range.start {
                range.end
            } else {
                range.start
            },
            head,
        ];
        let input = (field.revision(), selection);
        if !changed
            && room.inbox.is_empty()
            && s.last_input == Some(input)
            && !field.history_pending()
        {
            return Ok(());
        }
        s.last_input = Some(input);
        let before = field.value();
        let mut initial_runs = None;
        if s.replica.is_none() {
            if leader == &s.focus.token {
                s.replica = Some(Replica::new(&before).map_err(|_| failed)?);
            } else {
                let Some(bytes) = room
                    .inbox
                    .iter()
                    .position(|u| u.initial && &u.from == leader)
                    .and_then(|i| room.inbox.remove(i))
                else {
                    return Ok(());
                };
                let (original, packet) = split_snapshot(&bytes.data)?;
                let mut replica = Replica::new(&json!([])).map_err(|_| failed)?;
                replica
                    .receive(leader, packet, [0, 0])
                    .map_err(|_| failed)?;
                let received = replica.runs().map_err(|_| failed)?;
                if before != received {
                    if before != original || before != s.original {
                        return Err("collab.mismatch");
                    }
                    // A late joiner still has the saved original. Never publish it over the draft.
                    initial_runs = Some(received);
                    selection = [0, 0];
                }
                s.original = original;
                s.replica = Some(replica);
            }
            editor.text.update(cx, |text, _| text.share_history(true));
        }
        let replica = s.replica.as_mut().ok_or(failed)?;
        s.tokens = tokens;
        if changed {
            replica.retain_participants(&s.tokens);
            s.cursors.retain(|c| s.tokens.contains(&c.token));
            cx.notify();
        }
        let transmit = |replica: &mut Replica,
                        runs: &Value,
                        selection: Selection|
         -> Result<(), &'static str> {
            if let Some(bytes) = replica.send(runs, selection).map_err(|_| failed)? {
                if !room.edit(&s.focus.token, false, &bytes) {
                    return Err(failed);
                }
            }
            Ok(())
        };
        transmit(replica, initial_runs.as_ref().unwrap_or(&before), selection)?;
        for redo in editor.text.update(cx, |text, _| text.take_shared_history()) {
            replica.history(redo).map_err(|_| failed)?;
            let runs = replica.runs().map_err(|_| failed)?;
            let end = RunDocument::new(runs.clone())
                .map_err(|_| failed)?
                .text()
                .len();
            selection = [end, end];
            transmit(replica, &runs, selection)?;
        }
        let mut active = Vec::new();
        while let Some(update) = room.inbox.pop_front() {
            let packet = if update.initial {
                split_snapshot(&update.data)?.1
            } else {
                &update.data
            };
            selection = replica
                .receive(&update.from, packet, selection)
                .map_err(|_| failed)?;
            active.push(update.from);
        }
        if changed && leader == &s.focus.token {
            let mut snapshot = serde_json::to_vec(&s.original).map_err(|_| failed)?;
            snapshot.push(b'\n');
            snapshot.extend(replica.snapshot(selection).map_err(|_| failed)?);
            if !room.edit(leader, true, &snapshot) {
                return Err(failed);
            }
        }
        drop(room);
        for peer in peers.iter().filter(|p| p.token != s.focus.token) {
            let Some(selection) = replica.remote_selection(&peer.token).map_err(|_| failed)? else {
                continue;
            };
            if let Some(cursor) = s.cursors.iter_mut().find(|c| c.token == peer.token) {
                if active.contains(&peer.token) {
                    cursor.seen = Instant::now();
                    cursor.label = Some(peer.name.clone());
                }
                cursor.selection = selection;
            } else {
                s.cursors.push(RemoteCursor {
                    selection,
                    label: Some(peer.name.clone()),
                    token: peer.token.clone(),
                    seen: Instant::now(),
                });
            }
            cx.notify();
        }
        let runs = replica.runs().map_err(|_| failed)?;
        if runs != before {
            let document = RunDocument::new(runs.clone()).map_err(|_| failed)?;
            if document.value(false) != runs {
                return Err(failed);
            }
            editor.text.update(cx, |text, cx| {
                text.apply_shared_document(document, selection, window, cx)
            });
            self.change_object_text(&runs, cx);
        }
        Ok(())
    }
}

fn split_snapshot(data: &[u8]) -> Result<(Value, &[u8]), &'static str> {
    let split = data
        .iter()
        .position(|byte| *byte == b'\n')
        .ok_or("collab.failed")?;
    let original = serde_json::from_slice(&data[..split]).map_err(|_| "collab.failed")?;
    Ok((original, &data[split + 1..]))
}
