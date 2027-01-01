use crate::automation::slide_authoring::timer_seconds;
use crate::state::view_state::SlidesView;
mod arrangement_bar;
pub(crate) use arrangement_bar::{ArrangementBar, ArrangementSurface};
mod arrangement_manager;
pub(crate) use arrangement_manager::{Manager, ManagerSurface};
mod preview_text;
pub(crate) mod quick_edit;
use quick_edit::SlideEditor;
mod slide_menu;
mod view_options;
pub(crate) use slide_menu::edit_slides;
pub use slide_menu::SlideMenuRequest;
pub(crate) use slide_menu::{slide_menus, SlideShortcut};

use super::{
    actions,
    model::{self, Document},
};
use crate::automation::action_palette;
use crate::automation::timeline::{Target as TimelineTarget, Timeline};
use crate::{
    collections::{
        arrangements::{self, SectionEdit},
        headers,
        model::{Entry, EntryKind, Item},
        song_metadata,
    },
    media::AssetDrag,
    output::preview::{Preview, Source},
    state::{
        runtime::{Kind, Persist, Runtime},
        slices::Selected,
    },
};
use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Entity, FocusHandle, Focusable, KeyDownEvent,
    ListAlignment, ListOffset, ListState, MouseButton, Pixels, Point, Render, SharedString,
    Subscription, Window,
};
use orbit_ui::controls::{
    growing_textarea_state, input_state, textarea_state, ActionButton, ButtonVariant, ContextMenu,
    Dialog, Field, IconButton, InputEvent, InputState, MenuEntry, MenuItem, PanelHeader, Popover,
    Scrollbar, SegmentedControl, SegmentedOption, Select, SelectOption, TextInput, Textarea,
    TextareaState,
};
use orbit_ui::controls::{Backspace, Delete};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

const REFLOW_AUTOSAVE: Duration = Duration::from_millis(700);
const REFLOW_HISTORY: usize = 100;
const REFLOW_MAX_ROWS: usize = 12;
/// Painted tile bounds by (document, cue index, master slide index).
type TileBounds = Rc<RefCell<HashMap<(usize, usize, usize), gpui::Bounds<Pixels>>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MediaPlacement {
    Before,
    Background,
    After,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MediaDrop {
    document: usize,
    cue: usize,
    placement: MediaPlacement,
}

fn columns_for(size: f32) -> usize {
    (10. - size).round() as usize
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    Easy,
    Grid,
    Table,
}
impl Mode {
    fn key(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Grid => "grid",
            Self::Table => "table",
        }
    }
}
#[derive(Clone)]
enum FormKind {
    Text(String),
    NewArrangement,
    RenameArrangement(String),
    Song,
}
/// The Reflow editor's Edit button: open this slide in the slide editor.
pub struct EditSlide {
    pub item: String,
    pub slide: String,
}
pub struct ImportPlaceholder {
    pub playlist: String,
    pub entry: String,
    pub display: Option<gpui::DisplayId>,
}
impl gpui::EventEmitter<ImportPlaceholder> for CueView {}

impl gpui::EventEmitter<EditSlide> for CueView {}
/// The operator notes bar under the header: edited in place, saved when it loses focus.
struct Notes {
    item: String,
    entry: String,
    state: Entity<TextareaState>,
    _events: Subscription,
}
struct PresentationTools {
    destination: Entity<super::flow::Destination>,
    advance: Entity<super::flow::AutoAdvance>,
    transition: Entity<crate::transitions::TransitionDefaults>,
}

struct ReflowSplit {
    source: String,
    created: String,
    trimmed_prefix: String,
    before: Vec<Value>,
    saved: Option<bool>,
}

struct Form {
    kind: FormKind,
    item: String,
    fields: Vec<(&'static str, Entity<InputState>)>,
    /// One editable text per slide of the presentation, by slide id; only the Reflow form has them.
    rows: Vec<(String, Entity<TextareaState>)>,
    autosave: Option<gpui::Task<()>>,
    splits: Vec<ReflowSplit>,
    close_after_splits: bool,
    saving: bool,
    error: String,
    nonce: u64,
    _observers: Vec<Subscription>,
}

/// Keep editor dialogs visible even when the cue grid is hidden by a canvas.
pub struct Forms {
    owner: Entity<CueView>,
    _subscription: Subscription,
}

impl Forms {
    pub fn new(owner: Entity<CueView>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&owner, |_, _, cx| cx.notify());
        Self {
            owner,
            _subscription: subscription,
        }
    }
}

impl Render for Forms {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.owner
            .update(cx, |view, cx| view.form_element(cx))
            .unwrap_or_else(|| div().into_any_element())
    }
}
struct Menu {
    anchor: Point<Pixels>,
    position: Point<Pixels>,
    document: usize,
    index: usize,
}
#[derive(Clone)]
enum SlideMenuTarget {
    Cue(usize, usize),
    Reflow(String),
}

struct Press {
    start: Point<Pixels>,
    document: usize,
    sources: Vec<usize>,
    dragging: bool,
    gap: Option<usize>,
    generation: u64,
}
enum PlaylistRow {
    Marker(Box<Entry>, usize),
    Cues(usize),
    EndSpace,
}

/// The slide at the top of the list, or the start of its playlist entry without a cue.
struct ViewAnchor {
    entry: String,
    cue: Option<usize>,
}

pub struct CueView {
    runtime: Runtime,
    visible: HashMap<(usize, usize), Entity<Preview>>,
    reflow_thumbnails: HashMap<(String, String), Entity<Preview>>,
    documents: Vec<Arc<Document>>,
    rows: Vec<(usize, usize, usize)>,
    key: (u64, String, String, Option<usize>, bool, usize),
    mode: Mode,
    view_options: view_options::ViewOptions,
    columns: usize,
    size: Entity<orbit_ui::controls::SliderState>,
    transitions: Entity<crate::transitions::TransitionDefaults>,
    slide_transition: Option<Entity<crate::transitions::TransitionDefaults>>,
    slide_shortcut: Option<gpui::AnyWindowHandle>,
    text_style_clipboard: Option<Value>,
    presentation_tools: HashMap<(String, String, String), PresentationTools>,
    timeline: Option<Entity<Timeline>>,
    continuous: bool,
    selected: Vec<String>,
    marquee: Option<orbit_ui::controls::Marquee>,
    show_selection: bool,
    selection_item: String,
    selection_entry: String,
    pub(crate) selection_tools: Rc<Cell<gpui::Bounds<Pixels>>>,
    pub(crate) selection_tool_open: Rc<Cell<bool>>,
    new_slide_button: Rc<Cell<gpui::Bounds<Pixels>>>,
    anchor: Option<usize>,
    quick_edit: Option<quick_edit::Editor>,
    theme_picker: Option<Entity<crate::theme_picker::ThemePicker>>,
    menu: Option<Menu>,
    form: Option<Form>,
    notes: Option<Notes>,
    header_editor: Option<Entity<headers::Editor>>,
    pending_reflow: Option<(String, String)>,
    reflow_cursor: Option<usize>,
    reflow_selected: Vec<String>,
    reflow_anchor: Option<usize>,
    reflow_menu: Option<(Point<Pixels>, String, Point<Pixels>)>,
    reflow_scroll: gpui::ScrollHandle,
    reflow_preview_scroll: gpui::ScrollHandle,
    reflow_font: Entity<orbit_ui::controls::SliderState>,
    reflow_zoom: Entity<orbit_ui::controls::SliderState>,
    reflow_browser_item: String,
    /// Whole-presentation slide snapshots for the Reflow Undo and Redo buttons.
    reflow_undo: Vec<Value>,
    reflow_redo: Vec<Value>,
    nonce: u64,
    press: Option<Press>,
    tiles: TileBounds,
    media_drop: Option<MediaDrop>,
    arrangements_bar: ArrangementBar,
    arrangement_manager: Option<arrangement_manager::Manager>,
    /// A live take during a reorder addresses the slide by ID.
    pending_reorders: HashMap<String, usize>,
    suppress_click: bool,
    scroll: ListState,
    focus: FocusHandle,
    loaded_generation: u64,
    loading: bool,
    clipboard: Vec<Value>,
    viewport: Rc<RefCell<Option<gpui::Bounds<Pixels>>>>,
    live_key: (Value, Value, Value, Value),
    next_media: Option<gpui::Task<()>>,
    workspace: String,
    playlist_rows: Vec<PlaylistRow>,
    playlist_scroll: ListState,
    /// The playlist row whose heading stays at the top of the list.
    pinned_heading: Option<usize>,
    /// The entry and measured height of the pinned heading, including its open panels.
    pinned_size: Rc<RefCell<Option<(String, Pixels)>>>,
    /// The entries with an open timeline, notes and arrangement panel.
    open_panels: [Option<String>; 3],
    /// The entry whose panel opened since the last render.
    opened_panel: Option<String>,
    estimated_for: (bool, Pixels),
    /// The saved position, until the slides it belongs to are loaded.
    restored_top: Option<ListOffset>,
    view_anchor: Option<ViewAnchor>,
    /// The next row rebuild returns to `view_anchor`.
    keep_anchor: bool,
    list_metrics: (Pixels, Pixels),
    _subscriptions: Vec<Subscription>,
}
impl CueView {
    fn prepare_next_media(&mut self, row: usize, cx: &mut Context<Self>) {
        let (document, start, end) = self.rows[row];
        let generation = self.loaded_generation;
        let priority = self.runtime.ui.read(cx).hovered_cue_media.clone();
        // Let the current take claim its standby decoder before preparing the next cue.
        self.next_media = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = view.update(cx, |view, cx| {
                if view.loading
                    || view.loaded_generation != generation
                    || view.runtime.ui.read(cx).hovered_cue_media != priority
                {
                    return;
                }
                let Some(document) = view.documents.get(document) else {
                    return;
                };
                let live = &view.runtime.output.read(cx).live;
                let Some(index) = document.cues.get(start..end).and_then(|row| {
                    row.iter()
                        .position(|cue| model::is_presentation_live(live, document, cue))
                }) else {
                    return;
                };
                if let Some(next) = document.cues[start + index + 1..]
                    .iter()
                    .find(|cue| cue["disabled"] != true)
                {
                    actions::prepare_cue_media(&view.runtime, next, cx);
                }
            });
        }));
    }

    fn open_timeline(&mut self, target: TimelineTarget, cx: &mut Context<Self>) {
        if !self.runtime.content.read(cx).items.contains(&target.item) {
            return;
        }
        if let Some(timeline) = self.timeline.clone() {
            let next = (timeline.read(cx).target != target).then_some(target);
            cx.defer(move |cx| timeline.update(cx, |timeline, cx| timeline.close(next, cx)));
            return;
        }
        let owner = cx.weak_entity();
        self.timeline = Some(cx.new(|cx| {
            let id = cx.entity_id();
            Timeline::new(
                self.runtime.clone(),
                target,
                move |next, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        if view
                            .timeline
                            .as_ref()
                            .is_none_or(|timeline| timeline.entity_id() != id)
                        {
                            return;
                        }
                        view.timeline = None;
                        if let Some(next) = next {
                            view.open_timeline(next, cx);
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        }));
        cx.notify();
    }

    fn timeline_for(&self, document: &Document, cx: &App) -> Option<Entity<Timeline>> {
        self.timeline
            .as_ref()
            .filter(|timeline| {
                let target = &timeline.read(cx).target;
                target.item == document.item.id
                    && target.playlist == document.playlist
                    && target.entry == document.entry
            })
            .cloned()
    }

    pub fn new(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        let scroll = ListState::new(0, ListAlignment::Top, px(300.));
        scroll.set_scroll_handler(cx.listener(|view, event: &gpui::ListScrollEvent, _, _| {
            view.visible.retain(|(document, index), _| {
                event.visible_range.clone().any(|row| {
                    view.rows.get(row).is_some_and(|(doc, start, end)| {
                        doc == document && index >= start && index < end
                    })
                })
            });
        }));
        let playlist_scroll = ListState::new(0, ListAlignment::Top, px(300.));
        playlist_scroll.set_scroll_handler(cx.listener(
            |view, event: &gpui::ListScrollEvent, _, _| {
                view.visible.retain(|(document, index), _| {
                    event
                        .visible_range
                        .clone()
                        .any(|row| match view.playlist_rows.get(row) {
                            Some(PlaylistRow::Cues(row)) => {
                                view.rows.get(*row).is_some_and(|(doc, start, end)| {
                                    doc == document && index >= start && index < end
                                })
                            }
                            _ => false,
                        })
                });
            },
        ));
        let size = orbit_ui::controls::range_state(2., 8., 1., 5., cx);
        let reflow_font = orbit_ui::controls::range_state(0.75, 1.75, 0.05, 1., cx);
        let reflow_zoom = orbit_ui::controls::range_state(1., 4., 1., 2., cx);
        let size_subscription = cx.subscribe(&size, |view, _, event, cx| {
            let orbit_ui::controls::SliderEvent::Change(value) = event else {
                return;
            };
            view.remember_top_slide();
            view.columns = columns_for(value.end());
            if view.keep_anchor {
                view.rebuild_rows(cx);
            }
            cx.notify();
        });
        let subscriptions = vec![
            size_subscription,
            cx.observe(&reflow_font, |_, _, cx| cx.notify()),
            cx.observe(&reflow_zoom, |_, _, cx| cx.notify()),
            cx.observe(&runtime.content, |_, _, cx| cx.notify()),
            cx.observe(&runtime.ui, |_, _, cx| cx.notify()),
            cx.observe(&runtime.output, |_, _, cx| cx.notify()),
        ];
        let transitions = cx.new(|cx| {
            crate::transitions::TransitionDefaults::new(
                crate::transitions::Kind::Slide,
                runtime.clone(),
                cx,
            )
        });
        Self {
            runtime,
            visible: HashMap::new(),
            reflow_thumbnails: HashMap::new(),
            documents: Vec::new(),
            rows: Vec::new(),
            key: (u64::MAX, String::new(), String::new(), None, false, 0),
            mode: Mode::Easy,
            view_options: Default::default(),
            columns: 5,
            size,
            transitions,
            slide_transition: None,
            slide_shortcut: None,
            text_style_clipboard: None,
            presentation_tools: HashMap::new(),
            timeline: None,
            continuous: false,
            selected: Vec::new(),
            marquee: None,
            show_selection: false,
            selection_item: String::new(),
            selection_entry: String::new(),
            selection_tools: Rc::default(),
            selection_tool_open: Rc::default(),
            new_slide_button: Rc::default(),
            anchor: None,
            menu: None,
            quick_edit: None,
            theme_picker: None,
            form: None,
            notes: None,
            header_editor: None,
            pending_reflow: None,
            reflow_cursor: None,
            reflow_selected: Vec::new(),
            reflow_anchor: None,
            reflow_menu: None,
            reflow_scroll: gpui::ScrollHandle::new(),
            reflow_preview_scroll: gpui::ScrollHandle::new(),
            reflow_font,
            reflow_zoom,
            reflow_browser_item: String::new(),
            reflow_undo: Vec::new(),
            reflow_redo: Vec::new(),
            nonce: 0,
            press: None,
            tiles: Rc::new(RefCell::new(HashMap::new())),
            media_drop: None,
            arrangements_bar: ArrangementBar::default(),
            arrangement_manager: None,
            pending_reorders: HashMap::new(),
            suppress_click: false,
            scroll,
            focus: cx.focus_handle(),
            loaded_generation: 0,
            loading: false,
            clipboard: Vec::new(),
            viewport: Rc::new(RefCell::new(None)),
            live_key: Default::default(),
            next_media: None,
            workspace: String::new(),
            playlist_rows: Vec::new(),
            playlist_scroll,
            pinned_heading: None,
            pinned_size: Default::default(),
            open_panels: Default::default(),
            opened_panel: None,
            estimated_for: Default::default(),
            restored_top: None,
            view_anchor: None,
            keep_anchor: false,
            list_metrics: (px(0.), px(0.)),
            _subscriptions: subscriptions,
        }
    }
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let content = self.runtime.content.read(cx);
        let ui = self.runtime.ui.read(cx);
        let continuous =
            self.continuous(cx) && content.playlist(&ui.selected_playlist_id).is_some();
        if self.continuous != continuous {
            self.remember_top_slide();
            self.continuous = continuous;
        }
        let workspace = content.workspace_path.clone();
        let columns = if self.mode == Mode::Table {
            1
        } else {
            self.columns
        };
        let key = (
            content.items_generation,
            ui.selected_library_item_id.clone(),
            ui.selected_playlist_id.clone(),
            ui.selected_documents
                .first()
                .and_then(|selected| selected.index),
            self.continuous,
            columns,
        );
        if key == self.key {
            return;
        }
        if !self.loading
            && self.key.0 == key.0
            && self.key.2 == key.2
            && self.key.4 == key.4
            && (self.continuous || (self.key.1 == key.1 && self.key.3 == key.3))
        {
            let changed_columns = self.key.5 != key.5;
            if self.selection_item != key.1 {
                self.selected.clear();
                self.anchor = None;
            }
            self.key = key;
            if changed_columns {
                self.rebuild_rows(cx);
                self.visible.clear();
            }
            return;
        }
        let mut seeds = Vec::new();
        if self.continuous {
            if let Some(playlist) = content.playlist(&ui.selected_playlist_id) {
                for (index, entry) in playlist.entries.iter().enumerate() {
                    if entry.raw["hidden"] == true {
                        continue;
                    }
                    let id = if entry.kind == EntryKind::Presentation {
                        &entry.item_id
                    } else {
                        &entry.linked_item_id
                    };
                    if id.is_empty() {
                        continue;
                    }
                    let mut selection = ui.clone();
                    selection.selected_library_item_id = id.clone();
                    selection.selected_documents = vec![Selected {
                        item_id: id.clone(),
                        index: Some(index),
                    }];
                    if let Some(seed) = model::seed(content, &selection) {
                        seeds.push(seed);
                    }
                }
            }
        } else {
            if let Some(seed) = model::seed(content, ui) {
                seeds.push(seed);
            }
        }
        let same_documents = !self.loading
            && self.workspace == workspace
            && self.key.2 == key.2
            && (self.continuous || (self.key.1 == key.1 && self.key.3 == key.3))
            && self.key.4 == key.4
            && self.key.5 == key.5
            && self.documents.len() == seeds.len()
            && self
                .documents
                .iter()
                .zip(&seeds)
                .all(|(document, seed)| document.item.id == seed.item.id);
        if same_documents
            && self.documents.iter().zip(&seeds).all(|(document, seed)| {
                document.item.value == seed.item.value
                    && document.entry == seed.entry
                    && document.arrangement == seed.arrangement
                    && document.playlist == seed.playlist
            })
        {
            if self.continuous
                && content
                    .playlist(&ui.selected_playlist_id)
                    .is_some_and(|playlist| {
                        let current = playlist
                            .entries
                            .iter()
                            .enumerate()
                            .filter(|(_, entry)| entry.raw["hidden"] != true);
                        let shown = self.playlist_rows.iter().filter_map(|row| match row {
                            PlaylistRow::Marker(entry, index) => Some((*index, entry.as_ref())),
                            PlaylistRow::Cues(_) | PlaylistRow::EndSpace => None,
                        });
                        !current.eq(shown)
                    })
            {
                self.rebuild_rows(cx);
            }
            self.key = key;
            return;
        }
        // The same documents with other content are refreshed in place: the old cues and thumbnails stay on screen.
        let in_place = same_documents;
        let order_only = in_place
            && self.documents.iter().zip(&seeds).all(|(document, seed)| {
                model::same_but_order(&document.item.value, &seed.item.value)
            });
        if self.workspace != workspace
            || self.key.2 != key.2
            || (!self.continuous
                && (self.key.1 != key.1 || self.key.3 != key.3 || self.key.4 != key.4))
        {
            self.selected.clear();
            self.anchor = None;
            self.quick_edit = None;
            self.menu = None;
            self.marquee = None;
            self.press = None;
            self.documents.clear();
            self.rows.clear();
            self.scroll.reset(0);
            self.visible.clear();
            if self.workspace != workspace || !self.reflow_open() {
                self.form = None;
            }
            self.notes = None;
            self.playlist_rows.clear();
            self.playlist_scroll.reset(0);
        }
        if self.workspace != workspace || self.key.2 != key.2 {
            self.presentation_tools.clear();
            self.arrangement_manager = None;
        }
        self.workspace = workspace;
        self.key = key.clone();
        self.loading = !in_place;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_spawn(async move {
                    seeds
                        .into_iter()
                        .map(model::DocumentSeed::resolve)
                        .collect::<Result<Vec<_>, _>>()
                })
                .await;
            view.update(cx, |view, cx| {
                if view.key != key {
                    return;
                }
                view.loading = false;
                view.menu = None;
                if !in_place {
                    view.press = None;
                    view.visible.clear();
                }
                if !order_only {
                    view.loaded_generation = key.0;
                }
                match result {
                    Ok(documents) => view.documents = documents.into_iter().map(Arc::new).collect(),
                    Err(error) => {
                        view.documents.clear();
                        actions::error(&view.runtime, cx, error);
                    }
                }
                let anchored = view.rebuild_rows(cx);
                if !in_place && !anchored {
                    view.live_key = Default::default();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
    fn remember_top_slide(&mut self) {
        let (entry, row) = if self.continuous {
            match self
                .playlist_rows
                .get(self.playlist_scroll.logical_scroll_top().item_ix)
            {
                Some(PlaylistRow::Marker(entry, _)) => (Some(entry.id.clone()), None),
                Some(PlaylistRow::Cues(row)) => (None, self.rows.get(*row)),
                Some(PlaylistRow::EndSpace) | None => return,
            }
        } else {
            (
                None,
                self.rows.get(self.scroll.logical_scroll_top().item_ix),
            )
        };
        let anchor = if let Some(entry) = entry {
            ViewAnchor { entry, cue: None }
        } else {
            let Some((document, start, end)) = row.copied() else {
                return;
            };
            let Some(document) = self.documents.get(document) else {
                return;
            };
            // Keeping the same slide while it is in the top row stops repeated changes from drifting up.
            let known = self
                .view_anchor
                .as_ref()
                .filter(|anchor| anchor.entry == document.entry)
                .and_then(|anchor| anchor.cue)
                .filter(|cue| (start..end).contains(cue));
            ViewAnchor {
                entry: document.entry.clone(),
                cue: known.or((self.continuous || start > 0).then_some(start)),
            }
        };
        self.view_anchor = Some(anchor);
        self.keep_anchor = true;
    }
    /// Returns whether the list went back to the remembered slide.
    fn rebuild_rows(&mut self, cx: &App) -> bool {
        let columns = if self.mode == Mode::Table {
            1
        } else {
            self.columns
        };
        self.rows.clear();
        for (document, item) in self.documents.iter().enumerate() {
            let mut start = 0;
            for (index, cue) in item.cues.iter().enumerate() {
                let new_group = self.view_options.shown.group_slides
                    && orbit_host::authoring::slide_group_id(cue).is_some();
                if index - start == columns || new_group && index > start {
                    self.rows.push((document, start, index));
                    start = index;
                }
            }
            if start < item.cues.len() {
                self.rows.push((document, start, item.cues.len()));
            }
        }
        let restored = self.restored_top.take();
        let anchor = std::mem::take(&mut self.keep_anchor)
            .then_some(self.view_anchor.as_ref())
            .flatten()
            .filter(|_| restored.is_none());
        let anchor_row = anchor.and_then(|anchor| {
            self.rows.iter().position(|(document, start, end)| {
                self.documents[*document].entry == anchor.entry
                    && (*start..*end).contains(&anchor.cue.unwrap_or(0))
            })
        });
        let at_row = |item_ix| ListOffset {
            item_ix,
            offset_in_item: px(0.),
        };
        let top = restored
            .or(anchor_row.map(at_row))
            .unwrap_or_else(|| self.scroll.logical_scroll_top());
        let height = self.estimated_row_height(cx);
        self.scroll
            .reset_with_uniform_height(self.rows.len(), height);
        if top.item_ix < self.rows.len() {
            self.scroll.scroll_to(top);
        }
        let scroll = restored.unwrap_or_else(|| self.playlist_scroll.logical_scroll_top());
        self.playlist_rows.clear();
        if self.continuous {
            let mut documents = HashMap::new();
            for (index, document) in self.documents.iter().enumerate() {
                documents.entry(document.entry.as_str()).or_insert(index);
            }
            let mut cue_rows = vec![Vec::new(); self.documents.len()];
            for (row, (document, _, _)) in self.rows.iter().enumerate() {
                cue_rows[*document].push(row);
            }
            if let Some(playlist) = self
                .runtime
                .content
                .read(cx)
                .playlist(&self.runtime.ui.read(cx).selected_playlist_id)
            {
                for (index, entry) in playlist.entries.iter().enumerate() {
                    if entry.raw["hidden"] == true {
                        continue;
                    }
                    self.playlist_rows
                        .push(PlaylistRow::Marker(Box::new(entry.clone()), index));
                    if let Some(document) = documents.get(entry.id.as_str()) {
                        self.playlist_rows
                            .extend(cue_rows[*document].iter().copied().map(PlaylistRow::Cues));
                    }
                }
            }
        }
        if !self.playlist_rows.is_empty() {
            self.playlist_rows.push(PlaylistRow::EndSpace);
        }
        let anchor_index = anchor.and_then(|anchor| {
            self.playlist_rows.iter().position(|row| match row {
                PlaylistRow::Marker(entry, _) => anchor.cue.is_none() && entry.id == anchor.entry,
                PlaylistRow::Cues(row) => anchor.cue.is_some() && Some(*row) == anchor_row,
                PlaylistRow::EndSpace => false,
            })
        });
        let scroll = anchor_index.map_or(scroll, |item_ix| ListOffset {
            item_ix,
            offset_in_item: match self.playlist_rows[item_ix] {
                PlaylistRow::Cues(row) => -self.heading_height(row, cx),
                PlaylistRow::Marker(..) | PlaylistRow::EndSpace => px(0.),
            },
        });
        self.playlist_scroll
            .reset_with_uniform_height(self.playlist_rows.len(), height);
        if scroll.item_ix < self.playlist_rows.len() {
            self.playlist_scroll.scroll_to(scroll);
        }
        if self.continuous {
            anchor_index.is_some()
        } else {
            anchor_row.is_some()
        }
    }
    pub fn command(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading && matches!(command, "takeCue" | "editCue" | "newSlide") {
            return;
        }
        match command {
            "takeCue" => {
                if let Some((document, index)) = self.current(cx) {
                    self.take(document, index, false, cx);
                }
            }
            "nextSlide" => actions::navigate(&self.runtime, 1, cx),
            "previousSlide" => actions::navigate(&self.runtime, -1, cx),
            "clearAll" => actions::clear(&self.runtime, "all", cx),
            "clearSlide" => actions::clear(&self.runtime, "slide", cx),
            "clearMedia" => actions::clear(&self.runtime, "media", cx),
            "clearAudio" => actions::clear(&self.runtime, "music", cx),
            "clearProps" => actions::clear(&self.runtime, "props", cx),
            "clearMessages" => actions::clear(&self.runtime, "messages", cx),
            "clearAnnouncements" => actions::clear(&self.runtime, "announcements", cx),
            "newSlide" => {
                if let Some(document) =
                    model::seed(self.runtime.content.read(cx), self.runtime.ui.read(cx))
                {
                    let after = self.active_slide(&document, cx);
                    actions::add_blank_slide(
                        &self.runtime,
                        &document.item.id,
                        after.as_deref(),
                        cx,
                    );
                }
            }
            "open-ccli" => {
                let item = self.runtime.ui.read(cx).selected_library_item_id.clone();
                self.open_song_editor(&item, window, cx);
            }
            "editCue" => {
                if let Some((document, index)) = self.current(cx) {
                    let id = self.documents[document].cues[index]["id"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    self.open_form(FormKind::Text(id), document, window, cx);
                }
            }
            _ => {}
        }
    }
    pub fn edit_command(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.reflow_open() {
            match action {
                "undo" => self.reflow_history(true, window, cx),
                "redo" => self.reflow_history(false, window, cx),
                _ => {}
            }
            return;
        }
        if self.loading {
            return;
        }
        if action == "deselectAll" {
            self.selected.clear();
            self.anchor = None;
            cx.notify();
            return;
        }
        let Some((document, index)) = self.current(cx) else {
            return;
        };
        if action == "selectAll" {
            self.selection_item = self.documents[document].item.id.clone();
            self.selection_entry = self.documents[document].entry.clone();
            let mut seen = std::collections::HashSet::new();
            self.selected = self.documents[document]
                .cues
                .iter()
                .filter_map(|cue| cue["id"].as_str().map(str::to_owned))
                .filter(|id| seen.insert(id.clone()))
                .collect();
            self.show_selection = true;
            cx.notify();
        } else {
            self.context_action(document, index, action, window, cx);
        }
    }
    pub fn continuous(&self, cx: &App) -> bool {
        actions::continuous(&self.runtime, cx)
    }
    fn toggle_continuous(&mut self, cx: &mut Context<Self>) {
        let settings = crate::settings::persist::shown(&self.runtime, cx);
        let payload = crate::settings::persist::general_payload(
            &settings,
            &json!({"useContinuousPlaylist": !self.continuous(cx)}),
        );
        let task = crate::settings::persist::save(&self.runtime, cx, payload);
        cx.spawn(async move |view, cx| {
            if let Err(error) = task.await {
                view.update(cx, |view, cx| actions::error(&view.runtime, cx, error))
                    .ok();
            }
        })
        .detach();
        cx.notify();
    }
    pub fn view_state(&self, cx: &App) -> SlidesView {
        let top = self.restored_top.unwrap_or_else(|| {
            if self.continuous {
                self.playlist_scroll.logical_scroll_top()
            } else {
                self.scroll.logical_scroll_top()
            }
        });
        SlidesView {
            mode: self.mode.key().to_string(),
            size: self.size.read(cx).value().end(),
            row: top.item_ix,
            offset: f32::from(top.offset_in_item),
        }
    }
    pub fn restore_view(
        &mut self,
        saved: &SlidesView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_view(&saved.mode, cx);
        self.columns = columns_for(saved.size);
        self.size
            .update(cx, |size, cx| size.set_value(saved.size, window, cx));
        self.restored_top = Some(ListOffset {
            item_ix: saved.row,
            offset_in_item: px(saved.offset),
        });
        // The saved position replaces the jump to the restored playlist entry.
        self.runtime
            .ui
            .update(cx, |ui, _| ui.playlist_reveal = None);
        cx.notify();
    }
    pub fn view_mode(&self) -> &'static str {
        self.mode.key()
    }
    pub fn set_view(&mut self, mode: &str, cx: &mut Context<Self>) {
        let next = match mode {
            "continuous" => {
                self.toggle_continuous(cx);
                self.mode
            }
            "easy" => Mode::Easy,
            "grid" => Mode::Grid,
            "table" => Mode::Table,
            _ => return,
        };
        if self.mode != next {
            self.remember_top_slide();
            self.mode = next;
            self.visible.clear();
            self.sync_view_options(cx);
            if self.keep_anchor {
                self.rebuild_rows(cx);
            }
        }
        cx.notify();
    }

    pub fn reflow_open(&self) -> bool {
        self.form
            .as_ref()
            .is_some_and(|form| matches!(form.kind, FormKind::Text(_)))
    }
    pub fn song_editor_open(&self) -> bool {
        self.form
            .as_ref()
            .is_some_and(|form| matches!(form.kind, FormKind::Song))
    }
    pub fn close_form(&mut self, cx: &mut Context<Self>) {
        self.save_form(cx);
    }
    pub fn selected_location(&self, cx: &App) -> Option<(String, String)> {
        if self.loading {
            return None;
        }
        let (document, index) = self.current(cx)?;
        Some((
            self.documents[document].item.id.clone(),
            self.documents[document].cues[index]["id"]
                .as_str()?
                .to_string(),
        ))
    }
    pub fn request_reflow(&mut self, item: String, slide: String, cx: &mut Context<Self>) {
        self.reflow_undo.clear();
        self.reflow_redo.clear();
        self.clear_reflow_selection();
        self.pending_reflow = Some((item, slide));
        self.reflow_browser_item = self.runtime.ui.read(cx).selected_library_item_id.clone();
        cx.notify();
    }

    fn sync_reflow_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !(self.reflow_open() || self.pending_reflow.is_some())
            || self
                .form
                .as_ref()
                .is_some_and(|form| form.saving || !form.splits.is_empty())
        {
            return;
        }
        let selected = self.runtime.ui.read(cx).selected_library_item_id.clone();
        if self.reflow_browser_item == selected {
            return;
        }
        self.reflow_browser_item = selected.clone();
        let item = self.runtime.content.read(cx).items.get(&selected).cloned();
        let Some(item) = item else {
            return;
        };
        if self.form.as_ref().is_some_and(|form| form.item == item.id) {
            return;
        }
        let slide = item.value["slides"]
            .as_array()
            .and_then(|slides| slides.first())
            .and_then(|slide| slide["id"].as_str())
            .unwrap_or_default()
            .to_string();
        if let Some(task) = self.flush_reflow(cx) {
            task.detach();
        }
        self.pending_reflow = None;
        self.reflow_cursor = None;
        self.open_item_form(FormKind::Text(slide), &item, window, cx);
    }
    /// The slide a new one goes below: the highlighted selection, else the live slide, else the last clicked one.
    fn active_slide(&self, document: &model::DocumentSeed, cx: &App) -> Option<String> {
        let item = &document.item;
        let selected = (self.selection_item == item.id && self.selection_entry == document.entry)
            .then(|| self.selected.last().map(String::as_str))
            .flatten();
        let live = &self.runtime.output.read(cx).live;
        let live = (live["liveItemId"] == item.id)
            .then(|| live["liveSlideId"].as_str())
            .flatten();
        let order = if self.show_selection {
            [selected, live]
        } else {
            [live, selected]
        };
        let slides = item.value["slides"].as_array()?;
        order
            .into_iter()
            .flatten()
            .find(|id| slides.iter().any(|slide| slide["id"] == *id))
            .map(str::to_owned)
    }
    fn current(&self, cx: &App) -> Option<(usize, usize)> {
        self.documents
            .iter()
            .enumerate()
            .find_map(|(document, item)| {
                let selected = |cue: &Value| {
                    self.selection_item == item.item.id
                        && self.selection_entry == item.entry
                        && self.selected.iter().any(|id| cue["id"] == *id)
                };
                self.anchor
                    .filter(|index| item.cues.get(*index).is_some_and(selected))
                    .or_else(|| item.cues.iter().position(selected))
                    .map(|index| (document, index))
            })
            .or_else(|| {
                let ui = self.runtime.ui.read(cx);
                let content = self.runtime.content.read(cx);
                let entry = ui
                    .selected_documents
                    .first()
                    .and_then(|selected| selected.index)
                    .and_then(|index| {
                        content
                            .playlist(&ui.selected_playlist_id)?
                            .entries
                            .get(index)
                    });
                self.documents
                    .iter()
                    .enumerate()
                    .find(|(_, document)| {
                        !document.cues.is_empty()
                            && document.item.id == ui.selected_library_item_id
                            && entry.is_none_or(|entry| entry.id == document.entry)
                    })
                    .map(|(index, _)| (index, 0))
            })
    }
    fn take(&self, document: usize, index: usize, advance_builds: bool, cx: &mut App) {
        let document = &self.documents[document];
        actions::take(
            &self.runtime,
            document,
            index,
            self.pending_reorders.contains_key(&document.item.id),
            advance_builds,
            cx,
        );
    }

    fn click(
        &mut self,
        document: usize,
        index: usize,
        shift: bool,
        toggle: bool,
        cx: &mut Context<Self>,
    ) {
        if self.loading {
            return;
        }
        if self.suppress_click {
            self.suppress_click = false;
            return;
        }
        let item = &self.documents[document];
        if self.selection_item != item.item.id || self.selection_entry != item.entry {
            self.selected.clear();
            self.anchor = None;
            self.selection_item = item.item.id.clone();
            self.selection_entry = item.entry.clone();
        }
        // A plain take keeps an implicit selection for editing. The first
        // Ctrl-click on that cue should make it visible, not toggle it off.
        if toggle && !shift && !self.show_selection && self.anchor == Some(index) {
            self.selected.clear();
        }
        self.selected = model::selected_indices(
            &item.cues,
            &self.selected,
            self.anchor,
            index,
            shift,
            toggle,
        );
        self.show_selection = shift || toggle;
        if !shift || self.anchor.is_none() {
            self.anchor = Some(index);
        }
        if !shift && !toggle {
            if self.continuous {
                let target = item.clone();
                self.runtime.edit_ui(cx, |content, ui| {
                    ui.selected_playlist_id = target.playlist.clone();
                    if let Some(index) = content.playlist(&target.playlist).and_then(|playlist| {
                        playlist
                            .entries
                            .iter()
                            .position(|entry| entry.id == target.entry)
                    }) {
                        crate::collections::selection::click_entry_row(
                            content,
                            ui,
                            &target.entry,
                            index,
                            Default::default(),
                        );
                    }
                });
            }
            self.take(document, index, true, cx);
        }
        cx.notify();
    }
    /// A group letter or digit takes the first cue of that group, from anywhere in the window.
    pub fn group_hotkey(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let modifiers = &keystroke.modifiers;
        if modifiers.control || modifiers.platform || modifiers.alt {
            return false;
        }
        let Some((document, _)) = self.current(cx) else {
            return false;
        };
        let groups = self
            .runtime
            .output
            .read(cx)
            .snapshot
            .as_ref()
            .map(|s| s["groupSettings"].clone());
        let Some(index) = groups.and_then(|groups| {
            model::hotkey_target(&self.documents[document].cues, &groups, &keystroke.key)
        }) else {
            return false;
        };
        self.take(document, index, false, cx);
        true
    }
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_edit.is_some() || orbit_ui::controls::text_entry_focused(window) {
            return;
        }
        let toggle = event.keystroke.modifiers.control || event.keystroke.modifiers.platform;
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.suppress_click |= self.press.is_some();
            self.menu = None;
            self.marquee = None;
            self.press = None;
            if let Some(timeline) = &self.timeline {
                timeline.update(cx, |timeline, cx| timeline.end_slide_drag(cx));
            }
            self.selected.clear();
            self.anchor = None;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        let Some((document, current)) = self.current(cx) else {
            return;
        };
        match key {
            "enter" => self.take(document, current, false, cx),
            "up" | "down" => {
                let step = if self.mode == Mode::Table {
                    1
                } else {
                    self.columns
                };
                let adjacent = self
                    .view_options
                    .shown
                    .group_slides
                    .then(|| {
                        let row = self.rows.iter().position(|(doc, start, end)| {
                            *doc == document && (*start..*end).contains(&current)
                        })?;
                        let target = if key == "up" {
                            row.checked_sub(1)?
                        } else {
                            row + 1
                        };
                        let &(doc, start, end) = self.rows.get(target)?;
                        (doc == document).then(|| (start + current - self.rows[row].1).min(end - 1))
                    })
                    .flatten();
                let next = adjacent.unwrap_or_else(|| {
                    if key == "up" {
                        current.saturating_sub(step)
                    } else {
                        (current + step).min(self.documents[document].cues.len() - 1)
                    }
                });
                self.selection_item = self.documents[document].item.id.clone();
                self.selection_entry = self.documents[document].entry.clone();
                let anchor = self.anchor.unwrap_or(current);
                self.selected = model::selected_indices(
                    &self.documents[document].cues,
                    &self.selected,
                    Some(anchor),
                    next,
                    event.keystroke.modifiers.shift,
                    toggle,
                );
                self.show_selection = event.keystroke.modifiers.shift || toggle;
                self.anchor = Some(if event.keystroke.modifiers.shift {
                    anchor
                } else {
                    next
                });
                if let Some(row) = self
                    .rows
                    .iter()
                    .position(|(doc, start, end)| *doc == document && next >= *start && next < *end)
                {
                    self.reveal_cues(row, cx);
                }
                cx.notify();
            }
            "delete" => self.context_action(document, current, "delete", window, cx),
            "c" if toggle => self.context_action(document, current, "copy", window, cx),
            "x" if toggle => self.context_action(document, current, "cut", window, cx),
            "v" if toggle => self.context_action(document, current, "paste", window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
    fn select_area(&mut self, area: gpui::Bounds<Pixels>) {
        let tiles = self.tiles.borrow();
        let mut hits = tiles
            .iter()
            .filter(|(_, bounds)| bounds.intersects(&area))
            .map(|(&(doc, index, _), _)| (doc, index))
            .collect::<Vec<_>>();
        hits.sort_unstable();
        self.selected.clear();
        self.anchor = None;
        self.show_selection = false;
        let Some(&(doc, first)) = hits.first() else {
            return;
        };
        let item = &self.documents[doc];
        self.selection_item.clone_from(&item.item.id);
        self.selection_entry.clone_from(&item.entry);
        self.anchor = Some(first);
        let mut seen = std::collections::HashSet::new();
        for (_, index) in hits.into_iter().take_while(|(d, _)| *d == doc) {
            if let Some(id) = item.cues[index]["id"]
                .as_str()
                .filter(|id| seen.insert(*id))
            {
                self.selected.push(id.to_owned());
            }
        }
        self.show_selection = !self.selected.is_empty();
    }

    fn clear_slide_selection(&mut self, cx: &mut Context<Self>) {
        if !self.selected.is_empty() || self.anchor.is_some() {
            self.selected.clear();
            self.anchor = None;
            self.show_selection = false;
            cx.notify();
        }
    }

    pub(crate) fn toolbar_presentation(&self) -> Option<&str> {
        if self.reflow_open() {
            return self.form.as_ref().map(|form| form.item.as_str());
        }
        (!self.loading && !self.selected.is_empty()).then_some(self.selection_item.as_str())
    }

    fn selected_for(&self, item: &Document, id: &str) -> Vec<String> {
        if self.selection_item == item.item.id
            && self.selection_entry == item.entry
            && self.selected.iter().any(|selected| selected == id)
        {
            self.selected.clone()
        } else {
            vec![id.to_string()]
        }
    }

    fn context_action(
        &mut self,
        document: usize,
        index: usize,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.slide_context_action(SlideMenuTarget::Cue(document, index), action, window, cx);
    }

    fn slide_context_action(
        &mut self,
        target: SlideMenuTarget,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (item, id, ids) = match &target {
            SlideMenuTarget::Cue(document, index) => {
                let Some(document) = self.documents.get(*document) else {
                    return;
                };
                let Some(id) = document
                    .cues
                    .get(*index)
                    .and_then(|slide| slide["id"].as_str())
                else {
                    return;
                };
                (
                    document.item.clone(),
                    id.to_string(),
                    self.selected_for(document, id),
                )
            }
            SlideMenuTarget::Reflow(id) => {
                let Some(form) = self
                    .form
                    .as_ref()
                    .filter(|form| !form.saving && form.splits.is_empty())
                else {
                    return;
                };
                let Some(item) = self.runtime.content.read(cx).items.get(&form.item).cloned()
                else {
                    return;
                };
                (item, id.clone(), self.reflow_selected.clone())
            }
        };
        self.menu = None;
        self.reflow_menu = None;
        let reflow = matches!(target, SlideMenuTarget::Reflow(_));
        match action {
            "edit" => self.open_item_form(FormKind::Text(id), &item, window, cx),
            "edit-slide" if reflow => {
                self.select_reflow_row(id, false, window, cx);
                self.reflow_edit(cx);
            }
            "edit-slide" => cx.emit(EditSlide {
                item: item.id.clone(),
                slide: id,
            }),
            "shortcut" => self.open_slide_shortcut(&item, id, window, cx),
            "transitions" => self.open_slide_transition(item.id.clone(), id, ids, window, cx),
            "completion" | "remove-completion" => cx.emit(SlideMenuRequest::Actions {
                item: item.id.clone(),
                slide: id,
                section: Some(if action == "completion" {
                    "completion"
                } else {
                    "remove-completion"
                }),
                selected: ids,
            }),
            "copy-style" => self.copy_slide_style(&item, &id),
            "paste-style" => self.paste_slide_style(&item.id, &ids, cx),
            "copy" | "cut" | "duplicate" => {
                let slides = item.value["slides"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|slide| ids.iter().any(|id| slide["id"] == *id))
                    .map(|slide| {
                        if reflow {
                            if let Some((_, state)) = self.form.as_ref().and_then(|form| {
                                form.rows.iter().find(|(id, _)| slide["id"] == *id)
                            }) {
                                let text = state.read(cx).value();
                                if slide["content"].as_str() != Some(text.as_ref()) {
                                    return orbit_host::authoring::with_raw_content(slide, &text);
                                }
                            }
                        }
                        Ok(slide.clone())
                    })
                    .collect::<Result<Vec<_>, _>>();
                let slides = match slides {
                    Ok(slides) => slides,
                    Err(error) => {
                        actions::error(&self.runtime, cx, error);
                        return;
                    }
                };
                let Some(last) = slides.last() else {
                    return;
                };
                if action == "duplicate" {
                    let operation = actions::paste_operation(&last["id"], &slides);
                    if reflow {
                        self.reflow_run(operation, None, cx);
                    } else {
                        actions::save_context_edit(&self.runtime, &item.id, operation, cx).detach();
                    }
                    cx.notify();
                    return;
                }
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(if slides.len() == 1 {
                    slides[0].to_string()
                } else {
                    json!(slides).to_string()
                }));
                self.clipboard = slides;
                if action == "cut" {
                    self.delete_context_slides(&item.id, ids, reflow, cx);
                }
            }
            "paste" => {
                if !self.clipboard.is_empty() {
                    let operation = actions::paste_operation(&json!(id), &self.clipboard);
                    if reflow {
                        self.reflow_run(operation, None, cx);
                    } else {
                        actions::save_context_edit(&self.runtime, &item.id, operation, cx).detach();
                    }
                }
            }
            "delete" => self.delete_context_slides(&item.id, ids, reflow, cx),
            "enable" | "disable" => {
                actions::set_selected_enabled(&self.runtime, &item.id, ids, action == "enable", cx)
            }
            _ => {}
        }
        cx.notify();
    }
    fn delete_context_slides(
        &mut self,
        item: &str,
        ids: Vec<String>,
        reflow: bool,
        cx: &mut Context<Self>,
    ) {
        if reflow {
            self.reflow_run(json!({"type":"deleteSlides","slideIds":ids}), None, cx);
        } else {
            actions::delete_selected(&self.runtime, item, ids, cx);
            self.selected.clear();
            self.anchor = None;
        }
    }
    fn gap_from(&self, document: usize, position: Point<Pixels>) -> Option<usize> {
        let tiles = self.tiles.borrow();
        let slides = self.documents[document].item.value["slides"].as_array()?;
        let candidates = tiles
            .iter()
            .filter(|((doc, _, master), _)| *doc == document && *master < slides.len())
            .map(|((_, _, master), bounds)| (*master, *bounds));
        if self.continuous
            && (!candidates
                .clone()
                .any(|(_, bounds)| bounds.top() <= position.y)
                || !candidates
                    .clone()
                    .any(|(_, bounds)| bounds.bottom() >= position.y))
        {
            return None;
        }
        crate::gap::gap_at(position, candidates, self.mode == Mode::Table)
    }

    fn media_drop_at(
        &self,
        row: (usize, usize, usize),
        position: Point<Pixels>,
        drag: &AssetDrag,
        cx: &App,
    ) -> Option<MediaDrop> {
        if self.loading
            || self.workspace != drag.workspace
            || drag.slide_media.is_empty()
            || !self
                .viewport
                .borrow()
                .is_some_and(|bounds| bounds.contains(&position))
        {
            return None;
        }
        let (document, start, end) = row;
        let tiles = self.tiles.borrow();
        let (cue, bounds) = crate::gap::closest_tile(
            position,
            tiles
                .iter()
                .filter(|((doc, cue, _), _)| *doc == document && (start..end).contains(cue))
                .map(|((_, cue, _), bounds)| (*cue, *bounds)),
        )?;
        let (value, start, end) = if self.mode == Mode::Table {
            (position.y, bounds.top(), bounds.bottom())
        } else {
            (position.x, bounds.left(), bounds.right())
        };
        let edge = cx.theme().metrics.space_md.min((end - start) / 4.);
        let placement = if bounds.contains(&position) && value > start + edge && value < end - edge
        {
            MediaPlacement::Background
        } else if value <= (start + end) / 2. {
            MediaPlacement::Before
        } else {
            MediaPlacement::After
        };
        Some(MediaDrop {
            document,
            cue,
            placement,
        })
    }

    fn drop_media(&mut self, target: MediaDrop, drag: &AssetDrag, cx: &mut Context<Self>) {
        let Some(document) = self.documents.get(target.document) else {
            return;
        };
        let Some(slide) = document
            .cues
            .get(target.cue)
            .and_then(|cue| cue["id"].as_str())
        else {
            return;
        };
        let operation = match target.placement {
            MediaPlacement::Background => json!({
                "type":"setSlideMedia","slideId":slide,"mediaId":drag.id,
            }),
            placement => json!({
                "type":"insertMediaSlides","slideId":slide,"mediaIds":drag.slide_media.as_ref(),
                "newSlideIds":drag.slide_media.iter().map(|_| format!("media-{}", uuid::Uuid::new_v4()))
                    .collect::<Vec<_>>(),
                "placement":if placement == MediaPlacement::Before {"before"} else {"after"},
            }),
        };
        actions::drop_media(&self.runtime, &document.item.id, operation, cx);
    }
    fn finish_drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(press) = self.press.take() {
            if !self.loading && press.dragging && press.generation == self.loaded_generation {
                let document = &self.documents[press.document];
                if let Some(timeline) = self.timeline_for(document, cx) {
                    let ids: Vec<_> = press
                        .sources
                        .iter()
                        .map(|source| document.item.value["slides"][*source]["id"].clone())
                        .collect();
                    if timeline.update(cx, |timeline, cx| timeline.drop_slides(position, &ids, cx))
                    {
                        cx.notify();
                        return;
                    }
                }
                let over_viewport = self
                    .viewport
                    .borrow()
                    .is_some_and(|bounds| bounds.contains(&position));
                let target = over_viewport
                    .then(|| self.gap_from(press.document, position))
                    .flatten()
                    .and_then(|gap| model::drop_index(&press.sources, gap));
                if let Some(index) = target {
                    let item = &self.documents[press.document].item;
                    let ids: Vec<_> = press
                        .sources
                        .iter()
                        .map(|source| item.value["slides"][*source]["id"].clone())
                        .collect();
                    let item = self.documents[press.document].item.id.clone();
                    *self.pending_reorders.entry(item.clone()).or_default() += 1;
                    let saved = actions::mutate_checked(
                        &self.runtime,
                        &item,
                        json!({"type":"reorderSlides","slideIds":ids,"targetIndex":index}),
                        cx,
                    );
                    cx.spawn(async move |view, cx| {
                        let accepted = saved.await.is_some();
                        view.update(cx, |view, cx| {
                            if let std::collections::hash_map::Entry::Occupied(mut count) =
                                view.pending_reorders.entry(item)
                            {
                                *count.get_mut() -= 1;
                                if *count.get() == 0 {
                                    count.remove();
                                }
                            }

                            if view.pending_reorders.is_empty() || !accepted {
                                view.key.0 = u64::MAX;
                                cx.notify();
                            }
                        })
                        .ok();
                    })
                    .detach();
                }
            }
        }
        cx.notify();
    }
    fn card(
        &mut self,
        document: usize,
        index: usize,
        row: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = self.documents[document].clone();
        let cue = item.cues[index].clone();
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let output = &self.runtime.output.read(cx).live;
        let live = model::is_presentation_live(output, &item, &cue);
        let announcement_live = model::is_announcement_live(output, &item, &cue);
        let current_build = output["liveBuildStep"].as_u64().unwrap_or(0);
        let selected = self.selection_item == item.item.id
            && self.selection_entry == item.entry
            && self.selected.iter().any(|id| cue["id"] == *id);
        let disabled = cue["disabled"] == true || self.loading;
        let master = item.item.value["slides"]
            .as_array()
            .and_then(|slides| slides.iter().position(|slide| slide["id"] == cue["id"]))
            .unwrap_or(index);
        let neutral_group =
            item.item.value["slides"][master]["groupId"] == orbit_host::authoring::NO_GROUP;
        let group = if neutral_group {
            orbit_host::authoring::NO_GROUP.to_owned()
        } else {
            model::effective_group(&item.cues, index)
        };
        let setting = self
            .runtime
            .output
            .read(cx)
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot["groupSettings"][&group].clone())
            .unwrap_or(Value::Null);
        let (name, color) = model::group_style(&group, &setting, &item.cues, cx);
        let label = if neutral_group {
            t.t("cue.menu.group")
        } else {
            name.to_owned()
        };
        let text_view = self.mode == Mode::Easy;
        let options = &self.view_options.shown;
        let thumbnail_color = options.use_thumbnail_color.then(|| {
            options
                .thumbnail_color
                .as_deref()
                .and_then(parse_hex_color)
                .unwrap_or(theme.colors.preview_matte_bg)
        });
        let show_preview = !text_view;
        let slide_size = self.slide_size(&cue, cx);
        let snapshot = self.runtime.output.read(cx).snapshot.clone();
        let preview = snapshot.filter(|_| show_preview).map(|snapshot| {
            let host = self.runtime.host.clone();
            let frames = self.runtime.frames.clone();
            let preview = self
                .visible
                .entry((document, index))
                .or_insert_with(|| cx.new(|cx| Preview::new(host, frames, cx)))
                .clone();
            let key = format!(
                "{}:{}:{}:{}:{master}:{}",
                self.runtime.content.read(cx).workspace_path,
                self.loaded_generation,
                item.item.id,
                item.entry,
                cue["id"],
            );
            preview.update(cx, |preview, cx| {
                preview.set_source(
                    Some(Source::Cue {
                        key,
                        snapshot,
                        item: item.item.clone(),
                        index: master,
                        edited_text: None,
                        playlist_id: item.playlist.clone(),
                        transparent: true,
                    }),
                    Some(slide_size),
                    self.loaded_generation,
                    cx,
                )
            });
            preview
        });
        let table = self.mode == Mode::Table;
        let row_height = table_height(self.columns);
        let first_in_group = !group.is_empty()
            && (index == 0 || orbit_host::authoring::slide_group_id(&cue).is_some());
        let shortcut = self
            .runtime
            .output
            .read(cx)
            .snapshot
            .as_ref()
            .and_then(|snapshot| {
                model::displayed_shortcut(&item.cues, &snapshot["groupSettings"], index)
            })
            .unwrap_or_default()
            .to_string();
        let timer = timer_badge(&cue, cx);
        let media_layers = orbit_host::slide_badges::connected_visual_layers(
            &self.runtime.content.read(cx).workspace,
            &cue,
        );
        let media_missing =
            orbit_host::slide_badges::missing_media(&self.runtime.content.read(cx).workspace, &cue);
        let badge = cue_badge(index, t);
        let label = if first_in_group { label } else { String::new() };
        let mut footer =
            Some(cue_footer(&cue, index, &group, label, color, table, cx).into_any_element());
        // Only a grid tile takes the proportions of its slide; the other views have fixed cells.
        let ratio = if text_view || table {
            16. / 9.
        } else {
            self.slide_ratio(&cue, cx)
        };
        let base_font = if table {
            theme.metrics.font_md
        } else {
            theme.metrics.font_base
        };
        let font_size = options.font_size.map_or(base_font, |size| {
            theme.metrics.font_base * (f32::from(size) / 14.)
        });
        let text_color = options
            .text_color
            .as_deref()
            .and_then(parse_hex_color)
            .unwrap_or(theme.colors.text);
        let authored_color =
            (text_view && options.show_media_and_colors && cue["backgroundEnabled"] != false)
                .then(|| {
                    let slide = if cue.get("background").is_some() {
                        &cue
                    } else {
                        &cue["presentationThemeSnapshot"]
                    };
                    orbit_host::native_compositor::opaque_canvas_matte(
                        slide,
                        orbit_host::native_compositor::CanvasRenderKind::Presentation,
                    )
                    .map(gpui::rgb)
                })
                .flatten();
        let background = if table {
            options
                .table_color
                .as_deref()
                .and_then(parse_hex_color)
                .unwrap_or(theme.colors.stage_bg)
        } else if text_view {
            options
                .thumbnail_color
                .as_deref()
                .and_then(parse_hex_color)
                .or(authored_color)
                .unwrap_or(theme.colors.preview_matte_bg)
        } else {
            theme.colors.preview_matte_bg
        };
        let mut copy = (text_view || table).then(|| {
            div()
                .debug_selector(move || format!("cue-copy-{index}"))
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .p(theme.metrics.space_sm)
                // Every tile reserves the badge row, so the text starts at the same height with or without badges.
                .when(text_view, |el| el.pt(theme.metrics.font_xl))
                .child(preview_text::text(
                    cue["content"].as_str().unwrap_or("").to_string(),
                    options,
                    font_size,
                    text_color,
                ))
        });
        let mut visual = Some(
            div()
                .debug_selector(move || format!("cue-visual-{index}"))
                .relative()
                .w_full()
                .aspect_ratio(ratio)
                .flex_none()
                .overflow_hidden()
                .when_some(preview, |el, preview| {
                    el.child(crate::media::transparency_background(
                        cue["id"].as_str().unwrap_or_default(),
                        cx,
                    ))
                    .when_some(thumbnail_color, |el, color| {
                        let slide_ratio = slide_size.width as f32 / slide_size.height as f32;
                        let area = div().flex_none().aspect_ratio(slide_ratio).bg(color);
                        el.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(if slide_ratio >= ratio {
                                    area.w_full()
                                } else {
                                    area.h_full()
                                }),
                        )
                    })
                    .child(
                        div()
                            .debug_selector(move || format!("cue-picture-{index}"))
                            .absolute()
                            .size_full()
                            .child(preview),
                    )
                })
                .when(text_view, |el| {
                    el.child(div().absolute().size_full().flex().children(copy.take()))
                })
                .into_any_element(),
        );
        let tiles = self.tiles.clone();
        let dragging = self.press.as_ref().is_some_and(|press| {
            press.dragging && press.document == document && press.sources.contains(&master)
        });
        let media_target = self.media_drop.filter(|target| {
            cx.has_active_drag() && target.document == document && target.cue == index
        });
        let media_before =
            media_target.is_some_and(|target| target.placement == MediaPlacement::Before);
        let media_after =
            media_target.is_some_and(|target| target.placement == MediaPlacement::After);
        let reorder = self
            .press
            .as_ref()
            .filter(|press| press.dragging && press.document == document)
            .and_then(|press| {
                press
                    .gap
                    .filter(|gap| model::drop_index(&press.sources, *gap).is_some())
            });
        let before = media_before || reorder == Some(master);
        let after = media_after || reorder == Some(master + 1);
        let token = Rc::new((self.key.clone(), self.loaded_generation));
        let tile = div()
            .relative()
            .id(SharedString::from(format!("cue-{document}-{index}")))
            .when_some(cue["id"].as_str(), |tile, id| {
                let target = action_palette::Target::Slide(item.item.id.clone(), id.to_owned());
                let token = token.clone();
                tile.drag_over::<action_palette::Drag>(move |style, _, _, _| {
                    style.border_color(theme.colors.accent)
                })
                .on_drop::<action_palette::Drag>(cx.listener(
                    move |this, drag: &action_palette::Drag, _, cx| {
                        if !this.loading && token.0 == this.key && token.1 == this.loaded_generation
                        {
                            cx.stop_propagation();
                            cx.emit(action_palette::Request::Apply(target.clone(), drag.clone()));
                        }
                    },
                ))
            })
            .debug_selector(move || format!("cue-thumbnail-{index}"))
            .role(gpui::Role::Button)
            .aria_label(t.format("cue.selectSlide", &[("number", &(index + 1).to_string())]))
            .aria_selected(selected)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .when(table, |el| el.h(row_height).flex_row())
            .when(!table, |el| el.rounded(theme.metrics.radius_xs))
            .border_1()
            .border_color(theme.colors.border_soft)
            .when(dragging, |el| el.opacity(0.72).cursor_grabbing())
            .bg(background)
            .text_color(if disabled {
                theme.colors.disabled_text
            } else {
                theme.colors.text
            })
            .when(!text_view, |tile| {
                tile.hover(|style| style.bg(theme.colors.control_bg_hover))
            })
            .when(!dragging, |el| el.cursor_pointer())
            .when(!disabled, |tile| {
                let token = token.clone();
                tile.on_hover(cx.listener(move |this, hovered, _, cx| {
                    if *hovered
                        && !this.loading
                        && !cx.has_active_drag()
                        && token.0 == this.key
                        && token.1 == this.loaded_generation
                    {
                        this.next_media = None;
                        actions::prepare_cue_media(
                            &this.runtime,
                            &this.documents[document].cues[index],
                            cx,
                        );
                    }
                }))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let token = token.clone();
                    move |this, event: &gpui::MouseDownEvent, window, cx| {
                        if this.loading || token.0 != this.key || token.1 != this.loaded_generation
                        {
                            return;
                        }
                        this.focus.focus(window, cx);
                        this.suppress_click = false;
                        this.press = None;
                        let modifiers = event.modifiers;
                        let toggle = modifiers.control || modifiers.platform;
                        if modifiers.shift || toggle {
                            this.click(document, index, modifiers.shift, toggle, cx);
                            this.suppress_click = true;
                            return;
                        }
                        if event.click_count > 1 {
                            return;
                        }
                        let item = &this.documents[document];
                        let Some(id) = item.cues[index]["id"].as_str() else {
                            return;
                        };
                        let selected = this.selected_for(item, id);
                        let sources: Vec<_> = item.item.value["slides"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .enumerate()
                            .filter(|(_, slide)| selected.iter().any(|id| slide["id"] == *id))
                            .map(|(index, _)| index)
                            .collect();
                        if sources.is_empty() {
                            return;
                        }
                        let generation = this.loaded_generation;
                        this.press = Some(Press {
                            start: event.position,
                            document,
                            sources,
                            dragging: false,
                            gap: None,
                            generation,
                        });
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                    this.finish_drag(event.position, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let token = token.clone();
                    move |this, event: &gpui::MouseDownEvent, window, cx| {
                        if this.loading || token.0 != this.key || token.1 != this.loaded_generation
                        {
                            return;
                        }
                        let Some(bounds) =
                            this.tiles.borrow().get(&(document, index, master)).copied()
                        else {
                            return;
                        };
                        let item = &this.documents[document];
                        let id = item.cues[index]["id"].as_str().unwrap_or("");
                        let selected = this.selected_for(item, id);
                        if selected.len() == 1 {
                            this.anchor = Some(index);
                        }
                        this.selected = selected;
                        this.selection_item = item.item.id.clone();
                        this.selection_entry = item.entry.clone();
                        this.focus.focus(window, cx);
                        this.menu = Some(Menu {
                            anchor: bounds.bottom_center(),
                            position: event.position,
                            document,
                            index,
                        });
                        cx.notify();
                        cx.stop_propagation();
                    }
                }),
            )
            .on_click(cx.listener({
                let token = token.clone();
                move |this, event: &gpui::ClickEvent, _, cx| {
                    if this.loading || token.0 != this.key || token.1 != this.loaded_generation {
                        return;
                    }
                    cx.stop_propagation();
                    this.click(
                        document,
                        index,
                        event.modifiers().shift,
                        event.modifiers().control || event.modifiers().platform,
                        cx,
                    )
                }
            }))
            .when(!table, |el| {
                el.child(visual.take().unwrap())
                    .child(footer.take().unwrap())
            })
            .when(table, |el| {
                el.child(
                    div()
                        .debug_selector(move || format!("cue-number-{index}"))
                        .w(theme.metrics.tabbar_height)
                        .h_full()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(color)
                        .child((index + 1).to_string()),
                )
                .child(
                    div()
                        .w(gpui::relative(0.38))
                        .max_w(row_height * (16. / 9.))
                        .min_w(px(96.))
                        .flex_none()
                        .child(visual.take().unwrap()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .child(footer.take().unwrap())
                        .children(copy.take()),
                )
            })
            .when(
                !shortcut.is_empty()
                    || timer.is_some()
                    || media_layers.contains(&true)
                    || media_missing,
                |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(if table {
                                theme.metrics.font_xl + theme.metrics.space_xs
                            } else {
                                theme.metrics.space_xs
                            })
                            .left(if table {
                                theme.metrics.tabbar_height
                                    + row_height * (16. / 9.)
                                    + theme.metrics.space_xs
                            } else {
                                theme.metrics.space_xs
                            })
                            .flex()
                            .items_center()
                            .gap(theme.metrics.space_2xs)
                            .when(media_missing, |row| {
                                row.child(badge(
                                    "cue-media-missing",
                                    "cue.mediaMissing.help",
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(theme.metrics.space_2xs)
                                        .px(theme.metrics.space_2xs)
                                        .rounded(theme.metrics.radius_sm)
                                        .bg(theme.colors.panel_bg)
                                        .text_size(theme.metrics.font_sm)
                                        .text_color(theme.colors.warning)
                                        .child(orbit_ui::icon("clear-exclamation"))
                                        .child(t.t("cue.mediaMissing"))
                                        .into_any_element(),
                                ))
                            })
                            .when(!shortcut.is_empty(), |row| {
                                row.child(shortcut_badge(&shortcut, cx))
                            })
                            .children(timer)
                            .when(media_layers[0], |row| {
                                row.child(badge(
                                    "cue-media-background",
                                    "media.behavior.background",
                                    orbit_ui::icons::media_layer_icon(false, &theme)
                                        .into_any_element(),
                                ))
                            })
                            .when(media_layers[1], |row| {
                                row.child(badge(
                                    "cue-media-foreground",
                                    "media.behavior.foreground",
                                    orbit_ui::icons::media_layer_icon(true, &theme)
                                        .into_any_element(),
                                ))
                            })
                            .when(media_layers[2], |row| {
                                row.child(badge(
                                    "cue-video-input",
                                    "output.layer.videoInput",
                                    orbit_ui::icon("video")
                                        .text_color(theme.colors.text)
                                        .into_any_element(),
                                ))
                            }),
                    )
                },
            )
            .when(disabled, |el| el.opacity(0.55))
            .when(
                media_target.is_some_and(|target| target.placement == MediaPlacement::Background),
                |el| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .debug_selector(|| "cue-media-drop-background".into())
                            .border_2()
                            .border_color(theme.colors.accent),
                    )
                },
            )
            .child(
                gpui::canvas(
                    move |bounds, _, _| {
                        tiles.borrow_mut().insert((document, index, master), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        // The tile clips its children, so the drop marker lives on this wrapper, centred in the gap to the neighbour.
        let metrics = theme.metrics;
        let row_start = index == row.start;
        let row_end = index + 1 == row.end;
        let gap_before = if row_start {
            metrics.field_padding_x
        } else {
            metrics.panel_padding
        };
        let gap_after = if row_end {
            metrics.field_padding_x
        } else {
            metrics.panel_padding
        };
        let thickness = theme.metrics.space_2xs;
        // Rows touch in table mode. Grid frames can use the gap outside the tile.
        let frame = |width: Pixels, offset: Pixels| {
            let inset = if table { offset } else { -offset - width };
            div()
                .absolute()
                .top(inset)
                .bottom(inset)
                .left(inset)
                .right(inset)
                .border(width)
        };
        let build_steps = {
            let workspace = &self.runtime.content.read(cx).workspace;
            let layout = orbit_host::authoring::slide_theme_ref(workspace, &cue);
            orbit_host::slide_build_steps(&cue, layout)
        };
        let builds = (!build_steps.is_empty()).then(|| {
            let done = |step: u64| live && step <= current_build;
            let shown = build_steps.iter().filter(|step| done(**step)).count();
            let label = t.format(
                "build.progress",
                &[
                    ("current", &shown.to_string()),
                    ("total", &build_steps.len().to_string()),
                ],
            );
            let size = metrics.space_md;
            div()
                .id("cue-builds")
                .debug_selector(move || format!("cue-builds-{index}"))
                .aria_label(label)
                .absolute()
                .bottom(if table { thickness } else { -size / 2. })
                .left(if table {
                    metrics.tabbar_height
                } else {
                    Pixels::ZERO
                })
                .when(!table, |dots| dots.right_0())
                .when(table, |dots| dots.w(row_height * (16. / 9.)))
                .px(metrics.space_xs)
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(metrics.space_2xs)
                .children(build_steps.iter().map(|step| {
                    div()
                        .flex_none()
                        .size(size)
                        .rounded_full()
                        .border_1()
                        .border_color(theme.colors.border_strong)
                        .bg(if done(*step) {
                            theme.colors.output_live
                        } else {
                            theme.colors.border
                        })
                }))
        });
        let show_selection = selected && self.show_selection;
        let live_width = if live { thickness } else { Pixels::ZERO };
        let announcement_width = if announcement_live {
            thickness
        } else {
            Pixels::ZERO
        };
        let selection_offset = live_width + announcement_width;
        let live_offset = if table && show_selection {
            thickness
        } else {
            Pixels::ZERO
        };
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .child(tile)
            .when(live, |el| {
                el.child(frame(thickness, live_offset).border_color(theme.colors.live))
            })
            .when(announcement_live, |el| {
                el.child(
                    frame(thickness, live_offset + live_width)
                        .debug_selector(move || format!("cue-announcement-live-{index}"))
                        .border_color(theme.colors.live_announcement),
                )
            })
            .when(show_selection, |el| {
                el.child(
                    (if table {
                        frame(thickness, Pixels::ZERO).border_color(theme.colors.selected)
                    } else {
                        orbit_ui::controls::thumbnail_selection(selection_offset, cx)
                    })
                    .debug_selector(move || format!("cue-selection-{index}")),
                )
            })
            .children(builds)
            .when(before || after, |el| {
                el.child(
                    div()
                        .absolute()
                        .when(media_before || media_after, |bar| {
                            bar.debug_selector(|| "cue-media-drop-insert".into())
                        })
                        .when(!media_before && !media_after, |bar| {
                            bar.debug_selector(|| "cue-reorder-marker".into())
                        })
                        .when(table, |el| {
                            el.left_0()
                                .right_0()
                                .h(thickness)
                                .when(before, |el| el.top(-thickness / 2.))
                                .when(!before, |el| el.bottom(-thickness / 2.))
                        })
                        .when(!table, |el| {
                            el.top_0()
                                .bottom_0()
                                .w(thickness)
                                .when(before, |el| el.left(-(gap_before + thickness) / 2.))
                                .when(!before, |el| el.right(-(gap_after + thickness) / 2.))
                        })
                        .bg(theme.colors.accent),
                )
            })
            .into_any_element()
    }
    /// Rows outside the window are not measured, so the scrollbar needs a height for them.
    fn estimated_row_height(&self, cx: &App) -> Pixels {
        if self.mode == Mode::Table {
            return table_height(self.columns);
        }
        let m = cx.theme().metrics;
        let first = self
            .documents
            .first()
            .and_then(|document| document.cues.first())
            .filter(|_| self.mode == Mode::Grid);
        let ratio = first.map_or(16. / 9., |cue| self.slide_ratio(cue, cx));
        let width = self
            .viewport
            .borrow()
            .map_or(px(0.), |bounds| bounds.size.width)
            - m.scrollbar_width()
            - m.field_padding_x * 2.
            - m.panel_padding * (self.columns as f32 - 1.);
        width.max(px(0.)) / self.columns as f32 / ratio + m.row_height + m.panel_padding
    }
    /// Scrollbar drags bypass the list's scroll handler, which normally drops off-screen previews.
    fn drop_hidden_previews(&mut self) {
        let list = if self.continuous {
            &self.playlist_scroll
        } else {
            &self.scroll
        };
        if !list.is_scrollbar_dragging() {
            return;
        }
        let bottom = list.viewport_bounds().bottom();
        let shown: Vec<_> = (list.logical_scroll_top().item_ix..list.item_count())
            .take_while(|row| {
                list.bounds_for_item(*row)
                    .is_some_and(|bounds| bounds.top() < bottom)
            })
            .filter_map(|row| {
                if !self.continuous {
                    return self.rows.get(row).copied();
                }
                match self.playlist_rows.get(row) {
                    Some(PlaylistRow::Cues(row)) => self.rows.get(*row).copied(),
                    _ => None,
                }
            })
            .collect();
        self.visible.retain(|(document, index), _| {
            shown
                .iter()
                .any(|(doc, start, end)| doc == document && (start..end).contains(&index))
        });
    }
    fn cue_row(&mut self, row: usize, before_heading: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some((document, start, end)) = self.rows.get(row).copied() else {
            return div().into_any_element();
        };
        let theme = *cx.theme();
        let columns = if self.mode == Mode::Table {
            1
        } else {
            self.columns
        };
        let occurrence = self.continuous.then(|| {
            let document = &self.documents[document];
            (document.playlist.clone(), document.entry.clone())
        });
        let selected = occurrence.as_ref().is_some_and(|(playlist, entry)| {
            let ui = self.runtime.ui.read(cx);
            ui.selected_playlist_id == *playlist
                && ui
                    .selected_documents
                    .first()
                    .and_then(|row| row.index)
                    .and_then(|index| {
                        self.runtime
                            .content
                            .read(cx)
                            .playlist(playlist)?
                            .entries
                            .get(index)
                    })
                    .is_some_and(|selected| selected.id == *entry)
        });
        div()
            .id(("cue-row", row))
            .w_full()
            .flex()
            .on_drag_move::<AssetDrag>(cx.listener(
                move |view, event: &gpui::DragMoveEvent<AssetDrag>, _, cx| {
                    let position = event.event.position;
                    let painted_row = (document, start, end);
                    let target = if event.bounds.contains(&position) {
                        view.media_drop_at(painted_row, position, event.drag(cx), cx)
                    } else if view.media_drop.is_some_and(|known| {
                        known.document != document || !(start..end).contains(&known.cue)
                    }) {
                        return;
                    } else {
                        None
                    };
                    if view.media_drop != target {
                        view.media_drop = target;
                        cx.notify();
                    }
                },
            ))
            .on_drop::<AssetDrag>(cx.listener(move |view, drag: &AssetDrag, window, cx| {
                view.media_drop = None;
                if let Some(target) =
                    view.media_drop_at((document, start, end), window.mouse_position(), drag, cx)
                {
                    view.drop_media(target, drag, cx);
                }
                cx.notify();
            }))
            .when(before_heading, |row| row.pb(theme.metrics.space_sm))
            .when(
                self.mode == Mode::Table
                    && self.view_options.shown.group_slides
                    && start > 0
                    && orbit_host::authoring::slide_group_id(&self.documents[document].cues[start])
                        .is_some(),
                |row| row.pt(theme.metrics.space_sm),
            )
            .when(selected, |row| row.bg(theme.colors.selected.opacity(0.20)))
            .when_some(occurrence, |row, (playlist, entry)| {
                row.debug_selector({
                    let entry = entry.clone();
                    move || format!("cue-playlist-slide-row-{entry}-{start}")
                })
                .on_click(cx.listener(move |view, event, window, cx| {
                    let index =
                        view.runtime
                            .content
                            .read(cx)
                            .playlist(&playlist)
                            .and_then(|list| {
                                list.entries
                                    .iter()
                                    .position(|candidate| candidate.id == entry)
                            });
                    if let Some(index) = index {
                        view.select_playlist_area(&playlist, &entry, index, event, window, cx);
                    }
                }))
            })
            .when(self.mode != Mode::Table, |el| {
                el.gap(theme.metrics.panel_padding)
                    .px(theme.metrics.field_padding_x)
                    .pt(theme.metrics.panel_padding)
            })
            .children(
                (start..end)
                    .map(|index| self.card(document, index, start..end, cx))
                    .collect::<Vec<_>>(),
            )
            .children((end - start..columns).map(|_| div().flex_1().min_w_0()))
            .into_any_element()
    }

    fn select_playlist_area(
        &mut self,
        playlist: &str,
        entry: &str,
        index: usize,
        event: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        if self.selection_entry != entry {
            self.selected.clear();
            self.anchor = None;
        }
        self.runtime.edit_ui(cx, |content, ui| {
            if ui.selected_playlist_id == playlist {
                crate::collections::selection::click_entry_row(
                    content,
                    ui,
                    entry,
                    index,
                    crate::collections::selection::Modifiers {
                        range: event.modifiers().shift,
                        toggle: event.modifiers().control || event.modifiers().platform,
                    },
                );
            }
        });
        cx.notify();
    }
    /// The height the pinned heading covers above a slide row. Another entry's panels are added once measured.
    fn heading_height(&self, row: usize, cx: &App) -> Pixels {
        let entry = &self.documents[self.rows[row].0].entry;
        self.pinned_size
            .borrow()
            .as_ref()
            .filter(|(pinned, _)| pinned == entry)
            .map_or(cx.theme().metrics.header_height, |(_, height)| *height)
    }
    /// Reveals the row together with the one after it, so the upcoming slide is visible.
    fn reveal_cues(&self, row: usize, cx: &App) {
        // The row itself goes last: it wins when both do not fit.
        for row in [row + 1, row] {
            if self.continuous {
                if let Some(index) = self
                    .playlist_rows
                    .iter()
                    .position(|entry| matches!(entry, PlaylistRow::Cues(index) if *index == row))
                {
                    reveal_row(&self.playlist_scroll, index, self.heading_height(row, cx));
                }
            } else if row < self.rows.len() {
                reveal_row(&self.scroll, row, px(0.));
            }
        }
    }
    fn reveal_playlist_selection(&self, cx: &mut Context<Self>) {
        let ui = self.runtime.ui.read(cx);
        let Some((playlist, entry_id)) = &ui.playlist_reveal else {
            return;
        };
        let row = (self.continuous && playlist == &ui.selected_playlist_id)
            .then(|| {
                self.playlist_rows.iter().position(
                    |row| matches!(row, PlaylistRow::Marker(entry, _) if &entry.id == entry_id),
                )
            })
            .flatten();
        if !self.continuous || playlist != &ui.selected_playlist_id || row.is_some() {
            self.runtime
                .ui
                .update(cx, |ui, _| ui.playlist_reveal = None);
        }
        if let Some(row) = row {
            self.playlist_scroll.scroll_to(gpui::ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            });
        }
    }

    fn placeholder_actions(
        &self,
        header: PanelHeader,
        playlist: &str,
        entry: &Entry,
        cx: &Context<Self>,
    ) -> PanelHeader {
        let t = *cx.global::<Translator>();
        let runtime = self.runtime.clone();
        let entry_id = entry.id.clone();
        let playlist = playlist.to_string();
        if entry.linked_document().is_some() {
            return header.action(
                IconButton::new(
                    format!("cue-unlink-{entry_id}"),
                    "x",
                    t.t("cue.placeholder.unlink"),
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    crate::collections::document_actions::link_placeholder(
                        &runtime, cx, &playlist, &entry_id, "",
                    )
                    .detach();
                }),
            );
        }
        let owner = cx.weak_entity();
        let target = (playlist.clone(), entry_id.clone());
        let create = (runtime.clone(), playlist.clone(), entry_id.clone());
        header
            .action(
                IconButton::new(
                    format!("cue-create-{entry_id}"),
                    "plus",
                    t.t("collections.menu.newPresentation"),
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    crate::collections::documents::open_presentation_for_placeholder(
                        &create.0,
                        cx,
                        create.1.clone(),
                        create.2.clone(),
                    );
                }),
            )
            .action(
                IconButton::new(
                    format!("cue-import-{entry_id}"),
                    "download",
                    t.t("fileImport.title"),
                )
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let display = window.display(cx).map(|d| d.id());
                    let _ = owner.update(cx, |_, cx| {
                        cx.emit(ImportPlaceholder {
                            playlist: target.0.clone(),
                            entry: target.1.clone(),
                            display,
                        })
                    });
                }),
            )
            .action(
                IconButton::new(
                    format!("cue-link-{entry_id}"),
                    "search",
                    t.t("cue.placeholder.linkPresentation"),
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    crate::collections::search::open_placeholder_search(
                        &runtime,
                        cx,
                        playlist.clone(),
                        entry_id.clone(),
                    );
                }),
            )
    }

    fn presentation_header_actions(
        &mut self,
        header: PanelHeader,
        document: &Document,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PanelHeader {
        let item = document.item.id.clone();
        let entry = document.entry.clone();
        let playlist = document.playlist.clone();
        let timeline_open = self.timeline_for(document, cx).is_some();
        let runtime = self.runtime.clone();
        let tools = self
            .presentation_tools
            .entry((playlist.clone(), entry.clone(), item.clone()))
            .or_insert_with(|| {
                let destination = cx.new(|cx| {
                    let mut control = super::flow::Destination::new(runtime.clone(), cx);
                    control.item_id = item.clone();
                    control
                });
                let advance = cx.new(|cx| {
                    let mut control = super::flow::AutoAdvance::new(runtime.clone(), window, cx);
                    control.item_id = item.clone();
                    control
                });
                let transition = cx.new(|cx| {
                    let mut control = crate::transitions::TransitionDefaults::new(
                        crate::transitions::Kind::Slide,
                        runtime.clone(),
                        cx,
                    );
                    control.item_id = Some(item.clone());
                    control
                });
                PresentationTools {
                    destination,
                    advance,
                    transition,
                }
            });
        let t = *cx.global::<Translator>();
        let notes_open = self
            .notes
            .as_ref()
            .is_some_and(|notes| notes.item == item && notes.entry == entry);
        let notes_id =
            index.map_or_else(|| "cue-toolbar-1".into(), |_| format!("cue-notes-{entry}"));
        let arrangement_id = index.map_or_else(
            || "cue-toolbar-2".into(),
            |_| format!("cue-arrangement-{entry}"),
        );
        let timeline_id = index.map_or_else(
            || "cue-timeline".into(),
            |_| format!("cue-timeline-{entry}"),
        );
        let timeline_target = TimelineTarget::from(document);
        let timeline = IconButton::new(timeline_id, "timeline", t.t("automation.timeline.title"))
            .selected(timeline_open)
            .on_click(cx.listener(move |view, _, _, cx| {
                cx.stop_propagation();
                view.open_timeline(timeline_target.clone(), cx);
            }));
        let notes = {
            let (item, entry) = (item.clone(), entry.clone());
            IconButton::new(notes_id, "notes", t.t("cue.operatorNotes"))
                .selected(notes_open)
                .on_click(cx.listener(move |view, _, window, cx| {
                    cx.stop_propagation();
                    view.toggle_item_notes(&item, &entry, window, cx);
                }))
        };
        let arrangement = IconButton::new(arrangement_id, "list", t.t("arrangements.edit"))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let open = runtime
                    .ui
                    .read(cx)
                    .arrangement_editor
                    .as_ref()
                    .is_some_and(|editor| editor.item_id == item);
                if open {
                    arrangements::close_arrangement_editor(&runtime, cx);
                } else {
                    if let Some(index) = index {
                        runtime.edit_ui(cx, |content, ui| {
                            if ui.selected_playlist_id == playlist {
                                crate::collections::selection::click_entry_row(
                                    content,
                                    ui,
                                    &entry,
                                    index,
                                    Default::default(),
                                );
                            }
                        });
                    }
                    arrangements::open_arrangement_editor(&runtime, cx, &item);
                }
            });
        let theme = cx.theme();
        let separator = |selector: &'static str| {
            div()
                .debug_selector(move || selector.into())
                .flex_none()
                .w(theme.metrics.space_2xs)
                .h(theme.metrics.control_height_compact - theme.metrics.space_sm)
                .bg(theme.colors.text_subtle)
        };
        header
            .action(tools.advance.clone())
            .action(separator("cue-advance-separator"))
            .action(notes)
            .action(arrangement)
            .action(timeline)
            .action(separator("cue-destination-separator"))
            .action(tools.destination.clone())
            .action(tools.transition.clone())
    }

    fn playlist_heading(
        &mut self,
        entry: Entry,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let runtime = self.runtime.clone();
        let document = self
            .documents
            .iter()
            .find(|doc| doc.entry == entry.id)
            .cloned();
        let title = document.as_ref().map_or_else(
            || {
                if entry.title.is_empty() {
                    t.t(if entry.kind == EntryKind::Header {
                        "cue.playlist.header"
                    } else {
                        "cue.playlist.placeholder"
                    })
                } else {
                    entry.title.clone()
                }
            },
            |doc| doc.item.display_title(&doc.arrangement),
        );
        let mut header = PanelHeader::new(title);
        let ui = runtime.ui.read(cx);
        let playlist = ui.selected_playlist_id.clone();
        let selected = ui.selected_documents.first().and_then(|row| row.index) == Some(index);
        let mut notes = None;
        let mut arrangement = None;
        let mut timeline = None;
        if entry.kind == EntryKind::Placeholder {
            header = self.placeholder_actions(header, &playlist, &entry, cx);
        }
        if let Some(doc) = &document {
            header = self.presentation_header_actions(header, doc, Some(index), window, cx);
            timeline = self.timeline_for(doc, cx);
            if selected {
                arrangement = self.arrangement_panel(doc, cx);
            }
            if self
                .notes
                .as_ref()
                .is_some_and(|notes| notes.entry == entry.id)
            {
                notes = self.notes_element(cx);
            }
        }
        if entry.kind == EntryKind::Header {
            let actions = headers::actions(&entry);
            let shared = json!({"type":"playlist-header","playlistId":playlist,"entryId":entry.id});
            let trigger = runtime.clone();
            let settings = runtime.clone();
            let id = entry.id.clone();
            let request = headers::Request {
                playlist: playlist.clone(),
                entry: id.clone(),
            };
            let editor = self
                .header_editor
                .as_ref()
                .filter(|editor| editor.read(cx).request == request)
                .cloned();
            let toggle_request = request.clone();
            let settings_button = IconButton::new(
                format!("cue-header-settings-{id}"),
                "settings",
                t.t("playlistHeader.settings"),
            )
            .selected(editor.is_some())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                headers::toggle(&settings, cx, toggle_request.clone());
            });
            let dismiss_runtime = runtime.clone();
            let popover = Popover::new(format!("cue-header-popover-{id}"), settings_button)
                .anchor(gpui::Anchor::TopRight)
                .on_dismiss(move |_, _, cx| headers::close(&dismiss_runtime, cx, &request))
                .when_some(editor, Popover::content);
            header = header
                .prominent()
                .action(
                    ActionButton::new(
                        format!("cue-header-trigger-{id}"),
                        t.t("playlistHeader.trigger"),
                    )
                    .compact()
                    .disabled(actions.is_empty())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        crate::cues::actions::share_action(&trigger, shared.clone(), cx);
                        crate::automation::run_operator(&trigger, actions.clone(), cx);
                    }),
                )
                .action(popover);
        }
        let theme = *cx.theme();
        let header_color = if entry.kind == EntryKind::Header {
            orbit_ui::controls::data_color(if entry.color.is_empty() {
                orbit_ui::controls::DEFAULT_HEADER_COLOR
            } else {
                &entry.color
            })
        } else {
            theme.colors.border
        };
        let stripe = if selected {
            theme.colors.selected
        } else {
            header_color
        };
        if entry.kind != EntryKind::Presentation && document.is_none() {
            header = header.contrast();
        }
        if entry.kind == EntryKind::Header
            && !entry.color.is_empty()
            && entry.color != "transparent"
        {
            header = header.section_tint(header_color);
        }
        div()
            .id(SharedString::from(format!(
                "cue-playlist-heading-{}",
                entry.id
            )))
            .debug_selector({
                let id = entry.id.clone();
                move || format!("cue-playlist-heading-{id}")
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("playlist-heading-select")
                    .on_click(cx.listener(move |view, event, window, cx| {
                        view.select_playlist_area(&playlist, &entry.id, index, event, window, cx);
                    }))
                    .border_l(theme.metrics.space_xs)
                    .border_color(stripe)
                    .child(header),
            )
            .children(arrangement)
            .children(timeline)
            .children(notes)
            .into_any_element()
    }

    /// The entries whose timeline, notes and arrangement panels are open below their heading.
    fn panel_entries(&self, cx: &App) -> [Option<String>; 3] {
        let arrangement = self
            .runtime
            .ui
            .read(cx)
            .arrangement_editor
            .as_ref()
            .and_then(|editor| {
                self.arrangement_document(cx)
                    .filter(|document| document.item.id == editor.item_id)
            });
        [
            self.timeline
                .as_ref()
                .map(|timeline| timeline.read(cx).target.entry.clone()),
            self.notes.as_ref().map(|notes| notes.entry.clone()),
            arrangement.map(|document| document.entry),
        ]
    }

    fn sync_pinned_heading(&mut self, cx: &App) {
        self.pinned_heading = (0..self.playlist_rows.len())
            .take(self.playlist_scroll.logical_scroll_top().item_ix + 1)
            .rev()
            .find(|row| matches!(self.playlist_rows[*row], PlaylistRow::Marker(..)));
        let panels = self.panel_entries(cx);
        self.opened_panel = panels
            .iter()
            .zip(&self.open_panels)
            .find(|(now, before)| now.is_some() && now != before)
            .and_then(|(now, _)| now.clone());
        if panels != self.open_panels {
            self.open_panels = panels;
            self.playlist_scroll
                .remeasure_items(0..self.playlist_rows.len());
        }
    }

    /// The heading and open panels of the entry at the top of the list, pushed up by the next heading.
    /// The first element goes before the list and measures them, the second goes after it and draws them.
    fn pinned_heading_elements(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<[AnyElement; 2]> {
        let row = self.pinned_heading?;
        let Some(PlaylistRow::Marker(entry, index)) = self.playlist_rows.get(row) else {
            return None;
        };
        let (entry, index) = (entry.as_ref().clone(), *index);
        let next = self.playlist_rows[row + 1..]
            .iter()
            .position(|row| matches!(row, PlaylistRow::Marker(..)))
            .map(|offset| row + 1 + offset);
        let theme = *cx.theme();
        let entry_id = entry.id.clone();
        let heading = Rc::new(RefCell::new(
            div()
                .w_full()
                .bg(theme.colors.panel_bg)
                .block_mouse_except_scroll()
                .child(self.playlist_heading(entry, index, window, cx))
                .into_any_element(),
        ));
        let space = |bounds: gpui::Bounds<Pixels>| {
            gpui::size(
                gpui::AvailableSpace::Definite(bounds.size.width),
                gpui::AvailableSpace::MinContent,
            )
        };
        let layer = |canvas: AnyElement| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right(theme.metrics.scrollbar_width())
                .overflow_hidden()
                .child(canvas)
                .into_any_element()
        };
        let measured = heading.clone();
        let pinned_size = self.pinned_size.clone();
        let list = self.playlist_scroll.clone();
        let measure = gpui::canvas(
            move |bounds, window, cx| {
                let height = measured
                    .borrow_mut()
                    .layout_as_root(space(bounds), window, cx)
                    .height;
                let previous = pinned_size.replace(Some((entry_id.clone(), height)));
                let top = list.logical_scroll_top();
                // While the heading's own row is at the top, the list already moves the slides itself.
                if top.item_ix <= row {
                    return;
                }
                let before = match previous {
                    Some((entry, before)) if entry == entry_id => before,
                    // Only a slide aligned below a heading has a negative offset.
                    _ if top.offset_in_item < px(0.) => theme.metrics.header_height,
                    _ => return,
                };
                if height != before {
                    list.scroll_to(ListOffset {
                        offset_in_item: top.offset_in_item - (height - before),
                        ..top
                    });
                }
            },
            |_, _, _, _| {},
        )
        .size_full()
        .into_any_element();
        let list = self.playlist_scroll.clone();
        let draw = gpui::canvas(
            move |bounds, window, cx| {
                let mut element = heading.borrow_mut();
                let height = element.layout_as_root(space(bounds), window, cx).height;
                let mut origin = bounds.origin;
                if let Some(next) = next.and_then(|row| list.bounds_for_item(row)) {
                    origin.y = origin.y.min(next.top() - height);
                }
                element.prepaint_as_root(origin, space(bounds), window, cx);
                drop(element);
                heading
            },
            |_, heading, window, cx| heading.borrow_mut().paint(window, cx),
        )
        .size_full()
        .into_any_element();
        Some([layer(measure), layer(draw)])
    }

    fn playlist_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.playlist_rows.get(index) {
            Some(PlaylistRow::Cues(row)) => {
                let row = *row;
                let before_heading = matches!(
                    self.playlist_rows.get(index + 1),
                    Some(PlaylistRow::Marker(..))
                );
                self.cue_row(row, before_heading, cx)
            }
            Some(PlaylistRow::Marker(..)) if self.pinned_heading == Some(index) => {
                let height = self
                    .pinned_size
                    .borrow()
                    .as_ref()
                    .map_or(px(0.), |(_, height)| *height);
                div().h(height).into_any_element()
            }
            Some(PlaylistRow::Marker(entry, index)) => {
                let (entry, index) = (entry.as_ref().clone(), *index);
                let opened = self.opened_panel.as_ref() == Some(&entry.id);
                let heading = self.playlist_heading(entry, index, window, cx);
                if !opened {
                    return heading;
                }
                let owner = cx.weak_entity();
                div()
                    .relative()
                    .child(heading)
                    .child(
                        gpui::canvas(
                            move |bounds, window, cx| {
                                window.request_autoscroll(bounds);
                                // Another heading can be at the top after this scroll.
                                cx.defer(move |cx| {
                                    owner.update(cx, |_, cx| cx.notify()).ok();
                                });
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .into_any_element()
            }
            Some(PlaylistRow::EndSpace) => {
                let viewport = self
                    .viewport
                    .borrow()
                    .map_or(px(0.), |bounds| bounds.size.height);
                // A final header can align to the top even when it has few slides or none.
                div()
                    .h((viewport - cx.theme().metrics.header_height).max(px(0.)))
                    .into_any_element()
            }
            None => div().into_any_element(),
        }
    }
    fn open_form(
        &mut self,
        kind: FormKind,
        document: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = self.documents[document].item.clone();
        self.open_item_form(kind, &item, window, cx);
    }

    fn open_song_editor(&mut self, item_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .form
            .as_ref()
            .is_some_and(|form| matches!(form.kind, FormKind::Text(_)))
        {
            if let Some(task) = self.flush_reflow(cx) {
                task.detach();
            }
        }
        let item = self.runtime.content.read(cx).items.get(item_id).cloned();
        if let Some(item) = item {
            self.open_item_form(FormKind::Song, &item, window, cx);
        } else {
            self.nonce += 1;
            self.form = Some(Form {
                kind: FormKind::Song,
                item: String::new(),
                fields: Vec::new(),
                rows: Vec::new(),
                autosave: None,
                splits: Vec::new(),
                close_after_splits: false,
                saving: false,
                error: String::new(),
                nonce: self.nonce,
                _observers: Vec::new(),
            });
            cx.notify();
        }
    }

    fn open_item_form(
        &mut self,
        kind: FormKind,
        item: &Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut fields = Vec::new();
        let mut rows = Vec::new();
        let mut observers = Vec::new();
        let reflow_slide = match &kind {
            FormKind::Text(id) => Some(id.clone()),
            _ => None,
        };
        match &kind {
            FormKind::Text(id) => {
                let slides = item.value["slides"].as_array().cloned().unwrap_or_default();
                (rows, observers) = Self::reflow_rows(&slides, window, cx);
                if let Some((_, state)) = rows.iter().find(|(row, _)| row == id) {
                    state.update(cx, |state, cx| state.focus(window, cx));
                }
                self.clear_reflow_selection();
                self.reflow_undo.clear();
                self.reflow_redo.clear();
                self.reflow_browser_item =
                    self.runtime.ui.read(cx).selected_library_item_id.clone();
            }
            FormKind::NewArrangement => {
                fields.push(("arrangements.name", input_state("", window, cx)))
            }
            FormKind::RenameArrangement(id) => fields.push((
                "arrangements.name",
                input_state(
                    item.arrangements
                        .iter()
                        .find(|arrangement| arrangement.id == *id)
                        .map(|arrangement| arrangement.name.clone())
                        .unwrap_or_default(),
                    window,
                    cx,
                ),
            )),
            FormKind::Song => {
                let draft = song_metadata::draft(item);
                for (key, value) in [
                    ("songMetadata.title", draft.title),
                    ("songMetadata.author", draft.author),
                    ("songMetadata.publisher", draft.publisher),
                    ("songMetadata.copyrightYear", draft.copyright_year),
                    ("songMetadata.songNumber", draft.song_number),
                ] {
                    let state = input_state(value, window, cx);
                    observers.push(cx.observe(&state, |_, _, cx| cx.notify()));
                    fields.push((key, state));
                }
            }
        }
        for (_, state) in &fields {
            observers.push(cx.subscribe(state, |view, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.save_form(cx);
                }
            }));
        }
        self.nonce += 1;
        self.form = Some(Form {
            kind,
            item: item.id.clone(),
            fields,
            rows,
            autosave: None,
            splits: Vec::new(),
            close_after_splits: false,
            saving: false,
            error: String::new(),
            nonce: self.nonce,
            _observers: observers,
        });
        if let Some(slide) = reflow_slide {
            self.reflow_scroll_after_layout(&slide, cx);
        }
        cx.notify();
    }
    fn toggle_item_notes(
        &mut self,
        item: &str,
        entry: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_open = self
            .notes
            .as_ref()
            .is_some_and(|notes| notes.item == item && notes.entry == entry);
        self.close_notes(cx);
        if was_open {
            return;
        }
        let Some(document) = self.runtime.content.read(cx).items.get(item) else {
            return;
        };
        let value = document.value["operatorNotes"].as_str().unwrap_or("");
        let state = textarea_state(value.to_string(), window, cx);
        let events =
            cx.subscribe_in(
                &state,
                window,
                |view, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Blur => view.commit_notes(cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            );
        let item = item.to_string();
        state.update(cx, |state, cx| state.focus(window, cx));
        self.notes = Some(Notes {
            item,
            entry: entry.to_string(),
            state,
            _events: events,
        });
        cx.notify();
    }
    fn commit_notes(&mut self, cx: &mut Context<Self>) {
        let Some(notes) = &self.notes else { return };
        let text = notes.state.read(cx).value().trim().to_string();
        let current = self.runtime.content.read(cx).items.get(&notes.item);
        let Some(current) = current else { return };
        if current.value["operatorNotes"].as_str().unwrap_or("").trim() == text {
            return;
        }
        let item = notes.item.clone();
        actions::mutate(
            &self.runtime,
            &item,
            json!({"type":"setOperatorNotes","operatorNotes":text}),
            cx,
        );
    }
    fn close_notes(&mut self, cx: &mut Context<Self>) {
        self.commit_notes(cx);
        self.notes = None;
        cx.notify();
    }
    fn notes_element(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notes = self.notes.as_ref()?;
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let lines = notes.state.read(cx).value().lines().count();
        Some(
            div()
                .debug_selector(|| "cue-operator-notes".to_string())
                .flex_none()
                .p(theme.metrics.space_xs)
                .border_b_1()
                .border_color(theme.colors.border)
                .child(
                    Textarea::new("cue-operator-notes", &notes.state)
                        .label(t.t("cue.operatorNotes"))
                        .rows(lines.clamp(2, 4) as f32),
                )
                .into_any_element(),
        )
    }
    fn save_form(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.form.as_mut().filter(|form| !form.splits.is_empty()) {
            form.close_after_splits = true;
            return;
        }
        let Some(form) = self.form.as_mut().filter(|form| {
            !form.saving && (!matches!(form.kind, FormKind::Song) || !form.fields.is_empty())
        }) else {
            return;
        };
        let values = form
            .fields
            .iter()
            .map(|(_, state)| state.read(cx).value().to_string())
            .collect::<Vec<_>>();
        let (item, kind, nonce) = (form.item.clone(), form.kind.clone(), form.nonce);
        let runtime = self.runtime.clone();
        form.saving = true;
        form.error.clear();
        match kind {
            FormKind::NewArrangement | FormKind::RenameArrangement(_) => {
                let name = values.first().map(String::as_str).unwrap_or("").trim();
                if name.is_empty() {
                    if let Some(form) = self.form.as_mut() {
                        form.saving = false;
                        form.error = cx.global::<Translator>().t("arrangements.nameRequired");
                    }
                    cx.notify();
                    return;
                }
                let submitted = match kind {
                    FormKind::NewArrangement => arrangements::create_arrangement(
                        &runtime, cx, &item, name,
                    )
                    .is_some_and(|(id, task)| {
                        task.detach();
                        self.select_created_arrangement(&item, id, cx);
                        true
                    }),
                    FormKind::RenameArrangement(ref id) => arrangements::rename_arrangement(
                        &runtime, cx, &item, id, name,
                    )
                    .is_some_and(|task| {
                        task.detach();
                        true
                    }),
                    _ => false,
                };
                if submitted {
                    self.form = None;
                } else if let Some(form) = self.form.as_mut() {
                    form.saving = false;
                }
            }
            FormKind::Song => {
                let draft = song_metadata::Draft {
                    title: values[0].clone(),
                    author: values[1].clone(),
                    publisher: values[2].clone(),
                    copyright_year: values[3].clone(),
                    song_number: values[4].clone(),
                };
                let saved = song_metadata::save(&runtime, cx, &item, &draft);
                let submitted = values.clone();
                cx.spawn(async move |view, cx| {
                    let result = saved.await;
                    view.update(cx, |view, cx| {
                        if view.form.as_ref().is_none_or(|form| form.nonce != nonce) {
                            return;
                        }
                        match result {
                            Ok(()) => {
                                if view.form.as_ref().is_some_and(|form| {
                                    form.fields
                                        .iter()
                                        .map(|(_, input)| input.read(cx).value().to_string())
                                        .collect::<Vec<_>>()
                                        == submitted
                                }) {
                                    view.form = None;
                                } else if let Some(form) = view.form.as_mut() {
                                    form.saving = false;
                                }
                            }
                            Err(error) => {
                                let t = *cx.global::<Translator>();
                                if let Some(form) = view.form.as_mut() {
                                    form.saving = false;
                                    form.error = if error.starts_with("songMetadata.") {
                                        t.t(&error)
                                    } else {
                                        error
                                    };
                                }
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            FormKind::Text(_) => {
                let saved = self.flush_reflow(cx);
                cx.spawn(async move |view, cx| {
                    let saved = match saved {
                        Some(task) => task.await,
                        None => true,
                    };
                    view.update(cx, |view, cx| {
                        if view.form.as_ref().is_none_or(|form| form.nonce != nonce) {
                            return;
                        }
                        if saved {
                            view.form = None;
                        } else if let Some(form) = view.form.as_mut() {
                            form.saving = false;
                            form.error = runtime.status.read(cx).message.clone();
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
        cx.notify();
    }
    fn reflow_rows(
        slides: &[Value],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<(String, Entity<TextareaState>)>, Vec<Subscription>) {
        let (mut rows, mut events) = (Vec::new(), Vec::new());
        for slide in slides {
            let id = slide["id"].as_str().unwrap_or("").to_string();
            let content = slide["content"].as_str().unwrap_or("").to_string();
            let (state, event) = Self::reflow_row(&id, content, window, cx);
            events.push(event);
            rows.push((id, state));
        }
        (rows, events)
    }
    fn reflow_row(
        id: &str,
        content: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextareaState>, Subscription) {
        let state = growing_textarea_state(content, 1, REFLOW_MAX_ROWS, window, cx);
        let row = id.to_string();
        let event = cx.subscribe_in(
            &state,
            window,
            move |view, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => view.reflow_changed(cx),
                InputEvent::Focus => {
                    if view.selected_reflow_row().is_some_and(|(id, _)| id != row) {
                        view.clear_reflow_selection();
                    }
                    view.select_reflow_row(row.clone(), false, window, cx);
                }
                InputEvent::Blur => cx.notify(),
                InputEvent::PressEnter {
                    secondary: true, ..
                } => view.reflow_enter_split(&row, state, window, cx),
                _ => {}
            },
        );
        (state, event)
    }

    /// The stored slides of the Reflow item with the text of every row applied.
    fn reflow_overlay(&self, cx: &App) -> Vec<Value> {
        let Some(form) = self.form.as_ref() else {
            return Vec::new();
        };
        let mut slides = self
            .runtime
            .content
            .read(cx)
            .items
            .get(&form.item)
            .and_then(|item| item.value["slides"].as_array().cloned())
            .unwrap_or_default();
        for slide in &mut slides {
            if let Some((_, state)) = form.rows.iter().find(|(id, _)| slide["id"] == *id) {
                slide["content"] = json!(state.read(cx).value().to_string());
            }
        }
        slides
    }
    fn push_reflow_history(&mut self, slides: Vec<Value>) {
        self.reflow_undo.push(Value::Array(slides));
        if self.reflow_undo.len() > REFLOW_HISTORY {
            self.reflow_undo.remove(0);
        }
        self.reflow_redo.clear();
    }
    /// Saves 700 ms after the last keystroke.
    fn reflow_changed(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self
            .form
            .as_mut()
            .filter(|form| matches!(form.kind, FormKind::Text(_)))
        else {
            return;
        };
        form.autosave = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(REFLOW_AUTOSAVE).await;
            let _ = view.update(cx, |view, cx| {
                if let Some(task) = view.flush_reflow(cx) {
                    task.detach();
                }
            });
        }));
        cx.notify();
    }
    /// Saves every row whose text differs from the stored slide as one undoable step; `None` when nothing changed.
    fn flush_reflow(&mut self, cx: &mut Context<Self>) -> Option<gpui::Task<bool>> {
        let form = self.form.as_mut()?;
        form.autosave = None;
        if !matches!(form.kind, FormKind::Text(_)) || !form.splits.is_empty() {
            return None;
        }
        let item = form.item.clone();
        let stored = self
            .runtime
            .content
            .read(cx)
            .items
            .get(&item)
            .and_then(|item| item.value["slides"].as_array().cloned())
            .unwrap_or_default();
        let changes = form
            .rows
            .iter()
            .filter_map(|(id, state)| {
                let value = state.read(cx).value();
                let slide = stored.iter().find(|slide| slide["id"] == *id)?;
                (slide["content"].as_str().unwrap_or("") != value.as_ref())
                    .then(|| (id.clone(), value.to_string()))
            })
            .collect::<Vec<_>>();
        if changes.is_empty() {
            return None;
        }
        let operation = json!({"type":"setSlideContents","changes":changes.iter().map(|(id, content)| json!({"slideId":id,"content":content})).collect::<Vec<_>>()});
        self.push_reflow_history(stored);
        let mutation = json!({"type":"mutateItem","itemId":item,"operation":operation});
        Some(self.runtime.save_checked(cx, Kind::Library, mutation))
    }

    fn reflow_run(&mut self, operation: Value, cursor: Option<usize>, cx: &mut Context<Self>) {
        let merge = operation["type"] == "mergeSlides";
        if self
            .form
            .as_ref()
            .is_none_or(|form| form.saving || !form.splits.is_empty())
        {
            return;
        }
        let text_save = self.flush_reflow(cx);
        let snapshot = self.reflow_overlay(cx);
        let Some(form) = self.form.as_mut() else {
            return;
        };
        let (item, nonce) = (form.item.clone(), form.nonce);
        form.saving = true;
        form.error.clear();
        let fallback_index = if let FormKind::Text(id) = &form.kind {
            snapshot
                .iter()
                .position(|slide| slide["id"] == *id)
                .unwrap_or(0)
        } else {
            0
        };
        let preview = (!merge && text_save.is_none())
            .then(|| actions::save_context_edit(&self.runtime, &item, operation.clone(), cx));
        let runtime = self.runtime.clone();
        cx.spawn(async move |view, cx| {
            let ready = match text_save {
                Some(save) => save.await,
                None => true,
            };
            let answer = if let Some(preview) = preview {
                let selected = operation["newSlideIds"]
                    .get(0)
                    .cloned()
                    .unwrap_or(Value::Null);
                preview.await.then(|| json!({"selectedSlideId":selected}))
            } else if ready {
                runtime
                    .persist(
                        cx,
                        Persist::new(
                            Kind::Library,
                            json!({"type":"mutateItem","itemId":item,"operation":operation}),
                            |_, _| {},
                        ),
                    )
                    .await
            } else {
                None
            };
            let _ = view.update(cx, |view, cx| {
                let Some(form) = view.form.as_mut().filter(|form| form.nonce == nonce) else {
                    return;
                };
                form.saving = false;
                if let Some(answer) = answer {
                    let slides = runtime
                        .content
                        .read(cx)
                        .items
                        .get(&item)
                        .and_then(|item| item.value["slides"].as_array());
                    let selected = answer["selectedSlideId"]
                        .as_str()
                        .or_else(|| answer["createdSlideId"].as_str())
                        .or_else(|| {
                            let slides = slides?;
                            slides.get(fallback_index.min(slides.len().saturating_sub(1)))?["id"]
                                .as_str()
                        })
                        .unwrap_or_default()
                        .to_string();
                    view.push_reflow_history(snapshot);
                    view.clear_reflow_selection();
                    view.reflow_cursor = cursor;
                    view.pending_reflow = Some((item, selected));
                } else {
                    form.error = if merge {
                        Runtime::translator(cx).t("slideEditor.mergeConflict")
                    } else {
                        runtime.status.read(cx).message.clone()
                    };
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn selected_reflow_row(&self) -> Option<(String, Entity<TextareaState>)> {
        let form = self.form.as_ref()?;
        let FormKind::Text(id) = &form.kind else {
            return None;
        };
        form.rows.iter().find(|(row, _)| row == id).cloned()
    }
    /// Splits the slide at the cursor of the selected row.
    fn reflow_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, state)) = self.selected_reflow_row() else {
            return;
        };
        let text = state.read(cx);
        let (value, cursor) = (text.value().to_string(), text.cursor());
        self.reflow_split_at(&id, &value, cursor, window, cx);
    }

    fn reflow_split_at(
        &mut self,
        id: &str,
        value: &str,
        cursor: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.form.as_ref().filter(|form| !form.saving) else {
            return;
        };
        let Some((_, state)) = form.rows.iter().find(|(row, _)| row == id) else {
            return;
        };
        let state = state.clone();
        let (item, nonce) = (form.item.clone(), form.nonce);
        let mut cursor = cursor.min(value.len());
        while !value.is_char_boundary(cursor) {
            cursor -= 1;
        }
        let before = value[..cursor].to_string();
        let suffix = &value[cursor..];
        let after = trim_blank_lines(suffix).to_string();
        let trimmed_prefix = suffix[..suffix.len() - after.len()].to_string();
        let created = format!("slide-{}", uuid::Uuid::new_v4());
        let Some(stored) = self
            .runtime
            .content
            .read(cx)
            .items
            .get(&item)
            .and_then(|item| item.value["slides"].as_array())
        else {
            return;
        };
        let snapshot = stored
            .iter()
            .map(|slide| {
                let text = if slide["id"] == id {
                    Some(value.to_string().into())
                } else {
                    form.rows
                        .iter()
                        .find(|(row, _)| slide["id"] == *row)
                        .map(|(_, state)| state.read(cx).value())
                };
                match text {
                    Some(text) if slide["content"].as_str() != Some(text.as_ref()) => {
                        orbit_host::authoring::with_raw_content(slide, &text)
                    }
                    _ => Ok(slide.clone()),
                }
            })
            .collect::<Result<Vec<_>, _>>();
        let snapshot = match snapshot {
            Ok(snapshot) => snapshot,
            Err(error) => {
                actions::error(&self.runtime, cx, error);
                return;
            }
        };

        let mutation = json!({"type":"mutateItem","itemId":item,"operation":{
            "type":"splitSlide","slideId":id,"newSlideId":created,
            "beforeContent":before,"afterContent":after,
        }});
        let source = id.to_string();
        let task = self.runtime.save_checked(cx, Kind::Library, mutation);

        let (new_row, event) = Self::reflow_row(&created, after, window, cx);
        if let Some(form) = self.form.as_mut() {
            form.autosave = None;
            form.error.clear();
            form.splits.push(ReflowSplit {
                source,
                created: created.clone(),
                trimmed_prefix,
                before: snapshot,
                saved: None,
            });
            form.rows.push((created.clone(), new_row.clone()));
            form._observers.push(event);
            form.kind = FormKind::Text(created.clone());
        }
        state.update(cx, |state, cx| state.set_value(before, window, cx));
        self.clear_reflow_selection();
        new_row.update(cx, |state, cx| {
            state.focus(window, cx);
            state.set_selected_range(0..0, cx);
        });
        self.reflow_scroll_to(&created, cx);
        cx.spawn_in(window, async move |view, cx| {
            let saved = task.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.finish_reflow_split(nonce, &created, saved, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_reflow_split(
        &mut self,
        nonce: u64,
        created: &str,
        saved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.form.as_mut().filter(|form| form.nonce == nonce) else {
            return;
        };
        let Some(split) = form
            .splits
            .iter_mut()
            .find(|split| split.created == created)
        else {
            return;
        };
        split.saved = Some(saved);
        if form.splits.iter().any(|split| split.saved.is_none()) {
            return;
        }
        let splits = std::mem::take(&mut form.splits);
        let close = std::mem::take(&mut form.close_after_splits);
        if splits.iter().all(|split| split.saved == Some(true)) {
            for split in splits {
                self.push_reflow_history(split.before);
            }
            if close {
                self.save_form(cx);
            } else {
                self.reflow_changed(cx);
            }
            return;
        }

        if let Some(first) = splits
            .first()
            .filter(|_| splits.iter().any(|split| split.saved == Some(true)))
        {
            self.push_reflow_history(first.before.clone());
        }

        // Put text typed on rejected slides back into their source rows, starting with descendants.
        let mut slides = self.reflow_overlay(cx);
        let Some(form) = self.form.as_mut() else {
            return;
        };
        let mut text = form
            .rows
            .iter()
            .map(|(id, state)| (id.clone(), state.read(cx).value().to_string()))
            .collect::<HashMap<_, _>>();
        let FormKind::Text(mut focus) = form.kind.clone() else {
            return;
        };
        for split in splits.into_iter().rev() {
            if slides.iter().any(|slide| slide["id"] == split.created) {
                continue;
            }
            if let Some(added) = text.remove(&split.created) {
                let source = text.entry(split.source.clone()).or_default();
                source.push_str(&split.trimmed_prefix);
                source.push_str(&added);
            }
            if focus == split.created {
                focus = split.source;
            }
        }
        for slide in &mut slides {
            if let Some(value) = slide["id"].as_str().and_then(|id| text.get(id)) {
                slide["content"] = json!(value);
            }
        }
        let (rows, observers) = Self::reflow_rows(&slides, window, cx);
        if !rows.iter().any(|(id, _)| *id == focus) {
            focus = rows.first().map(|(id, _)| id.clone()).unwrap_or_default();
        }
        form.kind = FormKind::Text(focus.clone());
        form.rows = rows;
        form._observers = observers;
        form.error = self.runtime.status.read(cx).message.clone();
        self.clear_reflow_selection();
        self.select_reflow_row(focus, true, window, cx);
        self.reflow_changed(cx);
    }
    /// Ctrl+Enter: the textarea already inserted a line break at the cursor; the slide splits there instead.
    fn reflow_enter_split(
        &mut self,
        id: &str,
        state: &Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = state.read(cx);
        let value = text.value().to_string();
        let cursor = text.cursor().min(value.len());
        if !value.is_char_boundary(cursor) || !value[..cursor].ends_with('\n') {
            return;
        }
        let cursor = cursor - 1;
        let clean = format!("{}{}", &value[..cursor], &value[cursor + 1..]);
        self.reflow_split_at(id, &clean, cursor, window, cx);
    }
    /// Merges the selected slide with its neighbour; `false` when there is none.
    fn reflow_merge(&mut self, direction: isize, cx: &mut Context<Self>) -> bool {
        let Some(form) = self
            .form
            .as_ref()
            .filter(|form| !form.saving && form.splits.is_empty())
        else {
            return false;
        };
        let FormKind::Text(id) = &form.kind else {
            return false;
        };
        let slides = self.reflow_overlay(cx);
        let Some(index) = slides.iter().position(|slide| slide["id"] == *id) else {
            return false;
        };
        let Some(other) = index
            .checked_add_signed(direction)
            .filter(|other| *other < slides.len())
        else {
            return false;
        };
        let (first, second) = (index.min(other), index.max(other));
        let group = model::effective_group(&slides, first);
        if group.is_empty() || group != model::effective_group(&slides, second) {
            let message = cx.global::<Translator>().t("slideEditor.mergeConflict");
            if let Some(form) = self.form.as_mut() {
                form.error = message;
            }
            cx.notify();
            return true;
        }
        let text = |slide: &Value| slide["content"].as_str().unwrap_or("").to_string();
        let (before, after) = (text(&slides[first]), text(&slides[second]));
        let operation = json!({"type":"mergeSlides","keepSlideId":slides[first]["id"],"removeSlideId":slides[second]["id"],"content":join_content(&before, &after)});
        self.reflow_run(operation, Some(before.trim_end().len()), cx);
        true
    }
    /// Backspace at the start or Delete at the end of a row's text (or in an empty one) merges with the neighbour.
    fn reflow_edge_delete(&mut self, backward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.form.as_ref().and_then(|form| {
            form.rows
                .iter()
                .find(|(_, state)| state.read(cx).focus_handle(cx).is_focused(window))
                .map(|(_, state)| state.clone())
        }) else {
            return;
        };
        let text = state.read(cx);
        let (value, cursor) = (text.value(), text.cursor());
        let at_edge =
            value.is_empty() || (backward && cursor == 0) || (!backward && cursor == value.len());
        if text.selected_range().is_empty()
            && at_edge
            && self.reflow_merge(if backward { -1 } else { 1 }, cx)
        {
            cx.stop_propagation();
        }
    }
    fn reflow_history(&mut self, undo: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .form
            .as_ref()
            .is_none_or(|form| form.saving || !form.splits.is_empty())
        {
            return;
        }
        if let Some(task) = self.flush_reflow(cx) {
            task.detach();
        }
        let Some(Value::Array(target)) = (if undo {
            self.reflow_undo.pop()
        } else {
            self.reflow_redo.pop()
        }) else {
            return;
        };
        let Some(form) = self.form.as_ref() else {
            return;
        };
        let (item, selected) = (form.item.clone(), form.kind.clone());
        let current = Value::Array(self.reflow_overlay(cx));
        if undo {
            self.reflow_redo.push(current);
        } else {
            self.reflow_undo.push(current);
        }
        let title = self
            .runtime
            .content
            .read(cx)
            .items
            .get(&item)
            .map(|item| item.value["title"].clone())
            .unwrap_or(Value::Null);
        let selected = match selected {
            FormKind::Text(id) if target.iter().any(|slide| slide["id"] == id) => id,
            _ => target
                .first()
                .and_then(|slide| slide["id"].as_str())
                .unwrap_or("")
                .to_string(),
        };
        let (rows, events) = Self::reflow_rows(&target, window, cx);
        if let Some((_, state)) = rows.iter().find(|(id, _)| *id == selected) {
            state.update(cx, |state, cx| state.focus(window, cx));
        }
        if let Some(form) = self.form.as_mut() {
            form.kind = FormKind::Text(selected.clone());
            form.rows = rows;
            form._observers = events;
        }
        actions::mutate(
            &self.runtime,
            &item,
            json!({"type":"setSlideDocument","title":title,"slides":target}),
            cx,
        );
        self.clear_reflow_selection();
        self.reflow_scroll_to(&selected, cx);
        cx.notify();
    }
    /// Opens the selected slide in the slide editor.
    pub fn reflow_edit(&mut self, cx: &mut Context<Self>) {
        let Some((id, _)) = self.selected_reflow_row() else {
            return;
        };
        if self
            .form
            .as_ref()
            .is_none_or(|form| form.saving || !form.splits.is_empty())
        {
            return;
        }
        if let Some(task) = self.flush_reflow(cx) {
            task.detach();
        }
        let Some(form) = self.form.take() else {
            return;
        };
        let item = form.item;
        cx.emit(EditSlide { item, slide: id });
        cx.notify();
    }
    /// Scrolls the left column to the slide's row once the rows have been laid out.
    fn reflow_scroll_after_layout(&self, slide: &str, cx: &mut Context<Self>) {
        let slide = slide.to_string();
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            let _ = view.update(cx, |view, cx| {
                view.reflow_scroll_to(&slide, cx);
                cx.notify();
            });
        })
        .detach();
    }
    /// Scrolls the left column to the slide's row.
    fn reflow_scroll_to(&self, slide: &str, cx: &App) {
        let Some(form) = self.form.as_ref() else {
            return;
        };
        let slides = self.runtime.content.read(cx).items.get(&form.item);
        if let Some(index) = slides
            .and_then(|item| item.value["slides"].as_array())
            .and_then(|slides| slides.iter().position(|s| s["id"] == slide))
        {
            self.reflow_scroll.scroll_to_item(index);
            let columns = self.reflow_columns(cx);
            self.reflow_preview_scroll.scroll_to_item(index / columns);
        }
    }
    fn clear_reflow_selection(&mut self) {
        self.reflow_selected.clear();
        self.reflow_anchor = None;
        self.reflow_menu = None;
    }

    fn click_reflow_slide(
        &mut self,
        index: usize,
        modifiers: gpui::Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.form.as_ref().is_none_or(|form| form.saving) {
            return;
        }
        let slides = self.reflow_overlay(cx);
        let Some(id) = slides.get(index).and_then(|slide| slide["id"].as_str()) else {
            return;
        };
        let toggle = modifiers.control || modifiers.platform;
        let current = self.selected_reflow_row().map(|(id, _)| id);
        let anchor = self.reflow_anchor.or_else(|| {
            let id = current.as_ref()?;
            slides.iter().position(|slide| slide["id"] == *id)
        });
        let base = if self.reflow_selected.is_empty() && self.reflow_anchor.is_none() {
            current.into_iter().collect::<Vec<_>>()
        } else {
            self.reflow_selected.clone()
        };
        self.reflow_selected =
            model::selected_indices(&slides, &base, anchor, index, modifiers.shift, toggle);
        if !modifiers.shift || self.reflow_anchor.is_none() {
            self.reflow_anchor = if modifiers.shift {
                anchor.or(Some(index))
            } else {
                Some(index)
            };
        }
        if !modifiers.shift && !toggle {
            self.select_reflow_row(id.to_string(), true, window, cx);
        } else {
            cx.notify();
        }
    }

    fn select_reflow_row(
        &mut self,
        id: String,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.form.as_mut().filter(|form| !form.saving) else {
            return;
        };
        let FormKind::Text(current) = &form.kind else {
            return;
        };
        let Some(state) = form
            .rows
            .iter()
            .find(|(row, _)| *row == id)
            .map(|(_, state)| state.clone())
        else {
            return;
        };
        let changed = *current != id;
        if changed {
            form.kind = FormKind::Text(id.clone());
            self.reflow_scroll_to(&id, cx);
        }
        if focus {
            state.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }
    /// The Reflow editor's left column: every slide of the presentation with its group color and name on the left
    /// and its text, editable in place, on the right.
    fn reflow_list(&self, form: &Form, slides: &[Value], cx: &Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let text_size = theme.metrics.font_base * self.reflow_font.read(cx).value().end();
        let mut list = div()
            .id("reflow-list")
            .flex()
            .flex_col()
            .gap(theme.metrics.space_2xs)
            .p(theme.metrics.space_xs)
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.reflow_scroll)
            .capture_action(cx.listener(|view, _: &Backspace, window, cx| {
                view.reflow_edge_delete(true, window, cx)
            }))
            .capture_action(cx.listener(|view, _: &Delete, window, cx| {
                view.reflow_edge_delete(false, window, cx)
            }));
        for (index, slide) in slides.iter().enumerate() {
            let id = slide["id"].as_str().unwrap_or("").to_string();
            let (name, color) = self.reflow_group(slides, index, cx);
            let highlighted = self.reflow_selected.contains(&id);
            let number = (index + 1).to_string();
            let body = match form.rows.iter().find(|(row, _)| *row == id) {
                Some((_, state)) => {
                    Textarea::new(SharedString::from(format!("reflow-text-{index}")), state)
                        .disabled(form.saving)
                        .label(t.format("cue.slideText", &[("number", &number)]))
                        .text_size(text_size)
                        .grow()
                        .into_any_element()
                }
                None => div()
                    .px(theme.metrics.field_padding_x)
                    .py(theme.metrics.space_xs)
                    .text_size(text_size)
                    .whitespace_normal()
                    .child(slide["content"].as_str().unwrap_or("").to_string())
                    .into_any_element(),
            };
            list = list.child(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .items_stretch()
                    .border_l(theme.metrics.space_xs)
                    .border_color(color)
                    .bg(theme.colors.panel_bg_soft)
                    .child(
                        div()
                            .id(SharedString::from(format!("reflow-select-{index}")))
                            .aria_label(t.format("cue.selectSlide", &[("number", &number)]))
                            .flex_none()
                            .w(theme.metrics.control_height * 2.)
                            .p(theme.metrics.space_xs)
                            .bg(if highlighted {
                                theme.colors.selected
                            } else {
                                theme.colors.panel_bg_strong
                            })
                            .cursor_pointer()
                            .text_size(theme.metrics.font_sm)
                            .text_color(theme.colors.text_strong)
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child(format!("{number}.")),
                            )
                            .child(div().truncate().child(name))
                            .on_click(cx.listener(
                                move |view, event: &gpui::ClickEvent, window, cx| {
                                    view.click_reflow_slide(index, event.modifiers(), window, cx);
                                },
                            )),
                    )
                    .child(
                        div()
                            .relative()
                            .debug_selector(move || format!("reflow-text-row-{index}"))
                            .flex_1()
                            .min_w_0()
                            .py(theme.metrics.space_xs)
                            .bg(theme.colors.surface_bg)
                            .child(body),
                    ),
            );
        }
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(list)
            .child(Scrollbar::vertical(
                "reflow-text-scroll",
                &self.reflow_scroll,
            ))
            .into_any_element()
    }

    fn reflow_group(&self, slides: &[Value], index: usize, cx: &App) -> (String, gpui::Rgba) {
        let group = model::effective_group(slides, index);
        let setting = self
            .runtime
            .output
            .read(cx)
            .snapshot
            .as_ref()
            .map_or(&Value::Null, |snapshot| &snapshot["groupSettings"][&group]);
        let (group_name, color) = model::group_style(&group, setting, slides, cx);
        let name = if slides[index]["groupId"] == orbit_host::authoring::NO_GROUP {
            cx.global::<Translator>().t("cue.menu.group")
        } else if index == 0 || orbit_host::authoring::slide_group_id(&slides[index]).is_some() {
            group_name.to_owned()
        } else {
            String::new()
        };
        (name, color)
    }

    fn slide_size(&self, slide: &Value, cx: &App) -> orbit_ui::FrameSize {
        let workspace = &self.runtime.content.read(cx).workspace;
        let layout = orbit_host::authoring::slide_theme_ref(workspace, slide);
        let (width, height) = orbit_host::authoring::slide_size(slide, layout);
        orbit_ui::FrameSize {
            width: width.round().max(1.) as u32,
            height: height.round().max(1.) as u32,
        }
    }

    fn slide_ratio(&self, slide: &Value, cx: &App) -> f32 {
        let size = self.slide_size(slide, cx);
        size.width as f32 / size.height as f32
    }

    fn reflow_columns(&self, cx: &App) -> usize {
        5 - self.reflow_zoom.read(cx).value().end() as usize
    }

    fn prepare_reflow_thumbnails(&mut self, slides: &[Value], cx: &mut Context<Self>) {
        let content = self.runtime.content.read(cx);
        let item = self
            .form
            .as_ref()
            .and_then(|form| content.items.get(&form.item))
            .cloned();
        let snapshot = self.runtime.output.read(cx).snapshot.clone();
        let (Some(item), Some(snapshot)) = (item, snapshot) else {
            self.reflow_thumbnails.clear();
            return;
        };
        let Some(stored) = item.value["slides"].as_array() else {
            self.reflow_thumbnails.clear();
            return;
        };
        let revision = content.items_generation;
        let workspace = content.workspace_path.clone();
        let playlist_id = self.runtime.ui.read(cx).selected_playlist_id.clone();
        let ids: HashSet<_> = slides
            .iter()
            .filter_map(|slide| slide["id"].as_str())
            .collect();
        self.reflow_thumbnails.retain(|(item_id, slide_id), _| {
            item_id == &item.id && ids.contains(slide_id.as_str())
        });
        for (index, (slide, original)) in slides.iter().zip(stored).enumerate() {
            let Some(id) = slide["id"].as_str() else {
                continue;
            };
            let slide_size = self.slide_size(slide, cx);
            let edited_text = slide["content"]
                .as_str()
                .filter(|text| original["content"].as_str() != Some(*text));
            let mut digest = DefaultHasher::new();
            edited_text.hash(&mut digest);
            let key = format!(
                "reflow:{workspace}:{revision}:{}:{id}:{playlist_id}:{}",
                item.id,
                digest.finish()
            );
            let preview = self
                .reflow_thumbnails
                .entry((item.id.clone(), id.to_string()))
                .or_insert_with(|| {
                    cx.new(|cx| {
                        Preview::new(self.runtime.host.clone(), self.runtime.frames.clone(), cx)
                    })
                });
            preview.update(cx, |preview, cx| {
                preview.set_source(
                    Some(Source::Cue {
                        key,
                        snapshot: snapshot.clone(),
                        item: item.clone(),
                        index,
                        edited_text: edited_text.map(str::to_owned),
                        playlist_id: playlist_id.clone(),
                        transparent: false,
                    }),
                    Some(slide_size),
                    revision,
                    cx,
                )
            });
        }
    }

    fn reflow_previews(
        &self,
        form: &Form,
        slides: &[Value],
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let columns = self.reflow_columns(cx);
        let output = self.runtime.output.read(cx);
        let groups = output
            .snapshot
            .as_ref()
            .map_or(&Value::Null, |snapshot| &snapshot["groupSettings"]);
        let focused = form
            .rows
            .iter()
            .find(|(_, state)| state.read(cx).focus_handle(cx).is_focused(window))
            .map(|(id, _)| id);
        let mut grid = div()
            .id("reflow-preview")
            .debug_selector(|| "cue-list-viewport".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .border_l_1()
            .border_color(theme.colors.border)
            .gap(theme.metrics.panel_padding)
            .p(theme.metrics.field_padding_x)
            .overflow_y_scroll()
            .track_scroll(&self.reflow_preview_scroll);
        for (row_index, chunk) in slides.chunks(columns).enumerate() {
            let mut row = div()
                .flex()
                .flex_none()
                .items_start()
                .gap(theme.metrics.panel_padding);
            for (column, slide) in chunk.iter().enumerate() {
                let index = row_index * columns + column;
                let id = slide["id"].as_str().unwrap_or_default().to_string();
                let number = (index + 1).to_string();
                let (group, color) = self.reflow_group(slides, index, cx);
                let shortcut = model::displayed_shortcut(slides, groups, index);
                let picture = self
                    .reflow_thumbnails
                    .get(&(form.item.clone(), id.clone()))
                    .cloned();
                let selected = self.reflow_selected.contains(&id);
                let highlighted =
                    focused == Some(&id) && (self.reflow_anchor.is_none() || selected);
                let anchor = Rc::new(Cell::new(None));
                let measured = anchor.clone();
                row = row.child(
                    div()
                        .id(SharedString::from(format!("reflow-preview-{id}")))
                        .child(
                            gpui::canvas(
                                move |bounds, _, _| measured.set(Some(bounds.bottom_center())),
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                        .debug_selector(move || format!("cue-thumbnail-{index}"))
                        .role(gpui::Role::Button)
                        .aria_label(t.format("cue.selectSlide", &[("number", &number)]))
                        .aria_selected(selected)
                        .flex_1()
                        .min_w_0()
                        .rounded(theme.metrics.radius_xs)
                        .border_1()
                        .border_color(theme.colors.border_soft)
                        .bg(theme.colors.preview_matte_bg)
                        .cursor_pointer()
                        .relative()
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .aspect_ratio(self.slide_ratio(slide, cx))
                                .overflow_hidden()
                                .when_some(picture, |preview, picture| {
                                    preview.child(
                                        div()
                                            .debug_selector(move || format!("cue-picture-{index}"))
                                            .absolute()
                                            .size_full()
                                            .child(picture),
                                    )
                                })
                                .child(
                                    div()
                                        .absolute()
                                        .top(theme.metrics.space_xs)
                                        .left(theme.metrics.space_xs)
                                        .flex()
                                        .items_center()
                                        .gap(theme.metrics.space_2xs)
                                        .when_some(shortcut, |row, key| {
                                            row.child(shortcut_badge(key, cx).debug_selector(
                                                move || format!("reflow-shortcut-{index}"),
                                            ))
                                        })
                                        .children(timer_badge(slide, cx)),
                                ),
                        )
                        .child(
                            div()
                                .debug_selector(move || format!("cue-footer-{index}"))
                                .h(theme.metrics.row_height)
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(theme.metrics.space_snug)
                                .px(theme.metrics.space_snug)
                                .bg(color)
                                .text_size(theme.metrics.font_sm)
                                .child(number)
                                .child(div().min_w_0().truncate().child(group)),
                        )
                        .when(highlighted || selected, |tile| {
                            tile.child(
                                if selected {
                                    selection_frame(cx)
                                } else {
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .border_2()
                                        .border_color(theme.colors.focus_ring)
                                }
                                .debug_selector(move || {
                                    if highlighted {
                                        format!("reflow-focus-{index}")
                                    } else {
                                        format!("reflow-selected-{index}")
                                    }
                                }),
                            )
                        })
                        .on_click(
                            cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                                view.click_reflow_slide(index, event.modifiers(), window, cx);
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |view, event: &gpui::MouseDownEvent, _, cx| {
                                if view.form.as_ref().is_none_or(|form| form.saving) {
                                    return;
                                }
                                if !view.reflow_selected.contains(&id) {
                                    view.reflow_selected = vec![id.clone()];
                                    view.reflow_anchor = Some(index);
                                }
                                if let Some(anchor) = anchor.get() {
                                    view.reflow_menu = Some((event.position, id.clone(), anchor));
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        ),
                );
            }
            for _ in chunk.len()..columns {
                row = row.child(div().flex_1().min_w_0());
            }
            grid = grid.child(row);
        }
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(grid)
            .child(Scrollbar::vertical(
                "reflow-preview-scroll",
                &self.reflow_preview_scroll,
            ))
            .into_any_element()
    }

    fn reflow_footer(&self, form: &Form, cx: &Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let slider =
            |id: &'static str, state: &Entity<orbit_ui::controls::SliderState>, label: &str| {
                div()
                    .debug_selector(move || id.into())
                    .w(theme.metrics.control_height * 4.)
                    .child(orbit_ui::controls::RangeInput::new(state).label(t.t(label)))
            };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme.metrics.space_xs)
            .p(theme.metrics.space_xs)
            .border_t_1()
            .border_color(theme.colors.border)
            .child(slider(
                "reflow-font-slider",
                &self.reflow_font,
                "cue.reflowTextSize",
            ))
            .child(
                ActionButton::new("reflow-split", t.t("cue.insertLineBreak"))
                    .compact()
                    .disabled(form.saving || form.rows.is_empty())
                    .on_click(cx.listener(|view, _, window, cx| view.reflow_split(window, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.colors.danger)
                    .child(form.error.clone()),
            )
            .child(slider(
                "reflow-zoom-slider",
                &self.reflow_zoom,
                "cue.reflowPreviewSize",
            ))
            .into_any_element()
    }
    fn form_element(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(form) = self.form.as_ref() else {
            return self
                .slide_transition_element(cx)
                .or_else(|| self.arrangement_manager_element(cx));
        };
        if matches!(form.kind, FormKind::Text(_)) {
            return self.slide_transition_element(cx);
        }
        let t = *cx.global::<Translator>();
        let weak = cx.weak_entity();
        let title = t.t(match form.kind {
            FormKind::Text(_) => unreachable!("the text form is the inline reflow editor"),
            FormKind::NewArrangement => "arrangements.add",
            FormKind::RenameArrangement(_) => "arrangements.name",
            FormKind::Song => "toolbar.editor.ccli",
        });
        let mut dialog = Dialog::new("cue-form", title, t.t("common.close"), move |_, _, cx| {
            weak.update(cx, |view, cx| {
                view.form = None;
                cx.notify();
            })
            .ok();
        })
        .close_on_enter(false);
        if matches!(
            form.kind,
            FormKind::NewArrangement | FormKind::RenameArrangement(_)
        ) {
            if let Some((_, input)) = form.fields.first() {
                dialog = dialog.initial_focus(input.read(cx).focus_handle(cx));
            }
        }
        if matches!(form.kind, FormKind::Song) {
            let mut options = vec![SelectOption::new(String::new(), t.t("songMetadata.choose"))];
            options.extend(
                self.runtime
                    .content
                    .read(cx)
                    .items
                    .iter()
                    .map(|item| SelectOption::new(item.id.clone(), item.title.clone())),
            );
            let weak = cx.weak_entity();
            dialog = dialog.child(Field::new(
                t.t("songMetadata.presentation"),
                Select::new("ccli-presentation", options, form.item.clone())
                    .disabled(form.saving)
                    .on_change(move |item, window, cx| {
                        weak.update(cx, |view, cx| view.open_song_editor(&item, window, cx))
                            .ok();
                    }),
            ));
        }
        for (index, (label, state)) in form.fields.iter().enumerate() {
            dialog = dialog.child(Field::new(
                t.t(label),
                TextInput::new(SharedString::from(format!("cue-field-{index}")), state)
                    .disabled(form.saving && !matches!(form.kind, FormKind::Song)),
            ));
        }
        if matches!(form.kind, FormKind::Song) && !form.fields.is_empty() {
            let values = form
                .fields
                .iter()
                .map(|(_, state)| state.read(cx).value().to_string())
                .collect::<Vec<_>>();
            let draft = song_metadata::Draft {
                title: values[0].clone(),
                author: values[1].clone(),
                publisher: values[2].clone(),
                copyright_year: values[3].clone(),
                song_number: values[4].clone(),
            };
            // An invalid number shows no preview; saving reports it.
            let preview = self
                .runtime
                .content
                .read(cx)
                .items
                .get(&form.item)
                .and_then(|item| song_metadata::apply(&item.value, &draft).ok())
                .map(|next| song_metadata::format(&next["ccli"]))
                .unwrap_or_default();
            dialog = dialog.child(Field::new(
                t.t("songMetadata.preview"),
                div().whitespace_normal().child(preview),
            ));
        }
        if !form.error.is_empty() {
            dialog = dialog.child(
                div()
                    .text_color(cx.theme().colors.danger)
                    .child(form.error.clone()),
            );
        }
        let weak = cx.weak_entity();
        Some(
            dialog
                .footer(
                    ActionButton::new("cue-form-save", t.t("common.done"))
                        .disabled(form.saving || form.fields.is_empty())
                        .on_click(move |_, _, cx| {
                            weak.update(cx, |view, cx| view.save_form(cx)).ok();
                        }),
                )
                .into_any_element(),
        )
    }
    fn menu_element(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let content = self.runtime.content.read(cx);
        let (item, slides, cue, selected, position, anchor, target) = if self.reflow_open() {
            let (position, id, anchor) = self.reflow_menu.as_ref()?;
            let form = self.form.as_ref()?;
            let item = content.items.get(&form.item)?;
            let slides = item.value["slides"].as_array()?.as_slice();
            let cue = slides.iter().find(|slide| slide["id"] == *id)?;
            (
                item,
                slides,
                cue,
                self.reflow_selected.clone(),
                *position,
                *anchor,
                SlideMenuTarget::Reflow(id.clone()),
            )
        } else {
            let menu = self.menu.as_ref()?;
            let document = self.documents.get(menu.document)?;
            let cue = document.cues.get(menu.index)?;
            let selected = self.selected_for(document, cue["id"].as_str()?);
            (
                &document.item,
                document.cues.as_slice(),
                cue,
                selected,
                menu.position,
                menu.anchor,
                SlideMenuTarget::Cue(menu.document, menu.index),
            )
        };
        let reflow = matches!(target, SlideMenuTarget::Reflow(_));
        let mut selected_cues = slides.iter().filter(|cue| {
            cue["id"]
                .as_str()
                .is_some_and(|id| selected.iter().any(|slide| slide == id))
        });
        let t = *cx.global::<Translator>();
        let action = |key: &str, name: &'static str| {
            let view = cx.weak_entity();
            let target = target.clone();
            MenuItem::new(t.t(key))
                .disabled(
                    (name == "paste" && self.clipboard.is_empty())
                        || (name == "paste-style" && self.text_style_clipboard.is_none())
                        || (matches!(name, "edit-slide" | "copy-style") && selected.len() > 1),
                )
                .on_click(move |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.slide_context_action(target.clone(), name, window, cx)
                    })
                    .ok();
                })
                .into()
        };
        let mut entries: Vec<MenuEntry> = vec![
            action("cue.menu.editSlide", "edit-slide"),
            MenuEntry::Separator,
        ];
        if selected_cues.clone().any(|cue| cue["disabled"] == true) {
            entries.push(action("cue.menu.enable", "enable"));
        }
        if selected_cues.clone().any(|cue| cue["disabled"] != true) {
            entries.push(action("cue.menu.disable", "disable"));
        }
        entries.push(MenuEntry::Separator);
        let owner = cx.weak_entity();
        let theme_item = item.id.clone();
        let theme_slides = selected.clone();
        let value = cue["presentationThemeId"].as_str().unwrap_or("").to_owned();
        entries.push(MenuItem::new(t.t("cue.menu.themes"))
            .disabled(self.runtime.content.read(cx).themes.is_empty())
            .on_click(move |_, _, cx| {
                let _ = owner.update(cx, |view, cx| {
                    let close = cx.weak_entity();
                    let runtime = view.runtime.clone();
                    let (item, slides) = (theme_item.clone(), theme_slides.clone());
                    view.theme_picker = Some(crate::theme_picker::ThemePicker::dialog(
                        runtime.clone(), &value, Vec::new(),
                        move |_, cx| {
                            let _ = close.update(cx, |view, cx| {
                                view.theme_picker = None;
                                cx.notify();
                            });
                        },
                        move |assignment, _, cx| actions::save_context_edit(&runtime, &item,
                            json!({"type":"setSlidesTheme","slideIds":slides,"assignment":assignment}), cx).detach(),
                        cx,
                    ));
                    cx.notify();
                });
            }).into());
        entries.push(action("cue.menu.transitions", "transitions"));
        entries.push(action("cue.menu.shortcut", "shortcut"));
        entries.push(action("cue.menu.completion", "completion"));
        if selected_cues.any(|slide| timer_seconds(slide).is_some()) {
            entries.push(action("cue.menu.removeCompletion", "remove-completion"));
        }
        if !reflow || selected.len() == 1 {
            entries.push(MenuEntry::Separator);
            entries.extend(self.slide_action_entries(item, cue, cx));
        }
        entries.push(MenuEntry::Separator);
        entries.extend(slide_menus(self, item, cue, selected.clone(), anchor, cx));
        entries.extend([
            MenuEntry::Separator,
            action("cue.menu.copyTextStyle", "copy-style"),
            action("cue.menu.pasteTextStyle", "paste-style"),
            MenuEntry::Separator,
            action("common.cut", "cut"),
            action("common.copy", "copy"),
            action("common.paste", "paste"),
            action("common.duplicate", "duplicate"),
            action("common.delete", "delete"),
        ]);
        let weak = cx.weak_entity();
        Some(
            ContextMenu::new("cue-context", position, entries, move |_, _, cx| {
                weak.update(cx, |view, cx| {
                    view.menu = None;
                    view.reflow_menu = None;
                    cx.notify();
                })
                .ok();
            })
            .into_any_element(),
        )
    }
    fn arrangement_document(&self, cx: &App) -> Option<model::DocumentSeed> {
        let content = self.runtime.content.read(cx);
        let document = if self.continuous {
            let ui = self.runtime.ui.read(cx);
            let entry = content
                .playlist(&ui.selected_playlist_id)?
                .entries
                .get(ui.selected_documents.first()?.index?)?;
            self.documents
                .iter()
                .find(|document| document.entry == entry.id)?
        } else {
            self.documents.first()?
        };
        model::DocumentSeed::current_arrangement(document, content)
    }

    fn select_arrangement(&mut self, id: &str, cx: &mut Context<Self>) {
        self.arrangements_bar.dismiss();
        cx.notify();
        let Some(document) = self.arrangement_document(cx) else {
            return;
        };
        let entry = (!document.entry.is_empty())
            .then(|| (document.playlist.clone(), document.entry.clone()));
        if let Some(task) = arrangements::select_arrangement(
            &self.runtime,
            cx,
            &document.item.id,
            id,
            entry
                .as_ref()
                .map(|(playlist, entry)| (playlist.as_str(), entry.as_str())),
        ) {
            task.detach();
        }
    }

    fn edit_arrangement(&mut self, id: &str, edit: SectionEdit, cx: &mut Context<Self>) {
        let Some(document) = self.arrangement_document(cx) else {
            return;
        };
        if id.is_empty() {
            return;
        }
        if let Some(task) =
            arrangements::edit_sections(&self.runtime, cx, &document.item.id, id, edit)
        {
            task.detach();
        }
    }

    fn arrangement_panel(&self, document: &Document, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.runtime
            .ui
            .read(cx)
            .arrangement_editor
            .as_ref()
            .filter(|editor| editor.item_id == document.item.id)?;
        let current =
            model::DocumentSeed::current_arrangement(document, self.runtime.content.read(cx))?;
        self.arrangement_bar(current, cx)
    }
}
impl Focusable for CueView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for CueView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_view_options(cx);
        self.rebuild(cx);
        self.sync_reflow_item(window, cx);
        let request = self.runtime.ui.read(cx).header_editor.clone();
        if self
            .header_editor
            .as_ref()
            .map(|editor| &editor.read(cx).request)
            != request.as_ref()
        {
            self.header_editor = request.and_then(|request| {
                let entry = self
                    .runtime
                    .content
                    .read(cx)
                    .playlist(&request.playlist)?
                    .entries
                    .iter()
                    .find(|entry| entry.id == request.entry)?
                    .clone();
                let runtime = self.runtime.clone();
                Some(cx.new(|cx| headers::Editor::new(runtime, request, &entry, window, cx)))
            });
        }
        self.tiles.borrow_mut().clear();
        if let Some((item, slide)) = self.pending_reflow.take() {
            let slides = self
                .runtime
                .content
                .read(cx)
                .items
                .get(&item)
                .and_then(|item| item.value["slides"].as_array().cloned());
            if let Some(slides) =
                slides.filter(|slides| slides.is_empty() || slides.iter().any(|s| s["id"] == slide))
            {
                let (rows, observers) = Self::reflow_rows(&slides, window, cx);
                if let Some((_, state)) = rows.iter().find(|(id, _)| *id == slide) {
                    let cursor = self.reflow_cursor.take();
                    state.update(cx, |state, cx| {
                        state.focus(window, cx);
                        if let Some(cursor) = cursor {
                            state.set_selected_range(cursor..cursor, cx);
                        }
                    });
                }
                self.nonce += 1;
                self.form = Some(Form {
                    kind: FormKind::Text(slide.clone()),
                    item: item.clone(),
                    fields: Vec::new(),
                    rows,
                    autosave: None,
                    splits: Vec::new(),
                    close_after_splits: false,
                    saving: false,
                    error: String::new(),
                    nonce: self.nonce,
                    _observers: observers,
                });
                self.reflow_scroll_after_layout(&slide, cx);
            }
        }
        let reflow_slides = self.reflow_open().then(|| self.reflow_overlay(cx));
        if let Some(slides) = &reflow_slides {
            self.prepare_reflow_thumbnails(slides, cx);
        } else {
            self.reflow_thumbnails.clear();
        }
        if let (Some(form), Some(slides)) = (self.form.as_ref(), reflow_slides) {
            return div()
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(self.reflow_list(form, &slides, cx))
                        .child(self.reflow_previews(form, &slides, window, cx)),
                )
                .child(self.reflow_footer(form, cx))
                .children(self.menu_element(cx))
                .children(self.quick_editor(cx))
                .children(self.theme_picker.clone())
                .into_any_element();
        }
        let theme = *cx.theme();
        let metrics = (theme.metrics.control_height, theme.metrics.font_sm);
        if self.list_metrics != metrics {
            self.list_metrics = metrics;
            self.scroll.remeasure_items(0..self.rows.len());
            self.playlist_scroll.reset(self.playlist_rows.len());
            self.estimated_for = Default::default();
        }
        let live = self.runtime.output.read(cx).live.clone();
        let live_key = (
            live["liveItemId"].clone(),
            live["liveSlideId"].clone(),
            live["liveCueInstanceId"].clone(),
            live["announcements"]["selectionId"].clone(),
        );
        if live_key != self.live_key {
            let announced = live_key.3 != self.live_key.3 && !live_key.3.is_null();
            self.live_key = live_key;
            self.next_media = None;
            if let Some(row) = self.rows.iter().position(|(document, start, end)| {
                self.documents[*document].cues[*start..*end]
                    .iter()
                    .any(|cue| {
                        let document = &self.documents[*document];
                        if announced {
                            model::is_announcement_live(&live, document, cue)
                        } else {
                            model::is_presentation_live(&live, document, cue)
                        }
                    })
            }) {
                if !announced {
                    self.prepare_next_media(row, cx);
                }
                self.reveal_cues(row, cx);
            }
        }
        self.reveal_playlist_selection(cx);
        let t = *cx.global::<Translator>();
        let active = (!self.continuous)
            .then(|| self.documents.first().cloned())
            .flatten();
        if self.notes.as_ref().is_some_and(|notes| {
            !self
                .documents
                .iter()
                .any(|document| document.item.id == notes.item)
        }) {
            self.close_notes(cx);
        }
        let marker = if self.continuous {
            None
        } else {
            let content = self.runtime.content.read(cx);
            let ui = self.runtime.ui.read(cx);
            model::selected_playlist_entry(content, ui)
                .filter(|(_, entry)| entry.kind != EntryKind::Presentation)
                .map(|(index, entry)| (index, entry.clone()))
        };
        let show_marker = marker.is_some();
        let mut header = PanelHeader::new(
            active
                .as_ref()
                .map(|document| {
                    document
                        .item
                        .arrangements
                        .iter()
                        .find(|arrangement| arrangement.id == document.arrangement)
                        .map_or_else(
                            || document.item.title.clone(),
                            |arrangement| {
                                format!("{} - [ {} ]", document.item.title, arrangement.name)
                            },
                        )
                })
                .unwrap_or_default(),
        );
        let header = if let Some((index, entry)) = marker {
            self.playlist_heading(entry, index, window, cx)
        } else {
            if let Some(document) = &active {
                header = self.presentation_header_actions(header, document, None, window, cx);
            }
            header.into_any_element()
        };
        self.drop_hidden_previews();
        self.sync_pinned_heading(cx);
        let (measure_pinned, pinned) = self
            .pinned_heading_elements(window, cx)
            .map(|[measure, draw]| (measure, draw))
            .unzip();
        let gutter = theme.metrics.scrollbar_width();
        let body = if self.rows.is_empty() && (!self.continuous || self.playlist_rows.is_empty()) {
            self.visible.clear();
            div().flex_1().into_any_element()
        } else if self.continuous {
            gpui::list(
                self.playlist_scroll.clone(),
                cx.processor(|view, index, window, cx| view.playlist_row(index, window, cx)),
            )
            .flex_1()
            .min_h_0()
            .pr(gutter)
            .into_any_element()
        } else {
            gpui::list(
                self.scroll.clone(),
                cx.processor(|view, row, _, cx| view.cue_row(row, false, cx)),
            )
            .flex_1()
            .min_h_0()
            .pr(gutter)
            .into_any_element()
        };
        let viewport = self.viewport.clone();
        let owner = cx.weak_entity();
        let body = div()
            .relative()
            .debug_selector(|| "cue-list-viewport".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &gpui::MouseDownEvent, window, cx| {
                    if !view.loading
                        && view.quick_edit.is_none()
                        && !view
                            .tiles
                            .borrow()
                            .values()
                            .any(|b| b.contains(&event.position))
                    {
                        view.focus.focus(window, cx);
                        view.marquee = Some(orbit_ui::controls::Marquee::new(event.position));
                        cx.notify();
                    }
                }),
            )
            .children(measure_pinned)
            .child(body)
            .children(pinned)
            .child(orbit_ui::controls::Marquee::overlay(
                self.marquee,
                cx,
                |view| &mut view.marquee,
                Self::select_area,
            ))
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        let changed = viewport.borrow().is_none_or(|old| old.size != bounds.size);
                        *viewport.borrow_mut() = Some(bounds);
                        if changed {
                            owner
                                .update(cx, |view, cx| {
                                    view.playlist_scroll
                                        .remeasure_items(0..view.playlist_rows.len());
                                    cx.notify();
                                })
                                .ok();
                        }
                        // A list forgets its height estimates when its width changes.
                        owner
                            .update(cx, |view, cx| {
                                let list = if view.continuous {
                                    &view.playlist_scroll
                                } else {
                                    &view.scroll
                                };
                                let laid_out = (view.continuous, list.viewport_bounds().size.width);
                                if view.estimated_for != laid_out {
                                    list.clone()
                                        .with_uniform_item_height(view.estimated_row_height(cx));
                                    view.estimated_for = laid_out;
                                }
                            })
                            .ok();
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when(!self.rows.is_empty() || self.continuous, |body| {
                body.child(Scrollbar::vertical(
                    "cue-list-scroll",
                    if self.continuous {
                        &self.playlist_scroll
                    } else {
                        &self.scroll
                    },
                ))
            });
        let weak = cx.weak_entity();
        let new_slide_button = self.new_slide_button.clone();
        let footer = div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap(theme.metrics.space_xs)
            .p(theme.metrics.space_xs)
            .border_t_1()
            .border_color(theme.colors.border)
            .child(
                div()
                    .on_children_prepainted(move |bounds, _, _| {
                        new_slide_button.set(bounds.first().copied().unwrap_or_default());
                    })
                    .child(
                        IconButton::new(
                            "cue-new-slide",
                            "plus",
                            t.t("presentation.command.newSlide"),
                        )
                        .disabled(active.is_none())
                        .on_click({
                            let weak = cx.weak_entity();
                            move |_, window, cx| {
                                weak.update(cx, |view, cx| view.command("newSlide", window, cx))
                                    .ok();
                            }
                        }),
                    ),
            )
            .child(self.transitions.clone())
            .child(div().flex_1())
            .child(
                SegmentedControl::new(
                    "cue-view-mode",
                    t.t("cue.view.easy"),
                    vec![
                        SegmentedOption::icon(Mode::Grid, "layout-grid", t.t("cue.view.grid")),
                        SegmentedOption::icon(Mode::Easy, "letter-t", t.t("cue.view.easy")),
                        SegmentedOption::icon(Mode::Table, "table", t.t("cue.view.table")),
                    ],
                    self.mode,
                )
                .on_change(move |mode, _, cx| {
                    weak.update(cx, |view, cx| view.set_view(mode.key(), cx))
                        .ok();
                }),
            )
            .child(self.view_options_button(window, cx))
            .child(
                div()
                    .w(theme.metrics.control_height * 4.)
                    .child(orbit_ui::controls::RangeInput::new(&self.size).label(t.t("cue.size"))),
            );
        let menu = self.menu_element(cx);
        let notes = (!self.continuous && !show_marker)
            .then(|| self.notes_element(cx))
            .flatten();
        let arrangement_menu = self.arrangement_menu_element(cx);
        let arrangement = active
            .as_ref()
            .filter(|_| !show_marker)
            .and_then(|document| self.arrangement_panel(document, cx));
        let timeline = active
            .as_ref()
            .filter(|_| !show_marker)
            .and_then(|document| self.timeline_for(document, cx));
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .track_focus(&self.focus)
            .tab_index(0)
            .id("cue-workspace")
            .aria_label(t.t("shell.slideCues"))
            .on_key_down(cx.listener(Self::key_down))
            .capture_any_mouse_down(cx.listener(|view, event: &gpui::MouseDownEvent, _, cx| {
                let on_slide = view
                    .tiles
                    .borrow()
                    .values()
                    .any(|bounds| bounds.contains(&event.position));
                let adding = view.new_slide_button.get().contains(&event.position);
                if !on_slide && !adding && view.quick_edit.is_none() {
                    view.clear_slide_selection(cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|view, event: &gpui::MouseDownEvent, _, cx| {
                if view.menu.is_none()
                    && view.quick_edit.is_none()
                    && !view.selection_tool_open.get()
                    && !view.selection_tools.get().contains(&event.position)
                {
                    view.clear_slide_selection(cx);
                }
            }))
            .when(
                self.press.as_ref().is_some_and(|press| press.dragging),
                |el| el.cursor_grabbing(),
            )
            .on_mouse_move(cx.listener(|view, event: &gpui::MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    if view.press.take().is_some() {
                        cx.notify();
                    }
                    return;
                }
                let Some(press) = view.press.as_ref().filter(|press| {
                    press.generation == view.loaded_generation
                        && (press.dragging
                            || crate::gap::moved_far_enough(
                                press.start,
                                event.position,
                                cx.theme().metrics.space_xs,
                            ))
                }) else {
                    return;
                };
                let over_timeline = view
                    .timeline_for(&view.documents[press.document], cx)
                    .is_some_and(|timeline| {
                        timeline.update(cx, |timeline, cx| timeline.drag_slides(event.position, cx))
                    });
                let gap = if over_timeline {
                    None
                } else {
                    view.gap_from(press.document, event.position)
                };
                if !press.dragging || gap != press.gap {
                    if let Some(press) = view.press.as_mut() {
                        press.dragging = true;
                        press.gap = gap;
                    }
                    view.suppress_click = true;
                    cx.notify();
                }
                if over_timeline {
                    return;
                }
                let Some(press) = view.press.as_ref().filter(|press| press.dragging) else {
                    return;
                };
                let Some(bounds) = *view.viewport.borrow() else {
                    return;
                };
                let zone = cx.theme().metrics.control_height;
                if view.continuous {
                    let top = view.playlist_scroll.logical_scroll_top().item_ix;
                    let index = if event.position.y < bounds.top() + zone {
                        top.saturating_sub(1)
                    } else if event.position.y > bounds.bottom() - zone {
                        (top + 1).min(view.playlist_rows.len().saturating_sub(1))
                    } else {
                        top
                    };
                    if index != top {
                        view.playlist_scroll.scroll_to(ListOffset {
                            item_ix: index,
                            offset_in_item: px(0.),
                        });
                        cx.notify();
                    }
                    return;
                }
                if event.position.y < bounds.top() + zone {
                    let top = view.scroll.logical_scroll_top();
                    view.scroll.scroll_to(ListOffset {
                        item_ix: top.item_ix.saturating_sub(1),
                        offset_in_item: px(0.),
                    });
                    cx.notify();
                } else if event.position.y > bounds.bottom() - zone {
                    let document = &view.documents[press.document];
                    let target = document.item.value["slides"]
                        .as_array()
                        .and_then(|slides| slides.get(press.gap?.saturating_sub(1)));
                    let row = view.rows.iter().position(|(doc, start, end)| {
                        *doc == press.document
                            && view.documents[*doc].cues[*start..*end]
                                .iter()
                                .any(|cue| target.is_some_and(|target| cue["id"] == target["id"]))
                    });
                    if let Some(row) = row {
                        reveal_row(&view.scroll, (row + 1).min(view.rows.len() - 1), px(0.));
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, event: &gpui::MouseUpEvent, _, cx| {
                    view.finish_drag(event.position, cx)
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, event: &gpui::MouseUpEvent, _, cx| {
                    view.finish_drag(event.position, cx)
                }),
            )
            .when(!self.continuous, |el| el.child(header))
            .children(arrangement)
            .children(timeline)
            .children(notes)
            .child(body)
            .child(footer)
            .children(menu)
            .children(self.quick_editor(cx))
            .children(self.theme_picker.clone())
            .children(arrangement_menu)
            .into_any_element()
    }
}

pub(crate) fn timer_badge(slide: &Value, cx: &App) -> Option<gpui::Div> {
    let seconds = crate::automation::slide_authoring::duration_text(timer_seconds(slide)?);
    let theme = cx.theme();
    let m = theme.metrics;
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(m.space_2xs)
            .h(m.font_lg + m.space_2xs)
            .px(m.space_xs)
            .text_color(theme.colors.text_strong)
            .text_size(m.font_sm)
            .font_weight(gpui::FontWeight::BOLD)
            .child(seconds)
            .when(slide["completionTargetType"] == "FIRST", |badge| {
                badge.child(
                    orbit_ui::icon("arrow-first")
                        .size(m.font_lg)
                        .text_color(theme.colors.text_strong),
                )
            }),
    )
}

pub(crate) fn shortcut_badge(shortcut: &str, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let size = theme.metrics.font_lg + theme.metrics.space_2xs;
    div()
        .min_w(size)
        .h(size)
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme.metrics.radius_md)
        .bg(theme.colors.cue_shortcut)
        .text_color(theme.colors.cue_shortcut_text)
        .text_size(theme.metrics.font_sm)
        .font_weight(gpui::FontWeight::EXTRA_BOLD)
        .child(shortcut.to_ascii_uppercase())
}

fn trim_blank_lines(mut text: &str) -> &str {
    while let Some((line, rest)) = text.split_once('\n') {
        if !line.trim_matches([' ', '\t', '\r']).is_empty() {
            break;
        }
        text = rest;
    }
    text
}
fn join_content(first: &str, second: &str) -> String {
    let (first, second) = (first.trim_end(), second.trim_start());
    if first.is_empty() {
        second.into()
    } else if second.is_empty() {
        first.into()
    } else {
        format!("{first}\n{second}")
    }
}
/// Scrolls only when the row is not fully in view below the `covered` top edge.
fn reveal_row(list: &ListState, row: usize, covered: Pixels) {
    scroll_row_into_view(list, row);
    if covered > px(0.)
        && list
            .bounds_for_item(row)
            .is_none_or(|bounds| bounds.top() < list.viewport_bounds().top() + covered)
    {
        list.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: -covered,
        });
    }
}

fn scroll_row_into_view(list: &ListState, row: usize) {
    let before = list.logical_scroll_top();
    let measured = list.bounds_for_item(row).is_some();
    list.scroll_to_reveal_item(row);
    let after = list.logical_scroll_top();
    if row <= before.item_ix {
        return;
    }
    if after.item_ix == before.item_ix && after.offset_in_item <= before.offset_in_item {
        // GPUI scrolls back within the top row when the target is already in view.
        list.scroll_to(before);
    } else if !measured {
        list.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(0.),
        });
    }
}

// The size slider runs from 2 to 8, opposite to the column count.
fn table_height(columns: usize) -> Pixels {
    px(72. + ((8 - columns) as f32 * (128. / 6.)).round())
}

pub(crate) fn label_choices<F: Fn((), &mut Window, &mut App) + 'static>(
    labels: Vec<crate::settings::SlideLabel>,
    cue: &Value,
    cx: &App,
    assign: impl Fn(Option<(String, String)>) -> F,
) -> Vec<MenuEntry> {
    let t = cx.global::<Translator>();
    let mut label_entries: Vec<MenuEntry> = vec![MenuItem::new(t.t("cue.menu.noLabel"))
        .on_click(assign(None))
        .into()];
    if !labels.is_empty() {
        label_entries.push(MenuEntry::Separator);
    }
    for label in labels {
        label_entries.push(
            slide_menu::colored_choice(&label.name, parse_hex_color(&label.color), cx)
                .checked(
                    cue["label"].as_str() == Some(label.name.as_str())
                        && cue["labelColor"]
                            .as_str()
                            .unwrap_or("transparent")
                            .eq_ignore_ascii_case(&label.color),
                )
                .on_click(assign(Some((label.name, label.color))))
                .into(),
        );
    }
    label_entries
}
pub(crate) fn selection_frame(cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let width = theme.metrics.space_xs;
    div()
        .absolute()
        .left(-width)
        .right(-width)
        .top(-width)
        .bottom(-width)
        .border(width)
        .border_color(theme.colors.selected)
}
fn cue_badge(
    index: usize,
    t: Translator,
) -> impl Fn(&str, &str, AnyElement) -> gpui::Stateful<gpui::Div> {
    move |name: &str, label: &str, content: AnyElement| {
        let id = format!("{name}-{index}");
        let label = t.t(label);
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .flex_none()
            .aria_label(label.clone())
            .tooltip(orbit_ui::controls::tooltip_text(label))
            .child(content)
    }
}
pub(crate) fn cue_footer(
    cue: &Value,
    index: usize,
    group: &str,
    label: String,
    color: gpui::Rgba,
    table: bool,
    cx: &App,
) -> gpui::Div {
    let theme = *cx.theme();
    let completion = match cue["completionTargetType"].as_str() {
        Some("NEXT" | "FIRST") if timer_seconds(cue).is_some() => None,
        Some("NEXT") => Some(("arrow-right", "completion.next")),
        Some("FIRST") => Some(("arrow-first", "completion.first")),
        Some("RANDOM") => Some(("arrows-shuffle", "completion.random")),
        _ => None,
    };

    let t = *cx.global::<Translator>();
    let badge = cue_badge(index, t);
    // `.cue-card-label`: the slide's own label, in its own color.
    let label_chip = cue["label"]
        .as_str()
        .filter(|name| !name.is_empty())
        .map(|name| {
            let color = cue["labelColor"].as_str().and_then(parse_hex_color);
            (name.to_string(), color)
        });
    div()
        .debug_selector(move || format!("cue-footer-{index}"))
        .flex_none()
        .h(if table {
            theme.metrics.font_xl
        } else {
            theme.metrics.row_height
        })
        .flex()
        .items_center()
        .when(table, |el| el.ml(theme.metrics.space_md))
        .gap(theme.metrics.space_snug)
        .px(theme.metrics.space_snug)
        .bg(color)
        .text_size(theme.metrics.font_sm)
        .when(!table, |el| el.child((index + 1).to_string()))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .when(!label.is_empty(), |name| {
                    let selector = format!("cue-group-{index}-{group}");
                    name.debug_selector(move || selector.clone())
                })
                .child(label),
        )
        .when_some(label_chip, |el, (name, color)| {
            el.child(
                div()
                    .debug_selector(move || format!("cue-label-{index}"))
                    .flex_none()
                    .max_w(gpui::relative(0.5))
                    .px(theme.metrics.space_xs)
                    .truncate()
                    .rounded(theme.metrics.radius_sm)
                    .when_some(color, |el, color| el.bg(color))
                    .text_color(theme.colors.text_strong)
                    .text_size(theme.metrics.font_xs)
                    .child(name),
            )
        })
        .when(!cue["transition"].is_null(), |el| {
            el.child(badge(
                "cue-transition",
                "media.transitions",
                orbit_ui::icon("square-half")
                    .text_color(theme.colors.accent)
                    .into_any_element(),
            ))
        })
        .when_some(completion, |el, (icon, label)| {
            el.child(badge(
                "cue-completion",
                label,
                orbit_ui::icon(icon).into_any_element(),
            ))
        })
}

/// A `#rrggbb` or `#rrggbbaa` color of user data; anything else is not drawn.
pub(crate) fn parse_hex_color(text: &str) -> Option<gpui::Rgba> {
    let hex = text.strip_prefix('#')?;
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok().map(gpui::rgb),
        8 => u32::from_str_radix(hex, 16).ok().map(gpui::rgba),
        _ => None,
    }
}
