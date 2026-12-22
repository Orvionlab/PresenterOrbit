use super::*;
use orbit_ui::controls::{data_color, hsv_to_rgb, rgb_to_hue};

fn tr(cx: &gpui::App, key: &str) -> String {
    cx.global::<Translator>()
        .t(&format!("media.orbitContent.{key}"))
}
pub(super) fn duration(d: &Design) -> f32 {
    d.studio
        .timer
        .as_ref()
        .map_or_else(|| d.style().loop_seconds, |t| t.seconds as f32)
}
pub(super) fn colors(d: &Design) -> [String; 5] {
    let mut d = d.clone();
    presets::enable_color_stops(&mut d);
    let [a, b, c] = d.mid_colors.unwrap_or_default();
    [d.dark_color, a, b, c, d.light_color]
}
pub(super) fn retain_colors(editor: &MotionEditor, d: &mut Design) {
    if editor.keep_palette || editor.locks.contains(&true) {
        let old = colors(&editor.design);
        let mut next = colors(d);
        for (i, slot) in next.iter_mut().enumerate() {
            if editor.keep_palette || editor.locks[i] {
                slot.clone_from(&old[i]);
            }
        }
        presets::apply_palette(d, next.each_ref().map(String::as_str));
    }
}
pub(super) fn set_palette(editor: &mut MotionEditor, palette: [&str; 5]) {
    let old = colors(&editor.design);
    presets::apply_palette(
        &mut editor.design,
        std::array::from_fn(|i| {
            if editor.locks[i] {
                old[i].as_str()
            } else {
                palette[i]
            }
        }),
    );
}
pub(super) fn matches_saved(e: &MotionEditor, item: &Value, cx: &gpui::App) -> bool {
    let s = &item["motionBackground"]["studio"];
    (e.collection.is_empty()
        || (e.collection == "*" && s["favorite"] == true)
        || s["folder"].as_str().is_some_and(|path| {
            e.collection.strip_prefix("folder:").is_some_and(|folder| {
                path == folder
                    || path
                        .strip_prefix(folder)
                        .is_some_and(|tail| tail.starts_with('/'))
            })
        }))
        && super::super::text(item, "title")
            .to_lowercase()
            .contains(&e.search.read(cx).value().trim().to_lowercase())
}
/// The name of a preset beside others of its theme.
fn short_name(cx: &gpui::App, key: &str) -> String {
    let music = presets::theme(key)
        .and_then(|theme| theme.music)
        .is_some_and(|(music, ..)| music == key);
    tr(cx, if music { "audioGroup" } else { key })
}
/// The name of a preset on its own: a variant that is only a color or "music" needs its theme.
pub(super) fn full_name(cx: &gpui::App, key: &str) -> String {
    let name = short_name(cx, key);
    match presets::theme(key) {
        Some(theme) if key.starts_with("scene") || !theme.variants.contains(&key) => {
            format!("{} {name}", tr(cx, theme.key))
        }
        _ => name,
    }
}
enum Card {
    Theme(&'static presets::Theme),
    Preset(&'static str),
}
fn cards(e: &MotionEditor, cx: &gpui::App) -> Vec<Card> {
    if let Some(theme) = e.theme {
        return theme.keys().map(Card::Preset).collect();
    }
    let query = e.search.read(cx).value().trim().to_lowercase();
    let matches = |name: String| name.to_lowercase().contains(&query);
    let presets: Vec<&'static str> = match e.collection.as_str() {
        "recent" => e.recent.clone(),
        "*" => e.pinned.clone(),
        "audioGroup" => gallery_keys()
            .filter(|key| {
                presets::preset_design(key).is_some_and(|design| design.studio.sensitivity > 0.)
            })
            .collect(),
        group => {
            return presets::THEMES
                .iter()
                .filter(|theme| {
                    (group.is_empty() || theme.group == group)
                        && (matches(tr(cx, theme.key))
                            || matches(tr(cx, theme.group))
                            || theme.keys().any(|key| matches(full_name(cx, key))))
                })
                .map(Card::Theme)
                .collect()
        }
    };
    presets
        .into_iter()
        .filter(|key| matches(full_name(cx, key)))
        .map(Card::Preset)
        .collect()
}

impl MediaBin {
    fn studio_action(
        &self,
        key: &'static str,
        selected: bool,
        cx: &Context<Self>,
        action: impl Fn(&mut MotionEditor) + 'static,
    ) -> ActionButton {
        ActionButton::new(format!("studio-{key}"), tr(cx, key))
            .compact()
            .variant(ButtonVariant::Secondary)
            .selected(selected)
            .disabled(self.busy)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(e) = &mut this.motion_editor {
                    action(e);
                    e.record_edit(cx);
                    cx.notify();
                }
            }))
    }
    fn studio_select<T: Clone + PartialEq + 'static>(
        &self,
        key: &'static str,
        items: Vec<SelectOption<T>>,
        value: Option<T>,
        cx: &Context<Self>,
        change: impl Fn(&mut MotionEditor, T) + 'static,
    ) -> Field {
        let weak = cx.weak_entity();
        Field::new(
            tr(cx, key),
            Select::new(format!("studio-{key}"), items, value)
                .label(tr(cx, key))
                .compact()
                .disabled(self.busy)
                .on_change(move |value, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if let Some(e) = &mut this.motion_editor {
                            change(e, value);
                            e.record_edit(cx);
                            cx.notify();
                        }
                    });
                }),
        )
        .inline()
    }
    pub(super) fn gallery_cards(&self, e: &MotionEditor, cx: &Context<Self>) -> Vec<AnyElement> {
        let m = cx.theme().metrics;
        let views = gallery_keys()
            .zip(&e.thumbnails)
            .collect::<std::collections::HashMap<_, _>>();
        cards(e, cx)
            .into_iter()
            .map(|card| {
                let (id, cover, name, selected, theme) = match card {
                    Card::Theme(theme) => (
                        format!("motion-theme-{}", theme.key),
                        theme.variants[0],
                        tr(cx, theme.key),
                        e.selected_preset
                            .is_some_and(|key| theme.keys().any(|k| k == key)),
                        Some(theme),
                    ),
                    Card::Preset(key) => (
                        format!("motion-preset-{key}"),
                        key,
                        if e.theme.is_some() {
                            short_name(cx, key)
                        } else {
                            full_name(cx, key)
                        },
                        e.selected_preset == Some(key),
                        None,
                    ),
                };
                let choose = cx.processor(move |this: &mut Self, (), window, cx| match theme {
                    Some(_) => {
                        if let Some(e) = &mut this.motion_editor {
                            e.theme = theme;
                            e.gallery_scroll[1].set_offset(Default::default());
                            e.hovered = None;
                            cx.notify();
                        }
                    }
                    None => this.choose_motion_preset(cover, window, cx),
                });
                let choose = std::rc::Rc::new(choose);
                let press = choose.clone();
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .id(format!("{id}-thumb"))
                            .on_hover(cx.listener(move |this, hovered, _, _| {
                                if let Some(e) = &mut this.motion_editor {
                                    if *hovered {
                                        e.hovered = Some(cover);
                                    } else if e.hovered == Some(cover) {
                                        e.hovered = None;
                                    }
                                }
                            }))
                            .h(m.space_lg * 4.)
                            .when(!self.busy, |preview| {
                                preview
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| press((), window, cx))
                            })
                            .children(views.get(cover).map(|view| (*view).clone())),
                    )
                    .child(
                        ActionButton::new(id, name)
                            .compact()
                            .wrapped()
                            .variant(ButtonVariant::Ghost)
                            .selected(selected)
                            .disabled(self.busy)
                            .on_click(move |_, window, cx| choose((), window, cx)),
                    )
                    .into_any_element()
            })
            .collect()
    }
    /// The name of the open theme with the way back to all themes.
    fn theme_header(&self, theme: &presets::Theme, cx: &Context<Self>) -> impl IntoElement {
        let theme_colors = cx.theme().colors;
        let m = cx.theme().metrics;
        div()
            .flex()
            .items_center()
            .gap(m.space_xs)
            .child(
                IconButton::new("motion-theme-back", "arrow-left", tr(cx, "allDesigns")).on_click(
                    cx.listener(|this, _, _, cx| {
                        if let Some(e) = &mut this.motion_editor {
                            e.theme = None;
                            e.hovered = None;
                            cx.notify();
                        }
                    }),
                ),
            )
            .child(
                div()
                    .min_w_0()
                    .text_color(theme_colors.text_strong)
                    .child(tr(cx, theme.key)),
            )
    }
    pub(super) fn gallery_filters(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let m = cx.theme().metrics;
        let mut options = vec![
            SelectOption::new(String::new(), tr(cx, "allDesigns")),
            SelectOption::new("*".to_owned(), tr(cx, "favorites")),
        ];
        if e.saved_gallery {
            let folders = self
                .media
                .iter()
                .filter_map(|item| item["motionBackground"]["studio"]["folder"].as_str())
                .flat_map(|path| {
                    path.match_indices('/')
                        .map(|(i, _)| &path[..i])
                        .chain(std::iter::once(path))
                })
                .filter(|s| !s.is_empty())
                .collect::<std::collections::BTreeSet<_>>();
            options.extend(
                folders
                    .into_iter()
                    .map(|name| SelectOption::new(format!("folder:{name}"), name.to_owned())),
            );
        } else {
            options.extend(
                [
                    "recent",
                    "audioGroup",
                    "liquid",
                    "stage",
                    "worship",
                    "seasonal",
                    "party",
                    "nature",
                    "spaceGroup",
                    "abstractGroup",
                ]
                .map(|group| SelectOption::new(group.to_owned(), tr(cx, group))),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(m.space_xs)
            .p(m.space_sm)
            .map(|panel| match e.theme {
                Some(theme) => panel.child(self.theme_header(theme, cx)),
                None => panel
                    .child(
                        Field::new(
                            tr(cx, "collection"),
                            Select::new("studio-collection", options, e.collection.clone())
                                .label(tr(cx, "collection"))
                                .compact()
                                .on_change(cx.processor(|this, collection, _, cx| {
                                    if let Some(e) = &mut this.motion_editor {
                                        e.collection = collection;
                                        cx.notify();
                                    }
                                })),
                        )
                        .inline(),
                    )
                    .child(
                        Field::new(
                            tr(cx, "searchDesigns"),
                            TextInput::new("studio-search", &e.search)
                                .label(tr(cx, "searchDesigns"))
                                .compact(),
                        )
                        .inline(),
                    ),
            })
            .when_some(
                e.selected_preset.filter(|_| !e.saved_gallery),
                |panel, key| {
                    panel.child(self.studio_action(
                        "pinPreset",
                        e.pinned.contains(&key),
                        cx,
                        move |e| {
                            if e.pinned.contains(&key) {
                                e.pinned.retain(|v| *v != key);
                            } else {
                                e.pinned.push(key);
                            }
                        },
                    ))
                },
            )
    }
    fn image_palette(&self, cx: &Context<Self>) -> impl IntoElement {
        let options = self
            .media
            .iter()
            .filter(|item| {
                matches!(item["type"].as_str(), Some("image" | "video")) && item["missing"] != true
            })
            .filter_map(|item| {
                Some(SelectOption::new(
                    item["id"].as_str()?.to_owned(),
                    super::super::text(item, "title").to_owned(),
                ))
            })
            .collect::<Vec<_>>();
        let weak = cx.weak_entity();
        Field::new(
            tr(cx, "fromImage"),
            Select::new("studio-image", options, None::<String>)
                .compact()
                .label(tr(cx, "fromImage"))
                .disabled(self.busy)
                .on_change(move |id, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        let Some(item) = this.media.iter().find(|item| item["id"] == id).cloned()
                        else {
                            return;
                        };
                        let Some(e) = &mut this.motion_editor else {
                            return;
                        };
                        e.error.clear();
                        e.palette_request += 1;
                        let token = e.palette_request;
                        let view = e.preview.clone();
                        let workspace = this.workspace.clone();
                        let host = this.runtime.host.clone();
                        cx.spawn(async move |this, cx| {
                            let result = cx
                                .background_spawn(async move {
                                    host.render_media_thumbnail(&workspace, &item).map(|frame| {
                                        let mut pixels = frame
                                            .pixels
                                            .as_chunks::<4>()
                                            .0
                                            .iter()
                                            .filter(|pixel| pixel[3] > 0)
                                            .map(|p| [p[2], p[1], p[0]])
                                            .collect::<Vec<_>>();
                                        pixels.sort_unstable_by_key(|[r, g, b]| {
                                            u32::from(*r) * 2126
                                                + u32::from(*g) * 7152
                                                + u32::from(*b) * 722
                                        });
                                        if pixels.is_empty() {
                                            return None;
                                        }
                                        Some([3, 24, 50, 76, 97].map(|percent| {
                                            let [red, green, blue] =
                                                pixels[(pixels.len() - 1) * percent / 100];
                                            rgb_to_hex(
                                                orbit_ui::controls::Rgb { red, green, blue },
                                                255,
                                            )
                                        }))
                                    })
                                })
                                .await;
                            let _ = this.update(cx, |this, cx| {
                                if let Some(e) = this
                                    .motion_editor
                                    .as_mut()
                                    .filter(|e| e.preview == view && e.palette_request == token)
                                {
                                    match result {
                                        Ok(Some(c)) => {
                                            set_palette(e, c.each_ref().map(String::as_str));
                                            e.record_edit(cx);
                                        }
                                        Ok(None) => e.error = tr(cx, "emptyImage"),
                                        Err(error) => e.error = error,
                                    }
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                    });
                }),
        )
        .inline()
    }

    pub(super) fn palette_tools(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let m = cx.theme().metrics;
        let row = || div().flex().gap(m.space_xs).flex_wrap();
        let strip = |key: String, swatches: [String; 5]| {
            let name = key.clone();
            div()
                .id(format!("palette-{key}"))
                .h(m.row_height)
                .flex()
                .cursor_pointer()
                .tooltip(orbit_ui::controls::tooltip_text(name))
                .children(swatches.clone().map(|s| div().flex_1().bg(data_color(&s))))
                .when(!self.busy, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(e) = &mut this.motion_editor {
                            set_palette(e, swatches.each_ref().map(String::as_str));
                            e.record_edit(cx);
                            cx.notify();
                        }
                    }))
                })
        };
        let saved = self
            .media
            .iter()
            .filter(|item| MediaBin::can_edit_background(item))
            .filter_map(|item| {
                let d = serde_json::from_value::<Design>(item["motionBackground"].clone()).ok()?;
                Some(strip(
                    format!(
                        "{} · {}",
                        super::super::text(item, "title"),
                        super::super::text(item, "id")
                    ),
                    colors(&d),
                ))
            });
        div()
            .flex()
            .flex_col()
            .gap(m.space_xs)
            .child(self.image_palette(cx))
            .child(
                div()
                    .grid()
                    .grid_cols(4)
                    .gap(m.space_xs)
                    .children(PALETTES.map(|(key, c)| strip(tr(cx, key), c.map(str::to_owned)))),
            )
            .child(
                row()
                    .child(self.studio_action("keepPalette", e.keep_palette, cx, |e| {
                        e.keep_palette = !e.keep_palette
                    }))
                    .child(self.studio_action("invertColors", false, cx, |e| {
                        let mut c = colors(&e.design);
                        c.reverse();
                        set_palette(e, c.each_ref().map(String::as_str));
                    }))
                    .child(self.studio_action("harmonize", false, cx, |e| {
                        let hue = f64::from(rgb_to_hue(hex_to_rgb(&e.design.light_color)));
                        let c = [
                            (0., 80., 7.),
                            (12., 85., 26.),
                            (22., 70., 54.),
                            (5., 55., 84.),
                            (0., 14., 100.),
                        ]
                        .map(|(h, s, v)| rgb_to_hex(hsv_to_rgb((hue + h) % 360., s, v), 255));
                        set_palette(e, c.each_ref().map(String::as_str));
                    })),
            )
            .child(row().children((0..5).map(|i| {
                IconButton::new(
                    format!("lock-color-{i}"),
                    if e.locks[i] { "lock" } else { "lock-open" },
                    format!("{} {}", tr(cx, "lockColor"), i + 1),
                )
                .selected(e.locks[i])
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(e) = &mut this.motion_editor {
                        e.locks[i] = !e.locks[i];
                        cx.notify();
                    }
                }))
            })))
            .child(
                self.studio_section(e, 7, "savedColors", cx)
                    .child(div().grid().grid_cols(3).gap(m.space_xs).children(saved)),
            )
    }

    fn studio_section(
        &self,
        e: &MotionEditor,
        index: usize,
        key: &'static str,
        cx: &Context<Self>,
    ) -> Disclosure {
        Disclosure::new(format!("studio-{key}"), tr(cx, key), e.sections[index]).on_toggle(
            cx.processor(move |this, open, _, cx| {
                if let Some(e) = &mut this.motion_editor {
                    e.sections[index] = open;
                    cx.notify();
                }
            }),
        )
    }

    fn fraction(
        &self,
        key: &'static str,
        value: f32,
        cx: &Context<Self>,
        change: impl Fn(&mut MotionEditor, f32) + 'static,
    ) -> Field {
        self.studio_select(
            key,
            (0..=20)
                .map(|i| SelectOption::new(i, format!("{}%", i * 5)))
                .collect(),
            Some((value * 20.).round() as i32),
            cx,
            move |e, i| change(e, i as f32 / 20.),
        )
    }

    pub(super) fn studio_tools(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let m = cx.theme().metrics;
        let s = &e.design.studio;
        let row = || div().flex().flex_wrap().gap(m.space_xs);
        let profile = ["quiet", "gentle", "regular", "dynamic", "energetic"]
            .into_iter()
            .enumerate()
            .map(|(i, key)| {
                ActionButton::new(format!("profile-{i}"), tr(cx, key))
                    .compact()
                    .variant(ButtonVariant::Secondary)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(e) = &mut this.motion_editor {
                            let mut d = e.design(cx);
                            let mut style = d.style();
                            style.movement = [0.1, 0.3, 0.6, 1., 1.4][i];
                            style.loop_seconds = [30., 22., 15., 10., 6.][i];
                            style.cycles = [1., 1., 1., 1., 2.][i];
                            d.style = Some(style);
                            Self::set_motion_design(e, d, cx);
                            e.record_edit(cx);
                            cx.notify();
                        }
                    }))
            });
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(m.space_sm)
            .child(
                Field::new(
                    tr(cx, "folder"),
                    TextInput::new("studio-folder", &e.folder)
                        .compact()
                        .label(tr(cx, "folder"))
                        .disabled(self.busy),
                )
                .inline(),
            )
            .child(
                row()
                    .child(self.studio_action("favorite", s.favorite, cx, |e| {
                        e.design.studio.favorite = !e.design.studio.favorite
                    }))
                    .child(self.studio_action("sampleText", e.sample_text, cx, |e| {
                        e.sample_text = !e.sample_text
                    }))
                    .child(self.studio_action("reverse", s.reverse, cx, |e| {
                        e.design.studio.reverse = !e.design.studio.reverse
                    })),
            )
            .child(self.fraction("readability", s.readability, cx, |e, v| {
                e.design.studio.readability = v
            }))
            .child(row().children(profile))
            .child(
                self.studio_section(e, 9, "captionSound", cx).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(m.space_sm)
                        .child(Field::new(
                            tr(cx, "caption"),
                            TextInput::new("studio-caption", &e.caption)
                                .label(tr(cx, "caption"))
                                .disabled(self.busy),
                        ))
                        .child(self.fraction("captionY", s.caption_height, cx, |e, v| {
                            e.design.studio.caption_height = v
                        }))
                        .child(self.fraction("captionSize", s.caption_size, cx, |e, v| {
                            e.design.studio.caption_size = v
                        }))
                        .child(
                            row()
                                .child(self.studio_action(
                                    "projectSlide",
                                    s.project_slide,
                                    cx,
                                    |e| {
                                        e.design.studio.project_slide =
                                            !e.design.studio.project_slide;
                                        if e.design.studio.project_slide {
                                            e.live = true;
                                        }
                                    },
                                ))
                                .child(self.studio_action("project", s.project, cx, |e| {
                                    e.design.studio.project = !e.design.studio.project
                                }))
                                .child(
                                    self.studio_action("endOnly", s.end_only, cx, |e| {
                                        e.design.studio.end_only = !e.design.studio.end_only
                                    })
                                    .disabled(self.busy || s.timer.is_none()),
                                ),
                        ),
                ),
            )
            .child(
                self.studio_section(e, 11, "musicEffects", cx).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(m.space_sm)
                        .child(self.audio_source(e, cx))
                        .child(
                            row().children(
                                [
                                    (Overlay::AudioRing, "fxRing"),
                                    (Overlay::Equalizer, "fxEq"),
                                    (Overlay::Waveform, "fxWave"),
                                    (Overlay::PulseDots, "fxDots"),
                                ]
                                .map(|(kind, key)| {
                                    self.studio_action(
                                        key,
                                        s.layers.iter().any(|l| l.kind == kind),
                                        cx,
                                        move |e| {
                                            let mut layer =
                                                Layer::new(kind, e.design.light_color.clone());
                                            layer.opacity = 1.;
                                            e.layer_index = e.design.studio.layers.len();
                                            e.design.studio.layers.push(layer);
                                            enable_audio(e);
                                        },
                                    )
                                    .disabled(self.busy || s.layers.len() >= Studio::MAX_LAYERS)
                                }),
                            ),
                        )
                        .child(
                            row()
                                .child(self.studio_action("bassOnly", s.bass_only, cx, |e| {
                                    e.design.studio.bass_only = !e.design.studio.bass_only;
                                    enable_audio(e);
                                }))
                                .child(self.studio_action("testSound", e.audio_test, cx, |e| {
                                    e.audio_test = !e.audio_test;
                                    enable_audio(e);
                                })),
                        )
                        .when(s.sensitivity > 0., |panel| {
                            panel.child(
                                div()
                                    .text_size(m.font_sm)
                                    .text_color(cx.theme().colors.text_muted)
                                    .child(tr(
                                        cx,
                                        if e.audio_test {
                                            "testOnly"
                                        } else if e.audio_present {
                                            "audioDetected"
                                        } else {
                                            "audioSilent"
                                        },
                                    )),
                            )
                        })
                        .child(self.fraction("audioReaction", s.sensitivity, cx, |e, v| {
                            e.design.studio.sensitivity = v;
                            if v > 0. {
                                e.live = true;
                            }
                        }))
                        .child(
                            self.studio_select(
                                "bpm",
                                std::iter::once(SelectOption::new(None, tr(cx, "noPulse")))
                                    .chain(
                                        (30..=240)
                                            .map(|v| SelectOption::new(Some(v), v.to_string())),
                                    )
                                    .collect(),
                                Some(s.bpm),
                                cx,
                                |e, v| e.design.studio.bpm = v,
                            ),
                        ),
                ),
            )
            .child(
                self.studio_section(e, 5, "layers", cx)
                    .child(self.layer_controls(e, cx)),
            )
            .child(
                self.studio_section(e, 6, "timer", cx)
                    .child(self.timer_controls(e, cx)),
            );
        if matches!(
            e.style.look,
            Look::Velvet | Look::Disco | Look::Window | Look::Cathedral
        ) {
            let light = s.light.unwrap_or([0.24, 0.18]);
            panel = panel
                .child(self.fraction("lightX", light[0], cx, |e, v| {
                    e.design.studio.light.get_or_insert([0.24, 0.18])[0] = v
                }))
                .child(self.fraction("lightY", light[1], cx, |e, v| {
                    e.design.studio.light.get_or_insert([0.24, 0.18])[1] = v
                }));
        }
        if e.style.look == Look::Disco {
            let pos = s.subject.unwrap_or([0.5, 0.38]);
            panel = panel
                .child(self.studio_action("moveBall", e.target_ball, cx, |e| {
                    e.target_ball = !e.target_ball
                }))
                .child(self.fraction("ballX", pos[0], cx, |e, v| {
                    e.design.studio.subject.get_or_insert([0.5, 0.38])[0] = v
                }))
                .child(self.fraction("ballY", pos[1], cx, |e, v| {
                    e.design.studio.subject.get_or_insert([0.5, 0.38])[1] = v
                }))
                .child(
                    self.studio_action("reflectionsOnly", s.reflections_only, cx, |e| {
                        e.design.studio.reflections_only = !e.design.studio.reflections_only
                    }),
                );
        }
        panel
    }

    pub(super) fn light_target(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let bounds = std::rc::Rc::new(std::cell::Cell::new(None));
        let paint = bounds.clone();
        let press = bounds.clone();
        let (w, h) = e.style.resolution.dimensions();
        let ratio = w as f32 / h as f32;
        let place = move |this: &mut Self,
                          area: gpui::Bounds<gpui::Pixels>,
                          pos: gpui::Point<gpui::Pixels>,
                          cx: &mut Context<Self>| {
            let Some(e) = &mut this.motion_editor else {
                return;
            };
            let width = f32::from(area.size.width);
            let height = f32::from(area.size.height);
            let unit = height.min(width / ratio);
            if unit <= 0. {
                return;
            }
            let x = (f32::from(pos.x - area.left()) - width * 0.5) / (unit * ratio) + 0.5;
            let y = (f32::from(pos.y - area.top()) - height * 0.5) / unit + 0.5;
            if !(0.0..=1.).contains(&x) || !(0.0..=1.).contains(&y) {
                return;
            }
            let target = if e.style.look == Look::Disco && e.target_ball {
                &mut e.design.studio.subject
            } else {
                &mut e.design.studio.light
            };
            *target = Some([x, y]);
            e.saved = false;
            cx.notify();
        };
        div()
            .absolute()
            .inset_0()
            .m(cx.theme().metrics.space_md)
            .cursor_pointer()
            .child(
                gpui::canvas(move |area, _, _| paint.set(Some(area)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    if let Some(area) = press.get() {
                        place(this, area, event.position, cx);
                    }
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    if event.pressed_button == Some(gpui::MouseButton::Left) {
                        if let Some(area) = bounds.get() {
                            place(this, area, event.position, cx);
                        }
                    }
                }),
            )
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(e) = &mut this.motion_editor {
                        e.record_edit(cx);
                    }
                }),
            )
    }
    fn audio_source(&self, e: &MotionEditor, cx: &Context<Self>) -> Field {
        let mut sources = vec![
            SelectOption::new(AudioSource::Program, tr(cx, "programMix")),
            SelectOption::new(AudioSource::Music, tr(cx, "musicOnly")),
        ];
        sources.extend(
            self.source["audioInputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|input| {
                    let title = input["title"].as_str()?;
                    Some(
                        SelectOption::new(
                            AudioSource::Input(input["id"].as_str()?.to_owned()),
                            format!("{} · {title}", tr(cx, "liveInput")),
                        )
                        .disabled(!input["capture"].is_object()),
                    )
                }),
        );
        sources.extend(
            self.media
                .iter()
                .filter(|item| item["type"] == "audio")
                .filter_map(|item| {
                    Some(SelectOption::new(
                        AudioSource::Track(item["id"].as_str()?.to_owned()),
                        format!("{} · {}", tr(cx, "musicOnly"), item["title"].as_str()?),
                    ))
                }),
        );
        self.studio_select(
            "soundSource",
            sources,
            Some(e.design.studio.audio_source.clone()),
            cx,
            |e, v| {
                e.design.studio.audio_source = v;
                e.audio_test = false;
                enable_audio(e);
            },
        )
    }

    fn layer_controls(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let m = cx.theme().metrics;
        let layers = &e.design.studio.layers;
        let i = e.layer_index.min(layers.len().saturating_sub(1));
        let kinds = [
            (Overlay::Snow, "fxSnow"),
            (Overlay::Dust, "fxDust"),
            (Overlay::Confetti, "fxConfetti"),
            (Overlay::Stars, "fxStars"),
            (Overlay::Rain, "fxRain"),
            (Overlay::Mist, "fxMist"),
            (Overlay::Spotlight, "fxSpotlight"),
            (Overlay::Sparks, "fxSparks"),
            (Overlay::Bubbles, "fxBubbles"),
            (Overlay::Beams, "fxBeams"),
            (Overlay::Shade, "fxShade"),
            (Overlay::Halo, "fxHalo"),
            (Overlay::Flare, "fxFlare"),
            (Overlay::Stripes, "fxStripes"),
            (Overlay::Rays, "fxRays"),
            (Overlay::Glitter, "fxGlitter"),
            (Overlay::Baubles, "fxBaubles"),
            (Overlay::StringLights, "fxStringLights"),
            (Overlay::AudioRing, "fxRing"),
            (Overlay::Equalizer, "fxEq"),
            (Overlay::Waveform, "fxWave"),
            (Overlay::PulseDots, "fxDots"),
        ];
        let mut panel = div().flex().flex_col().gap(m.space_sm);
        if layers.len() + 2 <= Studio::MAX_LAYERS {
            let looks = [
                ("cinematicFx", Overlay::Mist, Overlay::Flare),
                ("dreamFx", Overlay::Bubbles, Overlay::Halo),
                ("warmFx", Overlay::Dust, Overlay::Spotlight),
                ("heavenFx", Overlay::Rays, Overlay::Mist),
                ("goldFx", Overlay::Dust, Overlay::Glitter),
                ("winterFx", Overlay::Snow, Overlay::Stars),
                ("festivalFx", Overlay::Beams, Overlay::Confetti),
                ("christmasFx", Overlay::StringLights, Overlay::Baubles),
            ];
            panel = panel.child(
                self.studio_select(
                    "effectPack",
                    looks
                        .map(|(key, a, b)| SelectOption::new((a, b), tr(cx, key)))
                        .to_vec(),
                    None,
                    cx,
                    |e, (a, b)| {
                        let c = colors(&e.design);
                        for (kind, color) in [(a, c[3].clone()), (b, c[4].clone())] {
                            let mut l = Layer::new(kind, color);
                            l.opacity = if matches!(
                                kind,
                                Overlay::Mist | Overlay::Spotlight | Overlay::Rays | Overlay::Beams
                            ) {
                                0.15
                            } else {
                                0.42
                            };
                            l.blend = Blend::Screen;
                            if matches!(kind, Overlay::StringLights | Overlay::Baubles) {
                                l = Layer::new(
                                    kind,
                                    if kind == Overlay::Baubles {
                                        PALETTES[11].1[3]
                                    } else {
                                        PALETTES[4].1[3]
                                    }
                                    .into(),
                                );
                            }
                            if matches!(kind, Overlay::Spotlight | Overlay::Flare | Overlay::Rays) {
                                l.x = 0.28;
                                l.y = 0.12;
                            }
                            e.layer_index = e.design.studio.layers.len();
                            e.design.studio.layers.push(l);
                        }
                    },
                ),
            );
        }
        if layers.len() < Studio::MAX_LAYERS {
            panel = panel.child(
                self.studio_select(
                    "addLayer",
                    kinds
                        .map(|(kind, key)| SelectOption::new(kind, tr(cx, key)))
                        .to_vec(),
                    None,
                    cx,
                    |e, kind| {
                        e.layer_index = e.design.studio.layers.len();
                        if matches!(
                            kind,
                            Overlay::AudioRing
                                | Overlay::Equalizer
                                | Overlay::Waveform
                                | Overlay::PulseDots
                        ) {
                            enable_audio(e);
                        }
                        e.design.studio.layers.push(Layer::new(
                            kind,
                            match kind {
                                Overlay::Shade => e.design.dark_color.clone(),
                                Overlay::Baubles => PALETTES[11].1[3].into(),
                                Overlay::StringLights => PALETTES[4].1[3].into(),
                                _ => e.design.light_color.clone(),
                            },
                        ));
                    },
                ),
            );
        }
        if layers.len() < Studio::MAX_LAYERS {
            let options = self
                .media
                .iter()
                .filter(|item| {
                    matches!(item["type"].as_str(), Some("image" | "video"))
                        && item["missing"] != true
                        && item["id"].as_str() != e.id.as_deref()
                })
                .filter_map(|item| {
                    Some(SelectOption::new(
                        item["id"].as_str()?.to_owned(),
                        super::super::text(item, "title").to_owned(),
                    ))
                })
                .collect();
            panel = panel.child(
                self.studio_select("addMediaLayer", options, None, cx, |e, id| {
                    let mut layer = Layer::new(Overlay::Media, e.design.light_color.clone());
                    layer.media_id = Some(id);
                    layer.size = 0.5;
                    layer.opacity = 1.;
                    e.layer_index = e.design.studio.layers.len();
                    e.design.studio.layers.push(layer);
                }),
            );
        }
        let Some(layer) = layers.get(i) else {
            return panel;
        };
        let list = layers
            .iter()
            .enumerate()
            .rev()
            .map(|(index, l)| {
                if let Some(id) = &l.media_id {
                    let name = self
                        .media
                        .iter()
                        .find(|item| item["id"] == id.as_str())
                        .map_or_else(
                            || tr(cx, "missingMedia"),
                            |item| super::super::text(item, "title").to_owned(),
                        );
                    return SelectOption::new(index, format!("{} · {name}", index + 1));
                }
                let key = kinds[l.kind as usize - 1].1;
                SelectOption::new(index, format!("{} · {}", index + 1, tr(cx, key)))
            })
            .collect();
        panel = panel
            .child(
                self.studio_select("activeLayer", list, Some(i), cx, |e, index| {
                    e.layer_index = index
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(m.space_xs)
                    .child(self.studio_action("lockLayer", layer.locked, cx, move |e| {
                        let l = &mut e.design.studio.layers[i];
                        l.locked = !l.locked;
                    }))
                    .child(
                        self.studio_action("visible", layer.visible, cx, move |e| {
                            let l = &mut e.design.studio.layers[i];
                            l.visible = !l.visible;
                        })
                        .disabled(self.busy || layer.locked),
                    ),
            );
        if layer.locked {
            return panel;
        }
        let weak = cx.weak_entity();
        panel
            .when(layer.kind != Overlay::Media, |panel| {
                panel.child(
                    Field::new(
                        tr(cx, "layerColor"),
                        ColorPicker::new("layer-color", tr(cx, "layerColor"), layer.color.clone())
                            .disabled(self.busy)
                            .close_on_selection()
                            .on_change(move |color, _, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    if let Some(e) = &mut this.motion_editor {
                                        if let Some(l) =
                                            e.design.studio.layers.get_mut(i).filter(|l| !l.locked)
                                        {
                                            l.color = rgb_to_hex(hex_to_rgb(&color), 255);
                                            e.record_edit(cx);
                                            cx.notify();
                                        }
                                    }
                                });
                            }),
                    )
                    .inline(),
                )
            })
            .child(self.fraction("opacity", layer.opacity, cx, move |e, v| {
                e.design.studio.layers[i].opacity = v
            }))
            .child(self.fraction("layerSize", layer.size, cx, move |e, v| {
                e.design.studio.layers[i].size = v
            }))
            .child(self.fraction("horizontal", layer.x, cx, move |e, v| {
                e.design.studio.layers[i].x = v
            }))
            .child(self.fraction("vertical", layer.y, cx, move |e, v| {
                e.design.studio.layers[i].y = v
            }))
            .child(
                self.studio_select(
                    "layerSpeed",
                    ((if layer.kind == Overlay::Media { 0 } else { -4 })..=4)
                        .map(|v| SelectOption::new(v, format!("{v}×")))
                        .collect(),
                    Some(layer.speed),
                    cx,
                    move |e, v| e.design.studio.layers[i].speed = v,
                ),
            )
            .child(
                self.studio_select(
                    "blend",
                    [
                        (Blend::Normal, "regular"),
                        (Blend::Add, "additive"),
                        (Blend::Screen, "screen"),
                        (Blend::Multiply, "multiply"),
                    ]
                    .map(|(v, k)| SelectOption::new(v, tr(cx, k)))
                    .to_vec(),
                    Some(layer.blend),
                    cx,
                    move |e, v| e.design.studio.layers[i].blend = v,
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(m.space_xs)
                    .child(
                        self.studio_action("raiseLayer", false, cx, move |e| {
                            e.design.studio.layers.swap(i, i + 1);
                            e.layer_index = i + 1;
                        })
                        .disabled(self.busy || layers.get(i + 1).is_none_or(|l| l.locked)),
                    )
                    .child(
                        self.studio_action("lowerLayer", false, cx, move |e| {
                            e.design.studio.layers.swap(i, i - 1);
                            e.layer_index = i - 1;
                        })
                        .disabled(self.busy || i == 0 || layers[i - 1].locked),
                    )
                    .child(
                        self.studio_action("copyLayer", false, cx, move |e| {
                            let layers = &mut e.design.studio.layers;
                            layers.insert(i + 1, layers[i].clone());
                            e.layer_index = i + 1;
                        })
                        .disabled(self.busy || layers.len() >= Studio::MAX_LAYERS),
                    )
                    .child(self.studio_action("removeLayer", false, cx, move |e| {
                        e.design.studio.layers.remove(i);
                        e.layer_index = i.saturating_sub(1);
                    })),
            )
    }

    fn timer_controls(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let m = cx.theme().metrics;
        let mut panel = div().flex().flex_col().gap(m.space_sm);
        let Some(t) = &e.design.studio.timer else {
            return panel.child(self.studio_action("addTimer", false, cx, |e| {
                e.design.studio.timer = Some(Timer::default());
                e.anchor = 0.;
                e.playing_since = Some(Instant::now());
            }));
        };
        let mut sources = vec![SelectOption::new(None, tr(cx, "ownTimer"))];
        sources.extend(
            self.source["countdownTimers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|timer| {
                    let id = timer["id"].as_str()?.to_owned();
                    let elapsed = timer["type"] == "elapsed";
                    let duration = timer[if elapsed {
                        "elapsedEndSeconds"
                    } else {
                        "durationSeconds"
                    }]
                    .as_u64()
                    .filter(|v| (1..=86400).contains(v))
                    .map(|v| v as u32);
                    Some(SelectOption::new(
                        Some((id, elapsed, duration)),
                        timer["name"].as_str()?.to_owned(),
                    ))
                }),
        );
        let selected = sources
            .iter()
            .find(|o| o.value.as_ref().map(|v| &v.0) == t.source.as_ref())
            .map(|o| o.value.clone());
        panel =
            panel.child(
                self.studio_select("timerSource", sources, selected, cx, |e, source| {
                    if let Some(t) = &mut e.design.studio.timer {
                        if let Some((id, up, duration)) = source {
                            t.source = Some(id);
                            t.count_up = up;
                            e.live = true;
                            if let Some(seconds) = duration {
                                t.seconds = seconds;
                            }
                        } else {
                            t.source = None;
                        }
                    }
                }),
            );
        let actions = std::iter::once(SelectOption::new(None, tr(cx, "noAction")))
            .chain(
                self.source["macros"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|entry| {
                        Some(SelectOption::new(
                            Some(entry["id"].as_str()?.to_owned()),
                            entry["title"].as_str()?.to_owned(),
                        ))
                    }),
            )
            .collect();
        panel = panel.child(self.studio_select(
            "endMacro",
            actions,
            Some(t.end_macro.clone()),
            cx,
            |e, v| {
                if let Some(timer) = &mut e.design.studio.timer {
                    if v.is_some() {
                        e.live = true;
                    }
                    timer.end_macro = v;
                }
            },
        ));
        let mut times = vec![
            10, 15, 30, 45, 60, 90, 120, 180, 240, 300, 600, 900, 1200, 1800, 2700, 3600,
        ];
        times.push(t.seconds);
        times.sort_unstable();
        times.dedup();
        panel
            .child(
                self.studio_select(
                    "timerDuration",
                    times
                        .into_iter()
                        .map(|v| SelectOption::new(v, format!("{:02}:{:02}", v / 60, v % 60)))
                        .collect(),
                    Some(t.seconds),
                    cx,
                    |e, v| {
                        if let Some(t) = &mut e.design.studio.timer {
                            t.seconds = v;
                        }
                    },
                ),
            )
            .child(
                self.studio_select(
                    "timerMinutes",
                    (0u32..=59)
                        .map(|minutes| {
                            SelectOption::new(minutes, minutes.to_string()).disabled(
                                (minutes == 0 && t.seconds.is_multiple_of(60) && t.seconds < 3600)
                                    || (minutes > 0 && t.seconds == 86400),
                            )
                        })
                        .collect(),
                    Some(t.seconds / 60 % 60),
                    cx,
                    |e, minutes| {
                        if let Some(t) = &mut e.design.studio.timer {
                            t.seconds = t.seconds / 3600 * 3600 + minutes * 60 + t.seconds % 60;
                        }
                    },
                ),
            )
            .child(
                self.studio_select(
                    "timerSeconds",
                    (0u32..=59)
                        .map(|seconds| {
                            SelectOption::new(seconds, format!("{seconds:02}")).disabled(
                                (seconds == 0 && t.seconds < 60)
                                    || (seconds > 0 && t.seconds == 86400),
                            )
                        })
                        .collect(),
                    Some(t.seconds % 60),
                    cx,
                    |e, seconds| {
                        if let Some(t) = &mut e.design.studio.timer {
                            t.seconds = t.seconds / 60 * 60 + seconds;
                        }
                    },
                ),
            )
            .child(
                self.studio_select(
                    "timerStyle",
                    [
                        (Dial::Digits, "digits"),
                        (Dial::Ring, "ring"),
                        (Dial::Line, "lineDial"),
                        (Dial::Border, "borderDial"),
                        (Dial::Analog, "analog"),
                        (Dial::Candle, "candleDial"),
                    ]
                    .map(|(v, k)| SelectOption::new(v, tr(cx, k)))
                    .to_vec(),
                    Some(t.dial),
                    cx,
                    |e, v| {
                        if let Some(t) = &mut e.design.studio.timer {
                            t.dial = v;
                        }
                    },
                ),
            )
            .child(self.fraction("timerSize", t.size, cx, |e, v| {
                if let Some(t) = &mut e.design.studio.timer {
                    t.size = v;
                }
            }))
            .child(self.fraction("vertical", t.height, cx, |e, v| {
                if let Some(t) = &mut e.design.studio.timer {
                    t.height = v;
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(m.space_xs)
                    .child(
                        self.studio_action("countUp", t.count_up, cx, |e| {
                            if let Some(t) = &mut e.design.studio.timer {
                                t.count_up = !t.count_up;
                            }
                        })
                        .disabled(self.busy || t.source.is_some()),
                    )
                    .child(self.studio_action("react", t.react, cx, |e| {
                        if let Some(t) = &mut e.design.studio.timer {
                            t.react = !t.react;
                        }
                    }))
                    .child(self.studio_action("hideEnd", t.hide_at_end, cx, |e| {
                        if let Some(t) = &mut e.design.studio.timer {
                            t.hide_at_end = !t.hide_at_end;
                        }
                    }))
                    .child(
                        self.studio_action("removeTimer", false, cx, |e| {
                            e.design.studio.timer = None
                        }),
                    ),
            )
    }
}

impl MediaBin {
    fn make_variants(&mut self, pack: bool, cx: &mut Context<Self>) {
        let Some(e) = &mut self.motion_editor else {
            return;
        };
        let base = e.design(cx);
        let mut designs = Vec::new();
        for (i, key) in ["welcome", "countdown", "lyrics", "closing"]
            .into_iter()
            .enumerate()
        {
            let mut d = base.clone();
            let mut style = d.style();
            let label = if pack {
                d.studio.timer = None;
                d.studio.end_only = false;
                d.studio.caption.clear();
                d.studio.readability = [0.35, 0.5, 0.8, 0.25][i];
                style.loop_seconds = [15., 10., 25., 20.][i];
                style.movement = [0.6, 0.9, 0.25, 0.45][i];
                if i == 1 {
                    d.studio.timer = Some(Timer::default());
                }
                if i == 0 || i == 3 {
                    d.studio.caption = tr(cx, key);
                }
                tr(cx, key)
            } else {
                let random = presets::random_design(*uuid::Uuid::new_v4().as_bytes());
                let r = random.style();
                if !e.keep_shape {
                    style.variation = r.variation;
                    style.scale = r.scale;
                    style.effects.shape = r.effects.shape;
                    style.effects.texture = r.effects.texture;
                }
                if !e.keep_motion {
                    style.movement = r.movement;
                    style.loop_seconds = [8., 12., 16., 20.][i];
                }
                if !e.keep_effects {
                    style.effects.finish = r.effects.finish;
                    style.glow = r.glow;
                }
                if !e.keep_palette {
                    presets::apply_palette(&mut d, colors(&random).each_ref().map(String::as_str));
                    retain_colors(e, &mut d);
                }
                format!("{} {}", tr(cx, "variant"), i + 1)
            };
            d.style = Some(style);
            designs.push((label, d));
        }
        let preview = e.preview.clone();
        e.variant_request += 1;
        let token = e.variant_request;
        let media = base.studio.sources(&self.media);
        cx.spawn(async move |this, cx| {
            let size = FrameSize {
                width: 192,
                height: 108,
            };
            let result = cx
                .background_spawn(async move {
                    designs
                        .into_iter()
                        .map(|(name, d)| {
                            let renderer =
                                Renderer::with_media(&d, size.width, size.height, &media, true)?;
                            let image = motion_frame(&renderer, size, 0.16)?;
                            Ok((name, d, image))
                        })
                        .collect::<Result<Vec<_>, String>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(e) = this
                    .motion_editor
                    .as_mut()
                    .filter(|e| e.preview == preview && e.variant_request == token)
                {
                    match result {
                        Ok(list) => {
                            e.variants = list
                                .into_iter()
                                .map(|(name, d, image)| {
                                    let view = cx.new(|cx| FrameView::new(|_, _| {}, cx));
                                    view.update(cx, |frame, cx| {
                                        frame.set_source(Some(size), cx);
                                        frame.set_image(image, cx);
                                    });
                                    (name, d, view)
                                })
                                .collect()
                        }
                        Err(error) => e.error = error,
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn variant_tools(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let m = cx.theme().metrics;
        let row = || div().flex().flex_wrap().gap(m.space_xs);
        self.studio_section(e, 10, "variations", cx).child(
            div()
                .flex()
                .flex_col()
                .p(m.space_sm)
                .gap(m.space_xs)
                .child(
                    row()
                        .child(self.studio_action("keepShape", e.keep_shape, cx, |e| {
                            e.keep_shape = !e.keep_shape
                        }))
                        .child(self.studio_action("keepMotion", e.keep_motion, cx, |e| {
                            e.keep_motion = !e.keep_motion
                        }))
                        .child(self.studio_action("keepFx", e.keep_effects, cx, |e| {
                            e.keep_effects = !e.keep_effects
                        })),
                )
                .child(
                    row().children(
                        [(false, "generate"), (true, "makePack")].map(|(pack, key)| {
                            ActionButton::new(key, tr(cx, key))
                                .compact()
                                .variant(ButtonVariant::Secondary)
                                .disabled(self.busy)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.make_variants(pack, cx)),
                                )
                        }),
                    ),
                )
                .child(div().grid().grid_cols(2).gap(m.space_xs).children(
                    e.variants.iter().enumerate().map(|(i, (name, _, view))| {
                        div()
                            .flex()
                            .flex_col()
                            .child(div().h(m.space_lg * 3.).child(view.clone()))
                            .child(
                                ActionButton::new(format!("variant-{i}"), name.clone())
                                    .variant(ButtonVariant::Ghost)
                                    .compact()
                                    .disabled(self.busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(e) = &mut this.motion_editor {
                                            let Some((name, d, _)) = e.variants.get(i).cloned()
                                            else {
                                                return;
                                            };
                                            e.caption.update(cx, |field, cx| {
                                                field.set_value(
                                                    d.studio.caption.clone(),
                                                    window,
                                                    cx,
                                                )
                                            });
                                            e.title.update(cx, |field, cx| {
                                                field.set_value(name, window, cx)
                                            });
                                            e.id = None;
                                            e.anchor = 0.;
                                            e.playing_since = Some(Instant::now());
                                            e.selected_preset = None;
                                            Self::set_motion_design(e, d, cx);
                                            e.record_edit(cx);
                                            cx.notify();
                                        }
                                    })),
                            )
                    }),
                )),
        )
    }
}

pub(super) fn low_contrast(pixels: &[u8], size: FrameSize, color: &str) -> bool {
    let luminance = |r: u8, g: u8, b: u8| {
        let linear = |x: u8| {
            let x = f32::from(x) / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        linear(r) * 0.2126 + linear(g) * 0.7152 + linear(b) * 0.0722
    };
    let rgb = hex_to_rgb(color);
    let text = luminance(rgb.red, rgb.green, rgb.blue) + 0.05;
    let (w, h) = (size.width as usize, size.height as usize);
    let mut poor = 0;
    for y in 4..7 {
        for x in 2..9 {
            let at = 4 * ((y * h / 10) * w + x * w / 10);
            let back = luminance(pixels[at + 2], pixels[at + 1], pixels[at]) + 0.05;
            if text.max(back) / text.min(back) < 3. {
                poor += 1;
            }
        }
    }
    poor >= 3
}

/// Sound, the live slide and linked timers only exist while the show runs, so a video cannot hold them.
pub(super) fn needs_live(design: &Design) -> bool {
    let studio = &design.studio;
    studio.sensitivity > 0.
        || studio.project_slide
        || studio
            .timer
            .as_ref()
            .is_some_and(|t| t.source.is_some() || t.end_macro.is_some())
}

fn enable_audio(e: &mut MotionEditor) {
    if e.design.studio.sensitivity == 0. {
        e.design.studio.sensitivity = 0.8;
    }
    e.sections[11] = true;
    e.live = true;
}

/// The capture settings of the live input that drives the design, with its ID.
pub(super) fn input_capture(inputs: &Value, source: &AudioSource) -> Option<(String, Value)> {
    let AudioSource::Input(id) = source else {
        return None;
    };
    let input = inputs
        .as_array()?
        .iter()
        .find(|input| input["id"] == id.as_str())?;
    Some((id.clone(), input.get("capture")?.clone()))
}

/// The strongest reading per band: program audio plays in the output process, auditions and the input that
/// the editor listens to run in this one.
pub(super) fn spectrum(
    host: &orbit_host::Host,
    source: &AudioSource,
    input: Option<(String, Value)>,
) -> Result<[f32; 8], String> {
    let bands = |value| serde_json::from_value::<[f32; 8]>(value).map_err(|e| e.to_string());
    let request = vec![json!(source)];
    if let Some((id, capture)) = input {
        host.invoke("previewAudioInput", vec![capture, json!(false), json!(id)])?;
    }
    let local = bands(host.invoke("getMotionSpectrum", request.clone())?)?;
    let program = bands(crate::state::runtime::output_call(
        host,
        "getMotionSpectrum",
        request,
    )?)?;
    Ok(std::array::from_fn(|i| local[i].max(program[i])))
}
