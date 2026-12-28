use super::*;

#[derive(Clone)]
pub(crate) struct MacroMedia {
    pub macro_id: String,
    pub action: Value,
    pub asset: Value,
}

impl gpui::EventEmitter<MacroMedia> for MediaBin {}

impl MacroMedia {
    fn prepare(&mut self) -> Result<(), String> {
        let details = &self.action["details"];
        let item = &mut self.asset;
        if let Some(title) = self.action["title"]
            .as_str()
            .filter(|name| !name.is_empty())
        {
            item["title"] = json!(title);
        }
        for key in ["backgroundBehavior", "backgroundScale", "mediaEffects"] {
            if let Some(value) = details.get(key) {
                item[key] = value.clone();
            }
        }
        if item["type"] == "video" {
            let (playback, end) = orbit_host::media_action_playback(details)?;
            item["backgroundPlayback"] = json!(playback);
            item["backgroundEndBehavior"] = json!(end);
            if let Some(transport) =
                orbit_host::media_action_transport(details.get("mediaTransport"), item)
            {
                item["mediaTransport"] = transport;
            }
        }
        item["backgroundTransition"] = details["backgroundTransition"].clone();
        item["markers"] = details.get("markers").cloned().unwrap_or_else(|| json!([]));
        Ok(())
    }

    pub(super) fn patch(&mut self, key: &str, value: Value, cx: &mut Context<MediaBin>) {
        let details = &mut self.action["details"];
        match key {
            "title" => self.action["title"] = value.clone(),
            "mediaTransport"
            | "backgroundEndBehavior"
            | "backgroundScale"
            | "backgroundBehavior"
            | "backgroundTransition"
            | "mediaEffects"
            | "markers" => {
                details[key] = value.clone();
            }
            _ => return,
        }
        self.asset[key] = value;
        cx.emit(self.clone());
        cx.notify();
    }
}

/// The media of one slide, with the settings that slide owns.
pub(super) struct SlideMedia {
    item: String,
    slide: String,
    pub(super) asset: Value,
}

impl SlideMedia {
    pub(super) fn save(&self, runtime: &Runtime, cx: &mut gpui::App) {
        crate::cues::edit_slides(runtime, &self.item, cx, |slides| {
            if let Some(slide) = slides.iter_mut().find(|slide| {
                slide["id"] == self.slide && slide["mediaBackgroundId"] == self.asset["id"]
            }) {
                orbit_host::store_slide_media(slide, &self.asset);
            }
        });
    }
}

impl MediaBin {
    pub(crate) fn open_slide_inspector(&mut self, item: &str, slide: &str, cx: &mut Context<Self>) {
        let content = self.runtime.content.read(cx);
        let Some(asset) = content
            .items
            .get(item)
            .and_then(|item| item.value["slides"].as_array())
            .and_then(|slides| slides.iter().find(|entry| entry["id"] == slide))
            .and_then(|slide| {
                let asset = self
                    .media
                    .iter()
                    .find(|asset| asset["id"] == slide["mediaBackgroundId"])?;
                Some(orbit_host::slide_media_asset(slide, asset).into_owned())
            })
        else {
            return;
        };
        let Some(id) = asset["id"].as_str() else {
            return;
        };
        self.open_inspector(id, cx);
        self.reset_inspector_fields();
        self.slide_media = Some(SlideMedia {
            item: item.to_owned(),
            slide: slide.to_owned(),
            asset,
        });
    }

    /// Whether the inspector edits the asset in the library, rather than an action or a slide that uses it.
    pub(super) fn inspects_library(&self) -> bool {
        self.macro_media.is_none() && self.slide_media.is_none()
    }

    pub(crate) fn open_macro_inspector(&mut self, mut edit: MacroMedia, cx: &mut Context<Self>) {
        if let Err(message) = edit.prepare() {
            self.runtime.status.update(cx, |status, cx| {
                status.message = message;
                cx.notify();
            });
            return;
        }
        let Some(id) = edit.asset["id"].as_str() else {
            return;
        };
        self.open_inspector(id, cx);
        self.reset_inspector_fields();
        self.macro_media = Some(edit);
    }

    pub(super) fn reset_inspector_fields(&mut self) {
        self.inspector_choice = Default::default();
        self.inputs.clear();
        self.transport_rate_slider = None;
        self.inspector_transition = None;
        self.loop_dialog = None;
        self.reset_marker_editor();
        self.effect_menu = None;
        self.effect_preset_dialog = None;
        self.effect_preview_key = Value::Null;
    }

    pub(super) fn clear_macro_inspector(&mut self) {
        if self.macro_media.take().is_some() | self.slide_media.take().is_some() {
            self.inspector_open = false;
            self.reset_inspector_fields();
        }
    }

    pub(super) fn inspector_asset(&self) -> Option<&Value> {
        if let Some(edit) = &self.macro_media {
            return (edit.asset["id"] == self.selected).then_some(&edit.asset);
        }
        if let Some(edit) = &self.slide_media {
            return (edit.asset["id"] == self.selected).then_some(&edit.asset);
        }
        self.media.iter().find(|item| item["id"] == self.selected)
    }
}
