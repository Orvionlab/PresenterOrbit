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

impl MediaBin {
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
        if self.macro_media.take().is_some() {
            self.inspector_open = false;
            self.reset_inspector_fields();
        }
    }

    pub(super) fn inspector_asset(&self) -> Option<&Value> {
        if let Some(edit) = &self.macro_media {
            return (edit.asset["id"] == self.selected).then_some(&edit.asset);
        }
        self.media.iter().find(|item| item["id"] == self.selected)
    }
}
