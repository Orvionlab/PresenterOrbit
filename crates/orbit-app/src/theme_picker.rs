//! The theme picker popover: recently picked theme layouts above a grid of every theme. Each thumbnail is a native
//! still of one theme slide; moving the pointer across it scrubs through the theme's slides, and a click assigns
//! the slide on show. Port of `src/renderer/react/ui/ThemePicker.tsx`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, relative, App, Bounds, Context, Entity, FocusHandle, KeyDownEvent,
    MouseMoveEvent, Pixels, Render, Role, ScrollHandle, SharedString, Window,
};
use orbit_ui::controls::{
    ActionButton, ButtonVariant, Dialog, NativeButton, Popover, Scrollbar, ToolButton,
};
use orbit_ui::{ActiveTheme, FrameSize, Translator};

use crate::collections::model::Theme;
use crate::state::runtime::Runtime;
use crate::state::slices::Content;
use serde_json::{json, Value};

pub const COLUMNS: usize = 3;
const WIDTH: Pixels = px(396.);
const MAX_HEIGHT: Pixels = px(460.);
/// Every thumbnail frame has this shape; a theme slide with another ratio is fitted inside it.
pub const THUMB_RATIO: f32 = 16. / 9.;

/// Centers `content` at `aspect` in a [`THUMB_RATIO`] frame and leaves the rest of the frame empty.
pub fn fit_thumbnail(aspect: f32, content: gpui::Div) -> gpui::Div {
    let ratio = aspect / THUMB_RATIO;
    div()
        .absolute()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            content
                .relative()
                .flex_none()
                .w(relative(ratio.min(1.)))
                .h(relative(ratio.recip().min(1.))),
        )
}

/// The slide under the pointer: `offset` across a thumbnail `width` wide, in `count` equal bands.
pub fn scrub_index(offset: f32, width: f32, count: usize) -> usize {
    if count == 0 || width <= 0. {
        return 0;
    }
    let fraction = (offset / width).clamp(0., 1.);
    ((fraction * count as f32) as usize).min(count - 1)
}

/// The theme layout assignments (`theme::slide`) that still exist, in the order given.
pub fn known_recents(recents: &[String], themes: &[Theme]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    recents
        .iter()
        .filter_map(|assignment| Some((position(themes, assignment)?.0, assignment)))
        .filter(|(theme, _)| seen.insert(*theme))
        .take(COLUMNS)
        .map(|(_, assignment)| assignment.clone())
        .collect()
}

fn recents(workspace: &impl orbit_host::WorkspaceRead, themes: &[Theme]) -> Vec<String> {
    let ids = workspace["recentPresentationThemeIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    known_recents(&ids, themes)
}

pub fn default_message_assignment(
    workspace: &impl orbit_host::WorkspaceRead,
    themes: &[Theme],
) -> String {
    let assignment_for = |theme: &Theme| {
        theme
            .slides
            .first()
            .map(|(slide, _)| format!("{}::{slide}", theme.id))
    };
    workspace["recentPresentationThemeIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str()?.split_once("::").map(|(theme, _)| theme))
        .find_map(|id| {
            themes
                .iter()
                .find(|theme| theme.id == id)
                .and_then(assignment_for)
        })
        .or_else(|| themes.iter().find_map(assignment_for))
        .unwrap_or_default()
}

/// Compose the picker assignment for records that persist theme and layout as separate fields.
pub fn assignment(themes: &[Theme], theme: &str, slide: Option<&str>) -> String {
    if theme.is_empty() {
        return String::new();
    }
    let slide = slide.or_else(|| {
        themes
            .iter()
            .find(|entry| entry.id == theme)?
            .slides
            .first()
            .map(|(id, _)| id.as_str())
    });
    slide.map_or_else(String::new, |slide| format!("{theme}::{slide}"))
}

/// `(theme index, slide index)` of an assignment.
fn position(themes: &[Theme], assignment: &str) -> Option<(usize, usize)> {
    let (theme_id, slide_id) = assignment.split_once("::")?;
    let theme = themes.iter().position(|theme| theme.id == theme_id)?;
    let slide = themes[theme]
        .slides
        .iter()
        .position(|(id, _)| id == slide_id)?;
    Some((theme, slide))
}

/// Where an arrow key moves the highlighted thumbnail in a grid of `len` thumbnails.
pub fn step_highlight(current: usize, key: &str, len: usize) -> usize {
    let last = len.saturating_sub(1);
    match key {
        "left" => current.saturating_sub(1),
        "right" => (current + 1).min(last),
        "up" => current.saturating_sub(COLUMNS),
        "down" if current + COLUMNS <= last => current + COLUMNS,
        // Down from a short last row ends on the last thumbnail, as a grid does.
        "down" if current / COLUMNS < last / COLUMNS => last,
        _ => current,
    }
}

#[derive(Clone, Copy)]
struct Thumb {
    theme: usize,
    slide: usize,
}

type Pick = Rc<dyn Fn(String, &mut Window, &mut App)>;

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

struct PickerDialog {
    close: Close,
    options: Vec<(String, String)>,
}

type PreviewKey = (String, String);

#[derive(Default)]
pub struct ThemePreviews {
    source: Option<(String, Arc<Value>)>,
    pending: VecDeque<PreviewKey>,
    images: HashMap<PreviewKey, Option<Arc<gpui::RenderImage>>>,
    loading: Option<gpui::Task<()>>,
}

impl ThemePreviews {
    pub fn new(content: &Entity<Content>, cx: &mut Context<Self>) -> Self {
        cx.observe(content, |this, content, cx| {
            let content = content.read(cx);
            this.refresh(
                content.workspace_path.clone(),
                content.workspace.shared("themes"),
                cx,
            );
        })
        .detach();
        cx.on_release(|this, cx| {
            for image in this.images.drain().filter_map(|(_, image)| image) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self::default()
    }

    fn refresh(
        &mut self,
        workspace_path: String,
        themes: Option<Arc<Value>>,
        cx: &mut Context<Self>,
    ) {
        if let (Some((path, known)), Some(themes)) = (&self.source, &themes) {
            if *path == workspace_path && Arc::ptr_eq(known, themes) {
                return;
            }
        }
        self.loading = None;
        self.pending.clear();
        let previous = self.source.take();
        self.source = themes.map(|themes| (workspace_path, themes));
        self.images.retain(|key, image| {
            let Some(image) = image else { return false };
            if let (Some((path, old)), Some((current, new))) = (&previous, &self.source) {
                if path == current && theme_slide(old, key) == theme_slide(new, key) {
                    return true;
                }
            }
            cx.drop_image(image.clone(), None);
            false
        });
        cx.notify();
    }

    fn request(
        &mut self,
        key: PreviewKey,
        cx: &mut Context<Self>,
    ) -> Option<Arc<gpui::RenderImage>> {
        if let Some(image) = self.images.get(&key) {
            return image.clone();
        }
        let (_, themes) = self.source.as_ref()?;
        // Reserve the key until the source changes, including when a still cannot be rendered.
        self.images.insert(key.clone(), None);
        self.pending.push_back(key);
        if self.loading.is_some() {
            return None;
        }
        let themes = themes.clone();
        self.loading = Some(cx.spawn(async move |owner, cx| {
            let mut renderer = orbit_host::native_compositor::StillRenderer::new();
            while let Ok(Some(key)) = owner.update(cx, |this, _| {
                let key = this.pending.pop_front();
                if key.is_none() {
                    this.loading = None;
                }
                key
            }) {
                let image;
                let source = themes.clone();
                let request = key.clone();
                (renderer, image) = cx
                    .background_spawn(async move {
                        let image = theme_slide(&source, &request)
                            .and_then(|slide| theme_still(&mut renderer, slide));
                        (renderer, image)
                    })
                    .await;
                if let Some(image) = image {
                    if owner
                        .update(cx, |this, cx| {
                            this.images.insert(key, Some(image));
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }));
        None
    }
}

fn theme_slide<'a>(themes: &'a Value, (theme, slide): &PreviewKey) -> Option<&'a Value> {
    orbit_host::authoring::reusable_themes(themes).find(|entry| entry["id"] == *theme)?["slides"]
        .as_array()?
        .iter()
        .find(|entry| entry["id"] == *slide)
}

fn theme_still(
    renderer: &mut orbit_host::native_compositor::StillRenderer,
    slide: &Value,
) -> Option<Arc<gpui::RenderImage>> {
    let width = slide["width"]
        .as_f64()
        .filter(|value| value.is_finite() && *value >= 1.)?;
    let height = slide["height"]
        .as_f64()
        .filter(|value| value.is_finite() && *value >= 1.)?;
    let scale = (256. / width).min(144. / height).min(1.);
    let size = FrameSize {
        width: (width * scale).ceil() as u32,
        height: (height * scale).ceil() as u32,
    };
    let frame = renderer
        .slide_over(
            slide,
            &json!({"backgroundCss": "transparent"}),
            size.width as usize,
            size.height as usize,
        )
        .ok()?;
    orbit_ui::bgra_image(size, frame.pixels).ok()
}

pub struct ThemePicker {
    runtime: Runtime,
    id: SharedString,
    value: String,
    disabled: bool,
    open: bool,
    highlighted: usize,
    folder: Option<String>,
    empty_label: Option<String>,
    compact: bool,
    toolbar: bool,
    /// `(thumbnail, slide)` while the pointer scrubs a thumbnail.
    scrub: Option<(usize, usize)>,
    bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    on_pick: Option<Pick>,
    dialog: Option<PickerDialog>,
}

impl ThemePicker {
    pub fn new(runtime: Runtime, id: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        cx.observe(&runtime.theme_previews, |_, _, cx| cx.notify())
            .detach();
        Self {
            runtime,
            id: id.into(),
            value: String::new(),
            disabled: false,
            open: false,
            highlighted: 0,
            folder: None,
            empty_label: None,
            compact: false,
            toolbar: false,
            scrub: None,
            bounds: Rc::default(),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            on_pick: None,
            dialog: None,
        }
    }

    pub fn inline(
        runtime: &Runtime,
        id: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let id = id.into();
        window.use_keyed_state(gpui::ElementId::Name(id.clone()), cx, |_, cx| {
            Self::new(runtime.clone(), id, cx)
        })
    }

    pub fn compact(&mut self) {
        self.compact = true;
    }

    pub fn toolbar(mut self) -> Self {
        self.toolbar = true;
        self
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn allow_empty(&mut self, label: String) {
        self.empty_label = Some(label);
    }

    pub fn dialog(
        runtime: Runtime,
        value: &str,
        options: Vec<(String, String)>,
        close: impl Fn(&mut Window, &mut App) + 'static,
        on_pick: impl Fn(String, &mut Window, &mut App) + 'static,
        cx: &mut App,
    ) -> Entity<Self> {
        let close: Close = Rc::new(close);
        cx.new(|cx| {
            let mut picker = Self::new(runtime, "assign-theme", cx);
            picker.sync(value, false, on_pick);
            picker.highlighted = picker
                .cells(cx)
                .iter()
                .position(|cell| picker.assignment(cell, cx).as_deref() == Some(value))
                .unwrap_or_default();
            picker.dialog = Some(PickerDialog { close, options });
            picker
        })
    }

    fn choose(&mut self, assignment: String, window: &mut Window, cx: &mut Context<Self>) {
        if !assignment.is_empty()
            && position(&self.runtime.content.read(cx).themes, &assignment).is_some()
        {
            let content = self.runtime.content.read(cx);
            let previous = recents(&content.workspace, &content.themes);
            let mut recent = vec![assignment.clone()];
            recent.extend(previous.iter().cloned());
            let recent = known_recents(&recent, &content.themes);
            if recent != previous {
                let runtime = self.runtime.clone();
                if let Err(error) = crate::automation::save::save_content(
                    &runtime,
                    serde_json::json!({"recentPresentationThemeIds": recent}),
                    cx,
                    |picker, result, cx| {
                        if let Err(error) = result {
                            crate::cues::actions::error(&picker.runtime, cx, error);
                        }
                    },
                ) {
                    crate::cues::actions::error(&runtime, cx, error);
                }
            }
        }
        if let Some(dialog) = &self.dialog {
            (dialog.close)(window, cx);
        } else {
            self.set_open(false, window, cx);
        }
        if let Some(on_pick) = self.on_pick.clone() {
            on_pick(assignment, window, cx);
        }
    }

    pub fn sync(
        &mut self,
        value: &str,
        disabled: bool,
        on_pick: impl Fn(String, &mut Window, &mut App) + 'static,
    ) {
        self.value = value.to_string();
        self.disabled = disabled;
        self.on_pick = Some(Rc::new(on_pick));
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        self.folder = None;
        self.scrub = None;
        self.bounds.borrow_mut().clear();
        if open {
            let cells = self.cells(cx);
            self.highlighted = cells
                .iter()
                .position(|cell| self.assignment(cell, cx).as_deref() == Some(&self.value))
                .unwrap_or_default();
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Recently picked layouts first, then every theme with slides.
    fn cells(&self, cx: &App) -> Vec<Thumb> {
        let content = self.runtime.content.read(cx);
        if let Some(folder) = &self.folder {
            return content
                .themes
                .iter()
                .enumerate()
                .find(|(_, theme)| theme.id == *folder)
                .map_or_else(Vec::new, |(theme, entry)| {
                    (0..entry.slides.len())
                        .map(|slide| Thumb { theme, slide })
                        .collect()
                });
        }
        let mut cells: Vec<Thumb> = recents(&content.workspace, &content.themes)
            .iter()
            .filter_map(|assignment| position(&content.themes, assignment))
            .map(|(theme, slide)| Thumb { theme, slide })
            .collect();
        let current = position(&content.themes, &self.value);
        cells.extend(
            content
                .themes
                .iter()
                .enumerate()
                .filter(|(_, theme)| !theme.slides.is_empty())
                .map(|(index, _)| Thumb {
                    theme: index,
                    slide: current
                        .filter(|(theme, _)| *theme == index)
                        .map_or(0, |(_, slide)| slide),
                }),
        );
        cells
    }

    fn recent_count(&self, cx: &App) -> usize {
        let content = self.runtime.content.read(cx);
        if self.folder.is_some() {
            0
        } else {
            recents(&content.workspace, &content.themes).len()
        }
    }

    /// The slide a thumbnail shows: the scrubbed one, otherwise its own.
    fn shown(&self, index: usize, cell: &Thumb) -> usize {
        match self.scrub {
            Some((scrubbed, slide)) if scrubbed == index => slide,
            _ => cell.slide,
        }
    }

    fn assignment(&self, cell: &Thumb, cx: &App) -> Option<String> {
        let content = self.runtime.content.read(cx);
        let theme = content.themes.get(cell.theme)?;
        let (slide, _) = theme.slides.get(cell.slide)?;
        Some(format!("{}::{slide}", theme.id))
    }

    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let cells = self.cells(cx);
        let Some(cell) = cells.get(index) else {
            return;
        };
        let shown = Thumb {
            slide: self.shown(index, cell),
            ..*cell
        };
        let Some(assignment) = self.assignment(&shown, cx) else {
            return;
        };
        if self.folder.is_none() {
            let content = self.runtime.content.read(cx);
            self.folder = Some(content.themes[cell.theme].id.clone());
            self.highlighted = shown.slide;
            self.scrub = None;
            self.scroll.set_offset(gpui::Point::default());
            self.focus.focus(window, cx);
            cx.notify();
        } else {
            self.choose(assignment, window, cx);
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.folder = None;
        self.highlighted = 0;
        self.scrub = None;
        self.scroll.set_offset(gpui::Point::default());
        cx.notify();
    }

    fn preview(&self, theme: &Theme, slide: usize, cx: &mut App) -> Option<gpui::Div> {
        let (slide_id, _) = theme.slides.get(slide)?;
        let key = (theme.id.clone(), slide_id.clone());
        let image = self
            .runtime
            .theme_previews
            .update(cx, |previews, cx| previews.request(key, cx))?;
        let pixels = image.size(0);
        let ratio = pixels.width.0 as f32 / pixels.height.0 as f32;
        let transparency = format!("theme-{}-{slide_id}", theme.id);
        Some(
            fit_thumbnail(
                ratio,
                div()
                    .child(crate::media::transparency_background(&transparency, cx))
                    .child(gpui::img(image).absolute().inset_0().size_full()),
            )
            .debug_selector(|| "theme-still-ready".into()),
        )
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let cells = self.cells(cx);
        let key = event.keystroke.key.as_str();
        match key {
            "escape" if self.folder.is_some() => self.back(cx),
            "escape" if self.dialog.is_none() => self.set_open(false, window, cx),
            "enter" => self.pick(self.highlighted, window, cx),
            "left" | "right" if self.folder.is_none() && event.keystroke.modifiers.shift => {
                let Some(cell) = cells.get(self.highlighted) else {
                    return;
                };
                let count = self
                    .runtime
                    .content
                    .read(cx)
                    .themes
                    .get(cell.theme)
                    .map_or(0, |theme| theme.slides.len());
                let shown = self.shown(self.highlighted, cell);
                let next = if key == "left" {
                    shown.saturating_sub(1)
                } else {
                    (shown + 1).min(count.saturating_sub(1))
                };
                self.scrub = Some((self.highlighted, next));
            }
            "left" | "right" | "up" | "down" => {
                self.highlighted = step_highlight(self.highlighted, key, cells.len());
                self.scrub = None;
                self.scroll_to_highlighted();
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Scrolls the thumbnail drawn last frame into the viewport.
    fn scroll_to_highlighted(&self) {
        let Some(cell) = self.bounds.borrow().get(&self.highlighted).copied() else {
            return;
        };
        let viewport = self.scroll.bounds();
        let mut offset = self.scroll.offset();
        if cell.top() < viewport.top() {
            offset.y += viewport.top() - cell.top();
        } else if cell.bottom() > viewport.bottom() {
            offset.y -= cell.bottom() - viewport.bottom();
        }
        self.scroll.set_offset(offset);
    }

    fn thumbnail(
        &mut self,
        section: &'static str,
        index: usize,
        cell: Thumb,
        t: Translator,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = *cx.theme();
        let content = self.runtime.content.read(cx);
        let Some(entry) = content.themes.get(cell.theme).cloned() else {
            return div().into_any_element();
        };
        let current = position(&content.themes, &self.value).is_some_and(|(theme, slide)| {
            theme == cell.theme && (self.folder.is_none() || slide == cell.slide)
        });
        let shown = self.shown(index, &cell);
        let count = entry.slides.len();
        let title = if entry.title.is_empty() {
            t.t("cue.untitled")
        } else {
            entry.title.clone()
        };
        let label = t.format(
            "themePicker.slideOf",
            &[
                ("theme", &title),
                ("number", &(shown + 1).to_string()),
                ("count", &count.to_string()),
            ],
        );
        let preview = self.preview(&entry, shown, cx);
        let highlighted = self.highlighted == index;
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let (placed, scrubbed, registry) = (bounds.clone(), bounds, self.bounds.clone());
        div()
            .id(SharedString::from(format!("{}-{section}-{index}", self.id)))
            .debug_selector({
                let id = format!("theme-picker-{section}-{index}");
                move || id.clone()
            })
            .role(Role::Button)
            .aria_label(label)
            .aria_selected(current)
            .w(relative(1. / COLUMNS as f32))
            .flex_none()
            .p(theme.metrics.space_xs)
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if this.folder.is_some() {
                    return;
                }
                let area = scrubbed.get();
                let slide = scrub_index(
                    f32::from(event.position.x - area.origin.x),
                    f32::from(area.size.width),
                    count,
                );
                if this.scrub != Some((index, slide)) || this.highlighted != index {
                    this.scrub = Some((index, slide));
                    this.highlighted = index;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if !hovered && this.scrub.is_some_and(|(scrubbed, _)| scrubbed == index) {
                    this.scrub = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.pick(index, window, cx)))
            .child(
                div()
                    .relative()
                    .w_full()
                    .aspect_ratio(THUMB_RATIO)
                    .overflow_hidden()
                    .rounded(theme.metrics.radius_xs)
                    .border_1()
                    .border_color(if current {
                        theme.colors.selected
                    } else if highlighted {
                        theme.colors.focus_ring
                    } else {
                        theme.colors.border_soft
                    })
                    .child(
                        gpui::canvas(
                            move |area, _, _| {
                                placed.set(area);
                                registry.borrow_mut().insert(index, area);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(preview),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(theme.metrics.space_xs)
                    .pt(theme.metrics.space_2xs)
                    .text_size(theme.metrics.font_sm)
                    .text_color(theme.colors.text)
                    .children(current.then(|| {
                        div()
                            .debug_selector(|| "theme-picker-current".into())
                            .size(px(6.))
                            .flex_none()
                            .rounded_full()
                            .bg(theme.colors.selected)
                    }))
                    .child(div().min_w_0().truncate().child(if self.folder.is_some() {
                        entry.slides[shown].1.clone()
                    } else {
                        title
                    })),
            )
            .into_any_element()
    }

    fn grid(
        &mut self,
        t: Translator,
        height: Option<Pixels>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = *cx.theme();
        let cells = self.cells(cx);
        let recents = self.recent_count(cx);
        let thumbnails = cells
            .iter()
            .enumerate()
            .map(|(index, cell)| {
                let section = if self.folder.is_some() {
                    "slide"
                } else if index < recents {
                    "recent"
                } else {
                    "all"
                };
                (
                    index < recents,
                    self.thumbnail(section, index, *cell, t, cx),
                )
            })
            .collect::<Vec<_>>();
        let (recent, all): (Vec<_>, Vec<_>) =
            thumbnails.into_iter().partition(|(recent, _)| *recent);
        let grid = |items: Vec<(bool, gpui::AnyElement)>| {
            div()
                .flex()
                .flex_wrap()
                .w_full()
                .children(items.into_iter().map(|(_, element)| element))
        };
        let folder_title = self.folder.as_ref().and_then(|id| {
            self.runtime
                .content
                .read(cx)
                .themes
                .iter()
                .find(|entry| entry.id == *id)
                .map(|entry| entry.title.clone())
        });
        let scrolling =
            div()
                .id(SharedString::from(format!("{}-scroll", self.id)))
                .track_focus(&self.focus)
                .key_context("ThemePicker")
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    this.on_key(event, window, cx)
                }))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .pl(theme.metrics.space_xs)
                .pr(theme.metrics.space_md)
                .pb(theme.metrics.space_xs)
                .when(!recent.is_empty(), |this| {
                    this.child(
                        div()
                            .px(theme.metrics.space_xs)
                            .text_size(theme.metrics.font_sm)
                            .text_color(theme.colors.text_muted)
                            .child(t.t("themePicker.recents")),
                    )
                    .child(grid(recent))
                    .child(
                        div()
                            .h(px(1.))
                            .my(theme.metrics.space_xs)
                            .bg(theme.colors.menu_separator),
                    )
                })
                .child(if let Some(title) = folder_title {
                    div()
                        .flex()
                        .items_center()
                        .gap(theme.metrics.space_xs)
                        .child(
                            orbit_ui::controls::IconButton::new(
                                "theme-picker-back",
                                "arrow-left",
                                t.t("themePicker.all"),
                            )
                            .on_click(cx.listener(|picker, _, _, cx| picker.back(cx))),
                        )
                        .child(title)
                } else {
                    div()
                        .px(theme.metrics.space_xs)
                        .text_size(theme.metrics.font_sm)
                        .text_color(theme.colors.text_muted)
                        .child(t.t("themePicker.all"))
                })
                .child(grid(all));
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when_some(height, |grid, height| grid.h(height))
            .child(scrolling)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .debug_selector(|| "theme-picker-scrollbar".into())
                    .child(Scrollbar::vertical("theme-picker-scroll", &self.scroll)),
            )
            .into_any_element()
    }
}

impl Render for ThemePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        if let Some(dialog) = &self.dialog {
            let close = dialog.close.clone();
            let options = dialog.options.clone();
            let mut modal = Dialog::new(
                "assign-theme-dialog",
                t.t("cue.menu.themes"),
                t.t("common.close"),
                move |_, window, cx| close(window, cx),
            )
            .width(theme.metrics.control_height * 18.)
            .initial_focus(self.focus.clone())
            .flush()
            .child(self.grid(
                t,
                Some(MAX_HEIGHT.min(window.viewport_size().height * 0.66)),
                cx,
            ));
            for (label, assignment) in options {
                let selected = self.value == assignment;
                modal = modal.footer(
                    ActionButton::new(
                        SharedString::from(format!("assign-theme-{assignment}")),
                        label,
                    )
                    .variant(if selected {
                        ButtonVariant::Soft
                    } else {
                        ButtonVariant::Ghost
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose(assignment.clone(), window, cx)
                    })),
                );
            }
            return div().child(modal);
        }
        let content = self.runtime.content.read(cx);
        let selected = position(&content.themes, &self.value)
            .filter(|_| !self.toolbar)
            .map(|(index, slide)| (content.themes[index].clone(), slide));
        let label = selected.as_ref().map_or_else(
            || {
                self.empty_label
                    .clone()
                    .unwrap_or_else(|| t.t("theme.assignment.choose"))
            },
            |(theme, slide)| format!("{} / {}", theme.title, theme.slides[*slide].1),
        );
        let needs_theme = selected.is_none();
        let preview = selected.and_then(|(theme, slide)| self.preview(&theme, slide, cx));
        let owner = cx.weak_entity();
        let preview_width = theme.metrics.control_height_compact * 4.;
        let trigger =
            NativeButton::new(SharedString::from(format!("{}-trigger", self.id)))
                .debug_selector({
                    let id = format!("button-{}-trigger", self.id);
                    move || id.clone()
                })
                .accessibility_label(label.clone())
                .disabled(self.disabled)
                .flex()
                .items_center()
                .min_w_0()
                .when(self.compact, |button| {
                    button
                        .flex_none()
                        .w(preview_width + theme.metrics.font_sm + theme.metrics.space_sm)
                        .p_0()
                        .tooltip(orbit_ui::controls::tooltip_text(label.clone()))
                })
                .gap(theme.metrics.space_xs)
                .when(!self.compact, |button| {
                    button.border_1().border_color(theme.colors.control_border)
                })
                .rounded(theme.metrics.radius_sm)
                .when(self.disabled, |button| button.opacity(0.55))
                .when(!self.disabled, |button| {
                    button
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.colors.control_bg_hover))
                        .focus_visible(|style| style.border_color(theme.colors.focus_ring))
                })
                .child(
                    div()
                        .debug_selector(|| "theme-picker-preview".into())
                        .relative()
                        .w(if self.compact {
                            preview_width
                        } else {
                            theme.metrics.control_height * 3.
                        })
                        .aspect_ratio(THUMB_RATIO)
                        .flex_none()
                        .overflow_hidden()
                        .when(needs_theme, |preview| {
                            preview.bg(theme.colors.preview_matte_bg)
                        })
                        .when(self.compact, |preview| {
                            preview
                                .border_1()
                                .border_color(theme.colors.control_border)
                                .rounded(theme.metrics.radius_sm)
                        })
                        .when(self.compact && needs_theme, |preview| {
                            preview.flex().items_center().justify_center().child(
                                orbit_ui::icon("polaroid").text_color(theme.colors.text_muted),
                            )
                        })
                        .children(preview),
                )
                .child(
                    orbit_ui::icon("chevron-down")
                        .size(theme.metrics.font_sm)
                        .text_color(theme.colors.text),
                )
                .when(!self.compact, |button| {
                    button.child(
                        div()
                            .min_w_0()
                            .pr(theme.metrics.space_sm)
                            .text_size(theme.metrics.font_sm)
                            .truncate()
                            .child(label),
                    )
                })
                .on_click({
                    let owner = owner.clone();
                    move |_, window, cx| {
                        owner
                            .update(cx, |this, cx| {
                                let open = !this.open;
                                this.set_open(open, window, cx)
                            })
                            .ok();
                    }
                });
        let trigger = if self.toolbar {
            let toggle = owner.clone();
            let button = ToolButton::new("tool-theme", "layout-grid", t.t("theme.theme"))
                .active(self.open)
                .disabled(self.disabled)
                .on_click(move |_, window, cx| {
                    let _ = toggle.update(cx, |picker, cx| {
                        picker.set_open(!picker.open, window, cx);
                    });
                });
            div()
                .flex()
                .debug_selector(|| "tool-theme".into())
                .child(button)
                .into_any_element()
        } else {
            trigger.into_any_element()
        };
        let mut popover = Popover::new(SharedString::from(format!("{}-popover", self.id)), trigger)
            .on_dismiss(move |_, window, cx| {
                owner
                    .update(cx, |this, cx| this.set_open(false, window, cx))
                    .ok();
            });
        if self.open {
            let empty = self.empty_label.clone().map(|label| {
                ActionButton::new("theme-picker-empty", label)
                    .variant(ButtonVariant::Ghost)
                    .compact()
                    .selected(self.value.is_empty())
                    .on_click(cx.listener(|picker, _, window, cx| {
                        picker.choose(String::new(), window, cx);
                    }))
            });
            popover = popover.content(
                div()
                    .id(SharedString::from(format!("{}-panel", self.id)))
                    .debug_selector(|| "theme-picker-panel".into())
                    .role(Role::Dialog)
                    .aria_label(t.t("cue.menu.themes"))
                    .flex()
                    .flex_col()
                    .w(WIDTH)
                    .h(MAX_HEIGHT.min(window.viewport_size().height - theme.metrics.space_lg))
                    .border_1()
                    .border_color(theme.colors.border)
                    .rounded(theme.metrics.radius_md)
                    .bg(theme.colors.popover_bg)
                    .shadow(theme.shadow_soft())
                    .text_color(theme.colors.text)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(theme.metrics.space_xs)
                            .flex_none()
                            .px(theme.metrics.space_sm)
                            .py(theme.metrics.space_2xs)
                            .text_size(theme.metrics.font_md)
                            .text_color(theme.colors.text_strong)
                            .child(t.t("cue.menu.themes"))
                            .children(empty),
                    )
                    .child(self.grid(t, None, cx)),
            );
        }
        div().w_full().child(popover)
    }
}
