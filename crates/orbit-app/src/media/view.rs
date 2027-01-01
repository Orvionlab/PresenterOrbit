#[path = "action_fields.rs"]
mod action_fields;
#[path = "assets.rs"]
mod assets;
pub(crate) use assets::transparency_background;
#[path = "audio_bin.rs"]
mod audio_bin;
#[path = "soundboard.rs"]
mod soundboard;
pub use audio_bin::AudioBin;
#[path = "crop.rs"]
mod crop;
#[path = "effects.rs"]
mod effects;
#[path = "gesture.rs"]
mod gesture;
#[path = "inspector.rs"]
mod inspector;
#[path = "inspector_window.rs"]
mod inspector_window;
#[path = "macro_inspector.rs"]
mod macro_inspector;
pub(crate) use macro_inspector::{ActionOwner, MacroMedia};
#[path = "listing.rs"]
mod listing;
#[path = "maintenance.rs"]
mod maintenance;
#[path = "markers.rs"]
mod markers;
#[path = "menu.rs"]
mod menu;
pub(crate) use menu::choice_submenu;
pub(crate) use menu::reveal_asset;
#[path = "motion_background.rs"]
mod motion_background;
#[path = "next_cue.rs"]
mod next_cue;
#[path = "preview.rs"]
mod preview;
#[path = "preview_timeline.rs"]
mod preview_timeline;
#[path = "routing.rs"]
mod routing;
#[path = "tree.rs"]
mod tree;
#[path = "video_inputs_inspector.rs"]
mod video_inputs_inspector;
use super::model::{self, text, Playlist};
use crate::collections::model::DropMode;
use crate::state::runtime::Runtime;
use crate::state::view_state::{MediaView, MotionDraft, NamedScroll, SoundboardView};
use gpui::{
    div, prelude::*, uniform_list, Context, Entity, ExternalPaths, Focusable, Render, SharedString,
    Subscription, Window,
};
use orbit_ui::controls::Dialog;
use orbit_ui::controls::{
    input_state, ActionButton, ButtonVariant, IconButton, InputState, PanelHeader, Scrollbar,
    Select, SelectOption, TextInput,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

#[path = "video_loop.rs"]
pub(crate) mod video_loop;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
pub(crate) use tree::AssetDrag;

#[path = "preload.rs"]
mod preload;

pub struct MediaBin {
    loop_dialog: Option<video_loop::LoopDialog>,
    loop_memory: video_loop::LoopMemory,
    /// The media the delete question is about.
    delete_dialog: Option<menu::DeleteTargets>,
    pending_trash: Option<menu::DeleteTargets>,
    pub sidebar_width: f32,
    pub sidebar_collapsed: bool,
    asset_preview_busy: bool,
    preview_playing: bool,
    preview_offset: f64,
    preview_epoch: std::time::Instant,
    backgrounds: Vec<Value>,
    graphics_press: Option<gesture::GraphicsPress>,
    suppress_click: bool,
    card_bounds: std::rc::Rc<
        std::cell::RefCell<std::collections::HashMap<String, gpui::Bounds<gpui::Pixels>>>,
    >,
    grid_bounds: std::rc::Rc<std::cell::RefCell<Option<gpui::Bounds<gpui::Pixels>>>>,
    grid_scroll: gpui::UniformListScrollHandle,
    graphics_items_focus: gpui::FocusHandle,
    graphics_library_focus: gpui::FocusHandle,
    graphics_library_scroll: gpui::ScrollHandle,
    audio_card_bounds: std::rc::Rc<
        std::cell::RefCell<std::collections::HashMap<String, gpui::Bounds<gpui::Pixels>>>,
    >,
    audio_grid_bounds: std::rc::Rc<std::cell::RefCell<Option<gpui::Bounds<gpui::Pixels>>>>,
    audio_library_focus: gpui::FocusHandle,
    audio_library_scroll: gpui::ScrollHandle,
    audio_items_focus: gpui::FocusHandle,
    audio_scroll: gpui::UniformListScrollHandle,
    thumbnail_status: String,
    maintenance_busy: bool,
    maintenance_error: String,
    marker_draft: Option<Value>,
    marker_baseline: Option<Value>,
    marker_menu: Option<(Option<String>, gpui::Point<gpui::Pixels>)>,
    marker_editor: Option<(String, markers::MarkerEditor)>,
    selected_marker: Option<String>,
    marker_clipboard: Option<Value>,
    macro_media: Option<MacroMedia>,
    slide_media: Option<macro_inspector::SlideMedia>,
    inspector_open: bool,
    inspector_window: inspector_window::InspectorWindowState,
    soundboard: Option<gpui::AnyWindowHandle>,
    soundboard_view: Option<SoundboardView>,
    soundboard_scroll: gpui::ScrollHandle,
    /// The open title menu, with the focus to give back when it closes.
    inspector_picker: Option<(gpui::Bounds<gpui::Pixels>, Option<gpui::FocusHandle>)>,
    inspector_video_input: bool,
    inspector_choice: crate::settings::rows::ChoiceMenu,
    video_action: Option<video_inputs_inspector::VideoAction>,
    inspector_rename: bool,
    video_inspector_source: Option<(gpui::Bounds<gpui::Pixels>, Option<gpui::FocusHandle>)>,
    inspector_tab: usize,
    inspector_waveform: Option<inspector::Waveform>,
    routing_open: bool,
    routing_sliders: std::collections::HashMap<String, routing::GainSlider>,
    inspector_transition: Option<Entity<crate::transitions::TransitionDefaults>>,
    preview_position: f64,
    preview_trim_drag: Option<preview_timeline::TrimDrag>,
    preview_marker_drag: Option<preview_timeline::MarkerDrag>,
    crop_drag: Option<crop::CropDrag>,
    details: std::collections::HashMap<String, assets::AssetDetails>,
    /// Shown media whose file is not downloaded to this computer.
    cloud_only: HashSet<String>,
    preparation: preload::Preparation,
    grid_columns: usize,
    grid_size: Entity<orbit_ui::controls::SliderState>,
    filter_input: Option<Entity<InputState>>,
    filter_query: String,
    visible: Vec<usize>,
    transitions: Entity<crate::transitions::TransitionDefaults>,
    library_rename: Option<tree::LibraryRename>,
    library_menu: Option<(gpui::Point<gpui::Pixels>, bool)>,
    audio_create_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    library_menu_id: Option<String>,
    library_drop: Option<(String, DropMode)>,
    folder_open: Option<(String, gpui::Task<()>)>,
    transport_rate_slider: Option<(Entity<orbit_ui::controls::SliderState>, Subscription)>,
    menu_position: Option<gpui::Point<gpui::Pixels>>,
    motion_menu_anchor: Option<gpui::Bounds<gpui::Pixels>>,
    clipboard: Option<Value>,
    graphics_drop: Option<(String, bool, String)>,
    effect_preview: Entity<orbit_ui::FrameView>,
    effect_preview_key: Value,
    rendered_media_preview: Option<effects::MediaPreviewFrame>,
    queued_thumbnail: Option<effects::ThumbnailCapture>,
    pending_thumbnail: Option<(String, Option<std::sync::Arc<gpui::RenderImage>>)>,
    maintenance: Option<(bool, Value)>,
    maintenance_request: u64,
    effect_menu: Option<effects::OpenEffectMenu>,
    /// Opens the preset menu unless a second click turns the press into a rename.
    effect_menu_delay: Option<gpui::Task<()>>,
    effect_preset_rename: Option<crate::inline_name::InlineName>,
    effect_preset_dialog: Option<effects::PresetDialog>,
    motion_editor: Option<motion_background::MotionEditor>,
    motion_draft: Option<MotionDraft>,
    effect_catalog: Vec<Value>,
    inputs: inspector::Inputs,
    preview: Arc<Mutex<orbit_host::PreviewAudio>>,
    preview_stream: Arc<Mutex<Option<orbit_host::native_compositor::NativeCompositor>>>,
    preview_generation: Arc<AtomicU64>,
    runtime: Runtime,
    grid: bool,
    /// Which bin the open library menu, rename, or create action belongs to.
    audio: bool,
    /// The audio utility tab's playlists section shows only its header.
    pub audio_collapsed: bool,
    library: String,
    audio_library: String,
    graphics_library_selection: crate::collections::selection::RowSelection,
    audio_library_selection: crate::collections::selection::RowSelection,
    audio_item_selection: crate::collections::selection::RowSelection,
    audio_rows: Vec<Value>,
    audio_visible: Vec<usize>,
    audio_filter_input: Option<Entity<InputState>>,
    audio_filter_query: String,
    audio_fade: Option<audio_bin::AudioFade>,
    workspace: String,
    /// The workspace and search paths the last automatic relink ran for.
    relink_key: Option<String>,
    source: crate::state::workspace::Workspace,
    media: Vec<Value>,
    libraries: Vec<Value>,
    rows: Vec<Value>,
    playlist: Playlist,
    next_cue: Option<next_cue::Taken>,
    airing: next_cue::Airing,
    next_cue_lead: Duration,
    selected: String,
    marquee: Option<orbit_ui::controls::Marquee>,
    graphics_selected: HashSet<String>,
    graphics_anchor: Option<String>,
    graphics_selection_library: String,
    rename: Option<listing::ItemRename>,
    mutation_request: u64,
    busy: bool,
    video_inputs: Entity<super::VideoInputs>,
    _subscriptions: Vec<Subscription>,
}
pub struct MotionEditorChanged;
impl gpui::EventEmitter<MotionEditorChanged> for MediaBin {}

/// What the motion background editor opens with.
#[derive(Clone, Copy, PartialEq)]
pub enum MotionStart {
    New,
    Selected,
    Last,
}

pub struct SidebarChanged;
impl gpui::EventEmitter<SidebarChanged> for MediaBin {}

fn columns_for(size: f32) -> usize {
    (12. - 11. * size).round() as usize
}

impl MediaBin {
    pub fn scroll_lists(&self) -> Vec<NamedScroll> {
        vec![
            ("media-libraries", self.graphics_library_scroll.clone()),
            ("media", self.grid_scroll.0.borrow().base_handle.clone()),
            ("audio-libraries", self.audio_library_scroll.clone()),
            ("audio", self.audio_scroll.0.borrow().base_handle.clone()),
            ("sound-results", self.soundboard_scroll.clone()),
        ]
    }

    pub fn view_state(&self, cx: &gpui::App) -> MediaView {
        MediaView {
            library: self.library.clone(),
            audio_library: self.audio_library.clone(),
            soundboard: self.soundboard_view.clone(),
            grid: self.grid,
            size: self.grid_size.read(cx).value().end(),
            sidebar_collapsed: self.sidebar_collapsed,
            audio_collapsed: self.audio_collapsed,
            motion: self.motion_draft(cx),
        }
    }

    pub fn restore_view(&mut self, saved: MediaView, window: &mut Window, cx: &mut Context<Self>) {
        self.library = saved.library;
        self.audio_library = saved.audio_library;
        self.soundboard_view = saved.soundboard;
        self.grid = saved.grid;
        self.grid_columns = columns_for(saved.size);
        self.grid_size
            .update(cx, |size, cx| size.set_value(saved.size, window, cx));
        self.sidebar_collapsed = saved.sidebar_collapsed;
        self.audio_collapsed = saved.audio_collapsed;
        self.motion_draft = saved.motion;
        self.rebuild();
        cx.notify();
    }

    pub fn focus_filter(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.filter_input {
            window.focus(&input.read(cx).focus_handle(cx), cx);
        }
    }
    pub fn new(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        let output_subscription = cx.observe(&runtime.output, |this, _, cx| {
            let backgrounds = this.runtime.output.read(cx).live["backgrounds"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            if backgrounds != this.backgrounds.as_slice() {
                this.backgrounds = backgrounds.to_vec();
                this.file_unassigned(cx);
                this.rebuild();
            }
            let countdown = this
                .runtime
                .output
                .read(cx)
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot["linkedTextContext"]["audioCountdown"].clone())
                .unwrap_or(Value::Null);
            let mut live = (*this.runtime.output.read(cx).live).clone();
            this.playlist.reconcile(
                &this.workspace,
                &this.media,
                &this.libraries,
                &mut live,
                &countdown,
            );
            if live != *this.runtime.output.read(cx).live {
                this.runtime.output.update(cx, |output, cx| {
                    output.edit_live(|current| *current = live);
                    cx.notify();
                });
            }
            this.share_playlist(cx);
            cx.notify();
        });
        let subscription = cx.observe(&runtime.content, |this, _, cx| {
            this.refresh(cx);
        });
        let cue_media_subscription = cx.observe(&runtime.ui, |this, _, cx| {
            this.prepare_media(cx);
        });
        cx.on_release(|this, cx| {
            for (_, details) in this.details.drain() {
                if let Some(image) = details.image {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        let preview = Arc::new(Mutex::new(orbit_host::PreviewAudio::default()));
        let meter = preview.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(33))
                .await;
            if this.upgrade().is_none() {
                cx.background_spawn(async move {
                    drop(meter);
                })
                .await;
                break;
            }
            if this
                .update(cx, |this, cx| {
                    this.graphics_tick(cx);
                    this.preview_tick(cx);
                })
                .is_err()
            {
                cx.background_spawn(async move {
                    drop(meter);
                })
                .await;
                break;
            }
        })
        .detach();
        Self::watch_cloud_files(cx);
        let host = runtime.host.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { host.invoke("getMediaEffectCatalog", vec![]) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(catalog) => {
                        if let Some(catalog) = catalog.as_array() {
                            this.effect_catalog = catalog.clone();
                        }
                    }
                    Err(error) => this.runtime.status.update(cx, |status, cx| {
                        status.message = error;
                        cx.notify();
                    }),
                }
                cx.notify();
            });
        })
        .detach();
        let grid_size = orbit_ui::controls::range_state(0., 1., 0.01, 0.5, cx);
        Self::follow_audio_playlist(cx);
        Self::follow_next_cue(cx);
        let grid_subscription = cx.subscribe(
            &grid_size,
            |this, _, event: &orbit_ui::controls::SliderEvent, cx| {
                let orbit_ui::controls::SliderEvent::Change(value) = event else {
                    return;
                };
                this.grid_columns = columns_for(value.end());
                this.card_bounds.borrow_mut().clear();
                this.grid_scroll
                    .scroll_to_item(0, gpui::ScrollStrategy::Top);
                cx.notify();
            },
        );
        let video_inputs = cx.new(|cx| super::VideoInputs::new(runtime.clone(), cx));
        let video_inspector_request = cx.subscribe(
            &video_inputs,
            |this, _, request: &super::video_inputs::InspectVideoTile, cx| {
                this.open_video_inspector(&request.0, request.1, cx);
            },
        );
        let video_inputs_subscription = cx.observe(&video_inputs, |this, _, cx| {
            if this.inspector_open && this.inspector_video_input {
                cx.notify();
            }
        });
        Self {
            loop_dialog: None,
            loop_memory: Default::default(),
            delete_dialog: None,
            pending_trash: None,
            asset_preview_busy: false,
            preview_playing: false,
            preview_offset: 0.,
            preview_epoch: std::time::Instant::now(),
            backgrounds: vec![],
            graphics_press: None,
            suppress_click: false,
            audio_card_bounds: Default::default(),
            audio_grid_bounds: Default::default(),
            audio_library_focus: cx.focus_handle().tab_stop(true),
            audio_library_scroll: gpui::ScrollHandle::new(),
            audio_items_focus: cx.focus_handle().tab_stop(true),
            audio_scroll: gpui::UniformListScrollHandle::new(),
            card_bounds: Default::default(),
            grid_bounds: Default::default(),
            grid_scroll: gpui::UniformListScrollHandle::new(),
            graphics_items_focus: cx.focus_handle(),
            graphics_library_focus: cx.focus_handle().tab_stop(true),
            graphics_library_scroll: gpui::ScrollHandle::new(),
            thumbnail_status: String::new(),
            maintenance_busy: false,
            maintenance_error: String::new(),
            marker_draft: None,
            marker_baseline: None,
            marker_menu: None,
            marker_editor: None,
            selected_marker: None,
            marker_clipboard: None,
            macro_media: None,
            slide_media: None,
            inspector_open: false,
            inspector_window: Default::default(),
            soundboard: None,
            soundboard_view: None,
            soundboard_scroll: gpui::ScrollHandle::new(),
            inspector_picker: None,
            inspector_video_input: false,
            inspector_choice: Default::default(),
            video_action: None,
            inspector_rename: false,
            video_inspector_source: None,
            inspector_tab: 0,
            inspector_waveform: None,
            routing_open: false,
            routing_sliders: Default::default(),
            inspector_transition: None,
            preview_position: 0.,
            preview_trim_drag: None,
            preview_marker_drag: None,
            crop_drag: None,
            details: Default::default(),
            preparation: Default::default(),
            grid_columns: 7,
            grid_size,
            filter_input: None,
            filter_query: String::new(),
            visible: vec![],
            transitions: cx.new(|cx| {
                crate::transitions::TransitionDefaults::new(
                    crate::transitions::Kind::Media,
                    runtime.clone(),
                    cx,
                )
            }),
            sidebar_width: 176.,
            sidebar_collapsed: false,
            library_rename: None,
            library_menu: None,
            audio_create_bounds: None,
            library_drop: None,
            folder_open: None,
            library_menu_id: None,
            transport_rate_slider: None,
            menu_position: None,
            motion_menu_anchor: None,
            clipboard: None,
            graphics_drop: None,
            video_inputs: video_inputs.clone(),
            effect_preview: cx.new(|cx| orbit_ui::FrameView::new(|_, _| {}, cx)),
            effect_preview_key: Value::Null,
            rendered_media_preview: None,
            queued_thumbnail: None,
            pending_thumbnail: None,
            maintenance: None,
            maintenance_request: 0,
            effect_menu: None,
            effect_menu_delay: None,
            effect_preset_rename: None,
            effect_preset_dialog: None,
            motion_editor: None,
            motion_draft: None,
            effect_catalog: vec![],
            cloud_only: HashSet::new(),
            inputs: Default::default(),
            preview,
            preview_generation: Arc::new(AtomicU64::new(0)),
            preview_stream: Arc::default(),
            runtime,
            grid: true,
            audio: false,
            audio_collapsed: false,
            library: String::new(),
            audio_library: String::new(),
            graphics_library_selection: Default::default(),
            audio_library_selection: Default::default(),
            audio_item_selection: Default::default(),
            audio_rows: vec![],
            audio_visible: vec![],
            audio_filter_input: None,
            audio_filter_query: String::new(),
            workspace: String::new(),
            relink_key: None,
            source: Default::default(),
            media: vec![],
            libraries: vec![],
            rows: vec![],
            playlist: Playlist::default(),
            next_cue: None,
            airing: Default::default(),
            next_cue_lead: next_cue::DRAW,
            audio_fade: None,
            selected: String::new(),
            marquee: None,
            graphics_selected: HashSet::new(),
            graphics_anchor: None,
            graphics_selection_library: String::new(),
            rename: None,
            mutation_request: 0,
            busy: false,
            _subscriptions: vec![
                subscription,
                output_subscription,
                grid_subscription,
                cue_media_subscription,
                video_inspector_request,
                video_inputs_subscription,
            ],
        }
    }
    fn library_for(&self, audio: bool) -> &String {
        if audio {
            &self.audio_library
        } else {
            &self.library
        }
    }
    fn library_for_mut(&mut self, audio: bool) -> &mut String {
        if audio {
            &mut self.audio_library
        } else {
            self.graphics_library_selection = Default::default();
            &mut self.library
        }
    }
    /// The library of the bin the open menu or pending action belongs to.
    fn context_library(&self) -> &String {
        self.library_for(self.audio)
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let (path, source) = {
            let content = self.runtime.content.read(cx);
            (content.workspace_path.clone(), content.workspace.clone())
        };
        let switched_workspace = self.workspace != path;
        if switched_workspace {
            self.clear_macro_inspector();
            self.mutation_request += 1;
            self.busy = false;
            self.routing_open = false;
            self.routing_sliders.clear();
            self.inputs.clear();
            self.maintenance = None;
            self.maintenance_busy = false;
            self.maintenance_error.clear();
            self.inspector_transition = None;
            self.inspector_waveform = None;
            self.reset_marker_editor();
            self.marker_clipboard = None;
            self.library_rename = None;
            self.library_menu = None;
            self.graphics_library_selection = Default::default();
            self.audio_library_selection = Default::default();
            self.audio_item_selection = Default::default();
            self.rename = None;
            self.preview_position = 0.;
            self.preview_trim_drag = None;
            self.effect_preview_key = Value::Null;
            self.rendered_media_preview = None;
            self.pending_thumbnail = None;
            self.queued_thumbnail = None;
            self.maintenance_request += 1;
            self.effect_menu = None;
            self.effect_menu_delay = None;
            self.effect_preset_rename = None;
            self.effect_preset_dialog = None;
            self.close_motion_editor(cx);
            self.motion_draft = None;
            self.motion_menu_anchor = None;
            self.transport_rate_slider = None;
            for (_, details) in self.details.drain() {
                if let Some(image) = details.image {
                    cx.drop_image(image, None);
                }
            }
            self.preparation.hovered.clear();
            self.workspace = path;
            self.soundboard_view = None;
            self.soundboard_scroll = gpui::ScrollHandle::new();
            self.loop_dialog = None;
            self.delete_dialog = None;
            self.pending_trash = None;
            self.library.clear();
            self.audio_library.clear();
            self.selected.clear();
            self.graphics_selected.clear();
            self.graphics_anchor = None;
            self.playlist = model::Playlist::default();
            self.audition(false, cx);
        }
        if self.source.revision() == source.revision() {
            return;
        }
        let lists = |workspace: &crate::state::workspace::Workspace| {
            (
                workspace.version("media"),
                workspace.version("mediaLibraries"),
            )
        };
        let lists_changed = lists(&self.source) != lists(&source);
        self.source = source;
        let (Some(media), Some(libraries)) = (
            self.source["media"].as_array(),
            self.source["mediaLibraries"].as_array(),
        ) else {
            if !self.workspace.is_empty() {
                self.runtime.status.update(cx, |status, cx| {
                    status.message = cx.global::<Translator>().t("media.invalidWorkspace");
                    cx.notify();
                });
            }
            self.media.clear();
            self.libraries.clear();
            self.rows.clear();
            self.visible.clear();
            self.audio_rows.clear();
            self.audio_visible.clear();
            cx.notify();
            return;
        };
        if switched_workspace || lists_changed {
            self.media = media.clone();
            self.libraries = libraries.clone();
            self.file_unassigned(cx);
            self.rebuild();
        }
        if self.library_rename.as_ref().is_some_and(|rename| {
            !self
                .libraries
                .iter()
                .any(|library| library["id"] == rename.id)
        }) {
            self.library_rename = None;
        }
        cx.notify();
    }
    pub(crate) fn open_inspector(&mut self, id: &str, cx: &mut Context<Self>) {
        self.clear_macro_inspector();
        self.stop_video_inspection(cx);
        self.select_asset(id, cx);
        // Text that could not be saved does not return with the inspector.
        self.inputs.clear();
        self.transport_rate_slider = None;
        self.menu_position = None;
        self.inspector_tab = 0;
        self.show_inspector(cx);
    }

    pub(crate) fn open_marker_inspector(&mut self, id: &str, cx: &mut Context<Self>) {
        self.open_inspector(id, cx);
        self.inspector_tab = 3;
        cx.notify();
    }

    pub(crate) fn hide_video_inputs(&mut self, cx: &mut Context<Self>) {
        self.stop_video_inspection(cx);
        self.video_inputs.update(cx, |panel, cx| panel.hide(cx));
    }

    fn select_asset(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.selected == id {
            return;
        }
        self.rename = None;
        self.routing_open = false;
        self.routing_sliders.clear();
        self.preview_trim_drag = None;
        self.crop_drag = None;
        self.inspector_picker = None;
        self.audition(false, cx);
        self.preview_position = 0.;
        self.effect_preview_key = Value::Null;
        self.inputs.clear();
        self.transport_rate_slider = None;
        self.reset_marker_editor();
        self.effect_menu = None;
        self.effect_menu_delay = None;
        self.effect_preset_rename = None;
        self.effect_preset_dialog = None;
        self.thumbnail_status.clear();
        self.selected = id.to_string();
        self.preparation.hovered = id.to_string();
        cx.notify();
    }
    fn rebuild(&mut self) {
        self.preparation.revision += 1;
        self.marquee = None;
        self.graphics_drop = None;
        self.card_bounds.borrow_mut().clear();
        self.audio_card_bounds.borrow_mut().clear();
        self.library = model::resolve_graphics_library(&self.libraries, &self.library);
        if self.graphics_selection_library != self.library {
            self.motion_menu_anchor = None;
            self.graphics_selected.clear();
            self.graphics_anchor = None;
            self.graphics_selection_library.clone_from(&self.library);
        }
        self.rows = model::selection(&self.media, &self.libraries, false, &self.library)
            .into_iter()
            .cloned()
            .collect();
        self.audio_library = model::resolve_audio_library(&self.libraries, &self.audio_library);
        self.audio_rows = model::selection(&self.media, &self.libraries, true, &self.audio_library)
            .into_iter()
            .cloned()
            .collect();
        if !self.library.is_empty() {
            self.rows.extend(
                self.backgrounds
                    .iter()
                    .filter(|background| background["libraryId"] == self.library)
                    .cloned()
                    .map(|mut item| {
                        item["type"] = json!("background");
                        item["title"] = item["name"].clone();
                        item
                    }),
            );
        }
        if self.rows.iter().any(|item| item["type"] == "background") {
            if let Some(order) = self
                .libraries
                .iter()
                .find(|item| item["id"] == self.library)
                .and_then(|item| item["graphicsOrder"].as_array())
            {
                model::sort_by_order(&mut self.rows, order, |item| text(item, "id"));
            }
        }
        self.filter_audio_rows();
        self.filter_rows();
    }

    pub(crate) fn select_all(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.graphics_items_focus.contains_focused(window, cx) {
            self.graphics_selected = self
                .visible
                .iter()
                .filter_map(|&index| self.rows[index]["id"].as_str().map(str::to_owned))
                .collect();
            if self
                .graphics_anchor
                .as_ref()
                .is_none_or(|id| !self.graphics_selected.contains(id))
            {
                self.graphics_anchor = self
                    .visible
                    .first()
                    .and_then(|&index| self.rows[index]["id"].as_str())
                    .map(str::to_owned);
            }
        } else if self.audio_items_focus.contains_focused(window, cx) {
            self.audio_item_selection
                .select_all(self.audio_item_order());
        } else if !self.select_all_libraries(window, cx) {
            return false;
        }
        cx.notify();
        true
    }

    fn select_graphics(&mut self, id: &str, modifiers: gpui::Modifiers) {
        let toggle = modifiers.control || modifiers.platform;
        if modifiers.shift {
            let start = self.graphics_anchor.as_ref().and_then(|anchor| {
                self.visible
                    .iter()
                    .position(|&index| self.rows[index]["id"] == *anchor)
            });
            let end = self
                .visible
                .iter()
                .position(|&index| self.rows[index]["id"] == id);
            if let Some((start, end)) = start.zip(end) {
                if !toggle {
                    self.graphics_selected.clear();
                }
                self.graphics_selected.extend(
                    self.visible[start.min(end)..=start.max(end)]
                        .iter()
                        .filter_map(|&index| self.rows[index]["id"].as_str().map(str::to_string)),
                );
                return;
            }
        }
        if toggle {
            if !self.graphics_selected.remove(id) {
                self.graphics_selected.insert(id.to_string());
            }
        } else {
            self.graphics_selected.clear();
            self.graphics_selected.insert(id.to_string());
        }
        self.graphics_anchor = Some(id.to_string());
    }

    fn select_area(&mut self, area: gpui::Bounds<gpui::Pixels>) {
        let cards = self.card_bounds.borrow();
        self.graphics_selected = cards
            .iter()
            .filter(|(_, bounds)| bounds.intersects(&area))
            .map(|(id, _)| id.clone())
            .collect();
        self.graphics_anchor = self
            .visible
            .iter()
            .filter_map(|&index| self.rows[index]["id"].as_str())
            .find(|id| self.graphics_selected.contains(*id))
            .map(str::to_owned);
    }

    fn clear_graphics_selection(&mut self, cx: &mut Context<Self>) {
        // The anchor stays: a click on the import button also clears, and the import goes below the anchor.
        if !self.graphics_selected.is_empty() {
            self.graphics_selected.clear();
            cx.notify();
        }
    }
    /// `attachMissingMediaAutoRelink`: with relinking on, missing media are searched for in the search paths
    /// whenever a workspace opens or the relink settings change.
    pub fn auto_relink(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        let general = self.runtime.output.read(cx).settings["generalSettings"].clone();
        let paths = general["mediaSearchPaths"].clone();
        let key = (general["relinkMissingMedia"] == json!(true)
            && !self.workspace.is_empty()
            && paths.as_array().is_some_and(|paths| !paths.is_empty()))
        .then(|| json!([self.workspace, paths]).to_string());
        if key == self.relink_key {
            return;
        }
        if key.is_some() && self.busy {
            return;
        }
        self.relink_key = key.clone();
        if key.is_some() {
            let media = json!(self.media);
            self.mutate("relinkMissingMediaFromSearchPaths", vec![media], cx);
        }
    }
    fn mutate(&mut self, method: &'static str, args: Vec<Value>, cx: &mut Context<Self>) {
        if matches!(method, "saveMediaSettings" | "saveMediaLibraries") {
            if self.edits_blocked() || self.workspace.is_empty() {
                return;
            }
            if let Some(values) = args.first().and_then(Value::as_array) {
                if method == "saveMediaSettings" {
                    self.stage_media_edit(Some(values.clone()), None, cx);
                } else {
                    self.stage_media_edit(None, Some(values.clone()), cx);
                }
                return;
            }
        }
        self.mutate_saved(method, args, cx);
    }

    pub(super) fn edits_blocked(&self) -> bool {
        !self.audio && self.busy && self.pending_thumbnail.is_none()
    }

    // The workspace lane owns revisions. Parse and merge the partial media response off the UI thread.
    pub(super) fn mutate_saved(
        &mut self,
        method: &'static str,
        args: Vec<Value>,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.workspace.is_empty() {
            return;
        }
        let copied_backgrounds = args
            .first()
            .filter(|mutation| method == "mutateMediaLibrary" && mutation["type"] == "duplicate")
            .map(|mutation| {
                self.backgrounds
                    .iter()
                    .filter(|background| background["libraryId"] == mutation["libraryId"])
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let previous_libraries = self.libraries.clone();
        self.busy = true;
        let thumbnail = matches!(method, "setVideoThumbnail" | "resetVideoThumbnail");
        let captured = if method == "setVideoThumbnail" {
            self.queued_thumbnail
                .take()
                .and_then(|capture| capture.frame)
        } else {
            None
        };
        if thumbnail {
            self.pending_thumbnail = Some((
                args.first()
                    .and_then(Value::as_str)
                    .unwrap_or(&self.selected)
                    .to_owned(),
                captured.as_ref().map(|frame| frame.image.clone()),
            ));
            if captured.is_some() {
                self.thumbnail_status.clear();
            } else {
                self.thumbnail_status = cx.global::<Translator>().t("media.thumbnail.extracting");
            }
        }
        self.mutation_request += 1;
        let request = self.mutation_request;
        let owner = self.selected.clone();
        let request_audio = self.audio;
        let request_library = self.context_library().clone();
        let markers_save = self.marker_draft.as_ref().is_some_and(|draft| {
            args.first()
                .and_then(|value| value.as_array().or_else(|| value["media"].as_array()))
                .is_some_and(|media| {
                    media
                        .iter()
                        .any(|item| item["id"] == owner && &item["markers"] == draft)
                })
        });
        let (runtime, path) = (self.runtime.clone(), self.workspace.clone());
        let (host, expected) = (runtime.host.clone(), path.clone());
        let original_media = (method == "saveWorkspaceContent").then(|| self.media.clone());
        let original_libraries = Some(self.libraries.clone());
        let original_presets = self.source["mediaEffectPresets"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let original_video_inputs = (method == "saveWorkspaceContent"
            && args[0].get("videoInputs").is_some())
        .then(|| self.video_inputs.read(cx).inputs(cx));
        let original_audio_inputs =
            (method == "saveWorkspaceContent" && args[0].get("audioInputs").is_some()).then(|| {
                self.source["audioInputs"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            });
        let motion_progress = self
            .motion_editor
            .as_ref()
            .filter(|_| method == motion_background::SAVE)
            .map(|editor| editor.save_progress.clone());
        let answer = runtime.lanes.workspace(&path, move |_revision| {
            let mut args = args;
            let mut keys = vec![
                "media",
                "mediaLibraries",
                "mediaEffectPresets",
                "videoInputs",
            ];
            keys.extend(original_audio_inputs.is_some().then_some("audioInputs"));
            let snapshot = host.invoke(
                "readWorkspaceKeys",
                vec![json!(expected), json!(keys), Value::Null],
            )?;
            let revision = snapshot["revision"]
                .as_u64()
                .ok_or("Workspace revision is required.")?;
            if let Some(mut patch) = (method == "saveWorkspaceContent").then(|| args[0].clone()) {
                for (field, original) in [
                    ("media", original_media.as_ref()),
                    ("mediaLibraries", original_libraries.as_ref()),
                    ("mediaEffectPresets", Some(&original_presets)),
                    ("videoInputs", original_video_inputs.as_ref()),
                    ("audioInputs", original_audio_inputs.as_ref()),
                ] {
                    if let Some(requested) = patch.get(field) {
                        patch[field] = json!(model::merge_media(
                            original.ok_or("Media edit has no baseline.")?,
                            requested
                                .as_array()
                                .ok_or("Media settings must be an array.")?,
                            snapshot["workspace"][field]
                                .as_array()
                                .ok_or("Workspace media must be an array.")?,
                        )?);
                    }
                }
                args[0] = patch;
            }
            args.insert(0, json!(expected));
            args.push(json!(revision));
            let mut response = if let Some(frame) = captured {
                let pixels = frame
                    .image
                    .as_bytes(0)
                    .ok_or("Inspector preview has no pixels.")?
                    .to_vec();
                host.save_inspector_thumbnail(
                    &args,
                    &frame.key[1],
                    &orbit_host::native_compositor::NativeFrame {
                        width: frame.size.width as usize,
                        height: frame.size.height as usize,
                        pixels,
                        dynamic_media: false,
                    },
                )?
            } else if let Some(progress) = motion_progress {
                host.save_motion_background_with_progress(&args, |percent| {
                    progress.report(percent)
                })?
            } else {
                host.invoke(method, args)?
            };
            // Thumbnail writes already return the new media list.
            if thumbnail {
                response["workspace"] = json!({"media":response["workspace"]["media"].take()});
            }
            Ok(response)
        });
        cx.spawn(async move |this, cx| {
            let result = answer
                .await
                .map_err(|_| "The workspace queue stopped.".to_string())
                .and_then(|value| value);
            let parsed = cx.background_spawn(async move { result }).await;
            let _ = this.update(cx, |this, cx| {
                if request != this.mutation_request {
                    return;
                }
                this.busy = false;
                if this.workspace != path {
                    return;
                }
                let pending_thumbnail = thumbnail.then(|| this.pending_thumbnail.take()).flatten();
                let trash = this.pending_trash.take();
                match parsed {
                    Ok(response) => {
                        if let Some(targets) = trash {
                            this.remove_backgrounds(&targets.backgrounds, cx);
                        }
                        if let Some((id, Some(image))) = pending_thumbnail {
                            if let Some(details) = this.details.get_mut(&id) {
                                if let Some(asset) = response["workspace"]["media"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .find(|asset| asset["id"] == id)
                                {
                                    if !details.pending {
                                        details.key = assets::details_key(&this.workspace, asset);
                                    }
                                }
                                if let Some(previous) = details.image.replace(image.clone()) {
                                    if !Arc::ptr_eq(&previous, &image) {
                                        cx.drop_image(previous, None);
                                    }
                                }
                                let size = image.size(0);
                                details.transparent = !assets::fills_box(orbit_ui::FrameSize {
                                    width: size.width.0 as u32,
                                    height: size.height.0 as u32,
                                });
                                details.see_through = false;
                            }
                        }
                        if let Some(libraries) = response["workspace"]["mediaLibraries"]
                            .as_array()
                            .filter(|_| method == "mutateMediaLibrary")
                        {
                            let removed: Vec<_> = previous_libraries
                                .iter()
                                .filter(|library| {
                                    !libraries
                                        .iter()
                                        .any(|current| current["id"] == library["id"])
                                })
                                .map(|library| library["id"].clone())
                                .collect();
                            if !removed.is_empty() {
                                let family = removed
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .flat_map(|id| model::library_family(&previous_libraries, id))
                                    .collect();
                                let mut media = this.media.clone();
                                media.extend(this.backgrounds.clone());
                                runtime.output.update(cx, |output, cx| {
                                    output.edit_live(|live| {
                                        for (layer, key) in
                                            [("media", "backgroundId"), ("music", "audioId")]
                                        {
                                            if model::in_family(&media, &family, &live[key]) {
                                                crate::cues::actions::clear_patch(live, layer);
                                            }
                                        }
                                    });
                                    cx.notify();
                                });
                                if model::in_family(&this.media, &family, &json!(this.selected)) {
                                    this.playlist.stop();
                                    this.audition(false, cx);
                                }
                            }
                            let mut backgrounds = this.backgrounds.clone();
                            backgrounds
                                .retain(|background| !removed.contains(&background["libraryId"]));
                            if let Some(id) = response["selectedMediaLibraryId"].as_str() {
                                for mut background in copied_backgrounds {
                                    background["id"] =
                                        json!(format!("background-{}", uuid::Uuid::new_v4()));
                                    background["libraryId"] = json!(id);
                                    backgrounds.push(background);
                                }
                            }
                            if backgrounds != this.backgrounds {
                                this.backgrounds = backgrounds.clone();
                                runtime.output.update(cx, |output, cx| {
                                    output
                                        .edit_live(|live| live["backgrounds"] = json!(backgrounds));
                                    cx.notify();
                                });
                            }
                        }
                        if owner == this.selected
                            && matches!(method, "setVideoThumbnail" | "resetVideoThumbnail")
                        {
                            this.thumbnail_status.clear();
                        }

                        if let Some(draft) = this.marker_draft.as_ref() {
                            if response["workspace"]["media"]
                                .as_array()
                                .is_some_and(|media| {
                                    media.iter().any(|item| {
                                        item["id"] == this.selected && &item["markers"] == draft
                                    })
                                })
                            {
                                this.marker_baseline = Some(draft.clone());
                            }
                        }
                        if let Some(id) = response["selectedMediaLibraryId"]
                            .as_str()
                            .filter(|_| this.library_for(request_audio) == &request_library)
                        {
                            *this.library_for_mut(request_audio) = id.to_string();
                        }
                        // Forces the refresh below to re-read the lists.
                        this.source = Default::default();
                        // Every media write answers with the keys it saved.
                        runtime.set_workspace_keys(
                            response["workspace"]
                                .as_object()
                                .into_iter()
                                .flatten()
                                .filter(|(key, _)| *key != "workspacePath")
                                .map(|(key, value)| (key.clone(), value.clone()))
                                .collect(),
                            cx,
                        );
                        this.refresh(cx);
                        this.finish_sound_device(cx);
                        if method == motion_background::SAVE {
                            this.finish_motion_save(&response, cx);
                        }
                        if method == "relinkMissingMediaFromSearchPaths" {
                            let count = response["relinked"].as_u64().unwrap_or(0);
                            if count > 0 {
                                let t = *cx.global::<Translator>();
                                runtime.status.update(cx, |status, cx| {
                                    status.message = t.format(
                                        "status.media.searchPathsRelinked",
                                        &[("count", &count.to_string())],
                                    );
                                    cx.notify();
                                });
                            }
                        }
                        if let Some(error) = response["trashError"].as_str() {
                            let message = cx
                                .global::<Translator>()
                                .format("media.delete.trashFailed", &[("error", error)]);
                            runtime.status.update(cx, |status, cx| {
                                status.message = message;
                                cx.notify();
                            });
                        }
                        if method == "cleanUnusedMedia" {
                            this.maintenance = Some((true, response.clone()));
                        } else if method == "relinkMissingMedia" || method == "forgetMissingMedia" {
                            this.scan_maintenance(false, cx);
                        }
                    }
                    Err(error) => {
                        if trash.is_some() {
                            this.rebuild();
                        }
                        if method == motion_background::SAVE {
                            if let Some(editor) = this.motion_editor.as_mut() {
                                if error != orbit_host::motion_background::SAVE_CANCELLED {
                                    editor.error.clone_from(&error);
                                }
                            }
                        }
                        if owner == this.selected {
                            if markers_save {
                                this.marker_baseline = this
                                    .media
                                    .iter()
                                    .find(|item| item["id"] == owner)
                                    .map(|item| {
                                        item.get("markers").cloned().unwrap_or_else(|| json!([]))
                                    });
                            }
                            if matches!(method, "setVideoThumbnail" | "resetVideoThumbnail") {
                                this.thumbnail_status = format!(
                                    "{} {}",
                                    cx.global::<Translator>().t("media.thumbnail.failed"),
                                    error
                                );
                            }
                        }
                        if method == "relinkMissingMedia" || method == "forgetMissingMedia" {
                            this.maintenance_error = error.clone();
                        }
                        let message = if method == motion_background::SAVE
                            && error == orbit_host::motion_background::SAVE_CANCELLED
                        {
                            cx.global::<Translator>().t("media.orbitContent.cancelled")
                        } else if method == "relinkMissingMediaFromSearchPaths" {
                            cx.global::<Translator>()
                                .format("status.media.searchPathsFailed", &[("error", &error)])
                        } else {
                            error
                        };
                        runtime.status.update(cx, |status, cx| {
                            status.message = message;
                            cx.notify();
                        });
                    }
                }
                this.flush_thumbnail(cx);
                cx.notify();
            });
        })
        .detach();
    }
    pub fn ended(&mut self, event: Value, cx: &mut Context<Self>) {
        self.runtime.output.update(cx, |output, cx| {
            output.edit_live(|live| {
                self.playlist
                    .ended(&self.workspace, event, &self.media, &self.libraries, live)
            });
            cx.notify();
        });
        self.share_playlist(cx);
    }
    pub(super) fn share_playlist(&mut self, cx: &mut Context<Self>) {
        if let Some((id, library)) = self.playlist.advanced() {
            self.share_media(&id, &library, "trigger", cx);
        }
    }
    fn share_media(&self, id: &str, library: &str, value: &str, cx: &mut Context<Self>) {
        crate::cues::actions::share_action(
            &self.runtime,
            json!({"type":"media","targetId":id,"libraryId":library,"value":value}),
            cx,
        );
    }
    fn audition(&mut self, play: bool, cx: &mut Context<Self>) {
        if !play {
            self.preview_playing = false;
        }
        let seconds = self.preview_position;
        let end = play
            .then(|| self.preview_range().map(|range| range.end))
            .flatten();
        let source = self
            .media
            .iter()
            .find(|item| item["id"] == self.selected)
            .cloned();
        let preview = self.preview.clone();
        let stream = self.preview_stream.clone();
        let audio = crate::settings::audio_logic::get_audio_settings(
            &self.runtime.output.read(cx).settings,
        );
        let settings = model::inspector_audio_settings(&audio);
        let silent_video = source
            .as_ref()
            .is_some_and(|source| source["type"] == "video")
            && self
                .inspector_details()
                .is_some_and(|details| details.metadata["hasAudio"] == false);
        let guard = self.preview_generation.clone();
        let generation = guard.fetch_add(1, Ordering::AcqRel) + 1;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if !play && guard.load(Ordering::Acquire) == generation {
                        if let Ok(mut stream) = stream.lock() {
                            if guard.load(Ordering::Acquire) == generation {
                                *stream = None;
                            }
                        }
                    }
                    let mut preview = preview
                        .lock()
                        .map_err(|_| "Preview audio is unavailable.".to_string())?;
                    if guard.load(Ordering::Acquire) != generation {
                        return Ok(());
                    }
                    preview.stop();
                    if !play || silent_video {
                        return Ok(());
                    }
                    let source = source.ok_or("Select media to preview.")?;
                    let path = source["sourcePath"]
                        .as_str()
                        .ok_or("Preview media has no source path.")?;
                    preview.play(
                        std::path::Path::new(path),
                        &settings,
                        source.get("audioRouting"),
                        seconds,
                        end,
                        source["type"] == "video",
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.preview_generation.load(Ordering::Acquire) {
                    return;
                }
                match result {
                    Ok(()) => {}
                    Err(error) => this.runtime.status.update(cx, |status, cx| {
                        status.message = error;
                        cx.notify();
                    }),
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// `audio` is the library tree that dropped folders are placed in.
    fn drop_files(&mut self, paths: &ExternalPaths, audio: bool, cx: &mut Context<Self>) {
        let place = self.library_drop.take();
        if self.edits_blocked() || self.workspace.is_empty() {
            return;
        }
        let mut media = vec![];
        let mut folders = vec![];
        for path in &paths.0 {
            let Some(kind) = media_kind(path) else {
                folders.push(path.clone());
                continue;
            };
            let Some(title) = path.file_stem().and_then(|name| name.to_str()) else {
                continue;
            };
            let mut item = json!({"id":uuid::Uuid::new_v4().to_string(),"title":title,"type":kind,"sourcePath":path});
            if let Some(fields) = item.as_object_mut() {
                orbit_host::apply_media_import_defaults(fields);
            }
            // Media only land in the selected playlist: with none (or a folder or the root selected) the file is ignored.
            let target = if kind == "audio" {
                &self.audio_library
            } else {
                &self.library
            };
            if !self
                .libraries
                .iter()
                .any(|library| library["id"] == *target && library["type"] == "playlist")
            {
                continue;
            }
            item["libraryId"] = json!(target);
            media.push(item);
        }
        self.add_media(media, cx);
        if !folders.is_empty() {
            self.import_folders(folders, place, audio, cx);
        }
    }
    /// Adds new items below the active item of their playlist.
    pub(super) fn add_media(&mut self, items: Vec<Value>, cx: &mut Context<Self>) {
        let (sounds, graphics): (Vec<_>, Vec<_>) =
            items.into_iter().partition(|item| item["type"] == "audio");
        for (audio, items) in [(false, graphics), (true, sounds)] {
            let active = self.active_item(audio);
            self.import_media(audio, items, active, cx);
        }
    }
    /// Saves new items a few at a time, so each shows as soon as its file is copied. An error stops the rest.
    pub(super) fn import_media(
        &mut self,
        audio: bool,
        items: Vec<Value>,
        mut active: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        let workspace = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let batches = cx
                .background_spawn(async move { model::import_batches(items) })
                .await;
            let mut added: Vec<String> = vec![];
            for batch in batches {
                // Dropped without an answer when the batch is not saved.
                let (saved, wait) = futures::channel::oneshot::channel();
                let ids: Vec<_> = batch
                    .iter()
                    .map(|item| text(item, "id").to_owned())
                    .collect();
                let below = active.take();
                active = ids.last().cloned();
                let earlier = added.clone();
                added.extend(ids.iter().cloned());
                let started = this.update(cx, |this, cx| {
                    let removed = |item: &Value| {
                        !text(item, "libraryId").is_empty()
                            && !this
                                .libraries
                                .iter()
                                .any(|library| library["id"] == item["libraryId"])
                    };
                    if this.workspace != workspace || batch.iter().any(removed) {
                        return;
                    }
                    let media = [this.media.as_slice(), &batch].concat();
                    this.save_media_edit(Some(media), None, cx, move |this, cx| {
                        this.refresh(cx);
                        this.place_new_items(audio, &ids, below, &earlier, cx);
                        let _ = saved.send(());
                    });
                });
                if started.is_err() || wait.await.is_err() {
                    return;
                }
            }
        })
        .detach();
    }
    /// The last selected item of the open playlist, else the one clicked last.
    pub(super) fn active_item(&self, audio: bool) -> Option<String> {
        let (rows, visible, clicked) = if audio {
            let clicked = self.audio_item_selection.anchor().unwrap_or(&self.selected);
            (&self.audio_rows, &self.audio_visible, Some(clicked))
        } else {
            (&self.rows, &self.visible, self.graphics_anchor.as_deref())
        };
        let shown = || visible.iter().map(|&index| text(&rows[index], "id"));
        shown()
            .rfind(|id| {
                if audio {
                    self.audio_item_selection.contains(id)
                } else {
                    self.graphics_selected.contains(*id)
                }
            })
            .or_else(|| shown().find(|id| clicked == Some(*id)))
            .map(str::to_owned)
    }
    /// Moves items that were just saved below `active` and selects them, so the next addition goes below them.
    /// `earlier` items of the same import stay selected; when the user selected something else, that stays.
    pub(super) fn place_new_items(
        &mut self,
        audio: bool,
        ids: &[String],
        active: Option<String>,
        earlier: &[String],
        cx: &mut Context<Self>,
    ) {
        let rows = if audio { &self.audio_rows } else { &self.rows };
        let library = self.library_for(audio);
        let playlist = self
            .libraries
            .iter()
            .any(|item| item["id"] == *library && item["type"] == "playlist");
        let shown = |id: &String| rows.iter().any(|item| item["id"] == *id);
        if ids.is_empty() || !playlist || !ids.iter().all(shown) {
            return;
        }
        let moved = active.and_then(|active| {
            model::reorder_media(
                &self.media,
                &self.libraries,
                library,
                audio,
                rows,
                ids,
                (&active, true),
            )
        });
        let selected = |id: &String| {
            if audio {
                self.audio_item_selection.contains(id)
            } else {
                self.graphics_selected.contains(id)
            }
        };
        if earlier.iter().all(selected) {
            let selection = [earlier, ids].concat();
            if audio {
                self.audio_item_selection.select_all(selection);
            } else {
                self.graphics_selected = selection.into_iter().collect();
                self.graphics_anchor = ids.last().cloned();
            }
        }
        if let Some((media, libraries)) = moved {
            self.stage_media_edit(Some(media), Some(libraries), cx);
        }
        cx.notify();
    }
    fn can_add_media(&self) -> bool {
        !self.workspace.is_empty()
            && self
                .libraries
                .iter()
                .any(|library| library["id"] == self.library && library["type"] == "playlist")
    }
    fn choose_media(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.can_add_media() {
            return;
        }
        let host = self.runtime.host.clone();
        let workspace = self.workspace.clone();
        let library = self.library.clone();
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let paths = cx
                .background_spawn(async move { host.select_media_files() })
                .await;
            this.update(cx, |this, cx| {
                if this.workspace != workspace {
                    return;
                }
                this.busy = false;
                if this.library == library {
                    if let Some(paths) = paths {
                        this.drop_files(&ExternalPaths(paths.into()), false, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
    fn smart_library(&mut self, relink: Option<String>, cx: &mut Context<Self>) {
        let host = self.runtime.host.clone();
        let workspace = self.workspace.clone();
        let audio = self.audio;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { host.invoke("selectMediaSmartPlaylistFolder", vec![]) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.workspace != workspace {
                    return;
                }
                match result {
                    Ok(result) if result["canceled"] != true && result["library"].is_object() => {
                        if let Some(id) = &relink {
                            let Some(mut library) = this
                                .libraries
                                .iter()
                                .find(|row| row["id"] == *id && row["type"] == "smart")
                                .cloned()
                            else {
                                return;
                            };
                            library["sourcePath"] = result["library"]["sourcePath"].clone();
                            this.mutate("saveMediaLibrary", vec![library], cx);
                            return;
                        }
                        let mut library = result["library"].clone();
                        library["mediaType"] = json!(if audio { "audio" } else { "graphics" });
                        let id = text(&library, "id").to_owned();
                        let libraries = this.libraries_with(library, audio);
                        this.save_media_edit(None, Some(libraries), cx, move |this, cx| {
                            this.select_new_library(&id, audio, cx);
                        });
                    }
                    Err(error) => this.runtime.status.update(cx, |status, cx| {
                        status.message = error;
                        cx.notify();
                    }),
                    _ => {}
                }
            });
        })
        .detach();
    }
    pub fn step_program(&mut self, direction: i32, cx: &mut Context<Self>) {
        let id = self.runtime.output.read(cx).live["backgroundId"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let rows = self
            .rows
            .iter()
            .filter(|v| v["type"] != "audio")
            .collect::<Vec<_>>();
        let current = rows.iter().position(|v| v["id"] == id);
        let next = match current {
            Some(i) => i as i32 + direction,
            None => {
                if direction > 0 {
                    0
                } else {
                    rows.len() as i32 - 1
                }
            }
        };
        if let Some(id) = usize::try_from(next)
            .ok()
            .and_then(|i| rows.get(i))
            .and_then(|v| v["id"].as_str())
            .map(str::to_string)
        {
            self.take(&id, cx);
        }
    }
    fn take(&mut self, id: &str, cx: &mut Context<Self>) {
        self.take_with(id, false, cx);
    }
    /// `attachAltClickVideoSuppression`: an Alt-click takes a video paused on its first frame, when the setting is on.
    fn take_with(&mut self, id: &str, alt_click: bool, cx: &mut Context<Self>) {
        self.playlist.stop();
        let Some(item) = self
            .media
            .iter()
            .chain(self.rows.iter())
            .find(|item| item["id"] == id)
            .cloned()
        else {
            return;
        };
        crate::automation::timeline::record_operator(
            &self.runtime,
            &[
                json!({"id":uuid::Uuid::new_v4().to_string(),"type":"media","targetId":id,"title":item["title"],"details":{"mediaBehavior":if item["type"]=="audio"{"audio"}else{"foreground"}}}),
            ],
            cx,
        );
        let library = if item["type"] == "audio" {
            &self.audio_library
        } else {
            &self.library
        };
        self.share_media(id, library, "trigger", cx);
        let suppress = alt_click
            && self.runtime.output.read(cx).settings["generalSettings"]
                ["altClickSuppressesVideoAutoStart"]
                == json!(true);
        if suppress && item["type"] == "video" {
            self.share_media(id, library, "pause", cx);
        }
        self.runtime.output.update(cx, |output, cx| {
            let config = output
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot["screenConfig"].clone());
            output.edit_live(|live| {
                if live.get("screenConfig").is_none() {
                    if let Some(config) = config {
                        live["screenConfig"] = config;
                    }
                }
                if item["type"] == "audio" {
                    model::select_audio(live, id, &self.audio_library);
                    self.playlist
                        .take_by_hand(&self.workspace, &self.audio_library, id);
                } else {
                    let selection = live["backgroundSelectionId"].as_u64().unwrap_or(0) + 1;
                    live["backgroundId"] = json!(id);
                    live["backgroundSelectionId"] = json!(selection);
                    self.next_cue = Some(next_cue::Taken {
                        selection: json!(selection),
                        library: self.library.clone(),
                        ended: false,
                        next: None,
                        prepared: None,
                        at: std::time::Instant::now(),
                        timed: false,
                        picture: item["type"] == "image",
                    });
                    live["backgroundPlaybackState"] =
                        json!({"selectionId": selection, "status": "playing"});
                    crate::automation::runner::show_look_layer(live, "media");
                    live["transportPlaybackPaused"]["media"] = json!(false);
                    for (key, default) in [
                        ("backgroundBehavior", "foreground"),
                        ("backgroundScale", "fit"),
                        ("backgroundPlayback", "stop"),
                        ("backgroundTransition", "none"),
                        ("backgroundEndBehavior", "hold"),
                    ] {
                        live[key] = item.get(key).cloned().unwrap_or_else(|| json!(default));
                    }
                    if item["type"] == "image" {
                        live["backgroundTransportOverride"] = json!({
                            "selectionId": selection,
                            "imageAppearance": orbit_host::image_appearance(&item),
                        });
                    } else if item["type"] == "video" {
                        live["backgroundTransportOverride"] = json!({
                            "selectionId": selection,
                            "transport": item["mediaTransport"],
                            "playback": live["backgroundPlayback"],
                        });
                    }
                    if suppress && item["type"] == "video" {
                        model::pause_on_first_frame(live);
                    }
                }
            });
            cx.notify();
        });
        self.follow_airing(cx);
    }
    fn scrollbar_space(&self, cx: &Context<Self>) -> gpui::Pixels {
        let Some(bounds) = *self.grid_bounds.borrow() else {
            return gpui::px(0.);
        };
        let metrics = cx.theme().metrics;
        // Test the full width so narrowing the previews cannot toggle the gutter every frame.
        let height = if self.grid {
            let rows = self.visible.len().div_ceil(self.grid_columns);
            (self.preview_height_for_width(bounds.size.width, cx)
                + metrics.row_height
                + metrics.space_md)
                * rows as f32
        } else {
            (metrics.control_height + metrics.space_sm) * self.visible.len() as f32
        };
        if height > bounds.size.height {
            metrics.scrollbar_width()
        } else {
            gpui::px(0.)
        }
    }

    fn tile_preview_height(&self, cx: &Context<Self>) -> gpui::Pixels {
        let width = self
            .grid_bounds
            .borrow()
            .map_or(gpui::px(160.), |bounds| bounds.size.width);
        self.preview_height_for_width(width - self.scrollbar_space(cx), cx)
    }

    fn preview_height_for_width(&self, width: gpui::Pixels, cx: &Context<Self>) -> gpui::Pixels {
        let metrics = cx.theme().metrics;
        let columns = self.grid_columns as f32;
        let tile = (width - metrics.space_sm * 2. - metrics.space_md * (columns - 1.)) / columns;
        tile * (9. / 16.)
    }
    fn rows(
        &mut self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        self.card_bounds.borrow_mut().clear();
        let columns = if self.grid { self.grid_columns } else { 1 };
        let scrollbar = self.scrollbar_space(cx);
        let selection: Arc<[String]> = self
            .visible
            .iter()
            .map(|&index| &self.rows[index])
            .filter_map(|item| item["id"].as_str())
            .filter(|id| self.graphics_selected.contains(*id))
            .map(str::to_string)
            .collect();
        let files: Arc<[String]> = self
            .visible
            .iter()
            .map(|&index| &self.rows[index])
            .filter(|item| item["type"] != "background")
            .filter_map(|item| item["id"].as_str())
            .filter(|id| self.graphics_selected.contains(*id))
            .map(str::to_owned)
            .collect();
        range
            .map(|row| {
                let mut line = div().flex().w_full().gap(cx.theme().metrics.space_xs);
                if self.grid {
                    line = line
                        .h(self.tile_preview_height(cx)
                            + cx.theme().metrics.row_height
                            + cx.theme().metrics.space_md)
                        .gap(cx.theme().metrics.space_md)
                        .pl(cx.theme().metrics.space_sm)
                        .pr(cx.theme().metrics.space_sm + scrollbar)
                        .py(cx.theme().metrics.space_snug);
                } else {
                    line = line.pr(scrollbar);
                }
                for index in row * columns..((row + 1) * columns).min(self.visible.len()) {
                    let item = self.rows[self.visible[index]].clone();
                    line = line.child(self.cell(item, index + 1, &selection, Some(&files), cx));
                }
                if self.grid {
                    // Keep the last row's tiles at column width, as the CSS grid does.
                    for _ in self.visible.len().min((row + 1) * columns)..(row + 1) * columns {
                        line = line.child(div().flex_1().min_w_0());
                    }
                }
                line.into_any_element()
            })
            .collect()
    }
    fn audio_item_order(&self) -> Vec<String> {
        self.audio_visible
            .iter()
            .filter_map(|index| self.audio_rows[*index]["id"].as_str().map(str::to_owned))
            .collect()
    }

    fn audio_item_rows(
        &mut self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        self.audio_card_bounds.borrow_mut().clear();
        let selection: Arc<[String]> = self
            .audio_item_order()
            .into_iter()
            .filter(|id| self.audio_item_selection.contains(id))
            .collect();
        let items: Vec<(usize, Value)> = range
            .filter_map(|index| {
                self.audio_visible
                    .get(index)
                    .and_then(|row| self.audio_rows.get(*row))
                    .map(|item| (index + 1, item.clone()))
            })
            .collect();
        items
            .into_iter()
            .map(|(number, item)| {
                div()
                    .flex()
                    .w_full()
                    .child(self.cell(item, number, &selection, None, cx))
                    .into_any_element()
            })
            .collect()
    }
    /// `index` is the number shown on the tile, counted from 1.
    fn cell(
        &mut self,
        item: Value,
        index: usize,
        selection: &Arc<[String]>,
        files: Option<&Arc<[String]>>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = *cx.theme();
        self.request_details(&item, cx);
        let audio = files.is_none();
        let grid = self.grid && !audio;
        let id = text(&item, "id").to_string();
        let selected = if audio {
            self.audio_item_selection.contains(&id)
                || self.audio_item_selection.is_empty() && self.selected == id
        } else {
            self.graphics_selected.contains(&id)
        };
        let live = self.runtime.output.read(cx).live.clone();
        let on_air = live["audioId"] == id || live["backgroundId"] == id;
        let tally = if on_air {
            Some(theme.colors.live)
        } else {
            (self.outgoing_media(&live) == Some(id.as_str())).then_some(theme.colors.live_outgoing)
        };
        let title = text(&item, "title").to_string();
        let image = audio
            .then(|| item["thumbnailFile"].as_str())
            .flatten()
            .and_then(|file| {
                std::path::Path::new(&self.workspace)
                    .parent()
                    .map(|folder| folder.join("Media").join(file))
            });
        let has_picture = image.is_some()
            || self
                .details
                .get(&id)
                .is_some_and(|details| details.image.is_some());
        let dragging = self
            .graphics_press
            .as_ref()
            .is_some_and(|press| press.active && press.audio == audio && press.ids.contains(&id));
        let ids = if selected && !selection.is_empty() {
            selection.clone()
        } else {
            Arc::from([id.clone()])
        };
        let marker = self
            .graphics_drop
            .as_ref()
            .filter(|(target, _, _)| target == &id)
            .map(|(_, after, _)| *after);
        let drag = tree::AssetDrag {
            ids: ids.clone(),
            audio,
            id: id.clone(),
            title: title.clone(),
            workspace: self.workspace.clone(),
            library: self.library_for(audio).clone(),
            video_settings: (item["type"] == "video").then(|| {
                let mut settings = json!({});
                for key in [
                    "backgroundPlayback",
                    "backgroundEndBehavior",
                    "mediaTransport",
                ] {
                    if let Some(value) = item.get(key) {
                        settings[key] = value.clone();
                    }
                }
                settings
            }),
            slide_media: if let Some(selection) =
                files.filter(|_| matches!(item["type"].as_str(), Some("image" | "video")))
            {
                if selected {
                    selection.clone()
                } else {
                    Arc::from([id.clone()])
                }
            } else {
                Arc::from([])
            },
        };
        let press_id = id.clone();
        let painted_id = id.clone();
        let startup_asset = crate::startup::first_page::Asset::Media(cx.entity_id(), id.clone());
        let startup_ready = !self.details.get(&id).is_some_and(|details| details.pending);
        let painted = if audio {
            self.audio_card_bounds.clone()
        } else {
            self.card_bounds.clone()
        };
        let drag_owner = cx.weak_entity();
        let hover_id = id.clone();
        let key_id = id.clone();
        let menu_id = id.clone();
        let selector = format!("media-item-{id}");
        let duration = card_duration(
            &item,
            self.details
                .get(&id)
                .and_then(|details| details.metadata["durationSeconds"].as_f64()),
        );
        // `.thumb-preview` + `<footer>` of `MediaCard`: a 16:9 box with the picture, the clock chip, then the number and title.
        let table = (!grid && !audio).then(|| self.table_row(&item, index, cx));
        let visual_asset = matches!(item["type"].as_str(), Some("image" | "video"));
        let foreground = grid && visual_asset && item["backgroundBehavior"] != "background";
        let transition = grid
            && visual_asset
            && item["backgroundTransition"]
                .as_str()
                .is_some_and(|value| value != "none");
        let playback = if audio {
            model::audio_behavior(&item, &self.libraries, &self.audio_library)
        } else if grid && item["type"] == "video" {
            item["backgroundPlayback"].as_str().unwrap_or("stop")
        } else {
            "stop"
        };
        let playback_badge = match playback {
            "loop" => Some(("rotate-clockwise", "media.playback.loop")),
            "next" => Some(("arrow-right", "media.playback.next")),
            _ => None,
        };
        let next_cue = (grid && visual_asset)
            .then(|| next_cue::badge(&item, &self.media, *cx.global::<Translator>()))
            .flatten();
        let badge_color = if grid && selected {
            theme.colors.accent_text
        } else {
            theme.colors.text_muted
        };
        let preview = grid.then(|| {
            let label = if item["motionBackgroundLive"] == true {
                Some(
                    cx.global::<Translator>()
                        .t("media.orbitContent.liveBadge")
                        .to_string(),
                )
            } else {
                duration.clone()
            };
            div()
                .debug_selector({
                    let id = id.clone();
                    move || format!("media-thumbnail-viewport-{id}")
                })
                .relative()
                .w_full()
                .h(self.tile_preview_height(cx))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .border_1()
                .border_color(theme.colors.border)
                .bg(theme.colors.border_strong)
                .when(
                    self.details
                        .get(&id)
                        .is_some_and(|details| details.transparent),
                    |frame| frame.child(assets::transparency_background(&id, cx)),
                )
                .when_some(
                    self.details
                        .get(&id)
                        .and_then(|details| details.image.clone()),
                    |frame, image| {
                        frame.child(
                            gpui::img(image)
                                .debug_selector({
                                    let id = id.clone();
                                    move || format!("media-thumbnail-{id}")
                                })
                                .absolute()
                                .inset_0()
                                .size_full()
                                .aspect_ratio(16. / 9.)
                                .object_fit(gpui::ObjectFit::Contain),
                        )
                    },
                )
                .when(!has_picture, |frame| {
                    frame.child(
                        orbit_ui::icons::icon(if item["type"] == "video" {
                            "video"
                        } else {
                            "polaroid"
                        })
                        .text_color(theme.colors.text_subtle),
                    )
                })
                .when_some(label, |frame, label| {
                    frame.child(
                        div()
                            .absolute()
                            .left(theme.metrics.space_snug)
                            .bottom(theme.metrics.space_snug)
                            .px(theme.metrics.space_xs)
                            .text_size(theme.metrics.font_xs)
                            .text_color(theme.colors.text_strong)
                            .bg(theme.colors.preview_matte_bg.opacity(0.75))
                            .child(label),
                    )
                })
                .children(self.cloud_badge(&id, cx))
                .when_some(tally, |frame, color| {
                    frame.child(div().absolute().inset_0().border_2().border_color(color))
                })
        });
        div()
            .relative()
            .debug_selector(move || selector.clone())
            .id(SharedString::from(format!("media-item-{id}")))
            .flex()
            .flex_1()
            .min_w_0()
            .when(grid, |tile| tile.flex_col())
            .when(dragging, |el| el.opacity(0.72).cursor_grabbing())
            .when(!grid, |row| {
                row.items_center()
                    .h(if audio {
                        theme.metrics.row_height
                    } else {
                        theme.metrics.control_height + theme.metrics.space_sm
                    })
                    .px(theme.metrics.space_sm)
                    .bg(if selected && !(audio && on_air) {
                        theme.colors.selected
                    } else {
                        theme.colors.panel_bg
                    })
                    .when(!(audio && on_air), |row| {
                        row.hover(|row| row.bg(theme.colors.accent_soft))
                    })
                    .when_some(tally.filter(|_| !audio), |row, color| {
                        row.child(div().absolute().inset_0().border_l_2().border_color(color))
                    })
            })
            .when(audio, |row| {
                row.when_some(image, |row, path| {
                    row.child(
                        gpui::img(path)
                            .object_fit(gpui::ObjectFit::Contain)
                            .h(theme.metrics.row_height)
                            .max_w_full(),
                    )
                })
                .when_some(
                    self.details
                        .get(&id)
                        .and_then(|details| details.image.clone()),
                    |row, image| {
                        row.child(
                            gpui::img(image)
                                .object_fit(gpui::ObjectFit::Contain)
                                .h(theme.metrics.row_height)
                                .max_w_full(),
                        )
                    },
                )
                .when(!has_picture, |row| {
                    row.child(orbit_ui::icons::icon("music").text_color(theme.colors.text_muted))
                })
                .when_some(duration.clone().filter(|_| !audio), |row, duration| {
                    row.child(duration)
                })
            })
            .when(on_air && audio, |row| {
                row.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_2()
                        .border_color(theme.colors.live),
                )
            })
            .when(audio, |row| row.gap(theme.metrics.space_xs))
            .when(grid && selected, |tile| {
                tile.child(
                    orbit_ui::controls::thumbnail_selection(gpui::Pixels::ZERO, cx)
                        .bg(theme.colors.selected),
                )
            })
            .children(preview)
            .children(table)
            .when(grid || audio, |row| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme.metrics.space_xs)
                        .when(grid, |footer| {
                            footer.h(theme.metrics.row_height).flex_none().min_w_0()
                        })
                        .when(grid && selected, |footer| {
                            footer.text_color(theme.colors.accent_text)
                        })
                        .when(!grid, |footer| footer.flex_1().min_w_0())
                        .when(grid, |footer| {
                            footer.child(
                                div()
                                    .flex_none()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child(index.to_string()),
                            )
                        })
                        .child(div().min_w_0().flex_1().child(self.item_title(&item, cx)))
                        .when_some(duration.filter(|_| audio), |footer, duration| {
                            footer.child(
                                div()
                                    .flex_none()
                                    .text_color(theme.colors.text_muted)
                                    .child(duration),
                            )
                        })
                        .when(transition, |footer| {
                            let label = cx.global::<Translator>().t("media.transitions");
                            let selector = format!("media-transition-{id}");
                            footer.child(
                                div()
                                    .id(SharedString::from(selector.clone()))
                                    .debug_selector(move || selector.clone())
                                    .flex_none()
                                    .aria_label(label.clone())
                                    .tooltip(orbit_ui::controls::tooltip_text(label))
                                    .child(orbit_ui::icon("square-half").text_color(if selected {
                                        theme.colors.accent_text
                                    } else {
                                        theme.colors.accent
                                    })),
                            )
                        })
                        .when(foreground, |footer| {
                            let label = cx.global::<Translator>().t("media.behavior.foreground");
                            let selector = format!("media-layer-foreground-{id}");
                            footer.child(
                                div()
                                    .id(SharedString::from(selector.clone()))
                                    .debug_selector(move || selector.clone())
                                    .flex_none()
                                    .aria_label(label.clone())
                                    .tooltip(orbit_ui::controls::tooltip_text(label))
                                    .child(orbit_ui::icons::media_layer_icon(true, &theme)),
                            )
                        })
                        .when_some(playback_badge, |footer, (icon, label)| {
                            let label = cx.global::<Translator>().t(label);
                            let selector = format!("media-playback-{id}");
                            footer.child(
                                div()
                                    .id(SharedString::from(selector.clone()))
                                    .debug_selector(move || selector.clone())
                                    .flex_none()
                                    .aria_label(label.clone())
                                    .tooltip(orbit_ui::controls::tooltip_text(label))
                                    .child(orbit_ui::icon(icon).text_color(badge_color)),
                            )
                        })
                        .when_some(next_cue, |footer, (icon, label)| {
                            let selector = format!("media-next-cue-{id}");
                            footer.child(
                                div()
                                    .id(SharedString::from(selector.clone()))
                                    .debug_selector(move || selector.clone())
                                    .flex_none()
                                    .aria_label(label.clone())
                                    .tooltip(orbit_ui::controls::tooltip_text(label))
                                    .child(orbit_ui::icon(icon).text_color(badge_color)),
                            )
                        }),
                )
            })
            .role(gpui::Role::Button)
            .aria_label(title.clone())
            .aria_selected(selected)
            .when(!audio, |row| {
                row.tab_index(0).on_key_down(cx.listener(
                    move |this, event: &gpui::KeyDownEvent, _, cx| {
                        if this.rename.is_some()
                            || !matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            return;
                        }
                        this.audio = false;
                        this.select_graphics(&key_id, Default::default());
                        this.select_asset(&key_id, cx);
                        this.take(&key_id, cx);
                        cx.stop_propagation();
                        cx.notify();
                    },
                ))
            })
            .when_some(marker, |tile, after| {
                // Centred in the gap to the neighbour, like the slide drop marker.
                let thickness = gpui::px(2.);
                let columns = self.grid_columns.max(1);
                let space = if (index - 1).is_multiple_of(columns) && !after
                    || index.is_multiple_of(columns) && after
                {
                    theme.metrics.space_sm
                } else {
                    theme.metrics.space_md
                };
                tile.child(
                    div()
                        .absolute()
                        .debug_selector(|| "media-item-drop-line".to_string())
                        .bg(theme.colors.accent)
                        .when(grid, |bar| {
                            bar.top_0()
                                .bottom_0()
                                .w(thickness)
                                .when(!after, |bar| bar.left(-(space + thickness) / 2.))
                                .when(after, |bar| bar.right(-(space + thickness) / 2.))
                        })
                        .when(!grid, |bar| {
                            let space = theme.metrics.space_xs;
                            bar.left_0()
                                .right_0()
                                .h(thickness)
                                .when(!after, |bar| bar.top(-(space + thickness) / 2.))
                                .when(after, |bar| bar.bottom(-(space + thickness) / 2.))
                        }),
                )
            })
            .child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        if !bounds.intersect(&window.content_mask().bounds).is_empty() {
                            crate::startup::first_page::visible(
                                startup_asset.clone(),
                                startup_ready,
                                window,
                                cx,
                            );
                        }
                        painted.borrow_mut().insert(painted_id.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    window.focus(
                        if audio {
                            &this.audio_items_focus
                        } else {
                            &this.graphics_items_focus
                        },
                        cx,
                    );
                    this.graphics_begin(press_id.clone(), ids.clone(), event.position, audio, cx);
                }),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    window.focus(
                        if audio {
                            &this.audio_items_focus
                        } else {
                            &this.graphics_items_focus
                        },
                        cx,
                    );
                    this.audition(false, cx);
                    this.preview_position = 0.;
                    this.effect_preview_key = Value::Null;
                    this.audio = audio;
                    if audio {
                        this.audio_item_selection.context(&menu_id);
                    } else if !this.graphics_selected.contains(&menu_id) {
                        this.select_graphics(&menu_id, Default::default());
                    }
                    this.select_asset(&menu_id, cx);
                    this.inputs.clear();
                    this.transport_rate_slider = None;
                    this.thumbnail_status.clear();
                    this.reset_marker_editor();
                    this.menu_position = Some(event.position);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_drag(drag, move |drag, _, _, cx| {
                let _ = drag_owner.update(cx, |this, cx| this.activate_drag(&drag.id, cx));
                let label = if drag.ids.len() > 1 {
                    format!("{} ({})", drag.title, drag.ids.len())
                } else {
                    drag.title.clone()
                };
                cx.new(|_| tree::DragLabel(label))
            })
            .on_hover(cx.listener(move |this, hovered, _, cx| {
                if *hovered
                    && !audio
                    && (this.preparation.hovered != hover_id
                        || !this.runtime.ui.read(cx).hovered_cue_media.is_empty())
                {
                    this.preparation.hovered = hover_id.clone();
                    if !this.runtime.ui.read(cx).hovered_cue_media.is_empty() {
                        this.runtime.ui.update(cx, |ui, cx| {
                            ui.hovered_cue_media.clear();
                            cx.notify();
                        });
                    }
                    this.prepare_media(cx);
                }
            }))
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                if this.suppress_click {
                    this.suppress_click = false;
                    return;
                }
                let modifiers = event.modifiers();
                this.audio = audio;
                if modifiers.shift || modifiers.control || modifiers.platform {
                    if audio {
                        let order = this.audio_item_order();
                        this.audio_item_selection.select(&order, &id, modifiers);
                    } else {
                        this.select_graphics(&id, modifiers);
                    }
                    cx.notify();
                    return;
                }
                // A plain click takes the item live; selecting is for modifier clicks and the context menu.
                if audio {
                    this.audio_item_selection.clear();
                } else {
                    this.graphics_selected.clear();
                    this.graphics_anchor = Some(id.clone());
                }
                this.inputs.clear();
                this.transport_rate_slider = None;
                this.reset_marker_editor();
                this.audition(false, cx);
                this.preview_position = 0.;
                this.effect_preview_key = Value::Null;
                this.select_asset(&id, cx);
                this.take_with(&id, modifiers.alt, cx);
                cx.notify();
            }))
            .into_any_element()
    }
}

impl Render for MediaBin {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        if let Some(editor) = self.motion_page(cx) {
            return editor;
        }
        self.prepare_media(cx);
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();

        let painted_grid = self.grid_bounds.clone();
        let body = uniform_list(
            "media-items",
            self.visible
                .len()
                .div_ceil(if self.grid { self.grid_columns } else { 1 }),
            cx.processor(|this, range, _, cx| this.rows(range, cx)),
        )
        .track_scroll(&self.grid_scroll)
        .flex_1()
        .min_h_0();
        let body = div()
            .id("media-grid-gesture")
            .track_focus(&self.graphics_items_focus)
            .relative()
            .when(
                self.graphics_press
                    .as_ref()
                    .is_some_and(|press| press.active),
                |el| el.cursor_grabbing(),
            )
            .flex_1()
            .min_h_0()
            .flex()
            .capture_any_mouse_down(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                let on_tile = this
                    .card_bounds
                    .borrow()
                    .values()
                    .any(|bounds| bounds.contains(&event.position));
                if !on_tile {
                    this.clear_graphics_selection(cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.menu_position.is_none() && this.delete_dialog.is_none() {
                    this.clear_graphics_selection(cx);
                }
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    if !this
                        .card_bounds
                        .borrow()
                        .values()
                        .any(|b| b.contains(&event.position))
                    {
                        window.focus(&this.graphics_items_focus, cx);
                        this.marquee = Some(orbit_ui::controls::Marquee::new(event.position));
                        cx.notify();
                    }
                }),
            )
            .child(body)
            .children(self.empty_drop_frame(false, cx))
            .child(orbit_ui::controls::Marquee::overlay(
                self.marquee,
                cx,
                |view| &mut view.marquee,
                Self::select_area,
            ))
            .child(
                gpui::canvas(
                    move |bounds, _, _| {
                        *painted_grid.borrow_mut() = Some(bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(Scrollbar::vertical(
                "media-items-scrollbar",
                &self.grid_scroll,
            ))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                this.graphics_move(event.position, cx)
            }))
            .on_drag_move::<tree::AssetDrag>(cx.listener(
                |this, event: &gpui::DragMoveEvent<tree::AssetDrag>, _, cx| {
                    this.graphics_move(event.event.position, cx)
                },
            ))
            .on_drop::<tree::AssetDrag>(
                cx.listener(|this, drag: &tree::AssetDrag, _, cx| this.drop_assets(drag, cx)),
            )
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.graphics_finish(cx)),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this
                        .graphics_press
                        .as_ref()
                        .is_some_and(|press| !press.audio)
                    {
                        this.graphics_cancel(cx);
                    }
                }),
            )
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.rename = None;
                    if this.marquee.take().is_some() {
                        this.clear_graphics_selection(cx);
                    }
                    this.graphics_cancel(cx);
                    this.menu_position = None;
                    this.library_menu = None;
                    cx.stop_propagation();
                }
            }));
        let video_inputs = self.library == super::video_inputs::VIDEO_INPUT_LIBRARY;
        if !video_inputs {
            self.stop_video_inspection(cx);
        }
        let workspace_open = !self.runtime.content.read(cx).workspace_path.is_empty();
        let mut footer = div()
            .flex()
            .items_center()
            .flex_none()
            .h(theme.metrics.control_height)
            .gap(theme.metrics.space_sm)
            .px(theme.metrics.space_sm)
            .border_t_1()
            .border_color(theme.colors.border_soft)
            .bg(theme.colors.border_strong);
        let smart = self
            .libraries
            .iter()
            .find(|library| library["id"] == self.library && library["type"] == "smart");
        let smart_playlist = smart.is_some();
        let unlinked = smart.is_some_and(|library| library["sourcePath"].is_null());
        let orbit_content = self.library == orbit_host::motion_background::LIBRARY_ID;
        footer = footer
            .when(video_inputs, |footer| {
                footer.child(
                    IconButton::new("video-input-media-add", "plus", t.t("videoInputs.add"))
                        .disabled(!workspace_open)
                        .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                            this.video_inputs.update(cx, |panel, cx| {
                                panel.media_menu = Some(super::video_inputs::VideoMediaMenu::Add(
                                    event.position(),
                                ));
                                cx.notify();
                            });
                        })),
                )
            })
            .when(
                !video_inputs && !smart_playlist && !orbit_content,
                |footer| {
                    footer.child(
                        IconButton::new(
                            "media-add-files",
                            "plus",
                            t.t(if self.can_add_media() {
                                "media.action.addFiles"
                            } else {
                                "media.import.selectPlaylist"
                            }),
                        )
                        .disabled(self.busy || !self.can_add_media())
                        .on_click(cx.listener(|this, _, _, cx| this.choose_media(cx))),
                    )
                },
            )
            .when(orbit_content, |footer| {
                footer.child(self.motion_menu_button(cx))
            })
            .child(self.transitions.clone())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_center()
                    .child(self.filter_control(window, cx)),
            );
        footer = footer.child(self.view_control(cx));
        footer = footer.child(
            div()
                .debug_selector(|| "media-size-slider".to_string())
                .flex_none()
                .w(theme.metrics.space_lg * 8.)
                .child(
                    orbit_ui::controls::RangeInput::new(&self.grid_size)
                        .disabled(!self.grid)
                        .label(t.t("media.size")),
                ),
        );
        let maintenance = self.maintenance_dialog(cx);
        let menu = self.library_menu(cx).or_else(|| self.menu(cx));
        let sidebar = (!self.sidebar_collapsed).then(|| self.sidebar(cx));
        let crumb = if video_inputs {
            t.t("videoInputs.title")
        } else if self.library == orbit_host::motion_background::LIBRARY_ID && !self.can_add_media()
        {
            t.t("media.orbitContent.title")
        } else {
            self.libraries
                .iter()
                .find(|item| item["id"] == self.library)
                .map(|item| text(item, "title").to_string())
                .unwrap_or_else(|| t.t("media.graphicsFiles"))
        };
        self.video_inputs.update(cx, |panel, cx| {
            if video_inputs {
                panel.media_columns = self.grid.then_some(self.grid_columns);
                panel.media_filter = self.filter_query.trim().to_lowercase();
                panel.show(cx);
            } else {
                panel.hide(cx);
            }
        });
        let body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme.metrics.space_xs)
                    .h(theme.metrics.header_height)
                    .px(theme.metrics.space_sm)
                    .bg(theme.colors.border_strong)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(
                        IconButton::new(
                            "media-sidebar-toggle",
                            "columns-2",
                            t.t(if self.sidebar_collapsed {
                                "media.sidebar.show"
                            } else {
                                "media.sidebar.hide"
                            }),
                        )
                        .selected(!self.sidebar_collapsed)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sidebar_collapsed = !this.sidebar_collapsed;
                            cx.emit(SidebarChanged);
                            cx.notify();
                        })),
                    )
                    .child(orbit_ui::icon("polaroid").text_color(theme.colors.text_muted))
                    .child(t.t("media.graphics"))
                    .child("\u{203a}")
                    .child(div().truncate().child(crumb)),
            )
            .child(if video_inputs {
                self.video_inputs.clone().into_any_element()
            } else if unlinked {
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(theme.metrics.space_sm)
                    .child(
                        div()
                            .text_color(theme.colors.text_muted)
                            .child(t.t("media.smart.unlinked")),
                    )
                    .child(
                        ActionButton::new("smart-link-folder", t.t("media.smart.link"))
                            .icon("folder")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.smart_library(Some(this.library.clone()), cx)
                            })),
                    )
                    .into_any_element()
            } else if self.rows.is_empty()
                && self.library == orbit_host::motion_background::LIBRARY_ID
            {
                div()
                    .flex_1()
                    .child(orbit_ui::controls::EmptyState::new(
                        t.t("media.orbitContent.empty"),
                    ))
                    .into_any_element()
            } else if self.rows.is_empty()
                && !model::has_playlist(&self.libraries, false)
                && !self.can_add_media()
            {
                div()
                    .id("media-no-playlist")
                    .debug_selector(|| "media-no-playlist".to_string())
                    .flex_1()
                    .child(orbit_ui::controls::EmptyState::new(t.t("media.noPlaylist")))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .when(!self.grid, |el| el.child(self.table_header(cx)))
                    .when(
                        self.visible.is_empty() && !self.filter_query.trim().is_empty(),
                        |el| {
                            el.child(orbit_ui::controls::EmptyState::new(
                                t.t("media.filter.empty"),
                            ))
                        },
                    )
                    .child(body)
                    .into_any_element()
            })
            .child(footer);
        let content = div()
            .flex()
            .flex_1()
            .min_h_0()
            .children(sidebar)
            .child(body);
        div()
            .id("media-bin")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .text_color(theme.colors.text)
            .text_size(theme.metrics.font_sm)
            .when_some(maintenance, |element, dialog| element.child(dialog))
            .when_some(menu, |element, menu| element.child(menu))
            .when_some(self.motion_menu(cx), |element, menu| element.child(menu))
            .child(content)
            .children(self.render_video_loop_dialog(cx))
            .when(!self.audio, |bin| {
                bin.children(self.render_delete_dialog(cx))
            })
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.drop_files(paths, false, cx);
            }))
            .into_any_element()
    }
}

/// The media type of a dropped file. Other paths can be folders.
pub(super) fn media_kind(path: &std::path::Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "svg" => Some("image"),
        "mp4" | "mov" | "mkv" | "webm" | "avi" => Some("video"),
        "wav" | "mp3" | "flac" | "m4a" | "ogg" | "aac" => Some("audio"),
        _ => None,
    }
}

/// Clock text for a video or audio card: the probed duration, else the saved duration when it is clock-shaped.
pub(super) fn card_duration(item: &Value, probed: Option<f64>) -> Option<String> {
    if !matches!(item["type"].as_str(), Some("audio" | "video")) {
        return None;
    }
    if let Some(seconds) = probed.filter(|seconds| seconds.is_finite()) {
        let total = seconds.max(0.) as u64;
        let (hours, minutes, seconds) = (total / 3600, total % 3600 / 60, total % 60);
        return Some(if hours > 0 {
            format!("{hours}:{minutes:02}:{seconds:02}")
        } else {
            format!("{minutes:02}:{seconds:02}")
        });
    }
    let saved = item["duration"].as_str()?;
    let parts: Vec<&str> = saved.split(':').collect();
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let clock = matches!(parts.len(), 2 | 3)
        && parts[0].len() <= 2
        && parts.iter().all(|part| digits(part))
        && parts[1..].iter().all(|part| part.len() == 2);
    clock.then(|| saved.to_string())
}
