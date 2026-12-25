use super::*;
use orbit_ui::controls::{data_color, hsv_to_rgb, rgb_to_hue};

pub(super) fn tr(cx: &gpui::App, key: &str) -> String {
    cx.global::<Translator>()
        .t(&format!("media.orbitContent.{key}"))
}
pub(super) fn duration(d: &Design) -> f32 {
    d.studio
        .timer
        .as_ref()
        .map_or_else(|| d.style().loop_seconds, |t| t.seconds as f32)
}
/// The four colors of a palette as the editor shows them.
pub(super) fn colors(d: &Design) -> [String; 4] {
    let mut d = d.clone();
    presets::enable_color_stops(&mut d);
    let [_, mid, glow] = d.mid_colors.unwrap_or_default();
    [d.dark_color, mid, glow, d.light_color]
}
pub(super) fn retain_colors(editor: &MotionEditor, d: &mut Design) {
    if editor.keep_palette {
        let old = colors(&editor.design);
        presets::apply_palette(d, old.each_ref().map(String::as_str));
    }
}
pub(super) fn set_palette(editor: &mut MotionEditor, palette: [&str; 4]) {
    presets::apply_palette(&mut editor.design, palette);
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
    pub(super) fn studio_action(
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
    pub(super) fn studio_select<T: Clone + PartialEq + 'static>(
        &self,
        key: &'static str,
        items: Vec<SelectOption<T>>,
        value: Option<T>,
        cx: &Context<Self>,
        change: impl Fn(&mut MotionEditor, T) + 'static,
    ) -> Field {
        self.studio_select_with(key, items, value, cx, move |this, value, cx| {
            if let Some(e) = &mut this.motion_editor {
                change(e, value);
                e.record_edit(cx);
                cx.notify();
            }
        })
    }
    fn studio_select_with<T: Clone + PartialEq + 'static>(
        &self,
        key: &'static str,
        items: Vec<SelectOption<T>>,
        value: Option<T>,
        cx: &Context<Self>,
        change: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
    ) -> Field {
        let weak = cx.weak_entity();
        Field::new(
            tr(cx, key),
            Select::new(format!("studio-{key}"), items, value)
                .label(tr(cx, key))
                .compact()
                .disabled(self.busy)
                .on_change(move |value, _, cx| {
                    let _ = weak.update(cx, |this, cx| change(this, value, cx));
                }),
        )
        .inline()
        .label_width(inspector::label_width(cx))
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
                                        Some([3, 50, 76, 97].map(|percent| {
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
        let strip = |key: String, swatches: [String; 4]| {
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
                row()
                    .child(self.studio_action("randomColors", false, cx, |e| {
                        let pick = usize::from(uuid::Uuid::new_v4().as_bytes()[0]);
                        set_palette(e, PALETTES[pick % PALETTES.len()].1);
                    }))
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
                            (22., 70., 54.),
                            (5., 55., 84.),
                            (0., 14., 100.),
                        ]
                        .map(|(h, s, v)| rgb_to_hex(hsv_to_rgb((hue + h) % 360., s, v), 255));
                        set_palette(e, c.each_ref().map(String::as_str));
                    })),
            )
            .child(
                self.section(e, "savedColors", tr(cx, "savedColors"), cx)
                    .child(div().grid().grid_cols(3).gap(m.space_xs).children(saved)),
            )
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
            let target = if e.lit_look() == Some(Look::Disco) && e.target_ball {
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
    pub(super) fn audio_source(&self, e: &MotionEditor, cx: &Context<Self>) -> Field {
        let mut sources = vec![
            SelectOption::new(Sound::Source(AudioSource::Program), tr(cx, "programMix")),
            SelectOption::new(Sound::Source(AudioSource::Music), tr(cx, "musicOnly")),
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
                            Sound::Source(AudioSource::Input(input["id"].as_str()?.to_owned())),
                            format!("{} · {title}", tr(cx, "liveInput")),
                        )
                        .disabled(!input["capture"].is_object()),
                    )
                }),
        );
        let configured = |name: &str| {
            self.source["audioInputs"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|input| input["capture"]["deviceName"] == name)
        };
        sources.extend(
            e.audio_devices
                .iter()
                .filter(|(name, _)| !configured(name))
                .map(|(name, channels)| {
                    SelectOption::new(
                        Sound::Device(name.clone(), *channels),
                        format!("{} · {name}", tr(cx, "liveInput")),
                    )
                }),
        );
        sources.extend(
            self.media
                .iter()
                .filter(|item| item["type"] == "audio")
                .filter_map(|item| {
                    Some(SelectOption::new(
                        Sound::Source(AudioSource::Track(item["id"].as_str()?.to_owned())),
                        format!("{} · {}", tr(cx, "musicOnly"), item["title"].as_str()?),
                    ))
                }),
        );
        self.studio_select_with(
            "soundSource",
            sources,
            Some(Sound::Source(e.design.studio.audio_source.clone())),
            cx,
            |this, sound, cx| match sound {
                Sound::Source(source) => this.set_sound_source(source, cx),
                Sound::Device(name, channels) => this.add_sound_device(name, channels, cx),
            },
        )
    }

    fn set_sound_source(&mut self, source: AudioSource, cx: &mut Context<Self>) {
        if let Some(e) = &mut self.motion_editor {
            e.design.studio.audio_source = source;
            e.audio_test = false;
            enable_audio(e);
            e.record_edit(cx);
            cx.notify();
        }
    }

    /// Designs refer to workspace inputs, so a device first becomes one. It stays off: it is heard nowhere.
    fn add_sound_device(&mut self, name: String, channels: u64, cx: &mut Context<Self>) {
        let mut input = crate::settings::new_audio_input();
        input["title"] = json!(name);
        crate::settings::AudioSource::Device(name, channels).apply(&mut input);
        let mut inputs = self.source["audioInputs"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if let Some(e) = &mut self.motion_editor {
            e.pending_input = input["id"].as_str().map(str::to_owned);
        }
        inputs.push(input);
        self.mutate_saved(
            "saveWorkspaceContent",
            vec![json!({"audioInputs": inputs})],
            cx,
        );
        cx.notify();
    }

    /// Selects the input of `add_sound_device` once the workspace holds it.
    pub(in crate::media) fn finish_sound_device(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self
            .motion_editor
            .as_mut()
            .and_then(|e| e.pending_input.take())
        else {
            return;
        };
        if self.source["audioInputs"]
            .as_array()
            .is_some_and(|inputs| inputs.iter().any(|input| input["id"] == id.as_str()))
        {
            self.set_sound_source(AudioSource::Input(id), cx);
        }
    }

    /// Keeps the device list current while the sound settings of this editor are in use.
    pub(super) fn poll_sound_devices(&self, preview: Entity<FrameView>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Ok(Some((host, listening))) = this.update(cx, |this, _| {
                let e = this
                    .motion_editor
                    .as_ref()
                    .filter(|e| e.preview == preview)?;
                Some((this.runtime.host.clone(), e.design.studio.sensitivity > 0.))
            }) {
                if listening {
                    let devices = cx
                        .background_spawn(async move { host.list_audio_input_devices() })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        let Some(e) = this.motion_editor.as_mut() else {
                            return;
                        };
                        match devices {
                            Ok(list) => {
                                let devices = list
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|d| {
                                        Some((
                                            d["name"].as_str()?.to_owned(),
                                            d["channels"].as_u64()?,
                                        ))
                                    })
                                    .filter(|(_, channels)| *channels > 0)
                                    .collect();
                                if e.audio_devices != devices {
                                    e.audio_devices = devices;
                                    cx.notify();
                                }
                            }
                            Err(error) if e.error != error => {
                                e.error = error;
                                cx.notify();
                            }
                            Err(_) => {}
                        }
                    });
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        })
        .detach();
    }

    pub(super) fn timer_controls(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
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
                    for layer in d.studio.layers.iter_mut().filter(|layer| !layer.locked) {
                        layer.shape = r.effects.shape;
                        layer.texture = r.effects.texture;
                    }
                }
                if !e.keep_motion {
                    style.movement = r.movement;
                    style.loop_seconds = [8., 12., 16., 20.][i];
                }
                if !e.keep_effects {
                    d.studio.filters = random.clone().chained().studio.filters;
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
        let media = base
            .studio
            .sources(&self.media, chain::video_inputs(&self.source));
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
        self.section(e, "variations", tr(cx, "variations"), cx)
            .child(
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
                        row().children([(false, "generate"), (true, "makePack")].map(
                            |(pack, key)| {
                                ActionButton::new(key, tr(cx, key))
                                    .compact()
                                    .variant(ButtonVariant::Secondary)
                                    .disabled(self.busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.make_variants(pack, cx)
                                    }))
                            },
                        )),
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

/// Sound, live video, the live slide and linked timers only exist while the show runs, so a video cannot
/// hold them.
pub(super) fn needs_live(design: &Design, inputs: &[Value]) -> bool {
    let studio = &design.studio;
    studio.sensitivity > 0.
        || studio.uses_input(inputs)
        || studio.project_slide
        || studio
            .timer
            .as_ref()
            .is_some_and(|t| t.source.is_some() || t.end_macro.is_some())
}

#[derive(Clone, PartialEq)]
enum Sound {
    Source(AudioSource),
    /// A device of this computer that is not a workspace input yet, with its channel count.
    Device(String, u64),
}

pub(super) fn enable_audio(e: &mut MotionEditor) {
    if e.design.studio.sensitivity == 0. {
        e.design.studio.sensitivity = 0.8;
    }
    e.sections.insert("musicEffects");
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
/// the editor listens to run in this one. Also answers why that input cannot be captured.
pub(super) fn spectrum(
    host: &orbit_host::Host,
    source: &AudioSource,
    input: Option<(String, Value)>,
) -> Result<([f32; 8], Option<String>), String> {
    let bands = |value| serde_json::from_value::<[f32; 8]>(value).map_err(|e| e.to_string());
    let request = vec![json!(source)];
    let mut capture_error = None;
    if let Some((id, capture)) = input {
        let status = host.invoke("previewAudioInput", vec![capture, json!(false), json!(id)])?;
        capture_error = status["error"].as_str().map(str::to_owned);
    }
    let local = bands(host.invoke("getMotionSpectrum", request.clone())?)?;
    let program = bands(crate::state::runtime::output_call(
        host,
        "getMotionSpectrum",
        request,
    )?)?;
    Ok((
        std::array::from_fn(|i| local[i].max(program[i])),
        capture_error,
    ))
}
