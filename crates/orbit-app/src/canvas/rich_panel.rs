use super::{
    catalog,
    content_document::DocumentKind,
    editing,
    geometry::Point,
    view::{History, SlideCanvas},
};
use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, FontWeight, Subscription, TextAlign, Window,
};
use orbit_host::native_compositor::{CanvasCaret, CanvasTextLayout};
use orbit_ui::{
    controls::{
        ActionButton, ButtonVariant, CheckboxField, ColorPicker, Disclosure, IconButton,
        PanelHeader, RichText, RichTextEvent, RunDocument,
    },
    ActiveTheme, FrameSize, Translator,
};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) struct ObjectText {
    pub(super) layer: String,
    pub(super) text: Entity<RichText>,
    layout: CanvasTextLayout,
    caret_size: FrameSize,
    first_click: Option<Point>,
    drag_anchor: Option<usize>,
    _subscriptions: [Subscription; 2],
}

fn nearest(layout: &CanvasTextLayout, x: f32, y: f32) -> Option<usize> {
    let distance = |caret: &CanvasCaret| {
        let (dx, dy) = (caret.bottom.0 - caret.top.0, caret.bottom.1 - caret.top.1);
        let (px, py) = (x - caret.top.0, y - caret.top.1);
        let along = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        (px - along * dx).hypot(py - along * dy)
    };
    layout
        .carets
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        .map(|caret| caret.offset)
}
impl ObjectText {
    pub(super) fn matches(&self, layer: &Value) -> bool {
        layer["id"] == self.layer && layer["locked"] != true && layer["hidden"] != true
    }

    fn nearest_offset(&self, point: Point, view: super::geometry::CanvasView) -> Option<usize> {
        let point = view.to_slide(point);
        let (x, y) = (
            point.x * self.caret_size.width as f32 / view.slide.x,
            point.y * self.caret_size.height as f32 / view.slide.y,
        );
        nearest(&self.layout, x, y)
    }

    fn drag_selection(
        &self,
        point: Point,
        view: super::geometry::CanvasView,
        cx: &mut Context<SlideCanvas>,
    ) {
        if let Some((anchor, head)) = self.drag_anchor.zip(self.nearest_offset(point, view)) {
            self.text
                .update(cx, |text, cx| text.select_canvas_range(anchor, head, cx));
        }
    }

    pub(super) fn set_layout(
        &mut self,
        layout: CanvasTextLayout,
        size: FrameSize,
        view: super::geometry::CanvasView,
        cx: &mut Context<SlideCanvas>,
    ) {
        self.layout = layout;
        self.caret_size = size;
        if let Some(offset) = self
            .first_click
            .take()
            .and_then(|point| self.nearest_offset(point, view))
        {
            self.text
                .update(cx, |text, cx| text.select_canvas_range(offset, offset, cx));
        }
    }
}

pub struct RichPanel {
    text: Entity<RichText>,
    pub(super) notes: Entity<RichText>,
    text_revision: u64,
    notes_revision: u64,
    corpus_generation: Option<u64>,
    _subscriptions: Vec<Subscription>,
}
impl SlideCanvas {
    pub(super) fn begin_object_text(
        &mut self,
        point: super::geometry::Point,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.document.is_none()
            || self.saving
            || self.editor.pen_tool
            || self.space
            || self.handle_cursor(point).is_some()
        {
            return false;
        }
        self.flush_rich(cx);
        let Some(index) = super::geometry::hit_layer(&self.slide, self.view, point) else {
            return false;
        };
        let layer = &self.slide["layers"][index];
        if layer["locked"] == true
            || self.required_ccli_layer(index)
            || (layer["type"] != "Shape" && !editing::is_text(layer))
        {
            return false;
        }
        let Some(id) = layer["id"].as_str().map(str::to_owned) else {
            return false;
        };
        let primary = self.kind == DocumentKind::Slide && self.slide["primaryTextLayerId"] == id;
        let runs = if primary {
            self.slide
                .get("contentRuns")
                .cloned()
                .unwrap_or_else(|| json!([{"text":self.slide["content"].as_str().unwrap_or("")}]))
        } else {
            layer
                .get("textRuns")
                .cloned()
                .unwrap_or_else(|| json!([{"text":layer["text"].as_str().unwrap_or("")}]))
        };
        let document = match RunDocument::new(runs) {
            Ok(document) => document,
            Err(error) => {
                self.status = error;
                cx.notify();
                return true;
            }
        };
        let label = cx.global::<Translator>().t("theme.tool.text");
        let style = editing::style(&self.slide, Some(layer));
        let alignment = match style["textHorizontalAlign"].as_str() {
            Some("left" | "Left") => TextAlign::Left,
            Some("right" | "Right") => TextAlign::Right,
            Some("justify" | "justified" | "Justify" | "Justified") => TextAlign::Left,
            _ => TextAlign::Center,
        };
        let text =
            cx.new(|cx| RichText::new(document, label, false, window, cx).on_canvas(alignment, cx));
        let input_focus = text.read(cx).input_focus(cx);
        let change = cx.subscribe(&text, move |view, source, event, cx| {
            if view
                .editor
                .object_text
                .as_ref()
                .is_some_and(|editor| editor.text == source)
            {
                if let RichTextEvent::Change(runs) = event {
                    view.change_object_text(runs, cx);
                }
            }
        });
        let caret_changed = cx.observe(&text, |_, _, cx| cx.notify());
        self.select_only(Some(index));
        self.gesture = super::geometry::Gesture::Idle;
        self.editor.object_text = Some(ObjectText {
            layer: id,
            text,
            layout: CanvasTextLayout::default(),
            caret_size: FrameSize {
                width: 0,
                height: 0,
            },
            first_click: Some(point),
            drag_anchor: None,
            _subscriptions: [change, caret_changed],
        });
        self.request_raster(cx);
        cx.notify();
        input_focus.focus(window, cx);
        true
    }

    fn change_object_text(&mut self, runs: &Value, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor.object_text else {
            return;
        };
        editor.first_click = None;
        let Some(index) = self.selected.filter(|index| {
            self.slide["layers"][*index]["id"] == editor.layer
                && self.slide["layers"][*index]["locked"] != true
        }) else {
            return;
        };
        let result = if self.kind == DocumentKind::Slide
            && self.slide["primaryTextLayerId"] == editor.layer
        {
            orbit_host::authoring::text_commit(&self.slide, runs.clone(), false)
        } else {
            RunDocument::new(runs.clone()).map(|document| {
                let mut slide = (*self.slide).clone();
                let layer = &mut slide["layers"][index];
                layer["text"] = json!(document.text());
                layer["usePresentationText"] = json!(false);
                if runs
                    .as_array()
                    .is_some_and(|runs| runs.iter().any(|run| run.get("style").is_some()))
                {
                    layer["textRuns"] = runs.clone();
                } else if let Some(layer) = layer.as_object_mut() {
                    layer.remove("textRuns");
                }
                slide
            })
        };
        match result {
            Ok(slide) if slide != *self.slide => {
                if self.kind == DocumentKind::Slide
                    && self.slide["primaryTextLayerId"] == editor.layer
                {
                    self.rich = None;
                }
                self.draft(slide, cx);
            }
            Ok(_) => {}
            Err(error) => {
                self.status = error;
                cx.notify();
            }
        }
    }

    pub(super) fn object_text_editor(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editor = self.editor.object_text.as_ref()?;
        let index = self
            .selected
            .filter(|index| self.slide["layers"][*index]["id"] == editor.layer)?;
        let layer = &self.slide["layers"][index];
        let bounds = super::geometry::layer_bounds(layer, self.view.slide);
        let origin = self
            .view
            .to_view(super::geometry::Point::new(bounds.x, bounds.y));
        let zoom = self.view.zoom;
        let style = editing::style(&self.slide, Some(layer));
        let style_map = style.as_object()?;
        let number = |key| style[key].as_f64().unwrap_or_default().max(0.) as f32 * zoom;
        let font_size = style["fontSize"].as_f64().unwrap_or(90.).max(1.) as f32;
        let line_height =
            orbit_host::native_compositor::text_line_height(style_map, font_size) * zoom;
        let left = number("textMarginLeft").min(bounds.width * zoom);
        let top = number("textMarginTop").min(bounds.height * zoom);
        let width = (bounds.width * zoom - left - number("textMarginRight")).max(0.);
        let height = (bounds.height * zoom - top - number("textMarginBottom")).max(0.);
        let content_height = line_height * editor.text.read(cx).canvas_text_rows(cx) as f32;
        let free_height = (height - content_height).max(0.);
        let vertical_offset = match style["textVerticalAlign"].as_str() {
            Some("top" | "Top") => 0.,
            Some("bottom" | "Bottom") => free_height,
            _ => free_height * 0.5,
        };
        Some(
            div()
                .id("canvas-object-text-editor")
                .debug_selector(|| "canvas-object-text-editor".into())
                .absolute()
                .occlude()
                .left(px(origin.x))
                .top(px(origin.y))
                .w(px(bounds.width * zoom))
                .h(px(bounds.height * zoom))
                .overflow_hidden()
                .capture_any_mouse_down(cx.listener(
                    |view, event: &gpui::MouseDownEvent, window, cx| {
                        if event.button != gpui::MouseButton::Left
                            || event.click_count != 1
                            || event.modifiers
                                != (gpui::Modifiers {
                                    shift: event.modifiers.shift,
                                    ..Default::default()
                                })
                        {
                            return;
                        }
                        let Some(editor) = &mut view.editor.object_text else {
                            return;
                        };
                        let point = Point::new(event.position.x.into(), event.position.y.into())
                            .minus(view.origin);
                        let Some(head) = editor.nearest_offset(point, view.view) else {
                            return;
                        };
                        let text = editor.text.read(cx);
                        let anchor = if event.modifiers.shift {
                            let range = text.canvas_selection(cx);
                            if text.canvas_caret(cx).0 == range.start {
                                range.end
                            } else {
                                range.start
                            }
                        } else {
                            head
                        };
                        editor.first_click = None;
                        editor.drag_anchor = Some(anchor);
                        text.input_focus(cx).focus(window, cx);
                        editor
                            .text
                            .update(cx, |text, cx| text.select_canvas_range(anchor, head, cx));
                        window.prevent_default();
                        cx.stop_propagation();
                    },
                ))
                .on_mouse_move(cx.listener(|view, event: &gpui::MouseMoveEvent, _, cx| {
                    if let Some(editor) = &view.editor.object_text {
                        if event.pressed_button == Some(gpui::MouseButton::Left) {
                            let point =
                                Point::new(event.position.x.into(), event.position.y.into())
                                    .minus(view.origin);
                            editor.drag_selection(point, view.view, cx);
                        }
                    }
                }))
                .capture_any_mouse_up(cx.listener(Self::finish_text_selection))
                .on_mouse_up_out(
                    gpui::MouseButton::Left,
                    cx.listener(Self::finish_text_selection),
                )
                .capture_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        view.editor.object_text = None;
                        view.focus.focus(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(top + vertical_offset))
                        .w(px(width))
                        .h(px(height - vertical_offset))
                        .text_size(px(font_size * zoom))
                        .line_height(px(line_height))
                        .when_some(style["fontFamily"].as_str(), |input, family| {
                            input.font_family(family.to_owned())
                        })
                        .when(style["bold"] != false, |input| {
                            input.font_weight(FontWeight::BOLD)
                        })
                        .when(style["italic"] == true, |input| input.italic())
                        .child(editor.text.clone()),
                )
                .into_any_element(),
        )
    }

    fn finish_text_selection(
        &mut self,
        event: &gpui::MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == gpui::MouseButton::Left {
            if let Some(editor) = &mut self.editor.object_text {
                let point =
                    Point::new(event.position.x.into(), event.position.y.into()).minus(self.origin);
                editor.drag_selection(point, self.view, cx);
                editor.drag_anchor = None;
            }
        }
    }

    pub(super) fn object_text_marks(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let editor = self.editor.object_text.as_ref()?;
        let to_view = |(x, y): (f32, f32)| {
            self.view.to_view(Point::new(
                x * self.view.slide.x / editor.caret_size.width as f32,
                y * self.view.slide.y / editor.caret_size.height as f32,
            ))
        };
        Some(Self::text_marks(
            &editor.text,
            &editor.layout,
            editor.text.read(cx).canvas_caret(cx).0,
            to_view,
            cx,
        ))
    }
    pub(super) fn text_marks(
        entity: &Entity<RichText>,
        layout: &CanvasTextLayout,
        offset: usize,
        to_view: impl Fn((f32, f32)) -> Point,
        cx: &Context<Self>,
    ) -> AnyElement {
        let text = entity.read(cx);
        let selection = text.canvas_selection(cx);
        let native = layout
            .carets
            .binary_search_by_key(&offset, |caret| caret.offset)
            .ok()
            .map(|index| {
                let caret = layout.carets[index];
                (to_view(caret.top), to_view(caret.bottom))
            });
        let highlights: Vec<_> = if selection.is_empty() {
            Vec::new()
        } else {
            layout
                .spans
                .iter()
                .filter(|span| {
                    span.start.offset < selection.end
                        && span.end.offset > selection.start
                        && span.start.top != span.end.top
                })
                .map(|span| {
                    [
                        span.start.top,
                        span.end.top,
                        span.end.bottom,
                        span.start.bottom,
                    ]
                    .map(&to_view)
                })
                .collect()
        };
        let selection_color = cx.theme().colors.selected.opacity(0.36);
        let editor = entity.clone();
        div()
            .absolute()
            .size_full()
            .when(!highlights.is_empty(), |mark| {
                mark.debug_selector(|| "canvas-object-text-selection".into())
            })
            .child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let position =
                            |point: Point| bounds.origin + gpui::point(px(point.x), px(point.y));
                        let mut highlight = gpui::PathBuilder::fill();
                        if !highlights.is_empty() {
                            for [a, b, c, d] in &highlights {
                                highlight.move_to(position(*a));
                                for point in [b, c, d] {
                                    highlight.line_to(position(*point));
                                }
                                highlight.close();
                            }
                            if let Ok(path) = highlight.build() {
                                window.paint_path(path, selection_color);
                            }
                        }
                        let text = editor.read(cx);
                        if !text.input_focus(cx).is_focused(window) {
                            return;
                        }
                        let (top, bottom) = if let Some((top, bottom)) = native {
                            (position(top), position(bottom))
                        } else if let Some(caret) = text.canvas_caret(cx).1 {
                            (caret.origin, gpui::point(caret.origin.x, caret.bottom()))
                        } else {
                            return;
                        };
                        for (width, color) in [3., 1.]
                            .into_iter()
                            .zip(orbit_ui::theme::CANVAS_CARET_COLORS)
                        {
                            let mut line = gpui::PathBuilder::stroke(px(width));
                            line.move_to(top);
                            line.line_to(bottom);
                            if let Ok(path) = line.build() {
                                window.paint_path(path, color);
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .into_any_element()
    }
    pub(super) fn rich_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.kind != DocumentKind::Slide || self.document.is_none() {
            return None;
        }
        let t = *cx.global::<Translator>();
        if self.rich.is_none() {
            let text =
                self.slide.get("contentRuns").cloned().unwrap_or_else(
                    || json!([{"text":self.slide["content"].as_str().unwrap_or("")}]),
                );
            let notes =
                self.slide.get("notesRuns").cloned().unwrap_or_else(
                    || json!([{"text":self.slide["notes"].as_str().unwrap_or("")}]),
                );
            let (text, notes) = match (RunDocument::new(text), RunDocument::new(notes)) {
                (Ok(text), Ok(notes)) => (text, notes),
                (Err(error), _) | (_, Err(error)) => {
                    self.status = error;
                    return None;
                }
            };
            let text =
                cx.new(|cx| RichText::new(text, t.t("slideEditor.slideText"), false, window, cx));
            let notes = cx.new(|cx| {
                RichText::new(notes, t.t("theme.linkedText.slideNotes"), true, window, cx)
                    .on_canvas(TextAlign::Left, cx)
            });
            let mut subscriptions = Vec::new();
            for (notes_field, entity) in [(false, &text), (true, &notes)] {
                let key = self.document.as_ref().unwrap().key();
                subscriptions.push(cx.subscribe(
                    entity,
                    move |view, _, event: &RichTextEvent, cx| {
                        if view
                            .document
                            .as_ref()
                            .is_none_or(|document| document.key() != key)
                        {
                            return;
                        }
                        match event {
                            RichTextEvent::Change(runs) => {
                                view.rich_changed(notes_field, runs.clone(), false, cx)
                            }
                            RichTextEvent::Commit(runs) => {
                                view.rich_changed(notes_field, runs.clone(), true, cx)
                            }
                        }
                    },
                ));
            }
            subscriptions.push(cx.observe(&notes, |view, _, cx| {
                if view.editor.editing_notes {
                    cx.notify();
                }
            }));
            let focus = notes.read(cx).input_focus(cx);
            subscriptions.push(cx.on_focus(&focus, window, |view, _, cx| {
                view.editor.editing_notes = true;
                cx.notify();
            }));
            self.rich = Some(RichPanel {
                text,
                notes,
                text_revision: 0,
                notes_revision: 0,
                corpus_generation: None,
                _subscriptions: subscriptions,
            });
        }
        let generation = self.runtime.content.read(cx).items_generation;
        let rich = self.rich.as_mut().unwrap();
        if rich.corpus_generation != Some(generation) {
            rich.corpus_generation = Some(generation);
            let corpus = self.runtime.content.read(cx).workspace["library"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|item| item["slides"].as_array().into_iter().flatten())
                .filter_map(|slide| slide["content"].as_str().map(str::to_string))
                .collect();
            rich.text
                .update(cx, |view, cx| view.set_spelling_corpus(corpus, cx));
        }
        let text = rich.text.clone();
        let notes = rich.notes.clone();
        for field in [&text, &notes] {
            field.update(cx, |view, cx| {
                view.set_titled(false, cx);
                view.set_disabled(self.saving, cx);
            });
        }
        let theme = *cx.theme();
        if self.editor.notes_closed {
            return None;
        }
        let owner = cx.weak_entity();
        let background = self.slide["notesTextStyle"]["editorBackground"]
            .as_str()
            .filter(|value| orbit_ui::controls::hex_alpha(value) != 0)
            .unwrap_or("transparent")
            .to_owned();
        let ruler = IconButton::new("notes-ruler", "ruler-2", t.t("theme.rulers.toggle"))
            .variant(ButtonVariant::Ghost)
            .selected(!self.editor.notes.ruler_hidden)
            .on_click(cx.listener(|view, _, _, cx| {
                view.editor.notes.ruler_hidden = !view.editor.notes.ruler_hidden;
                cx.notify();
            }));
        let editor = self.notes_editor(notes, background.to_owned(), cx);
        let picker = ColorPicker::new(
            "notes-background",
            t.t("slideEditor.notesBackgroundColor"),
            background,
        )
        .compact()
        .anchor(gpui::Anchor::BottomRight)
        .close_on_selection()
        .disabled(self.saving)
        .on_change(move |color, _, cx| {
            owner
                .update(cx, |view, cx| {
                    let mut slide = (*view.slide).clone();
                    slide["notesTextStyle"]["editorBackground"] = json!(color);
                    view.draft(slide, cx);
                })
                .ok();
        });
        Some(
            div()
                .id("slide-notes-panel")
                .debug_selector(|| "slide-notes-panel".into())
                .flex_none()
                .border_t_1()
                .border_color(theme.colors.border)
                .child(
                    PanelHeader::new(t.t("theme.linkedText.slideNotes"))
                        .action(ruler)
                        .action(
                            div()
                                .text_size(theme.metrics.font_sm)
                                .font_weight(FontWeight::NORMAL)
                                .child(t.t("slideEditor.notesBackgroundColor")),
                        )
                        .action(picker),
                )
                .child(editor)
                .into_any_element(),
        )
    }
    pub(super) fn slide_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let text_owner = cx.weak_entity();
        let mut actions = div().flex().flex_wrap().gap(theme.metrics.space_xs);
        for (action, key) in [
            ("undo", "slideEditor.undo"),
            ("redo", "slideEditor.redo"),
            ("restore", "slideEditor.restoreTheme"),
            ("reflow", "toolbar.reflow"),
            ("actions", "automation.slideActions.title"),
        ] {
            actions = actions.child(
                ActionButton::new(action, t.t(key))
                    .compact()
                    .variant(ButtonVariant::Ghost)
                    .disabled(self.saving)
                    .on_click(cx.listener(move |view, _, _, cx| view.slide_action(action, cx))),
            );
        }

        let text = self.rich.as_ref().map(|rich| rich.text.clone());
        div()
            .flex_none()
            .child(actions)
            .child(
                Disclosure::new(
                    "slide-text-panel",
                    t.t("slideEditor.slideText"),
                    self.editor.text_open,
                )
                .on_toggle(move |open, _, cx| {
                    text_owner
                        .update(cx, |view, cx| {
                            view.editor.text_open = open;
                            cx.notify();
                        })
                        .ok();
                })
                .child(div().children(text)),
            )
            .into_any_element()
    }
    pub(super) fn slide_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let weak = cx.weak_entity();
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(theme.metrics.space_xs)
            .p(theme.metrics.space_xs)
            .border_t_1()
            .border_color(theme.colors.border)
            .child(
                ActionButton::new("toggle-slide-notes", t.t("theme.linkedText.slideNotes"))
                    .compact()
                    .variant(ButtonVariant::Secondary)
                    .selected(!self.editor.notes_closed)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.editor.notes_closed = !view.editor.notes_closed;
                        view.editor.editing_notes = !view.editor.notes_closed;
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .child(
                div().debug_selector(|| "slide-live-edit".into()).child(
                    CheckboxField::new(
                        "live-edit",
                        t.t("slideEditor.liveEdit"),
                        self.editor.live_edit,
                    )
                    .compact()
                    .on_change(move |enabled, _, cx| {
                        weak.update(cx, |view, cx| {
                            view.editor.live_edit = enabled;
                            if enabled {
                                view.update_live_slide(cx);
                            }
                            cx.notify();
                        })
                        .ok();
                    }),
                ),
            )
            .child(
                ActionButton::new("show", t.t("toolbar.show"))
                    .compact()
                    .disabled(self.saving || self.document.is_none())
                    .on_click(cx.listener(|view, _, _, cx| view.slide_action("show", cx))),
            )
            .into_any_element()
    }
    pub(super) fn update_live_slide(&mut self, cx: &mut Context<Self>) {
        if !self.editor.live_edit || self.kind != DocumentKind::Slide || self.document.is_none() {
            return;
        }
        let live = &self.runtime.output.read(cx).live;
        if live["liveItemId"] != self.theme_id || live["liveSlideId"] != self.slide_id {
            return;
        }
        let content = self.runtime.content.read(cx);
        let Some(source) = content
            .items
            .get(&self.theme_id)
            .and_then(|item| item.value["slides"].as_array())
            .and_then(|slides| slides.iter().find(|slide| slide["id"] == self.slide_id))
        else {
            return;
        };
        let theme = orbit_host::authoring::slide_theme_ref(&content.workspace, source);
        let slide = match orbit_host::authoring::store(source, &self.slide, theme) {
            Ok(slide) => slide,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        if live["liveSlide"] == slide {
            return;
        }
        self.runtime.output.update(cx, |output, cx| {
            output.edit_live(|live| {
                if let Some(current) = live["liveItem"]["slides"]
                    .as_array_mut()
                    .and_then(|slides| slides.iter_mut().find(|s| s["id"] == self.slide_id))
                {
                    *current = slide.clone();
                }
                live["liveSlide"] = slide;
            });
            cx.notify();
        });
    }
    pub(super) fn format_notes(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        let Some(rich) = &self.rich else {
            return;
        };
        let (key, value) = match key {
            "fontWeight" => ("bold", json!(value == "Bold")),
            "superscript" => (
                key,
                match value.as_str() {
                    Some("1") => json!(1),
                    Some("-1") => json!(-1),
                    Some("0") => json!(0),
                    _ => return,
                },
            ),
            _ => (key, value),
        };
        if self.slide["notes"] == "" || self.slide["notes"].is_null() {
            let mut slide = (*self.slide).clone();
            slide["notesTextStyle"][key] = value;
            self.draft(slide, cx);
        } else {
            rich.notes
                .update(cx, |notes, cx| notes.format(key, value, cx));
        }
    }
    pub(super) fn notes_inspector(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let Some(rich) = &self.rich else {
            return div().into_any_element();
        };
        let run = rich.notes.read(cx).selection_style(cx);
        let selected = *rich.notes.read(cx).note_paragraphs(cx).start();
        let mut fields = catalog::note_fields(&self.slide, selected, &run);
        for field in &mut fields {
            self.prepare_font(field);
        }
        let mut advanced = Vec::new();
        let mut stroke = Vec::new();
        let mut list = Vec::new();
        let mut main = Vec::new();
        for field in fields {
            match field.key.as_str() {
                "fontFamily" | "fontWeight" | "fontSize" | "bold" | "italic" | "underline"
                | "strikethrough" | "capitalization" | "textColor" => main.push(field),
                key if key.starts_with("stroke") => stroke.push(field),
                key if key.starts_with("textList") => list.push(field),
                _ => advanced.push(field),
            }
        }
        let top = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(theme.metrics.space_xs);
        let mut panel = div()
            .id("notes-inspector")
            .debug_selector(|| "notes-inspector".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(theme.metrics.space_sm)
            .flex()
            .flex_col()
            .gap(theme.metrics.space_xs)
            .child(PanelHeader::new(t.t("theme.linkedText.slideNotes")))
            .child(self.typography_controls(top, &mut main, advanced, window, cx));
        for field in main {
            panel = panel.child(
                div()
                    .flex_none()
                    .child(self.inspector_field(field, window, cx)),
            );
        }
        for (mut fields, key, label) in [
            (stroke, "strokeEnabled", "theme.stroke"),
            (list, "textListStyle", "theme.text.listStyle"),
        ] {
            let Some(index) = fields.iter().position(|f| f.key == key) else {
                continue;
            };
            let mut section = div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(theme.metrics.space_xs)
                .pt(theme.metrics.space_xs)
                .border_t_1()
                .border_color(theme.colors.border);
            let active = if key == "textListStyle" {
                let (toggle, active) = self.list_toggle(fields[index].clone(), t.t(label), cx);
                section = section.child(toggle);
                active
            } else {
                let mut toggle = fields.remove(index);
                toggle.label = label.into();
                let active = toggle.value == true;
                section = section.child(self.inspector_field(toggle, window, cx));
                active
            };
            if active {
                for field in fields {
                    section = section.child(self.inspector_field(field, window, cx));
                }
            }
            panel = panel.child(section);
        }
        panel.into_any_element()
    }
    pub(super) fn flush_rich(&mut self, cx: &mut Context<Self>) {
        let Some(rich) = &self.rich else {
            return;
        };
        let changes = [
            (
                false,
                rich.text.read(cx).revision() > rich.text_revision,
                rich.text.read(cx).value(),
            ),
            (
                true,
                rich.notes.read(cx).revision() > rich.notes_revision,
                rich.notes.read(cx).value(),
            ),
        ];
        for (notes, changed, runs) in changes {
            if changed {
                self.rich_changed(notes, runs, false, cx);
            }
        }
    }
    fn rich_changed(&mut self, notes: bool, runs: Value, commit: bool, cx: &mut Context<Self>) {
        if self.saving || self.kind != DocumentKind::Slide {
            return;
        }
        match orbit_host::authoring::text_commit(&self.slide, runs, notes) {
            Ok(slide) => {
                if slide != *self.slide {
                    if self.editor.base.is_none() {
                        self.editor.base = Some(self.slide.clone());
                        self.redo.clear();
                    }
                    self.editor.edit_nonce += 1;
                    self.set_slide(Arc::new(slide));
                    self.update_live_slide(cx);
                    self.request_raster(cx);
                }
                if let Some(rich) = &mut self.rich {
                    if notes {
                        rich.notes_revision = rich.notes.read(cx).revision();
                    } else {
                        rich.text_revision = rich.text.read(cx).revision();
                    }
                }
                if commit {
                    self.flush_rich(cx);
                    if self.editor.base.is_some() {
                        self.save((*self.slide).clone(), History::Edit, cx);
                    }
                }
            }
            Err(error) => self.status = error,
        }
        cx.notify();
    }
    pub(super) fn slide_action(&mut self, action: &str, cx: &mut Context<Self>) {
        self.flush_rich(cx);
        if self.saving {
            return;
        }
        match action {
            "undo" => {
                if let Some(base) = self.editor.base.take() {
                    self.redo.push(self.slide.clone());
                    self.set_slide(base);
                    self.update_live_slide(cx);
                    self.rich = None;
                    self.select_only(None);
                    self.editor.reset();
                    self.request_raster(cx);
                } else if let Some(slide) = self.undo.last() {
                    self.save((**slide).clone(), History::Undo, cx);
                }
            }
            "redo" => {
                if let Some(slide) = self.redo.last() {
                    self.save((**slide).clone(), History::Redo, cx);
                }
            }
            "restore" => {
                let content = self.runtime.content.read(cx);
                let source = content
                    .items
                    .get(&self.theme_id)
                    .and_then(|item| item.value["slides"].as_array())
                    .and_then(|slides| slides.iter().find(|slide| slide["id"] == self.slide_id));
                if let Some(source) = source {
                    let theme = orbit_host::authoring::slide_theme(&content.workspace, source);
                    let restored =
                        orbit_host::authoring::store(source, &self.slide, theme.as_ref()).and_then(
                            |mut stored| {
                                let fields = stored
                                    .as_object_mut()
                                    .ok_or("The stored slide must be an object.")?;
                                fields.remove("themeLayerOverrides");
                                fields.remove("themeLayerOrder");
                                orbit_host::authoring::compose(&stored, theme)
                            },
                        );
                    match restored {
                        Ok(next) => {
                            self.rich = None;
                            self.draft(next, cx);
                        }
                        Err(error) => self.status = error,
                    }
                }
            }
            "show" | "reflow" | "actions" => {
                self.editor.after_slide_action = Some(action.to_string());
                if self.editor.base.is_some() {
                    self.save((*self.slide).clone(), History::Edit, cx);
                } else if self.pending_saves == 0 {
                    self.finish_slide_action(cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }
    pub(super) fn finish_slide_action(&mut self, cx: &mut Context<Self>) {
        let Some(action) = self.editor.after_slide_action.take() else {
            return;
        };
        if action == "actions" {
            cx.emit(super::view::CanvasEvent::SlideActions {
                item: self.theme_id.clone(),
                slide: self.slide_id.clone(),
            });
        } else if action == "show" {
            let raw = self
                .runtime
                .content
                .read(cx)
                .items
                .get(&self.theme_id)
                .and_then(|item| item.value["slides"].as_array())
                .and_then(|slides| slides.iter().position(|slide| slide["id"] == self.slide_id));
            if let Some(index) = raw {
                crate::cues::take_editor_slide(&self.runtime, &self.theme_id, index, cx);
            }
        } else {
            cx.emit(super::view::CanvasEvent::Reflow {
                item: self.theme_id.clone(),
                slide: self.slide_id.clone(),
            });
        }
    }
}
