//! The editor sidebar's slide thumbnails and object rows, with drag reordering, and the object
//! context menu.
use super::{content_document::DocumentKind, editing, geometry, view::SlideCanvas};
use crate::output::preview::{Frames, Preview, Source};
use gpui::{
    canvas, div, prelude::*, px, AnyElement, Bounds, Context, Div, Entity, FocusHandle,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, SharedString, Stateful,
    Subscription, Window,
};
use orbit_ui::{
    controls::{
        input_state, list_row, ContextMenu, IconButton, InputEvent, InputState, MenuEntry,
        MenuItem, PanelHeader, Scrollbar, TextInput,
    },
    icon, ActiveTheme, FrameSize, Translator,
};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::{hash_map::DefaultHasher, HashMap, HashSet},
    hash::{Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Lane {
    Slides,
    Objects,
}

/// Label, action, and fixed shortcut of the text style items in the slide menus.
pub(super) const TEXT_STYLE_ACTIONS: [(&str, &str, &str); 2] = [
    ("cue.menu.copyTextStyle", "copy-style", "Alt+Shift+C"),
    ("cue.menu.pasteTextStyle", "paste-style", "Alt+Shift+V"),
];

struct Drag {
    lane: Lane,
    source: usize,
    theme_slide: Option<String>,
    gap: usize,
    dragging: bool,
    start: Point<Pixels>,
}

struct ObjectRename {
    layer_id: String,
    input: Entity<InputState>,
    _subscription: Subscription,
}

struct SlideRename {
    id: String,
    title: SharedString,
    input: Entity<InputState>,
    _subscription: Subscription,
}

type Tiles = Rc<RefCell<HashMap<(Lane, usize), Bounds<Pixels>>>>;
/// The content and live state a thumbnail was made from.
type ThumbGeneration = (
    u64,
    u64,
    Option<u64>,
    Option<*const Value>,
    Value,
    Option<OpenSlide>,
);
/// The slide on the canvas, which may be ahead of the workspace, and its linked file texts.
type OpenSlide = (Arc<Value>, Arc<Value>);
/// A thumbnail's generation, its preview, and the slide's aspect ratio.
type Thumb = (ThumbGeneration, Entity<Preview>, f32);

#[derive(Default)]
pub struct Rows {
    frames: Frames,
    thumbs: HashMap<String, Thumb>,
    shape_thumbs: HashMap<String, Entity<Preview>>,
    tiles: Tiles,
    drag: Option<Drag>,
    suppress_click: bool,
    menu: Option<(Point<Pixels>, usize)>,
    object_rename: Option<ObjectRename>,
    slide_menu: Option<(Point<Pixels>, String)>,
    slide_rename: Option<SlideRename>,
    /// The copied prop, mask or stage layout, with its kind and workspace.
    pub(super) document_clipboard: Option<(DocumentKind, String, Value)>,
    pub(super) list_focus: Option<FocusHandle>,
    collapsed: HashSet<String>,
    pub(super) slide_selection: HashSet<String>,
    pub(super) slide_anchor: String,
    pub(super) slide_focus: Option<FocusHandle>,
    objects_fraction: Option<f32>,
    objects_scroll: gpui::ScrollHandle,
    pub(super) objects_resize: Option<(f32, f32, f32)>,
}
impl Rows {
    pub fn open_menu(&mut self, position: Point<Pixels>, index: usize) {
        self.menu = Some((position, index));
    }
    pub fn reset(&mut self) {
        self.drag = None;
        self.menu = None;
        self.object_rename = None;
        self.slide_menu = None;
        self.slide_rename = None;
        self.objects_resize = None;
    }
}

pub(super) fn scrollable_document_list(
    id: &'static str,
    list: impl IntoElement,
    window: &mut Window,
    cx: &mut Context<SlideCanvas>,
) -> Div {
    let scroll = window.use_keyed_state(id, cx, |_, _| gpui::ScrollHandle::new());
    let scroll = scroll.read(cx);
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .pr(cx.theme().metrics.scrollbar_width())
                .child(list),
        )
        .child(Scrollbar::vertical(id, scroll))
}

/// The drop gap (a display index, `count` for the end) to the final display index of the moved row.
fn drop_index(source: usize, gap: usize) -> usize {
    gap - usize::from(source < gap)
}

/// Moves the row at `from` to `to`.
pub(super) fn moved<T>(rows: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from >= rows.len() || to >= rows.len() || from == to {
        return false;
    }
    let row = rows.remove(from);
    rows.insert(to, row);
    true
}

#[derive(Clone)]
pub(super) struct ThemeSlideMove {
    pub slide: String,
    pub anchor: String,
    pub before: bool,
}

impl ThemeSlideMove {
    pub fn apply<T>(
        &self,
        slides: &mut Vec<T>,
        id: impl Fn(&T) -> Option<&str>,
    ) -> Result<(), &'static str> {
        let from = slides
            .iter()
            .position(|slide| id(slide) == Some(self.slide.as_str()))
            .ok_or("The moved theme slide was removed.")?;
        let anchor = slides
            .iter()
            .position(|slide| id(slide) == Some(self.anchor.as_str()))
            .ok_or("The destination theme slide was removed.")?;
        let to = anchor + usize::from(!self.before) - usize::from(from < anchor);
        moved(slides, from, to);
        Ok(())
    }
}

/// Contiguous runs of slides that share a group, as `(group, first index, end index)`.
fn group_runs(groups: &[String]) -> Vec<(&str, usize, usize)> {
    let mut runs: Vec<(&str, usize, usize)> = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        match runs.last_mut() {
            Some(run) if run.0 == group => run.2 = index + 1,
            _ => runs.push((group, index, index + 1)),
        }
    }
    runs
}

fn type_icon(layer: &Value) -> &'static str {
    match (layer["type"].as_str(), layer["fillType"].as_str()) {
        (Some("Text"), _) => "letter-t",
        (_, Some("media")) => "polaroid",
        (_, Some("video-input" | "ndi")) => "video",
        (_, Some("web")) => "world",
        _ => "stack-front",
    }
}

fn shape_thumbnail_id(layer: &Value) -> Option<&str> {
    let shape = layer["type"]
        .as_str()
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("shape"));
    layer["id"]
        .as_str()
        .filter(|_| shape && type_icon(layer) == "stack-front")
}

impl SlideCanvas {
    pub(super) fn sidebar_panels(
        &mut self,
        upper: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *cx.theme();
        let fraction = self.editor.rows.objects_fraction.unwrap_or(0.28);
        let area = Rc::new(RefCell::new(Bounds::<Pixels>::default()));
        let measured = area.clone();
        let owner = cx.entity();
        let tracking = canvas(
            move |bounds, _, _| *measured.borrow_mut() = bounds,
            move |_, _, window, cx| {
                if owner.read(cx).editor.rows.objects_resize.is_none() {
                    return;
                }
                let moving = owner.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        moving.update(cx, |view, cx| {
                            if let Some((start, fraction, height)) = view.editor.rows.objects_resize
                            {
                                let minimum = (f32::from(
                                    cx.theme().metrics.header_height
                                        + cx.theme().metrics.row_height,
                                ) / height)
                                    .min(0.5);
                                view.editor.rows.objects_fraction = Some(
                                    (fraction + (start - f32::from(event.position.y)) / height)
                                        .clamp(minimum, 1. - minimum),
                                );
                                cx.notify();
                                cx.stop_propagation();
                            }
                        });
                    }
                });
                let releasing = owner.clone();
                window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
                    if phase.capture() && event.button == MouseButton::Left {
                        releasing.update(cx, |view, cx| {
                            if view.editor.rows.objects_resize.take().is_some() {
                                cx.notify();
                                cx.stop_propagation();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full();
        div()
            .id("editor-sidebar-panels")
            .debug_selector(|| "editor-sidebar-panels".to_string())
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(div().flex_1().min_h_0().flex().flex_col().child(upper))
            .child(
                div()
                    .id("editor-objects-panel")
                    .debug_selector(|| "editor-objects-panel".to_string())
                    .h(gpui::relative(fraction))
                    .flex_none()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        orbit_ui::controls::resize_handle(
                            "editor-objects-divider",
                            false,
                            self.editor.rows.objects_resize.is_some(),
                            cx,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                                let height = f32::from(area.borrow().size.height);
                                if height > 0. {
                                    view.editor.rows.objects_resize =
                                        Some((event.position.y.into(), fraction, height));
                                    cx.notify();
                                    cx.stop_propagation();
                                }
                            }),
                        ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id("editor-objects-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.editor.rows.objects_scroll)
                                    .pr(theme.metrics.space_sm)
                                    .child(self.object_list(cx)),
                            )
                            .child(Scrollbar::vertical(
                                "editor-objects-scroll",
                                &self.editor.rows.objects_scroll,
                            )),
                    ),
            )
            .child(tracking)
    }

    pub(super) fn thumb_document(
        &self,
        owner: &str,
        slide: &str,
        cx: &Context<Self>,
    ) -> Option<Value> {
        let content = self.runtime.content.read(cx);
        match self.kind {
            DocumentKind::Theme => content.workspace["themes"]
                .as_array()?
                .iter()
                .find(|theme| theme["id"] == owner)?["slides"]
                .as_array()?
                .iter()
                .find(|candidate| candidate["id"] == slide)
                .cloned(),
            DocumentKind::Slide => {
                let item = self
                    .editor
                    .document_preview
                    .as_ref()
                    .filter(|_| owner == self.theme_id)
                    .or_else(|| content.items.get(owner).map(|item| item.value.as_ref()))?;
                let raw = item["slides"]
                    .as_array()?
                    .iter()
                    .find(|candidate| candidate["id"] == slide)?
                    .clone();
                let theme = orbit_host::authoring::slide_theme(&content.workspace, &raw);
                orbit_host::authoring::compose(&raw, theme).ok()
            }
            DocumentKind::Prop => content.workspace["props"]
                .as_array()?
                .iter()
                .find(|prop| prop["id"] == owner)?["slide"]
                .as_object()
                .map(|slide| Value::Object(slide.clone())),
            DocumentKind::Stage => content.workspace["stageLayouts"]
                .as_array()?
                .iter()
                .find(|layout| layout["id"] == owner)
                .map(|layout| layout["slide"].clone()),
            DocumentKind::Ccli => None,
            DocumentKind::Mask => {
                let mask = self
                    .mask_documents(cx)
                    .iter()
                    .find(|mask| mask["id"] == owner)?;
                let mut slide = mask["slide"].as_object()?.clone();
                if let Some(size) = mask.get("size") {
                    slide.insert("width".into(), size["width"].clone());
                    slide.insert("height".into(), size["height"].clone());
                }
                Some(Value::Object(slide))
            }
        }
    }

    /// A still for a slide. An unchanged slide keeps its bitmap through the content hash in the key.
    fn thumb(
        &mut self,
        owner: &str,
        slide: &str,
        cx: &mut Context<Self>,
    ) -> Option<(Entity<Preview>, f32)> {
        // The test dispatcher never parks while native stills render on their own threads.
        if cfg!(test) {
            return None;
        }
        let open = (self.document.is_some() && owner == self.theme_id && slide == self.slide_id)
            .then(|| {
                (
                    self.slide.clone(),
                    self.runtime.text_files.read(cx).entries.clone(),
                )
            });
        let content = self.runtime.content.read(cx);
        // An inspector edit changes the slide before the workspace save advances items_generation.
        let preview_revision = self
            .editor
            .document_preview
            .as_ref()
            .map(|_| self.editor.document_preview_revision);
        let generation = (
            content.load_generation,
            content.items_generation,
            preview_revision,
            self.runtime
                .output
                .read(cx)
                .snapshot
                .as_ref()
                .map(Arc::as_ptr),
            self.runtime.output.read(cx).live["liveVideoInputId"].clone(),
            open.clone(),
        );
        let workspace = content.workspace_path.clone();
        let key = format!("{owner}:{slide}");
        let existing = self.editor.rows.thumbs.get(&key).cloned();
        if let Some((seen, preview, aspect)) = &existing {
            if *seen == generation {
                return Some((preview.clone(), *aspect));
            }
        }
        let mut document = self.thumb_document(owner, slide, cx)?;
        if let Some((slide, texts)) = &open {
            document = (**slide).clone();
            crate::state::text_files::overlay(&mut document, texts);
        }
        let slide_size = geometry::slide_size(&document);
        let size = FrameSize {
            width: slide_size.x.ceil() as u32,
            height: slide_size.y.ceil() as u32,
        };
        let mut hasher = DefaultHasher::new();
        document.to_string().hash(&mut hasher);
        let media = if matches!(self.kind, DocumentKind::Slide | DocumentKind::Theme) {
            orbit_host::native_compositor::slide_preview_media(
                &content.workspace,
                &document,
                self.runtime.output.read(cx).live["liveVideoInputId"].as_str(),
            )
        } else {
            None
        };
        if let Some(media) = &media {
            media.to_string().hash(&mut hasher);
        }
        let key_source = format!(
            "editor-thumb:{workspace}:{:?}:{key}:{:x}",
            self.kind,
            hasher.finish()
        );
        let slide = Arc::new(document);
        let source = if let Some(media) = media {
            Source::MediaSlide {
                key: key_source,
                slide,
                media: Arc::new(media),
            }
        } else {
            match self.kind {
                DocumentKind::Stage => Source::StageLayout {
                    key: key_source,
                    slide,
                },
                DocumentKind::Mask => Source::Mask {
                    key: key_source,
                    slide,
                },
                _ => Source::Still {
                    key: key_source,
                    slide,
                    transparent: true,
                },
            }
        }
        .linked(self.runtime.output.read(cx).snapshot.as_ref());
        let preview = match existing {
            Some((_, preview, _)) => preview,
            None => {
                let (host, frames) = (self.runtime.host.clone(), self.editor.rows.frames.clone());
                cx.new(|cx| {
                    let preview = Preview::new(host, frames, cx);
                    // The tile already sets the document aspect ratio. A second fit leaves
                    // gaps along the edges when the border or pixel rounding changes the bounds.
                    preview.frame.update(cx, |frame, _| frame.set_stretch(true));
                    preview
                })
            }
        };
        preview.update(cx, |preview, cx| {
            preview.set_source(Some(source), Some(size), 0, cx)
        });
        let aspect = slide_size.x / slide_size.y;
        self.editor
            .rows
            .thumbs
            .insert(key, (generation, preview.clone(), aspect));
        Some((preview, aspect))
    }

    fn press_row(
        &mut self,
        lane: Lane,
        source: usize,
        theme_slide: Option<String>,
        event: &MouseDownEvent,
    ) {
        let rows = &mut self.editor.rows;
        rows.suppress_click = false;
        rows.drag = Some(Drag {
            lane,
            source,
            theme_slide,
            gap: source,
            dragging: false,
            start: event.position,
        });
    }

    fn gap_from(&self, lane: Lane, pointer: Point<Pixels>) -> Option<usize> {
        crate::gap::gap_at(
            pointer,
            self.editor
                .rows
                .tiles
                .borrow()
                .iter()
                .filter(|((tile, _), _)| *tile == lane)
                .map(|((_, index), bounds)| (*index, *bounds)),
            true,
        )
    }

    fn rows_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let pointer = event.position;
        if event.pressed_button != Some(MouseButton::Left) {
            if self.editor.rows.drag.take().is_some() {
                cx.notify();
            }
            return;
        }
        let Some(lane) = self
            .editor
            .rows
            .drag
            .as_ref()
            .filter(|drag| {
                drag.dragging
                    || crate::gap::moved_far_enough(
                        drag.start,
                        pointer,
                        cx.theme().metrics.space_xs,
                    )
            })
            .map(|drag| drag.lane)
        else {
            return;
        };
        if let (Some(gap), Some(drag)) =
            (self.gap_from(lane, pointer), self.editor.rows.drag.as_mut())
        {
            if !drag.dragging || drag.gap != gap {
                drag.dragging = true;
                drag.gap = gap;
                cx.notify();
            }
        }
    }

    fn rows_released(&mut self, event: &gpui::MouseUpEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.editor.rows.drag.take() else {
            return;
        };
        if !drag.dragging {
            return;
        }
        self.editor.rows.suppress_click = true;
        let (source, gap) = if let Some(id) = drag.theme_slide {
            let source = self
                .layout_choices(cx)
                .iter()
                .position(|slide| slide.value == id);
            let gap = self.gap_from(drag.lane, event.position);
            let Some((source, gap)) = source.zip(gap) else {
                cx.notify();
                return;
            };
            (source, gap)
        } else {
            (drag.source, drag.gap)
        };
        let target = drop_index(source, gap);
        if target != source
            && (!self.saving
                || (drag.lane == Lane::Slides
                    && (self.kind == DocumentKind::Theme || self.accepts_mask_list_changes())))
        {
            match drag.lane {
                Lane::Slides => self.move_slide(source, target, cx),
                Lane::Objects => self.move_object(source, target, cx),
            }
        }
        cx.notify();
    }

    /// Display positions run top to bottom, which is the reverse of the layer order.
    fn move_object(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let mut slide = (*self.slide).clone();
        let Some(layers) = slide["layers"].as_array_mut() else {
            return;
        };
        let last = layers.len().saturating_sub(1);
        let (from, to) = (last.saturating_sub(from), last.saturating_sub(to));
        let selected = self
            .selected
            .and_then(|index| layers.get(index))
            .map(|layer| layer["id"].clone());
        if !moved(layers, from, to) {
            return;
        }
        self.selected = selected.and_then(|id| layers.iter().position(|layer| layer["id"] == id));
        self.save_object_edit(slide, cx);
    }

    /// Wires the pointer tracking that the rows' drag needs onto a sidebar.
    pub(super) fn track_rows(
        &self,
        sidebar: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        sidebar
            .capture_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && view.editor.rows.slide_rename.take().is_some()
                {
                    view.focus.focus(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(
                cx.listener(|view, event: &MouseMoveEvent, _, cx| view.rows_moved(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, event, _, cx| view.rows_released(event, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, event, _, cx| view.rows_released(event, cx)),
            )
    }

    fn row_marker(&self, lane: Lane, index: usize, count: usize) -> (bool, bool) {
        match self.editor.rows.drag.as_ref() {
            Some(drag)
                if drag.dragging
                    && drag.lane == lane
                    && drop_index(drag.source, drag.gap) != drag.source =>
            {
                (drag.gap == index, index + 1 == count && drag.gap == count)
            }
            _ => (false, false),
        }
    }

    fn row_drag_state(&self, lane: Lane, index: usize) -> bool {
        self.editor
            .rows
            .drag
            .as_ref()
            .is_some_and(|drag| drag.dragging && drag.lane == lane && drag.source == index)
    }

    fn marker(&self, cx: &Context<Self>, before: bool) -> impl IntoElement {
        let theme = cx.theme();
        let thickness = px(2.);
        div()
            .debug_selector(|| "canvas-reorder-marker".into())
            .absolute()
            .left_0()
            .right_0()
            .h(thickness)
            .when(before, |el| el.top_0())
            .when(!before, |el| el.bottom_0())
            .bg(theme.colors.accent)
    }

    /// Registers the row's bounds for the drop gap.
    fn tile_canvas(&self, lane: Lane, index: usize) -> impl IntoElement {
        let tiles = self.editor.rows.tiles.clone();
        canvas(
            move |area, _, _| {
                tiles.borrow_mut().insert((lane, index), area);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// The group of every slide, empty for a document without groups.
    fn slide_groups(&self, count: usize, cx: &Context<Self>) -> (Vec<String>, Vec<Value>) {
        if self.kind != DocumentKind::Slide {
            return (vec![String::new(); count], Vec::new());
        }
        let slides = self
            .root_document(cx)
            .and_then(|item| item["slides"].as_array().cloned())
            .unwrap_or_default();
        let groups = (0..count)
            .map(|index| crate::cues::model::effective_group(&slides, index))
            .collect();
        (groups, slides)
    }

    /// The group header's name and color from the live group settings.
    fn group_style(
        &self,
        group: &str,
        slides: &[Value],
        cx: &Context<Self>,
    ) -> (String, gpui::Rgba) {
        let theme = cx.theme();
        let setting = self
            .runtime
            .output
            .read(cx)
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot["groupSettings"][group].clone())
            .unwrap_or(Value::Null);
        if orbit_host::authoring::is_local_group(group) {
            let (name, color) = crate::cues::model::group_style(group, &setting, slides, cx);
            return (name.to_owned(), color);
        }
        let name = if group.is_empty() {
            cx.global::<Translator>().t("cue.menu.noGroup")
        } else {
            setting["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .unwrap_or(group)
                .to_string()
        };
        let color = setting["color"]
            .as_str()
            .and_then(crate::cues::parse_hex_color)
            .unwrap_or(theme.colors.cue_default);
        (name, color)
    }

    pub(crate) fn toolbar_slides(&self) -> (String, HashSet<String>) {
        let mut ids = self.editor.rows.slide_selection.clone();
        ids.insert(self.slide_id.clone());
        (self.theme_id.clone(), ids)
    }

    fn select_thumbnail(
        &mut self,
        id: &str,
        modifiers: gpui::Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(focus) = &self.editor.rows.slide_focus {
            window.focus(focus, cx);
        }
        let additive = modifiers.control || modifiers.platform;
        let slides = self.layout_choices(cx);
        let rows = &mut self.editor.rows;
        if !additive {
            rows.slide_selection.clear();
        }
        let mut active = id.to_owned();
        if modifiers.shift {
            let anchor = slides
                .iter()
                .position(|s| s.value == rows.slide_anchor)
                .or_else(|| slides.iter().position(|s| s.value == self.slide_id));
            if let (Some(a), Some(b)) = (anchor, slides.iter().position(|s| s.value == id)) {
                rows.slide_anchor = slides[a].value.clone();
                rows.slide_selection
                    .extend(slides[a.min(b)..=a.max(b)].iter().map(|s| s.value.clone()));
            }
        } else {
            if additive {
                rows.slide_selection.insert(self.slide_id.clone());
                if rows.slide_selection.len() > 1 && rows.slide_selection.remove(id) {
                    active = if id == self.slide_id {
                        slides
                            .iter()
                            .find(|s| rows.slide_selection.contains(&s.value))
                            .map_or_else(|| self.slide_id.clone(), |s| s.value.clone())
                    } else {
                        self.slide_id.clone()
                    };
                }
            }
            rows.slide_anchor = active.clone();
        }
        rows.slide_selection.insert(active.clone());
        if active != self.slide_id {
            self.open_kind(self.kind, &self.theme_id.clone(), &active, cx);
        }
        cx.notify();
    }

    /// One thumbnail per slide of the open theme or presentation, under a collapsible header per group.
    pub(super) fn slide_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let slides = self.layout_choices(cx);
        let count = slides.len();
        // Collapsed rows draw no tile, so each frame registers the drop gaps again.
        self.editor
            .rows
            .tiles
            .borrow_mut()
            .retain(|(lane, _), _| *lane != Lane::Slides);
        let owner = self.theme_id.clone();
        let used: Vec<String> = slides
            .iter()
            .map(|slide| format!("{owner}:{}", slide.value))
            .collect();
        self.editor.rows.thumbs.retain(|key, _| used.contains(key));
        let (groups, markers) = self.slide_groups(count, cx);
        let disabled = self.disabled_slides(cx);
        let grouped = self.kind == DocumentKind::Slide;
        let mut list = div().flex().flex_col().w_full();
        let mut slides = slides.into_iter().enumerate();
        for (group, first, end) in group_runs(&groups) {
            let key = format!("{owner}:{group}:{first}");
            let collapsed = grouped && self.editor.rows.collapsed.contains(&key);
            if grouped {
                let (name, color) = self.group_style(group, &markers, cx);
                let on_color = readable_on(color, theme.colors.text, theme.colors.bg);
                let weak = cx.weak_entity();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("authoring-group-{first}")))
                        .flex()
                        .items_center()
                        .gap(theme.metrics.space_xs)
                        .w_full()
                        .h(theme.metrics.row_height)
                        .px(theme.metrics.space_xs)
                        .text_size(theme.metrics.font_sm)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .bg(color)
                        .text_color(on_color)
                        .cursor_pointer()
                        .hover(|style| style.opacity(0.85))
                        .child(
                            icon(if collapsed {
                                "disclosure-right"
                            } else {
                                "disclosure-down"
                            })
                            .text_color(on_color)
                            .size(theme.metrics.font_base),
                        )
                        .child(div().min_w_0().flex_1().truncate().child(name))
                        .child(div().flex_none().child((end - first).to_string()))
                        .on_click(move |_, _, cx| {
                            weak.update(cx, |view, cx| {
                                let collapsed = &mut view.editor.rows.collapsed;
                                if !collapsed.remove(&key) {
                                    collapsed.insert(key.clone());
                                }
                                cx.notify();
                            })
                            .ok();
                        }),
                );
            }
            let run = slides.by_ref().take(end - first);
            if collapsed {
                run.for_each(drop);
                continue;
            }
            for (index, slide) in run {
                let off = disabled.contains(&slide.value);
                list = list.child(self.slide_tile(
                    &owner,
                    (index, count),
                    slide.value,
                    slide.label,
                    off,
                    cx,
                ));
            }
        }
        list.id("authoring-slide-thumbs").into_any_element()
    }

    /// The ids of the disabled slides of the open presentation.
    fn disabled_slides(&self, cx: &Context<Self>) -> HashSet<String> {
        if self.kind != DocumentKind::Slide {
            return HashSet::new();
        }
        let content = self.runtime.content.read(cx);
        self.editor
            .document_preview
            .as_ref()
            .or_else(|| {
                content
                    .items
                    .get(&self.theme_id)
                    .map(|item| item.value.as_ref())
            })
            .and_then(|item| item["slides"].as_array())
            .into_iter()
            .flatten()
            .filter(|slide| slide["disabled"] == true)
            .filter_map(|slide| slide["id"].as_str().map(str::to_string))
            .collect()
    }

    pub(super) fn document_slide_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let choices = self.document_choices(cx);
        let keys: HashSet<_> = choices
            .iter()
            .map(|(owner, slide, _)| format!("{owner}:{slide}"))
            .collect();
        self.editor.rows.thumbs.retain(|key, _| keys.contains(key));
        let mut list = div().flex().flex_col().w_full();
        let count = choices.len();
        if self.kind == DocumentKind::Mask {
            self.editor
                .rows
                .tiles
                .borrow_mut()
                .retain(|(lane, index), _| *lane != Lane::Slides || *index < count);
        }
        let disabled = self.disabled_slides(cx);
        for (index, (owner, slide, title)) in choices.into_iter().enumerate() {
            let off = disabled.contains(&slide);
            list =
                list.child(self.slide_tile(&owner, (index, count), slide, title.into(), off, cx));
        }
        list.into_any_element()
    }

    fn slide_tile(
        &mut self,
        owner: &str,
        (index, count): (usize, usize),
        id: String,
        label: SharedString,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = *cx.theme();
        let standalone = !matches!(self.kind, DocumentKind::Slide | DocumentKind::Theme);
        let mask = self.kind == DocumentKind::Mask;
        let draggable = !standalone || mask;
        let id_prefix = match self.kind {
            DocumentKind::Prop => "authoring-prop",
            DocumentKind::Stage => "authoring-stage",
            DocumentKind::Mask => "authoring-mask",
            _ => "authoring-slide",
        };
        let active = owner == self.theme_id && id == self.slide_id;
        let selected = active
            || (self.kind == DocumentKind::Slide && self.editor.rows.slide_selection.contains(&id));
        let (preview, aspect) = self
            .thumb(owner, &id, cx)
            .map_or((None, 16. / 9.), |(preview, aspect)| {
                (Some(preview.into_any_element()), aspect)
            });
        let (before, after) = self.row_marker(Lane::Slides, index, count);
        let dragging = self.row_drag_state(Lane::Slides, index);
        let weak = cx.weak_entity();
        let click_id = id.clone();
        let theme_slide = (self.kind == DocumentKind::Theme).then_some(id.clone());
        let click_owner = owner.to_string();
        let menu_id = if standalone {
            owner.to_owned()
        } else {
            id.clone()
        };
        let rename_id = menu_id.clone();
        let rename = self
            .editor
            .rows
            .slide_rename
            .as_ref()
            .filter(|rename| rename.id == rename_id);
        let editing_name = rename.is_some();
        let label = if let Some(rename) = rename {
            div()
                .flex_1()
                .min_w_0()
                .debug_selector(|| "canvas-slide-rename".into())
                .child(TextInput::new("canvas-slide-name-input", &rename.input).inline_rename())
                .into_any_element()
        } else {
            div()
                .id(("authoring-slide-name", index))
                .debug_selector(move || format!("authoring-slide-name-{index}"))
                .min_w_0()
                .flex_1()
                .truncate()
                .child(label)
                .on_click(
                    cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                        if event.click_count() == 2 && !view.editor.rows.suppress_click {
                            view.start_slide_rename(&rename_id, window, cx);
                            cx.stop_propagation();
                        }
                    }),
                )
                .into_any_element()
        };
        div()
            .id(SharedString::from(if standalone {
                format!("{id_prefix}-{owner}")
            } else {
                format!("authoring-slide-{id}")
            }))
            .when(!standalone, |tile| {
                let selector = format!("authoring-slide-{id}");
                tile.debug_selector(move || selector.clone())
            })
            .relative()
            .flex()
            .flex_col()
            .gap(theme.metrics.space_snug)
            .w_full()
            // The selection frame reaches this far outside the thumbnail.
            .p(theme.metrics.space_snug)
            .text_size(theme.metrics.font_sm)
            .when(standalone, |el| {
                let selector = format!("{id_prefix}-{owner}");
                el.debug_selector(move || selector.clone())
                    .role(gpui::Role::Button)
                    .aria_selected(selected)
                    .cursor_pointer()
            })
            .when(!disabled, |el| el.text_color(theme.colors.text))
            .when(!selected && !disabled, |el| {
                el.hover(|style| style.bg(theme.colors.accent_soft))
            })
            .when(disabled, |el| {
                el.bg(theme.colors.preview_matte_bg)
                    .text_color(theme.colors.disabled_text)
                    .border_l_2()
                    .border_color(if selected {
                        theme.colors.selected
                    } else {
                        theme.colors.border_soft
                    })
            })
            .when(dragging, |el| el.opacity(0.6).cursor_grabbing())
            .when(draggable, |el| {
                el.child(self.tile_canvas(Lane::Slides, index))
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .aspect_ratio(crate::theme_picker::THUMB_RATIO)
                            .overflow_hidden()
                            .border_1()
                            .border_color(theme.colors.border_soft)
                            .when(disabled, |el| el.opacity(0.35))
                            .child(crate::theme_picker::fit_thumbnail(
                                aspect,
                                div()
                                    .child(crate::media::transparency_background(
                                        &format!("{id_prefix}-{owner}"),
                                        cx,
                                    ))
                                    .children(preview.map(|preview| {
                                        div().absolute().size_full().child(preview)
                                    })),
                            )),
                    )
                    .when(selected, |el| {
                        el.child(orbit_ui::controls::thumbnail_selection(Pixels::ZERO, cx))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.metrics.space_2xs)
                    .child(div().flex_none().child(format!("{}.", index + 1)))
                    .child(label),
            )
            .when(before, |el| el.child(self.marker(cx, true)))
            .when(after, |el| el.child(self.marker(cx, false)))
            .when(draggable && !editing_name, |el| {
                el.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, event: &MouseDownEvent, _, _| {
                        if theme_slide.is_some() || view.accepts_mask_list_changes() {
                            view.press_row(Lane::Slides, index, theme_slide.clone(), event)
                        }
                    }),
                )
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                    if view.saving
                        && view.kind != DocumentKind::Slide
                        && !view.accepts_mask_list_changes()
                    {
                        return;
                    }
                    view.editor.rows.slide_menu = Some((event.position, menu_id.clone()));
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .when(draggable, |el| {
                el.on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|view, event, _, cx| view.rows_released(event, cx)),
                )
            })
            .on_click(move |event, window, cx| {
                weak.update(cx, |view, cx| {
                    if editing_name {
                        return;
                    }
                    if view.kind != DocumentKind::Slide {
                        if let Some(focus) = &view.editor.rows.list_focus {
                            window.focus(focus, cx);
                        }
                    }
                    if (draggable && std::mem::take(&mut view.editor.rows.suppress_click))
                        || (standalone && selected)
                    {
                        return;
                    }
                    if view.kind == DocumentKind::Slide {
                        view.select_thumbnail(&click_id, event.modifiers(), window, cx);
                    } else {
                        view.open_kind(view.kind, &click_owner, &click_id, cx)
                    }
                })
                .ok();
            })
    }

    /// The theme layouts a presentation slide can take, per theme.
    fn slide_theme_menu(&self, id: &str, cx: &Context<Self>) -> MenuEntry {
        let current = self.root_document(cx).and_then(|root| {
            root["slides"]
                .as_array()?
                .iter()
                .find(|slide| slide["id"] == id)?["presentationThemeId"]
                .as_str()
                .map(str::to_owned)
        });
        let themes = &self.runtime.content.read(cx).themes;
        MenuEntry::Submenu {
            label: cx.global::<Translator>().t("cue.menu.themes").into(),
            disabled: themes.is_empty() || self.document_changes_pending(),
            entries: themes
                .iter()
                .map(|theme| MenuEntry::Submenu {
                    label: theme.title.clone().into(),
                    disabled: theme.slides.is_empty(),
                    entries: theme
                        .slides
                        .iter()
                        .map(|(slide, name)| {
                            let assignment = format!("{}::{slide}", theme.id);
                            let (weak, id) = (cx.weak_entity(), id.to_owned());
                            MenuItem::new(name.clone())
                                .checked(current.as_deref() == Some(assignment.as_str()))
                                .on_click(move |_, window, cx| {
                                    weak.update(cx, |view, cx| {
                                        if let Some(focus) = view.document_list_focus() {
                                            window.focus(focus, cx);
                                        }
                                        view.assign_slide_theme(&id, &assignment, cx);
                                    })
                                    .ok();
                                })
                                .into()
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    /// The right-click menu of a slide thumbnail: the actions of the slide it was opened on.
    pub(super) fn slide_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (position, id) = self.editor.rows.slide_menu.clone()?;
        let t = *cx.global::<Translator>();
        let mask = self.kind == DocumentKind::Mask;
        let theme_slide = self.kind == DocumentKind::Theme;
        let presentation_slide = self.kind == DocumentKind::Slide;
        let item = |label: String, action: &'static str| {
            let (weak, id) = (cx.weak_entity(), id.clone());
            MenuItem::new(label).on_click(move |_, window, cx| {
                weak.update(cx, |view, cx| {
                    view.editor.rows.slide_menu = None;
                    // The closed menu held the focus, and the list shortcuts need it back.
                    if let Some(focus) = view.document_list_focus() {
                        window.focus(focus, cx);
                    }
                    if action == "rename" {
                        view.start_slide_rename(&id, window, cx);
                    } else if mask {
                        view.mask_action(&id, action, cx);
                    } else if theme_slide {
                        view.theme_slide_action(&id, action, window, cx);
                    } else if presentation_slide {
                        view.presentation_slide_action(&id, action, cx);
                    } else {
                        view.document_action(&id, action, cx);
                    }
                    cx.notify();
                })
                .ok();
            })
        };
        let can_paste = if theme_slide {
            self.theme_slide_clipboard(cx).is_some()
        } else if presentation_slide {
            self.slide_clipboard(cx).is_some()
        } else {
            self.document_clipboard(cx).is_some()
        };
        let last_slide = theme_slide && self.layout_choices(cx).len() < 2;
        let mappings =
            crate::keys::KeyMappings::from_settings(&self.runtime.output.read(cx).settings);
        let mut entries: Vec<MenuEntry> = Vec::new();
        if presentation_slide {
            entries.extend([self.slide_theme_menu(&id, cx), MenuEntry::Separator]);
        }
        let actions = [
            ("common.copy", "copy"),
            ("common.paste", "paste"),
            ("common.duplicate", "duplicate"),
            ("common.delete", "delete"),
            ("common.rename", "rename"),
        ]
        .into_iter()
        .filter(|(_, action)| !presentation_slide || *action != "rename");
        entries.extend(actions.map(|(label, action)| {
            let mut entry = item(t.t(label), action).disabled(
                ((matches!(action, "duplicate" | "paste")
                    || (presentation_slide && action == "delete"))
                    && self.document_changes_pending())
                    || (action == "paste" && !can_paste)
                    || (action == "delete" && last_slide),
            );
            if let Some(shortcut) = mappings.shortcut(action) {
                entry = entry.meta(shortcut.to_string());
            }
            entry.into()
        }));
        if !mask {
            entries.push(MenuEntry::Separator);
            entries.extend(TEXT_STYLE_ACTIONS.map(|(label, action, keys)| {
                item(t.t(label), action)
                    .disabled(action == "paste-style" && !self.can_paste_text_style())
                    .meta(keys)
                    .into()
            }));
        }
        let weak = cx.weak_entity();
        Some(
            ContextMenu::new(
                "authoring-slide-menu",
                position,
                entries,
                move |_, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.editor.rows.slide_menu = None;
                        cx.notify();
                    })
                    .ok();
                },
            )
            .into_any_element(),
        )
    }

    pub(super) fn start_slide_rename(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saving && !self.accepts_mask_list_changes() && self.kind != DocumentKind::Slide {
            return;
        }
        let title = match self.kind {
            DocumentKind::Slide | DocumentKind::Theme => self
                .layout_choices(cx)
                .into_iter()
                .find(|slide| slide.value == id)
                .map(|slide| slide.label),
            _ => self
                .document_choices(cx)
                .into_iter()
                .find(|(owner, _, _)| owner == id)
                .map(|(_, _, title)| title.into()),
        };
        let Some(title) = title else { return };
        let input = input_state(title.clone(), window, cx);
        let subscription = cx.subscribe_in(&input, window, |view, input, event, window, cx| {
            if view
                .editor
                .rows
                .slide_rename
                .as_ref()
                .map(|rename| &rename.input)
                != Some(input)
            {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => {
                    view.commit_slide_rename(cx);
                    view.focus.focus(window, cx);
                }
                InputEvent::Blur => view.commit_slide_rename(cx),
                _ => {}
            }
        });
        self.editor.rows.slide_rename = Some(SlideRename {
            id: id.into(),
            title,
            input: input.clone(),
            _subscription: subscription,
        });
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        cx.notify();
    }

    fn commit_slide_rename(&mut self, cx: &mut Context<Self>) {
        if let Some(rename) = self.editor.rows.slide_rename.take() {
            let value = rename.input.read(cx).value();
            let name = value.trim();
            if !name.is_empty() && name != rename.title.as_ref() {
                self.rename_sidebar_document(&rename.id, name, cx);
            }
            cx.notify();
        }
    }

    fn start_object_rename(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let layer = &self.slide["layers"][index];
        let Some(layer_id) = layer["id"].as_str().map(str::to_owned) else {
            return;
        };
        let input = input_state(editing::object_title(&self.slide, layer), window, cx);
        let subscription = cx.subscribe_in(&input, window, |view, input, event, window, cx| {
            if view
                .editor
                .rows
                .object_rename
                .as_ref()
                .map(|rename| &rename.input)
                != Some(input)
            {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => {
                    view.commit_object_rename(cx);
                    view.focus.focus(window, cx);
                }
                InputEvent::Blur => view.commit_object_rename(cx),
                _ => {}
            }
        });
        self.editor.rows.object_rename = Some(ObjectRename {
            layer_id,
            input: input.clone(),
            _subscription: subscription,
        });
        self.select_only(Some(index));
        self.request_raster(cx);
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        cx.notify();
    }

    fn commit_object_rename(&mut self, cx: &mut Context<Self>) {
        let Some(rename) = self.editor.rows.object_rename.take() else {
            return;
        };
        cx.notify();
        let value = rename.input.read(cx).value();
        let name = value.trim();
        if name.is_empty() {
            return;
        }
        if let Some(index) = self.slide["layers"].as_array().and_then(|layers| {
            layers.iter().position(|layer| {
                layer["id"].as_str() == Some(rename.layer_id.as_str())
                    && editing::object_title(&self.slide, layer) != name
            })
        }) {
            let mut slide = (*self.slide).clone();
            slide["layers"][index]["name"] = Value::String(name.to_owned());
            self.save_object_edit(slide, cx);
        }
    }

    fn object_thumbnail(
        &mut self,
        layer: &Value,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let Some(id) = shape_thumbnail_id(layer) else {
            return icon(type_icon(layer))
                .size(theme.metrics.control_height_compact)
                .text_color(theme.colors.text_muted)
                .into_any_element();
        };
        let slide_size = geometry::slide_size(&self.slide);
        let mut bounds = geometry::layer_bounds(layer, slide_size);
        let side = (bounds.width.max(bounds.height) * 1.15).ceil();
        bounds.x = ((side - bounds.width) / 2.).floor();
        bounds.y = ((side - bounds.height) / 2.).floor();
        let mut layer = geometry::patch_bounds(layer, slide_size, bounds);
        layer["hidden"] = json!(false);
        let slide = json!({
            "width": side,
            "height": side,
            "backgroundEnabled": false,
            "ignoreBuilds": true,
            "layers": [layer],
        });
        let mut hasher = DefaultHasher::new();
        slide.hash(&mut hasher);
        let preview = self
            .editor
            .rows
            .shape_thumbs
            .entry(id.to_owned())
            .or_insert_with(|| {
                let host = self.runtime.host.clone();
                let frames = self.editor.rows.frames.clone();
                cx.new(|cx| Preview::new(host, frames, cx))
            })
            .clone();
        preview.update(cx, |preview, cx| {
            preview.set_source(
                Some(Source::Still {
                    key: format!("editor-object:{:x}", hasher.finish()),
                    slide: Arc::new(slide),
                    transparent: true,
                }),
                None,
                0,
                cx,
            );
        });
        div()
            .debug_selector(move || format!("canvas-object-shape-preview-{index}"))
            .size(theme.metrics.control_height_compact)
            .flex_none()
            .overflow_hidden()
            .rounded(theme.metrics.radius_xs)
            .bg(theme.colors.canvas_transparent_bg)
            .child(preview)
            .into_any_element()
    }

    pub(super) fn object_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let layers = self.slide["layers"].as_array().cloned().unwrap_or_default();
        let count = layers.len();
        let shapes: HashSet<_> = layers.iter().filter_map(shape_thumbnail_id).collect();
        self.editor
            .rows
            .shape_thumbs
            .retain(|id, _| shapes.contains(id.as_str()));
        let name_line_height = theme.metrics.font_md + theme.metrics.space_xs;
        self.editor
            .rows
            .tiles
            .borrow_mut()
            .retain(|(lane, index), _| *lane != Lane::Objects || *index < count);
        let mut list = div()
            .id("theme-object-rows")
            .flex()
            .flex_col()
            .capture_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && view.editor.rows.object_rename.take().is_some()
                {
                    view.focus.focus(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }
            }));
        list = list.child(PanelHeader::new(t.t("theme.objects")));
        for (position, (index, layer)) in layers.into_iter().enumerate().rev().enumerate() {
            let selected = self.is_layer_selected(index);
            let (before, after) = self.row_marker(Lane::Objects, position, count);
            let dragging = self.row_drag_state(Lane::Objects, position);
            let hidden = layer["hidden"] == true;
            let rename = self
                .editor
                .rows
                .object_rename
                .as_ref()
                .filter(|rename| layer["id"].as_str() == Some(rename.layer_id.as_str()));
            let editing_name = rename.is_some();
            let title = div().flex_1().min_w_0();
            let title = if let Some(rename) = rename {
                title
                    .debug_selector(|| "canvas-object-rename".to_owned())
                    .line_height(name_line_height)
                    .child(
                        TextInput::new("canvas-object-name-input", &rename.input).inline_rename(),
                    )
                    .into_any_element()
            } else {
                let name = editing::object_title(&self.slide, &layer);
                title
                    .id(("canvas-object-name", index))
                    .debug_selector(move || format!("canvas-object-name-{index}"))
                    .line_height(name_line_height)
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(name)
                    .on_click(
                        cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                            if event.click_count() == 2 && !view.editor.rows.suppress_click {
                                view.start_object_rename(index, window, cx);
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .into_any_element()
            };
            let weak = cx.weak_entity();
            let mut row = list_row(
                SharedString::from(format!("theme-object-row-{index}")),
                selected,
                cx,
            )
            .relative()
            .text_size(theme.metrics.font_md)
            .h(theme
                .metrics
                .control_height
                .max(name_line_height + theme.metrics.space_xs))
            .debug_selector(move || format!("canvas-object-{index}"))
            .when(hidden, |el| el.opacity(0.6))
            .when(dragging, |el| el.opacity(0.6).cursor_grabbing())
            .child(self.tile_canvas(Lane::Objects, position))
            .child(self.object_thumbnail(&layer, index, cx))
            .child(title)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, _, _| {
                    if !view.saving
                        && !editing_name
                        && !event.modifiers.shift
                        && !event.modifiers.control
                        && !event.modifiers.platform
                    {
                        view.press_row(Lane::Objects, position, None, event)
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, event, _, cx| view.rows_released(event, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                    if view.saving {
                        return;
                    }
                    view.select_only(Some(index));
                    view.request_raster(cx);
                    view.editor.rows.menu = Some((event.position, index));
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .on_click(move |event, window, cx| {
                weak.update(cx, |view, cx| {
                    if std::mem::take(&mut view.editor.rows.suppress_click) {
                        return;
                    }
                    if !view.saving && view.slide["layers"].get(index).is_some() {
                        view.select_layer(index, event.modifiers());
                        view.focus.focus(window, cx);
                        view.request_raster(cx);
                        cx.notify();
                    }
                })
                .ok();
            })
            .when(before, |el| el.child(self.marker(cx, true)))
            .when(after, |el| el.child(self.marker(cx, false)));
            for (action, icon_name, label) in [
                (
                    "hide",
                    if hidden { "eye-off" } else { "eye" },
                    "theme.gpui.hidden",
                ),
                (
                    "lock",
                    if layer["locked"] == true {
                        "lock"
                    } else {
                        "lock-open"
                    },
                    "theme.gpui.locked",
                ),
            ] {
                let weak = cx.weak_entity();
                row = row.child(
                    IconButton::new(
                        SharedString::from(format!("theme-object-{index}-{action}")),
                        icon_name,
                        t.t(label),
                    )
                    .disabled(self.saving)
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |view, cx| view.object_action(index, action, cx))
                            .ok();
                    }),
                );
            }
            list = list.child(row);
        }
        list.into_any_element()
    }

    /// The right-click menu of an object row.
    pub(super) fn object_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (position, index) = self.editor.rows.menu?;
        let layer = self.slide["layers"].get(index)?.clone();
        let t = *cx.global::<Translator>();
        let item = |label: String, action: &'static str| {
            let weak = cx.weak_entity();
            MenuItem::new(label).on_click(move |_, window: &mut Window, cx| {
                weak.update(cx, |view, cx| {
                    view.editor.rows.menu = None;
                    view.object_menu_action(index, action, window, cx)
                })
                .ok();
            })
        };
        let required = self.required_ccli_layer(index);
        let mappings =
            crate::keys::KeyMappings::from_settings(&self.runtime.output.read(cx).settings);
        let mut delete =
            item(t.t("common.delete"), "delete").disabled(required || layer["locked"] == true);
        if let Some(shortcut) = mappings.shortcut("delete") {
            delete = delete.meta(shortcut.to_string());
        }
        let entries: Vec<MenuEntry> = vec![
            item(t.t("common.rename"), "rename").into(),
            item(
                t.t(if layer["hidden"] == true {
                    "theme.object.unhide"
                } else {
                    "theme.object.hide"
                }),
                "hide",
            )
            .into(),
            item(
                t.t(if layer["locked"] == true {
                    "theme.object.unlock"
                } else {
                    "theme.object.lock"
                }),
                "lock",
            )
            .into(),
            delete.into(),
        ];
        let weak = cx.weak_entity();
        Some(
            ContextMenu::new("theme-object-menu", position, entries, move |_, _, cx| {
                weak.update(cx, |view, cx| {
                    view.editor.rows.menu = None;
                    cx.notify();
                })
                .ok();
            })
            .into_any_element(),
        )
    }

    fn object_menu_action(
        &mut self,
        index: usize,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_only(Some(index));
        match action {
            "rename" => self.start_object_rename(index, window, cx),
            "delete" => self.editor_action("delete-object", window, cx),
            _ => self.object_action(index, action, cx),
        }
        cx.notify();
    }
}

type Color = gpui::Rgba;

fn luminance(color: Color) -> f32 {
    let linear = |channel: f32| {
        if channel <= 0.03928 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

/// The candidate with the higher WCAG contrast against `background`.
fn readable_on(background: Color, first: Color, second: Color) -> Color {
    let contrast = |text: Color| {
        let (a, b) = (luminance(background), luminance(text));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    };
    if contrast(first) >= contrast(second) {
        first
    } else {
        second
    }
}
