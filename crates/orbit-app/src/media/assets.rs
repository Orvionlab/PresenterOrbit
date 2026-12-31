use super::*;

#[derive(Default)]
pub(super) struct AssetDetails {
    pub key: Value,
    pub pending: bool,
    pub metadata: Value,
    pub error: String,
    pub image: Option<Arc<gpui::RenderImage>>,
    /// Part of the 16:9 box stays empty, or the picture itself is transparent.
    pub transparent: bool,
    /// The picture itself is transparent.
    pub see_through: bool,
}

pub(super) fn has_transparency(bgra: &[u8]) -> bool {
    bgra.as_chunks::<4>().0.iter().any(|pixel| pixel[3] < 255)
}

pub(super) fn fills_box(size: orbit_ui::FrameSize) -> bool {
    size.width * 9 == size.height * 16
}

pub(super) fn details_key(workspace: &str, item: &Value) -> Value {
    json!([
        workspace,
        item["sourcePath"],
        item["thumbnailFile"],
        item["thumbnailTimeSeconds"],
        item["thumbnailMissing"],
        item["css"],
        matches!(item["type"].as_str(), Some("image" | "video"))
            .then(|| orbit_host::image_appearance(item))
    ])
}

impl MediaBin {
    /// Files are downloaded and freed outside the app, so the shown media is checked again every few seconds.
    pub(super) fn watch_cloud_files(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let Ok(shown) = this.update(cx, |this, _| {
                let cards = this.card_bounds.borrow();
                this.rows
                    .iter()
                    .filter(|item| cards.contains_key(text(item, "id")))
                    .filter_map(|item| {
                        let path = std::path::PathBuf::from(item["sourcePath"].as_str()?);
                        Some((text(item, "id").to_string(), path))
                    })
                    .collect::<Vec<_>>()
            }) else {
                break;
            };
            if shown.is_empty() {
                continue;
            }
            let checked = cx
                .background_spawn(async move {
                    shown
                        .into_iter()
                        .map(|(id, path)| {
                            // An unreadable file is already reported as missing media.
                            (
                                id,
                                orbit_host::is_cloud_only(&path).is_ok_and(|cloud| cloud),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let updated = this.update(cx, |this, cx| {
                let mut changed = false;
                for (id, cloud) in checked {
                    changed |= if cloud {
                        this.cloud_only.insert(id)
                    } else {
                        this.cloud_only.remove(&id)
                    };
                }
                if changed {
                    cx.notify();
                }
            });
            if updated.is_err() {
                break;
            }
        })
        .detach();
    }

    pub(super) fn cloud_badge(&self, id: &str, cx: &Context<Self>) -> Option<impl IntoElement> {
        if !self.cloud_only.contains(id) {
            return None;
        }
        let theme = *cx.theme();
        let label = cx.global::<Translator>().t("media.cloudOnly");
        Some(
            div()
                .id(SharedString::from(format!("media-cloud-{id}")))
                .absolute()
                .left(theme.metrics.space_xs)
                .top(theme.metrics.space_xs)
                .px(theme.metrics.space_xs)
                .bg(theme.colors.preview_matte_bg.opacity(0.75))
                .aria_label(label.clone())
                .tooltip(orbit_ui::controls::tooltip_text(label))
                .child(orbit_ui::icon("clear-cloud").text_color(theme.colors.text_strong)),
        )
    }

    pub(super) fn request_details(&mut self, item: &Value, cx: &mut Context<Self>) {
        self.request_details_as(text(item, "id").to_string(), item, cx);
    }

    /// A slide or action shows an asset with settings of its own, next to the same asset in the bin.
    pub(super) fn inspector_details_id(&self) -> String {
        if self.inspects_library() {
            self.selected.clone()
        } else {
            format!("{}#inspector", self.selected)
        }
    }

    pub(super) fn inspector_details(&self) -> Option<&AssetDetails> {
        self.details.get(&self.inspector_details_id())
    }

    pub(super) fn request_details_as(&mut self, id: String, item: &Value, cx: &mut Context<Self>) {
        let key = details_key(&self.workspace, item);
        if self
            .details
            .get(&id)
            .is_some_and(|details| details.pending || details.key == key)
            || (item["type"] != "background" && item["sourcePath"].as_str().is_none())
        {
            return;
        }
        let details = self.details.entry(id.clone()).or_default();
        if details.key[0] != key[0] || details.key[1] != key[1] || details.key[5] != key[5] {
            if let Some(image) = details.image.take() {
                cx.drop_image(image, None);
            }
            *details = AssetDetails::default();
        }
        details.key = key.clone();
        details.error.clear();
        details.pending = true;
        crate::startup::first_page::changed(
            crate::startup::first_page::Asset::Media(cx.entity_id(), id.clone()),
            false,
            cx,
        );
        let item = item.clone();
        let host = self.runtime.host.clone();
        let workspace = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let (metadata, image) = cx
                .background_spawn(async move {
                    let metadata = if item["type"] == "audio" || item["type"] == "video" {
                        host.invoke("probeMediaMetadata", vec![item["sourcePath"].clone()])
                    } else if item["type"] == "background" {
                        Ok(Value::Null)
                    } else if std::path::Path::new(text(&item, "sourcePath"))
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
                    {
                        host.invoke("probeMediaMetadata", vec![item["sourcePath"].clone()])
                    } else {
                        image::image_dimensions(std::path::Path::new(text(&item, "sourcePath")))
                            .map(|(width, height)| json!({"width":width,"height":height}))
                            .map_err(|error| error.to_string())
                    };
                    let image = if item["type"] == "background" {
                        host.render_background_preview(text(&item, "css"))
                            .and_then(|frame| {
                                orbit_ui::bgra_image(
                                    orbit_ui::FrameSize {
                                        width: frame.width as u32,
                                        height: frame.height as u32,
                                    },
                                    frame.pixels,
                                )
                                .map(|image| Some((image, false, false)))
                            })
                    } else if item["type"] == "image" || item["type"] == "video" {
                        host.render_media_thumbnail(&workspace, &item)
                            .and_then(|frame| {
                                let size = orbit_ui::FrameSize {
                                    width: frame.width as u32,
                                    height: frame.height as u32,
                                };
                                // A portrait or turned video is opaque but leaves part of its 16:9 box empty.
                                let clear = has_transparency(&frame.pixels);
                                let see_through = clear && item["type"] == "image";
                                let transparent = clear || !fills_box(size);
                                orbit_ui::bgra_image(size, frame.pixels)
                                    .map(|image| Some((image, transparent, see_through)))
                            })
                    } else {
                        Ok(None)
                    };
                    (metadata, image)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(details) = this
                    .details
                    .get_mut(&id)
                    .filter(|details| details.key == key)
                else {
                    return;
                };
                match metadata {
                    Ok(value) => details.metadata = value,
                    Err(error) => details.error = error,
                }
                match image {
                    Ok(Some((image, transparent, see_through))) => {
                        if let Some(old) = details.image.replace(image) {
                            cx.drop_image(old, None);
                        }
                        details.transparent = transparent;
                        details.see_through = see_through;
                    }
                    Ok(None) => {}
                    Err(error) => details.error = error,
                }
                details.pending = false;
                crate::startup::first_page::changed(
                    crate::startup::first_page::Asset::Media(cx.entity_id(), id.clone()),
                    true,
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }
}

pub(crate) fn transparency_background(id: &str, cx: &gpui::App) -> gpui::Div {
    let selector = format!("media-transparency-{id}");
    div()
        .debug_selector(move || selector.clone())
        .absolute()
        .inset_0()
        .bg(orbit_ui::theme::MEDIA_TRANSPARENCY_BG)
        .child(div().size_full().bg(gpui::checkerboard(
            orbit_ui::theme::PROGRAM_PREVIEW_BG,
            f32::from(cx.theme().metrics.space_sm),
        )))
}
