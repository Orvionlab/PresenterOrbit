use super::{clock, Runtime};
use gpui::{div, prelude::*, Context, Image, ImageFormat, Task, Window};
use orbit_host::computer_music::{session, Action, Error, Track};
use orbit_ui::{
    controls::{range_state, IconButton, RangeInput, SliderEvent, SliderState},
    ActiveTheme,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

struct PendingSeek {
    target: f64,
    duration: f64,
    started: Instant,
}

impl PendingSeek {
    // Players can acknowledge a seek before publishing the new timeline.
    fn waiting(&self, reported: Option<(f64, f64)>, elapsed: Duration) -> bool {
        elapsed < Duration::from_secs(4)
            && !reported.is_some_and(|(position, _)| {
                (self.target - 0.5..=self.target + elapsed.as_secs_f64() + 0.5).contains(&position)
            })
    }
}

pub(super) struct Player {
    track: Option<Track>,
    cover: Option<Arc<Image>>,
    cover_task: Option<Task<()>>,
    progress: gpui::Entity<SliderState>,
    preview: Option<f64>,
    pending_seek: Option<PendingSeek>,
    message: &'static str,
    busy: bool,
    worker: Option<Task<()>>,
}

fn identity(track: &Track) -> (String, String, String) {
    (
        track.source.clone(),
        track.title.clone(),
        track.artist.clone(),
    )
}

impl Player {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let progress = range_state(0., 1., 0.0001, 0., cx);
        cx.subscribe(&progress, |this, _, event: &SliderEvent, cx| {
            let Some((_, duration)) = this
                .track
                .as_ref()
                .filter(|track| track.seekable && !this.busy)
                .and_then(|track| track.timeline)
            else {
                return;
            };
            match event {
                SliderEvent::Change(value) => {
                    this.preview = Some(f64::from(value.end()) * duration)
                }
                SliderEvent::Release(value) => {
                    if this.preview.take().is_some() {
                        let seconds = f64::from(value.end()) * duration;
                        this.pending_seek = Some(PendingSeek {
                            target: seconds,
                            duration,
                            started: Instant::now(),
                        });
                        if let Some(track) = &mut this.track {
                            track.timeline = Some((seconds, duration));
                        }
                        this.follow(Some(Action::Seek(seconds)), cx);
                    }
                }
            }
            cx.notify();
        })
        .detach();
        let mut player = Self {
            progress,
            preview: None,
            pending_seek: None,
            cover_task: None,
            track: None,
            cover: None,
            message: "transport.computerLoading",
            busy: false,
            worker: None,
        };
        player.follow(None, cx);
        player
    }

    fn follow(&mut self, action: Option<Action>, cx: &mut Context<Self>) {
        let mut request = self
            .track
            .as_ref()
            .zip(action)
            .map(|(track, action)| (track.source.clone(), action));
        self.busy = request.is_some();
        let mut known = self.track.as_ref().map(identity);
        self.worker = Some(cx.spawn(async move |this, cx| loop {
            let command = request.take();
            let previous = known.take();
            let result = cx
                .background_spawn(async move { session(command, previous) })
                .await;
            let failed = result.is_err();
            let Ok((key, delay)) = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Some(mut track)) => {
                        if this.track.as_ref().map(identity) != Some(identity(&track)) {
                            this.preview = None;
                            this.pending_seek = None;
                            this.cover = None;
                            this.cover_task = None;
                        }
                        if let Some(seek) = &this.pending_seek {
                            if seek.waiting(track.timeline, seek.started.elapsed()) {
                                track.timeline = Some((seek.target, seek.duration));
                            } else {
                                this.pending_seek = None;
                            }
                        }
                        if this.cover_task.is_none() {
                            this.cover_task = track.artwork.take().map(|art| {
                                cx.spawn(async move |this, cx| {
                                    let thumbnail =
                                        cx.background_spawn(async move { art.thumbnail() }).await;
                                    if let Some(bytes) = thumbnail {
                                        let _ = this.update(cx, |this, cx| {
                                            this.cover = Some(Arc::new(Image::from_bytes(
                                                ImageFormat::Png,
                                                bytes,
                                            )));
                                            cx.notify();
                                        });
                                    }
                                })
                            });
                        }
                        this.track = Some(track);
                    }
                    other => {
                        this.track = None;
                        this.preview = None;
                        this.pending_seek = None;
                        this.cover_task = None;
                        this.cover = None;
                        this.message = match other {
                            Ok(_) => "transport.computerIdle",
                            Err(Error::PlayerctlMissing) => "transport.computerMissing",
                            Err(Error::Rejected) => "transport.computerRejected",
                            Err(Error::Unavailable) if cfg!(target_os = "macos") => {
                                "transport.computerPermission"
                            }
                            Err(Error::Unavailable) => "transport.computerError",
                        };
                    }
                }
                cx.notify();
                let delay = if this.pending_seek.is_some() {
                    Duration::from_millis(150)
                } else if failed {
                    Duration::from_secs(3)
                } else {
                    Duration::from_secs(1)
                };
                (this.track.as_ref().map(identity), delay)
            }) else {
                break;
            };
            known = key;
            cx.background_executor().timer(delay).await;
        }));
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Runtime::translator(cx);
        let theme = *cx.theme();
        let m = theme.metrics;
        let c = theme.colors;
        let panel = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .justify_center()
            .px(m.space_sm)
            .gap(m.space_2xs)
            .overflow_hidden()
            .text_size(m.font_sm)
            .text_color(c.text_muted);
        let Some(track) = &self.track else {
            return panel.child(t.t(self.message));
        };
        let cover_size = m.row_height + m.space_md;
        // The cover and timeline keep their space while a player has not published them yet.
        let cover = match &self.cover {
            Some(image) => gpui::img(image.clone())
                .size(cover_size)
                .flex_none()
                .object_fit(gpui::ObjectFit::Cover)
                .rounded(m.radius_sm)
                .into_any_element(),
            None => div()
                .size(cover_size)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(orbit_ui::icon("music").text_color(c.text_muted))
                .into_any_element(),
        };
        let mut metadata = div().flex().items_center().gap(m.space_sm).child(cover);
        let title = if track.title.is_empty() {
            &track.source
        } else {
            &track.title
        };
        metadata = metadata.child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_color(c.text_strong)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(title.clone()),
                )
                .when(!track.artist.is_empty(), |el| {
                    el.child(div().truncate().child(track.artist.clone()))
                }),
        );
        let mut controls = div().flex().justify_center().items_center().gap(m.space_lg);
        for (id, icon, label, action, enabled) in [
            (
                "computer-prev",
                "player-skip-back",
                "transport.previousTrack",
                Action::Previous,
                track.previous,
            ),
            (
                "computer-toggle",
                if track.playing {
                    "player-pause"
                } else {
                    "player-play"
                },
                if track.playing {
                    "transport.pause"
                } else {
                    "transport.play"
                },
                Action::Toggle,
                track.toggle,
            ),
            (
                "computer-next",
                "player-skip-forward",
                "transport.nextTrack",
                Action::Next,
                track.next,
            ),
        ] {
            controls = controls.child(
                IconButton::new(id, icon, t.t(label))
                    .disabled(self.busy || !enabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.busy {
                            this.follow(Some(action), cx);
                            cx.notify();
                        }
                    })),
            );
        }
        let timeline = div().h(m.row_height).flex_none().when_some(
            track.timeline,
            |el, (position, duration)| {
                let position = self.preview.unwrap_or(position);
                let interactive = track.seekable;
                if self.preview.is_none() {
                    self.progress.update(cx, |state, cx| {
                        state.set_value((position / duration) as f32, window, cx)
                    });
                }
                el.child(
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(m.space_sm)
                        .text_size(m.font_xs)
                        .child(clock(position))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .when(!interactive, |bar| {
                                    bar.h(m.space_xs).bg(c.control_border).child(
                                        div()
                                            .h_full()
                                            .bg(c.accent)
                                            .w(gpui::relative((position / duration) as f32)),
                                    )
                                })
                                .when(interactive, |bar| {
                                    bar.child(RangeInput::new(&self.progress).scrub().label(
                                        t.format(
                                            "transport.progress",
                                            &[("layer", &t.t("transport.computer"))],
                                        ),
                                    ))
                                }),
                        )
                        .child(clock(duration)),
                )
            },
        );
        panel.child(metadata).child(controls).child(timeline)
    }
}
