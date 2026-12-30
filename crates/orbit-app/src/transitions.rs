//! Transition controls for the slide grid, media bin and utility panels. Slides use the
//! workspace's `slideTransition`, as does foreground media. Background media and props use
//! their entries of `layerTransitions`. The output resolves individual overrides.

use gpui::{
    div, prelude::*, Anchor, App, Context, Entity, Focusable, IntoElement, Render, SharedString,
    Subscription, Window,
};
use orbit_host::native_transitions::{CUT_ID, DISSOLVE_ID, LIBRARY_DURATION_SECONDS};
use orbit_ui::{
    controls::{
        range_state, ActionButton, ButtonVariant, IconButton, Popover, RangeInput,
        SegmentedControl, SegmentedOption, SliderEvent, SliderState,
    },
    i18n::Translator,
    ActiveTheme,
};
use serde_json::{json, Map, Value};

use crate::state::runtime::Runtime;

mod picker;

const SLIDER_SECONDS: f64 = 5.;
const LIBRARY_DURATION: f32 = LIBRARY_DURATION_SECONDS as f32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Slide,
    Media,
    Props,
    Messages,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Cut,
    Fade,
    Other,
}

/// The default transition of a kind; `Null` is a cut.
pub fn current(workspace: &impl orbit_host::WorkspaceRead, kind: Kind) -> Value {
    match kind {
        Kind::Slide => workspace["slideTransition"].clone(),
        Kind::Media => workspace["layerTransitions"]["background"].clone(),
        Kind::Props => workspace["layerTransitions"]["props"].clone(),
        Kind::Messages => workspace["layerTransitions"]["messages"].clone(),
    }
}

pub fn mode(transition: &Value) -> Mode {
    let seconds = transition["durationSeconds"].as_f64();
    match transition["effectId"].as_str().map(str::to_uppercase) {
        Some(id) if id != CUT_ID && seconds.is_some_and(|seconds| seconds >= 0.) => {
            if id == DISSOLVE_ID {
                Mode::Fade
            } else {
                Mode::Other
            }
        }
        _ => Mode::Cut,
    }
}

/// A cut has no duration, so its slider and readout stay hidden.
pub fn shows_duration(mode: Mode) -> bool {
    mode != Mode::Cut
}

pub fn fade(seconds: f64) -> Value {
    json!({"effectId": DISSOLVE_ID, "durationSeconds": seconds})
}

/// The `saveWorkspaceContent` patch that makes `transition` (`Null` for a cut) the default of `kind`.
pub fn patch(workspace: &impl orbit_host::WorkspaceRead, kind: Kind, transition: Value) -> Value {
    match kind {
        Kind::Slide => json!({"slideTransition": transition}),
        Kind::Media => layer_patch(workspace, &["background"], transition),
        Kind::Props => layer_patch(workspace, &["props"], transition),
        Kind::Messages => layer_patch(workspace, &["messages"], transition),
    }
}

fn layer_patch(
    workspace: &impl orbit_host::WorkspaceRead,
    keys: &[&str],
    transition: Value,
) -> Value {
    let mut layers: Map<String, Value> = workspace["layerTransitions"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    for key in keys {
        if transition.is_null() {
            layers.remove(*key);
        } else {
            layers.insert((*key).into(), transition.clone());
        }
    }
    json!({"layerTransitions": layers})
}

/// One effect of the host's transition library.
struct Effect {
    id: String,
    name: SharedString,
    category: SharedString,
    direction: Option<String>,
}

/// The recently picked effect ids of a workspace, newest first.
pub fn recents(workspace: &impl orbit_host::WorkspaceRead) -> Vec<String> {
    workspace["recentTransitionEffectIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect()
}

/// The transition that makes `effect` the default at `seconds`; a cut is `Null`.
fn effect_transition(effect: &Effect, seconds: f64) -> Value {
    if effect.id.eq_ignore_ascii_case(CUT_ID) {
        return Value::Null;
    }
    let mut next = json!({"effectId": effect.id, "durationSeconds": seconds});
    if let Some(direction) = &effect.direction {
        next["direction"] = json!(direction);
    }
    next
}

/// Set on an instance that edits a build of a slide object, where no transition means no build.
#[derive(Clone)]
struct Build {
    label: String,
    text: bool,
    disabled: bool,
}

pub(crate) type InspectorChange = std::rc::Rc<dyn Fn(Value, &mut App)>;

pub struct TransitionDefaults {
    kind: Kind,
    /// Set on the presentation header's instance: the presentation whose own transition this edits, where no
    /// transition means the global default. The footer's instances leave it `None`.
    pub item_id: Option<String>,
    pub slide_id: Option<String>,
    slide_ids: Vec<String>,
    prop_id: Option<String>,
    media_id: Option<String>,
    media_value: Value,
    build: Option<Build>,
    pub inspector: bool,
    pub preview: Option<Value>,
    preview_workspace: Option<String>,

    pub on_change: Option<InspectorChange>,
    runtime: Runtime,
    duration: Entity<SliderState>,
    /// Every library transition, in library order.
    effects: Vec<Effect>,
    picker: picker::Picker,
    _subscriptions: Vec<Subscription>,
}

fn seconds_of(slider: &Entity<SliderState>, cx: &App) -> f64 {
    (f64::from(slider.read(cx).value().end()) * 10.).round() / 10.
}

impl TransitionDefaults {
    pub fn new(kind: Kind, runtime: Runtime, cx: &mut Context<Self>) -> Self {
        let duration = range_state(0., SLIDER_SECONDS as f32, 0.1, LIBRARY_DURATION, cx);
        let duration_events = cx.subscribe(&duration, |this, slider, event: &SliderEvent, cx| {
            let seconds = seconds_of(&slider, cx);
            match event {
                SliderEvent::Change(_) => {
                    let mut next = this.transition(cx);
                    if mode(&next) != Mode::Cut {
                        next["durationSeconds"] = json!(seconds);
                        this.preview_workspace =
                            Some(this.runtime.content.read(cx).workspace_path.clone());
                        this.preview = Some(next);
                        cx.notify();
                    }
                }
                SliderEvent::Release(_) => this.save_duration(seconds, cx),
            }
        });
        let observe_duration = cx.observe(&duration, |_, _, cx| cx.notify());
        let observe_content = cx.observe(&runtime.content, |_, _, cx| cx.notify());
        let host = runtime.host.clone();
        cx.spawn(async move |this, cx| {
            let catalog = cx
                .background_spawn(async move { host.invoke("getTransitionCatalog", vec![]) })
                .await;
            let _ = this.update(cx, |this, cx| match catalog {
                Ok(catalog) => {
                    let text = this.build.as_ref().is_some_and(|build| build.text);
                    this.effects = catalog
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|entry| text || entry["textOnly"] != true)
                        .filter_map(|entry| {
                            Some(Effect {
                                id: entry["id"].as_str()?.to_string(),
                                name: entry["name"].as_str()?.to_string().into(),
                                category: entry["category"].as_str()?.to_string().into(),
                                direction: entry["defaultDirection"].as_str().map(str::to_string),
                            })
                        })
                        .collect();
                    if this.picker.open {
                        this.start_thumbs(cx);
                    }
                    cx.notify();
                }
                Err(error) => crate::cues::actions::error(&this.runtime, cx, error),
            });
        })
        .detach();
        Self {
            kind,
            item_id: None,
            slide_id: None,
            slide_ids: Vec::new(),
            prop_id: None,
            media_id: None,
            media_value: Value::Null,
            build: None,
            inspector: false,
            preview: None,
            preview_workspace: None,

            on_change: None,
            picker: picker::Picker::new(cx),
            runtime,
            duration,
            effects: Vec::new(),
            _subscriptions: vec![duration_events, observe_duration, observe_content],
        }
    }

    pub fn for_media(
        runtime: Runtime,
        id: String,
        on_change: InspectorChange,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut picker = Self::new(Kind::Media, runtime, cx);
        picker.media_id = Some(id);
        picker.on_change = Some(on_change);
        picker
    }

    pub fn is_for_media(&self, id: &str) -> bool {
        self.media_id.as_deref() == Some(id)
    }

    pub fn sync_media(&mut self, value: &str, cx: &mut Context<Self>) {
        let next = orbit_host::native_transitions::media_transition(value)
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        self.sync_value(next, cx);
    }

    fn sync_value(&mut self, next: Value, cx: &mut Context<Self>) {
        if self.media_value != next {
            self.media_value = next;
            cx.notify();
        }
    }

    pub fn for_build(
        runtime: Runtime,
        id: String,
        label: String,
        text: bool,
        on_change: InspectorChange,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut picker = Self::for_media(runtime, id, on_change, cx);
        picker.build = Some(Build {
            label,
            text,
            disabled: false,
        });
        picker
    }

    pub fn sync_build(&mut self, value: Value, disabled: bool, cx: &mut Context<Self>) {
        if let Some(build) = &mut self.build {
            build.disabled = disabled;
        }
        self.sync_value(value, cx);
    }

    /// The transition being edited: the presentation's own (`Null` is the global default) or the default of this kind.
    fn transition(&self, cx: &App) -> Value {
        if let Some(preview) = self.preview.as_ref().filter(|_| {
            self.preview_workspace
                .as_ref()
                .is_none_or(|path| *path == self.runtime.content.read(cx).workspace_path)
        }) {
            return preview.clone();
        }
        if self.media_id.is_some() {
            return self.media_value.clone();
        }
        if let Some(id) = &self.prop_id {
            return self.runtime.content.read(cx).workspace["props"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|prop| prop["id"] == *id)
                .map_or(Value::Null, |prop| prop["transition"].clone());
        }
        match &self.item_id {
            Some(id) => self
                .runtime
                .content
                .read(cx)
                .items
                .get(id)
                .map_or(Value::Null, |item| match &self.slide_id {
                    Some(id) => item.value["slides"]
                        .as_array()
                        .and_then(|slides| slides.iter().find(|slide| slide["id"] == *id))
                        .map_or(Value::Null, |slide| slide["transition"].clone()),
                    None => item.value["transition"].clone(),
                }),
            None => current(&self.runtime.content.read(cx).workspace, self.kind),
        }
    }

    /// Saves `transition` (`Null` for a cut) as the default of this kind, or as the presentation's own transition
    /// (`Null` removes it).
    pub fn save(&mut self, transition: Value, cx: &mut Context<Self>) {
        self.preview = None;
        self.preview_workspace = None;
        if let Some(on_change) = self.on_change.clone() {
            self.preview =
                (self.prop_id.is_none() && self.media_id.is_none()).then(|| transition.clone());
            if self.media_id.is_some() {
                self.media_value = transition.clone();
            }
            on_change(transition, cx);
            cx.notify();
            return;
        }
        if let Some(id) = self.item_id.clone() {
            let slide_ids = self.slide_ids.clone();
            let mut operation = json!({"type":"setTransition","transition":transition});
            match slide_ids.as_slice() {
                [] => {}
                [id] => operation["slideId"] = json!(id),
                _ => operation["slideIds"] = json!(slide_ids),
            }
            let mutation = json!({"type":"mutateItem","itemId":id,"operation":operation});
            self.runtime
                .save_mutation(cx, crate::state::runtime::Kind::Library, mutation)
                .detach();
            return;
        }
        let patch = patch(
            &self.runtime.content.read(cx).workspace,
            self.kind,
            transition,
        );
        self.save_patch(patch, cx);
    }

    pub fn open_slide(
        &mut self,
        item: String,
        slide: String,
        slide_ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.item_id = Some(item);
        self.slide_id = Some(slide);
        self.slide_ids = slide_ids;
        if let Some(seconds) = self.transition(cx)["durationSeconds"].as_f64() {
            self.duration.update(cx, |slider, cx| {
                slider.set_value(seconds as f32, window, cx)
            });
        }
        self.open_picker(window, cx);
    }

    pub fn edit_prop(
        &mut self,
        id: String,
        on_change: InspectorChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prop_id = Some(id);
        self.on_change = Some(on_change);
        self.open_picker(window, cx);
    }

    fn has_override(&self) -> bool {
        self.item_id.is_some() || self.prop_id.is_some() || self.media_id.is_some()
    }

    fn save_patch(&mut self, patch: Value, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        if let Err(error) =
            crate::automation::save::save_content(&runtime, patch, cx, |this, result, cx| {
                if let Err(error) = result {
                    crate::cues::actions::error(&this.runtime, cx, error);
                }
            })
        {
            crate::cues::actions::error(&self.runtime, cx, error);
        }
    }

    fn duration_controls(
        &mut self,
        transition: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [gpui::AnyElement; 2] {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let label = t.t("transition.picker.duration");
        let input = self.duration_input(window, cx);
        // The slider ends at five seconds, but imported durations can be longer.
        let seconds = transition["durationSeconds"]
            .as_f64()
            .unwrap_or_else(|| seconds_of(&self.duration, cx));
        if !input.focus_handle(cx).is_focused(window) {
            let value = format!("{seconds:.1}");
            if input.read(cx).value().as_ref() != value {
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            }
        }
        let owner = cx.weak_entity();
        [
            orbit_ui::controls::Field::new(
                label.clone(),
                div()
                    .flex()
                    .items_center()
                    .gap(theme.metrics.space_xs)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .debug_selector(|| "media-transition-duration".into())
                            .child(RangeInput::new(&self.duration).label(label)),
                    )
                    .child(
                        div().w(theme.metrics.control_height * 2.).child(
                            orbit_ui::controls::NumberInput::new(
                                "media-transition-seconds",
                                &input,
                            )
                            .label(t.t("transition.picker.durationValue"))
                            .range(
                                0.,
                                if self.build.is_some() {
                                    10.
                                } else {
                                    SLIDER_SECONDS
                                },
                            )
                            .step(0.1)
                            .stepper()
                            .on_step(move |value, window, cx| {
                                let _ = owner
                                    .update(cx, |this, cx| this.set_duration(value, window, cx));
                            }),
                        ),
                    ),
            )
            .inline()
            .into_any_element(),
            ActionButton::new(
                "media-transition-duration-reset",
                t.t("transition.picker.reset"),
            )
            .compact()
            .variant(ButtonVariant::Ghost)
            .disabled((seconds - LIBRARY_DURATION_SECONDS).abs() < 0.05)
            .on_click(cx.listener(|this, _, window, cx| {
                this.set_duration(LIBRARY_DURATION_SECONDS, window, cx)
            }))
            .into_any_element(),
        ]
    }

    /// The transition of an object build: its preview, name and duration, or only a button that adds one.
    fn build_panel(
        &mut self,
        build: &Build,
        transition: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let active = mode(transition);
        let missing = transition.is_null();
        let button = ActionButton::new(
            "build-transition",
            t.t(if missing {
                "theme.inspector.addBuild"
            } else {
                "build.change"
            }),
        )
        .compact()
        .disabled(build.disabled)
        .on_click(cx.listener(|this, _, window, cx| this.toggle_picker(window, cx)));
        let owner = cx.weak_entity();
        let mut popover =
            Popover::new("build-transition-picker", button).on_dismiss(move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| this.close_picker(cx));
            });
        if self.picker.open {
            popover = popover.content(self.picker_panel(active, window, cx));
        }
        let header = div()
            .flex()
            .items_center()
            .gap(theme.metrics.space_xs)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(build.label.clone()),
            );
        if missing {
            return header.child(popover).into_any_element();
        }
        self.start_thumbs(cx);
        let effect = transition["effectId"].as_str().unwrap_or(CUT_ID);
        let name = if active == Mode::Cut {
            t.t("transition.default.cut").into()
        } else {
            self.effects
                .iter()
                .find(|known| known.id.eq_ignore_ascii_case(effect))
                .map_or_else(|| effect.to_owned().into(), |known| known.name.clone())
        };
        let starred = self.runtime.content.read(cx).workspace["transitionPresets"]
            .as_array()
            .is_some_and(|presets| {
                presets
                    .iter()
                    .any(|preset| preset["transition"] == *transition)
            });
        let image = self.picker.thumbs.get(&effect.to_uppercase()).cloned();
        let (favorite, favorite_name) = (transition.clone(), name.clone());
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(theme.metrics.space_xs)
            .child(
                header
                    .child(
                        IconButton::new(
                            "build-transition-favorite",
                            "star",
                            t.t(if starred {
                                "transition.picker.removeFavorite"
                            } else {
                                "transition.picker.addFavorite"
                            }),
                        )
                        .selected(starred)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_favorite(favorite.clone(), &favorite_name, cx)
                        })),
                    )
                    .child(
                        IconButton::new("build-transition-remove", "trash", t.t("common.remove"))
                            .disabled(build.disabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_picker(cx);
                                this.save(Value::Null, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.metrics.space_sm)
                    .child(
                        div()
                            .w_1_2()
                            .flex_none()
                            .aspect_ratio(16. / 9.)
                            .bg(theme.colors.preview_matte_bg)
                            .children(image.map(|image| {
                                gpui::img(image)
                                    .size_full()
                                    .object_fit(gpui::ObjectFit::Contain)
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .flex_col()
                            .gap(theme.metrics.space_xs)
                            .child(div().truncate().child(name))
                            .child(popover),
                    ),
            );
        if shows_duration(active) {
            panel = panel.children(self.duration_controls(transition, window, cx));
        }
        panel.into_any_element()
    }

    /// Saves a new duration for the current default; a cut has none, so the value only waits for the next pick.
    fn save_duration(&mut self, seconds: f64, cx: &mut Context<Self>) {
        let mut next = self.transition(cx);
        if mode(&next) != Mode::Cut {
            next["durationSeconds"] = json!(seconds);
            self.save(next, cx);
        }
    }
}

impl Render for TransitionDefaults {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let transition = self.transition(cx);
        let active = mode(&transition);
        if let Some(stored) = transition["durationSeconds"]
            .as_f64()
            .filter(|_| active != Mode::Cut)
            .map(|stored| stored.min(SLIDER_SECONDS))
        {
            if (stored - seconds_of(&self.duration, cx)).abs() > 0.05 {
                self.duration
                    .update(cx, |slider, cx| slider.set_value(stored as f32, window, cx));
            }
        }
        if self.prop_id.is_some() || self.slide_id.is_some() && !self.inspector {
            return self.picker_panel(active, window, cx).into_any_element();
        }
        if let Some(build) = self.build.clone() {
            return self.build_panel(&build, &transition, window, cx);
        }
        if self.media_id.is_some() {
            let effect = transition["effectId"].as_str().unwrap_or_default();
            let label = if transition.is_null() {
                t.t("transition.presentation.defaultShort")
            } else if active == Mode::Cut {
                t.t("transition.default.cut")
            } else {
                self.effects
                    .iter()
                    .find(|known| known.id.eq_ignore_ascii_case(effect))
                    .map_or_else(|| effect.to_owned(), |effect| effect.name.to_string())
            };
            let button = ActionButton::new("media-inspector-transition", label)
                .compact()
                .variant(ButtonVariant::Soft)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_picker(window, cx)));
            let owner = cx.weak_entity();
            let mut popover = Popover::new("media-inspector-transition-picker", button).on_dismiss(
                move |_, _, cx| {
                    let _ = owner.update(cx, |this, cx| this.close_picker(cx));
                },
            );
            if self.picker.open {
                popover = popover.content(self.picker_panel(active, window, cx));
            }
            let mut controls = div().flex().flex_col().gap(theme.metrics.space_sm).child(
                orbit_ui::controls::Field::new(t.t("transition.title"), popover)
                    .inline()
                    .label_width(theme.metrics.space_lg * 6.),
            );
            if !transition.is_null() {
                self.start_thumbs(cx);
                if let Some(image) = self.picker.thumbs.get(effect) {
                    controls = controls.child(
                        gpui::img(image.clone())
                            .w_full()
                            .aspect_ratio(16. / 9.)
                            .object_fit(gpui::ObjectFit::Contain),
                    );
                }
                if shows_duration(active) && !self.picker.open {
                    controls = controls.children(self.duration_controls(&transition, window, cx));
                }
                controls = controls.child(
                    orbit_ui::controls::IconButton::new(
                        "media-transition-clear",
                        "trash",
                        t.t("transition.presentation.default"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.save(Value::Null, cx))),
                );
            }
            return controls.into_any_element();
        }
        let id = match (&self.item_id, self.kind) {
            (Some(_), _) => "item",
            (None, Kind::Slide) => "slide",
            (None, Kind::Media) => "media",
            (None, Kind::Props) => "props",
            (None, Kind::Messages) => "messages",
        };
        let owner = cx.weak_entity();
        let seconds = seconds_of(&self.duration, cx);
        let segmented = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme.metrics.space_xs)
            .child(
                div()
                    .flex_none()
                    .debug_selector(move || format!("transition-mode-{id}"))
                    .child(
                        SegmentedControl::new(
                            format!("transition-default-{id}"),
                            t.t("transition.default.label"),
                            vec![
                                SegmentedOption::icon(
                                    Mode::Cut,
                                    "columns-2",
                                    t.t("transition.default.cut"),
                                ),
                                SegmentedOption::icon(
                                    Mode::Fade,
                                    "square-half",
                                    t.t("transition.default.fade"),
                                ),
                                SegmentedOption::icon(
                                    Mode::Other,
                                    "transition-right",
                                    t.t("transition.default.other"),
                                ),
                            ],
                            active,
                        )
                        .on_change({
                            let owner = owner.clone();
                            move |mode, window, cx| {
                                owner
                                    .update(cx, |this, cx| match mode {
                                        Mode::Other => this.toggle_picker(window, cx),
                                        Mode::Cut => {
                                            this.close_picker(cx);
                                            this.save(Value::Null, cx);
                                        }
                                        Mode::Fade => {
                                            this.close_picker(cx);
                                            let seconds = seconds_of(&this.duration, cx);
                                            this.save(fade(seconds), cx);
                                        }
                                    })
                                    .ok();
                            }
                        }),
                    ),
            )
            .when(shows_duration(active), |this| {
                this.child(
                    div()
                        .debug_selector(|| "transition-duration-slider".to_string())
                        .flex_none()
                        .w(theme.metrics.control_height * 2.)
                        .child(
                            RangeInput::new(&self.duration)
                                .label(t.t("transition.default.duration")),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .min_w(theme.metrics.space_lg * 2.)
                        .text_size(theme.metrics.font_sm)
                        .text_color(theme.colors.text_muted)
                        .child(format!("{seconds:.1}s")),
                )
            });
        let controls = if self.item_id.is_some() {
            let inherited = transition.is_null();
            let effect = transition["effectId"].as_str().unwrap_or_default();
            let label = if inherited {
                t.t("transition.presentation.defaultShort")
            } else if active == Mode::Cut {
                t.t("transition.default.cut")
            } else {
                self.effects
                    .iter()
                    .find(|known| known.id.eq_ignore_ascii_case(effect))
                    .map_or_else(|| effect.to_string(), |known| known.name.to_string())
            };
            let button = ActionButton::new(
                "cue-transition",
                if self.inspector {
                    t.t("gpui.editor.chooseTransition")
                } else {
                    label.clone()
                },
            )
            .icon("transition-right")
            .variant(ButtonVariant::Ghost)
            .compact()
            .selected(!inherited)
            .on_click({
                let owner = owner.clone();
                move |_, window, cx| {
                    owner
                        .update(cx, |this, cx| this.toggle_picker(window, cx))
                        .ok();
                }
            });
            if self.inspector {
                let controls = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(theme.metrics.space_xs)
                    .when(self.slide_id.is_some(), |this| this.child(label))
                    .child(button);
                if self.slide_id.is_some() {
                    let image = self
                        .picker
                        .frames
                        .get(effect)
                        .and_then(|frames| frames.get(frames.len() / 2))
                        .cloned();
                    div()
                        .flex()
                        .w_full()
                        .gap(theme.metrics.space_sm)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .aspect_ratio(16. / 9.)
                                .bg(theme.colors.preview_matte_bg)
                                .children(image.map(|image| {
                                    gpui::img(image)
                                        .w_full()
                                        .object_fit(gpui::ObjectFit::Contain)
                                })),
                        )
                        .child(controls)
                        .into_any_element()
                } else {
                    controls.into_any_element()
                }
            } else {
                button.into_any_element()
            }
        } else if self.kind == Kind::Props {
            orbit_ui::controls::IconButton::new(
                "props-transition",
                "transition-right",
                t.t("transition.picker.title"),
            )
            .selected(active != Mode::Cut)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_picker(window, cx)))
            .into_any_element()
        } else if self.kind == Kind::Messages {
            ActionButton::new("message-transition", t.t("transition.picker.title"))
                .variant(ButtonVariant::Ghost)
                .compact()
                .icon("transition-right")
                .selected(active != Mode::Cut)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_picker(window, cx)))
                .into_any_element()
        } else {
            segmented.into_any_element()
        };
        let mut popover = Popover::new(format!("transition-popover-{id}"), controls)
            .anchor(if self.item_id.is_some() {
                Anchor::TopLeft
            } else {
                Anchor::BottomLeft
            })
            .on_dismiss(move |_, _, cx| {
                owner.update(cx, |this, cx| this.close_picker(cx)).ok();
            });
        if self.picker.open {
            popover = popover.content(self.picker_panel(active, window, cx));
        }
        div()
            .debug_selector(move || format!("transition-controls-{id}"))
            .flex_none()
            .when(self.inspector, |this| this.w_full())
            .child(popover)
            .into_any_element()
    }
}
