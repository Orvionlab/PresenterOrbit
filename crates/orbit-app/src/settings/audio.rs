//! `AudioSettingsPanel.tsx` and `AudioRoutingPanel.tsx`. Edits go through `applyAudioSettings`; the output
//! process picks them up from the scene's `audioSettings`, so the routing reaches its sinks without a second call.

use gpui::{div, prelude::*, Anchor, AnyElement, Context, Entity, SharedString, Window};
use orbit_ui::controls::{
    range_state, ActionButton, ButtonVariant, Popover, RangeInput, SelectOption, SliderEvent,
    SliderState,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::audio_logic::{self as logic, Device};
use super::persist;
use super::routing_matrix::RoutingMatrix;
use super::rows::{column, group as group_rows, select_row, setting_row, toggle_row};
use super::ui::{heading, stack};
use super::view::SettingsView;

#[derive(Default)]
pub struct Audio {
    /// Level sliders for the inspector, main output and SDI/NDI output.
    pub levels: std::collections::HashMap<&'static str, Entity<SliderState>>,
    /// `inspector`, `main`, `sdiNdi`, or empty: which routing popover is open.
    pub routing_open: String,
    pub devices: Vec<Device>,
    /// Channels of each output device that reports them; `system` is the default device.
    pub device_channels: std::collections::HashMap<String, u64>,
    pub loaded: bool,
}

impl SettingsView {
    /// Lists the audio output devices once.
    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn load_audio_devices(&mut self, cx: &mut Context<Self>) {
        if self.audio.loaded {
            return;
        }
        self.audio.loaded = true;
        self.refresh_audio_devices(cx);
    }

    /// Reads the audio output devices off the UI thread. Opening a sink is the output process' work; the list only
    /// reads device names and channel counts. An open routing popover follows the count of its device.
    fn refresh_audio_devices(&mut self, cx: &mut Context<Self>) {
        self.host_call(
            "listAudioOutputDevices",
            Vec::new(),
            cx,
            |view, result, cx| match result {
                Ok(list) => {
                    view.audio.device_channels.clear();
                    for device in list.as_array().into_iter().flatten() {
                        if let (Some(id), Some(channels)) =
                            (device["id"].as_str(), device["channels"].as_u64())
                        {
                            let known = &mut view.audio.device_channels;
                            let channels = channels.min(logic::MAX_OUTPUT_CHANNELS as u64);
                            known.entry(id.to_string()).or_insert(channels);
                            if device["default"] == json!(true) {
                                known.entry("system".to_string()).or_insert(channels);
                            }
                        }
                    }
                    view.audio.devices = list
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|device| {
                            Some((
                                device["id"].as_str()?.to_string(),
                                device["label"].as_str()?.to_string(),
                            ))
                        })
                        .collect();
                    view.adopt_device_channels(cx);
                    cx.notify();
                }
                Err(error) => view.fail(error, cx),
            },
        );
    }

    fn adopt_device_channels(&mut self, cx: &mut Context<Self>) {
        let group = self.audio.routing_open.clone();
        let section = self.audio_settings(cx)[group.as_str()].take();
        let Some(channels) = self.reported_channels(&section) else {
            return;
        };
        if section["routing"]["deviceChannels"] != json!(channels) {
            let next = logic::resize_destinations(&section["routing"], channels as f64);
            self.audio_update(&group, "routing", next, cx);
        }
    }

    /// The channels the device of a group reports; `None` for NDI, no device, and a device that is gone.
    fn reported_channels(&self, section: &Value) -> Option<u64> {
        self.audio
            .device_channels
            .get(section["device"].as_str()?)
            .copied()
    }

    pub(super) fn audio_settings(&self, cx: &gpui::App) -> Value {
        logic::get_audio_settings(&self.settings(cx))
    }

    pub(super) fn apply_audio(&mut self, audio: Value, cx: &mut Context<Self>) {
        let task = persist::apply_audio(&self.runtime, cx, audio);
        self.report(task, cx);
    }

    pub(super) fn audio_update(
        &mut self,
        group: &str,
        field: &str,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        let device_channels = (field == "device")
            .then(|| self.audio.device_channels.get(value.as_str()?).copied())
            .flatten();
        let mut audio = logic::update_setting(
            &self.audio_settings(cx),
            group,
            field,
            value,
            &self.audio.devices,
        );
        if let Some(channels) = device_channels {
            audio[group]["routing"] =
                logic::resize_destinations(&audio[group]["routing"], channels as f64);
        }
        self.apply_audio(audio, cx);
    }

    pub(super) fn audio_toggle_channel(
        &mut self,
        group: &str,
        channel: &str,
        device_channel: usize,
        cx: &mut Context<Self>,
    ) {
        let audio = logic::toggle_channel(&self.audio_settings(cx), group, channel, device_channel);
        self.apply_audio(audio, cx);
    }

    pub(super) fn audio_toggle_mode(
        &mut self,
        group: &str,
        channel: &str,
        mode: &str,
        cx: &mut Context<Self>,
    ) {
        let audio = logic::toggle_mode(&self.audio_settings(cx), group, channel, mode);
        self.apply_audio(audio, cx);
    }

    /// The routing row of a group; the matrix opens in a popover on its button.
    fn audio_routing_row(
        &mut self,
        group: &'static str,
        section: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let open = self.audio.routing_open == group;
        let owner = cx.weak_entity();
        let popover = Popover::new(
            SharedString::from(format!("audio-{group}-routing-popover")),
            ActionButton::new(
                SharedString::from(format!("audio-{group}-routing")),
                t.t("settings.audio.routing"),
            )
            .variant(ButtonVariant::Secondary)
            .on_click(cx.listener(move |view, _, _, cx| {
                view.audio.routing_open = if open {
                    String::new()
                } else {
                    view.refresh_audio_devices(cx);
                    group.to_string()
                };
                cx.notify();
            })),
        )
        .anchor(Anchor::TopRight)
        .on_dismiss(move |_, _, cx| {
            owner
                .update(cx, |view, cx| {
                    view.audio.routing_open.clear();
                    cx.notify();
                })
                .ok();
        });
        let control = if open {
            popover.content(self.audio_routing_matrix(group, section, window, cx))
        } else {
            popover
        };
        setting_row(t.t("settings.audio.routing"), None, control, cx)
    }

    /// `AudioLevelRow`: the level slider and its `dB` output.
    fn audio_level_row(
        &mut self,
        group: &'static str,
        section: &Value,
        label: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let level = section["level"].as_f64().unwrap_or(0.).clamp(-60., 6.);
        let level_state = self
            .audio
            .levels
            .entry(group)
            .or_insert_with(|| {
                let state = range_state(-60., 6., 1., level as f32, cx);
                cx.subscribe(&state, move |this, _, event: &SliderEvent, cx| {
                    let SliderEvent::Change(value) = event else {
                        return;
                    };
                    this.audio_update(group, "level", json!(value.end().round() as f64), cx);
                })
                .detach();
                state
            })
            .clone();
        let shown = level_state.read(cx).value().end().round();
        setting_row(
            t.t("settings.audio.level"),
            None,
            div()
                .flex()
                .items_center()
                .gap(theme.metrics.space_sm)
                .child(
                    div()
                        .w(gpui::px(190.))
                        .child(RangeInput::new(&level_state).label(label)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .w(gpui::px(64.))
                        .min_h(theme.metrics.control_height)
                        .px(theme.metrics.space_snug)
                        .rounded(theme.metrics.radius_sm)
                        .border_1()
                        .border_color(theme.colors.control_border)
                        .bg(theme.colors.field_bg)
                        .font_weight(gpui::FontWeight::BOLD)
                        .child(format!("{shown}dB")),
                ),
            cx,
        )
    }

    /// `AudioDelayRow`: a number field with `ms` beside it.
    pub(super) fn audio_delay_row(
        &mut self,
        group: &'static str,
        section: &Value,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let delay = section["delay"].as_f64().unwrap_or(0.).max(0.);
        let control = self.number_control(
            &format!("audio-{group}-delay"),
            &delay.to_string(),
            (0., f64::MAX),
            1.,
            window,
            cx,
            move |view, text, cx| {
                if let Some(value) = text.trim().parse::<f64>().ok().filter(|v| v.is_finite()) {
                    view.audio_update(group, "delay", json!(value.max(0.)), cx);
                }
            },
        );
        setting_row(
            label,
            None,
            div()
                .flex()
                .items_center()
                .gap(theme.metrics.space_sm)
                .child(div().w(gpui::px(110.)).child(control))
                .child(div().child("ms")),
            cx,
        )
    }

    fn audio_device_row(
        &mut self,
        group: &'static str,
        section: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let translate = |key: &str| t.t(key);
        let mut options = logic::device_options(
            &self.audio.devices,
            section["device"].as_str(),
            section["deviceLabel"].as_str().unwrap_or(""),
            &translate,
        );
        if group == "inspector" {
            // The inspector always plays somewhere: no "none", and the default device is the system setting.
            options.retain(|(value, _)| value != "none");
            for option in options.iter_mut().filter(|(value, _)| value == "system") {
                option.1 = t.t("settings.audio.inspector.systemSetting");
            }
        }
        let weak = cx.weak_entity();
        select_row(
            SharedString::from(format!("audio-{group}-device")),
            t.t("settings.audio.device"),
            options
                .into_iter()
                .map(|(value, label)| SelectOption::new(value, label))
                .collect(),
            section["device"]
                .as_str()
                .unwrap_or(if group == "main" { "none" } else { "system" })
                .to_string(),
            move |value, _, cx| {
                weak.update(cx, |view, cx| {
                    view.audio_update(group, "device", json!(value), cx)
                })
                .ok();
            },
            cx,
        )
    }

    fn audio_group(
        &mut self,
        group: &'static str,
        audio: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let section = audio[group].clone();
        let mut rows = Vec::new();
        match group {
            "sdiNdi" => {
                let weak = cx.weak_entity();
                rows.push(toggle_row(
                    "audio-sdi-ndi-enabled",
                    t.t("settings.audio.enable"),
                    None,
                    section["enabled"] != json!(false),
                    move |enabled, _, cx| {
                        weak.update(cx, |view, cx| {
                            view.audio_update("sdiNdi", "enabled", json!(enabled), cx)
                        })
                        .ok();
                    },
                    cx,
                ));
                rows.push(self.audio_routing_row(group, &section, window, cx));
            }
            "inspector" => {
                rows.push(self.audio_device_row(group, &section, cx));
                rows.push(self.audio_level_row(
                    group,
                    &section,
                    t.t("settings.audio.inspector.level"),
                    cx,
                ));
                rows.push(self.audio_routing_row(group, &section, window, cx));
            }
            _ => {
                rows.push(self.audio_device_row(group, &section, cx));
                rows.push(self.audio_routing_row(group, &section, window, cx));
            }
        }
        if group != "inspector" {
            rows.push(self.audio_level_row(
                group,
                &section,
                format!("{} (dB)", t.t("settings.audio.level")),
                cx,
            ));
            rows.push(self.audio_delay_row(
                group,
                &section,
                t.t("settings.audio.delay"),
                window,
                cx,
            ));
        }
        stack(cx)
            .child(heading(
                t.t(match group {
                    "inspector" => "settings.audio.inspector",
                    "main" => "settings.audio.main",
                    _ => "settings.audio.sdiNdi",
                }),
                cx,
            ))
            .child(group_rows(rows, cx))
            .into_any_element()
    }

    fn audio_routing_matrix(
        &mut self,
        group: &'static str,
        section: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let routing = &section["routing"];
        let device_channels = routing["deviceChannels"].as_u64().unwrap_or(2) as usize;
        let buses = routing["proChannels"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        // A device reports its own count; only a group without one, such as NDI, has it entered here.
        let mut controls = Vec::new();
        if self.reported_channels(section).is_none() {
            let destination_routing = routing.clone();
            let channels = self.number_field(
                &format!("audio-{group}-outputs"),
                t.t("settings.audio.outputChannels"),
                &device_channels.to_string(),
                (1., logic::MAX_OUTPUT_CHANNELS as f64),
                1.,
                window,
                cx,
                move |view, text, cx| {
                    if let Ok(count) = text.trim().parse::<f64>() {
                        let next = logic::resize_destinations(&destination_routing, count);
                        view.audio_update(group, "routing", next, cx);
                    }
                },
            );
            controls.push(div().w(gpui::px(110.)).child(channels).into_any_element());
        }
        let selected: Vec<Vec<bool>> = buses
            .iter()
            .map(|bus| {
                (1..=device_channels)
                    .map(|channel| bus["channels"][channel.to_string()] == json!(true))
                    .collect()
            })
            .collect();
        let auto = selected.iter().enumerate().all(|(bus, channels)| {
            channels
                .iter()
                .enumerate()
                .all(|(channel, on)| *on == (bus == channel))
        });
        let label = |index: usize| format!("{} {}", t.t("settings.audio.orbitChannel"), index + 1);
        let mode_button = |id: String, label: String, mode: &str, on: bool| {
            let mode = t.t(&format!("settings.audio.mode.{mode}"));
            let initial: String = mode.chars().take(1).collect();
            ActionButton::new(SharedString::from(id), initial)
                .accessibility_label(format!("{label}: {mode}"))
                .square()
                .selected(on)
                .variant(ButtonVariant::Secondary)
        };
        let source_controls = buses
            .iter()
            .enumerate()
            .map(|(index, bus)| {
                let id = bus["id"].as_str().unwrap_or("").to_string();
                ["mute", "solo", "tone"]
                    .map(|mode| {
                        let bus_id = id.clone();
                        mode_button(
                            format!("audio-{group}-{id}-{mode}"),
                            label(index),
                            mode,
                            bus["modes"][mode] == json!(true),
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.audio_toggle_mode(group, &bus_id, mode, cx)
                        }))
                        .into_any_element()
                    })
                    .into()
            })
            .collect();
        let destination_controls = ["mute", "tone"]
            .map(|mode| {
                (1..=device_channels)
                    .map(|channel| {
                        mode_button(
                            format!("audio-{group}-device-{channel}-{mode}"),
                            format!("{} {channel}", t.t("settings.audio.deviceChannel")),
                            mode,
                            routing["deviceModes"][channel.to_string()][mode] == json!(true),
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            let audio = logic::toggle_device_mode(
                                &view.audio_settings(cx),
                                group,
                                channel,
                                mode,
                            );
                            view.apply_audio(audio, cx);
                        }))
                        .into_any_element()
                    })
                    .collect()
            })
            .into();
        let bus_ids: Vec<String> = buses
            .iter()
            .map(|bus| bus["id"].as_str().unwrap_or("").to_string())
            .collect();
        let reset = cx.weak_entity();
        let edit = reset.clone();
        let identity = logic::identity_routing(routing);
        RoutingMatrix {
            id: "audio-output-routing-matrix",
            cell_id: "audio-output-route",
            destination_label: t.t("settings.audio.deviceChannel"),
            destinations: (1..=device_channels)
                .map(|channel| channel.to_string())
                .collect(),
            sources: (0..buses.len()).map(label).collect(),
            selected,
            auto,
            controls,
            source_controls,
            destination_controls,
        }
        .render(
            move |cx| {
                reset
                    .update(cx, |view, cx| {
                        view.audio_update(group, "routing", identity.clone(), cx)
                    })
                    .ok();
            },
            move |source, destination, cx| {
                edit.update(cx, |view, cx| {
                    view.audio_toggle_channel(group, &bus_ids[source], destination + 1, cx)
                })
                .ok();
            },
            cx,
        )
        .into_any_element()
    }

    pub(super) fn audio_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        #[cfg(not(test))]
        self.load_audio_devices(cx);
        let t = *cx.global::<Translator>();
        let audio = self.audio_settings(cx);
        let channels = self.number_control(
            "audio-channel-count",
            &logic::channel_count(&audio).to_string(),
            (2., logic::MAX_BUS_CHANNELS as f64),
            1.,
            window,
            cx,
            move |view, text, cx| {
                if let Ok(count) = text.trim().parse::<f64>() {
                    let audio = logic::set_channel_count(&view.audio_settings(cx), count.round());
                    view.apply_audio(audio, cx);
                }
            },
        );
        let count = group_rows(
            [setting_row(
                t.t("settings.audio.channelCount"),
                None,
                div().w(gpui::px(110.)).child(channels),
                cx,
            )],
            cx,
        );
        let inspector = self.audio_group("inspector", &audio, window, cx);
        let main = self.audio_group("main", &audio, window, cx);
        let sdi = self.audio_group("sdiNdi", &audio, window, cx);
        column(cx)
            .id("settings-audio")
            .child(heading(t.t("settings.nav.audio"), cx))
            .child(count)
            .child(inspector)
            .child(main)
            .child(sdi)
            .into_any_element()
    }
}
