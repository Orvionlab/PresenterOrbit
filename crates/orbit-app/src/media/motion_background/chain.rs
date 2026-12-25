use super::studio::{colors, enable_audio, tr};
use super::*;
use orbit_host::motion_background::presets::{Piece, CATALOG};
use orbit_host::motion_background::Filter;
use orbit_ui::controls::{data_color, Popover};
use orbit_ui::icons::icon;

/// Layers of older designs and filters come first in the tiles, then everything the pickers offer.
const LAYER_TILES: usize = 9;
const FIRST_PIECE: usize = LAYER_TILES + Studio::MAX_FILTERS;
const TILE_SIZE: FrameSize = FrameSize {
    width: 192,
    height: 108,
};
const VIDEO: &str = "videoLayers";

/// The part of the background that the inspector shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Layer(usize),
    Filter(usize),
    Colors,
    Backdrop,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Picker {
    pub filters: bool,
    pub replace: Option<usize>,
}

/// A thumbnail with the design it shows.
pub(super) struct Tile {
    view: Entity<FrameView>,
    painted: Option<Design>,
}

#[derive(Clone)]
struct PartDrag {
    part: Part,
    title: String,
}

type Choice = std::rc::Rc<dyn Fn(&mut MotionEditor, &gpui::App)>;

/// The size of a tile in the strip.
fn tile_size(cx: &gpui::App) -> (gpui::Pixels, gpui::Pixels) {
    let width = cx.theme().metrics.space_lg * 6.5;
    (width, width * 9. / 16.)
}

fn pieces() -> impl Iterator<Item = Piece> {
    CATALOG
        .iter()
        .flat_map(|(_, pieces)| pieces.iter().copied())
}

pub(super) fn tiles(cx: &mut Context<MediaBin>) -> Vec<Tile> {
    (0..FIRST_PIECE + pieces().count() + FINISHES.len())
        .map(|_| Tile {
            view: cx.new(|cx| FrameView::new(|_, _| {}, cx)),
            painted: None,
        })
        .collect()
}

pub(super) fn filter_key(filter: &Filter) -> &'static str {
    FINISHES
        .iter()
        .find(|(kind, _)| *kind == filter.kind)
        .map_or("filters", |(_, key)| key)
}

fn piece_layer(piece: Piece, design: &Design, cx: &gpui::App) -> Layer {
    let mut layer = piece.layer(design);
    if layer.look.is_some_and(Look::is_words) {
        layer.text = Some(tr(cx, "layerTextDefault"));
    }
    layer
}

impl MotionEditor {
    pub(super) fn part(&self) -> Part {
        let studio = &self.design.studio;
        let last = |index: usize, count: usize| count.checked_sub(1).map(|last| index.min(last));
        match self.part {
            Part::Layer(i) => last(i, studio.layers.len()).map_or(Part::Colors, Part::Layer),
            Part::Filter(i) => last(i, studio.filters.len()).map_or(Part::Colors, Part::Filter),
            part => part,
        }
    }

    pub(super) fn select(&mut self, part: Part) {
        self.part = part;
    }

    /// The words of the selected layer.
    pub(super) fn selected_text(&self) -> Option<&str> {
        let Part::Layer(i) = self.part() else {
            return None;
        };
        self.design.studio.layers[i].text.as_deref()
    }

    /// The scene whose light the operator can move: the selected one, or else the first that has one.
    pub(super) fn lit_look(&self) -> Option<Look> {
        let layers = &self.design.studio.layers;
        let selected = match self.part() {
            Part::Layer(i) => layers.get(i),
            _ => None,
        };
        selected
            .into_iter()
            .chain(layers)
            .filter(|layer| layer.visible)
            .filter_map(|layer| layer.look)
            .find(|look| {
                matches!(
                    look,
                    Look::Disco | Look::Velvet | Look::Window | Look::Cathedral
                )
            })
    }

    pub(super) fn shift(&mut self, from: Part, to: usize) {
        fn shift<T>(parts: &mut Vec<T>, from: usize, to: usize) -> bool {
            let possible = from < parts.len() && to < parts.len() && from != to;
            if possible {
                let part = parts.remove(from);
                parts.insert(to, part);
            }
            possible
        }
        let studio = &mut self.design.studio;
        match from {
            Part::Layer(from) => {
                let held = |layer: &Layer| layer.locked;
                let range = from.min(to)..=from.max(to);
                if !studio.layers.get(range).is_none_or(|l| l.iter().any(held))
                    && shift(&mut studio.layers, from, to)
                {
                    self.part = Part::Layer(to);
                }
            }
            Part::Filter(from) if shift(&mut studio.filters, from, to) => {
                self.part = Part::Filter(to);
            }
            _ => {}
        }
    }

    /// Removes a layer or filter and keeps the selection on the part it was on.
    pub(super) fn remove(&mut self, part: Part) {
        let studio = &mut self.design.studio;
        match (part, &mut self.part) {
            (Part::Layer(i), Part::Layer(at)) | (Part::Filter(i), Part::Filter(at)) if i < *at => {
                *at -= 1;
            }
            _ => {}
        }
        match part {
            Part::Layer(i) => drop(studio.layers.remove(i)),
            Part::Filter(i) => {
                studio.filters.remove(i);
            }
            Part::Colors | Part::Backdrop => {}
        }
    }

    fn place_layer(&mut self, mut layer: Layer, replace: Option<usize>) {
        let layers = &mut self.design.studio.layers;
        if let Some(i) = replace {
            let Some(old) = layers.get_mut(i).filter(|old| !old.locked) else {
                return;
            };
            layer.blend = old.blend;
            layer.palette = old.palette.take();
            layer.visible = old.visible;
            *old = layer;
            self.part = Part::Layer(i);
        } else if layers.len() < Studio::MAX_LAYERS {
            // Scenes fill the frame, so a second one lightens the first instead of hiding it.
            if layer.kind == Overlay::Scene && !layers.is_empty() {
                layer.blend = Blend::Screen;
            }
            layers.push(layer);
            self.part = Part::Layer(self.design.studio.layers.len() - 1);
        }
    }

    fn place_filter(&mut self, filter: Filter, replace: Option<usize>) {
        let filters = &mut self.design.studio.filters;
        if let Some(i) = replace {
            if let Some(old) = filters.get_mut(i) {
                *old = filter;
                self.part = Part::Filter(i);
            }
        } else if filters.len() < Studio::MAX_FILTERS {
            filters.push(filter);
            self.part = Part::Filter(self.design.studio.filters.len() - 1);
        }
    }

    /// The thumbnails on screen whose picture is out of date. A live input has no still picture.
    fn outdated_tiles(&self, inputs: &[Value], cx: &gpui::App) -> Vec<(usize, Design)> {
        let design = self.design(cx);
        let with = |base: &Design, layers: Vec<Layer>, filters: Vec<Filter>| Design {
            studio: Studio {
                layers,
                filters,
                light: design.studio.light,
                subject: design.studio.subject,
                reflections_only: design.studio.reflections_only,
                sensitivity: 0.8,
                ..Studio::default()
            },
            ..base.clone()
        };
        let still: Vec<Layer> = design
            .studio
            .layers
            .iter()
            .filter(|layer| !is_input(layer, inputs))
            .cloned()
            .collect();
        let mut wanted = Vec::new();
        for (i, layer) in design.studio.layers.iter().enumerate() {
            if !is_input(layer, inputs) {
                let layer = Layer {
                    visible: true,
                    opacity: 1.,
                    blend: Blend::Normal,
                    ..layer.clone()
                };
                wanted.push((i, with(&design, vec![layer], vec![])));
            }
        }
        for i in 0..design.studio.filters.len() {
            let mut filters = design.studio.filters[..=i].to_vec();
            filters[i].visible = true;
            wanted.push((LAYER_TILES + i, with(&design, still.clone(), filters)));
        }
        if let Some(picker) = self.picker {
            let mut sample = Design::preset(Look::Empty);
            presets::apply_palette(&mut sample, colors(&design).each_ref().map(String::as_str));
            if picker.filters {
                let scene = |look| Layer {
                    blend: Blend::Screen,
                    ..Layer::scene(look)
                };
                let first = FIRST_PIECE + pieces().count();
                wanted.extend(FINISHES.iter().enumerate().map(|(i, (kind, _))| {
                    let layers = vec![scene(Look::Beams), scene(Look::Glow)];
                    (first + i, with(&sample, layers, vec![Filter::new(*kind)]))
                }));
            } else {
                let shown = CATALOG.iter().find(|(key, _)| *key == self.category);
                let shown = pieces()
                    .enumerate()
                    .filter(|(_, piece)| shown.is_some_and(|(_, pieces)| pieces.contains(piece)));
                wanted.extend(shown.map(|(i, piece)| {
                    let mut layers = vec![piece_layer(piece, &sample, cx)];
                    if piece == Piece::Effect(Overlay::Shade) {
                        layers.insert(0, Layer::scene(Look::Wave));
                    }
                    (FIRST_PIECE + i, with(&sample, layers, vec![]))
                }));
            }
        }
        wanted.retain(|(i, design)| {
            self.tiles
                .get(*i)
                .is_some_and(|tile| tile.painted.as_ref() != Some(design))
        });
        wanted
    }
}

/// The live video sources of the workspace.
pub(super) fn video_inputs(workspace: &crate::state::workspace::Workspace) -> &[Value] {
    workspace["videoInputs"]
        .as_array()
        .map_or(&[], Vec::as_slice)
}

fn is_input(layer: &Layer, inputs: &[Value]) -> bool {
    layer
        .media_id
        .as_deref()
        .is_some_and(|id| inputs.iter().any(|input| input["id"] == id))
}

impl MediaBin {
    pub(super) fn paint_tiles(&self, preview: Entity<FrameView>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Ok(Some(work)) = this.update(cx, |this, cx| {
                let editor = this
                    .motion_editor
                    .as_ref()
                    .filter(|editor| editor.preview == preview)?;
                if this.busy {
                    return Some(Vec::new());
                }
                Some(
                    editor
                        .outdated_tiles(video_inputs(&this.source), cx)
                        .into_iter()
                        .take(6)
                        .map(|(i, design)| {
                            let media = design.studio.sources(&this.media, &[]);
                            (i, design, media)
                        })
                        .collect::<Vec<_>>(),
                )
            }) {
                let idle = work.is_empty();
                if !idle {
                    let painted = cx
                        .background_spawn(async move {
                            work.into_iter()
                                .map(|(i, design, media)| {
                                    let FrameSize { width, height } = TILE_SIZE;
                                    let image =
                                        Renderer::with_media(&design, width, height, &media, true)
                                            .and_then(|r| thumbnail_frame(&r, TILE_SIZE, 0.18));
                                    (i, design, image)
                                })
                                .collect::<Vec<_>>()
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        let Some(editor) = this
                            .motion_editor
                            .as_mut()
                            .filter(|editor| editor.preview == preview)
                        else {
                            return;
                        };
                        for (i, design, image) in painted {
                            editor.tiles[i].painted = Some(design);
                            match image {
                                Ok(image) => editor.tiles[i].view.update(cx, |frame, cx| {
                                    frame.set_source(Some(TILE_SIZE), cx);
                                    frame.set_image(image, cx);
                                }),
                                Err(error) => {
                                    editor.error = error;
                                    cx.notify();
                                }
                            }
                        }
                    });
                }
                cx.background_executor()
                    .timer(Duration::from_millis(if idle { 150 } else { 8 }))
                    .await;
            }
        })
        .detach();
    }

    pub(super) fn layer_name(&self, layer: &Layer, cx: &gpui::App) -> String {
        if let Some(id) = layer.media_id.as_deref() {
            return self
                .media
                .iter()
                .chain(video_inputs(&self.source))
                .find(|item| item["id"] == id)
                .map_or_else(
                    || tr(cx, "missingMedia"),
                    |item| super::super::text(item, "title").to_owned(),
                );
        }
        let piece = layer.look.map_or(Piece::Effect(layer.kind), Piece::Scene);
        tr(cx, piece.key())
    }

    /// The layers, filters, colors and output size of the background, in the order they are applied.
    pub(super) fn chain_strip(&self, e: &MotionEditor, cx: &Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let m = theme.metrics;
        let studio = &e.design.studio;
        let sign = |name: &str| {
            div().h(tile_size(cx).1).flex().items_center().child(
                icon(name)
                    .size(m.space_lg)
                    .text_color(theme.colors.text_muted),
            )
        };
        let group = |key: &str, parts: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(m.space_2xs)
                .child(div().flex().flex_1().gap(m.space_sm).children(parts))
                .child(
                    div()
                        .text_center()
                        .text_size(m.font_xs)
                        .text_color(theme.colors.text_muted)
                        .child(tr(cx, key)),
                )
        };
        let mut layers = Vec::new();
        for (i, layer) in studio.layers.iter().enumerate() {
            if i > 0 {
                layers.push(sign("plus").into_any_element());
            }
            let picture = if is_input(layer, video_inputs(&self.source)) {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.colors.control_bg)
                    .child(
                        icon("video")
                            .size(m.font_lg)
                            .text_color(theme.colors.text_muted),
                    )
                    .into_any_element()
            } else {
                e.tiles[i].view.clone().into_any_element()
            };
            layers.push(self.chain_tile(
                e,
                Part::Layer(i),
                self.layer_name(layer, cx),
                picture,
                cx,
            ));
        }
        if studio.layers.len() < Studio::MAX_LAYERS {
            layers.push(self.add_part(e, false, cx));
        }
        let mut filters: Vec<_> = studio
            .filters
            .iter()
            .enumerate()
            .map(|(i, filter)| {
                let picture = e.tiles[LAYER_TILES + i].view.clone().into_any_element();
                let name = tr(cx, filter_key(filter));
                self.chain_tile(e, Part::Filter(i), name, picture, cx)
            })
            .collect();
        if filters.len() < Studio::MAX_FILTERS {
            filters.push(self.add_part(e, true, cx));
        }
        let swatches = div()
            .size_full()
            .flex()
            .children(colors(&e.design).map(|color| div().flex_1().bg(data_color(&color))));
        let (width, height) = e.style.resolution.dimensions();
        let size = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.colors.control_bg)
            .text_size(m.font_sm)
            .text_color(theme.colors.text)
            .child(format!("{width} × {height}"));
        let seconds = cx.global::<Translator>().format(
            "media.orbitContent.backdropSeconds",
            &[(
                "seconds",
                &format!("{:.0}", studio::duration(&e.design(cx))),
            )],
        );
        let palette = tr(cx, "palette");
        div()
            .debug_selector(|| "motion-chain".into())
            .relative()
            .max_w_full()
            .min_w_0()
            .rounded(m.radius_sm)
            .border_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.control_bg)
            .child(
                div()
                    .id("motion-chain")
                    .role(gpui::Role::Group)
                    .aria_label(tr(cx, "chain"))
                    .overflow_x_scroll()
                    .track_scroll(&e.chain_scroll)
                    .px(m.space_md)
                    .pt(m.space_md)
                    .pb(if e.chain_scroll.max_offset().x > gpui::px(0.) {
                        m.space_sm + m.scrollbar_width()
                    } else {
                        m.space_sm
                    })
                    .flex()
                    .gap(m.space_md)
                    .child(group("layers", layers))
                    .child(sign("arrow-right"))
                    .child(group("filters", filters))
                    .child(sign("arrow-right"))
                    .child(group(
                        "colors",
                        vec![self.chain_tile(
                            e,
                            Part::Colors,
                            palette,
                            swatches.into_any_element(),
                            cx,
                        )],
                    ))
                    .child(group(
                        "backdrop",
                        vec![self.chain_tile(
                            e,
                            Part::Backdrop,
                            seconds,
                            size.into_any_element(),
                            cx,
                        )],
                    )),
            )
            .child(Scrollbar::horizontal(
                "motion-chain-scroll",
                &e.chain_scroll,
            ))
    }

    fn chain_tile(
        &self,
        e: &MotionEditor,
        part: Part,
        name: String,
        picture: AnyElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let m = theme.metrics;
        let selected = e.part() == part;
        let studio = &e.design.studio;
        let (visible, palette) = match part {
            Part::Layer(i) => (studio.layers[i].visible, studio.layers[i].palette.as_ref()),
            Part::Filter(i) => (studio.filters[i].visible, None),
            Part::Colors | Part::Backdrop => (true, None),
        };
        let choose = move |this: &mut Self, cx: &mut Context<Self>| {
            if let Some(e) = &mut this.motion_editor {
                e.select(part);
                cx.notify();
            }
        };
        let movable = match part {
            Part::Layer(i) => !e.design.studio.layers[i].locked,
            Part::Filter(_) => true,
            Part::Colors | Part::Backdrop => false,
        } && !self.busy;
        let (kind, to) = match part {
            Part::Layer(i) => ("layer", i),
            Part::Filter(i) => ("filter", i),
            Part::Colors => ("colors", 0),
            Part::Backdrop => ("backdrop", 0),
        };
        let accepts = move |drag: &PartDrag| {
            std::mem::discriminant(&drag.part) == std::mem::discriminant(&part)
        };
        let id = format!("motion-{kind}-{to}");
        div()
            .id(format!("{id}-tile"))
            .group("motion-tile")
            .debug_selector({
                let id = id.clone();
                move || id
            })
            .w(tile_size(cx).0)
            .flex_none()
            .flex()
            .flex_col()
            .when(movable, |tile| {
                let title = name.clone();
                tile.drag_over::<PartDrag>(move |style, drag, _, cx| {
                    if accepts(drag) {
                        style.bg(cx.theme().colors.accent_soft)
                    } else {
                        style
                    }
                })
                .on_drop::<PartDrag>(cx.listener(move |this, drag: &PartDrag, _, cx| {
                    if let Some(e) = this
                        .motion_editor
                        .as_mut()
                        .filter(|_| accepts(drag) && !this.busy)
                    {
                        e.shift(drag.part, to);
                        e.record_edit(cx);
                        cx.notify();
                    }
                }))
                .on_drag(PartDrag { part, title }, |drag, _, _, cx| {
                    cx.new(|_| super::super::tree::DragLabel(drag.title.clone()))
                })
            })
            .child(
                div()
                    .id(format!("{id}-picture"))
                    .h(tile_size(cx).1)
                    .rounded(m.radius_sm)
                    .relative()
                    .overflow_hidden()
                    .border_1()
                    .border_color(if selected {
                        theme.colors.selected
                    } else {
                        theme.colors.border_soft
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| choose(this, cx)))
                    .child(
                        div()
                            .size_full()
                            .when(!visible, |picture| picture.opacity(0.3))
                            .child(picture),
                    )
                    .when(!visible, |tile| {
                        tile.child(
                            div().absolute().top(m.space_2xs).left(m.space_2xs).child(
                                icon("eye-off")
                                    .size(m.font_lg)
                                    .text_color(theme.colors.text_strong),
                            ),
                        )
                    })
                    .children(palette.map(|palette| {
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .h(m.space_xs)
                            .flex()
                            .children(
                                palette
                                    .iter()
                                    .enumerate()
                                    .filter(|(stop, _)| *stop != 1)
                                    .map(|(_, color)| div().flex_1().bg(data_color(color))),
                            )
                    }))
                    .when(movable, |tile| {
                        tile.child(
                            div()
                                .absolute()
                                .top(m.space_2xs)
                                .right(m.space_2xs)
                                .invisible()
                                // Otherwise the press also selects or drags the tile.
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .group_hover("motion-tile", |style| style.visible())
                                .rounded(m.radius_sm)
                                .bg(theme.colors.popover_bg)
                                .child(
                                    IconButton::new(
                                        format!("{id}-remove"),
                                        "x",
                                        tr(cx, "removeLayer"),
                                    )
                                    .inline()
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if let Some(e) = &mut this.motion_editor {
                                                e.remove(part);
                                                e.record_edit(cx);
                                                cx.notify();
                                            }
                                        },
                                    )),
                                ),
                        )
                    }),
            )
            .child(
                ActionButton::new(id, name)
                    .compact()
                    .variant(ButtonVariant::Ghost)
                    .selected(selected)
                    .on_click(cx.listener(move |this, _, _, cx| choose(this, cx))),
            )
            .into_any_element()
    }

    pub(super) fn toggle_picker(
        &self,
        opens: Picker,
        cx: &Context<Self>,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static {
        let weak = cx.weak_entity();
        move |_, window, cx| {
            let _ = weak.update(cx, |this, cx| {
                if let Some(e) = &mut this.motion_editor {
                    e.picker = (e.picker != Some(opens)).then_some(opens);
                    if e.picker.is_some() {
                        window.focus(&e.picker_focus, cx);
                    }
                    cx.notify();
                }
            });
        }
    }

    pub(super) fn picker_popover(
        &self,
        id: &'static str,
        trigger: impl IntoElement,
        opens: Picker,
        e: &MotionEditor,
        cx: &Context<Self>,
    ) -> Popover {
        let open = e.picker == Some(opens);
        let popover = Popover::new(id, trigger)
            .anchor(if opens.replace.is_some() {
                gpui::Anchor::TopRight
            } else {
                gpui::Anchor::TopLeft
            })
            .on_dismiss(cx.processor(move |this: &mut Self, (), _, cx| {
                if let Some(e) = &mut this.motion_editor {
                    e.picker = None;
                    cx.notify();
                }
            }));
        if open {
            popover.content(self.picker_panel(e, opens, cx))
        } else {
            popover
        }
    }

    fn add_part(&self, e: &MotionEditor, filters: bool, cx: &Context<Self>) -> AnyElement {
        let (id, key) = if filters {
            ("motion-add-filter", "addFilter")
        } else {
            ("motion-add-layer", "addLayer")
        };
        let opens = Picker {
            filters,
            replace: None,
        };
        let (width, height) = tile_size(cx);
        let trigger = IconButton::new(key, "plus", tr(cx, key))
            .tile(width, height)
            .selected(e.picker == Some(opens))
            .disabled(self.busy)
            .on_click(self.toggle_picker(opens, cx));
        self.picker_popover(id, trigger, opens, e, cx)
            .into_any_element()
    }

    fn picker_panel(&self, e: &MotionEditor, picker: Picker, cx: &Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let m = theme.metrics;
        let card = |tile: usize, key: &'static str, choose: Choice| {
            let press = choose.clone();
            let apply = |choose: Choice| {
                cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                    if let Some(e) = &mut this.motion_editor {
                        e.picker = None;
                        choose(e, cx);
                        e.record_edit(cx);
                        cx.notify();
                    }
                })
            };
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .id(format!("pick-{key}-picture"))
                        .h(m.space_lg * 4.5)
                        .rounded(m.radius_sm)
                        .overflow_hidden()
                        .cursor_pointer()
                        .on_click(apply(press))
                        .child(e.tiles[tile].view.clone()),
                )
                .child(
                    ActionButton::new(format!("pick-{key}"), tr(cx, key))
                        .compact()
                        .variant(ButtonVariant::Ghost)
                        .on_click(apply(choose)),
                )
        };
        let cards: Vec<_> = if picker.filters {
            let first = FIRST_PIECE + pieces().count();
            FINISHES
                .iter()
                .enumerate()
                .map(|(i, (kind, key))| {
                    card(
                        first + i,
                        key,
                        std::rc::Rc::new(move |e, _| {
                            e.place_filter(Filter::new(*kind), picker.replace)
                        }),
                    )
                })
                .collect()
        } else {
            let shown = CATALOG.iter().find(|(key, _)| *key == e.category);
            pieces()
                .enumerate()
                .filter(|(_, piece)| shown.is_some_and(|(_, pieces)| pieces.contains(piece)))
                .map(|(i, piece)| {
                    card(
                        FIRST_PIECE + i,
                        piece.key(),
                        std::rc::Rc::new(move |e, cx| {
                            e.place_layer(piece_layer(piece, &e.design, cx), picker.replace);
                            if piece.hears_sound() {
                                enable_audio(e);
                            }
                        }),
                    )
                })
                .collect()
        };
        let categories = CATALOG
            .iter()
            .map(|(key, _)| *key)
            .chain([VIDEO])
            .map(|key| TabItem::new(key, tr(cx, key)))
            .collect();
        div()
            .debug_selector(|| "motion-picker".into())
            .track_focus(&e.picker_focus)
            .w(m.space_lg * 44.)
            .flex()
            .flex_col()
            .border_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.popover_bg)
            .shadow(theme.shadow_soft())
            .when(!picker.filters, |panel| {
                panel.child(
                    TabList::new(
                        "motion-categories",
                        tr(cx, "layers"),
                        categories,
                        e.category,
                    )
                    .on_change(cx.processor(
                        |this: &mut Self, category, _, cx| {
                            if let Some(e) = &mut this.motion_editor {
                                e.category = category;
                                e.picker_scroll.set_offset(Default::default());
                                cx.notify();
                            }
                        },
                    )),
                )
            })
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("motion-picker-list")
                            .max_h(m.space_lg * 32.)
                            .overflow_y_scroll()
                            .track_scroll(&e.picker_scroll)
                            .p(m.panel_padding)
                            .pr(m.panel_padding + m.scrollbar_width())
                            .map(|list| {
                                if !picker.filters && e.category == VIDEO {
                                    list.child(self.video_sources(e, picker.replace, cx))
                                } else {
                                    list.child(
                                        div().grid().grid_cols(5).gap(m.space_sm).children(cards),
                                    )
                                }
                            }),
                    )
                    .child(Scrollbar::vertical(
                        "motion-picker-scroll",
                        &e.picker_scroll,
                    )),
            )
            .into_any_element()
    }

    /// Media files and live inputs that can become a layer.
    fn video_sources(
        &self,
        e: &MotionEditor,
        replace: Option<usize>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let option = |item: &Value| {
            Some(SelectOption::new(
                item["id"].as_str()?.to_owned(),
                super::super::text(item, "title").to_owned(),
            ))
        };
        let media = self
            .media
            .iter()
            .filter(|item| {
                matches!(item["type"].as_str(), Some("image" | "video"))
                    && item["missing"] != true
                    && item["id"].as_str() != e.id.as_deref()
            })
            .filter_map(option)
            .collect();
        let inputs = video_inputs(&self.source)
            .iter()
            .filter_map(option)
            .collect();
        let place = move |e: &mut MotionEditor, id: String| {
            let mut layer = Layer::new(Overlay::Media, e.design.light_color.clone());
            layer.media_id = Some(id);
            layer.size = 0.5;
            layer.opacity = 1.;
            e.picker = None;
            e.place_layer(layer, replace);
        };
        div()
            .flex()
            .flex_col()
            .gap(cx.theme().metrics.space_sm)
            .child(self.studio_select("addMediaLayer", media, None, cx, place))
            .child(
                self.studio_select("videoInputLayer", inputs, None, cx, move |e, id| {
                    place(e, id);
                    e.live = true;
                }),
            )
    }
}
