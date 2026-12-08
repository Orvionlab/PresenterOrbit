use gpui::{prelude::*, AnyElement, Bounds, Context, Pixels, Window};
use orbit_ui::controls::{ContextMenu, IconButton};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Map, Value};

use super::audio_channels::{apply_capture_fields, AudioOwner};
use super::video_inputs::{AudioEdit, VideoInputs};
use crate::settings::{
    audio_source_entries, audio_source_label, new_audio_input, rows, AudioSource,
};

fn owner(draft: &Value) -> AudioOwner {
    (draft["id"].clone(), draft["audioInputId"].clone())
}

impl VideoInputs {
    pub(super) fn audio_source_row(&self, audio: Option<&Value>, cx: &Context<Self>) -> AnyElement {
        let t = cx.global::<Translator>();
        let capture = audio.map_or(&Value::Null, |audio| &audio["capture"]);
        let trigger = rows::source_menu_trigger(
            "video-input-audio-source",
            audio_source_label(capture, t),
            cx.listener(|view, bounds: &Bounds<Pixels>, _, cx| {
                view.audio_source_menu = Some(*bounds);
                cx.notify();
            }),
        )
        .w(cx.theme().metrics.control_height * 8.);
        let menu = self
            .audio_source_menu
            .map(|bounds| self.audio_picker_menu(bounds, capture, cx));
        rows::setting_row(
            t.t("inputs.video.audioSource"),
            None,
            trigger.children(menu),
            cx,
        )
    }

    fn audio_picker_menu(
        &self,
        bounds: Bounds<Pixels>,
        capture: &Value,
        cx: &Context<Self>,
    ) -> ContextMenu {
        let weak = cx.weak_entity();
        let select = weak.clone();
        let devices = self
            .audio_devices
            .as_ref()
            .into_iter()
            .flatten()
            .filter_map(|device| Some((device["name"].as_str()?, device["channels"].as_u64()?)));
        let status = if self.loading {
            "inputs.audio.devicesLoading"
        } else if self.audio_devices.is_err() {
            "inputs.audio.devicesUnavailable"
        } else {
            "inputs.audio.noDevices"
        };
        let entries = audio_source_entries(
            Some(capture),
            devices,
            &self.sources,
            status,
            self.loading,
            cx.global::<Translator>(),
            move |source, cx| {
                select
                    .update(cx, |view, cx| view.choose_audio_source(source, cx))
                    .ok();
            },
        );
        ContextMenu::new(
            "video-input-audio-menu",
            bounds.bottom_left(),
            entries,
            move |_, _, cx| {
                weak.update(cx, |view, cx| {
                    view.audio_source_menu = None;
                    cx.notify();
                })
                .ok();
            },
        )
        .attached_to(bounds)
        .width(bounds.size.width)
    }

    fn owns_audio(&self, audio: &Value, draft: &Value, cx: &gpui::App) -> bool {
        audio["videoOnly"] == true
            && !self
                .inputs(cx)
                .iter()
                .any(|video| video["id"] != draft["id"] && video["audioInputId"] == audio["id"])
    }

    fn choose_audio_source(&mut self, source: AudioSource, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_ref() else {
            return;
        };
        let id = draft["audioInputId"].as_str();
        let inputs = self.linked_audio_inputs(cx);
        let current = inputs
            .iter()
            .find(|audio| id.is_some_and(|id| audio["id"] == id));
        let private = current.filter(|audio| self.owns_audio(audio, draft, cx));
        let Some(name) = source.name() else {
            if id.is_some() {
                let remove = private
                    .and_then(|audio| audio["id"].as_str())
                    .map(|id| AudioEdit::Remove(id.to_owned()));
                self.edit_draft(
                    |draft| {
                        if let Some(fields) = draft.as_object_mut() {
                            fields.remove("audioInputId");
                        }
                    },
                    cx,
                );
                self.autosave_with_audio(remove, cx);
            }
            return;
        };
        if private.is_some_and(|audio| source.selected(&audio["capture"])) {
            return;
        }
        let mut audio = private.cloned().unwrap_or_else(new_audio_input);
        audio["title"] = json!(name);
        if let Some(current) = current.filter(|audio| source.selected(&audio["capture"])) {
            audio["capture"] = current["capture"].clone();
        }
        source.apply(&mut audio);
        self.save_direct_audio(audio, cx);
    }

    fn save_direct_audio(&mut self, mut audio: Value, cx: &mut Context<Self>) {
        audio["videoOnly"] = json!(true);
        self.edit_draft(|draft| draft["audioInputId"] = audio["id"].clone(), cx);
        self.autosave_with_audio(Some(AudioEdit::Set(audio)), cx);
    }

    pub(super) fn preview_monitor_button(&self, cx: &Context<Self>) -> IconButton {
        IconButton::new(
            "video-input-preview-audio",
            "volume",
            cx.global::<Translator>().t("inputs.audio.monitor"),
        )
        .large_icon()
        .foreground_hover(false)
        .selected(self.audio_channels.read(cx).monitor_enabled())
        .on_click(cx.listener(|view, _, _, cx| {
            view.audio_channels
                .update(cx, |channels, cx| channels.toggle_monitor(cx));
        }))
    }

    pub(super) fn apply_channel_edit(
        &mut self,
        target: &AudioOwner,
        fields: &Map<String, Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = target.1.as_str() else { return };
        if self.draft.as_ref().map(owner).as_ref() != Some(target) {
            return;
        }
        let inputs = self.linked_audio_inputs(cx);
        let Some(audio) = inputs
            .iter()
            .find(|audio| audio["id"] == id && audio["capture"].is_object())
        else {
            return;
        };
        let mut fields = fields.clone();
        fields.retain(|key, value| &audio["capture"][key] != value);
        if fields.is_empty() {
            return;
        }
        if self
            .draft
            .as_ref()
            .is_some_and(|draft| self.owns_audio(audio, draft, cx))
        {
            self.mutate_with_audio(
                |current| Ok(current.to_vec()),
                Some(AudioEdit::Capture(id.to_string(), fields)),
                cx,
            );
        } else {
            let mut direct = new_audio_input();
            direct["capture"] = audio["capture"].clone();
            direct["title"] = json!(audio_source_label(
                &direct["capture"],
                cx.global::<Translator>()
            ));
            apply_capture_fields(&mut direct["capture"], &fields);
            self.save_direct_audio(direct, cx);
        }
    }

    pub(super) fn audio_controls_rows(
        &mut self,
        draft: &Value,
        audio: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let target = owner(draft);
        let capture = audio.map_or(&Value::Null, |audio| &audio["capture"]);
        let device_channels = capture["deviceName"].as_str().and_then(|name| {
            self.audio_devices.as_ref().ok()?.iter().find_map(|device| {
                (device["name"] == name)
                    .then(|| device["channels"].as_u64())
                    .flatten()
            })
        });
        self.audio_channels.update(cx, |channels, cx| {
            channels.set_source(target, capture, device_channels, self.shown, cx);
            let mut rows = Vec::from(channels.render_levels(window, cx));
            rows.push(channels.render_block(None, cx));
            rows
        })
    }
}
