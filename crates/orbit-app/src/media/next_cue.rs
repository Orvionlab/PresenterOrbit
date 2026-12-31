//! The Next Cue setting: media from the bin takes another media item when a video ends
//! or a picture has been up for a moment.
use super::*;
use crate::automation::transport::{layer_screens, read_playback};
use orbit_ui::controls::{MenuEntry, MenuItem};

pub(super) const FIELD: &str = "backgroundNextCue";
const POLL: Duration = Duration::from_millis(100);
pub(super) const PICTURE_DELAY: &str = "imageDelaySeconds";
pub(super) const PICTURE_DURATION: &str = "imageDurationSeconds";

/// A decoder for the next video takes a moment to start, so it is made ready this long before the end.
const PREPARE: Duration = Duration::from_secs(5);
/// The program needs about this long to draw a video that has started.
pub(super) const DRAW: Duration = Duration::from_millis(30);
/// The end of a video is never cut by more than this.
const MAX_LEAD: Duration = Duration::from_millis(150);

/// How long the previous media stays up after a picture is taken.
pub(super) fn picture_delay(item: &Value) -> f64 {
    item[PICTURE_DELAY].as_f64().unwrap_or(0.)
}

/// How long a picture stays up before its next cue.
pub(super) fn picture_duration(item: &Value) -> f64 {
    item[PICTURE_DURATION].as_f64().unwrap_or(0.5)
}

/// The live media with the settings of this take, because a slide or an action can own them.
fn taken_media<'a>(item: &'a Value, live: &Value) -> std::borrow::Cow<'a, Value> {
    let own = &live["backgroundTransportOverride"];
    if own["selectionId"] != live["backgroundSelectionId"] {
        return std::borrow::Cow::Borrowed(item);
    }
    let mut item = orbit_host::slide_media_asset(own, item);
    if own["transport"].is_object() {
        item.to_mut()["mediaTransport"] = own["transport"].clone();
    }
    item
}

/// Which media the audience sees while the delay of a new take runs.
#[derive(Default)]
pub(super) struct Airing {
    selection: Value,
    /// When the delay of the take is over.
    until: Option<std::time::Instant>,
    shown: Option<String>,
}

/// How long the program has been playing this take.
fn running(playback: &Value) -> Option<Duration> {
    let rate = playback["rate"].as_f64().filter(|rate| *rate > 0.)?;
    let position = playback["currentTime"].as_f64()? - playback["inSeconds"].as_f64()?;
    (playback["status"] == "playing" && playback["delayed"] != true)
        .then(|| Duration::try_from_secs_f64(position / rate).ok())
        .flatten()
}

/// What is left of a playing video.
fn remaining(playback: &Value) -> Option<Duration> {
    let end = playback["outSeconds"]
        .as_f64()
        .or_else(|| playback["duration"].as_f64());
    let rate = playback["rate"].as_f64().filter(|rate| *rate > 0.)?;
    let left = (end? - playback["currentTime"].as_f64()?) / rate;
    (playback["status"] == "playing")
        .then(|| Duration::try_from_secs_f64(left.max(0.)).ok())
        .flatten()
}

/// The next look at the clock: right at the end of the video when that comes before the next poll.
fn next_poll(playback: &Value, lead: Duration) -> Duration {
    remaining(playback).map_or(POLL, |left| {
        let rest = left.saturating_sub(lead);
        if rest < POLL * 2 {
            rest.max(Duration::from_millis(5))
        } else {
            POLL
        }
    })
}

/// The tile icon and the choice it stands for.
pub(super) fn badge(
    item: &Value,
    media: &[Value],
    t: Translator,
) -> Option<(&'static str, String)> {
    if video_loop::never_ends(item) {
        return None;
    }
    let (icon, choice) = match item[FIELD].as_str()? {
        "none" => return None,
        "next" => ("arrow-right", t.t("media.nextCue.next").to_string()),
        "first" => ("arrow-first", t.t("media.nextCue.first").to_string()),
        "random" => ("arrows-shuffle", t.t("media.nextCue.random").to_string()),
        id => {
            let target = media.iter().find(|entry| entry["id"] == id)?;
            ("link", text(target, "title").to_string())
        }
    };
    Some((icon, format!("{}: {choice}", t.t("media.nextCue"))))
}

/// The media from the bin on air, and the library it was taken from.
pub(super) struct Taken {
    pub(super) selection: Value,
    pub(super) library: String,
    /// Only the moment of ending advances: a setting changed on a held last frame waits for the next play.
    pub(super) ended: bool,
    /// Chosen once, so a random choice is the item that was made ready.
    pub(super) next: Option<String>,
    pub(super) prepared: Option<String>,
    pub(super) at: std::time::Instant,
    /// The program reported this video playing, which timed the take.
    pub(super) timed: bool,
    pub(super) picture: bool,
}

impl MediaBin {
    pub(super) fn follow_next_cue(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut wait = POLL;
            loop {
                cx.background_executor().timer(wait).await;
                wait = POLL;
                let request = this.update(cx, |this, cx| {
                    this.adopt_take(cx);
                    this.follow_airing(cx);
                    let taken = this.next_cue.as_ref()?;
                    let output = this.runtime.output.read(cx);
                    if taken.picture {
                        let item = this
                            .media
                            .iter()
                            .find(|item| item["id"] == output.live["backgroundId"])?;
                        let item = taken_media(item, &output.live);
                        let clock = json!({
                            "status": "playing", "rate": 1.,
                            "currentTime": taken.at.elapsed().as_secs_f64(),
                            "outSeconds": picture_delay(&item) + picture_duration(&item),
                        });
                        wait = next_poll(&clock, Duration::ZERO);
                        this.advance_next_cue(&clock, Duration::ZERO, cx);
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
                    cx.background_spawn(async move {
                        read_playback(&host, "media", &selection, screens)
                    })
                    .await
                };
                let _ = this.update(cx, |this, cx| {
                    if this.workspace != workspace
                        || this.runtime.output.read(cx).live["backgroundSelectionId"] != selection
                    {
                        return;
                    }
                    match answer {
                        Ok(playback) => {
                            this.correct_airing(&playback);
                            this.measure_take(&playback);
                            wait = next_poll(&playback, this.next_cue_lead);
                            this.advance_next_cue(&playback, this.next_cue_lead, cx)
                        }
                        Err(error) => this.runtime.status.update(cx, |status, cx| {
                            if status.message != error {
                                status.message = error;
                                cx.notify();
                            }
                        }),
                    }
                });
            }
        })
        .detach();
    }

    /// Slides, macros, and remotes put media on air without the bin.
    fn adopt_take(&mut self, cx: &Context<Self>) {
        let live = &self.runtime.output.read(cx).live;
        let selection = &live["backgroundSelectionId"];
        if self
            .next_cue
            .as_ref()
            .is_some_and(|taken| taken.selection == *selection)
        {
            return;
        }
        self.next_cue = self
            .media
            .iter()
            .find(|item| item["id"] == live["backgroundId"])
            .map(|item| Taken {
                selection: selection.clone(),
                library: text(item, "libraryId").to_owned(),
                // A video that is first seen after its end stays on its last frame.
                ended: true,
                next: None,
                prepared: None,
                at: std::time::Instant::now(),
                // The moment of this take is unknown, so it cannot time the next one.
                timed: true,
                picture: item["type"] == "image",
            });
    }

    /// Notes the end of the delay of a new take, and when its media replaces the previous one.
    pub(super) fn follow_airing(&mut self, cx: &mut Context<Self>) {
        let live = &self.runtime.output.read(cx).live;
        let now = std::time::Instant::now();
        let id = live["backgroundId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        let selection = &live["backgroundSelectionId"];
        if self.airing.selection != *selection {
            let delay = self
                .media
                .iter()
                .find(|item| id.as_deref() == Some(text(item, "id")))
                .map_or(0., |item| {
                    let item = taken_media(item, live);
                    if item["type"] == "image" {
                        picture_delay(&item)
                    } else {
                        item["mediaTransport"]["delaySeconds"]
                            .as_f64()
                            .unwrap_or(0.)
                    }
                });
            self.airing.selection = selection.clone();
            self.airing.until = Duration::try_from_secs_f64(delay)
                .ok()
                .and_then(|delay| now.checked_add(delay));
            cx.notify();
        }
        if id.is_none() || self.airing.until.is_some_and(|until| until <= now) {
            self.airing.until = None;
            if self.airing.shown != id {
                self.airing.shown = id;
                cx.notify();
            }
        }
    }

    /// A paused video also pauses its delay, so the program knows best when it is over.
    fn correct_airing(&mut self, playback: &Value) {
        if let (Some(until), Some(delayed)) =
            (self.airing.until.as_mut(), playback["delayed"].as_bool())
        {
            let now = std::time::Instant::now();
            *until = if delayed { now + POLL * 10 } else { now };
        }
    }

    /// The previous media, while it stays on air during the delay of the live take.
    pub(super) fn outgoing_media(&self, live: &Value) -> Option<&str> {
        (self.airing.until.is_some() && self.airing.selection == live["backgroundSelectionId"])
            .then_some(self.airing.shown.as_deref()?)
            .filter(|id| live["backgroundId"].is_string() && live["backgroundId"] != *id)
    }

    /// A video with something to follow it holds its last frame until that is on air.
    fn hold_for_next_cue(&self, follows: bool, cx: &mut Context<Self>) {
        let live = &self.runtime.output.read(cx).live;
        let held = live["backgroundTransportOverride"]["endBehavior"] == "hold";
        if live["backgroundEndBehavior"] == "hold" || held == follows {
            return;
        }
        self.runtime.output.update(cx, |output, cx| {
            output.edit_live(|live| {
                live["backgroundTransportOverride"]["endBehavior"] = if follows {
                    json!("hold")
                } else {
                    live["backgroundEndBehavior"].clone()
                };
            });
            cx.notify();
        });
    }

    /// A larger workspace takes longer to reach the program, so each take times the next one.
    fn measure_take(&mut self, playback: &Value) {
        let Some(running) = running(playback) else {
            return;
        };
        let Some(taken) = self.next_cue.as_mut().filter(|taken| !taken.timed) else {
            return;
        };
        taken.timed = true;
        if let Some(latency) = taken.at.elapsed().checked_sub(running) {
            self.next_cue_lead = (latency + DRAW).min(MAX_LEAD);
        }
    }

    fn advance_next_cue(&mut self, playback: &Value, lead: Duration, cx: &mut Context<Self>) {
        let Some(taken) = self.next_cue.as_mut().filter(|_| playback.is_object()) else {
            return;
        };
        let ending = playback["willLoop"] != true
            && playback["loop"] != true
            && remaining(playback).is_some_and(|left| left <= lead);
        let ended = (playback["status"] == "ended" || ending) && playback["error"].is_null();
        let ends_now = !std::mem::replace(&mut taken.ended, ended) && ended;
        let library = taken.library.clone();
        let chosen = taken.next.take();
        let picture = taken.picture;
        let id = &self.runtime.output.read(cx).live["backgroundId"];
        let next = self
            .media
            .iter()
            .find(|item| item["id"] == *id)
            .and_then(|item| {
                chosen
                    .filter(|id| {
                        item[FIELD] == "random" && self.media.iter().any(|entry| entry["id"] == *id)
                    })
                    .or_else(|| {
                        model::next_cue(item, &self.media, &self.libraries, &library)
                            .map(str::to_owned)
                    })
            })
            // A picture that is its own next cue simply stays up.
            .filter(|next| !(picture && *id == *next));
        if let Some(taken) = &mut self.next_cue {
            taken.next.clone_from(&next);
            if remaining(playback).is_some_and(|left| left <= PREPARE) {
                taken.prepared.clone_from(&next);
            } else if !ended && taken.prepared != next {
                taken.prepared = None;
            }
        }
        if !ended {
            self.hold_for_next_cue(next.is_some(), cx);
            self.prepare_media(cx);
        }
        let Some(next) = next.filter(|_| ends_now) else {
            return;
        };
        // Taking media by hand stops the audio playlist; the automatic step leaves it running.
        let playlist = std::mem::take(&mut self.playlist);
        self.take(&next, cx);
        self.playlist = playlist;
        // The operator may be looking at another library by now.
        if let Some(taken) = &mut self.next_cue {
            taken.library = library;
            // The program picks up its decoder a moment after this take.
            taken.prepared = Some(next);
        }
    }

    pub(super) fn next_cue_entry(&self, item: &Value, cx: &Context<Self>) -> MenuEntry {
        let t = *cx.global::<Translator>();
        let disabled = self.edits_blocked() || video_loop::never_ends(item);
        let current = item[FIELD].as_str().unwrap_or("none");
        let choice = |value: String, label: String| -> MenuEntry {
            let weak = cx.weak_entity();
            MenuItem::new(label)
                .checked(current == value)
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.menu_position = None;
                        this.patch_selected_assets(&["image", "video"], FIELD, json!(value), cx);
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
