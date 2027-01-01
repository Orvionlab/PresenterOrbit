//! The transport controls of the right column (`TransportControls.tsx`, `handleTransportAction`): play and pause,
//! ten seconds back and forward, and a jump to a marker for live presentation media and music. The announcement
//! player supplies its own pause state. The playback
//! clock lives in the output process, so a command is the host's `controlPlayback` sent there (non-marker
//! commands only; see the allow-list). The answer's state patch is applied to the operator's live state so the
//! next scene does not undo a pause. Picture seeks also update the UI host's preview clock.

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui::{div, prelude::*, AppContext, Bounds, Context, Entity, Pixels, SharedString, Window};
use orbit_ui::controls::{
    data_color, range_state, ContextMenu, IconButton, MenuEntry, MenuItem, RangeInput, SliderEvent,
    SliderState,
};
use orbit_ui::{icon, ActiveTheme, Translator};
use serde_json::{json, Value};

use crate::state::runtime::{output_call, Runtime};

use super::announcements;
mod computer;

/// `PlaybackCommand` for a transport button: `toggle`, `play`, `pause`, `forward`, or `backward`.
pub fn command(layer: &str, action: &str) -> Value {
    json!({"layer": layer, "action": action})
}

/// The audience screens whose program carries this layer.
pub(crate) fn layer_screens(snapshot: &Value, layer: &str) -> Vec<String> {
    crate::output::view::screens(snapshot)
        .into_iter()
        .filter(|(_, config)| {
            config["type"] == "audience"
                && (layer == "announcements" || config["contentDestination"] != "announcements")
        })
        .map(|(id, _)| id)
        .collect()
}

/// The clock of this selection on the first screen that plays it, or null. Blocks.
pub(crate) fn read_playback(
    host: &orbit_host::Host,
    layer: &str,
    selection: &Value,
    screens: Vec<String>,
) -> Result<Value, String> {
    for screen in screens {
        let (method, args) = if layer == "music" {
            ("getNativeMusicPlayback", vec![json!(screen)])
        } else {
            (
                "getNativeMediaPlayback",
                vec![json!(screen), json!(layer == "announcements")],
            )
        };
        let answer = output_call(host, method, args)?;
        let playback = &answer["playback"];
        if playback.is_object() && playback["selectionId"] == *selection {
            return Ok(playback.clone());
        }
    }
    Ok(Value::Null)
}

/// The clock of the audio or the background that an output snapshot plays, or null. Blocks.
pub(crate) fn program_clock(
    host: &orbit_host::Host,
    snapshot: &Value,
    music: bool,
) -> Result<Value, String> {
    let layer = if music { "music" } else { "media" };
    let selection = playback_selection(snapshot, layer);
    if selection.is_null() {
        return Ok(Value::Null);
    }
    read_playback(host, layer, selection, layer_screens(snapshot, layer))
}

/// `formatTimerValue` for the time row: `MM:SS`, or `H:MM:SS` from an hour.
pub fn clock(seconds: f64) -> String {
    let total = seconds.max(0.).floor() as u64;
    if total >= 3600 {
        format!("{}:{:02}:{:02}", total / 3600, total / 60 % 60, total % 60)
    } else {
        format!("{:02}:{:02}", total / 60, total % 60)
    }
}

fn marker_clock(seconds: f64) -> String {
    let centis = (seconds * 100.).round() as u64;
    format!("{}.{:02}", clock((centis / 100) as f64), centis % 100)
}

/// The asset on air for a layer, and its title.
fn on_air<'a>(live: &Value, media: &'a Value, layer: &str) -> Option<&'a Value> {
    let id = match layer {
        "music" => live["audioId"].as_str(),
        "announcements" => live["announcements"]["slide"]["mediaBackgroundId"].as_str(),
        _ => live["backgroundId"]
            .as_str()
            .or_else(|| live["liveSlide"]["mediaBackgroundId"].as_str()),
    };
    let id = id.filter(|id| !id.is_empty())?;
    media.as_array()?.iter().find(|asset| asset["id"] == id)
}

fn playback_selection<'a>(live: &'a Value, layer: &str) -> &'a Value {
    match layer {
        "music" => &live["audioSelectionId"],
        "announcements" => &live["announcements"]["selectionId"],
        _ => &live["backgroundSelectionId"],
    }
}

/// The slide timer counting down on the live slide, as the host reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct Countdown {
    pub live_key: String,
    pub delay: f64,
    pub remaining: f64,
}

impl Countdown {
    /// `None` when the host reports no countdown or one that cannot be drawn.
    pub fn from_host(answer: &Value) -> Option<Self> {
        let countdown = Self {
            live_key: answer["liveKey"].as_str()?.to_string(),
            delay: answer["delaySeconds"].as_f64()?,
            remaining: answer["remainingSeconds"].as_f64()?,
        };
        (countdown.delay > 0. && countdown.remaining.is_finite()).then_some(countdown)
    }

    /// How much of the delay has passed: 0 when the slide went live, 1 when the next slide is taken.
    pub fn progress(&self) -> f32 {
        (1. - self.remaining / self.delay).clamp(0., 1.) as f32
    }

    pub fn seconds_left(&self) -> u64 {
        self.remaining.max(0.).ceil() as u64
    }
}

/// Whether the slide on air has a slide timer; `scene` is the output snapshot, which carries the live slide.
fn counts_down(scene: &Value) -> bool {
    let action = &scene["liveSlide"]["completionAction"];
    (action != "ON_MEDIA_END"
        && scene["liveSlide"].is_object()
        && orbit_host::authoring::slide_show_duration(&scene["liveItem"]).is_some())
        || action
            .as_str()
            .is_some_and(|action| action.ends_with("AFTER_TIME"))
}

pub struct EditMarkers(pub String);
impl gpui::EventEmitter<EditMarkers> for Transport {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransportMenu {
    Offsets,
    Markers,
}

const END_OFFSETS: [u32; 9] = [0, 5, 10, 15, 20, 25, 30, 60, 90];

pub struct Transport {
    computer: Option<Entity<computer::Player>>,
    runtime: Runtime,
    media: Entity<crate::media::MediaBin>,
    before_end: u32,
    menu: Option<(TransportMenu, Bounds<Pixels>, Option<Value>)>,
    pub layer: &'static str,
    /// The last playback state read from the output process for the selected source.
    playback: Value,
    playback_key: Value,
    progress: gpui::Entity<SliderState>,
    /// The requested position, shown until a playback read that started after the seek finished.
    seeking: Option<f32>,
    seeks: u64,
    settled: u64,
    polling: bool,
    counting: bool,
    countdown: Option<Countdown>,
    status: String,
}

impl Transport {
    pub fn new(
        runtime: Runtime,
        media: Entity<crate::media::MediaBin>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&runtime.output, |_, _, cx| cx.notify()).detach();
        cx.observe(&media, |_, _, cx| cx.notify()).detach();
        cx.observe(&runtime.content, |_, _, cx| cx.notify())
            .detach();
        let progress = range_state(0., 1., 0.001, 0., cx);
        cx.subscribe(&progress, |this, _, event: &SliderEvent, cx| {
            match event {
                SliderEvent::Change(value) => this.seek("seek", Some(value.end()), cx),
                // Linked computers only follow where the drag ends.
                SliderEvent::Release(value) => {
                    this.share_media("seek", Some(value.end().into()), cx)
                }
            }
        })
        .detach();
        Self {
            computer: None,
            runtime,
            media,
            before_end: 10,
            menu: None,
            progress,
            seeking: None,
            seeks: 0,
            settled: 0,
            layer: "media",
            playback: Value::Null,
            playback_key: Value::Null,
            polling: false,
            counting: false,
            countdown: None,
            status: String::new(),
        }
    }

    fn playback_key(&self, cx: &gpui::App) -> Option<Value> {
        if self.layer == "computer" {
            return None;
        }
        let live = &self.runtime.output.read(cx).live;
        let content = self.runtime.content.read(cx);
        let asset = on_air(live, &content.workspace["media"], self.layer)?;
        let kind = if self.layer == "music" {
            "audio"
        } else {
            "video"
        };
        (asset["type"] == kind).then(|| {
            json!([
                self.layer,
                content.workspace_path,
                asset["id"],
                asset["sourcePath"],
                playback_selection(live, self.layer)
            ])
        })
    }

    fn duration(&self, cx: &gpui::App) -> Option<f64> {
        if self.playback_key(cx).as_ref() != Some(&self.playback_key)
            || !self.playback["error"].is_null()
        {
            return None;
        }
        self.playback["duration"]
            .as_f64()
            .filter(|duration| duration.is_finite() && *duration > 0.)
    }

    fn playback_range(&self, cx: &gpui::App) -> Option<(f64, f64)> {
        let duration = self.duration(cx)?;
        let start = self.playback["inSeconds"].as_f64().unwrap_or(0.);
        let end = self.playback["outSeconds"].as_f64().unwrap_or(duration);
        (end > start).then_some((start, end))
    }

    fn jump_to(&mut self, seconds: f64, cx: &mut Context<Self>) {
        if let Some((start, end)) = self.playback_range(cx) {
            let position = ((seconds - start) / (end - start)).clamp(0., 1.);
            self.seek("seek", Some(position as f32), cx);
            self.share_media("seek", Some(position), cx);
        }
    }

    /// Ten seconds back or forward.
    fn skip(&mut self, action: &str, cx: &mut Context<Self>) {
        let offset = if action == "backward" { -10. } else { 10. };
        let position = self
            .playback_range(cx)
            .zip(self.playback["currentTime"].as_f64())
            .map(|((start, end), now)| ((now + offset - start) / (end - start)).clamp(0., 1.));
        self.seek(action, None, cx);
        if position.is_some() {
            self.share_media("seek", position, cx);
        }
    }

    fn share_media(&self, value: &str, position: Option<f64>, cx: &mut Context<Self>) {
        let live = &self.runtime.output.read(cx).live;
        let id = &live[match self.layer {
            "music" => "audioId",
            "media" => "backgroundId",
            _ => return,
        }];
        // Media of the slide itself has no position of its own.
        if id.as_str().is_some_and(|id| !id.is_empty()) {
            let action = json!({"type":"media","targetId":id,"value":value,"position":position});
            crate::cues::actions::share_action(&self.runtime, action, cx);
        }
    }

    fn marker_button(
        &self,
        title: String,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let measured = bounds.clone();
        let button = IconButton::new("transport-markers", "media-marker-tag", title)
            .large_icon()
            .foreground_hover(false)
            .disabled(disabled)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.menu = Some((TransportMenu::Markers, bounds.get(), this.playback_key(cx)));
                cx.notify();
            }));
        div()
            .relative()
            .child(
                gpui::canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(button)
            .into_any_element()
    }

    fn transport_menu(
        &self,
        asset: Option<&Value>,
        markers: &[Value],
        t: Translator,
        cx: &Context<Self>,
    ) -> Option<ContextMenu> {
        let (kind, bounds, key) = self.menu.as_ref()?;
        if *key != self.playback_key(cx) {
            return None;
        }
        let weak = cx.weak_entity();
        let entries = match kind {
            TransportMenu::Offsets => END_OFFSETS
                .into_iter()
                .map(|seconds| {
                    let weak = weak.clone();
                    MenuItem::new(format!("-{seconds}"))
                        .checked(seconds == self.before_end)
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.before_end = seconds;
                                if let Some((_, end)) = this.playback_range(cx) {
                                    this.jump_to(end - f64::from(seconds), cx);
                                }
                                cx.notify();
                            });
                        })
                        .into()
                })
                .collect(),
            TransportMenu::Markers => {
                let id = asset?["id"].as_str()?.to_owned();
                let range = self.playback_range(cx);
                let mut entries = markers
                    .iter()
                    .filter_map(|marker| {
                        let seconds = marker["timeSeconds"].as_f64()?;
                        let title = marker["title"].as_str()?;
                        let weak = weak.clone();
                        Some(
                            MenuItem::new(format!("{title} · {}", marker_clock(seconds)))
                                .icon("media-marker-tag")
                                .disabled(
                                    !range.is_some_and(|(start, end)| {
                                        (start..=end).contains(&seconds)
                                    }),
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = weak.update(cx, |this, cx| this.jump_to(seconds, cx));
                                })
                                .into(),
                        )
                    })
                    .collect::<Vec<MenuEntry>>();
                if !entries.is_empty() {
                    entries.push(MenuEntry::Separator);
                }
                let add = weak.clone();
                let add_id = id.clone();
                entries.extend([
                    MenuItem::new(t.t("transport.markers.add"))
                        .icon("plus")
                        .disabled(
                            range.is_none() || self.playback["currentTime"].as_f64().is_none(),
                        )
                        .on_click(move |_, _, cx| {
                            let _ = add.update(cx, |this, cx| {
                                if let Some(seconds) = this.playback["currentTime"].as_f64() {
                                    this.media.update(cx, |media, cx| {
                                        media.add_playback_marker(&add_id, seconds, cx)
                                    });
                                }
                            });
                        })
                        .into(),
                    MenuItem::new(t.t("transport.markers.edit"))
                        .icon("pencil")
                        .on_click({
                            let weak = weak.clone();
                            move |_, _, cx| {
                                let _ = weak.update(cx, |_, cx| cx.emit(EditMarkers(id.clone())));
                            }
                        })
                        .into(),
                ]);
                entries
            }
        };
        let bounds = *bounds;
        let width = cx.theme().metrics.space_lg
            * if *kind == TransportMenu::Offsets {
                6.
            } else {
                14.
            };
        Some(
            ContextMenu::new(
                "transport-menu",
                bounds.bottom_left(),
                entries,
                move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify();
                    });
                },
            )
            .attached_to(bounds)
            .width(width),
        )
    }

    fn seek(&mut self, action: &str, position: Option<f32>, cx: &mut Context<Self>) {
        if self.duration(cx).is_none() {
            return;
        }
        let mut request = command(
            if self.layer == "music" {
                "music"
            } else {
                "media"
            },
            action,
        );
        if let Some(position) = position {
            request["position"] = json!(position);
            self.seeks += 1;
            self.seeking = Some(position);
        }
        if self.layer == "announcements" {
            request["announcementSelectionId"] =
                playback_selection(&self.runtime.output.read(cx).live, self.layer).clone();
        } else if self.layer == "media" {
            request["mediaSelectionId"] =
                playback_selection(&self.runtime.output.read(cx).live, self.layer).clone();
        }
        self.control(request, cx);
    }

    /// Sends one command to the output process and keeps the live state in step with the answer.
    pub fn control(&mut self, command: Value, cx: &mut Context<Self>) {
        self.status.clear();
        let host = self.runtime.host.clone();
        let remote = host
            .try_state::<crate::output_process::OutputRoute>()
            .is_some();
        let ticket = self.seeks;
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(
                    async move { crate::state::runtime::control_playback(&host, command) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.settled = this.settled.max(ticket);
                match outcome {
                    Ok(answer) => this.accept(&answer, remote, cx),
                    Err(error) => this.status = error,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn accept(&mut self, answer: &Value, remote: bool, cx: &mut Context<Self>) {
        if answer["patch"]
            .as_object()
            .is_some_and(|patch| !patch.is_empty())
        {
            self.runtime.output.update(cx, |output, cx| {
                if let Err(error) = output.accept_transport_patch(answer, remote) {
                    output.error = Some(error);
                }
                cx.notify();
            });
        } else {
            // A seek changes no output state, but it can take the preview away from a frozen program.
            self.runtime.output.update(cx, |_, cx| cx.notify());
        }
    }

    /// The slide timer lives in the scheduler of this process; read it while the slide on air has one.
    fn count(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.counting, true) {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            let Ok(host) = this.update(cx, |this, cx| {
                let output = this.runtime.output.read(cx);
                output
                    .snapshot
                    .as_deref()
                    .is_some_and(counts_down)
                    .then(|| this.runtime.host.clone())
            }) else {
                break;
            };
            let Some(host) = host else {
                let _ = this.update(cx, |this, cx| {
                    this.counting = false;
                    this.countdown = None;
                    cx.notify();
                });
                break;
            };
            let read = cx
                .background_spawn(async move { host.invoke("getSlideCompletion", vec![]) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok(answer) => this.countdown = Countdown::from_host(&answer),
                    Err(error) => {
                        this.countdown = None;
                        this.status = error;
                    }
                }
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        })
        .detach();
    }

    /// Stops the pending auto advance of the live slide; the saved slides keep their timers.
    fn cancel_countdown(&mut self, cx: &mut Context<Self>) {
        let Some(countdown) = self.countdown.take() else {
            return;
        };
        let host = self.runtime.host.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(async move {
                    host.invoke("cancelSlideCompletion", vec![json!(countdown.live_key)])
                })
                .await;
            if let Err(error) = outcome {
                let _ = this.update(cx, |this, cx| {
                    this.status = error;
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// The output process measures the media position; read it while media is on air.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.polling, true) {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            let Ok(Some((host, layer, key, selection, screens, fresh))) =
                this.update(cx, |this, cx| {
                    let key = this.playback_key(cx)?;
                    let output = this.runtime.output.read(cx);
                    let layer = this.layer;
                    let screens = layer_screens(output.snapshot.as_deref()?, layer);
                    (!screens.is_empty()).then(|| {
                        (
                            this.runtime.host.clone(),
                            layer,
                            key,
                            playback_selection(&output.live, layer).clone(),
                            screens,
                            (this.settled == this.seeks).then_some(this.seeks),
                        )
                    })
                })
            else {
                let _ = this.update(cx, |this, cx| {
                    this.polling = false;
                    this.playback_key = Value::Null;
                    if !this.playback.take().is_null() {
                        cx.notify();
                    }
                });
                break;
            };
            let read = cx
                .background_spawn(async move { read_playback(&host, layer, &selection, screens) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.playback_key(cx).as_ref() != Some(&key) {
                    return;
                }
                match read {
                    Ok(playback) => {
                        this.playback = playback;
                        this.playback_key = key;
                        if fresh == Some(this.seeks) {
                            this.seeking = None;
                        }
                    }
                    Err(error) => {
                        this.playback = Value::Null;
                        this.status = error;
                    }
                }
                cx.notify();
            });
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
        })
        .detach();
    }
}

/// The height of the layer tabs and the controls, with room for the "Continue" countdown so that it never
/// moves the panels.
pub fn panel_height(metrics: &orbit_ui::metrics::Metrics) -> gpui::Pixels {
    metrics.tabbar_height
        + gpui::px(1.)
        + metrics.space_snug * 3.
        + metrics.row_height * 2.
        + metrics.control_height_compact * 2.
        + metrics.space_sm
}

impl Render for Transport {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.layer == "computer" {
            return self
                .computer
                .get_or_insert_with(|| cx.new(computer::Player::new))
                .clone()
                .into_any_element();
        }
        self.computer = None;
        self.render_orbit(window, cx).into_any_element()
    }
}

impl Transport {
    fn render_orbit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t: Translator = Runtime::translator(cx);
        let layer = self.layer;
        let live = self.runtime.output.read(cx).live.clone();
        let content = self.runtime.content.read(cx);
        let workspace = content.workspace.clone();
        let workspace_path = content.workspace_path.clone();
        let asset = on_air(&live, &workspace["media"], layer);
        let playback_key = self.playback_key(cx);
        let has_playback = playback_key.is_some();
        if has_playback && self.runtime.output.read(cx).snapshot.is_some() {
            self.follow(cx);
        }
        let counting = layer == "media"
            && self
                .runtime
                .output
                .read(cx)
                .snapshot
                .as_deref()
                .is_some_and(counts_down);
        if counting {
            self.count(cx);
        }
        let announcement = &live["announcements"];
        let duration = self.duration(cx);
        let playing = has_playback
            && playback_key.as_ref() == Some(&self.playback_key)
            && self.playback["status"] == "playing"
            && if layer == "announcements" {
                announcement["player"]["status"] == "playing"
            } else {
                live["transportPlaybackPaused"][layer] != true
            };
        let start = self.playback["inSeconds"].as_f64().unwrap_or(0.);
        let end = duration.map(|duration| self.playback["outSeconds"].as_f64().unwrap_or(duration));
        let current = end
            .and_then(|_| self.playback["currentTime"].as_f64())
            .unwrap_or(0.);
        let fraction = end
            .filter(|end| *end > start)
            .map_or(0., |end| ((current - start) / (end - start)).clamp(0., 1.));
        let fraction = self.seeking.map_or(fraction, f64::from);
        self.progress.update(cx, |progress, cx| {
            progress.set_value(fraction as f32, window, cx)
        });
        let theme = *cx.theme();
        let mut controls = div()
            .flex()
            .justify_center()
            .items_end()
            .gap(theme.metrics.space_xs);
        let marker_asset = asset.filter(|_| layer != "announcements" && has_playback);
        for (name, label, action) in [
            ("backward", t.t("transport.back10"), "backward"),
            (
                "toggle",
                t.t(if playing {
                    "transport.pause"
                } else {
                    "transport.play"
                }),
                "toggle",
            ),
            ("forward", t.t("transport.forward10"), "forward"),
        ] {
            let id = SharedString::from(format!("transport-{layer}-{name}"));
            controls = controls.child(if name == "toggle" {
                let icon = if playing {
                    "player-pause"
                } else {
                    "player-play"
                };
                div()
                    .debug_selector(move || format!("transport-{icon}"))
                    .child(
                        IconButton::new(id, icon, label)
                            .large_icon()
                            .foreground_hover(true)
                            .disabled(!has_playback)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if layer == "announcements" {
                                    announcements::edit_player(
                                        &this.runtime,
                                        |player, now| {
                                            announcements::toggle(
                                                player,
                                                now,
                                                announcements::next_revision(),
                                            )
                                        },
                                        cx,
                                    );
                                } else {
                                    let value = if playing { "pause" } else { "play" };
                                    this.share_media(value, None, cx);
                                    this.control(command(layer, action), cx);
                                }
                            })),
                    )
                    .into_any_element()
            } else {
                IconButton::new(
                    id,
                    if name == "backward" {
                        "media-rewind-10"
                    } else {
                        "media-forward-10"
                    },
                    label,
                )
                .large_icon()
                .foreground_hover(false)
                .disabled(duration.is_none())
                .on_click(cx.listener(move |this, _, _, cx| this.skip(action, cx)))
                .into_any_element()
            });
        }
        let offset = self.before_end.to_string();
        let jump_label = t.format("transport.beforeEnd.jump", &[("seconds", &offset)]);
        let jump = div()
            .id("transport-end-control")
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    let anchor = Bounds::new(event.position, gpui::Size::default());
                    this.menu = Some((TransportMenu::Offsets, anchor, this.playback_key(cx)));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(
                IconButton::new(
                    "transport-jump-before-end",
                    "transport-jump-end",
                    jump_label,
                )
                .foreground_hover(false)
                .caption_above(format!("-{}", self.before_end))
                .disabled(duration.is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some((_, end)) = this.playback_range(cx) {
                        this.jump_to(end - f64::from(this.before_end), cx);
                    }
                })),
            );
        controls = controls.child(jump).child(self.marker_button(
            t.t("media.markers.tab"),
            marker_asset.is_none(),
            cx,
        ));
        let markers = marker_asset.map_or(&[][..], |asset| {
            asset["id"]
                .as_str()
                .and_then(|id| self.media.read(cx).playback_markers(&workspace_path, id))
                .or_else(|| asset["markers"].as_array().map(Vec::as_slice))
                .unwrap_or_default()
        });
        let ticks = markers
            .iter()
            .enumerate()
            .filter_map(|(index, marker)| {
                let seconds = marker["timeSeconds"].as_f64()?;
                let (start, end) = self.playback_range(cx)?;
                let label = format!("{} · {}", marker["title"].as_str()?, marker_clock(seconds));
                ((start..=end).contains(&seconds)).then(|| {
                    div()
                        .id(("transport-marker", index))
                        .debug_selector(move || format!("transport-marker-{index}"))
                        .role(gpui::Role::Button)
                        .aria_label(label.clone())
                        .tooltip(orbit_ui::controls::tooltip_text(label))
                        .absolute()
                        .top_0()
                        .left(gpui::relative(((seconds - start) / (end - start)) as f32))
                        .ml(-theme.metrics.space_md / 2.)
                        .size(theme.metrics.space_md)
                        .occlude()
                        .cursor_pointer()
                        .child(
                            icon("media-marker-tag")
                                .size(theme.metrics.space_md)
                                .text_color(
                                    marker["color"]
                                        .as_str()
                                        .map_or(theme.colors.accent, data_color),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.jump_to(seconds, cx)))
                })
            })
            .collect::<Vec<_>>();
        let mut column = div()
            .flex()
            .flex_col()
            .items_center()
            .px(theme.metrics.field_padding_x)
            .py(theme.metrics.space_snug)
            .child(
                div()
                    .h(theme.metrics.row_height)
                    .text_center()
                    .truncate()
                    .children(
                        asset
                            .filter(|_| layer != "announcements" || has_playback)
                            .and_then(|asset| asset["title"].as_str())
                            .map(|title| {
                                div()
                                    .debug_selector(|| "transport-title".into())
                                    .truncate()
                                    .child(title.to_owned())
                            }),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "transport-seek".into())
                    .relative()
                    .w_full()
                    .max_w(theme.metrics.space_lg * 27.5)
                    .child(
                        RangeInput::new(&self.progress)
                            .scrub()
                            .label(t.format(
                                "transport.progress",
                                &[(
                                    "layer",
                                    &t.t(match layer {
                                        "announcements" => "output.layer.announcement",
                                        "music" => "media.audio",
                                        _ => "cue.destination.presentation",
                                    }),
                                )],
                            ))
                            .disabled(duration.is_none()),
                    )
                    .children(ticks),
            );
        column = column
            .child(
                div()
                    .w_full()
                    .max_w(theme.metrics.space_lg * 27.5)
                    .flex()
                    .items_start()
                    .gap(theme.metrics.space_xs)
                    .text_size(theme.metrics.font_sm)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(duration.is_none(), |label| label.invisible())
                            .child(clock(current)),
                    )
                    .child(controls)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_right()
                            .when(duration.is_none(), |label| label.invisible())
                            .child(format!("-{}", clock(end.map_or(0., |end| end - current)))),
                    ),
            )
            .children(self.transport_menu(marker_asset, markers, t, cx));
        let countdown = if layer == "announcements" {
            announcements::countdown(announcement, announcements::now_ms()).and_then(
                |(delay, remaining)| {
                    Some(Countdown {
                        live_key: announcement["selectionId"].as_str()?.to_owned(),
                        delay,
                        remaining,
                    })
                },
            )
        } else {
            self.countdown.clone().filter(|_| counting)
        };
        if let Some(countdown) = countdown {
            let selection = countdown.live_key.clone();
            column = column.child(
                div()
                    .id("transport-advance")
                    .debug_selector(|| "transport-advance".into())
                    .role(gpui::Role::Button)
                    .aria_label(t.t("transport.advance.cancel"))
                    .tooltip(orbit_ui::controls::tooltip_text(
                        t.t("transport.advance.cancel"),
                    ))
                    .relative()
                    .w(gpui::relative(0.5))
                    .self_start()
                    .h(theme.metrics.control_height_compact)
                    .mt(theme.metrics.space_sm)
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(theme.metrics.field_padding_x)
                    .overflow_hidden()
                    .cursor_pointer()
                    .rounded(theme.metrics.radius_xs)
                    .bg(theme.colors.panel_bg_soft)
                    .text_size(theme.metrics.font_sm)
                    .text_color(theme.colors.text_strong)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if layer == "announcements" {
                            announcements::edit_player(
                                &this.runtime,
                                |player, _| {
                                    let mut next = player.clone();
                                    if next["selectionId"] == selection {
                                        next["player"]["intervalSeconds"] = Value::Null;
                                    }
                                    next
                                },
                                cx,
                            );
                        } else {
                            this.cancel_countdown(cx);
                        }
                    }))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(gpui::relative(countdown.progress()))
                            .bg(theme.colors.danger),
                    )
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .gap(theme.metrics.space_snug)
                            .child(icon("player-play").text_color(theme.colors.text_strong))
                            .child(t.t("transport.advance")),
                    )
                    .child(
                        div()
                            .relative()
                            .child(format!("{}s", countdown.seconds_left())),
                    ),
            );
        }
        if !self.status.is_empty() {
            column = column.child(
                div()
                    .id("transport-status")
                    .role(gpui::Role::Alert)
                    .child(t.t(&self.status)),
            );
        }
        column.into_any_element()
    }
}
