use super::{
    content_document::{open_document, DocumentKind},
    document::CanvasDocument,
    geometry::{self, Bounds, CanvasView, Distribution, Gesture, Point},
    raster::Worker,
    scrollbars::CanvasScrollbars,
    surface::Surface,
    toolbar::CanvasTools,
};
use crate::state::runtime::Runtime;
use gpui::{
    div, prelude::*, App, Context, CursorStyle, Entity, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, Render, Subscription, Window,
};
use orbit_host::native_compositor::{CanvasRenderKind, NativeLayerBounds};
use orbit_ui::controls::{ActionButton, ButtonVariant, EmptyState};
use orbit_ui::{ActiveTheme, FrameSize, FrameView, Translator};
use serde_json::Value;
use std::{collections::HashMap, rc::Rc, sync::Arc, time::Duration};

pub struct SlideCanvas {
    pub sidebar_width: f32,
    pub inspector_width: f32,
    pub(super) runtime: Runtime,
    pub(super) kind: DocumentKind,
    pub(super) prop_collection: Option<String>,
    pub(super) rich: Option<super::rich_panel::RichPanel>,
    pub(super) document: Option<Rc<dyn CanvasDocument>>,
    pub(super) slide: Arc<Value>,
    pub(super) view: CanvasView,
    scrollbars: CanvasScrollbars,
    pub(super) gesture: Gesture,
    pub(super) selected: Option<usize>,
    pub(super) additional_selection: Vec<String>,
    selection_anchor: Option<String>,
    pub(super) frames: Vec<Entity<FrameView>>,
    pub(super) planes: bool,
    raster_layer: Option<(usize, String)>,
    raster_bounds: Option<Bounds>,
    raster_selection: Option<(NativeLayerBounds, FrameSize)>,
    dependent: bool,
    raster_dynamic: bool,
    pub(super) raster_ready: bool,
    raster_inflight: bool,
    raster_pending: bool,
    worker: Worker,
    request: u64,
    pub(super) memory: HashMap<String, CanvasView>,
    pub(super) theme_slide_moves: HashMap<String, Vec<Rc<super::sidebar::ThemeSlideMove>>>,
    pub(super) focus: FocusHandle,
    pub(super) origin: Point,
    pub(super) canvas_pointer: Option<gpui::Point<gpui::Pixels>>,
    pub(super) space: bool,
    pub(super) saving: bool,
    pub(super) navigation_id: u64,
    pub(super) pending_saves: usize,
    documents: super::saves::Documents,
    pub(super) save_id: u64,
    pub(super) active: bool,
    pub(super) focus_hook: Option<Subscription>,
    pub(super) status: String,
    pub(super) theme_id: String,
    pub(super) slide_id: String,
    pub(super) workspace: String,
    pub(super) tools: CanvasTools,
    pub(super) undo: Vec<Arc<Value>>,
    pub(super) redo: Vec<Arc<Value>>,
    pub(super) editor: super::inspector::Editor,
    pub(super) _subscriptions: Vec<Subscription>,
}

enum ShapeHandle {
    Resize(&'static str),
    Roundness { value: f32, travel: f32 },
}

fn resize_cursor(handle: &str) -> CursorStyle {
    match handle {
        "n" | "s" => CursorStyle::ResizeUpDown,
        "w" | "e" => CursorStyle::ResizeLeftRight,
        "nw" | "se" => CursorStyle::ResizeUpLeftDownRight,
        "ne" | "sw" => CursorStyle::ResizeUpRightDownLeft,
        _ => CursorStyle::Arrow,
    }
}
pub enum CanvasEvent {
    Close,
    InspectMedia(String),
    InspectSlideMedia {
        item: String,
        slide: String,
        action: Option<String>,
    },
    InspectVideoAction(Value, u64),
    Reflow {
        item: String,
        slide: String,
    },
    SlideActions {
        item: String,
        slide: String,
    },
}
impl gpui::EventEmitter<CanvasEvent> for SlideCanvas {}
impl SlideCanvas {
    pub fn new(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        let frames = (0..4)
            .map(|_| {
                cx.new(|cx| {
                    let mut frame = FrameView::new(|_, _| {}, cx);
                    frame.set_stretch(true);
                    frame
                })
            })
            .collect();
        let mut stage_snapshot = None;
        let mut live_input = runtime.output.read(cx).live["liveVideoInputId"].clone();
        let mut settings = runtime.output.read(cx).settings.clone();
        let subscriptions = vec![
            cx.observe(&runtime.content, |view, _, cx| view.canonical_changed(cx)),
            cx.observe(&runtime.ui, |_, _, cx| cx.notify()),
            cx.observe(&runtime.output, move |view, output, cx| {
                let input = &output.read(cx).live["liveVideoInputId"];
                if *input != live_input {
                    live_input = input.clone();
                    if view.active && view.kind == DocumentKind::Slide {
                        view.request_raster(cx);
                        cx.notify();
                    }
                }
                if view.active
                    && view.kind == DocumentKind::Slide
                    && !Arc::ptr_eq(&settings, &output.read(cx).settings)
                {
                    settings = output.read(cx).settings.clone();
                    cx.notify();
                }
                if view.active && view.kind == DocumentKind::Stage {
                    let snapshot = &output.read(cx).snapshot;
                    let unchanged = match (&stage_snapshot, snapshot) {
                        (Some(previous), Some(current)) => Arc::ptr_eq(previous, current),
                        (None, None) => true,
                        _ => false,
                    };
                    if !unchanged {
                        stage_snapshot = snapshot.clone();
                        view.request_raster(cx);
                    }
                    cx.notify();
                }
            }),
            cx.observe(&runtime.text_files, |view, _, cx| {
                if view.active {
                    view.request_raster(cx);
                    cx.notify();
                }
            }),
        ];
        for (interval, live_media) in [
            (Duration::from_secs(1), false),
            (Duration::from_millis(125), true),
        ] {
            cx.spawn(async move |view, cx| loop {
                cx.background_executor().timer(interval).await;
                if view
                    .update(cx, |view, cx| {
                        if view.active
                            && !view.raster_inflight
                            && (live_media || !view.saving)
                            && matches!(view.gesture, Gesture::Idle)
                            && if live_media {
                                view.raster_dynamic
                            } else {
                                view.has_clock()
                            }
                        {
                            view.request_raster(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            })
            .detach();
        }
        Self {
            sidebar_width: 164.,
            inspector_width: 360.,
            runtime,
            kind: DocumentKind::Theme,
            prop_collection: None,
            rich: None,
            document: None,
            slide: Arc::new(Value::Null),
            view: CanvasView::new(Point::new(1920., 1080.)),
            scrollbars: CanvasScrollbars::default(),
            gesture: Gesture::Idle,
            selected: None,
            additional_selection: Vec::new(),
            selection_anchor: None,
            frames,
            planes: false,
            raster_layer: None,
            raster_bounds: None,
            raster_selection: None,
            dependent: false,
            raster_dynamic: false,
            raster_ready: false,
            raster_inflight: false,
            raster_pending: false,
            worker: Worker::new(),
            request: 0,
            memory: HashMap::new(),
            theme_slide_moves: HashMap::new(),
            focus: cx.focus_handle(),
            origin: Point::default(),
            canvas_pointer: None,
            space: false,
            saving: false,
            navigation_id: 0,
            pending_saves: 0,
            documents: Default::default(),
            save_id: 0,
            active: false,
            focus_hook: None,
            status: String::new(),
            theme_id: String::new(),
            slide_id: String::new(),
            workspace: String::new(),
            tools: CanvasTools::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            editor: super::inspector::Editor::default(),
            _subscriptions: subscriptions,
        }
    }
    pub fn open_selected(&mut self, cx: &mut Context<Self>) {
        self.active = true;
        let content = self.runtime.content.read(cx);
        let target = content
            .themes
            .iter()
            .find(|theme| theme.id == self.theme_id)
            .or_else(|| content.themes.first())
            .and_then(|theme| {
                theme
                    .slides
                    .iter()
                    .find(|(id, _)| *id == self.slide_id)
                    .or_else(|| theme.slides.first())
                    .map(|(id, _)| (theme.id.clone(), id.clone()))
            });
        if let Some((theme, slide)) = target {
            self.open(&theme, &slide, cx);
        } else {
            self.open_kind(DocumentKind::Theme, "", "", cx);
        }
    }
    pub(super) fn open(&mut self, theme: &str, slide: &str, cx: &mut Context<Self>) {
        self.open_kind(DocumentKind::Theme, theme, slide, cx);
    }
    pub fn open_kind(
        &mut self,
        kind: DocumentKind,
        theme: &str,
        slide: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.active
            || self.kind != kind
            || self.theme_id != theme
            || !self.editor.rows.slide_selection.contains(slide)
        {
            self.editor.rows.slide_selection.clear();
            self.editor.rows.slide_anchor.clear();
        }
        self.active = true;
        self.navigation_id += 1;
        self.flush_rich(cx);
        if self.saving
            || self.editor.document_preview.is_some()
            || self.editor.pending_operation.is_some()
            || !self.editor.mask_operations.is_empty()
        {
            self.editor.navigate = Some((kind, theme.to_string(), slide.to_string()));
            return;
        }
        if self.editor.base.is_some() {
            self.save((*self.slide).clone(), History::Edit, cx);
        }
        if kind != DocumentKind::Prop {
            self.prop_collection = None;
        } else if !theme.is_empty() {
            self.prop_collection = self.runtime.content.read(cx).workspace["props"]
                .as_array()
                .and_then(|props| props.iter().find(|prop| prop["id"] == theme))
                .map(|prop| prop["folder"].as_str().unwrap_or("").to_string());
        }
        if theme.is_empty() {
            self.kind = kind;
            self.theme_id.clear();
            self.slide_id.clear();
            self.workspace = self.runtime.content.read(cx).workspace_path.clone();
            self.document = None;
            self.status.clear();
            self.set_slide(Arc::new(Value::Null));
            self.rich = None;
            self.editor.reset();
            self.undo.clear();
            self.redo.clear();
            self.invalidate(cx);
            cx.notify();
            return;
        }
        if kind == DocumentKind::Slide && slide.is_empty() {
            self.kind = kind;
            self.theme_id = theme.into();
            self.slide_id.clear();
            self.workspace = self.runtime.content.read(cx).workspace_path.clone();
            self.document = None;
            self.set_slide(Arc::new(Value::Null));
            self.rich = None;
            self.editor.reset();
            self.undo.clear();
            self.redo.clear();
            self.invalidate(cx);
            cx.notify();
            return;
        }
        match open_document(&self.runtime, kind, theme, slide, cx) {
            Ok(document) => {
                let document = self.documents.open(document);
                if let Some(old) = &self.document {
                    self.memory.insert(old.key(), self.view);
                }
                self.kind = kind;
                self.rich = None;
                self.theme_id = theme.into();
                self.slide_id = slide.into();
                self.workspace = self.runtime.content.read(cx).workspace_path.clone();
                self.set_slide(document.slide());
                self.view = self
                    .memory
                    .get(&document.key())
                    .copied()
                    .unwrap_or_else(|| CanvasView::new(geometry::slide_size(&self.slide)));
                self.document = Some(document);
                self.editor.reset();
                self.select_only(None);
                self.gesture = Gesture::Idle;
                self.undo.clear();
                self.redo.clear();
                self.status.clear();
                self.invalidate(cx);
                self.request_raster(cx);
            }
            Err(error) => {
                self.kind = kind;
                self.theme_id = theme.into();
                self.slide_id = slide.into();
                self.workspace = self.runtime.content.read(cx).workspace_path.clone();
                self.document = None;
                self.set_slide(Arc::new(Value::Null));
                self.rich = None;
                self.editor.reset();
                self.select_only(None);
                self.gesture = Gesture::Idle;
                self.undo.clear();
                self.redo.clear();
                self.invalidate(cx);
                self.status = error;
            }
        }
        cx.notify();
    }
    pub fn open_editor(&mut self, kind: DocumentKind, cx: &mut Context<Self>) {
        if kind == DocumentKind::Ccli {
            self.open_kind(
                kind,
                orbit_host::ccli_template::ID,
                orbit_host::ccli_template::ID,
                cx,
            );
            return;
        }
        if kind == DocumentKind::Theme {
            self.open_selected(cx);
            return;
        }
        let content = self.runtime.content.read(cx);
        let owner = if kind == DocumentKind::Slide {
            content
                .items
                .get(&self.runtime.ui.read(cx).selected_library_item_id)
                .map(|item| (*item.value).clone())
        } else {
            content.workspace[kind.collection()]
                .as_array()
                .and_then(|documents| {
                    documents
                        .iter()
                        .find(|document| self.kind == kind && document["id"] == self.theme_id)
                        .or_else(|| documents.first())
                })
                .cloned()
        };
        let (owner, slide) = owner
            .map(|owner| {
                (
                    owner["id"].as_str().unwrap_or("").to_string(),
                    if kind == DocumentKind::Slide {
                        owner["slides"]
                            .as_array()
                            .and_then(|slides| slides.first())
                            .and_then(|slide| slide["id"].as_str())
                            .unwrap_or("")
                            .to_string()
                    } else {
                        owner["slide"]["id"].as_str().unwrap_or("").to_string()
                    },
                )
            })
            .unwrap_or_default();
        if kind == DocumentKind::Prop && owner.is_empty() {
            let folder = self.selected_prop_collection(cx);
            self.open_prop_collection(&folder, cx);
        } else {
            self.open_kind(kind, &owner, &slide, cx);
        }
    }
    pub(super) fn prop_collections(&self, cx: &App) -> Vec<String> {
        let workspace = &self.runtime.content.read(cx).workspace;
        crate::automation::props::collections(
            workspace["props"].as_array().map_or(&[], Vec::as_slice),
            workspace["propFolders"]
                .as_array()
                .map_or(&[], Vec::as_slice),
        )
    }

    pub(super) fn selected_prop_collection(&self, cx: &App) -> String {
        let workspace = &self.runtime.content.read(cx).workspace;
        let folder = workspace["props"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|prop| self.kind == DocumentKind::Prop && prop["id"] == self.theme_id)
            .map(|prop| prop["folder"].as_str().unwrap_or(""))
            .or(self.prop_collection.as_deref())
            .unwrap_or("");
        crate::automation::props::active(&self.prop_collections(cx), folder)
    }

    pub fn open_prop_collection(&mut self, folder: &str, cx: &mut Context<Self>) {
        self.prop_collection = Some(folder.to_string());
        let target = self.runtime.content.read(cx).workspace["props"]
            .as_array()
            .and_then(|props| {
                props
                    .iter()
                    .find(|prop| prop["folder"].as_str().unwrap_or("") == folder)
            })
            .map(|prop| {
                prop["id"]
                    .as_str()
                    .zip(prop["slide"]["id"].as_str())
                    .map(|(owner, slide)| (owner.to_string(), slide.to_string()))
                    .ok_or("The prop has no document identity.")
            });
        let (owner, slide) = match target.transpose() {
            Ok(target) => target.unwrap_or_default(),
            Err(error) => {
                self.status = error.into();
                cx.notify();
                return;
            }
        };
        self.open_kind(DocumentKind::Prop, &owner, &slide, cx);
    }
    pub fn is_active(&self) -> bool {
        self.active
    }
    pub fn kind(&self) -> DocumentKind {
        self.kind
    }
    pub(super) fn report_background_save_error(&self, cx: &mut Context<Self>) {
        if !self.active && !self.status.is_empty() {
            self.runtime.status.update(cx, |status, cx| {
                status.message = self.status.clone();
                cx.notify();
            });
        }
    }
    pub fn suspend(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.flush_rich(cx);
        if !self.saving && self.editor.base.is_some() {
            self.save((*self.slide).clone(), History::Edit, cx);
        }
        self.editor.close_after_save = false;
        self.active = false;
        self.navigation_id += 1;
        self.canvas_pointer = None;
        self.tools.close_controls();
        self.runtime
            .text_files
            .update(cx, |files, _| files.preview = Arc::new(Value::Null));
        self.cancel(window, cx);
        self.space = false;
        self.request += 1;
        self.raster_ready = false;
        self.raster_dynamic = false;
        for frame in &self.frames {
            frame.update(cx, |frame, cx| frame.release_after_present(window, cx));
        }
        true
    }
    fn canonical_changed(&mut self, cx: &mut Context<Self>) {
        if self.active && self.kind == DocumentKind::Slide && self.document_tab() == "slide" {
            cx.notify();
        }
        if self.runtime.content.read(cx).workspace_path != self.workspace {
            self.prop_collection = None;
            self.theme_slide_moves.clear();
            self.document = None;
            self.rich = None;
            self.set_slide(Arc::new(Value::Null));
            self.editor.reset();
            self.editor.close_after_save = false;
            self.editor.navigate = None;
            self.editor.pending_operation = None;
            self.editor.mask_operations.clear();
            self.editor.mask_preview = None;
            self.editor.after_slide_action = None;
            self.request += 1;
            self.save_id += 1;
            self.saving = false;
            self.gesture = Gesture::Idle;
            self.undo.clear();
            self.redo.clear();
            self.invalidate(cx);
            cx.notify();
            return;
        }
        if self.document.is_none()
            || self.saving
            || self.editor.document_preview.is_some()
            || self.pending_saves > 0
            || self.editor.base.is_some()
        {
            if self.active
                && matches!(
                    self.kind,
                    DocumentKind::Prop | DocumentKind::Stage | DocumentKind::Mask
                )
            {
                cx.notify();
            }
            return;
        }
        match open_document(&self.runtime, self.kind, &self.theme_id, &self.slide_id, cx) {
            Ok(document) if document.slide().as_ref() != self.slide.as_ref() => {
                self.document = Some(document.clone());
                self.set_slide(document.slide());
                self.rich = None;
                self.select_only(None);
                self.gesture = Gesture::Idle;
                self.undo.clear();
                self.redo.clear();
                self.request_raster(cx);
                cx.notify();
            }
            Err(error) => {
                self.document = None;
                self.request += 1;
                self.status = error;
                self.invalidate(cx);
                cx.notify();
            }
            Ok(document) => {
                self.document = Some(document);
                if self.active
                    && matches!(self.kind, DocumentKind::Slide | DocumentKind::Theme)
                    && (self.slide["mediaBackgroundId"].is_string()
                        || self.slide["actions"].as_array().is_some_and(|actions| {
                            actions
                                .iter()
                                .any(|a| a["type"] == "media" || a["type"] == "video-input")
                        }))
                {
                    self.request_raster(cx);
                    cx.notify();
                }
                if self.active
                    && matches!(
                        self.kind,
                        DocumentKind::Prop | DocumentKind::Stage | DocumentKind::Mask
                    )
                {
                    cx.notify();
                }
            }
        }
    }
    pub(super) fn select_only(&mut self, index: Option<usize>) {
        self.editor.editing_notes = false;
        self.selected = index;
        self.additional_selection.clear();
        self.selection_anchor = None;
    }

    pub(super) fn is_layer_selected(&self, index: usize) -> bool {
        self.selected == Some(index)
            || self.slide["layers"][index]["id"]
                .as_str()
                .is_some_and(|id| self.additional_selection.iter().any(|other| other == id))
    }

    pub(super) fn select_layer(&mut self, index: usize, modifiers: gpui::Modifiers) {
        let Some(id) = self.slide["layers"][index]["id"]
            .as_str()
            .map(str::to_owned)
        else {
            return;
        };
        let toggle = modifiers.control || modifiers.platform;
        let old = self.selected;
        if modifiers.shift {
            let Some(layers) = self.slide["layers"].as_array() else {
                return;
            };
            let anchor = self
                .selection_anchor
                .as_ref()
                .and_then(|id| layers.iter().position(|layer| layer["id"] == *id))
                .or(old)
                .unwrap_or(index);
            self.selection_anchor = layers[anchor]["id"].as_str().map(str::to_owned);
            if !toggle {
                self.additional_selection.clear();
            } else if let Some(old) = old {
                if let Some(id) = layers[old]["id"].as_str() {
                    self.additional_selection.push(id.to_owned());
                }
            }
            self.additional_selection.extend(
                (anchor.min(index)..=anchor.max(index))
                    .filter(|&i| i != index)
                    .filter_map(|i| layers[i]["id"].as_str().map(str::to_owned)),
            );
            self.selected = Some(index);
        } else if toggle {
            if old == Some(index) {
                self.selected = self.additional_selection.pop().and_then(|id| {
                    self.slide["layers"]
                        .as_array()?
                        .iter()
                        .position(|layer| layer["id"] == id)
                });
            } else if self.additional_selection.contains(&id) {
                self.additional_selection.retain(|other| *other != id);
            } else {
                if let Some(id) = old.and_then(|i| self.slide["layers"][i]["id"].as_str()) {
                    self.additional_selection.push(id.to_owned());
                }
                self.selected = Some(index);
            }
            self.selection_anchor = self
                .selected
                .and_then(|i| self.slide["layers"][i]["id"].as_str())
                .map(str::to_owned);
        } else {
            self.select_only(Some(index));
        }
        if let Some(primary) = self
            .selected
            .and_then(|i| self.slide["layers"][i]["id"].as_str())
        {
            self.additional_selection.retain(|id| id != primary);
        }
        self.additional_selection.sort_unstable();
        self.additional_selection.dedup();
    }

    pub(super) fn has_multiple_layers_selected(&self) -> bool {
        !self.additional_selection.is_empty()
    }

    fn distribution_objects(&self) -> Option<Vec<(usize, Bounds)>> {
        if self.saving || self.document.is_none() || self.additional_selection.len() < 2 {
            return None;
        }
        let mut objects = Vec::new();
        for (index, layer) in self.slide["layers"].as_array()?.iter().enumerate() {
            if self.is_layer_selected(index) {
                if layer["locked"] == true || layer["hidden"] == true {
                    return None;
                }
                objects.push((index, geometry::layer_bounds(layer, self.view.slide)));
            }
        }
        (objects.len() >= 3).then_some(objects)
    }

    pub(super) fn can_distribute_objects(&self) -> bool {
        self.distribution_objects().is_some()
    }

    pub(super) fn distribute_objects(
        &mut self,
        distribution: Distribution,
        cx: &mut Context<Self>,
    ) {
        let Some(mut objects) = self.distribution_objects() else {
            return;
        };
        distribution.distribute(&mut objects);
        let mut slide = (*self.slide).clone();
        let mut changed = false;
        let last = objects.len() - 1;
        for (index, bounds) in objects[1..last].iter().copied() {
            let layer = &mut slide["layers"][index];
            if bounds != geometry::layer_bounds(layer, self.view.slide) {
                *layer = geometry::patch_bounds(layer, self.view.slide, bounds);
                changed = true;
            }
        }
        if changed {
            self.editor.scope.clear();
            self.save_object_edit(slide, cx);
        }
    }

    fn removable_layer(&self, index: usize) -> bool {
        self.is_layer_selected(index)
            && !self.required_ccli_layer(index)
            && self.slide["layers"][index]["locked"] != true
    }

    /// Every slide assignment goes through here so `selected` never outlives the layer it names.
    pub(super) fn set_slide(&mut self, slide: Arc<Value>) {
        let layers = slide["layers"].as_array().map_or(0, Vec::len);
        if self.selected.is_some_and(|index| index >= layers) {
            self.select_only(None);
        }
        self.additional_selection.retain(|id| {
            slide["layers"]
                .as_array()
                .is_some_and(|layers| layers.iter().any(|layer| layer["id"] == *id))
        });
        if self.raster_inflight
            && (self.slide["background"] != slide["background"]
                || self.slide["backgroundEnabled"] != slide["backgroundEnabled"]
                || self.slide["actions"] != slide["actions"])
        {
            // Keep the displayed frame until the replacement is ready, but reject older colors.
            self.request += 1;
            self.raster_pending = true;
        }
        self.slide = slide;
    }
    fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.request += 1;
        self.raster_ready = false;
        self.raster_dynamic = false;
        self.planes = false;
        self.raster_layer = None;
        self.raster_bounds = None;
        self.raster_selection = None;
        self.dependent = false;
        for frame in &self.frames {
            frame.update(cx, |frame, cx| frame.clear(cx));
        }
    }
    fn has_clock(&self) -> bool {
        orbit_host::native_compositor::content_has_dynamic_linked_text(&self.slide)
    }
    pub(super) fn layout(
        &mut self,
        size: Point,
        origin: Point,
        scale: f32,
        cx: &mut Context<Self>,
    ) {
        let changed = self.view.viewport != size || self.view.scale_factor != scale;
        self.origin = origin;
        if changed {
            self.view.viewport = size;
            self.view.scale_factor = scale;
            self.view.slide = geometry::slide_size(&self.slide);
            if self.view.fit {
                self.view.fit_zoom();
            } else {
                self.view.clamp_pan();
            }
            if !matches!(self.gesture, Gesture::Idle) {
                self.gesture = Gesture::Idle;
            }
            self.request_raster(cx);
            cx.notify();
        }
    }
    pub(super) fn render_kind(&self) -> CanvasRenderKind {
        match self.kind {
            DocumentKind::Stage => CanvasRenderKind::Stage,
            DocumentKind::Mask => CanvasRenderKind::Mask,
            DocumentKind::Ccli => CanvasRenderKind::Ccli,
            _ => CanvasRenderKind::Presentation,
        }
    }

    pub(super) fn request_raster(&mut self, cx: &mut Context<Self>) {
        if !self.active
            || self.document.is_none()
            || self.view.viewport.x <= 0.
            || self.view.viewport.y <= 0.
        {
            return;
        }
        if self.raster_inflight {
            self.raster_pending = true;
            return;
        }
        self.raster_inflight = true;
        let size = geometry::slide_size(&self.slide);
        if self.view.slide != size {
            self.view.slide = size;
            if self.view.fit {
                self.view.fit_zoom();
            } else {
                self.view.clamp_pan();
            }
        }
        let (width, height) = self.view.raster();
        let request = self.request;
        let mut slide = self
            .media_preview_slide()
            .unwrap_or_else(|| (*self.slide).clone());
        self.runtime
            .text_files
            .update(cx, |files, _| files.preview = self.slide.clone());
        crate::state::text_files::overlay(&mut slide, &self.runtime.text_files.read(cx).entries);
        let active = self.selected.filter(|index| {
            slide["layers"]
                .get(*index)
                .is_some_and(|layer| layer["hidden"] != true)
        });
        let raster_layer = active.and_then(|index| {
            slide["layers"][index]["id"]
                .as_str()
                .map(|id| (index, id.to_string()))
        });
        let mut base =
            active.map(|index| geometry::layer_bounds(&slide["layers"][index], self.view.slide));
        if let Some((index, roundness)) = active.zip(self.gesture.roundness()) {
            super::editing::set_rectangle_roundness(&mut slide["layers"][index], roundness);
        }
        if let Some(index) = active {
            if let Some(bounds) = self.gesture_raster_bounds(index) {
                if self.has_multiple_layers_selected()
                    && matches!(self.gesture, Gesture::Moving { .. })
                {
                    self.move_selected_layers(&mut slide, index, bounds);
                }
                let layer = &slide["layers"][index];
                slide["layers"][index] = geometry::patch_bounds(layer, self.view.slide, bounds);
                base = Some(bounds);
            }
        }
        let frame_size = FrameSize { width, height };
        let text_editor = self
            .editor
            .object_text
            .as_ref()
            .filter(|editor| {
                raster_layer
                    .as_ref()
                    .is_some_and(|(_, id)| id == &editor.layer)
            })
            .map(|editor| editor.text.clone());
        let workspace = &self.runtime.content.read(cx).workspace;
        let preview_workspace = if let Some(pending) = self.pending_media() {
            crate::state::workspace::Workspace::from_value(
                serde_json::json!({"media":[pending.asset],"videoInputs":workspace["videoInputs"]}),
            )
        } else {
            workspace.clone()
        };
        let answer = self.worker.render(
            Arc::new(slide),
            self.runtime.output.read(cx).snapshot.clone(),
            preview_workspace,
            frame_size,
            active.map(|index| (index, text_editor.is_some())),
            self.render_kind(),
        );
        cx.spawn(async move |view, cx| {
            let result = answer
                .await
                .unwrap_or_else(|_| Err("The canvas raster worker stopped.".into()));
            view.update(cx, |view, cx| {
                view.raster_inflight = false;
                let mut again = std::mem::take(&mut view.raster_pending);
                if request == view.request {
                    match result {
                        Ok(raster) => {
                            if let Some(editor) = view
                                .editor
                                .object_text
                                .as_mut()
                                .filter(|editor| Some(&editor.text) == text_editor.as_ref())
                            {
                                editor.set_layout(raster.text_layout, frame_size, view.view, cx);
                            }
                            view.raster_ready = true;
                            view.raster_dynamic = raster.dynamic;
                            view.dependent = raster.dependent;
                            let was_split = view.planes;
                            view.planes = raster.images.len() == 3;
                            view.raster_layer = raster_layer;
                            view.raster_bounds = base;
                            view.raster_selection =
                                raster.selected_pixels.map(|bounds| (bounds, frame_size));
                            let offset = if view.planes { 1 } else { 0 };
                            for (index, image) in raster.images.into_iter().enumerate() {
                                view.frames[index + offset].update(cx, |frame, cx| {
                                    frame.set_source(Some(frame_size), cx);
                                    frame.set_image(image, cx);
                                });
                            }
                            if view.planes != was_split {
                                let unused = if view.planes {
                                    &view.frames[..1]
                                } else {
                                    &view.frames[1..]
                                };
                                for frame in unused {
                                    frame.update(cx, |frame, cx| frame.clear(cx));
                                }
                            }
                            again |= active == view.selected
                                && active.is_some_and(|index| {
                                    view.gesture_raster_bounds(index)
                                        .is_some_and(|bounds| Some(bounds) != base)
                                });
                            cx.notify();
                        }
                        Err(error) => {
                            view.status = error;
                            cx.notify();
                        }
                    }
                }
                if again {
                    view.request_raster(cx);
                }
            })
            .ok();
        })
        .detach();
    }
    fn editable_canvas_layer(&self) -> Option<&Value> {
        let layer = self.slide["layers"].get(self.selected?)?;
        (layer["hidden"] != true && layer["locked"] != true).then_some(layer)
    }

    pub(super) fn radius_handle(&self) -> Option<(Point, f32, f32)> {
        if self.saving || self.editor.pen_tool || self.space || self.has_multiple_layers_selected()
        {
            return None;
        }
        let layer = self.editable_canvas_layer()?;
        let value = super::editing::rectangle_roundness(layer)?;
        let bounds = self.selection_view_bounds(self.selected?);
        let (position, travel) =
            geometry::roundness_handle(bounds, self.gesture.roundness().unwrap_or(value))?;
        Some((position, value, travel))
    }

    fn shape_handle_at(&self, p: Point) -> Option<ShapeHandle> {
        if self.saving || self.editor.pen_tool || self.space || self.has_multiple_layers_selected()
        {
            return None;
        }
        self.editable_canvas_layer()?;
        if let Some((position, value, travel)) = self.radius_handle() {
            let delta = p.minus(position);
            if delta.x.abs() <= 5. && delta.y.abs() <= 5. {
                return Some(ShapeHandle::Roundness { value, travel });
            }
        }
        geometry::hit_handle(self.selection_view_bounds(self.selected?), p).map(ShapeHandle::Resize)
    }

    pub(super) fn drag_cursor(&self) -> Option<CursorStyle> {
        match self.gesture {
            Gesture::Resizing { handle, .. } => Some(resize_cursor(handle)),
            Gesture::Rounding { .. } => Some(CursorStyle::ResizeLeftRight),
            _ => None,
        }
    }

    pub(super) fn handle_cursor(&self, p: Point) -> Option<CursorStyle> {
        match self.shape_handle_at(p)? {
            ShapeHandle::Resize(handle) => Some(resize_cursor(handle)),
            ShapeHandle::Roundness { .. } => Some(CursorStyle::ResizeLeftRight),
        }
    }

    pub(super) fn down(
        &mut self,
        p: Point,
        button: MouseButton,
        modifiers: gpui::Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if matches!(button, MouseButton::Left | MouseButton::Right) {
            self.editor.object_text = None;
            self.editor.editing_notes = false;
        }
        self.focus.focus(window, cx);
        if self.editor.pen_tool && self.editor_pen_down(p, button, cx) {
            return false;
        }
        let extend = modifiers.shift || modifiers.control || modifiers.platform;
        if button == MouseButton::Left && !extend && self.node_down(p, cx) {
            return true;
        }
        if self.document.is_none() || self.saving {
            return false;
        }
        if button == MouseButton::Middle || (button == MouseButton::Left && self.space) {
            self.view.fit = false;
            self.gesture = Gesture::Panning {
                start: p,
                pan: self.view.pan,
            };
            cx.notify();
            return true;
        }
        if button == MouseButton::Right {
            if let Some(index) = geometry::hit_layer(&self.slide, self.view, p) {
                self.select_only(Some(index));
                self.request_raster(cx);
                self.editor.rows.open_menu(
                    gpui::point(gpui::px(p.x + self.origin.x), gpui::px(p.y + self.origin.y)),
                    index,
                );
                cx.notify();
            }
            return false;
        }
        if button != MouseButton::Left {
            return false;
        }
        let handle = (!extend && !self.has_multiple_layers_selected())
            .then(|| self.shape_handle_at(p))
            .flatten();
        let index = if handle.is_some() {
            self.selected
        } else {
            geometry::hit_layer(&self.slide, self.view, p)
        };
        if extend {
            if let Some(index) = index {
                self.select_layer(index, modifiers);
                self.request_raster(cx);
                cx.notify();
            }
            return false;
        }
        if let Some(index) = index
            .filter(|&index| self.has_multiple_layers_selected() && self.is_layer_selected(index))
        {
            if let Some(old) = self.selected.filter(|old| *old != index) {
                if let (Some(old), Some(active)) = (
                    self.slide["layers"][old]["id"].as_str(),
                    self.slide["layers"][index]["id"].as_str(),
                ) {
                    self.additional_selection.retain(|id| id != active);
                    self.additional_selection.push(old.to_owned());
                }
                self.selected = Some(index);
            }
        } else {
            self.select_only(index);
        }
        if let Some(index) = index {
            let layer = &self.slide["layers"][index];
            let bounds = geometry::layer_bounds(layer, self.view.slide);
            if layer["locked"] == true {
                self.request_raster(cx);
                self.status = cx.global::<Translator>().t("status.theme.objectLocked");
                cx.notify();
                return false;
            }
            self.status.clear();
            self.gesture = match handle {
                Some(ShapeHandle::Resize(handle)) => Gesture::Resizing {
                    start: p,
                    bounds,
                    current: bounds,
                    handle,
                },
                Some(ShapeHandle::Roundness { value, travel }) => Gesture::Rounding {
                    start: p,
                    original: value,
                    current: value,
                    travel,
                },
                None => Gesture::PendingMove { start: p, bounds },
            };
            if !self.raster_ready || self.raster_layer_index() != self.selected {
                self.request_raster(cx);
            }
        } else {
            self.gesture = Gesture::Idle;
            self.request_raster(cx);
        }
        cx.notify();
        index.is_some()
    }
    fn update_gesture(&mut self, p: Point) {
        let guides = &self.tools.guides;
        let anchors = guides.object_anchors();
        let objects = if (anchors.edges || anchors.centers)
            && matches!(
                self.gesture,
                Gesture::PendingMove { .. } | Gesture::Moving { .. } | Gesture::Resizing { .. }
            ) {
            geometry::other_object_bounds(&self.slide, self.view.slide, self.selected).collect()
        } else {
            Vec::new()
        };
        self.gesture.update(
            p,
            &mut self.view,
            &geometry::SnapTargets {
                slide: guides.slide,
                objects: &objects,
                anchors,
            },
        );
    }

    pub(super) fn motion(&mut self, p: Point, cx: &mut Context<Self>) {
        if self.node_motion(p, cx) {
            return;
        }
        if self.editor.pen_tool {
            self.editor.pen_preview = Some(self.view.to_slide(p));
        }
        let before = self
            .selected
            .and_then(|index| self.gesture_raster_bounds(index));
        let before_roundness = self.gesture.roundness();
        self.update_gesture(p);
        let after = self
            .selected
            .and_then(|index| self.gesture_raster_bounds(index));
        if self.gesture.roundness() != before_roundness || (after.is_some() && before != after) {
            self.request_raster(cx);
        }
        cx.notify();
    }
    pub(super) fn up(&mut self, p: Point, cx: &mut Context<Self>) {
        if self.editor.node_drag.is_some() {
            self.node_motion(p, cx);
            self.node_up(cx);
            return;
        }
        if matches!(self.gesture, Gesture::Idle) {
            return;
        }
        self.update_gesture(p);
        let roundness = match self.gesture {
            Gesture::Rounding {
                original, current, ..
            } if original != current => Some(current),
            _ => None,
        };
        let clicked = matches!(self.gesture, Gesture::PendingMove { .. });
        let change = self.gesture.finish();
        if clicked && self.has_multiple_layers_selected() {
            self.select_only(self.selected);
        }
        if let Some((index, roundness)) = self.selected.zip(roundness) {
            let mut slide = (*self.slide).clone();
            super::editing::set_rectangle_roundness(&mut slide["layers"][index], roundness);
            self.save(slide, History::Edit, cx);
        } else if let (Some((bounds, resizing)), Some(index)) = (change, self.selected) {
            let mut slide = (*self.slide).clone();
            if !resizing && self.has_multiple_layers_selected() {
                self.move_selected_layers(&mut slide, index, bounds);
            }
            slide["layers"][index] =
                geometry::patch_bounds(&slide["layers"][index], self.view.slide, bounds);
            self.save(slide, History::Edit, cx);
        } else {
            self.request_raster(cx);
            if self.editor.base.is_some() {
                self.draft((*self.slide).clone(), cx);
            }
        }
        cx.notify();
    }
    fn move_selected_layers(&self, slide: &mut Value, primary: usize, target: Bounds) {
        let origin = geometry::layer_bounds(&self.slide["layers"][primary], self.view.slide);
        if let Some(layers) = slide["layers"].as_array_mut() {
            for (i, layer) in layers.iter_mut().enumerate() {
                if i != primary
                    && self.is_layer_selected(i)
                    && layer["locked"] != true
                    && layer["hidden"] != true
                {
                    let mut bounds =
                        geometry::layer_bounds(&self.slide["layers"][i], self.view.slide);
                    bounds.x += target.x - origin.x;
                    bounds.y += target.y - origin.y;
                    *layer = geometry::patch_bounds(layer, self.view.slide, bounds);
                }
            }
        }
    }

    pub(super) fn save(&mut self, slide: Value, history: History, cx: &mut Context<Self>) {
        let Some(document) = self.document.clone() else {
            return;
        };
        if self.saving {
            return;
        }
        let document = self.documents.open(document);
        self.document = Some(document.clone());
        self.pending_saves += 1;
        self.request += 1;
        self.save_id += 1;
        let request = self.save_id;
        let key = document.key();
        let workspace = self.workspace.clone();
        let previous = self
            .editor
            .base
            .take()
            .unwrap_or_else(|| self.slide.clone());
        self.editor.edit_nonce += 1;
        match history {
            History::Edit => {
                self.undo.push(previous.clone());
                self.redo.clear();
            }
            History::Undo => {
                self.undo.pop();
                self.redo.push(previous.clone());
            }
            History::Redo => {
                self.redo.pop();
                self.undo.push(previous.clone());
            }
        }
        if matches!(history, History::Undo | History::Redo) {
            self.editor.reset();
            self.rich = None;
            self.select_only(None);
        }
        self.set_slide(Arc::new(slide.clone()));
        self.update_live_slide(cx);
        self.request_raster(cx);
        let task = document.commit(slide, cx);
        cx.spawn(async move |view, cx| {
            let result = task.await;
            view.update(cx, |view, cx| {
                view.pending_saves -= 1;
                let current = request == view.save_id
                    && view.workspace == workspace
                    && view
                        .document
                        .as_ref()
                        .is_some_and(|document| document.key() == key);
                match result {
                    Ok(document) if current => {
                        view.document = Some(view.documents.open(document.clone()));
                        if view.editor.base.is_none() && view.editor.document_preview.is_none() {
                            view.set_slide(document.slide());
                        }
                        view.status.clear();
                        view.request_raster(cx);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        if current {
                            if view.editor.base.is_none() {
                                view.editor.base = Some(previous);
                            }
                            if let Some(slide) = view.editor.document_before_slide.take() {
                                view.editor.document_preview = None;
                                view.editor.document_history = false;
                                view.editor.document_operations.clear();
                                view.set_slide(slide);
                                view.editor.scope.clear();
                            }
                            view.status = error.clone();
                            view.documents.keep_draft(&key, view.slide.clone());
                        }
                        if view.runtime.content.read(cx).workspace_path == workspace {
                            view.runtime.status.update(cx, |status, cx| {
                                status.message = error;
                                cx.notify();
                            });
                        }
                    }
                }
                if view.pending_saves == 0 && !view.saving {
                    view.flush_rich(cx);
                    if view.editor.base.is_none() {
                        view.finish_document_save(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
    pub(super) fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.release_pointer();
        self.editor.rows.objects_resize = None;
        self.node_cancel(cx);
        self.gesture = Gesture::Idle;
        self.editor.pen.clear();
        self.editor.pen_tool = false;
        if !self.saving {
            if self.editor.base.is_some() {
                self.draft((*self.slide).clone(), cx);
            } else {
                self.request_raster(cx);
            }
        }
        cx.notify();
    }
    pub(super) fn zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.view.set_zoom(zoom);
        self.request_raster(cx);
        cx.notify();
    }
    pub(super) fn wheel(&mut self, d: Point, zoom: bool, cx: &mut Context<Self>) {
        if !matches!(self.gesture, Gesture::Idle) || self.saving {
            return;
        }
        if zoom {
            self.zoom(self.view.zoom * (d.y * 0.002).exp(), cx);
        } else {
            self.view.pan.x += d.x;
            self.view.pan.y += d.y;
            self.view.fit = false;
            self.view.clamp_pan();
            cx.notify();
        }
    }
    pub(super) fn key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if orbit_ui::controls::text_entry_focused(window) {
            return;
        }
        if self.document_list_focused(window) && self.editor.dialog.is_none() {
            if let Some(shortcut) = crate::keys::shortcut_from_keystroke(&event.keystroke) {
                let mappings =
                    crate::keys::KeyMappings::from_settings(&self.runtime.output.read(cx).settings);
                let action = ["copy", "paste", "duplicate", "delete"]
                    .into_iter()
                    .find(|action| mappings.shortcut(action) == Some(shortcut.as_str()))
                    .or_else(|| {
                        super::sidebar::TEXT_STYLE_ACTIONS
                            .into_iter()
                            .find(|(_, _, keys)| {
                                self.kind != DocumentKind::Mask && *keys == shortcut
                            })
                            .map(|(_, action, _)| action)
                    });
                if let Some(action) = action {
                    self.document_list_action(action, window, cx);
                    cx.stop_propagation();
                    return;
                }
            }
        }
        if self.editor_key(event, window, cx) {
            return;
        }
        let modifier = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        match event.keystroke.key.as_str() {
            "space" => self.space = true,
            "escape" => {
                let idle = matches!(self.gesture, Gesture::Idle);
                self.cancel(window, cx);
                if idle {
                    self.select_only(None);
                }
            }
            "z" if modifier && !self.saving && matches!(self.gesture, Gesture::Idle) => {
                if event.keystroke.modifiers.shift {
                    self.redo_last(cx);
                } else if let Some(base) = self.editor.base.take() {
                    self.editor.edit_nonce += 1;
                    self.redo.push(self.slide.clone());
                    self.set_slide(base);
                    self.update_live_slide(cx);
                    self.editor.reset();
                    self.rich = None;
                    self.select_only(None);
                    self.request_raster(cx);
                } else if let Some(slide) = self.undo.last() {
                    self.save((**slide).clone(), History::Undo, cx);
                } else {
                    crate::history::change(&self.runtime, true, None, cx).detach();
                }
            }
            "y" if modifier && !self.saving && matches!(self.gesture, Gesture::Idle) => {
                self.redo_last(cx);
            }
            "delete" | "backspace" if !self.saving && matches!(self.gesture, Gesture::Idle) => {
                let mut slide = (*self.slide).clone();
                if let Some(layers) = slide["layers"].as_array_mut() {
                    let before = layers.len();
                    let mut index = 0;
                    layers.retain(|_| {
                        let keep = !self.removable_layer(index);
                        index += 1;
                        keep
                    });
                    if layers.len() != before {
                        self.select_only(None);
                        self.save(slide, History::Edit, cx);
                    }
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn redo_last(&mut self, cx: &mut Context<Self>) {
        if let Some(slide) = self.redo.last() {
            self.save((**slide).clone(), History::Redo, cx);
        } else {
            crate::history::change(&self.runtime, false, None, cx).detach();
        }
    }
    pub fn can_edit(&self, action: &str) -> bool {
        if self.saving || !matches!(self.gesture, Gesture::Idle) {
            return false;
        }
        match action {
            "undo" => !self.undo.is_empty() || self.editor.base.is_some(),
            "redo" => !self.redo.is_empty(),
            "delete" => self.slide["layers"]
                .as_array()
                .is_some_and(|layers| (0..layers.len()).any(|index| self.removable_layer(index))),
            "cut" => {
                !self.has_multiple_layers_selected()
                    && self
                        .selected
                        .is_some_and(|index| self.removable_layer(index))
            }
            "copy" | "duplicate" => self.selected.is_some() && !self.has_multiple_layers_selected(),
            "paste" => self.document.is_some(),
            "selectAll" => self.kind == DocumentKind::Slide && self.document.is_some(),
            "deselectAll" => self.selected.is_some() || self.editor.rows.slide_selection.len() > 1,
            _ => false,
        }
    }
    pub(super) fn required_ccli_layer(&self, index: usize) -> bool {
        self.kind == DocumentKind::Ccli
            && self.slide["layers"][index]["id"] == orbit_host::ccli_template::TEXT_ID
    }
    pub fn edit_command(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.document_list_focused(window)
            && matches!(action, "copy" | "paste" | "duplicate" | "delete")
        {
            self.document_list_action(action, window, cx);
            return;
        }
        // Without an edit of its own to undo, the canvas passes Undo and Redo on to the workspace history.
        if !matches!(action, "undo" | "redo") && !self.can_edit(action) {
            return;
        }
        match action {
            "undo" | "redo" | "delete" => {
                let key = match action {
                    "undo" => "ctrl-z",
                    "redo" => "ctrl-y",
                    _ => "delete",
                };
                self.key(
                    &KeyDownEvent {
                        keystroke: gpui::Keystroke::parse(key).expect("fixed edit shortcut"),
                        is_held: false,
                        prefer_character_input: false,
                    },
                    window,
                    cx,
                );
            }
            "selectAll" => {
                self.editor.rows.slide_selection = self
                    .layout_choices(cx)
                    .into_iter()
                    .map(|slide| slide.value)
                    .collect();
                cx.notify();
            }
            "deselectAll" => {
                self.editor.rows.slide_selection.clear();
                self.editor.rows.slide_anchor.clear();
                self.select_only(None);
                cx.notify();
            }
            "copy" | "cut" | "duplicate" => {
                let Some(layer) = self
                    .selected
                    .and_then(|index| self.slide["layers"].as_array()?.get(index))
                    .cloned()
                else {
                    return;
                };
                if action == "duplicate" {
                    self.paste_layer(layer, cx);
                } else {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                        serde_json::to_string(&layer).expect("layer JSON serializes"),
                    ));
                    if action == "cut" {
                        self.edit_command("delete", window, cx);
                    }
                }
            }
            "paste" => {
                if let Some(layer) = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                    .filter(|layer| {
                        layer.is_object() && layer["type"].is_string() && layer["id"].is_string()
                    })
                {
                    self.paste_layer(layer, cx);
                }
            }
            _ => {}
        }
    }
    /// The focus of the document list, for the kinds whose list has shortcuts.
    pub(super) fn document_list_focus(&self) -> Option<&FocusHandle> {
        match self.kind {
            DocumentKind::Slide => self.editor.rows.slide_focus.as_ref(),
            DocumentKind::Ccli => None,
            _ => self.editor.rows.list_focus.as_ref(),
        }
    }
    fn document_list_focused(&self, window: &Window) -> bool {
        self.document_list_focus()
            .is_some_and(|focus| focus.is_focused(window))
    }
    fn document_list_action(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.kind {
            DocumentKind::Mask => self.mask_action(&self.theme_id.clone(), action, cx),
            DocumentKind::Slide => {
                self.presentation_slide_action(&self.slide_id.clone(), action, cx)
            }
            DocumentKind::Prop | DocumentKind::Stage => {
                self.document_action(&self.theme_id.clone(), action, cx)
            }
            _ => self.theme_slide_action(&self.slide_id.clone(), action, window, cx),
        }
    }
    fn paste_layer(&mut self, mut layer: Value, cx: &mut Context<Self>) {
        let mut slide = (*self.slide).clone();
        layer["id"] = serde_json::json!(super::editing::id("layer"));
        // A copy is not part of the table that it comes from.
        if let Some(fields) = layer.as_object_mut() {
            fields.remove("buildGroup");
        }
        if self.append_layer(&mut slide, layer).is_some() {
            self.save_object_edit(slide, cx);
        }
    }
    pub(super) fn shown_bounds(&self, index: usize) -> Bounds {
        let bounds = geometry::layer_bounds(&self.slide["layers"][index], self.view.slide);
        if self.raster_layer_index() == Some(index) && self.raster_ready {
            if self.planes {
                self.gesture.current().unwrap_or(bounds)
            } else {
                self.raster_bounds.unwrap_or(bounds)
            }
        } else {
            bounds
        }
    }

    pub(super) fn selection_view_bounds(&self, index: usize) -> Bounds {
        let mut bounds = self.shown_bounds(index);
        if let (
            Some(primary),
            Gesture::Moving {
                bounds: original,
                current,
                ..
            },
        ) = (self.selected, &self.gesture)
        {
            if index != primary && self.slide["layers"][index]["locked"] != true {
                bounds.x += current.x - original.x;
                bounds.y += current.y - original.y;
            }
        }
        let origin = self.view.to_view(Point::new(bounds.x, bounds.y));
        let zoom = self.view.zoom;
        let logical = Bounds {
            x: origin.x,
            y: origin.y,
            width: bounds.width * zoom,
            height: bounds.height * zoom,
        };
        let layer = &self.slide["layers"][index];
        if self.raster_layer_index() != Some(index)
            || layer["type"] != "Shape"
            || layer["shadowEnabled"] == true
            || layer["featheringEnabled"] == true
            || layer["text"].as_str().is_some_and(|text| !text.is_empty())
            || layer["textStyle"]["linkedTextEnabled"] == true
        {
            return logical;
        }
        let (Some((paint, size)), Some((base, current))) =
            (self.raster_selection, self.plane_transform())
        else {
            return logical;
        };
        // Use the same scale and translation as the selected bitmap. The logical box still
        // includes any parts that are transparent or clipped at the edge of the slide.
        let x = |pixel| {
            origin.x
                + (pixel as f32 / size.width as f32 * self.view.slide.x - base.x)
                    * (current.width / base.width)
                    * zoom
        };
        let y = |pixel| {
            origin.y
                + (pixel as f32 / size.height as f32 * self.view.slide.y - base.y)
                    * (current.height / base.height)
                    * zoom
        };
        let left = logical.x.min(x(paint.x));
        let top = logical.y.min(y(paint.y));
        let right = (logical.x + logical.width).max(x(paint.x + paint.width));
        let bottom = (logical.y + logical.height).max(y(paint.y + paint.height));
        Bounds {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }
    fn gesture_raster_bounds(&self, index: usize) -> Option<Bounds> {
        let bounds = self.gesture.manipulating_bounds()?;
        // Resizing a bitmap magnifies rounded edges. An image cropped by the slide also cannot
        // reveal the missing pixels when its object moves back inside.
        (self.has_multiple_layers_selected()
            || matches!(self.gesture, Gesture::Resizing { .. })
            || self.raster_layer_index() != Some(index)
            || self.dependent
            || self
                .raster_bounds
                .is_some_and(|base| !base.within_slide(self.view.slide)))
        .then_some(bounds)
    }
    fn raster_layer_index(&self) -> Option<usize> {
        let (index, id) = self.raster_layer.as_ref()?;
        (self.slide["layers"][*index]["id"] == *id).then_some(*index)
    }
    pub(super) fn plane_transform(&self) -> Option<(Bounds, Bounds)> {
        let index = self.raster_layer_index()?;
        let base = self.raster_bounds?;
        let layer = self.slide["layers"].get(index)?;
        let current = self
            .gesture
            .current()
            .filter(|_| self.selected == Some(index))
            .unwrap_or_else(|| geometry::layer_bounds(layer, self.view.slide));
        Some((base, current))
    }
}
pub(super) enum History {
    Edit,
    Undo,
    Redo,
}
impl Focusable for SlideCanvas {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for SlideCanvas {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scrollbars.apply_pan(&mut self.view);
        if self.editor.object_text.as_ref().is_some_and(|editor| {
            !self
                .selected
                .and_then(|index| self.slide["layers"].get(index))
                .is_some_and(|layer| editor.matches(layer))
        }) {
            self.editor.object_text = None;
        }
        if self.focus_hook.is_none() {
            self._subscriptions
                .push(cx.observe_window_activation(window, |view, window, cx| {
                    if !window.is_window_active() {
                        view.space = false;
                        view.editor.rows.objects_resize = None;
                        if !matches!(view.gesture, Gesture::Idle) || view.editor.node_drag.is_some()
                        {
                            view.cancel(window, cx);
                        }
                    }
                }));
            self.focus_hook = Some(cx.on_focus_out(
                &self.focus.clone(),
                window,
                |view, _, window, cx| {
                    view.space = false;
                    view.editor.rows.objects_resize = None;
                    if !matches!(view.gesture, Gesture::Idle) || view.editor.node_drag.is_some() {
                        view.cancel(window, cx);
                    }
                },
            ));
        }
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let toolbar = self.canvas_toolbar(window, cx);
        let bounds = self
            .selected
            .and_then(|index| self.slide["layers"].as_array()?.get(index))
            .map(|layer| {
                self.gesture
                    .current()
                    .unwrap_or_else(|| geometry::layer_bounds(layer, self.view.slide))
            });
        let pointer = self
            .canvas_pointer
            .filter(|_| self.document.is_some())
            .map(|position| Point::new(position.x.into(), position.y.into()).minus(self.origin))
            .filter(|p| {
                p.x >= 0. && p.y >= 0. && p.x < self.view.viewport.x && p.y < self.view.viewport.y
            })
            .map(|p| self.view.to_slide(p));
        let readout = div()
            .flex()
            .flex_none()
            .gap(theme.metrics.space_xs)
            .children(
                [
                    ("X", pointer.map(|p| p.x)),
                    ("Y", pointer.map(|p| p.y)),
                    ("W", bounds.map(|b| b.width)),
                    ("H", bounds.map(|b| b.height)),
                ]
                .map(|(label, value)| {
                    let value = value.map(geometry::round);
                    div()
                        .debug_selector(move || format!("canvas-readout-{label}"))
                        .flex()
                        .flex_none()
                        .w(theme.metrics.font_sm * 5.)
                        .items_center()
                        .gap(theme.metrics.space_2xs)
                        .text_size(theme.metrics.font_sm)
                        .child(format!("{label}:"))
                        .child(
                            div()
                                .debug_selector(move || {
                                    let state = match value {
                                        Some(n) if n < 0. => "negative",
                                        Some(_) => "number",
                                        None => "empty",
                                    };
                                    format!("canvas-readout-{label}-{state}")
                                })
                                .flex_1()
                                .min_w_0()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(value.map_or_else(|| "----".into(), |n| n.to_string())),
                        )
                }),
            );
        let tools = self.editor_tools(cx);
        let notes = self.rich_panel(window, cx);
        let inspector = self.editor_inspector(window, cx);
        let inspector = if self.kind == DocumentKind::Slide {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .min_h_0()
                .w(gpui::px(self.inspector_width))
                .bg(theme.colors.panel_bg)
                .child(div().flex().flex_1().min_h_0().child(inspector))
                .child(self.slide_footer(cx))
                .into_any_element()
        } else {
            inspector
        };
        let star_points = self.canvas_star_points(window, cx);
        let surface = div()
            .relative()
            .debug_selector(|| "canvas-viewport".into())
            .size_full()
            .child(Surface::new(cx.entity()))
            .children(star_points)
            .children(self.object_text_editor(cx).map(|editor| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .overflow_hidden()
                    .child(editor)
                    .children(self.object_text_marks(cx))
            }))
            .child(
                div()
                    .absolute()
                    .top(theme.metrics.row_height * 1.5)
                    .left(theme.metrics.space_lg)
                    .right(theme.metrics.space_lg)
                    .flex()
                    .justify_center()
                    .child(tools),
            )
            .when(self.document.is_some(), |surface| {
                let inset = if self.editor.guides_hidden {
                    gpui::Point::default()
                } else {
                    gpui::point(
                        gpui::px(super::surface::RULER_LEFT),
                        gpui::px(super::surface::RULER_TOP),
                    )
                };
                surface.child(
                    div()
                        .absolute()
                        .top(inset.y)
                        .left(inset.x)
                        .right_0()
                        .bottom_0()
                        .debug_selector(|| "canvas-scrollbar-overlay".into())
                        .child(self.scrollbars.render(self.view, inset, cx)),
                )
            })
            .when(self.document.is_none(), |el| {
                el.child(
                    div()
                        .absolute()
                        .size_full()
                        .bg(theme.colors.canvas_bg)
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(theme.metrics.space_sm)
                        .p(theme.metrics.panel_padding)
                        .child(EmptyState::new(t.t("gpui.editor.empty")))
                        .when(self.kind != DocumentKind::Slide, |empty| {
                            empty.child(
                                ActionButton::new("canvas-create-document", t.t("common.new"))
                                    .variant(ButtonVariant::Primary)
                                    .disabled(
                                        (self.saving && !self.accepts_mask_list_changes())
                                            || self
                                                .runtime
                                                .content
                                                .read(cx)
                                                .workspace_path
                                                .is_empty(),
                                    )
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.new_document(window, cx)
                                    })),
                            )
                        }),
                )
            });
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .track_focus(&self.focus)
            .tab_index(0)
            .id("slide-canvas")
            .aria_label(t.t(self.kind.label()))
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(|view, event: &gpui::KeyUpEvent, _, cx| {
                if event.keystroke.key == "space" {
                    view.space = false;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.document_sidebar(window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(div().flex_1().min_h_0().child(surface))
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(theme.metrics.space_sm)
                                    .px(theme.metrics.space_xs)
                                    .h(theme.metrics.control_height)
                                    .border_t_1()
                                    .border_color(theme.colors.border)
                                    .text_size(theme.metrics.font_sm)
                                    .child(readout)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(self.status.clone()),
                                    )
                                    .child(toolbar),
                            )
                            .children(notes),
                    )
                    .child(inspector),
            )
            .children(self.canvas_zoom_menu(cx))
            .children(self.stage_source_menu(cx))
            .children(self.prop_transition_dialog(window, cx))
            .children(self.editor_dialog(window, cx))
            .children(self.object_menu(cx))
            .children(self.slide_menu(cx))
    }
}
