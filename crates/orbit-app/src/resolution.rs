use crate::{
    output::view::{screen_size_for_displays, screens},
    settings::persist,
    state::runtime::Runtime,
};
use gpui::{div, prelude::*, App, AppContext, Context, Entity, Focusable, Window};
use orbit_ui::{
    controls::{
        input_state, ActionButton, ButtonVariant, Dialog, Field, InputEvent, InputState,
        NumberInput, Select, SelectOption,
    },
    Translator,
};

pub type Size = (u32, u32);
pub const COMMON: [Size; 4] = [(1920, 1080), (1280, 720), (1024, 768), (800, 600)];
pub const CUSTOM: Size = (0, 0);
/// The size follows from the content; offered by pickers that pass a label for it.
pub const AUTOMATIC: Size = (0, 3);

pub fn label((width, height): Size) -> String {
    format!("{width} × {height}")
}

pub fn parse(value: &str) -> Option<Size> {
    let (width, height) = value.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

pub fn key((width, height): Size) -> String {
    format!("{width}x{height}")
}

pub fn configured(runtime: &Runtime, cx: &App) -> Vec<(Size, String)> {
    let displays = &runtime.output.read(cx).displays;
    let settings = persist::shown(runtime, cx);
    let configs = &settings["screenConfig"];
    screens(&settings)
        .into_iter()
        .map(|(id, config)| {
            let frame = |config| {
                let frame = screen_size_for_displays(config, displays);
                (frame.width, frame.height)
            };
            let view = &config["canvasView"];
            let size = if view["region"].is_object() {
                frame(&view["region"])
            } else {
                let (source_id, source) = view["sourceScreenId"]
                    .as_str()
                    .and_then(|source| configs.get(source).map(|config| (source, config)))
                    .unwrap_or((&id, &config));
                if source["canvasSize"].is_null() && source["outputLayout"].is_object() {
                    orbit_host::output_layout::OutputLayout::from_screen(source_id, source)
                        .and_then(|layout| layout.canvas())
                        .map_or_else(
                            |_| frame(source),
                            |size| (size.width as u32, size.height as u32),
                        )
                } else {
                    frame(source)
                }
            };
            let name = config["label"]
                .as_str()
                .filter(|name| !name.is_empty())
                .unwrap_or(&id);
            (size, format!("{name}: {}", label(size)))
        })
        .collect()
}

pub fn select(
    id: impl Into<gpui::ElementId>,
    current: Option<Size>,
    runtime: &Runtime,
    cx: &App,
) -> Select<Size> {
    select_with(id, current, runtime, cx, None, &[], |_| true)
}

pub fn select_with(
    id: impl Into<gpui::ElementId>,
    current: Option<Size>,
    runtime: &Runtime,
    cx: &App,
    automatic: Option<String>,
    extra: &[Size],
    supported: impl Fn(Size) -> bool,
) -> Select<Size> {
    let t = cx.global::<Translator>();
    let screens = configured(runtime, cx);
    let mut options: Vec<_> = automatic
        .map(|name| SelectOption::new(AUTOMATIC, name))
        .into_iter()
        .collect();
    if !screens.is_empty() {
        options.push(SelectOption::new((0, 1), t.t("resolution.screens")).disabled(true));
        options.extend(
            screens
                .into_iter()
                .map(|(size, name)| SelectOption::new(size, name).disabled(!supported(size))),
        );
    }
    options.push(SelectOption::new((0, 2), t.t("resolution.common")).disabled(true));
    options.extend(
        COMMON
            .into_iter()
            .chain(extra.iter().copied())
            .map(|size| SelectOption::new(size, label(size)).disabled(!supported(size))),
    );
    let selected = current.filter(|size| options.iter().any(|option| option.value == *size));
    options.push(SelectOption::new(CUSTOM, t.t("screenTargets.customSize")));
    Select::new(id, options, selected.or(current.map(|_| CUSTOM)))
        .value_label(current.filter(|size| *size != AUTOMATIC).map(label))
        .label(t.t("theme.size"))
        .compact()
}

type Done = std::rc::Rc<dyn Fn(Option<Size>, &mut App)>;

pub struct SizeDialog {
    width: Entity<InputState>,
    height: Entity<InputState>,
    invalid: bool,
    invalid_key: &'static str,
    supports: fn(Size) -> bool,
    done: Done,
}

impl SizeDialog {
    pub fn new(
        size: Size,
        window: &mut Window,
        cx: &mut App,
        done: impl Fn(Option<Size>, &mut App) + 'static,
    ) -> Entity<Self> {
        Self::new_validated(size, window, cx, |_| true, "resolution.invalid", done)
    }

    pub fn new_validated(
        size: Size,
        window: &mut Window,
        cx: &mut App,
        supports: fn(Size) -> bool,
        invalid_key: &'static str,
        done: impl Fn(Option<Size>, &mut App) + 'static,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let input = |value: u32, window: &mut Window, cx: &mut Context<Self>| {
                let input = input_state(value.to_string(), window, cx);
                cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.submit(cx);
                    }
                })
                .detach();
                input
            };
            Self {
                width: input(size.0, window, cx),
                height: input(size.1, window, cx),
                invalid: false,
                invalid_key,
                supports,
                done: std::rc::Rc::new(done),
            }
        })
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let dimension = |input: &Entity<InputState>| {
            input
                .read(cx)
                .value()
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=16384).contains(n))
        };
        if let Some(size) = dimension(&self.width)
            .zip(dimension(&self.height))
            .filter(|size| (self.supports)(*size))
        {
            (self.done)(Some(size), cx);
        } else {
            self.invalid = true;
            cx.notify();
        }
    }
}

impl Render for SizeDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Translator>();
        let done = self.done.clone();
        let cancel = done.clone();
        let input = |key: &'static str, state: &Entity<InputState>| {
            let label = t.t(key);
            Field::new(
                label.clone(),
                div()
                    .debug_selector(move || format!("resolution-input-{key}"))
                    .child(
                        NumberInput::new(key, state)
                            .label(label)
                            .range(1., 16384.)
                            .step(1.)
                            .stepper(),
                    ),
            )
        };
        Dialog::new(
            "custom-resolution",
            t.t("screenTargets.customSize"),
            t.t("common.close"),
            move |_, _, cx| done(None, cx),
        )
        .initial_focus(self.width.read(cx).focus_handle(cx))
        .close_on_enter(false)
        .child(input("capture.width", &self.width))
        .child(input("capture.height", &self.height))
        .when(self.invalid, |dialog| dialog.child(t.t(self.invalid_key)))
        .footer(
            ActionButton::new("custom-resolution-cancel", t.t("common.cancel"))
                .on_click(move |_, _, cx| cancel(None, cx)),
        )
        .footer(
            ActionButton::new("custom-resolution-apply", t.t("common.done"))
                .variant(ButtonVariant::Primary)
                .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
        )
    }
}
