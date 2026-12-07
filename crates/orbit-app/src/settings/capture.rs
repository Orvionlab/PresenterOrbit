//! Capture presets and controls shared by Capture Settings and the Screens window.

use crate::output::capture as output_capture;
use gpui::{div, prelude::*, AnyElement, App, Bounds, Context, Pixels, Window};
use orbit_host::{CaptureCodec, CapturePreset};
use orbit_ui::controls::{
    ActionButton, ButtonVariant, CheckboxField, Field, InputState, Select, SelectOption,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::ui::{action_row, heading, stack};
use super::view::SettingsView;
use crate::collections::model::Snapshot;

mod controls;
mod dialogs;

#[derive(Default)]
pub struct Capture {
    pub selected: String,
    pub draft: Option<Value>,
    pub error: Option<String>,
    pub busy: bool,
    workspace: String,
    preset_menu: Option<Bounds<Pixels>>,
    dialog: Option<dialogs::CaptureDialog>,
    key: Option<gpui::Entity<InputState>>,
    key_revealed: bool,
    routing_open: bool,
}

/// A new preset draft: `capture-preset-draft.ts`.
pub fn new_draft(screen: &str, id: &str, title: &str) -> Value {
    json!({
        "id": id, "title": title, "sourceScreenId": screen, "width": 1280, "height": 720,
        "fps": 30, "bitrateKbps": 10000, "audioBitrateKbps": 128, "codec": "h264",
        "outputDirectory": "",
    })
}

pub fn presets(workspace: &Value) -> Vec<Value> {
    workspace["recordingPresets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// A custom audio map is a list of recording channels, each summing screen channels 1 and 2.
pub fn toggle_map_source(map: &Value, channel: usize, source: u64) -> Value {
    let mut next = map.as_array().cloned().unwrap_or_default();
    if let Some(entry) = next.get_mut(channel).and_then(Value::as_array_mut) {
        if let Some(at) = entry.iter().position(|v| v == &json!(source)) {
            entry.remove(at);
        } else {
            entry.push(json!(source));
            entry.sort_by_key(|v| v.as_u64());
        }
    }
    Value::Array(next)
}

const CODECS: &[(CaptureCodec, &str)] = &[
    (CaptureCodec::ProResProxy, "ProRes 422 Proxy"),
    (CaptureCodec::ProResLt, "ProRes 422 LT"),
    (CaptureCodec::ProRes, "ProRes 422"),
    (CaptureCodec::ProResHq, "ProRes 422 HQ"),
    (CaptureCodec::H264, "H.264"),
    (CaptureCodec::H265, "H.265"),
    (CaptureCodec::Hap, "Hap"),
    (CaptureCodec::HapAlpha, "Hap Alpha"),
    (CaptureCodec::HapQ, "Hap Q"),
];

const OPTIONAL_CODECS: &[(CaptureCodec, &str)] = &[
    (CaptureCodec::Av1, "AV1"),
    (CaptureCodec::H264Nvenc, "H.264 (NVIDIA NVENC)"),
    (CaptureCodec::H265Nvenc, "H.265 (NVIDIA NVENC)"),
    (CaptureCodec::Av1Nvenc, "AV1 (NVIDIA NVENC)"),
    (CaptureCodec::H264Qsv, "H.264 (Intel Quick Sync)"),
    (CaptureCodec::H265Qsv, "H.265 (Intel Quick Sync)"),
    (CaptureCodec::Av1Qsv, "AV1 (Intel Quick Sync)"),
    (CaptureCodec::H264Amf, "H.264 (AMD AMF)"),
    (CaptureCodec::H265Amf, "H.265 (AMD AMF)"),
    (CaptureCodec::Av1Amf, "AV1 (AMD AMF)"),
    (CaptureCodec::H264VideoToolbox, "H.264 (Apple VideoToolbox)"),
    (CaptureCodec::H265VideoToolbox, "H.265 (Apple VideoToolbox)"),
];

const ENCODINGS: &[(u32, u32, u32, u32)] = &[
    (640, 360, 30, 4000),
    (852, 480, 30, 4000),
    (1280, 720, 30, 6000),
    (1280, 720, 30, 10000),
    (1280, 720, 30, 14000),
    (1280, 720, 60, 16000),
    (1920, 1080, 30, 20000),
    (1920, 1080, 60, 24000),
];

fn codec_id(codec: CaptureCodec) -> String {
    serde_json::to_value(codec)
        .expect("serializable capture codec")
        .as_str()
        .expect("capture codec string")
        .to_owned()
}

fn has_video_bitrate(draft: &Value) -> bool {
    serde_json::from_value::<CaptureCodec>(draft["codec"].clone())
        .map_or(true, CaptureCodec::has_video_bitrate)
}

fn encoding_id(draft: &Value) -> String {
    let bitrate_matters = has_video_bitrate(draft);
    ENCODINGS
        .iter()
        .position(|&(width, height, fps, bitrate)| {
            draft["ntsc"] != true
                && audio_bitrate(draft) == 128
                && draft["width"] == width
                && draft["height"] == height
                && draft["fps"] == fps
                && (!bitrate_matters || draft["bitrateKbps"] == bitrate)
        })
        .map_or_else(|| "custom".into(), |index| index.to_string())
}

fn audio_bitrate(draft: &Value) -> u64 {
    draft["audioBitrateKbps"].as_u64().unwrap_or(128)
}

fn capture_field(label: String, control: impl IntoElement, height: Pixels) -> impl IntoElement {
    div().w_full().max_w(height * 13.).child(
        Field::new(label, control)
            .inline()
            .label_width(height * 4.5),
    )
}

fn capture_separator(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .w_full()
        .max_w(theme.metrics.control_height * 13.)
        .border_b_1()
        .border_color(theme.colors.border_soft)
}

impl SettingsView {
    fn load_optional_capture_codecs(&mut self, cx: &mut Context<Self>) {
        if self.optional_capture_codecs.is_some() {
            return;
        }
        self.optional_capture_codecs = Some(Vec::new());
        let host = self.runtime.host.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_spawn(async move { output_capture::optional_codecs(&host) })
                .await;
            let _ = view.update(cx, |view, cx| {
                match result {
                    Ok(codecs) => view.optional_capture_codecs = Some(codecs),
                    Err(error) => view.capture.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn capture_edit(&mut self, change: impl FnOnce(&mut Value), cx: &mut Context<Self>) {
        if let Some(draft) = self.capture.draft.as_mut() {
            change(draft);
            cx.notify();
        }
    }

    pub(super) fn capture_new(&mut self, cx: &mut Context<Self>) {
        let t = *cx.global::<Translator>();
        let configs = self.screen_configs(cx);
        let screen = configs
            .as_object()
            .and_then(|map| {
                map.iter()
                    .find(|(_, c)| c["type"] == "audience" || c["type"] == "stage")
            })
            .map(|(id, _)| id.clone())
            .unwrap_or_default();
        let id = format!("recording-{}", uuid::Uuid::new_v4());
        self.capture.selected.clear();
        self.capture.draft = Some(new_draft(&screen, &id, &t.t("capture.noPreset")));
        self.capture.key = None;
        self.capture.key_revealed = false;
        self.capture.routing_open = false;
        self.capture.error = None;
        cx.notify();
    }

    pub(super) fn capture_select(&mut self, id: &str, cx: &mut Context<Self>) {
        let workspace = self.runtime.content.read(cx).workspace.clone();
        let preset = presets(&workspace).into_iter().find(|p| p["id"] == id);
        self.capture.selected = id.to_string();
        let draft = preset.map(|p| {
            if p["capture"].is_object() {
                return p["capture"].clone();
            }
            let config = &p["captureDraft"];
            let mut draft = new_draft("", id, p["title"].as_str().unwrap_or(id));
            if let Some(fields) = config.as_object() {
                draft
                    .as_object_mut()
                    .expect("capture draft object")
                    .extend(fields.clone());
            }
            draft
        });
        self.capture.draft = draft;
        self.capture.key = None;
        self.capture.key_revealed = false;
        self.capture.routing_open = false;
        self.capture.error = None;
        cx.notify();
    }

    fn capture_key(&self, cx: &App) -> String {
        self.capture
            .key
            .as_ref()
            .map(|key| key.read(cx).value().to_string())
            .unwrap_or_default()
    }

    fn capture_save(&mut self, mut preset: Value, start: bool, cx: &mut Context<Self>) {
        let Some(id) = preset["id"].as_str().map(str::to_owned) else {
            return;
        };
        let key = self.capture_key(cx);
        if !preset["streamUrl"].is_null() && !key.is_empty() {
            preset["streamKey"] = json!(key);
        }
        self.capture_write("saveCapturePreset", preset, cx, move |view, cx| {
            if view.capture.selected != id {
                view.capture_select(&id, cx);
            }
            if start {
                output_capture::run(&view.runtime, Some(id), cx);
            }
        });
    }

    fn capture_start(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.capture.draft.clone() else {
            return;
        };
        if self.capture.selected.is_empty() {
            output_capture::start_draft(&self.runtime, draft, self.capture_key(cx), cx);
        } else {
            self.capture_save(draft, true, cx);
        }
    }

    fn capture_write(
        &mut self,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
        after_save: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let path = self.runtime.content.read(cx).workspace_path.clone();
        if path.is_empty() || self.capture.busy {
            return;
        }
        #[cfg(test)]
        self.runtime
            .sent
            .borrow_mut()
            .push((method, payload.clone()));
        self.capture.busy = true;
        self.capture.error = None;
        let (host, scope) = (self.runtime.host.clone(), path.clone());
        let answer = self.runtime.lanes.workspace(&path, move |revision| {
            let saved = host.invoke(method, vec![json!(scope), payload, json!(revision)])?;
            let fresh = host.invoke("readWorkspaceSnapshot", vec![json!(scope)])?;
            Ok(json!({"workspace": fresh["workspace"], "revision": saved["revision"]}))
        });
        let runtime = self.runtime.clone();
        cx.spawn(async move |view, cx| {
            let result = answer
                .await
                .map_err(|_| "The workspace queue stopped.".to_string())
                .and_then(|result| result);
            let parsed = match result {
                Ok(done) => {
                    cx.background_spawn(async move { Snapshot::parse(&done["workspace"]) })
                        .await
                }
                Err(error) => Err(error),
            };
            view.update(cx, |view, cx| {
                if runtime.content.read(cx).workspace_path != path {
                    return;
                }
                view.capture.busy = false;
                match parsed {
                    Ok(snapshot) => {
                        runtime.content.update(cx, |content, cx| {
                            content.apply_canonical(snapshot);
                            cx.notify();
                        });
                        after_save(view, cx);
                    }
                    Err(error) => view.capture.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn capture_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let content = self.runtime.content.read(cx);
        let list = presets(&content.workspace);
        if self.capture.workspace != content.workspace_path {
            self.capture = Capture {
                workspace: content.workspace_path.clone(),
                ..Capture::default()
            };
            if let Some(id) = list
                .iter()
                .find(|entry| entry["active"] == true)
                .and_then(|entry| entry["id"].as_str())
            {
                self.capture_select(id, cx);
            } else if !self.capture.workspace.is_empty() {
                self.capture_new(cx);
            }
        }
        let capture = self.runtime.capture.read(cx);
        let status = capture.status.clone();
        let command_error = capture.error.clone();
        let active = capture.active();
        let finalizing = capture.finalizing();
        let command_busy = capture.busy;
        let configs = self.screen_configs(cx);
        let mut screens = Vec::new();
        for (role, label) in [("audience", "common.audience"), ("stage", "common.stage")] {
            let group = configs
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, config)| config["type"] == role)
                .map(|(id, config)| {
                    SelectOption::new(
                        id.clone(),
                        config["label"].as_str().unwrap_or(id).to_string(),
                    )
                })
                .collect::<Vec<_>>();
            if !group.is_empty() {
                screens.push(SelectOption::new(format!("group-{role}"), t.t(label)).disabled(true));
                screens.extend(group);
            }
        }
        let weak = cx.weak_entity();
        let mut panel = stack(cx)
            .id("settings-capture")
            .debug_selector(|| "settings-capture".into())
            .child(heading(t.t("capture.title"), cx))
            .child(self.capture_preset_picker(&list, cx))
            .child(capture_separator(cx));
        if let Some(draft) = self.capture.draft.clone() {
            let id = draft["id"].as_str().unwrap_or("").to_string();
            let streaming = !draft["streamUrl"].is_null();
            let text = |key: &str| draft[key].as_str().unwrap_or("").to_string();
            let height = theme.metrics.control_height;
            let field = |label, control: Select<String>| {
                capture_field(t.t(label), control.compact(), height)
            };
            let screen_weak = weak.clone();
            panel = panel.child(field(
                "capture.screen",
                Select::new("capture-screen", screens, Some(text("sourceScreenId"))).on_change(
                    move |screen, _, cx| {
                        screen_weak
                            .update(cx, |view, cx| {
                                view.capture_edit(|d| d["sourceScreenId"] = json!(screen), cx)
                            })
                            .ok();
                    },
                ),
            ));
            let dest_weak = weak.clone();
            panel = panel.child(field(
                "capture.destination",
                Select::new(
                    "capture-destination",
                    vec![
                        SelectOption::new("file".to_string(), t.t("capture.destinationFile")),
                        SelectOption::new("stream".to_string(), t.t("capture.destinationStream")),
                    ],
                    if streaming { "stream" } else { "file" }.to_string(),
                )
                .on_change(move |kind, _, cx| {
                    dest_weak
                        .update(cx, |view, cx| {
                            view.mask_capture_key(cx);
                            view.capture_edit(
                                |d| {
                                    if kind == "stream" {
                                        d["streamUrl"] = json!("rtmps://");
                                        d["codec"] = json!("h264");
                                    } else if let Some(o) = d.as_object_mut() {
                                        o.remove("streamUrl");
                                        o.remove("saveLocalCopy");
                                    }
                                },
                                cx,
                            )
                        })
                        .ok();
                }),
            ));
            panel = panel.child(capture_separator(cx));
            if streaming {
                let url = self.text_control(
                    &format!("capture-url-{id}"),
                    &text("streamUrl"),
                    window,
                    cx,
                    |view, value, cx| {
                        view.capture_edit(|d| d["streamUrl"] = json!(value.trim()), cx)
                    },
                );
                panel = panel.child(capture_field(t.t("capture.streamUrl"), url, height));
                panel = panel.child(self.capture_key_field(height, window, cx));
            } else {
                panel = panel.child(self.capture_directory_field(&draft, false, cx));
            }
            let codec_weak = weak.clone();
            if !streaming {
                self.load_optional_capture_codecs(cx);
            }
            let selected_codec = draft["codec"].as_str().unwrap_or("h264");
            let options = CODECS
                .iter()
                .filter(|(codec, _)| !streaming || *codec == CaptureCodec::H264)
                .map(|(codec, label)| SelectOption::new(codec_id(*codec), *label))
                .chain(OPTIONAL_CODECS.iter().filter_map(|(codec, label)| {
                    let id = codec_id(*codec);
                    let supported = self
                        .optional_capture_codecs
                        .as_ref()
                        .is_some_and(|codecs| codecs.contains(codec));
                    (!streaming && (supported || selected_codec == id))
                        .then(|| SelectOption::new(id, *label).disabled(!supported))
                }))
                .collect();
            panel = panel.child(field(
                "capture.codec",
                Select::new("capture-codec", options, selected_codec.to_owned())
                    .scrollbar(10)
                    .on_change(move |codec, _, cx| {
                        let _ = codec_weak.update(cx, |view, cx| {
                            view.capture_edit(
                                |draft| {
                                    draft["codec"] = json!(codec);
                                    draft
                                        .as_object_mut()
                                        .expect("capture draft object")
                                        .remove("container");
                                },
                                cx,
                            )
                        });
                    }),
            ));
            let bitrate_matters = has_video_bitrate(&draft);
            let encoding = encoding_id(&draft);
            let encoding_options = ENCODINGS
                .iter()
                .enumerate()
                .filter(|(index, _)| bitrate_matters || !matches!(index, 3 | 4))
                .map(|(index, (_, height, fps, bitrate))| {
                    let label = if bitrate_matters {
                        format!("{height}p{fps} ({} Mbps)", bitrate / 1000)
                    } else {
                        format!("{height}p{fps}")
                    };
                    SelectOption::new(index.to_string(), label)
                })
                .chain([SelectOption::new(
                    "custom".to_string(),
                    format!("{}…", t.t("capture.customEncoding")),
                )])
                .collect();
            let encoding_weak = weak.clone();
            panel = panel.child(field(
                "capture.encoding",
                Select::new("capture-encoding", encoding_options, encoding).on_change(
                    move |id, window, cx| {
                        let _ = encoding_weak.update(cx, |view, cx| {
                            if id == "custom" {
                                view.open_capture_encoding(window, cx);
                            } else if let Some(&(width, height, fps, bitrate)) = id
                                .parse::<usize>()
                                .ok()
                                .and_then(|index| ENCODINGS.get(index))
                            {
                                view.capture_edit(
                                    |d| {
                                        d["width"] = json!(width);
                                        d["height"] = json!(height);
                                        d["fps"] = json!(fps);
                                        d["ntsc"] = json!(false);
                                        d["bitrateKbps"] = json!(bitrate);
                                        d["audioBitrateKbps"] = json!(128);
                                    },
                                    cx,
                                );
                            }
                            cx.notify();
                        });
                    },
                ),
            ));
            if streaming {
                let local_copy = draft["saveLocalCopy"] == true;
                let owner = weak.clone();
                let label = t.t("capture.saveLocalCopy");
                panel = panel
                    .child(capture_field(
                        label.clone(),
                        CheckboxField::new("capture-save-local-copy", label, local_copy)
                            .bare()
                            .on_change(move |on, _, cx| {
                                let _ = owner.update(cx, |view, cx| {
                                    view.capture_edit(|d| d["saveLocalCopy"] = json!(on), cx);
                                });
                            }),
                        height,
                    ))
                    .child(self.capture_directory_field(&draft, !local_copy, cx));
            }
            panel = panel.child(self.capture_routing_field(&draft, height, cx));
            let validation = serde_json::from_value::<CapturePreset>(draft.clone())
                .map_err(|error| error.to_string())
                .and_then(|preset| preset.validate());
            let valid = validation.is_ok();
            if !text("sourceScreenId").is_empty()
                && !(if streaming {
                    text("streamUrl")
                } else {
                    text("outputDirectory")
                })
                .is_empty()
            {
                if let Err(error) = validation {
                    panel = panel.child(div().text_color(theme.colors.warning).child(error));
                }
            }
            panel = panel.child(
                action_row(cx).child(
                    ActionButton::new(
                        "capture-start",
                        t.t(if streaming {
                            "capture.startStream"
                        } else {
                            "capture.start"
                        }),
                    )
                    .disabled(active || finalizing || command_busy || self.capture.busy || !valid)
                    .on_click(cx.listener(|view, _, _, cx| view.capture_start(cx))),
                ),
            );
        }
        if active || finalizing {
            let state = if finalizing {
                "capture.finalizing"
            } else if status["filePath"]
                .as_str()
                .is_some_and(|path| path.starts_with("rtmp"))
            {
                "capture.streaming"
            } else {
                "capture.recording"
            };
            let elapsed = crate::automation::transport::clock(
                status["elapsedSeconds"].as_f64().unwrap_or_default(),
            );
            let missed = status["droppedFrames"]
                .as_u64()
                .unwrap_or_default()
                .to_string();
            panel = panel.child(
                action_row(cx)
                    .id("capture-status")
                    .debug_selector(|| "capture-status".into())
                    .text_size(theme.metrics.font_sm)
                    .child(div().child(t.t(state)))
                    .child(div().child(t.format("capture.elapsedStatus", &[("time", &elapsed)])))
                    .child(div().child(t.format("capture.missedStatus", &[("count", &missed)]))),
            );
        }
        if active {
            panel = panel.child(
                action_row(cx).child(
                    ActionButton::new("capture-stop", t.t("capture.stop"))
                        .disabled(command_busy)
                        .variant(ButtonVariant::Danger)
                        .on_click(cx.listener(|view, _, _, cx| {
                            output_capture::run(&view.runtime, None, cx);
                        })),
                ),
            );
        }
        panel
            .children(self.capture_preset_menu(&list, cx))
            .children(self.capture_dialog(cx))
            .children(
                self.capture
                    .error
                    .clone()
                    .or(command_error)
                    .or_else(|| status["error"].as_str().map(str::to_string))
                    .map(|e| {
                        div()
                            .id("capture-error")
                            .text_color(theme.colors.warning)
                            .child(e)
                    }),
            )
            .into_any_element()
    }
}
