//! The preview loop and the rendering of the video input panel.

use gpui::{div, prelude::*, AnyElement, Context, MouseButton, SharedString, Window};
use orbit_ui::controls::{list_row, ContextMenu, MenuEntry, MenuItem, Scrollbar};
use orbit_ui::frame::FrameView;
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::video_inputs::*;
use crate::inline_name::InlineName;

fn rename_slot(view: &mut VideoInputs) -> &mut Option<InlineName> {
    &mut view.media_rename
}

impl VideoInputs {
    /// Polls frames of the draft's source every 33 ms on a worker, as `startInputPreview` does. A missing frame
    /// is "waiting", not an error.
    pub(super) fn start_preview(&mut self, draft: Value, cx: &mut Context<Self>) {
        let id = draft["id"].as_str().unwrap_or("").to_string();
        let source = source_of(&draft);
        let camera_source = camera_source(&draft["cameraSource"]);
        let camera = camera_source
            .as_ref()
            .map(|_| orbit_host::CameraPreview::default());
        let camera_reader = camera
            .as_ref()
            .zip(camera_source)
            .map(|(camera, source)| camera.reader(source));
        let frames = cx.new(|cx| FrameView::new(|_, _| {}, cx));
        let (host, target) = (self.runtime.host.clone(), frames.clone());
        let keep_packet = self.settings_mode;
        let task = cx.spawn(async move |view, cx| loop {
            let (host, source) = (host.clone(), source.clone());
            let camera = camera_reader.clone();
            let packet = cx
                .background_spawn(async move {
                    let packet = if let Some(camera) = camera {
                        camera.frame_packet()?
                    } else {
                        let source = serde_json::from_value(source).map_err(|e| e.to_string())?;
                        host.render_ndi_input_frame(source)?
                    };
                    frame_from_packet(&packet)
                        .map(|(_, image)| (image, keep_packet.then_some(packet)))
                })
                .await;
            let alive = view.update(cx, |view, cx| {
                let Some(preview) = view.preview.as_mut() else {
                    return false;
                };
                if preview.frames != target {
                    return false;
                }
                match packet {
                    Ok((image, packet)) => {
                        preview.waiting = false;
                        preview.error = None;
                        preview.packet = packet;
                        target.update(cx, |frames, cx| frames.set_image(image, cx));
                    }
                    Err(error) if error.contains("NDI_WAITING_FOR_VIDEO") => {
                        preview.waiting = true;
                        preview.error = None;
                    }
                    Err(error) => preview.error = Some(error),
                }
                cx.notify();
                true
            });
            if !matches!(alive, Ok(true)) {
                break;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(33))
                .await;
        });
        self.preview_source = Some(source_of(&draft));
        self.preview = Some(Preview::new(id, frames, task, camera));
    }

    pub(super) fn preview_box(&self, t: Translator, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = *cx.theme();
        let preview = self.preview.as_ref()?;
        let status = if let Some(error) = &preview.error {
            Some(error.clone())
        } else if preview.waiting {
            Some(t.t("ndi.waiting"))
        } else {
            None
        };
        Some(
            div()
                .id("video-input-preview")
                .relative()
                .size_full()
                .bg(theme.colors.preview_matte_bg)
                .child(preview.frames.clone())
                .children(status.map(|status| {
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(theme.metrics.panel_padding)
                        .text_center()
                        .text_color(theme.colors.text_muted)
                        .child(status)
                }))
                .into_any_element(),
        )
    }
}

#[derive(Clone)]
struct VideoTileDrag {
    id: String,
    index: usize,
    title: String,
    thumbnail: Value,
}

impl Render for VideoTileDrag {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let thumbnail = super::video_inputs_settings::thumbnail(
            &self.thumbnail,
            tile_thumbnail_fit(&self.thumbnail["scale"]),
            window,
            cx,
        );
        div()
            .id("video-input-drag-preview")
            .debug_selector(|| "video-input-drag-preview".into())
            .w(theme.metrics.control_height * 4.)
            .bg(theme.colors.surface_raised_bg)
            .border_1()
            .border_color(theme.colors.border)
            .child(
                div()
                    .relative()
                    .aspect_ratio(16. / 9.)
                    .overflow_hidden()
                    .bg(theme.colors.preview_matte_bg)
                    .children(thumbnail.map(|image| {
                        div()
                            .absolute()
                            .inset_0()
                            .debug_selector(|| "video-input-drag-thumbnail".into())
                            .child(image)
                    }))
                    .when(self.thumbnail["thumbnailPng"].is_null(), |preview| {
                        preview
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(orbit_ui::icon("video"))
                    }),
            )
            .child(
                div()
                    .px(theme.metrics.space_xs)
                    .truncate()
                    .child(self.title.clone()),
            )
    }
}

const VIDEO_BEHAVIORS: [(&str, &str); 3] = [
    ("background", "media.behavior.background"),
    ("foreground", "media.behavior.foreground"),
    ("video-input", "inputs.video.behavior"),
];

impl VideoInputs {
    fn media_menu(&self, inputs: &[Value], cx: &Context<Self>) -> Option<ContextMenu> {
        let t = cx.global::<Translator>();
        let weak = cx.weak_entity();
        let menu = self.media_menu.as_ref()?;
        let (position, entries) = match menu {
            VideoMediaMenu::Add(position) => {
                let entries: Vec<MenuEntry> = inputs
                    .iter()
                    .enumerate()
                    .filter_map(|(index, input)| {
                        let id = input["id"].as_str()?.to_string();
                        let title = video_input_label(input, index, t);
                        let target = weak.clone();
                        Some(
                            MenuItem::new(title)
                                .on_click(move |_, _, cx| {
                                    target
                                        .update(cx, |view, cx| view.add_media_item(&id, cx))
                                        .ok();
                                })
                                .into(),
                        )
                    })
                    .collect();
                let mut entries = entries;
                if !entries.is_empty() {
                    entries.push(MenuEntry::Separator);
                }
                if self.media_clipboard.is_some() {
                    entries.push(self.paste_menu_item(cx).into());
                }
                entries.push(self.configure_menu_item(t));
                (*position, entries)
            }
            VideoMediaMenu::Item(position, id) => {
                let (_, item) = media_item(inputs, id)?;
                let choices =
                    |key: &'static str,
                     label: &str,
                     selected: &str,
                     values: &[(&'static str, &'static str)]| {
                        super::view::choice_submenu(
                            t.t(label).into(),
                            values.iter().copied(),
                            selected,
                            false,
                            |value, label| {
                                self.media_item_action(id, label, cx, move |view, id, _, cx| {
                                    view.patch_media_item(id, key, json!(value), cx);
                                })
                            },
                        )
                    };
                let behavior = item["behavior"].as_str().unwrap_or("video-input");
                let scale = item["scale"].as_str().unwrap_or("fit");
                let action =
                    |label, handler: fn(&mut Self, String, &mut Window, &mut Context<Self>)| {
                        self.media_item_action(id, label, cx, handler).into()
                    };
                (
                    *position,
                    vec![
                        action("media.action.inspector", |_, id, _, cx| {
                            cx.emit(InspectVideoTile(id, false));
                        }),
                        choices("behavior", "media.behavior", behavior, &VIDEO_BEHAVIORS),
                        choices("scale", "media.scaling", scale, &super::model::MEDIA_SCALES),
                        MenuEntry::Separator,
                        action("common.cut", |view, id, _, cx| {
                            view.copy_media_item(id, true, cx)
                        }),
                        action("common.copy", |view, id, _, cx| {
                            view.copy_media_item(id, false, cx)
                        }),
                        self.paste_menu_item(cx).into(),
                        action("common.duplicate", |view, id, _, cx| {
                            view.duplicate_media_item(&id, cx)
                        }),
                        action("common.rename", |_, id, _, cx| {
                            cx.emit(InspectVideoTile(id, true));
                        }),
                        action("inputs.delete", |view, id, _, cx| {
                            view.remove_media_item(id, cx)
                        }),
                        MenuEntry::Separator,
                        self.configure_menu_item(t),
                    ],
                )
            }
        };
        Some(ContextMenu::new(
            "video-input-media-menu",
            position,
            entries,
            move |_, _, cx| {
                weak.update(cx, |view, cx| {
                    view.media_menu = None;
                    cx.notify();
                })
                .ok();
            },
        ))
    }

    pub(super) fn media_item_action(
        &self,
        id: &str,
        label: &str,
        cx: &Context<Self>,
        handler: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) -> MenuItem {
        let target = cx.weak_entity();
        let id = id.to_owned();
        MenuItem::new(cx.global::<Translator>().t(label)).on_click(move |_, window, cx| {
            target
                .update(cx, |view, cx| handler(view, id.clone(), window, cx))
                .ok();
        })
    }

    fn paste_menu_item(&self, cx: &Context<Self>) -> MenuItem {
        self.media_item_action("", "common.paste", cx, |view, _, _, cx| {
            view.paste_media_item(cx)
        })
        .disabled(self.media_clipboard.is_none())
    }

    fn configure_menu_item(&self, t: &Translator) -> MenuEntry {
        let host = self.runtime.host.clone();
        MenuItem::new(t.t("inputs.video.configure"))
            .on_click(move |_, _, _| {
                open_video_input_settings(&host);
            })
            .into()
    }

    fn media_tile(
        &self,
        input: &Value,
        item: &Value,
        title: &str,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let title = title.to_owned();
        let input_id = input["id"].as_str().unwrap_or("").to_string();
        let item_id = item["id"].as_str().unwrap_or("").to_string();
        let configured = validate_source(input);
        let live = &self.runtime.output.read(cx).live;
        let on_air = live["liveVideoInputId"] == input_id.as_str()
            && live["liveVideoInputMediaId"] == item_id.as_str();
        let key = SharedString::from(format!("video-input-media-{item_id}"));
        let position = index;
        let index = div()
            .text_color(theme.colors.text_muted)
            .child(index.to_string());
        let name = div().flex_1().min_w_0().child(
            match self
                .media_rename
                .as_ref()
                .filter(|rename| rename.id == item_id)
            {
                Some(rename) => rename.field(rename_slot, cx),
                None => div()
                    .id(SharedString::from(format!(
                        "video-input-media-name-{item_id}"
                    )))
                    .truncate()
                    .child(title.clone())
                    .on_click(cx.listener({
                        let (id, title) = (item_id.clone(), title.clone());
                        move |view, event: &gpui::ClickEvent, window, cx| {
                            if event.click_count() != 2 || event.modifiers().modified() {
                                return;
                            }
                            // The first click took the input live; the second must not take it again.
                            cx.stop_propagation();
                            InlineName::start(
                                view,
                                rename_slot,
                                (&id, &title),
                                false,
                                |view, id, title, cx| {
                                    view.patch_media_item(id.to_owned(), "title", json!(title), cx);
                                },
                                window,
                                cx,
                            );
                        }
                    }))
                    .into_any_element(),
            },
        );
        let tile = if self.media_columns.is_some() {
            let thumbnail = super::video_inputs_settings::thumbnail(
                input,
                tile_thumbnail_fit(&item["scale"]),
                window,
                cx,
            );
            let no_source = cx.global::<Translator>().t("inputs.video.noSource");
            let placeholder = format!("video-input-placeholder-{item_id}");
            div()
                .id(key.clone())
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(theme.metrics.space_2xs)
                .child(
                    div()
                        .relative()
                        .flex()
                        .justify_center()
                        .items_center()
                        .w_full()
                        .aspect_ratio(16. / 9.)
                        .overflow_hidden()
                        .border_1()
                        .border_color(if on_air {
                            theme.colors.live
                        } else {
                            theme.colors.border
                        })
                        .bg(theme.colors.border_strong)
                        .when(thumbnail.is_none(), |frame| {
                            frame.child(
                                div()
                                    .debug_selector(move || placeholder.clone())
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap(theme.metrics.space_xs)
                                    .text_size(theme.metrics.font_sm)
                                    .text_color(theme.colors.text_muted)
                                    .child(orbit_ui::icon("video"))
                                    .children((!configured).then_some(no_source)),
                            )
                        })
                        .children(thumbnail),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme.metrics.space_xs)
                        .child(index)
                        .child(name),
                )
        } else {
            list_row(key.clone(), false, cx)
                .child(index)
                .child(orbit_ui::icon("video").text_color(if on_air {
                    theme.colors.live
                } else {
                    theme.colors.text_muted
                }))
                .child(name)
        };
        let menu_id = item_id.clone();
        let drag = VideoTileDrag {
            id: item_id.clone(),
            index: position,
            title: title.clone(),
            thumbnail: json!({"thumbnailPng":input["thumbnailPng"],"scale":item["scale"]}),
        };
        let marker = self
            .media_drop
            .filter(|(target, _)| *target == position && cx.has_active_drag());
        let grid = self.media_columns.is_some();
        tile.relative()
            .when(grid, |tile| tile.px(theme.metrics.space_md / 2.))
            .debug_selector(move || key.to_string())
            .aria_label(title)
            .when(configured && !self.busy, |tile| {
                tile.cursor_pointer().on_click(cx.listener({
                    let item_id = item_id.clone();
                    move |view, _, _, cx| view.trigger(&input_id, &item_id, cx)
                }))
            })
            .on_drag(drag, {
                let view = cx.weak_entity();
                move |item, _, _, cx| {
                    view.update(cx, |view, cx| {
                        view.media_drop = None;
                        cx.notify();
                    })
                    .ok();
                    cx.new(|_| item.clone())
                }
            })
            .on_drag_move::<VideoTileDrag>(cx.listener(
                move |view, event: &gpui::DragMoveEvent<VideoTileDrag>, _, cx| {
                    let source = event.drag(cx).index;
                    let target = event.bounds.contains(&event.event.position) && source != position;
                    if target && view.media_drop != Some((position, source > position)) {
                        view.media_drop = Some((position, source > position));
                        cx.notify();
                    } else if !target
                        && view
                            .media_drop
                            .is_some_and(|(target, _)| target == position)
                    {
                        view.media_drop = None;
                        cx.notify();
                    }
                },
            ))
            .on_drop::<VideoTileDrag>(cx.listener(move |view, drag: &VideoTileDrag, _, cx| {
                view.media_drop = None;
                view.move_media_item(drag.id.clone(), menu_id.clone(), cx);
                cx.notify();
            }))
            .children(marker.map(|(_, before)| {
                div()
                    .absolute()
                    .debug_selector(|| "video-input-drop-line".into())
                    .bg(theme.colors.accent)
                    .when(grid, |line| {
                        let offset = -theme.metrics.space_2xs / 2.;
                        line.top_0()
                            .bottom_0()
                            .w(theme.metrics.space_2xs)
                            .when(before, |line| line.left(offset))
                            .when(!before, |line| line.right(offset))
                    })
                    .when(!grid, |line| {
                        line.left_0()
                            .right_0()
                            .h(theme.metrics.space_2xs)
                            .when(before, |line| line.top_0())
                            .when(!before, |line| line.bottom_0())
                    })
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                    view.media_menu = Some(VideoMediaMenu::Item(event.position, item_id.clone()));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .into_any_element()
    }
}

impl Render for VideoInputs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.settings_mode {
            return self.settings_view(window, cx);
        }
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let inputs = self.inputs(cx);
        let mut items: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(index, input)| (input, video_input_label(input, index, &t)))
            .flat_map(|(input, title)| {
                input["mediaItems"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(move |item| (input, item, media_title(item, &title)))
            })
            .filter(|(_, _, title)| title.to_lowercase().contains(&self.media_filter))
            .collect();
        items.sort_by_key(|(_, item, _)| item["order"].as_u64());
        let columns = self.media_columns.unwrap_or(1).max(1);
        let scroll = window
            .use_keyed_state("video-input-media-scroll", cx, |_, _| {
                gpui::ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let mut list = div()
            .id("video-input-media-list")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll);
        if self.media_columns.is_some() {
            list = list.gap(theme.metrics.space_sm).p(theme.metrics.space_sm);
        }
        for (row, entries) in items.chunks(columns).enumerate() {
            let mut line = div().flex().flex_none().w_full();
            for (column, (input, item, title)) in entries.iter().enumerate() {
                line = line.child(self.media_tile(
                    input,
                    item,
                    title,
                    row * columns + column + 1,
                    window,
                    cx,
                ));
            }
            for _ in entries.len()..columns {
                line = line.child(div().flex_1().min_w_0());
            }
            list = list.child(line);
        }
        div()
            .id("video-inputs")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(Scrollbar::vertical("video-input-media", &scroll))
            .children(self.media_menu(&inputs, cx))
            .children((!self.error.is_empty()).then(|| {
                let text = if self.error.starts_with("videoInputs.") {
                    t.t(&self.error)
                } else {
                    self.error.clone()
                };
                div()
                    .px(theme.metrics.space_sm)
                    .text_color(theme.colors.warning)
                    .child(text)
            }))
            .into_any_element()
    }
}

fn media_title(item: &Value, fallback: &str) -> String {
    item["title"]
        .as_str()
        .filter(|title| !title.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

fn tile_thumbnail_fit(scale: &Value) -> gpui::ObjectFit {
    match scale.as_str() {
        Some("fill") => gpui::ObjectFit::Cover,
        Some("stretch") => gpui::ObjectFit::Fill,
        _ => gpui::ObjectFit::Contain,
    }
}
