use std::collections::HashMap;

use gpui::{
    div, prelude::*, Anchor, AnyElement, Context, Entity, SharedString, Subscription, Task,
};
use orbit_ui::controls::{
    range_state, ActionButton, ButtonVariant, CheckboxField, IconButton, Popover, RangeInput,
    SliderEvent, SliderState,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Map, Value};

use crate::settings::{audio_routing, routing_matrix::RoutingMatrix, rows};

#[path = "audio_levels.rs"]
mod levels;

pub(crate) type AudioOwner = (Value, Value);

pub(crate) struct AudioCaptureEdit(pub AudioOwner, pub Map<String, Value>);

pub(crate) struct AudioChannels {
    host: orbit_host::Host,
    prefix: &'static str,
    target: AudioOwner,
    capture: Value,
    channels: u64,
    levels: Option<levels::AudioLevels>,
    gains: HashMap<u64, (Entity<SliderState>, Subscription)>,
    routing_open: bool,
    monitor: bool,
    status: Value,
    task: Option<Task<()>>,
}

impl gpui::EventEmitter<AudioCaptureEdit> for AudioChannels {}

impl AudioChannels {
    pub fn new(host: orbit_host::Host, prefix: &'static str) -> Self {
        Self {
            host,
            prefix,
            target: (Value::Null, Value::Null),
            capture: Value::Null,
            channels: 0,
            levels: None,
            gains: HashMap::new(),
            routing_open: false,
            monitor: false,
            status: Value::Null,
            task: None,
        }
    }

    pub fn set_source(
        &mut self,
        target: AudioOwner,
        capture: &Value,
        device_channels: Option<u64>,
        active: bool,
        cx: &mut Context<Self>,
    ) {
        if self.target != target
            || self.capture["deviceName"] != capture["deviceName"]
            || self.capture["ndiSource"] != capture["ndiSource"]
        {
            if self.target.0 != target.0 {
                self.monitor = false;
            }
            self.target = target;
            self.gains.clear();
            self.levels = None;
            self.routing_open = false;
            self.status = Value::Null;
        }
        if self.capture["routing"] != capture["routing"] {
            self.gains.clear();
        }
        if self.capture["delayMs"] != capture["delayMs"]
            || self.capture["levelDb"] != capture["levelDb"]
        {
            self.levels = None;
        }
        self.capture = capture.clone();
        self.channels = device_channels
            .unwrap_or(0)
            .max(configured_channels(capture))
            .min(audio_routing::MAX_SOURCE_CHANNELS);
        if active && !capture.is_null() {
            if self.task.is_none() {
                self.poll(cx);
            }
        } else {
            self.stop(cx);
        }
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.task.take().is_some() {
            let host = self.host.clone();
            cx.background_spawn(async move { preview_audio_input(&host, Value::Null, false) })
                .detach();
        }
        self.status = Value::Null;
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.monitor = false;
        self.stop(cx);
    }

    pub fn monitor_enabled(&self) -> bool {
        self.monitor
    }

    pub(super) fn preview_meters(&self, cx: &gpui::App) -> Option<gpui::Div> {
        let peaks = self.status["channelPeaks"].as_array();
        let bars = self.channels as usize;
        if bars == 0 {
            return None;
        }
        let levels: Vec<_> = peaks
            .into_iter()
            .flatten()
            .take(bars)
            .map(|peak| {
                let db = 20. * peak.as_f64().unwrap_or_default().log10();
                ((db + 60.) * (100. / 60.)).clamp(0., 100.) as f32
            })
            .collect();
        Some(crate::output::meters::overlay(
            &levels,
            bars,
            0.,
            "inspector-audio-meters",
            cx,
        ))
    }

    pub fn toggle_monitor(&mut self, cx: &mut Context<Self>) {
        self.monitor = !self.monitor;
        cx.notify();
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let host = self.host.clone();
        self.task = Some(cx.spawn(async move |entity, cx| loop {
            let Ok((capture, monitor, target)) = entity.update(cx, |view, _| {
                (view.capture.clone(), view.monitor, view.target.clone())
            }) else {
                break;
            };
            let host = host.clone();
            let requested = capture.clone();
            let status = cx
                .background_spawn(async move {
                    preview_audio_input(&host, requested, monitor)
                        .unwrap_or_else(|error| json!({"error": error}))
                })
                .await;
            if entity
                .update(cx, |view, cx| {
                    if view.target == target && view.capture == capture && view.status != status {
                        view.status = status;
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
        }));
    }

    fn edit_audio_capture(
        &mut self,
        target: &AudioOwner,
        edit: impl FnOnce(&Value) -> Map<String, Value>,
        cx: &mut Context<Self>,
    ) {
        if &self.target != target || self.capture.is_null() {
            return;
        }
        let mut fields = edit(&self.capture);
        fields.retain(|key, value| &self.capture[key] != value);
        if !fields.is_empty() {
            apply_capture_fields(&mut self.capture, &fields);
            cx.emit(AudioCaptureEdit(target.clone(), fields));
            cx.notify();
        }
    }
    pub(crate) fn audio_monitor_button(
        &self,
        id: impl Into<gpui::ElementId>,
        cx: &Context<Self>,
    ) -> IconButton {
        IconButton::new(
            id,
            "volume",
            cx.global::<Translator>().t("inputs.audio.monitor"),
        )
        .foreground_hover(false)
        .large_icon()
        .selected(self.monitor)
        .on_click(cx.listener(|view, _, _, cx| {
            view.monitor = !view.monitor;
            cx.notify();
        }))
    }

    fn set_audio_channel(
        &mut self,
        target: &AudioOwner,
        channels: std::ops::RangeInclusive<u64>,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.edit_audio_capture(
            target,
            |capture| {
                let mut routing =
                    audio_routing::select_routing_mode(capture, true)["routing"].clone();
                for channel in channels {
                    set_channel_enabled(&mut routing, channel, enabled);
                }
                routing_fields(routing)
            },
            cx,
        );
    }

    pub(crate) fn render_block(
        &mut self,
        custom_routing: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let capture = self.capture.clone();
        let target = self.target.clone();
        let channels = self.channels;
        let disabled = capture.is_null();
        let prefix = self.prefix;
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let m = theme.metrics;
        let routing = audio_routing::select_routing_mode(&capture, true)["routing"].clone();
        let routing_button = custom_routing.unwrap_or_else(|| {
            self.audio_routing_button(&target, &routing, channels, disabled, cx)
                .into_any_element()
        });
        let mut block = div().text_size(m.font_sm).child(
            rows::row_frame(cx)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(m.space_xs)
                        .child(t.t("inputs.audio.channels"))
                        .children((!disabled).then(|| {
                            self.audio_monitor_button(format!("{prefix}-channels-monitor"), cx)
                        })),
                )
                .child(routing_button),
        );
        if channels == 0 {
            return block.into_any_element();
        }
        let peaks = self.status["channelPeaks"].clone();
        let warning = self.status["monitorError"]
            .as_str()
            .or_else(|| self.status["error"].as_str())
            .map(str::to_owned);
        block = block
            .child(
                div()
                    .px(m.space_md)
                    .pb(m.space_sm)
                    .child(
                        div()
                            .border_1()
                            .border_color(theme.colors.border)
                            .rounded(m.radius_sm)
                            .children((1..=channels).map(|channel| {
                                let weak = cx.weak_entity();
                                let target = target.clone();
                                let label = t.format(
                                    "inputs.audio.channel",
                                    &[("channel", &channel.to_string())],
                                );
                                let id =
                                    SharedString::from(format!("{prefix}-audio-channel-{channel}"));
                                let route = channel_routes(&routing, channel).next();
                                let level = route
                                    .and_then(|route| route["levelDb"].as_f64())
                                    .unwrap_or_default();
                                let gain = self.channel_gain(channel, level, &target, cx);
                                let label_gain = t.t("theme.media.volume");
                                let shown = gain.read(cx).value().end();
                                let peak = peaks[(channel - 1) as usize].as_f64().unwrap_or(0.);
                                let db = 20. * peak.log10();
                                let meter = level_meter(db, theme);
                                div()
                                    .id(id.clone())
                                    .flex()
                                    .items_center()
                                    .gap(m.space_sm)
                                    .min_h(m.control_height)
                                    .px(m.space_sm)
                                    .when(channel > 1, |row| {
                                        row.border_t_1().border_color(theme.colors.border)
                                    })
                                    .child(
                                        div()
                                            .id("channel-enabled")
                                            .debug_selector(move || id.to_string())
                                            .child(
                                                CheckboxField::new(
                                                    "enabled",
                                                    label.clone(),
                                                    channel_enabled(&capture, channel),
                                                )
                                                .bare()
                                                .on_change(move |enabled, _, cx| {
                                                    weak.update(cx, |view, cx| {
                                                        view.set_audio_channel(
                                                            &target,
                                                            channel..=channel,
                                                            enabled,
                                                            cx,
                                                        )
                                                    })
                                                    .ok();
                                                }),
                                            ),
                                    )
                                    .child(div().w(m.control_height * 3.).truncate().child(label))
                                    .child(meter)
                                    .child(
                                        div()
                                            .w(m.control_height * 1.8)
                                            .text_right()
                                            .text_color(theme.colors.text_muted)
                                            .child(if db >= -60. {
                                                format!("{db:.0} dB")
                                            } else {
                                                "−∞ dB".into()
                                            }),
                                    )
                                    .child(
                                        div().w(m.control_height * 3.).child(
                                            RangeInput::new(&gain)
                                                .label(label_gain)
                                                .disabled(route.is_none()),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .w(m.control_height * 1.7)
                                            .text_right()
                                            .child(format!("{shown:.0} dB")),
                                    )
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_start()
                            .child(t.t("inputs.audio.selectChannels"))
                            .children(
                                [
                                    ("all", "inputs.audio.selectAll", true),
                                    ("none", "common.none", false),
                                ]
                                .into_iter()
                                .map(|(id, key, enable)| {
                                    let target = target.clone();
                                    div()
                                        .flex()
                                        .items_center()
                                        .children((!enable).then_some("/"))
                                        .child(
                                            ActionButton::new(
                                                SharedString::from(format!(
                                                    "{prefix}-channels-{id}"
                                                )),
                                                t.t(key),
                                            )
                                            .compact()
                                            .variant(ButtonVariant::Ghost)
                                            .on_click(
                                                cx.listener(move |view, _, _, cx| {
                                                    view.set_audio_channel(
                                                        &target,
                                                        1..=channels,
                                                        enable,
                                                        cx,
                                                    );
                                                }),
                                            ),
                                        )
                                }),
                            ),
                    ),
            )
            .children(warning.map(|message| {
                div()
                    .px(m.space_md)
                    .text_color(theme.colors.warning)
                    .child(message)
            }));
        block.into_any_element()
    }

    fn channel_gain(
        &mut self,
        channel: u64,
        level: f64,
        target: &AudioOwner,
        cx: &mut Context<Self>,
    ) -> Entity<SliderState> {
        self.gains
            .entry(channel)
            .or_insert_with(|| {
                let state = range_state(-60., 6., 1., level as f32, cx);
                let target = target.clone();
                let subscription = cx.subscribe(&state, move |view, _, event, cx| {
                    if let SliderEvent::Release(value) = event {
                        let level = f64::from(value.end().round());
                        view.edit_audio_capture(
                            &target,
                            |capture| {
                                let mut routing = audio_routing::select_routing_mode(capture, true)
                                    ["routing"]
                                    .clone();
                                if let Some(routes) = routing["routes"].as_array_mut() {
                                    for route in
                                        routes.iter_mut().filter(|route| route["input"] == channel)
                                    {
                                        route["levelDb"] = json!(level);
                                    }
                                }
                                routing_fields(routing)
                            },
                            cx,
                        );
                    }
                    cx.notify();
                });
                (state, subscription)
            })
            .0
            .clone()
    }

    fn audio_routing_button(
        &self,
        target: &AudioOwner,
        routing: &Value,
        channels: u64,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Popover {
        let t = cx.global::<Translator>();
        let open = !disabled && self.routing_open;
        let close = cx.weak_entity();
        let popover = Popover::new(
            "video-input-audio-routing",
            ActionButton::new("video-input-routing", t.t("settings.audio.routing"))
                .compact()
                .variant(ButtonVariant::Secondary)
                .disabled(disabled)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.routing_open = !open;
                    cx.notify();
                })),
        )
        .anchor(Anchor::TopRight)
        .on_dismiss(move |_, _, cx| {
            close
                .update(cx, |view, cx| {
                    view.routing_open = false;
                    cx.notify();
                })
                .ok();
        });
        if !open {
            return popover;
        }
        let buses = routing["busChannels"].as_u64().unwrap_or(2);
        let identity = audio_routing::identity_routing(channels, buses);
        let selected = (1..=channels)
            .map(|channel| {
                (1..=buses)
                    .map(|bus| channel_routes(routing, channel).any(|route| route["bus"] == bus))
                    .collect()
            })
            .collect();
        let reset = cx.weak_entity();
        let edit = reset.clone();
        let reset_target = target.clone();
        let edit_target = target.clone();
        popover.content(
            RoutingMatrix {
                id: "video-input-routing-matrix",
                cell_id: "video-input-route",
                auto: routing == &identity,
                controls: Vec::new(),
                source_controls: Vec::new(),
                destination_controls: Vec::new(),
                destination_label: t.t("settings.audio.internalBuses"),
                destinations: (1..=buses).map(|bus| bus.to_string()).collect(),
                sources: (1..=channels)
                    .map(|channel| {
                        t.format("inputs.audio.channel", &[("channel", &channel.to_string())])
                    })
                    .collect(),
                selected,
            }
            .render(
                move |cx| {
                    reset
                        .update(cx, |view, cx| {
                            view.edit_audio_capture(
                                &reset_target,
                                |_| routing_fields(identity.clone()),
                                cx,
                            );
                            view.gains.clear();
                        })
                        .ok();
                },
                move |source, destination, cx| {
                    edit.update(cx, |view, cx| {
                        view.edit_audio_capture(
                            &edit_target,
                            |capture| {
                                let source = source as u64 + 1;
                                let bus = destination as u64 + 1;
                                let mut routing = audio_routing::select_routing_mode(capture, true)
                                    ["routing"]
                                    .clone();
                                let count = routing["sourceChannels"].as_u64().unwrap_or(1);
                                let (existing, trim, muted) = {
                                    let routes = channel_routes(&routing, source);
                                    let existing = routes.clone().any(|route| route["bus"] == bus);
                                    let trim =
                                        routes.clone().next().map(|route| route["levelDb"].clone());
                                    let muted = trim.is_some()
                                        && routes.clone().all(|route| route["muted"] == true);
                                    (existing, trim, muted)
                                };
                                routing["sourceChannels"] = json!(source.max(count));
                                routing = audio_routing::toggle_route(&routing, source, bus);
                                if let Some(trim) = trim.filter(|_| !existing) {
                                    routing = audio_routing::update_route(
                                        &routing,
                                        source,
                                        bus,
                                        json!({"levelDb": trim, "muted": muted}),
                                    );
                                }
                                routing_fields(routing)
                            },
                            cx,
                        );
                    })
                    .ok();
                },
                cx,
            ),
        )
    }
}

fn configured_channels(capture: &Value) -> u64 {
    capture["routing"]["sourceChannels"]
        .as_u64()
        .or_else(|| {
            capture["channels"]
                .as_array()?
                .iter()
                .filter_map(Value::as_u64)
                .max()
        })
        .unwrap_or(0)
}

pub(crate) fn apply_capture_fields(capture: &mut Value, fields: &Map<String, Value>) {
    if let Some(capture) = capture.as_object_mut() {
        for (key, value) in fields {
            if value.is_null() {
                capture.remove(key);
            } else {
                capture.insert(key.clone(), value.clone());
            }
        }
    }
}

fn preview_audio_input(
    host: &orbit_host::Host,
    capture: Value,
    monitor: bool,
) -> Result<Value, String> {
    host.invoke("previewAudioInput", vec![capture, json!(monitor)])
}

fn level_meter(db: f64, theme: orbit_ui::theme::Theme) -> gpui::Div {
    let fraction = ((db + 60.) / 60.).clamp(0., 1.) as f32;
    let m = theme.metrics;
    let c = theme.colors;
    let segment = |start: f32, end: f32, color: gpui::Rgba| {
        let active = ((fraction - start) / (end - start)).clamp(0., 1.);
        div()
            .h_full()
            .w(gpui::relative(end - start))
            .bg(color.opacity(0.18))
            .child(div().h_full().w(gpui::relative(active)).bg(color))
    };
    div()
        .flex()
        .flex_1()
        .h(m.space_sm)
        .rounded(m.radius_xs)
        .overflow_hidden()
        .child(segment(0., 0.72, c.success))
        .child(segment(0.72, 0.92, c.warning))
        .child(segment(0.92, 1., c.danger))
}

fn channel_enabled(capture: &Value, channel: u64) -> bool {
    if let Some(routes) = capture["routing"]["routes"].as_array() {
        return routes
            .iter()
            .any(|route| route["input"] == channel && route["muted"] == false);
    }
    capture["channels"]
        .as_array()
        .is_some_and(|channels| channels.iter().any(|entry| entry == channel))
}

fn routing_fields(routing: Value) -> Map<String, Value> {
    Map::from_iter([
        ("channels".into(), Value::Null),
        ("routing".into(), routing),
    ])
}

fn channel_routes(routing: &Value, channel: u64) -> impl Iterator<Item = &Value> + Clone {
    routing["routes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(move |route| route["input"] == channel)
}

fn set_channel_enabled(routing: &mut Value, channel: u64, enabled: bool) {
    let buses = routing["busChannels"].as_u64().unwrap_or(2);
    let sources = routing["sourceChannels"].as_u64().unwrap_or(1);
    let Some(routes) = routing["routes"].as_array_mut() else {
        return;
    };
    let mut found = false;
    for route in routes.iter_mut().filter(|route| route["input"] == channel) {
        route["muted"] = json!(!enabled);
        found = true;
    }
    if enabled && !found {
        routes.push(
            json!({"input": channel, "bus": channel.min(buses), "levelDb": 0, "muted": false}),
        );
        routing["sourceChannels"] = json!(channel.max(sources));
    }
}
