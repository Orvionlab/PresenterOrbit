use super::chain::{filter_key, Picker};
use super::studio::{colors, enable_audio, set_palette, tr};
use super::*;
use gpui::{App, Pixels, SharedString};
use orbit_host::motion_background::Band;
use orbit_ui::controls::{data_color, tooltip_text, Textarea};
use std::rc::Rc;

type Change = Rc<dyn Fn(f32, bool, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Layer,
    Filter,
    Backdrop,
}

/// The sections that start open.
pub(super) const OPEN: [&str; 14] = [
    "layer",
    "color",
    "look",
    "mix",
    "distort",
    "place",
    "motion",
    "filter",
    "palette",
    "post",
    "screenSection",
    "backdropMotion",
    "sound",
    "musicEffects",
];

pub(super) fn label_width(cx: &App) -> Pixels {
    cx.theme().metrics.space_lg * 6.5
}

fn percent(value: f32) -> String {
    format!("{:.0}%", value * 100.)
}

/// How far from the middle, where the middle is 0.
fn offset(value: f32) -> String {
    format!("{:.0}", (value - 0.5) * 200.)
}

fn parameter_text(key: &str, value: f32) -> String {
    match key {
        "loopSeconds" => format!("{value} s"),
        "cycles" => format!("{value:.0}×"),
        "detail" | "variation" => format!("{value:.1}"),
        _ => percent(value),
    }
}

/// A slider that follows a value of the design.
#[derive(IntoElement)]
pub(super) struct ValueSlider {
    id: SharedString,
    label: String,
    text: String,
    range: (f32, f32, f32),
    value: f32,
    disabled: bool,
    change: Change,
}

struct SliderLink {
    state: Entity<SliderState>,
    change: Change,
    _subscription: Subscription,
}

impl RenderOnce for ValueSlider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (min, max, step) = self.range;
        let (value, change) = (self.value, self.change.clone());
        let link = window.use_keyed_state(self.id, cx, |_, cx| {
            let state = range_state(min, max, step, value, cx);
            let subscription = cx.subscribe(&state, |link: &mut SliderLink, _, event, cx| {
                let (value, done) = match event {
                    SliderEvent::Change(value) => (value.end(), false),
                    SliderEvent::Release(value) => (value.end(), true),
                };
                let change = link.change.clone();
                change(value, done, cx);
            });
            SliderLink {
                state,
                change,
                _subscription: subscription,
            }
        });
        link.update(cx, |link, _| link.change = self.change);
        let state = link.read(cx).state.clone();
        if (state.read(cx).value().end() - value).abs() > step * 0.01 {
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        slider_row(self.label, &state, self.text, self.disabled, cx)
    }
}

fn slider_row(
    label: String,
    state: &Entity<SliderState>,
    text: String,
    disabled: bool,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .gap(theme.metrics.space_sm)
        .child(
            div().flex_1().min_w_0().child(
                Field::new(
                    label.clone(),
                    RangeInput::new(state).label(label).disabled(disabled),
                )
                .inline()
                .label_width(label_width(cx)),
            ),
        )
        .child(
            div()
                .flex_none()
                .w(theme.metrics.space_lg * 2.5)
                .text_right()
                .text_size(theme.metrics.font_sm)
                .text_color(theme.colors.text_strong)
                .child(text),
        )
}

/// An empty label column, so that a row of buttons lines up with the controls.
fn beside_labels(cx: &App) -> gpui::Div {
    let m = cx.theme().metrics;
    div()
        .flex()
        .flex_wrap()
        .gap(m.space_xs)
        .pl(label_width(cx) + m.space_sm)
}

fn color_bar(palette: &[String; 4], cx: &App) -> gpui::Div {
    let theme = cx.theme();
    div()
        .flex()
        .h(theme.metrics.row_height)
        .border_1()
        .border_color(theme.colors.control_border)
        .children(
            palette
                .iter()
                .map(|color| div().flex_1().bg(data_color(color))),
        )
}

impl MediaBin {
    pub(super) fn section(
        &self,
        e: &MotionEditor,
        key: &'static str,
        title: String,
        cx: &Context<Self>,
    ) -> Disclosure {
        Disclosure::new(format!("section-{key}"), title, e.sections.contains(key)).on_toggle(
            cx.processor(move |this: &mut Self, open, _, cx| {
                if let Some(e) = &mut this.motion_editor {
                    if open {
                        e.sections.insert(key);
                    } else {
                        e.sections.remove(key);
                    }
                    cx.notify();
                }
            }),
        )
    }

    fn band(
        &self,
        e: &MotionEditor,
        key: &'static str,
        title: String,
        cx: &Context<Self>,
    ) -> Disclosure {
        self.section(e, key, title, cx).band()
    }

    fn slider(
        &self,
        key: &'static str,
        value: f32,
        range: (f32, f32, f32),
        text: String,
        cx: &Context<Self>,
        change: impl Fn(&mut MotionEditor, f32) + 'static,
    ) -> ValueSlider {
        let weak = cx.weak_entity();
        ValueSlider {
            id: format!("slider-{key}").into(),
            label: tr(cx, key),
            text,
            range,
            value,
            disabled: self.busy,
            change: Rc::new(move |value, done, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if let Some(e) = &mut this.motion_editor {
                        change(e, value);
                        e.saved = false;
                        if done {
                            e.record_edit(cx);
                        }
                        cx.notify();
                    }
                });
            }),
        }
    }

    pub(super) fn fraction(
        &self,
        key: &'static str,
        value: f32,
        cx: &Context<Self>,
        change: impl Fn(&mut MotionEditor, f32) + 'static,
    ) -> ValueSlider {
        self.slider(key, value, (0., 1., 0.01), percent(value), cx, change)
    }

    pub(super) fn parameters(
        &self,
        e: &MotionEditor,
        group: &str,
        cx: &Context<Self>,
    ) -> impl Iterator<Item = gpui::Div> {
        PARAMETERS
            .iter()
            .zip(&e.controls)
            .filter(|((name, _), _)| *name == group)
            .flat_map(|(_, controls)| controls)
            .map(|control| {
                let key = control.parameter.key;
                let value = control.state.read(cx).value().end();
                slider_row(
                    tr(cx, key),
                    &control.state,
                    parameter_text(key, value),
                    self.busy,
                    cx,
                )
            })
            .collect::<Vec<_>>()
            .into_iter()
    }

    pub(super) fn part_tabs(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let studio = &e.design.studio;
        let active = match e.part() {
            Part::Layer(_) => Tab::Layer,
            Part::Filter(_) => Tab::Filter,
            Part::Colors | Part::Backdrop => Tab::Backdrop,
        };
        TabList::new(
            "motion-part",
            tr(cx, "settings"),
            vec![
                TabItem::new(Tab::Layer, tr(cx, "layer"))
                    .leading_icon("stack-front")
                    .disabled(studio.layers.is_empty()),
                TabItem::new(Tab::Filter, tr(cx, "filter"))
                    .leading_icon("filter")
                    .disabled(studio.filters.is_empty()),
                TabItem::new(Tab::Backdrop, tr(cx, "backdrop")).leading_icon("polaroid"),
            ],
            active,
        )
        .equal_width()
        .on_change(cx.processor(|this: &mut Self, tab, _, cx| {
            if let Some(e) = &mut this.motion_editor {
                e.select(match tab {
                    Tab::Layer => Part::Layer(0),
                    Tab::Filter => Part::Filter(0),
                    Tab::Backdrop => Part::Backdrop,
                });
                cx.notify();
            }
        }))
    }

    pub(super) fn part_controls(&self, e: &MotionEditor, cx: &Context<Self>) -> AnyElement {
        match e.part() {
            Part::Layer(i) => self.layer_controls(e, i, cx),
            Part::Filter(i) => self.filter_controls(e, i, cx),
            Part::Colors | Part::Backdrop => self.backdrop_controls(e, cx),
        }
    }

    fn part_heading(&self, kind: &'static str, name: String, cx: &Context<Self>) -> gpui::Div {
        let theme = *cx.theme();
        let m = theme.metrics;
        div()
            .flex()
            .gap(m.space_sm)
            .px(m.space_md)
            .py(m.space_sm)
            .child(
                div()
                    .text_color(theme.colors.text_muted)
                    .child(tr(cx, kind)),
            )
            .child(
                div()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.colors.text_strong)
                    .child(name),
            )
    }

    fn part_action(
        &self,
        glyph: &'static str,
        key: &'static str,
        cx: &Context<Self>,
        action: impl Fn(&mut MotionEditor) + 'static,
    ) -> IconButton {
        IconButton::new(format!("part-{key}"), glyph, tr(cx, key))
            .full_height()
            .variant(ButtonVariant::Secondary)
            .disabled(self.busy)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(e) = &mut this.motion_editor {
                    action(e);
                    e.record_edit(cx);
                    cx.notify();
                }
            }))
    }

    /// Shows which kind a layer or filter is and opens the picker to replace it.
    fn kind_row(&self, e: &MotionEditor, opens: Picker, name: String, cx: &Context<Self>) -> Field {
        let trigger = ActionButton::new("part-kind", name)
            .menu_trigger()
            .selected(e.picker == Some(opens))
            .disabled(self.busy)
            .on_click(self.toggle_picker(opens, cx));
        Field::new(
            tr(cx, "kind"),
            self.picker_popover("motion-replace", trigger, opens, e, cx),
        )
        .inline()
        .label_width(label_width(cx))
    }

    fn filter_controls(&self, e: &MotionEditor, i: usize, cx: &Context<Self>) -> AnyElement {
        let filters = &e.design.studio.filters;
        let filter = filters[i];
        let name = tr(cx, filter_key(&filter));
        let opens = Picker {
            filters: true,
            replace: Some(i),
        };
        div()
            .flex()
            .flex_col()
            .child(self.part_heading("filter", name.clone(), cx))
            .child(
                self.band(e, "filter", tr(cx, "filter"), cx)
                    .child(self.kind_row(e, opens, name, cx))
                    .child(
                        beside_labels(cx)
                            .child(self.part_action(
                                if filter.visible { "eye" } else { "eye-off" },
                                "visible",
                                cx,
                                move |e| {
                                    let filter = &mut e.design.studio.filters[i];
                                    filter.visible = !filter.visible;
                                },
                            ))
                            .child(
                                self.part_action("chevron-left", "lowerLayer", cx, move |e| {
                                    e.shift(Part::Filter(i), i - 1)
                                })
                                .disabled(self.busy || i == 0),
                            )
                            .child(
                                self.part_action("chevron-right", "raiseLayer", cx, move |e| {
                                    e.shift(Part::Filter(i), i + 1)
                                })
                                .disabled(self.busy || i + 1 >= filters.len()),
                            )
                            .child(self.part_action("trash", "removeLayer", cx, move |e| {
                                e.remove(Part::Filter(i))
                            })),
                    )
                    .child(self.fraction("amount", filter.amount, cx, move |e, v| {
                        e.design.studio.filters[i].amount = v
                    }))
                    .child(self.fraction("size", filter.size, cx, move |e, v| {
                        e.design.studio.filters[i].size = v
                    })),
            )
            .into_any_element()
    }

    fn layer_controls(&self, e: &MotionEditor, i: usize, cx: &Context<Self>) -> AnyElement {
        let layers = &e.design.studio.layers;
        let layer = &layers[i];
        let name = self.layer_name(layer, cx);
        let opens = Picker {
            filters: false,
            replace: Some(i),
        };
        let lock = self
            .part_action(
                if layer.locked { "lock" } else { "lock-open" },
                "lockLayer",
                cx,
                move |e| {
                    let layer = &mut e.design.studio.layers[i];
                    layer.locked = !layer.locked;
                },
            )
            .selected(layer.locked);
        let panel = div()
            .flex()
            .flex_col()
            .child(self.part_heading("layer", name.clone(), cx));
        if layer.locked {
            return panel
                .child(
                    self.band(e, "layer", tr(cx, "layer"), cx)
                        .child(beside_labels(cx).child(lock)),
                )
                .into_any_element();
        }
        let actions = beside_labels(cx)
            .child(self.part_action(
                if layer.visible { "eye" } else { "eye-off" },
                "visible",
                cx,
                move |e| {
                    let layer = &mut e.design.studio.layers[i];
                    layer.visible = !layer.visible;
                },
            ))
            .child(
                self.part_action("chevron-left", "lowerLayer", cx, move |e| {
                    e.shift(Part::Layer(i), i - 1)
                })
                .disabled(self.busy || i == 0 || layers[i - 1].locked),
            )
            .child(
                self.part_action("chevron-right", "raiseLayer", cx, move |e| {
                    e.shift(Part::Layer(i), i + 1)
                })
                .disabled(self.busy || layers.get(i + 1).is_none_or(|l| l.locked)),
            )
            .child(
                self.part_action("copy-check", "copyLayer", cx, move |e| {
                    let layers = &mut e.design.studio.layers;
                    layers.insert(i + 1, layers[i].clone());
                    e.select(Part::Layer(i + 1));
                })
                .disabled(self.busy || layers.len() >= Studio::MAX_LAYERS),
            )
            .child(lock)
            .child(self.part_action("trash", "removeLayer", cx, move |e| {
                e.remove(Part::Layer(i))
            }));
        let [shape, texture] = LOOKS
            .iter()
            .find(|(look, ..)| Some(*look) == layer.look)
            .map_or(["", ""], |(_, _, labels)| *labels);
        let third = match layer.look {
            Some(Look::Tracery) => "lead",
            Some(Look::Drape) => "edge",
            Some(Look::FlareWall) => "shimmer",
            Some(Look::Beams | Look::Ink | Look::Molten) => "soft",
            Some(Look::Silk) => "gloss",
            Some(Look::Smoke) => "density",
            Some(Look::Water | Look::Marble | Look::Cells) => "sharpness",
            Some(Look::Contours | Look::WaveLines) => "width",
            Some(Look::LavaRings) => "bands",
            Some(Look::Flame) => "heat",
            Some(Look::Aurora) => "rayStrength",
            Some(Look::Rays) => "origin",
            Some(Look::Glow) => "glowContrast",
            Some(Look::Spots) => "reach",
            Some(Look::Haze) => "hazeLevel",
            Some(Look::Tubes) => "pulse",
            Some(Look::Pass) => "angle",
            Some(Look::LensStreaks) => "glow",
            _ => "",
        };
        let words = layer.look.is_some_and(Look::is_words);
        let scene = layer.kind == Overlay::Scene;
        panel
            .child(
                self.band(e, "layer", tr(cx, "layer"), cx)
                    .child(self.kind_row(e, opens, name.clone(), cx))
                    .child(actions),
            )
            .when(layer.kind != Overlay::Media, |panel| {
                let section = self.band(e, "color", tr(cx, "layerColor"), cx);
                panel.child(if scene {
                    section.child(self.layer_palette(e, layer, i, cx))
                } else {
                    section.child(self.layer_color(layer, i, cx))
                })
            })
            .when(words || !shape.is_empty() || !texture.is_empty(), |panel| {
                panel.child(
                    self.band(e, "look", name, cx)
                        .when(words, |section| {
                            section.child(
                                Textarea::new("motion-layer-text", &e.layer_text)
                                    .rows(4.)
                                    .label(tr(cx, "layerText"))
                                    .disabled(self.busy),
                            )
                        })
                        .when(!shape.is_empty(), |section| {
                            section.child(self.fraction(shape, layer.shape, cx, move |e, v| {
                                e.design.studio.layers[i].shape = v
                            }))
                        })
                        .when(!texture.is_empty(), |section| {
                            section.child(self.fraction(texture, layer.texture, cx, move |e, v| {
                                e.design.studio.layers[i].texture = v
                            }))
                        })
                        .when(!third.is_empty(), |section| {
                            section.child(self.fraction(third, layer.lead, cx, move |e, v| {
                                e.design.studio.layers[i].lead = v
                            }))
                        }),
                )
            })
            .child(
                self.band(e, "mix", tr(cx, "mix"), cx)
                    .child(
                        self.studio_select(
                            "blend",
                            [
                                (Blend::Over, "blendOver"),
                                (Blend::Normal, "blendCover"),
                                (Blend::Add, "additive"),
                                (Blend::Screen, "screen"),
                                (Blend::Multiply, "multiply"),
                                (Blend::Overlay, "blendOverlay"),
                                (Blend::Lighten, "blendLighten"),
                                (Blend::Difference, "blendDifference"),
                                (Blend::Mask, "blendMask"),
                                (Blend::Cut, "blendCut"),
                            ]
                            .map(|(v, k)| SelectOption::new(v, tr(cx, k)))
                            .to_vec(),
                            Some(layer.blend),
                            cx,
                            move |e, v| e.design.studio.layers[i].blend = v,
                        ),
                    )
                    .child(self.fraction("opacity", layer.opacity, cx, move |e, v| {
                        e.design.studio.layers[i].opacity = v
                    }))
                    .child(self.slider(
                        "level",
                        layer.level,
                        (0., 2., 0.01),
                        percent(layer.level),
                        cx,
                        move |e, v| e.design.studio.layers[i].level = v,
                    ))
                    .child(self.slider(
                        "contrast",
                        layer.contrast,
                        (0., 2., 0.01),
                        percent(layer.contrast),
                        cx,
                        move |e, v| e.design.studio.layers[i].contrast = v,
                    )),
            )
            .child(self.distortion(e, layer, i, cx))
            .child(
                self.band(e, "place", tr(cx, "place"), cx)
                    .child(self.slider(
                        "scale",
                        layer.size,
                        (0., 1., 0.005),
                        // The shader doubles a scene for every quarter of this slider.
                        percent(if scene {
                            ((layer.size - 0.5) * 4.).exp2()
                        } else {
                            layer.size
                        }),
                        cx,
                        move |e, v| e.design.studio.layers[i].size = v,
                    ))
                    .child(self.slider(
                        "rotation",
                        layer.rotation,
                        (-180., 180., 1.),
                        format!("{:.0}°", layer.rotation),
                        cx,
                        move |e, v| e.design.studio.layers[i].rotation = v,
                    ))
                    .child(self.slider(
                        "horizontal",
                        layer.x,
                        (0., 1., 0.005),
                        offset(layer.x),
                        cx,
                        move |e, v| e.design.studio.layers[i].x = v,
                    ))
                    .child(self.slider(
                        "vertical",
                        layer.y,
                        (0., 1., 0.005),
                        offset(layer.y),
                        cx,
                        move |e, v| e.design.studio.layers[i].y = v,
                    )),
            )
            .child(
                self.band(e, "motion", tr(cx, "motion"), cx)
                    .child(self.slider(
                        "layerSpeed",
                        // Saved layers can still stand still or run backwards.
                        f32::from(layer.speed.max(1)),
                        (1., 4., 1.),
                        format!("{}×", layer.speed),
                        cx,
                        move |e, v| e.design.studio.layers[i].speed = v.round() as i8,
                    ))
                    .when(layer.kind != Overlay::Media, |section| {
                        section.child(self.slider(
                            "variation",
                            layer.variation,
                            (0., 50., 0.1),
                            format!("{:.1}", layer.variation),
                            cx,
                            move |e, v| e.design.studio.layers[i].variation = v,
                        ))
                    }),
            )
            .child(
                self.band(e, "sound", tr(cx, "sound"), cx)
                    .child(self.fraction("reaction", layer.react, cx, move |e, v| {
                        e.design.studio.layers[i].react = v;
                        if v > 0. {
                            enable_audio(e);
                        }
                    }))
                    .child(
                        Field::new(tr(cx, "reactTo"), self.react_to(layer.react_to, i, cx))
                            .inline()
                            .label_width(label_width(cx)),
                    ),
            )
            .into_any_element()
    }

    fn distortion(
        &self,
        e: &MotionEditor,
        layer: &Layer,
        i: usize,
        cx: &Context<Self>,
    ) -> Disclosure {
        self.band(e, "distort", tr(cx, "distort"), cx)
            .child(
                self.studio_select(
                    "warp",
                    [
                        (LayerWarp::None, "none"),
                        (LayerWarp::Mirror, "mirror"),
                        (LayerWarp::Kaleido, "filterKaleido"),
                        (LayerWarp::Radial, "warpRadial"),
                        (LayerWarp::Tile, "warpTile"),
                        (LayerWarp::Twist, "twist"),
                        (LayerWarp::Wave, "warpWave"),
                        (LayerWarp::Liquify, "warpLiquify"),
                        (LayerWarp::Bulge, "warpBulge"),
                        (LayerWarp::Pixel, "warpPixel"),
                        (LayerWarp::Reed, "reeded"),
                    ]
                    .map(|(v, k)| SelectOption::new(v, tr(cx, k)))
                    .to_vec(),
                    Some(layer.warp),
                    cx,
                    move |e, v| e.design.studio.layers[i].warp = v,
                ),
            )
            .when(layer.warp != LayerWarp::None, |section| {
                section.child(
                    self.fraction("warpAmount", layer.warp_amount, cx, move |e, v| {
                        e.design.studio.layers[i].warp_amount = v
                    }),
                )
            })
            .child(
                self.studio_select(
                    "filter",
                    [
                        (LayerFilter::None, "none"),
                        (LayerFilter::Invert, "filterInvert"),
                        (LayerFilter::Mono, "mono"),
                        (LayerFilter::Hue, "filterHue"),
                        (LayerFilter::Posterize, "filterPosterize"),
                        (LayerFilter::Cutoff, "filterCutoff"),
                        (LayerFilter::Halftone, "halftone"),
                        (LayerFilter::FadeEdges, "filterFade"),
                    ]
                    .map(|(v, k)| SelectOption::new(v, tr(cx, k)))
                    .to_vec(),
                    Some(layer.filter),
                    cx,
                    move |e, v| e.design.studio.layers[i].filter = v,
                ),
            )
            .when(layer.filter != LayerFilter::None, |section| {
                section.child(self.fraction(
                    "filterAmount",
                    layer.filter_amount,
                    cx,
                    move |e, v| e.design.studio.layers[i].filter_amount = v,
                ))
            })
    }

    fn react_to(&self, band: Band, i: usize, cx: &Context<Self>) -> impl IntoElement {
        SegmentedControl::new(
            "layer-band",
            tr(cx, "reactTo"),
            [
                (Band::All, "bandAll"),
                (Band::Bass, "bandBass"),
                (Band::Mids, "bandMids"),
                (Band::Highs, "bandHighs"),
            ]
            .map(|(band, key)| {
                let mut option = SegmentedOption::text(band, tr(cx, key));
                option.disabled = self.busy;
                option
            })
            .into(),
            band,
        )
        .filled()
        .on_change(cx.processor(move |this: &mut Self, band, _, cx| {
            if let Some(e) = &mut this.motion_editor {
                e.design.studio.layers[i].react_to = band;
                e.record_edit(cx);
                cx.notify();
            }
        }))
    }

    /// A layer shares the colors of the background or has its own.
    fn layer_palette(
        &self,
        e: &MotionEditor,
        layer: &Layer,
        i: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let m = cx.theme().metrics;
        let source = SegmentedControl::new(
            "layer-colors",
            tr(cx, "colors"),
            [(false, "backdrop"), (true, "layer")]
                .map(|(own, key)| {
                    let mut option = SegmentedOption::text(own, tr(cx, key));
                    option.disabled = self.busy;
                    option
                })
                .into(),
            layer.palette.is_some(),
        )
        .filled()
        .on_change(cx.processor(move |this: &mut Self, own: bool, _, cx| {
            if let Some(e) = &mut this.motion_editor {
                e.design.studio.layers[i].palette = own.then(|| {
                    presets::color_stops(colors(&e.design).each_ref().map(String::as_str))
                });
                e.record_edit(cx);
                cx.notify();
            }
        }));
        let panel = div().flex().flex_col().gap(m.space_sm).child(
            Field::new(tr(cx, "colors"), source)
                .inline()
                .label_width(label_width(cx)),
        );
        match &layer.palette {
            None => panel.child(color_bar(&colors(&e.design), cx)),
            Some([shadow, _, mid, glow, highlight]) => {
                let palette = [shadow, mid, glow, highlight].map(String::clone);
                panel
                    .child(self.palette_grid(&palette, cx, move |e, colors| {
                        e.design.studio.layers[i].palette = Some(presets::color_stops(colors));
                    }))
                    .child(
                        self.color_wells(&palette.clone(), cx, move |e, stop, color| {
                            let mut palette = palette.clone();
                            palette[stop] = color;
                            e.design.studio.layers[i].palette =
                                Some(presets::color_stops(palette.each_ref().map(String::as_str)));
                        }),
                    )
            }
        }
    }

    fn palette_grid(
        &self,
        current: &[String; 4],
        cx: &Context<Self>,
        choose: impl Fn(&mut MotionEditor, [&'static str; 4]) + 'static,
    ) -> impl IntoElement {
        let theme = *cx.theme();
        let m = theme.metrics;
        let choose = Rc::new(choose);
        div()
            .grid()
            .grid_cols(9)
            .gap(m.space_xs)
            .children(PALETTES.map(|(key, palette)| {
                let choose = choose.clone();
                div()
                    .id(format!("palette-{key}"))
                    .h(m.row_height)
                    .flex()
                    .border_1()
                    .border_color(if *current == palette {
                        theme.colors.selected
                    } else {
                        theme.colors.control_border
                    })
                    .tooltip(tooltip_text(tr(cx, key)))
                    .children(palette.map(|color| div().flex_1().bg(data_color(color))))
                    .when(!self.busy, |swatch| {
                        swatch
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(e) = &mut this.motion_editor {
                                    choose(e, palette);
                                    e.record_edit(cx);
                                    cx.notify();
                                }
                            }))
                    })
            }))
    }

    /// One color picker per stop of a palette.
    fn color_wells(
        &self,
        palette: &[String; 4],
        cx: &Context<Self>,
        change: impl Fn(&mut MotionEditor, usize, String) + 'static,
    ) -> impl IntoElement {
        let theme = *cx.theme();
        let m = theme.metrics;
        let change = Rc::new(change);
        let names = ["colorLow", "colorMid", "glow", "colorHigh"];
        div()
            .flex()
            .gap(m.space_xs)
            .children(names.into_iter().enumerate().map(|(i, key)| {
                let (weak, change) = (cx.weak_entity(), change.clone());
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(m.space_2xs)
                    .child(
                        div().w_full().child(
                            ColorPicker::new(key, tr(cx, key), palette[i].clone())
                                .disabled(self.busy)
                                .close_on_selection()
                                .on_change(move |color, _, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        if let Some(e) = &mut this.motion_editor {
                                            change(e, i, rgb_to_hex(hex_to_rgb(&color), 255));
                                            e.record_edit(cx);
                                            cx.notify();
                                        }
                                    });
                                }),
                        ),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .text_size(m.font_xs)
                            .text_color(theme.colors.text_muted)
                            .child(tr(cx, key)),
                    )
            }))
    }

    fn layer_color(&self, layer: &Layer, i: usize, cx: &Context<Self>) -> Field {
        let weak = cx.weak_entity();
        Field::new(
            tr(cx, "layerColor"),
            ColorPicker::new("layer-color", tr(cx, "layerColor"), layer.color.clone())
                .disabled(self.busy)
                .close_on_selection()
                .on_change(move |color, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if let Some(e) = &mut this.motion_editor {
                            if let Some(layer) = e
                                .design
                                .studio
                                .layers
                                .get_mut(i)
                                .filter(|layer| !layer.locked)
                            {
                                layer.color = rgb_to_hex(hex_to_rgb(&color), 255);
                                e.record_edit(cx);
                                cx.notify();
                            }
                        }
                    });
                }),
        )
        .inline()
        .label_width(label_width(cx))
    }

    fn backdrop_controls(&self, e: &MotionEditor, cx: &Context<Self>) -> AnyElement {
        let m = cx.theme().metrics;
        let s = &e.design.studio;
        let row = || div().flex().flex_wrap().gap(m.space_xs);
        let shared = colors(&e.design);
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
        div()
            .flex()
            .flex_col()
            .child(
                self.band(e, "palette", tr(cx, "colors"), cx)
                    .child(self.palette_grid(&shared, cx, |e, palette| {
                        e.selected_preset = None;
                        set_palette(e, palette);
                    }))
                    .child(self.color_wells(&shared, cx, |e, i, color| {
                        let mut palette = colors(&e.design);
                        palette[i] = color;
                        presets::apply_palette(
                            &mut e.design,
                            palette.each_ref().map(String::as_str),
                        );
                    }))
                    .child(self.palette_tools(e, cx)),
            )
            .child(
                self.band(e, "post", tr(cx, "post"), cx)
                    .children(self.parameters(e, "post", cx)),
            )
            .child(
                self.band(e, "screenSection", tr(cx, "screenSection"), cx)
                    .child(self.export_controls(e, cx)),
            )
            .child(
                self.band(e, "backdropMotion", tr(cx, "motion"), cx)
                    .child(row().children(profile))
                    .children(self.parameters(e, "motion", cx))
                    .child(
                        row().child(self.studio_action("reverse", s.reverse, cx, |e| {
                            e.design.studio.reverse = !e.design.studio.reverse
                        })),
                    ),
            )
            .child(
                self.band(e, "musicEffects", tr(cx, "musicEffects"), cx)
                    .child(self.sound_controls(e, cx)),
            )
            .child(
                self.band(e, "shape", tr(cx, "shape"), cx)
                    .children(self.parameters(e, "shape", cx)),
            )
            .child(
                self.band(e, "lens", tr(cx, "lens"), cx)
                    .children(self.parameters(e, "lens", cx)),
            )
            .when(e.lit_look().is_some(), |panel| {
                panel.child(
                    self.band(e, "lightSection", tr(cx, "lightLayers"), cx)
                        .child(self.light_controls(e, cx)),
                )
            })
            .child(
                self.band(e, "captionSound", tr(cx, "captionSound"), cx)
                    .child(self.caption_controls(e, cx)),
            )
            .child(
                self.band(e, "timer", tr(cx, "timer"), cx)
                    .child(self.timer_controls(e, cx)),
            )
            .into_any_element()
    }

    fn sound_controls(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let m = theme.metrics;
        let s = &e.design.studio;
        let panel = div().flex().flex_col().gap(m.space_sm);
        let bpm = self.studio_select(
            "bpm",
            std::iter::once(SelectOption::new(None, tr(cx, "noPulse")))
                .chain((30..=240).map(|v| SelectOption::new(Some(v), v.to_string())))
                .collect(),
            Some(s.bpm),
            cx,
            |e, v| e.design.studio.bpm = v,
        );
        if s.sensitivity == 0. {
            return panel
                .child(
                    div().flex().child(
                        self.studio_action("soundOn", false, cx, enable_audio)
                            .variant(ButtonVariant::Primary),
                    ),
                )
                .child(bpm);
        }
        let status = if e.audio_test {
            tr(cx, "testOnly")
        } else if e.audio_level > 0 {
            tr(cx, "audioDetected")
        } else if let Some(error) = &e.audio_error {
            error.clone()
        } else {
            tr(cx, "audioSilent")
        };
        panel
            .child(self.audio_source(e, cx))
            .child(
                Field::new(
                    tr(cx, "level"),
                    div()
                        .h(m.space_snug)
                        .w_full()
                        .bg(theme.colors.control_border)
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(f32::from(e.audio_level) / 100.))
                                .bg(theme.colors.accent),
                        ),
                )
                .inline()
                .label_width(label_width(cx)),
            )
            .child(self.slider(
                "audioReaction",
                s.sensitivity,
                // Turning the sound off has its own button.
                (0.01, 1., 0.01),
                percent(s.sensitivity),
                cx,
                |e, v| e.design.studio.sensitivity = v,
            ))
            .child(bpm)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(m.space_xs)
                    .child(self.studio_action("soundOff", false, cx, |e| {
                        e.design.studio.sensitivity = 0.;
                        e.audio_test = false;
                    }))
                    .child(self.studio_action("bassOnly", s.bass_only, cx, |e| {
                        e.design.studio.bass_only = !e.design.studio.bass_only
                    }))
                    .child(self.studio_action("testSound", e.audio_test, cx, |e| {
                        e.audio_test = !e.audio_test
                    })),
            )
            .child(
                div()
                    .text_size(m.font_sm)
                    .text_color(theme.colors.text_muted)
                    .child(status),
            )
    }

    fn caption_controls(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let m = cx.theme().metrics;
        let s = &e.design.studio;
        div()
            .flex()
            .flex_col()
            .gap(m.space_sm)
            .child(
                Field::new(
                    tr(cx, "caption"),
                    TextInput::new("studio-caption", &e.caption)
                        .label(tr(cx, "caption"))
                        .disabled(self.busy),
                )
                .inline()
                .label_width(label_width(cx)),
            )
            .child(self.fraction("captionY", s.caption_height, cx, |e, v| {
                e.design.studio.caption_height = v
            }))
            .child(self.fraction("captionSize", s.caption_size, cx, |e, v| {
                e.design.studio.caption_size = v
            }))
            .child(self.fraction("readability", s.readability, cx, |e, v| {
                e.design.studio.readability = v
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(m.space_xs)
                    .child(self.studio_action("sampleText", e.sample_text, cx, |e| {
                        e.sample_text = !e.sample_text
                    }))
                    .child(
                        self.studio_action("projectSlide", s.project_slide, cx, |e| {
                            e.design.studio.project_slide = !e.design.studio.project_slide;
                            if e.design.studio.project_slide {
                                e.live = true;
                            }
                        }),
                    )
                    .child(self.studio_action("project", s.project, cx, |e| {
                        e.design.studio.project = !e.design.studio.project
                    }))
                    .child(
                        self.studio_action("endOnly", s.end_only, cx, |e| {
                            e.design.studio.end_only = !e.design.studio.end_only
                        })
                        .disabled(self.busy || s.timer.is_none()),
                    ),
            )
    }

    fn light_controls(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let m = cx.theme().metrics;
        let s = &e.design.studio;
        let light = s.light.unwrap_or([0.24, 0.18]);
        let ball = s.subject.unwrap_or([0.5, 0.38]);
        div()
            .flex()
            .flex_col()
            .gap(m.space_sm)
            .child(self.fraction("lightX", light[0], cx, |e, v| {
                e.design.studio.light.get_or_insert([0.24, 0.18])[0] = v
            }))
            .child(self.fraction("lightY", light[1], cx, |e, v| {
                e.design.studio.light.get_or_insert([0.24, 0.18])[1] = v
            }))
            .when(e.lit_look() == Some(Look::Disco), |panel| {
                panel
                    .child(self.fraction("ballX", ball[0], cx, |e, v| {
                        e.design.studio.subject.get_or_insert([0.5, 0.38])[0] = v
                    }))
                    .child(self.fraction("ballY", ball[1], cx, |e, v| {
                        e.design.studio.subject.get_or_insert([0.5, 0.38])[1] = v
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(m.space_xs)
                            .child(self.studio_action("moveBall", e.target_ball, cx, |e| {
                                e.target_ball = !e.target_ball
                            }))
                            .child(self.studio_action(
                                "reflectionsOnly",
                                s.reflections_only,
                                cx,
                                |e| {
                                    e.design.studio.reflections_only =
                                        !e.design.studio.reflections_only
                                },
                            )),
                    )
            })
    }
}
