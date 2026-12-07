//! LTC configuration, engagement and operator audition.
use super::{ui::compact_field, view::SettingsView};
use gpui::{div, prelude::*, Context, Window};
use orbit_ui::controls::{IconButton, PanelHeader, Select, SelectOption, TextInput, ToggleSwitch};
use orbit_ui::ActiveTheme;
use serde_json::{json, Value};
use std::rc::Rc;
use std::time::Duration;

#[derive(Default)]
pub struct Timecode {
    draft: Value,
    applied: Value,
    loaded: bool,
    polling_status: bool,
    polling_devices: bool,
    saving: bool,
    listening: bool,
    devices: Vec<Value>,
    status: Value,
    error: String,
    devices_error: String,
}

impl Timecode {
    fn device(&self) -> Option<&Value> {
        let saved = self.draft["audioDevice"].as_str()?;
        self.devices
            .iter()
            .find(|device| device["id"] == saved)
            .or_else(|| {
                let mut matching = self.devices.iter().filter(|device| {
                    device["legacyName"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case(saved))
                });
                let first = matching.next();
                first.filter(|_| matching.next().is_none())
            })
    }
}

fn listen_timecode_input(host: &orbit_host::Host) -> Result<Value, String> {
    host.invoke("listenTimecodeInput", vec![])
}

impl SettingsView {
    fn poll_timecode_devices(&mut self, cx: &mut Context<Self>) {
        if self.timecode.polling_devices {
            return;
        }
        self.timecode.polling_devices = true;
        let host = self.runtime.host.clone();
        cx.spawn(async move |view, cx| loop {
            let result = cx
                .background_spawn({
                    let host = host.clone();
                    async move { host.invoke("listTimecodeDevices", vec![]) }
                })
                .await;
            let keep = view.update(cx, |view, cx| {
                if view.panel != "timecode" {
                    view.timecode.polling_devices = false;
                    return false;
                }
                let timecode = &mut view.timecode;
                match result {
                    Ok(value) => {
                        let devices = crate::services::entries(&value["audioInputs"]);
                        if devices != timecode.devices || !timecode.devices_error.is_empty() {
                            timecode.devices = devices;
                            timecode.devices_error.clear();
                            cx.notify();
                        }
                    }
                    Err(error) if timecode.devices_error != error => {
                        timecode.devices_error = error;
                        cx.notify();
                    }
                    Err(_) => {}
                }
                true
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
            cx.background_executor().timer(Duration::from_secs(2)).await;
        })
        .detach();
    }

    fn poll_timecode(&mut self, cx: &mut Context<Self>) {
        if self.timecode.polling_status {
            return;
        }
        self.timecode.polling_status = true;
        let host = self.runtime.host.clone();
        cx.spawn(async move |view, cx| loop {
            let status = cx
                .background_spawn({
                    let host = host.clone();
                    async move { host.invoke("getTimecodeStatus", vec![]) }
                })
                .await;
            let keep = view.update(cx, |view, cx| {
                if view.panel != "timecode" || view.timecode.applied["source"] != "ltc" {
                    view.timecode.polling_status = false;
                    return false;
                }
                if let Some(status) = status
                    .ok()
                    .filter(|status| !view.timecode.saving && &view.timecode.status != status)
                {
                    view.timecode.status = status;
                    cx.notify();
                }
                true
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        })
        .detach();
    }

    fn edit_timecode(&mut self, field: &str, value: Value, cx: &mut Context<Self>) {
        if self.timecode.draft[field] == value {
            return;
        }
        self.timecode.draft[field] = value;
        if field == "audioDevice" {
            self.timecode.draft["audioChannel"] = json!(1);
        }
        self.save_timecode(cx);
        cx.notify();
    }

    fn save_timecode(&mut self, cx: &mut Context<Self>) {
        if self.timecode.saving || self.timecode.draft == self.timecode.applied {
            return;
        }
        let config = self.timecode.draft.clone();
        self.timecode.saving = true;
        self.timecode.error.clear();
        let host = self.runtime.host.clone();
        cx.spawn(async move |view, cx| {
            let attempted = config.clone();
            let (result, applied) = cx
                .background_spawn(async move {
                    let result = host.invoke("setTimecodeInputConfig", vec![config]);
                    let applied = if result.is_err() {
                        host.invoke("getTimecodeInputConfig", vec![]).ok()
                    } else {
                        None
                    };
                    (result, applied)
                })
                .await;
            let _ = view.update(cx, |view, cx| {
                view.timecode.saving = false;
                match result {
                    Ok(status) => {
                        view.timecode.applied = attempted.clone();
                        view.timecode.status = status;
                    }
                    Err(error) => {
                        if let Some(applied) = applied {
                            view.timecode.applied = applied;
                        }
                        view.timecode.error = error;
                    }
                }
                if view.timecode.draft != attempted {
                    view.save_timecode(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn audition_timecode(&mut self, cx: &mut Context<Self>) {
        if self.timecode.listening || self.timecode.saving {
            return;
        }
        self.timecode.listening = true;
        self.timecode.error.clear();
        let host = self.runtime.host.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_spawn(async move { listen_timecode_input(&host) })
                .await;
            let _ = view.update(cx, |view, cx| {
                view.timecode.listening = false;
                if let Err(error) = result {
                    view.timecode.error = error;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn timecode_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if !self.timecode.loaded {
            self.timecode.loaded = true;
            self.host_call("getTimecodeInputConfig", vec![], cx, |view, result, cx| {
                match result {
                    Ok(config) => {
                        view.timecode.applied = config.clone();
                        view.timecode.draft = config;
                    }
                    Err(error) => view.timecode.error = error,
                }
                cx.notify();
            });
        }
        self.poll_timecode_devices(cx);
        if self.timecode.applied["source"] == "ltc" {
            self.poll_timecode(cx);
        }
        let t = crate::state::runtime::Runtime::translator(cx);
        let height = cx.theme().metrics.control_height;
        let enabled = self.timecode.draft["source"] == "ltc";
        let ready = self.timecode.draft.is_object();
        let has_device = self.timecode.device().is_some();
        let status = &self.timecode.status;
        let clock = status["label"]
            .as_str()
            .filter(|_| status["locked"] == true);
        let weak = cx.weak_entity();
        let mut panel = super::ui::stack(cx)
            .w_full()
            .max_w(height * 13.)
            .debug_selector(|| "settings-timecode".into())
            .child(PanelHeader::new(t.t("automation.timecode.title")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(cx.theme().metrics.control_gap)
                    .child(
                        ToggleSwitch::new(
                            "timecode-enabled",
                            t.t("automation.timecode.engage"),
                            enabled,
                        )
                        .disabled(!ready || (!enabled && !has_device))
                        .on_change(move |enabled, _, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.edit_timecode(
                                    "source",
                                    json!(if enabled { "ltc" } else { "none" }),
                                    cx,
                                );
                            });
                        }),
                    )
                    .child(
                        div()
                            .text_size(cx.theme().metrics.font_2xl)
                            .child(clock.unwrap_or("00:00:00:00").to_owned()),
                    ),
            )
            .child(super::ui::muted(
                crate::automation::timecode::status_label(status, t),
                cx,
            ));
        if ready {
            panel = panel.children(self.timecode_fields(window, cx));
        }
        let status = &self.timecode.status;
        panel
            .when_some(
                status["error"]
                    .as_str()
                    .filter(|_| self.timecode.error.is_empty()),
                |panel, error| panel.child(error.to_owned()),
            )
            .child(self.timecode.error.clone())
            .child(self.timecode.devices_error.clone())
    }

    fn timecode_fields(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let t = crate::state::runtime::Runtime::translator(cx);
        let theme = *cx.theme();
        let height = theme.metrics.control_height;
        let timecode = &self.timecode;
        let draft = &timecode.draft;
        let device = timecode.device();
        let device_id = device
            .and_then(|device| device["id"].as_str())
            .or_else(|| draft["audioDevice"].as_str())
            .unwrap_or("");
        let audio: Vec<_> = timecode
            .devices
            .iter()
            .filter_map(|device| {
                Some(SelectOption::new(
                    device["id"].as_str()?.to_owned(),
                    device["name"].as_str()?.to_owned(),
                ))
            })
            .collect();
        let device_picker = timecode_select("audioDevice", audio, device_id.to_owned(), cx)
            .value_label(device.is_none().then(|| {
                t.t(if device_id.is_empty() {
                    "automation.timecode.chooseDevice"
                } else {
                    "automation.timecode.deviceUnavailable"
                })
            }));
        let monitor = IconButton::new(
            "timecode-listen",
            "microphone",
            t.t("automation.timecode.listen"),
        )
        .selected(timecode.listening)
        .disabled(
            device.is_none()
                || timecode.saving
                || timecode.listening
                || draft["audioDevice"] != timecode.applied["audioDevice"]
                || draft["audioChannel"] != timecode.applied["audioChannel"],
        )
        .on_click(cx.listener(|view, _, _, cx| view.audition_timecode(cx)));
        let channel_count = device
            .and_then(|device| device["channels"].as_u64())
            .unwrap_or(0);
        let channels = (1..=channel_count)
            .map(|channel| SelectOption::new(channel.to_string(), channel.to_string()))
            .collect();
        let channel = draft["audioChannel"].to_string();
        let weak = cx.weak_entity();
        let channel_picker = Select::new("timecode-settings-audioChannel", channels, channel)
            .compact()
            .disabled(device.is_none())
            .on_change(move |value: String, _, cx| {
                if let Ok(channel) = value.parse::<u16>() {
                    let _ = weak.update(cx, |view, cx| {
                        view.edit_timecode("audioChannel", json!(channel), cx)
                    });
                }
            });
        let mut playlists = vec![SelectOption::new(
            String::new(),
            t.t("automation.timecode.selectedPresentation"),
        )];
        playlists.extend(
            self.runtime
                .content
                .read(cx)
                .playlists
                .iter()
                .filter(|playlist| !playlist.is_folder())
                .map(|playlist| SelectOption::new(playlist.id.clone(), playlist.title.clone())),
        );
        let playlist = draft["targetPlaylistId"].as_str().unwrap_or("");
        let playlist_unavailable = !playlists.iter().any(|option| option.value == playlist);
        let playlist_picker =
            timecode_select("targetPlaylistId", playlists, playlist.to_owned(), cx).value_label(
                playlist_unavailable.then(|| t.t("automation.timecode.playlistUnavailable")),
            );
        let formats = ["auto", "24", "25", "29.97df", "29.97ndf", "30"]
            .into_iter()
            .map(|format| {
                SelectOption::new(
                    format.to_owned(),
                    if format == "auto" {
                        t.t("automation.timecode.format.auto")
                    } else {
                        format.to_owned()
                    },
                )
            })
            .collect();
        let format_picker = timecode_select(
            "format",
            formats,
            draft["format"].as_str().unwrap_or("").to_owned(),
            cx,
        );
        let offset = draft["offsetSeconds"].to_string();
        let offset = self.field_state(
            "timecode-offset",
            &offset,
            window,
            cx,
            Rc::new(|view, value, cx| match value.trim().parse::<f64>() {
                Ok(value) if (-86_400.0..=86_400.0).contains(&value) => {
                    view.edit_timecode("offsetSeconds", json!(value), cx)
                }
                _ => {
                    let t = crate::state::runtime::Runtime::translator(cx);
                    view.timecode.error = t.t("automation.timecode.invalidOffset");
                    cx.notify();
                }
            }),
            false,
        );

        vec![
            compact_field(t.t("automation.timecode.playlist"), playlist_picker, height)
                .into_any_element(),
            compact_field(
                t.t("automation.timecode.audioDevice"),
                div()
                    .flex()
                    .items_center()
                    .gap(theme.metrics.space_xs)
                    .child(div().min_w_0().flex_1().child(device_picker))
                    .child(monitor),
                height,
            )
            .into_any_element(),
            compact_field(
                t.t("automation.timecode.audioChannel"),
                channel_picker,
                height,
            )
            .into_any_element(),
            compact_field(t.t("automation.timecode.format"), format_picker, height)
                .into_any_element(),
            compact_field(
                t.t("automation.timecode.inputOffset"),
                div()
                    .debug_selector(|| "timecode-offset".into())
                    .child(TextInput::new("timecode-offset", &offset).compact()),
                height,
            )
            .into_any_element(),
        ]
    }
}

fn timecode_select(
    field: &'static str,
    options: Vec<SelectOption<String>>,
    selected: String,
    cx: &Context<SettingsView>,
) -> Select<String> {
    let weak = cx.weak_entity();
    Select::new(
        gpui::SharedString::from(format!("timecode-settings-{field}")),
        options,
        selected,
    )
    .compact()
    .on_change(move |value, _, cx| {
        let _ = weak.update(cx, |view, cx| view.edit_timecode(field, json!(value), cx));
    })
}
