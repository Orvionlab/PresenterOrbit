//! The Next Cue setting: a video taken from the media bin takes another media item when it ends.
use super::*;
use crate::automation::transport::{layer_screens, read_playback};
use orbit_ui::controls::{MenuEntry, MenuItem};

pub(super) const FIELD: &str = "backgroundNextCue";

/// The video the operator took from the bin, and the library it was taken from.
pub(super) struct Taken {
    pub(super) selection: Value,
    pub(super) library: String,
    /// Only the moment of ending advances: a setting changed on a held last frame waits for the next play.
    pub(super) ended: bool,
}

impl MediaBin {
    pub(super) fn follow_next_cue(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let request = this.update(cx, |this, cx| {
                let taken = this.next_cue.as_ref()?;
                let output = this.runtime.output.read(cx);
                if output.live["backgroundSelectionId"] != taken.selection {
                    this.next_cue = None;
                    return None;
                }
                Some((
                    this.runtime.host.clone(),
                    this.workspace.clone(),
                    taken.selection.clone(),
                    layer_screens(output.snapshot.as_deref()?, "media"),
                ))
            });
            let Ok(request) = request else {
                break;
            };
            let Some((host, workspace, selection, screens)) = request else {
                continue;
            };
            let answer = {
                let selection = selection.clone();
                cx.background_spawn(
                    async move { read_playback(&host, "media", &selection, screens) },
                )
                .await
            };
            let _ = this.update(cx, |this, cx| {
                if this.workspace != workspace
                    || this.runtime.output.read(cx).live["backgroundSelectionId"] != selection
                {
                    return;
                }
                match answer {
                    Ok(playback) => this.advance_next_cue(&playback, cx),
                    Err(error) => this.runtime.status.update(cx, |status, cx| {
                        if status.message != error {
                            status.message = error;
                            cx.notify();
                        }
                    }),
                }
            });
        })
        .detach();
    }

    fn advance_next_cue(&mut self, playback: &Value, cx: &mut Context<Self>) {
        let Some(taken) = self.next_cue.as_mut().filter(|_| playback.is_object()) else {
            return;
        };
        let ended = playback["status"] == "ended" && playback["error"].is_null();
        if !ended || std::mem::replace(&mut taken.ended, true) {
            taken.ended = ended;
            return;
        }
        let library = taken.library.clone();
        let id = self.runtime.output.read(cx).live["backgroundId"].clone();
        let Some(next) = self
            .media
            .iter()
            .find(|item| item["id"] == id)
            .and_then(|item| model::next_cue(item, &self.media, &self.libraries, &library))
            .map(str::to_owned)
        else {
            return;
        };
        // Taking media by hand stops the audio playlist; the automatic step leaves it running.
        let playlist = std::mem::take(&mut self.playlist);
        self.take(&next, cx);
        self.playlist = playlist;
        // The operator may be looking at another library by now.
        if let Some(taken) = &mut self.next_cue {
            taken.library = library;
        }
    }

    pub(super) fn next_cue_entry(&self, item: &Value, cx: &Context<Self>) -> MenuEntry {
        let t = *cx.global::<Translator>();
        let disabled = self.edits_blocked() || video_loop::bin_playback(item) == video_loop::LOOP;
        let current = item[FIELD].as_str().unwrap_or("none");
        let choice = |value: String, label: String| -> MenuEntry {
            let weak = cx.weak_entity();
            MenuItem::new(label)
                .checked(current == value)
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.menu_position = None;
                        this.patch_selected_assets(&["video"], FIELD, json!(value), cx);
                    });
                })
                .into()
        };
        let mut entries = vec![
            choice("none".into(), t.t("common.none")),
            MenuEntry::Separator,
            choice("next".into(), t.t("media.nextCue.next")),
            choice("random".into(), t.t("media.nextCue.random")),
            choice("first".into(), t.t("media.nextCue.first")),
            MenuEntry::Separator,
        ];
        entries.extend(
            self.rows
                .iter()
                .filter(|row| matches!(text(row, "type"), "image" | "video"))
                .map(|row| choice(text(row, "id").into(), text(row, "title").into())),
        );
        MenuEntry::Submenu {
            label: t.t("media.nextCue").into(),
            disabled,
            entries,
        }
    }
}
