//! `VideoInputsSettingsBridge.tsx` and `VideoInputFields.tsx`: the video side of the Inputs settings tab. A list
//! of the inputs, and for the selected one rows of fields that save at once when the draft is valid. The name
//! saves when its field is left, as every text field of the settings does.

use std::{future::Future, io::Cursor, sync::Arc};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use gpui::{div, prelude::*, px, AnyElement, Context, SharedString, Window};
use orbit_ui::controls::{
    input_state, ActionButton, ButtonVariant, ContextMenu, IconButton, InputEvent, MenuEntry,
    MenuItem, TextInput,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::video_inputs::*;
use crate::settings::rows::{setting_field_row, setting_row, InputList, InputListAction};

struct InputThumbnail;

impl gpui::Asset for InputThumbnail {
    type Source = SharedString;
    type Output = Option<Arc<gpui::Image>>;

    fn load(
        source: SharedString,
        cx: &mut gpui::App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        cx.background_spawn(async move {
            let bytes = STANDARD.decode(source.as_bytes()).ok()?;
            let (width, height) =
                image::ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Png)
                    .into_dimensions()
                    .ok()?;
            (width <= 320 && height <= 180)
                .then(|| Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)))
        })
    }
}

pub(super) fn thumbnail(
    input: &Value,
    fit: gpui::ObjectFit,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Option<impl IntoElement> {
    let source = SharedString::from(input["thumbnailPng"].as_str()?.to_owned());
    let image = window.use_asset::<InputThumbnail>(&source, cx)??;
    Some(gpui::img(image).size_full().object_fit(fit))
}

fn snapshot_thumbnail(packet: Vec<u8>) -> Result<Vec<u8>, String> {
    let size = |offset| {
        packet
            .get(offset..offset + 4)
            .and_then(|bytes: &[u8]| bytes.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let frame = size(8)
        .zip(size(12))
        .and_then(|(width, height)| {
            image::RgbaImage::from_raw(width, height, packet[24..].to_vec())
        })
        .ok_or("The preview frame is invalid.")?;
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(frame)
        .thumbnail(320, 180)
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok(png.into_inner())
}

impl VideoInputs {
    /// `known`: an id that was already sent to save, or that the workspace has.
    fn known(&self, id: &str, cx: &gpui::App) -> bool {
        self.inputs(cx).iter().any(|input| input["id"] == id)
    }

    /// `change`: saves the draft when it is valid, creating it the first time; an invalid draft only shows why.
    pub(super) fn autosave(&mut self, cx: &mut Context<Self>) {
        self.autosave_with_audio(None, cx);
    }

    pub(super) fn autosave_with_audio(&mut self, audio: Option<AudioEdit>, cx: &mut Context<Self>) {
        let Some(mut input) = self.draft.clone() else {
            return;
        };
        if let Some(title) = input["title"].as_str() {
            input["title"] = json!(title.trim());
        }
        if let Err(error) = validate_video_input(&input) {
            self.error = error;
            cx.notify();
            return;
        }
        self.error.clear();
        let id = input["id"].as_str().unwrap_or("").to_string();
        let create = !self.known(&id, cx);
        if let Some(draft) = input.as_object_mut() {
            draft.remove("mediaItems");
        }
        if audio.is_none()
            && self.inputs(cx).iter().any(|current| {
                let mut configured = current.clone();
                if let Some(configured) = configured.as_object_mut() {
                    configured.remove("mediaItems");
                }
                configured == input
            })
        {
            cx.notify();
            return;
        }
        self.mutate_with_audio(
            move |current| {
                if let Some(entries) = current
                    .iter()
                    .find(|current| current["id"] == id)
                    .and_then(|current| current.get("mediaItems"))
                {
                    input["mediaItems"] = entries.clone();
                }
                saved_inputs(current, &input, create)
            },
            audio,
            cx,
        );
    }

    fn change_draft(&mut self, change: impl FnOnce(&mut Value), cx: &mut Context<Self>) {
        self.edit_draft(change, cx);
        self.autosave(cx);
    }

    fn select_input(&mut self, id: &str, cx: &mut Context<Self>) {
        self.error.clear();
        self.begin_edit(id, cx);
    }

    fn remove_input(&mut self, id: String, cx: &mut Context<Self>) {
        if self
            .draft
            .as_ref()
            .is_some_and(|draft| draft["id"] == id.as_str())
        {
            self.cancel(cx);
        }
        if self.known(&id, cx) {
            self.mutate(move |current| deleted_inputs(current, &id), cx);
        }
    }

    pub(super) fn source_picker(&self, draft: &Value, cx: &mut Context<Self>) -> ActionButton {
        let t = cx.global::<Translator>();
        let label = camera_source(&draft["cameraSource"])
            .map(|source| format!("{} - {}", source.device_name, source.mode().label()))
            .or_else(|| draft["ndiSource"]["name"].as_str().map(str::to_string))
            .unwrap_or_else(|| t.t("inputs.video.noSource"));
        ActionButton::new("video-input-source", label)
            .variant(ButtonVariant::Secondary)
            .menu_trigger()
            .on_click(cx.listener(|view, event: &gpui::ClickEvent, _, cx| {
                view.source_menu = Some((event.position(), false));
                cx.notify();
            }))
    }

    pub(super) fn source_menu(&self, cx: &mut Context<Self>) -> Option<ContextMenu> {
        let (position, create) = self.source_menu?;
        let t = cx.global::<Translator>();
        let weak = cx.weak_entity();
        let draft = self.draft.as_ref().filter(|_| !create);
        let selected_camera = draft.and_then(|draft| camera_source(&draft["cameraSource"]));
        let selected_ndi = draft.and_then(|draft| draft.get("ndiSource"));
        let source_item = |label: String, source: Option<(&'static str, Value)>, checked: bool| {
            let weak = weak.clone();
            MenuItem::new(label)
                .checked(checked)
                .on_click(move |_, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.choose_source(create, source.clone(), cx)
                    })
                    .ok();
                })
        };
        let mut entries = vec![source_item(
            t.t("inputs.video.noSource"),
            None,
            !create && selected_camera.is_none() && selected_ndi.is_none(),
        )
        .into()];
        for device in &self.cameras {
            let saved = selected_camera
                .as_ref()
                .filter(|source| source.device_name == device.name);
            let formats = match &device.formats {
                CameraFormats::Available(modes) if !modes.is_empty() => modes
                    .chunk_by(|a, b| a.width == b.width && a.height == b.height)
                    .filter_map(|modes| modes.last().copied())
                    .map(|mode| {
                        source_item(
                            mode.label(),
                            Some(("cameraSource", json!(mode.source(device.name.clone())))),
                            saved.is_some_and(|source| source.mode() == mode),
                        )
                        .into()
                    })
                    .collect(),
                formats => {
                    let key = match formats {
                        CameraFormats::Loading => "inputs.video.formatsLoading",
                        CameraFormats::Available(_) => "inputs.video.noFormats",
                        CameraFormats::Failed => "inputs.video.formatsUnavailable",
                    };
                    vec![MenuItem::new(t.t(key)).disabled(true).into()]
                }
            };
            entries.push(MenuEntry::SelectableSubmenu {
                item: MenuItem::new(device.name.clone()).checked(saved.is_some()),
                entries: formats,
            });
        }
        if self.loading && self.cameras.is_empty() {
            entries.push(
                MenuItem::new(t.t("inputs.video.formatsLoading"))
                    .disabled(true)
                    .into(),
            );
        }
        for source in ndi_source_options(selected_ndi, &self.sources) {
            if let Some(name) = source["name"].as_str() {
                let reference = json!({"name": name, "urlAddress": source["urlAddress"]});
                let selected = selected_ndi == Some(&reference);
                entries.push(
                    source_item(name.to_string(), Some(("ndiSource", reference)), selected).into(),
                );
            }
        }
        let close = cx.weak_entity();
        Some(ContextMenu::new(
            "video-input-source-menu",
            position,
            entries,
            move |_, _, cx| {
                close
                    .update(cx, |view, cx| {
                        view.source_menu = None;
                        cx.notify();
                    })
                    .ok();
            },
        ))
    }

    fn set_thumbnail(
        &mut self,
        load: impl FnOnce() -> Result<Option<Vec<u8>>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.thumbnail_request += 1;
        let request = self.thumbnail_request;
        let workspace = self.runtime.content.read(cx).workspace_path.clone();
        let task = cx
            .background_spawn(async move { load().map(|png| png.map(|png| STANDARD.encode(png))) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            view.update(cx, |view, cx| {
                if view.thumbnail_request != request
                    || view.runtime.content.read(cx).workspace_path != workspace
                {
                    return;
                }
                match result {
                    Ok(Some(png)) => {
                        view.change_draft(|draft| draft["thumbnailPng"] = json!(png), cx)
                    }
                    Ok(None) => {}
                    Err(error) => {
                        view.error = error;
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn settings_preview(
        &self,
        draft: &Value,
        has_audio: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let has_frame = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.packet.is_some());
        let saved = (!self.preview_updates || !has_frame)
            .then(|| thumbnail(draft, gpui::ObjectFit::Contain, window, cx))
            .flatten();
        let preview = if saved.is_none() {
            self.preview_box(t, cx)
        } else {
            None
        };
        let has_thumbnail = draft.get("thumbnailPng").is_some();
        let resolution = camera_source(&draft["cameraSource"]).map(|source| source.mode().label());
        div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(400.))
            .child(
                div()
                    .relative()
                    .w_full()
                    .aspect_ratio(16. / 9.)
                    .bg(theme.colors.preview_matte_bg)
                    .children(saved)
                    .children(preview.map(|preview| div().absolute().inset_0().child(preview))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.metrics.space_xs)
                    .w_full()
                    .child(
                        IconButton::new(
                            "video-input-preview-updates",
                            if self.preview_updates {
                                "eye"
                            } else {
                                "eye-off"
                            },
                            t.t("inputs.video.previewUpdates"),
                        )
                        .foreground_hover(false)
                        .selected(self.preview_updates)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.preview_updates = !view.preview_updates;
                            view.sync_preview(cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .w(theme.metrics.space_2xs / 2.)
                            .h(theme.metrics.control_height_compact)
                            .bg(theme.colors.border),
                    )
                    .children(has_audio.then(|| self.preview_monitor_button(cx)))
                    .child(
                        IconButton::new(
                            "video-input-thumbnail-capture",
                            "camera",
                            t.t("inputs.video.captureThumbnail"),
                        )
                        .disabled(!has_frame)
                        .on_click(cx.listener(|view, _, _, cx| {
                            if let Some(packet) = view
                                .preview
                                .as_ref()
                                .and_then(|preview| preview.packet.clone())
                            {
                                view.set_thumbnail(
                                    move || snapshot_thumbnail(packet).map(Some),
                                    cx,
                                );
                            }
                        })),
                    )
                    .child(
                        IconButton::new(
                            "video-input-thumbnail-file",
                            "folder",
                            t.t("inputs.video.chooseThumbnail"),
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            let host = view.runtime.host.clone();
                            view.set_thumbnail(move || host.select_video_input_thumbnail(), cx);
                        })),
                    )
                    .children(has_thumbnail.then(|| {
                        IconButton::new(
                            "video-input-thumbnail-clear",
                            "x",
                            t.t("inputs.video.clearThumbnail"),
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.thumbnail_request += 1;
                            view.change_draft(
                                |draft| {
                                    draft
                                        .as_object_mut()
                                        .map(|input| input.remove("thumbnailPng"));
                                },
                                cx,
                            );
                        }))
                    }))
                    .child(div().flex_1())
                    .children(
                        resolution
                            .map(|label| div().text_color(theme.colors.text_muted).child(label)),
                    ),
            )
    }

    fn name_row(
        &mut self,
        draft: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let id = draft["id"].as_str().unwrap_or("").to_string();
        let state = match &self.name {
            Some((owner, state)) if *owner == id => state.clone(),
            _ => {
                let state = input_state(
                    draft["title"].as_str().unwrap_or("").to_string(),
                    window,
                    cx,
                );
                let subscription =
                    cx.subscribe(&state, |view, state, event: &InputEvent, cx| match event {
                        InputEvent::Change => {
                            let title = state.read(cx).value().to_string();
                            view.edit_draft(|draft| draft["title"] = json!(title), cx);
                        }
                        InputEvent::Blur | InputEvent::PressEnter { .. } => view.autosave(cx),
                        _ => {}
                    });
                self.name = Some((id.clone(), state.clone()));
                self.name_subscription = Some(subscription);
                state
            }
        };
        setting_field_row(
            "video-input-name-row",
            t.t("videoInputs.name"),
            crate::settings::rows::blur_on_outside(div().id("video-input-name-field"), &state)
                .debug_selector(|| "video-input-name-field".into())
                .child(TextInput::new("video-input-name", &state).label(t.t("videoInputs.name"))),
            cx,
        )
    }

    fn source_rows(&mut self, draft: &Value, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.global::<Translator>();
        let mut rows = vec![setting_field_row(
            "video-input-source-row",
            t.t("inputs.video.source"),
            self.source_picker(draft, cx),
            cx,
        )];
        if validate_source(draft) {
            rows.push(setting_row(t.t("inputs.video.format"), None, "SDR", cx));
        }
        rows
    }

    pub(crate) fn settings_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let available = !self.runtime.content.read(cx).workspace_path.is_empty();
        let inputs = self.inputs(cx);
        let draft = self.draft.clone();
        let mut items: Vec<(String, String)> = inputs
            .iter()
            .map(|input| {
                let id = input["id"].as_str().unwrap_or("").to_string();
                let title = match &draft {
                    Some(draft) if draft["id"] == id.as_str() => draft["title"].clone(),
                    _ => input["title"].clone(),
                };
                (id, title.as_str().unwrap_or("").to_string())
            })
            .collect();
        if let Some(draft) = &draft {
            if !inputs.iter().any(|input| input["id"] == draft["id"]) {
                items.push((
                    draft["id"].as_str().unwrap_or("").to_string(),
                    draft["title"].as_str().unwrap_or("").to_string(),
                ));
            }
        }
        let (select_weak, remove_weak, move_weak) =
            (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let list = InputList {
            id: "video-inputs-list",
            items,
            selected: draft
                .as_ref()
                .and_then(|draft| draft["id"].as_str())
                .unwrap_or("")
                .to_string(),
            empty: t.t("videoInputs.empty").into(),
            glyph: "video",
            disabled: !available,
            allow_empty_name: true,
        }
        .render(
            &self.settings_list,
            move |id, action, _, cx| {
                select_weak
                    .update(cx, |view, cx| match action {
                        InputListAction::Select => {
                            if !view.draft.as_ref().is_some_and(|draft| draft["id"] == id) {
                                view.select_input(&id, cx);
                            }
                        }
                        InputListAction::Rename(title) => {
                            if view.draft.as_ref().is_some_and(|draft| draft["id"] == id) {
                                view.name = None;
                                view.name_subscription = None;
                                view.change_draft(|draft| draft["title"] = json!(title), cx);
                            }
                        }
                    })
                    .ok();
            },
            IconButton::new("video-inputs-list-add", "plus", t.t("inputs.add"))
                .disabled(!available)
                .on_click(cx.listener(|view, event: &gpui::ClickEvent, _, cx| {
                    view.source_menu = Some((event.position(), true));
                    cx.notify();
                })),
            move |id, _, cx| {
                remove_weak
                    .update(cx, |view, cx| view.remove_input(id, cx))
                    .ok();
            },
            move |id, target, cx| {
                move_weak
                    .update(cx, |view, cx| {
                        view.mutate(
                            move |current| {
                                Ok(crate::settings::rows::move_input(current, &id, &target))
                            },
                            cx,
                        )
                    })
                    .ok();
            },
            cx,
        );
        let mut body = div()
            .flex()
            .flex_col()
            .gap(theme.metrics.control_gap)
            .child(list)
            .children(self.source_menu(cx));
        if let Some(draft) = draft {
            let mut rows = vec![self.name_row(&draft, window, cx)];
            rows.extend(self.source_rows(&draft, cx));
            let inputs = self.linked_audio_inputs(cx);
            let linked = draft["audioInputId"].as_str().and_then(|id| {
                inputs
                    .iter()
                    .find(|input| input["id"] == id && input["capture"].is_object())
            });
            let mut audio_rows = vec![self.audio_source_row(linked, cx)];
            audio_rows.extend(self.audio_controls_rows(&draft, linked, window, cx));
            body = body
                .child(self.settings_preview(&draft, linked.is_some(), window, cx))
                .child(crate::settings::rows::group(rows, cx))
                .child(crate::settings::rows::group(audio_rows, cx));
        }
        body.children((!self.error.is_empty()).then(|| {
            let message = if self.error.starts_with("videoInputs.") {
                t.t(&self.error)
            } else {
                self.error.clone()
            };
            div()
                .id(SharedString::from("video-input-error"))
                .text_color(theme.colors.warning)
                .child(message)
        }))
        .into_any_element()
    }
}
