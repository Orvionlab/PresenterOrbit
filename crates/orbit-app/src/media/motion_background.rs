#[path = "motion_background/studio.rs"]
mod studio;
use super::{MediaBin, MotionEditorChanged};
use crate::resolution::{self, SizeDialog};
use gpui::{
    div, prelude::*, AnyElement, Context, Entity, Focusable, ScrollHandle, Subscription, Window,
};
use orbit_host::motion_background::{
    presets::{self, preset_design, FINISHES, LOOKS, PALETTES},
    Design, Look, Quality, Renderer, Resolution, Style, VideoFormat, LIBRARY_ID,
};
use orbit_host::motion_background::{AudioSource, Blend, Dial, Layer, Overlay, Studio, Timer};
use orbit_ui::controls::{
    hex_to_rgb, input_state, range_state, rgb_to_hex, ActionButton, ButtonVariant, ColorPicker,
    ContextMenu, Disclosure, Field, IconButton, InputEvent, InputState, MenuItem, PanelHeader,
    RangeInput, Scrollbar, SegmentedControl, SegmentedOption, Select, SelectOption, SliderEvent,
    SliderState, TabItem, TabList, TextInput,
};
use orbit_ui::{ActiveTheme, FrameSize, FrameView, Translator};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) const SAVE: &str = "saveMotionBackground";

fn gallery_keys() -> impl Iterator<Item = &'static str> {
    presets::THEMES.iter().flat_map(presets::Theme::keys)
}

struct Parameter {
    key: &'static str,
    range: (f32, f32, f32),
    get: for<'a> fn(&'a mut Design, &'a mut Style) -> &'a mut f32,
}

macro_rules! style_parameter {
    ($field:ident, $key:literal, $min:expr, $max:expr, $step:expr) => {
        Parameter {
            key: $key,
            range: ($min, $max, $step),
            get: |_, style| &mut style.$field,
        }
    };
}

macro_rules! effect_parameter {
    ($field:ident, $key:literal) => {
        Parameter {
            key: $key,
            range: (0.0, 1.0, 0.01),
            get: |_, style| &mut style.effects.$field,
        }
    };
}

const PARAMETERS: &[(&str, &[Parameter])] = &[
    (
        "shape",
        &[
            style_parameter!(scale, "scale", 0.4, 3.0, 0.01),
            style_parameter!(detail, "detail", 1.0, 6.0, 0.05),
            style_parameter!(warp, "warp", 0.0, 1.5, 0.01),
            style_parameter!(softness, "softness", 0.0, 1.0, 0.01),
            effect_parameter!(shape, "shapeAmount"),
            effect_parameter!(texture, "textureAmount"),
            style_parameter!(angle, "rotation", -180.0, 180.0, 1.0),
            style_parameter!(variation, "variation", 0.0, 50.0, 0.01),
            effect_parameter!(space, "space"),
            effect_parameter!(space_size, "spaceSize"),
            Parameter {
                key: "intensity",
                range: (0.0, 2.0, 0.01),
                get: |design, _| &mut design.intensity,
            },
        ],
    ),
    (
        "motion",
        &[
            style_parameter!(loop_seconds, "loopSeconds", 4.0, 30.0, 0.5),
            style_parameter!(movement, "movement", 0.0, 1.5, 0.01),
            style_parameter!(cycles, "cycles", 1.0, 4.0, 1.0),
        ],
    ),
    (
        "finish",
        &[
            effect_parameter!(finish_amount, "amount"),
            effect_parameter!(finish_size, "size"),
        ],
    ),
    (
        "lens",
        &[
            effect_parameter!(soften, "soften"),
            style_parameter!(glow, "glow", 0.0, 1.0, 0.01),
            effect_parameter!(glow_size, "glowSize"),
            effect_parameter!(streak, "streak"),
        ],
    ),
    (
        "post",
        &[
            style_parameter!(brightness, "brightness", 0.3, 1.8, 0.01),
            style_parameter!(contrast, "contrast", 0.5, 1.6, 0.01),
            style_parameter!(saturation, "saturation", 0.0, 1.6, 0.01),
            style_parameter!(vignette, "vignette", 0.0, 1.0, 0.01),
            style_parameter!(grain, "grain", 0.0, 1.0, 0.01),
        ],
    ),
];

struct ParameterControl {
    parameter: &'static Parameter,
    state: Entity<SliderState>,
    _subscription: Subscription,
}

#[derive(Default)]
pub(super) struct SaveProgress {
    percent: AtomicU8,
    cancelled: AtomicBool,
}

impl SaveProgress {
    pub(super) fn report(&self, percent: u8) -> bool {
        self.percent.store(percent, Ordering::Relaxed);
        !self.cancelled.load(Ordering::Relaxed)
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

pub(super) struct MotionEditor {
    id: Option<String>,
    title: Entity<InputState>,
    design: Design,
    style: Style,
    controls: Vec<Vec<ParameterControl>>,
    thumbnails: Vec<Entity<FrameView>>,
    hovered: Option<&'static str>,
    preview: Entity<FrameView>,
    progress: Entity<SliderState>,
    playing_since: Option<Instant>,
    anchor: f32,
    detailed_preview: bool,
    sections: [bool; 12],
    search: Entity<InputState>,
    folder: Entity<InputState>,
    collection: String,
    theme: Option<&'static presets::Theme>,
    /// The scroll positions of all themes, the open theme and the saved designs.
    gallery_scroll: [ScrollHandle; 3],
    recent: Vec<&'static str>,
    pinned: Vec<&'static str>,
    palette_request: u64,
    variants: Vec<(String, Design, Entity<FrameView>)>,
    variant_request: u64,
    keep_motion: bool,
    keep_effects: bool,
    keep_shape: bool,
    keep_palette: bool,
    locks: [bool; 5],
    audio_test: bool,
    audio_present: bool,
    low_contrast: bool,
    sample_text: bool,
    target_ball: bool,
    caption: Entity<InputState>,
    layer_index: usize,
    size_dialog: Option<Entity<SizeDialog>>,
    saved_gallery: bool,
    webm_supported: bool,
    saving_still: bool,
    selected_preset: Option<&'static str>,
    undo: Vec<Design>,
    redo: Vec<Design>,
    committed: Design,
    last_save_progress: u8,
    pub(super) save_progress: Arc<SaveProgress>,
    live: bool,
    saved: bool,
    pub(super) error: String,
}

impl MotionEditor {
    fn design(&self, cx: &gpui::App) -> Design {
        let (mut design, mut style) = (self.design.clone(), self.style);
        for control in self.controls.iter().flatten() {
            *(control.parameter.get)(&mut design, &mut style) =
                control.state.read(cx).value().end();
        }
        design.style = Some(style);
        design.studio.caption = self.caption.read(cx).value().to_string();
        design
    }

    fn record_edit(&mut self, cx: &gpui::App) {
        let design = self.design(cx);
        if design != self.committed {
            self.selected_preset = None;
            self.palette_request += 1;
            if self.undo.len() == 100 {
                self.undo.remove(0);
            }
            self.undo
                .push(std::mem::replace(&mut self.committed, design));
            self.redo.clear();
            self.saved = false;
        }
    }

    fn phase(&self, seconds: f32) -> f32 {
        self.playing_since.map_or(self.anchor, |start| {
            let phase = self.anchor + start.elapsed().as_secs_f32() / seconds;
            if self.design.studio.timer.is_some() {
                phase.min(1.)
            } else {
                phase.fract()
            }
        })
    }

    fn preview_size(&self, resolution: Resolution, cx: &gpui::App) -> FrameSize {
        let requested = self.preview.read(cx).requested();
        match requested.filter(|_| self.detailed_preview) {
            Some(size) => size,
            None => {
                let (width, height) = resolution.preview_dimensions(960);
                FrameSize { width, height }
            }
        }
    }
}

impl MediaBin {
    pub fn motion_editor_open(&self) -> bool {
        self.motion_editor.is_some()
    }

    pub fn close_motion_editor(&mut self, cx: &mut Context<Self>) {
        if self.motion_editor.take().is_some() {
            cx.emit(MotionEditorChanged);
            cx.notify();
        }
    }

    pub(super) fn can_edit_background(item: &Value) -> bool {
        orbit_host::motion_background::is_native_design(item)
    }

    pub(super) fn motion_menu_button(&self, cx: &Context<Self>) -> impl IntoElement {
        let bounds = std::rc::Rc::new(std::cell::Cell::new(None));
        let painted = bounds.clone();
        div()
            .relative()
            .child(
                gpui::canvas(
                    move |bounds, _, _| painted.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                IconButton::new(
                    "orbit-content-menu",
                    "plus",
                    cx.global::<Translator>().t("media.orbitContent.actions"),
                )
                .dropdown()
                .selected(self.motion_menu_anchor.is_some())
                .disabled(self.workspace.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menu_position = None;
                    this.library_menu = None;
                    this.motion_menu_anchor = bounds.get();
                    cx.notify();
                })),
            )
    }

    pub(super) fn motion_menu(&self, cx: &Context<Self>) -> Option<ContextMenu> {
        let bounds = self
            .motion_menu_anchor
            .filter(|_| self.library == LIBRARY_ID)?;
        let t = *cx.global::<Translator>();
        let edit = self
            .rows
            .iter()
            .any(|item| item["id"] == self.selected && Self::can_edit_background(item));
        let entries = vec![
            MenuItem::new(t.t("media.orbitContent.new"))
                .disabled(self.busy)
                .on_click(
                    cx.processor(|this, (), window, cx| this.open_motion_editor(false, window, cx)),
                )
                .into(),
            MenuItem::new(t.t("media.orbitContent.editSelected"))
                .disabled(self.busy || !edit)
                .on_click(
                    cx.processor(|this, (), window, cx| this.open_motion_editor(true, window, cx)),
                )
                .into(),
        ];
        let weak = cx.weak_entity();
        Some(
            ContextMenu::new(
                "orbit-content-actions",
                bounds.bottom_left(),
                entries,
                move |(), _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.motion_menu_anchor = None;
                        cx.notify();
                    });
                },
            )
            .attached_to(bounds)
            .width(cx.theme().metrics.space_lg * 16.),
        )
    }

    pub fn open_motion_editor(&mut self, edit: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_position = None;
        self.motion_menu_anchor = None;
        if self.busy || self.workspace.is_empty() || self.motion_editor_open() {
            return;
        }
        let t = *cx.global::<Translator>();
        let (id, title, design, live) = if edit {
            let Some(item) = self.rows.iter().find(|item| item["id"] == self.selected) else {
                return;
            };
            let Ok(design) = serde_json::from_value(item["motionBackground"].clone()) else {
                crate::cues::actions::error(&self.runtime, cx, t.t("media.orbitContent.invalid"));
                return;
            };
            (
                Some(self.selected.clone()),
                super::text(item, "title").to_owned(),
                design,
                item["motionBackgroundLive"] == true,
            )
        } else {
            (
                None,
                t.t("media.orbitContent.wave"),
                Design::preset(Look::Wave),
                false,
            )
        };
        let preview = cx.new(|cx| FrameView::new(|_, _| {}, cx));
        let progress = range_state(0.0, 1.0, 0.001, 0.0, cx);
        cx.subscribe(&progress, |this, progress, event: &SliderEvent, cx| {
            if let (Some(editor), SliderEvent::Change(value)) = (&mut this.motion_editor, event) {
                if editor.progress == progress {
                    editor.anchor = value.end();
                    editor.playing_since = None;
                    cx.notify();
                }
            }
        })
        .detach();
        let thumbnails = gallery_keys()
            .map(|_| cx.new(|cx| FrameView::new(|_, _| {}, cx)))
            .collect();
        let style = design.style();
        let controls = Self::motion_controls(design.clone(), style, cx);
        let committed = Design {
            style: Some(style),
            ..design.clone()
        };
        let title = input_state(title, window, cx);
        window.focus(&title.read(cx).focus_handle(cx), cx);
        cx.subscribe(&title, |this, input, event: &InputEvent, cx| {
            if let (Some(editor), InputEvent::Change) = (&mut this.motion_editor, event) {
                if editor.title == input && editor.saved {
                    editor.saved = false;
                    cx.notify();
                }
            }
        })
        .detach();
        let search = input_state("", window, cx);
        let folder = input_state(design.studio.folder.clone(), window, cx);
        let caption = input_state(design.studio.caption.clone(), window, cx);
        for state in [&search, &folder, &caption] {
            cx.subscribe(state, |this, field, event: &InputEvent, cx| {
                if let Some(editor) = &mut this.motion_editor {
                    if matches!(event, InputEvent::Change) {
                        if field == editor.folder || field == editor.caption {
                            editor.saved = false;
                        }
                        cx.notify();
                    }
                }
            })
            .detach();
        }
        self.motion_editor = Some(MotionEditor {
            id,
            title,
            design,
            style,
            controls,
            thumbnails,
            hovered: None,
            preview: preview.clone(),
            progress,
            playing_since: Some(Instant::now()),
            anchor: 0.0,
            detailed_preview: true,
            sections: [false; 12],
            search,
            folder,
            collection: String::new(),
            theme: None,
            gallery_scroll: Default::default(),
            recent: vec![],
            pinned: vec![],
            palette_request: 0,
            variants: Vec::new(),
            variant_request: 0,
            keep_motion: false,
            keep_effects: false,
            keep_shape: false,
            keep_palette: false,
            locks: [false; 5],
            audio_test: false,
            audio_present: false,
            low_contrast: false,
            sample_text: false,
            target_ball: false,
            caption,
            layer_index: 0,
            size_dialog: None,
            saved_gallery: false,
            webm_supported: false,
            saving_still: false,
            selected_preset: (!edit).then_some("wave"),
            undo: Vec::new(),
            redo: Vec::new(),
            committed,
            last_save_progress: 0,
            save_progress: Arc::new(SaveProgress::default()),
            live,
            saved: false,
            error: String::new(),
        });
        self.start_motion_preview(preview, window, cx);
        cx.emit(MotionEditorChanged);
        cx.notify();
    }

    fn motion_controls(
        mut design: Design,
        mut style: Style,
        cx: &mut Context<Self>,
    ) -> Vec<Vec<ParameterControl>> {
        PARAMETERS
            .iter()
            .map(|(_, parameters)| {
                parameters
                    .iter()
                    .map(|parameter| {
                        let (min, max, step) = parameter.range;
                        let state = range_state(
                            min,
                            max,
                            step,
                            *(parameter.get)(&mut design, &mut style),
                            cx,
                        );
                        let subscription =
                            cx.subscribe(&state, |this, _, event: &SliderEvent, cx| {
                                if let Some(editor) = this.motion_editor.as_mut() {
                                    match event {
                                        SliderEvent::Change(_) => {
                                            editor.saved = false;
                                            editor.selected_preset = None;
                                        }
                                        SliderEvent::Release(_) => editor.record_edit(cx),
                                    }
                                    cx.notify();
                                }
                            });
                        ParameterControl {
                            parameter,
                            state,
                            _subscription: subscription,
                        }
                    })
                    .collect()
            })
            .collect()
    }

    fn set_motion_design(editor: &mut MotionEditor, design: Design, cx: &mut Context<Self>) {
        editor.style = design.style();
        editor.controls = Self::motion_controls(design.clone(), editor.style, cx);
        editor.design = design;
        editor.saved = false;
    }

    fn apply_motion_preset(
        &mut self,
        mut design: Design,
        preset: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.motion_editor.as_mut() else {
            return;
        };
        design.studio.timer.clone_from(&editor.design.studio.timer);
        design.studio.favorite = editor.design.studio.favorite;
        design.studio.caption_height = editor.design.studio.caption_height;
        design.studio.caption_size = editor.design.studio.caption_size;
        design.studio.end_only = editor.design.studio.end_only;
        design.studio.project = editor.design.studio.project;
        design.studio.project_slide = editor.design.studio.project_slide;
        design.studio.readability = editor.design.studio.readability;
        design.studio.bpm = editor.design.studio.bpm;
        design
            .studio
            .audio_source
            .clone_from(&editor.design.studio.audio_source);
        design.studio.bass_only = editor.design.studio.bass_only;
        // Sound that came along with a music preset leaves with it; sound the operator enabled stays.
        let audio_preset = editor.selected_preset.is_some_and(|key| {
            preset_design(key).is_some_and(|preset| preset.studio.sensitivity > 0.)
        });
        if design.studio.sensitivity == 0. && !audio_preset {
            design.studio.sensitivity = editor.design.studio.sensitivity;
        }
        if studio::needs_live(&design) {
            editor.live = true;
        } else if audio_preset && editor.id.is_none() {
            editor.live = false;
        }
        if design.studio.sensitivity > 0. {
            editor.sections[11] = true;
        }
        design
            .studio
            .folder
            .clone_from(&editor.design.studio.folder);
        studio::retain_colors(editor, &mut design);
        editor.layer_index = 0;
        let export = editor.design(cx).style();
        design.style = Some(Style {
            resolution: export.resolution,
            fps: export.fps,
            format: export.format,
            loops: export.loops,
            quality: export.quality,
            ..design.style()
        });
        Self::set_motion_design(editor, design, cx);
        editor.record_edit(cx);
        editor.selected_preset = preset;
        cx.notify();
    }

    fn choose_motion_preset(
        &mut self,
        key: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(design) = preset_design(key) {
            if let Some(editor) = &mut self.motion_editor {
                let previous = editor.title.read(cx).value().to_string();
                if editor.id.is_none()
                    && gallery_keys().any(|id| studio::full_name(cx, id) == previous)
                {
                    let name = studio::full_name(cx, key);
                    editor
                        .title
                        .update(cx, |field, cx| field.set_value(name, window, cx));
                }
                editor.recent.retain(|entry| *entry != key);
                editor.recent.insert(0, key);
                editor.recent.truncate(20);
            }
            self.apply_motion_preset(design, Some(key), cx);
        }
    }

    fn motion_history(&mut self, redo: bool, cx: &mut Context<Self>) {
        let Some(editor) = self.motion_editor.as_mut() else {
            return;
        };
        let (from, to) = if redo {
            (&mut editor.redo, &mut editor.undo)
        } else {
            (&mut editor.undo, &mut editor.redo)
        };
        if let Some(mut design) = from.pop() {
            to.push(editor.committed.clone());
            let mut style = design.style();
            style.resolution = editor.style.resolution;
            style.fps = editor.style.fps;
            style.format = editor.style.format;
            style.loops = editor.style.loops;
            style.quality = editor.style.quality;
            design.style = Some(style);
            editor.committed = design.clone();
            editor.selected_preset = None;
            editor.palette_request += 1;
            Self::set_motion_design(editor, design, cx);
            cx.notify();
        }
    }

    fn start_motion_preview(
        &self,
        preview: Entity<FrameView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gallery_preview = preview.clone();
        let webm_preview = preview.clone();
        cx.spawn(async move |this, cx| {
            let supported = cx
                .background_spawn(async { orbit_host::motion_background::supports_webm() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(editor) = this
                    .motion_editor
                    .as_mut()
                    .filter(|editor| editor.preview == webm_preview)
                {
                    editor.webm_supported = supported;
                    cx.notify();
                }
            });
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let mut last_palette = None;
            let mut next = 0;
            let keys = gallery_keys().collect::<Vec<_>>();
            let size = FrameSize {
                width: 256,
                height: 144,
            };
            let clock = Instant::now();
            let mut animated = None;
            while let Ok(Some((palette, hover))) = this.update(cx, |this, _| {
                let editor = this
                    .motion_editor
                    .as_mut()
                    .filter(|e| e.preview == gallery_preview)?;
                let palette = editor.keep_palette.then(|| studio::colors(&editor.design));
                Some((
                    palette,
                    editor
                        .hovered
                        .filter(|_| !editor.saved_gallery && !this.busy),
                ))
            }) {
                if palette != last_palette {
                    next = 0;
                    last_palette = palette.clone();
                    animated = None;
                }
                let pending = next < keys.len();
                let mut work = Vec::new();
                for (i, key) in keys.iter().enumerate().skip(next).take(16) {
                    if let Some(mut design) = preset_design(key) {
                        if let Some(c) = &palette {
                            presets::apply_palette(&mut design, c.each_ref().map(String::as_str));
                        }
                        work.push((i, design));
                    }
                    next += 1;
                }
                let active = hover
                    .and_then(|key| keys.iter().position(|v| *v == key).zip(preset_design(key)));
                if !work.is_empty() || active.is_some() {
                    let time = clock.elapsed().as_secs_f32();
                    let (images, reuse) = cx
                        .background_spawn(async move {
                            let mut images = Vec::new();
                            for (i, d) in work {
                                let result = Renderer::new(&d, size.width, size.height)
                                    .and_then(|r| thumbnail_frame(&r, size, 0.18));
                                images.push((i, result));
                            }
                            let mut reuse = None;
                            if let Some((i, mut d)) = active {
                                if let Some(c) = palette {
                                    presets::apply_palette(
                                        &mut d,
                                        c.each_ref().map(String::as_str),
                                    );
                                }
                                let renderer = match animated {
                                    Some((index, r)) if index == i => Ok(r),
                                    _ => Renderer::new(&d, size.width, size.height),
                                };
                                match renderer {
                                    Ok(r) => {
                                        images.push((
                                            i,
                                            thumbnail_frame(
                                                &r,
                                                size,
                                                time / d.style().loop_seconds,
                                            ),
                                        ));
                                        reuse = Some((i, r));
                                    }
                                    Err(error) => images.push((i, Err(error))),
                                }
                            }
                            (images, reuse)
                        })
                        .await;
                    animated = reuse;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(editor) = this
                            .motion_editor
                            .as_mut()
                            .filter(|e| e.preview == gallery_preview)
                        {
                            if editor.keep_palette.then(|| studio::colors(&editor.design))
                                != last_palette
                            {
                                return;
                            }
                            for (i, result) in images {
                                match result {
                                    Ok(image) => editor.thumbnails[i].update(cx, |frame, cx| {
                                        frame.set_source(Some(size), cx);
                                        frame.set_image(image, cx);
                                    }),
                                    Err(error) => {
                                        editor.error = error;
                                        cx.notify();
                                    }
                                }
                            }
                        }
                    });
                }
                cx.background_executor()
                    .timer(Duration::from_millis(if pending {
                        8
                    } else if hover.is_some() {
                        80
                    } else {
                        180
                    }))
                    .await;
            }
        })
        .detach();

        cx.spawn_in(window, async move |this, cx| {
            let mut last: Option<(Design, FrameSize, f32, Arc<Renderer>)> = None;
            while let Ok(Some(plan)) = this.update_in(cx, |this, window, cx| {
                let editor = this
                    .motion_editor
                    .as_mut()
                    .filter(|editor| editor.preview == preview)?;
                let progress = editor.save_progress.percent.load(Ordering::Relaxed);
                if this.busy && progress != editor.last_save_progress {
                    editor.last_save_progress = progress;
                    cx.notify();
                }
                let design = editor.design(cx);
                let phase = editor.phase(studio::duration(&design));
                if editor.playing_since.is_some() && !this.busy {
                    editor
                        .progress
                        .update(cx, |slider, cx| slider.set_value(phase, window, cx));
                }
                let resolution = design.style().resolution;
                let (width, height) = resolution.dimensions();
                editor.preview.update(cx, |frame, cx| {
                    frame.set_source(Some(FrameSize { width, height }), cx);
                });
                let size = editor.preview_size(resolution, cx);
                Some((
                    design,
                    size,
                    phase,
                    this.busy,
                    editor.audio_test,
                    this.runtime.host.clone(),
                    studio::input_capture(
                        &this.source["audioInputs"],
                        &editor.design.studio.audio_source,
                    ),
                    editor.design.studio.sources(&this.media),
                ))
            }) {
                let (design, size, phase, busy, audio_test, host, input, media) = plan;
                if !busy
                    && !last
                        .as_ref()
                        .is_some_and(|(previous, frame_size, painted, _)| {
                            previous == &design && *frame_size == size && *painted == phase
                        })
                {
                    let reuse = last
                        .as_ref()
                        .filter(|(previous, previous_size, ..)| {
                            previous == &design && *previous_size == size
                        })
                        .map(|(_, _, _, renderer)| Arc::clone(renderer));
                    let settings = design.clone();
                    let rendered = cx
                        .background_spawn(async move {
                            let renderer = match reuse {
                                Some(renderer) => renderer,
                                None => Arc::new(Renderer::with_media(
                                    &settings,
                                    size.width,
                                    size.height,
                                    &media,
                                    true,
                                )?),
                            };
                            let mut pixels =
                                vec![0; size.width as usize * size.height as usize * 4];
                            let bands = if settings.studio.sensitivity == 0. {
                                [0.; 8]
                            } else if audio_test {
                                demo_spectrum(phase)
                            } else {
                                studio::spectrum(&host, &settings.studio.audio_source, input)?
                            };
                            renderer.paint_with_audio(phase, &mut pixels, bands)?;
                            let contrast =
                                studio::low_contrast(&pixels, size, &settings.light_color);
                            let frame = orbit_ui::bgra_image(size, pixels)?;
                            Ok::<_, String>((
                                renderer,
                                frame,
                                contrast,
                                bands.iter().any(|v| *v > 0.01),
                            ))
                        })
                        .await;
                    let Ok(()) = this.update_in(cx, |this, _, cx| {
                        let Some(editor) = this
                            .motion_editor
                            .as_mut()
                            .filter(|editor| editor.preview == preview)
                        else {
                            return;
                        };
                        // Settings may have moved on while this frame rendered. It still shows, so that
                        // dragging a slider or the light follows the pointer.
                        if editor.style.resolution != design.style().resolution {
                            return;
                        }
                        match rendered {
                            Ok((renderer, image, contrast, audio_present)) => {
                                if editor.audio_present != audio_present {
                                    editor.audio_present = audio_present;
                                    cx.notify();
                                }
                                if editor.low_contrast != contrast {
                                    editor.low_contrast = contrast;
                                    if editor.sample_text {
                                        cx.notify();
                                    }
                                }
                                last = Some((design, size, phase, renderer));
                                preview.update(cx, |frame, cx| {
                                    frame.set_image(image, cx);
                                });
                            }
                            Err(error) => {
                                editor.playing_since = None;
                                editor.error = error;
                                cx.notify();
                            }
                        }
                    }) else {
                        break;
                    };
                }
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
            }
        })
        .detach();
    }

    fn save_motion_editor(&mut self, still: bool, copy: bool, cx: &mut Context<Self>) {
        let Some(editor) = self.motion_editor.as_mut() else {
            return;
        };
        let title = editor.title.read(cx).value().trim().to_owned();
        if title.is_empty() || title.chars().count() > 100 {
            editor.error = cx.global::<Translator>().t("media.orbitContent.nameError");
            cx.notify();
            return;
        }
        editor.error.clear();
        editor.saved = false;
        editor.saving_still = still;
        editor.last_save_progress = 0;
        editor.save_progress = Arc::new(SaveProgress::default());
        let mut design = editor.design(cx);
        design.studio.folder = editor.folder.read(cx).value().trim().to_owned();
        if design
            .studio
            .timer
            .as_ref()
            .is_some_and(|t| t.source.is_some() || t.end_macro.is_some())
            && (still || !editor.live)
        {
            editor.error = cx
                .global::<Translator>()
                .t("media.orbitContent.requiresLive");
            cx.notify();
            return;
        }
        let request = orbit_host::motion_background::SaveRequest {
            id: if still || copy {
                None
            } else {
                editor.id.clone()
            },
            title,
            still_phase: still.then(|| editor.phase(studio::duration(&design))),
            design,
            live: editor.live && !still,
        };
        self.mutate_saved(SAVE, vec![json!(request)], cx);
    }

    pub(super) fn finish_motion_save(&mut self, response: &Value, cx: &mut Context<Self>) {
        if let Some(id) = response["motionBackgroundId"].as_str() {
            if let Some(editor) = self.motion_editor.as_mut() {
                editor
                    .save_progress
                    .cancelled
                    .store(false, Ordering::Relaxed);
            }
            if let Some(library) = self
                .media
                .iter()
                .find(|item| item["id"] == id)
                .and_then(|item| item["libraryId"].as_str())
            {
                self.library = library.to_owned();
                self.rebuild();
            }
            self.select_asset(id, cx);
            if response["motionBackgroundStill"] == true {
                if let Some(editor) = self.motion_editor.as_mut() {
                    editor.saved = true;
                }
                return;
            }
            if let Some(editor) = self.motion_editor.as_mut().filter(|editor| editor.live) {
                editor.id = Some(id.to_owned());
                editor.saved = true;
                return;
            }
        }
        self.close_motion_editor(cx);
    }

    fn motion_select<T: Clone + PartialEq + 'static>(
        &self,
        id: &'static str,
        label: String,
        options: Vec<SelectOption<T>>,
        current: impl Into<Option<T>>,
        on_change: fn(&mut MotionEditor, T),
        cx: &Context<Self>,
    ) -> Field {
        let weak = cx.weak_entity();
        Field::new(
            label.clone(),
            Select::new(id, options, current)
                .label(label)
                .compact()
                .disabled(self.busy)
                .on_change(move |value, _, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if let Some(editor) = this.motion_editor.as_mut() {
                            on_change(editor, value);
                            if matches!(id, "motion-look" | "motion-finish" | "motion-palette") {
                                editor.selected_preset = None;
                                editor.record_edit(cx);
                            }
                            cx.notify();
                        }
                    });
                }),
        )
    }

    fn load_motion_design(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.media.iter().find(|item| item["id"] == id) else {
            return;
        };
        let Ok(design) = serde_json::from_value::<Design>(item["motionBackground"].clone()) else {
            let error = cx.global::<Translator>().t("media.orbitContent.invalid");
            crate::cues::actions::error(&self.runtime, cx, error);
            return;
        };
        let Some(editor) = &mut self.motion_editor else {
            return;
        };
        let title = super::text(item, "title").to_owned();
        editor
            .title
            .update(cx, |input, cx| input.set_value(title, window, cx));
        editor.caption.update(cx, |field, cx| {
            field.set_value(design.studio.caption.clone(), window, cx)
        });
        editor.folder.update(cx, |field, cx| {
            field.set_value(design.studio.folder.clone(), window, cx)
        });
        editor.layer_index = 0;
        editor.id = Some(id.to_owned());
        editor.live = item["motionBackgroundLive"] == true;
        editor.variant_request += 1;
        editor.palette_request += 1;
        editor.variants.clear();
        editor.anchor = 0.;
        editor.playing_since = Some(Instant::now());
        editor.audio_test = false;
        editor.undo.clear();
        editor.redo.clear();
        editor.selected_preset = None;
        editor.error.clear();
        editor.committed = Design {
            style: Some(design.style()),
            ..design.clone()
        };
        Self::set_motion_design(editor, design, cx);
        cx.notify();
    }

    pub(super) fn motion_page(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let editor = self.motion_editor.as_ref()?;
        let t = *cx.global::<Translator>();
        let label = |key| t.t(&format!("media.orbitContent.{key}"));
        let theme = *cx.theme();
        let metrics = theme.metrics;
        let mut colors = editor.design.clone();
        presets::enable_color_stops(&mut colors);
        let set_color = |index, key: &'static str, value: &String| {
            let weak = cx.weak_entity();
            Field::new(
                label(key),
                ColorPicker::new(key, label(key), value.clone())
                    .disabled(self.busy)
                    .close_on_selection()
                    .on_change(move |color, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if let Some(editor) = this.motion_editor.as_mut() {
                                let color = rgb_to_hex(hex_to_rgb(&color), 255);
                                match index {
                                    0 => editor.design.dark_color = color,
                                    4 => editor.design.light_color = color,
                                    index => {
                                        presets::enable_color_stops(&mut editor.design);
                                        if let Some(stops) = &mut editor.design.mid_colors {
                                            stops[index - 1] = color;
                                        }
                                    }
                                }
                                editor.selected_preset = None;
                                editor.record_edit(cx);
                                cx.notify();
                            }
                        });
                    }),
            )
        };
        let palette = self.motion_select(
            "motion-palette",
            label("palette"),
            PALETTES
                .iter()
                .enumerate()
                .map(|(index, (key, _))| SelectOption::new(index, label(key)))
                .collect(),
            PALETTES.iter().position(|(_, colors)| {
                let mut comparison = editor.design.clone();
                presets::apply_palette(&mut comparison, *colors);
                comparison == editor.design
            }),
            |editor, index| studio::set_palette(editor, PALETTES[index].1),
            cx,
        );
        let look = self.motion_select(
            "motion-look",
            label("look"),
            LOOKS
                .iter()
                .map(|(look, key, _)| SelectOption::new(*look, label(key)))
                .collect(),
            editor.style.look,
            |editor, look| editor.style.look = look,
            cx,
        );
        let finish = self.motion_select(
            "motion-finish",
            label("finish"),
            FINISHES
                .iter()
                .map(|(finish, key)| SelectOption::new(*finish, label(key)))
                .collect(),
            editor.style.effects.finish,
            |editor, finish| editor.style.effects.finish = finish,
            cx,
        );
        let format = self.motion_select(
            "motion-format",
            label("format"),
            vec![
                SelectOption::new(VideoFormat::Mp4, "MP4 (H.264)"),
                SelectOption::new(
                    VideoFormat::WebM,
                    if editor.webm_supported {
                        "WebM (VP9)".to_owned()
                    } else {
                        label("webmUnavailable")
                    },
                )
                .disabled(!editor.webm_supported),
            ],
            editor.style.format,
            |editor, format| editor.style.format = format,
            cx,
        );
        let quality = self.motion_select(
            "motion-quality",
            label("quality"),
            [
                (Quality::Standard, "qualityStandard"),
                (Quality::High, "qualityHigh"),
                (Quality::Master, "qualityMaster"),
            ]
            .into_iter()
            .map(|(value, key)| SelectOption::new(value, label(key)))
            .collect(),
            editor.style.quality,
            |editor, quality| editor.style.quality = quality,
            cx,
        );
        let loops = self.motion_select(
            "motion-loops",
            label("loops"),
            [1, 2, 3, 6]
                .into_iter()
                .map(|loops| SelectOption::new(loops, format!("{loops}×")))
                .collect(),
            editor.style.loops,
            |editor, loops| editor.style.loops = loops,
            cx,
        );
        let look_labels = LOOKS
            .iter()
            .find(|(look, _, _)| *look == editor.style.look)
            .map(|(_, _, labels)| *labels);
        let weak = cx.weak_entity();
        let current = editor.style.resolution.dimensions();
        let extra = [
            Resolution::Qhd,
            Resolution::UltraHd,
            Resolution::Portrait,
            Resolution::Ultrawide,
        ]
        .map(Resolution::dimensions);
        let resolution = resolution::select_with(
            "motion-resolution",
            Some(current),
            &self.runtime,
            cx,
            &extra,
            Resolution::supports,
        )
        .label(label("resolution"))
        .disabled(self.busy)
        .on_change(move |size, window, cx| {
            let _ = weak.update(cx, |this, cx| {
                let owner = cx.weak_entity();
                if let Some(editor) = this.motion_editor.as_mut() {
                    if size == resolution::CUSTOM {
                        editor.size_dialog = Some(SizeDialog::new_validated(
                            current,
                            window,
                            cx,
                            Resolution::supports,
                            "media.orbitContent.invalidResolution",
                            move |size, cx| {
                                let _ = owner.update(cx, |this, cx| {
                                    if let Some(editor) = this.motion_editor.as_mut() {
                                        editor.size_dialog = None;
                                        if let Some((width, height)) = size {
                                            editor.style.resolution =
                                                Resolution::Custom { width, height };
                                            editor.saved = false;
                                        }
                                        cx.notify();
                                    }
                                });
                            },
                        ));
                    } else {
                        editor.style.resolution = Resolution::Custom {
                            width: size.0,
                            height: size.1,
                        };
                        editor.saved = false;
                    }
                    cx.notify();
                }
            });
        });
        let weak = cx.weak_entity();
        let fps = Select::new(
            "motion-fps",
            [24, 30, 60]
                .into_iter()
                .map(|fps| SelectOption::new(fps, fps.to_string()))
                .collect(),
            editor.style.fps,
        )
        .label(label("fps"))
        .compact()
        .disabled(self.busy)
        .on_change(move |fps, _, cx| {
            let _ = weak.update(cx, |this, cx| {
                if let Some(editor) = this.motion_editor.as_mut() {
                    editor.style.fps = fps;
                    cx.notify();
                }
            });
        });
        let needs_live = studio::needs_live(&editor.design);
        let mode = SegmentedControl::new(
            "motion-mode",
            label("mode"),
            [(false, "videoMode"), (true, "liveMode")]
                .map(|(live, key)| {
                    let mut option = SegmentedOption::text(live, label(key));
                    option.disabled = self.busy || (needs_live && !live);
                    option
                })
                .into(),
            editor.live,
        )
        .filled()
        .on_change(cx.processor(|this, live, _, cx| {
            if let Some(editor) = this.motion_editor.as_mut() {
                editor.live = live;
                editor.saved = false;
                cx.notify();
            }
        }));

        let gallery_scroll = &editor.gallery_scroll[if editor.saved_gallery {
            2
        } else {
            usize::from(editor.theme.is_some())
        }];
        let presets = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics.space_lg * 19.)
            .bg(theme.colors.panel_bg)
            .border_r_1()
            .border_color(theme.colors.border_soft)
            .child(
                PanelHeader::new(label("gallery")).action(
                    IconButton::new("motion-random", "arrows-shuffle", label("randomize"))
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.apply_motion_preset(
                                presets::random_design(*uuid::Uuid::new_v4().as_bytes()),
                                None,
                                cx,
                            );
                        })),
                ),
            )
            .child(
                TabList::new(
                    "motion-gallery",
                    label("gallery"),
                    vec![
                        TabItem::new(false, label("presets")),
                        TabItem::new(true, label("myDesigns")),
                    ],
                    editor.saved_gallery,
                )
                .equal_width()
                .on_change(cx.processor(|this, saved, _, cx| {
                    if let Some(editor) = this.motion_editor.as_mut() {
                        editor.saved_gallery = saved;
                        editor.collection.clear();
                        editor.theme = None;
                        cx.notify();
                    }
                })),
            )
            .child(self.gallery_filters(editor, cx))
            .when(!editor.saved_gallery, |panel| {
                panel.child(self.variant_tools(editor, cx))
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(if editor.saved_gallery {
                        div()
                            .id("motion-saved-designs")
                            .pr(metrics.scrollbar_width())
                            .overflow_y_scroll()
                            .track_scroll(gallery_scroll)
                            .min_h_0()
                            .flex_1()
                            .when(
                                !self.media.iter().any(Self::can_edit_background),
                                |gallery| {
                                    gallery
                                        .child(orbit_ui::controls::EmptyState::new(label("empty")))
                                },
                            )
                            .children(
                                self.media
                                    .iter()
                                    .filter(|item| Self::can_edit_background(item))
                                    .filter(|item| studio::matches_saved(editor, item, cx))
                                    .filter_map(|item| {
                                        let id = item["id"].as_str()?.to_owned();
                                        Some(
                                            ActionButton::new(
                                                format!("motion-saved-{id}"),
                                                super::text(item, "title").to_owned(),
                                            )
                                            .compact()
                                            .variant(ButtonVariant::Ghost)
                                            .selected(editor.id.as_deref() == Some(id.as_str()))
                                            .disabled(self.busy)
                                            .on_click(
                                                cx.listener(move |this, _, window, cx| {
                                                    this.load_motion_design(&id, window, cx)
                                                }),
                                            ),
                                        )
                                    }),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .id("motion-presets")
                            .overflow_y_scroll()
                            .track_scroll(gallery_scroll)
                            .min_h_0()
                            .flex_1()
                            .p(metrics.panel_padding)
                            .pr(metrics.panel_padding + metrics.scrollbar_width())
                            .child(
                                div()
                                    .grid()
                                    .grid_cols(2)
                                    .gap(metrics.space_xs)
                                    .children(self.gallery_cards(editor, cx)),
                            )
                            .into_any_element()
                    })
                    .child(Scrollbar::vertical("motion-gallery-scroll", gallery_scroll)),
            );
        let canvas = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(theme.colors.preview_matte_bg)
            .child(
                PanelHeader::new(label("editor"))
                    .action(
                        IconButton::new("motion-undo", "arrow-back-up", label("undo"))
                            .disabled(self.busy || editor.undo.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.motion_history(false, cx))),
                    )
                    .action(
                        IconButton::new("motion-redo", "arrow-forward-up", label("redo"))
                            .disabled(self.busy || editor.redo.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.motion_history(true, cx))),
                    )
                    .action(
                        IconButton::new("motion-close", "x", t.t("common.close"))
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.close_motion_editor(cx))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(metrics.space_md)
                    .relative()
                    .child(editor.preview.clone())
                    .when(
                        !self.busy
                            && matches!(
                                editor.style.look,
                                Look::Disco | Look::Velvet | Look::Window | Look::Cathedral
                            ),
                        |panel| panel.child(self.light_target(editor, cx)),
                    )
                    .when(editor.sample_text, |canvas| {
                        canvas.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(metrics.font_2xl)
                                .text_color(orbit_ui::controls::data_color(&colors.light_color))
                                .child(label("sampleLyrics")),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .p(metrics.space_sm)
                    .gap(metrics.control_gap)
                    .bg(theme.colors.panel_bg)
                    .child(
                        IconButton::new(
                            "motion-play",
                            if editor.playing_since.is_some() {
                                "player-pause"
                            } else {
                                "player-play"
                            },
                            label(if editor.playing_since.is_some() {
                                "pause"
                            } else {
                                "play"
                            }),
                        )
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(editor) = this.motion_editor.as_mut() {
                                editor.anchor = editor.phase(studio::duration(&editor.design(cx)));
                                if editor.anchor >= 1. {
                                    editor.anchor = 0.;
                                    editor.playing_since = Some(Instant::now());
                                } else {
                                    editor.playing_since =
                                        editor.playing_since.is_none().then(Instant::now);
                                }
                                cx.notify();
                            }
                        })),
                    )
                    .child(
                        div().flex_1().child(
                            RangeInput::new(&editor.progress)
                                .scrub()
                                .label(label("position"))
                                .disabled(self.busy),
                        ),
                    )
                    .child(
                        ActionButton::new(
                            "motion-preview-quality",
                            label(if editor.detailed_preview {
                                "previewDetailed"
                            } else {
                                "previewFast"
                            }),
                        )
                        .compact()
                        .variant(ButtonVariant::Secondary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(editor) = this.motion_editor.as_mut() {
                                editor.detailed_preview = !editor.detailed_preview;
                                cx.notify();
                            }
                        })),
                    ),
            );
        let inspector = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics.space_lg * 19.)
            .bg(theme.colors.panel_bg)
            .border_l_1()
            .border_color(theme.colors.border_soft)
            .child(PanelHeader::new(label("settings")))
            .child(
                div()
                    .id("motion-settings")
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(metrics.space_sm)
                    .p(metrics.panel_padding)
                    .child(Field::new(
                        t.t("common.name"),
                        TextInput::new("orbit-content-title", &editor.title)
                            .label(t.t("common.name"))
                            .disabled(self.busy),
                    ))
                    .child(look)
                    .child(palette)
                    .child(self.palette_tools(editor, cx))
                    .child(self.studio_tools(editor, cx))
                    .child(
                        Disclosure::new(
                            "studio-export",
                            label("outputOptions"),
                            editor.sections[8],
                        )
                        .on_toggle(cx.processor(|this, open, _, cx| {
                            if let Some(e) = &mut this.motion_editor {
                                e.sections[8] = open;
                                cx.notify();
                            }
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(metrics.space_sm)
                                .child(Field::new(label("resolution"), resolution))
                                .when(!editor.live, |panel| {
                                    panel
                                        .child(Field::new(label("fps"), fps))
                                        .when(editor.design.studio.timer.is_none(), |panel| {
                                            panel.child(loops)
                                        })
                                        .child(format)
                                        .child(quality)
                                }),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(metrics.control_gap)
                            .flex_wrap()
                            .child(set_color(0, "dark", &colors.dark_color))
                            .children(
                                colors
                                    .mid_colors
                                    .iter()
                                    .flatten()
                                    .zip(["colorLow", "colorMid", "colorHigh"])
                                    .enumerate()
                                    .map(|(i, (color, key))| set_color(i + 1, key, color)),
                            )
                            .child(set_color(4, "light", &colors.light_color)),
                    )
                    .child(finish)
                    .children(PARAMETERS.iter().zip(&editor.controls).enumerate().map(
                        |(index, ((group, _), controls))| {
                            Disclosure::new(
                                format!("motion-{group}"),
                                label(group),
                                editor.sections[index],
                            )
                            .on_toggle(cx.processor(move |this, open, _, cx| {
                                if let Some(editor) = this.motion_editor.as_mut() {
                                    editor.sections[index] = open;
                                    cx.notify();
                                }
                            }))
                            .child(div().flex().flex_col().children(controls.iter().map(
                                |control| {
                                    let key = match (control.parameter.key, look_labels) {
                                        ("shapeAmount", Some(labels)) => labels[0],
                                        ("textureAmount", Some(labels)) => labels[1],
                                        (key, _) => key,
                                    };
                                    let value = control.state.read(cx).value().end();
                                    let number = format!("{value:.2}");
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(metrics.space_xs)
                                        .child(
                                            div().flex_1().child(
                                                Field::new(
                                                    label(key),
                                                    RangeInput::new(&control.state)
                                                        .label(label(key))
                                                        .disabled(self.busy),
                                                )
                                                .inline()
                                                .label_width(metrics.space_lg * 7.),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .w(metrics.space_lg * 2.5)
                                                .text_right()
                                                .text_color(theme.colors.text_muted)
                                                .child(number),
                                        )
                                },
                            )))
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(metrics.control_gap)
                    .p(metrics.panel_padding)
                    .border_t_1()
                    .border_color(theme.colors.border_soft)
                    .when(editor.sample_text && editor.low_contrast, |panel| {
                        panel.child(
                            div()
                                .text_color(theme.colors.warning)
                                .child(label("contrastWarning")),
                        )
                    })
                    .when(!editor.error.is_empty(), |panel| {
                        panel.child(
                            div()
                                .text_color(theme.colors.warning)
                                .child(editor.error.clone()),
                        )
                    })
                    .when(editor.saved, |panel| {
                        panel.child(
                            div()
                                .debug_selector(|| "motion-live-saved".into())
                                .text_color(theme.colors.success)
                                .child(label("savedLive")),
                        )
                    })
                    .when(self.busy, |panel| {
                        let progress = editor.last_save_progress;
                        let text = if editor.save_progress.cancelled() {
                            label("cancelling")
                        } else if progress == 99 {
                            label("finalizing")
                        } else if editor.live || editor.saving_still {
                            label("savingImage")
                        } else {
                            t.format(
                                "media.orbitContent.renderProgress",
                                &[("percent", &progress.to_string())],
                            )
                        };
                        panel
                            .child(
                                div()
                                    .debug_selector(|| "motion-save-progress".into())
                                    .text_color(theme.colors.text_muted)
                                    .child(text),
                            )
                            .child(
                                div()
                                    .h(metrics.space_xs)
                                    .w_full()
                                    .bg(theme.colors.control_border)
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(f32::from(progress) / 100.0))
                                            .bg(theme.colors.accent),
                                    ),
                            )
                    })
                    .when(!self.busy && editor.save_progress.cancelled(), |panel| {
                        panel.child(
                            div()
                                .text_color(theme.colors.text_muted)
                                .child(label("cancelled")),
                        )
                    })
                    .when(self.busy && editor.last_save_progress < 99, |panel| {
                        let progress = Arc::clone(&editor.save_progress);
                        panel.child(
                            ActionButton::new("motion-cancel-save", t.t("common.cancel"))
                                .compact()
                                .variant(ButtonVariant::Secondary)
                                .disabled(progress.cancelled())
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    progress.cancelled.store(true, Ordering::Relaxed);
                                    cx.notify();
                                })),
                        )
                    })
                    .child(Field::new(label("mode"), mode))
                    .when(needs_live, |panel| {
                        panel.child(
                            div()
                                .text_color(theme.colors.text_muted)
                                .child(label("onlyLive")),
                        )
                    })
                    .child(
                        ActionButton::new(
                            "orbit-content-save",
                            label(match (self.busy, editor.live, editor.id.is_some()) {
                                (true, _, _) if editor.saving_still => "savingImage",
                                (true, false, _) => "rendering",
                                (true, true, _) => "savingLive",
                                (false, true, true) => "applyLive",
                                (false, true, false) => "saveLive",
                                (false, false, true) => "updateVideo",
                                (false, false, false) => "saveVideo",
                            }),
                        )
                        .disabled(self.busy)
                        .on_click(
                            cx.listener(|this, _, _, cx| this.save_motion_editor(false, false, cx)),
                        ),
                    )
                    .when(editor.id.is_some(), |panel| {
                        panel.child(
                            ActionButton::new("motion-copy", label("saveCopy"))
                                .compact()
                                .variant(ButtonVariant::Secondary)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_motion_editor(false, true, cx)
                                })),
                        )
                    })
                    .child(
                        ActionButton::new("motion-save-still", label("saveStill"))
                            .compact()
                            .variant(ButtonVariant::Secondary)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_motion_editor(true, false, cx)
                            })),
                    ),
            );
        Some(
            div()
                .id("motion-editor")
                .debug_selector(|| "motion-editor".into())
                .flex()
                .size_full()
                .min_h_0()
                .child(presets)
                .child(canvas)
                .child(inspector)
                .children(editor.size_dialog.clone())
                .into_any_element(),
        )
    }
}

/// A stand-in for music: bands swell at their own whole-number rates, so a loop closes.
fn demo_spectrum(phase: f32) -> [f32; 8] {
    std::array::from_fn(|i| {
        let turn = phase * std::f32::consts::TAU;
        let beat = (0.5 + 0.5 * (turn * (8 + i % 3 * 4) as f32 + i as f32).cos()).powi(3);
        (0.72 - 0.06 * i as f32) * (0.35 + 0.65 * beat)
    })
}

fn thumbnail_frame(
    renderer: &Renderer,
    size: FrameSize,
    phase: f32,
) -> Result<Arc<gpui::RenderImage>, String> {
    let mut pixels = vec![0; size.width as usize * size.height as usize * 4];
    renderer.paint_with_audio(phase, &mut pixels, demo_spectrum(phase))?;
    orbit_ui::bgra_image(size, pixels)
}

fn motion_frame(
    renderer: &Renderer,
    size: FrameSize,
    phase: f32,
) -> Result<Arc<gpui::RenderImage>, String> {
    let mut pixels = vec![0; size.width as usize * size.height as usize * 4];
    renderer.paint(phase, &mut pixels)?;
    orbit_ui::bgra_image(size, pixels)
}
