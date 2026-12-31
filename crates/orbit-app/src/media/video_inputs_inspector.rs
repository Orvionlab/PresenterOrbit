use super::super::video_inputs::{
    camera_source, media_item, open_video_input_settings, video_input_label,
};
use super::super::video_inputs_settings::thumbnail;
use super::*;
use gpui::{AnyElement, Bounds, ObjectFit, Pixels};
use orbit_ui::controls::{ContextMenu, Field, MenuEntry, MenuItem};

use crate::settings::rows::source_menu_trigger;

use crate::output::preview::{Preview, Source};

pub(super) struct VideoAction {
    pub action: Value,
    pub navigation: u64,
    pub canvas: gpui::WeakEntity<crate::canvas::SlideCanvas>,
    preview: Entity<Preview>,
}

impl MediaBin {
    pub(crate) fn open_video_action(
        &mut self,
        action: Value,
        navigation: u64,
        canvas: gpui::WeakEntity<crate::canvas::SlideCanvas>,
        cx: &mut Context<Self>,
    ) {
        self.clear_macro_inspector();
        self.stop_video_inspection(cx);
        self.reset_inspector_fields();
        self.inspector_open = true;
        self.inspector_video_input = true;
        self.inspector_tab = 0;
        self.video_action = Some(VideoAction {
            action,
            navigation,
            canvas,
            preview: cx.new(|cx| Preview::new(self.runtime.host.clone(), Default::default(), cx)),
        });
        cx.notify();
    }

    fn action_preview(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let edit = self.video_action.as_ref()?;
        let slide = json!({"width":1920,"height":1080,"backgroundEnabled":false,"layers":[],"actions":[edit.action]});
        let media = orbit_host::native_compositor::slide_preview_media(
            &self.runtime.content.read(cx).workspace,
            &slide,
            self.runtime.output.read(cx).live["liveVideoInputId"].as_str(),
        )?;
        let source = Source::MediaSlide {
            key: format!("video-action:{media}"),
            slide: std::sync::Arc::new(slide),
            media: std::sync::Arc::new(media),
        };
        edit.preview.update(cx, |preview, cx| {
            preview.set_source(
                Some(source),
                Some(orbit_ui::FrameSize {
                    width: 1920,
                    height: 1080,
                }),
                0,
                cx,
            )
        });
        Some(edit.preview.clone().into_any_element())
    }

    pub(super) fn open_video_inspector(&mut self, id: &str, rename: bool, cx: &mut Context<Self>) {
        self.clear_macro_inspector();
        self.select_asset(id, cx);
        self.inputs.clear();
        self.menu_position = None;
        self.inspector_open = true;
        self.inspector_video_input = true;
        self.inspector_rename = rename;
        self.video_inspector_source = None;
        self.inspector_tab = 0;
        let id = id.to_owned();
        self.video_inputs.update(cx, |panel, cx| {
            panel.inspected_tile = Some(id);
            panel.sync_preview(cx);
        });
        cx.notify();
    }

    pub(super) fn stop_video_inspection(&mut self, cx: &mut Context<Self>) {
        if self.inspector_video_input {
            if self.video_action.take().is_some() {
                self.reset_inspector_fields();
            }
            self.inspector_video_input = false;
            self.inspector_open = false;
            self.inspector_rename = false;
            self.video_inspector_source = None;
            self.video_inputs.update(cx, |panel, cx| {
                panel.inspected_tile = None;
                panel.sync_preview(cx);
                panel.audio_channels.update(cx, |audio, cx| audio.reset(cx));
            });
        }
    }

    pub(super) fn video_inspector_item(
        &self,
        cx: &gpui::App,
    ) -> Option<(Vec<Value>, Value, Value)> {
        let inputs = self.video_inputs.read(cx).inputs(cx);
        let (source, mut item) = if let Some(edit) = &self.video_action {
            let source = inputs
                .iter()
                .find(|source| source["id"] == edit.action["targetId"])?;
            let details = &edit.action["details"];
            (
                source,
                json!({"id":edit.action["id"], "scale":details.get("scale").unwrap_or(&source["scale"]), "mediaEffects": details["mediaEffects"]}),
            )
        } else {
            let (source, item) = media_item(&inputs, &self.selected)?;
            (source, item.clone())
        };
        let position = inputs
            .iter()
            .position(|input| input["id"] == source["id"])?;
        item["name"] = json!(video_input_label(
            source,
            position,
            cx.global::<Translator>()
        ));
        item["type"] = json!("video-input");
        let source = source.clone();
        Some((inputs, source, item))
    }

    pub(super) fn video_inspector_info(
        &mut self,
        inputs: &[Value],
        source: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let current = inputs.iter().position(|input| input["id"] == source["id"]);
        let current_label = current.map_or_else(
            || t.t("inputs.video.noSource"),
            |index| video_input_label(source, index, &t),
        );
        let source_picker = source_menu_trigger(
            "video-inspector-source",
            current_label.clone(),
            cx.listener(|this, bounds: &Bounds<Pixels>, window, cx| {
                this.video_inspector_source = Some((*bounds, window.focused(cx)));
                cx.notify();
            }),
        )
        .children(self.video_inspector_source.as_ref().map(|(bounds, focus)| {
            let weak = cx.weak_entity();
            let tile = self.selected.clone();
            let mut entries: Vec<MenuEntry> = inputs
                .iter()
                .enumerate()
                .filter_map(|(index, input)| {
                    let id = input["id"].as_str()?.to_owned();
                    let tile = tile.clone();
                    let panel = self.video_inputs.downgrade();
                    let checked = current == Some(index);
                    Some(
                        MenuItem::new(video_input_label(input, index, &t))
                            .checked(checked)
                            .on_click(move |_, _, cx| {
                                if !checked {
                                    panel
                                        .update(cx, |panel, cx| {
                                            panel.change_media_source(tile.clone(), id.clone(), cx)
                                        })
                                        .ok();
                                }
                            })
                            .into(),
                    )
                })
                .collect();
            let navigate = weak.clone();
            entries.extend([
                MenuEntry::Separator,
                MenuItem::new(t.t("inputs.video.configure"))
                    .on_click(move |_, _, cx| {
                        navigate
                            .update(cx, |this, cx| {
                                this.stop_video_inspection(cx);
                                open_video_input_settings(&this.runtime.host);
                                cx.notify();
                            })
                            .ok();
                    })
                    .into(),
            ]);
            let focus = focus.clone();
            ContextMenu::new(
                "video-inspector-source-menu",
                bounds.bottom_left(),
                entries,
                move |_, window, cx| {
                    weak.update(cx, |this, cx| {
                        this.video_inspector_source = None;
                        cx.notify();
                    })
                    .ok();
                    if let Some(focus) = &focus {
                        focus.focus(window, cx);
                    }
                },
            )
            .attached_to(*bounds)
            .width(bounds.size.width)
        }));
        let source_picker = if self.video_action.is_some() {
            div().truncate().child(current_label)
        } else {
            source_picker
        };
        let width = theme.metrics.space_lg * 6.;
        let image = thumbnail(source, ObjectFit::Contain, window, cx);
        let device = source["ndiSource"]["name"]
            .as_str()
            .or_else(|| source["cameraSource"]["deviceName"].as_str())
            .map_or_else(|| t.t("inputs.video.noSource"), str::to_owned);
        let format = camera_source(&source["cameraSource"]).map(|source| source.mode().label());
        div()
            .flex()
            .flex_col()
            .gap(theme.metrics.space_sm)
            .child(
                Field::new(t.t("theme.visibility.videoInput"), source_picker)
                    .inline()
                    .label_width(width),
            )
            .child(
                Field::new(
                    t.t("media.inspector.thumbnail"),
                    div()
                        .relative()
                        .w_full()
                        .aspect_ratio(16. / 9.)
                        .bg(theme.colors.preview_matte_bg)
                        .children(image.map(|image| div().absolute().inset_0().child(image))),
                )
                .inline()
                .label_width(width),
            )
            .child(
                Field::new(t.t("media.inspector.type"), device)
                    .inline()
                    .label_width(width),
            )
            .children(format.map(|format| {
                Field::new(t.t("videoInputs.cameraFormat"), format)
                    .inline()
                    .label_width(width)
            }))
            .into_any_element()
    }

    pub(super) fn video_inspector_preview(
        &mut self,
        source: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        if let Some(preview) = self.action_preview(cx) {
            return preview;
        }
        let (preview, meters) = self.video_inputs.update(cx, |panel, cx| {
            let capture = panel
                .linked_audio_inputs(cx)
                .into_iter()
                .find(|audio| {
                    source["audioInputId"].is_string() && audio["id"] == source["audioInputId"]
                })
                .map_or(Value::Null, |audio| audio["capture"].clone());
            let meters = panel.audio_channels.update(cx, |audio, cx| {
                audio.set_source(
                    (source["id"].clone(), source["audioInputId"].clone()),
                    &capture,
                    None,
                    panel.shown,
                    cx,
                );
                audio.preview_meters(cx)
            });
            (panel.preview_box(t, cx), meters)
        });
        let fallback = preview
            .is_none()
            .then(|| thumbnail(source, ObjectFit::Contain, window, cx))
            .flatten();
        div()
            .relative()
            .size_full()
            .children(preview)
            .children(fallback)
            .children(meters)
            .into_any_element()
    }
}
