use super::{geometry::Point, surface::TICK_WIDTH, view::SlideCanvas};
use gpui::{
    div, prelude::*, px, AnyElement, Context, Entity, MouseButton, MouseDownEvent, MouseMoveEvent,
    RenderImage, ScrollHandle,
};
use orbit_host::native_compositor::{CanvasTextLayout, NotesRenderer};
use orbit_ui::{
    controls::{data_color, hex_alpha, is_transparent, RichText},
    ActiveTheme, FrameSize,
};
use serde_json::{json, Value};
use std::sync::Arc;

const STOPS: [&str; 3] = ["left", "first", "right"];
#[derive(Clone, Copy, PartialEq)]
struct Drag {
    paragraph: usize,
    index: usize,
    position: f32,
}

#[derive(Default)]
pub(super) struct Preview {
    pub width: usize,
    pub ruler_hidden: bool,
    origin: gpui::Point<gpui::Pixels>,
    height: f32,
    drag: Option<Drag>,
    anchor: Option<usize>,
    scroll: ScrollHandle,
    last_caret: Option<usize>,
    requested: Option<(Value, usize, [u8; 4], Option<Drag>)>,
    document: Option<gpui::EntityId>,
    busy: bool,
    renderer: NotesRenderer,
    layout: CanvasTextLayout,
    image: Option<(Arc<RenderImage>, f32)>,
}
impl Preview {
    fn positions(&self, style: &Value, paragraph: usize) -> [f32; 3] {
        let width = self.width.max(64) as f32;
        let patch = &style["textParagraphStyles"][paragraph];
        let number = |key: &str| {
            patch
                .get(key)
                .or_else(|| style.get(key))
                .and_then(Value::as_f64)
                .map(|v| v as f32)
        };
        let indent = number("textLeftIndent");
        let delta = number("textFirstLineIndent");
        let (left, first) = if indent.is_some() || delta.is_some() {
            let left = indent.unwrap_or(0.);
            (left, left + delta.unwrap_or(0.))
        } else {
            (12., 32.)
        };
        let right = if patch.get("textRightIndent").is_some() {
            None
        } else {
            number("textAbsoluteRightEdge")
        }
        .unwrap_or_else(|| width - number("textRightIndent").unwrap_or(12.));
        let mut stops = [left, first, right];
        let saved = &style["editorRuler"][paragraph];
        for (index, key) in STOPS.iter().enumerate() {
            if let Some(value) = saved[*key].as_f64() {
                stops[index] = value as f32;
            }
        }
        if let Some(drag) = self.drag.filter(|drag| drag.paragraph == paragraph) {
            stops[drag.index] = drag.position;
        }
        let right = stops[2].clamp(36., width);
        [
            stops[0].clamp(0., right - 24.),
            stops[1].clamp(0., right - 24.),
            right,
        ]
    }
    fn offset(&self, p: gpui::Point<gpui::Pixels>) -> Option<usize> {
        let point = p - self.origin - self.scroll.offset();
        let x = f32::from(point.x);
        let y = f32::from(point.y);
        // Pick a row before a column. Clicking past a short line must not jump to a longer neighbour.
        let distance = |caret: &orbit_host::native_compositor::CanvasCaret| {
            let dy = (caret.top.1 - y).max(y - caret.bottom.1).max(0.);
            (dy, (caret.top.0 - x).abs())
        };
        self.layout
            .carets
            .iter()
            .min_by(|a, b| {
                let a = distance(a);
                let b = distance(b);
                a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1))
            })
            .map(|caret| caret.offset)
    }
}
impl SlideCanvas {
    fn request_notes(&mut self, cx: &mut Context<Self>) {
        let preview = &mut self.editor.notes;
        let width = preview.width;
        let document = self.rich.as_ref().map(|rich| rich.notes.entity_id());
        if preview.document != document {
            preview.document = document;
            preview.requested = None;
            preview.layout = CanvasTextLayout::default();
            preview.last_caret = None;
            preview.image = None;
            preview.scroll.set_offset(gpui::Point::default());
            preview.anchor = None;
            preview.drag = None;
        }
        if preview.busy || width < 64 {
            return;
        }
        let color = cx.theme().colors.text;
        let ink = [color.b, color.g, color.r, color.a].map(|v| (v * 255.).round() as u8);
        let key = (
            json!([
                self.slide["notes"],
                self.slide["notesRuns"],
                self.slide["notesTextStyle"]
            ]),
            width,
            ink,
            preview.drag,
        );
        if preview.requested.as_ref() == Some(&key) {
            return;
        }
        preview.requested = Some(key);
        let slide = self.slide.clone();
        let drag = preview.drag;
        let mut style = json!({"fontFamily":"Arial","fontSize":24,"bold":false});
        if let Some(base) = self.slide["notesTextStyle"].as_object() {
            style.as_object_mut().unwrap().extend(base.clone());
        }
        style["textHorizontalAlign"] = json!("left");
        style["textVerticalAlign"] = json!("top");
        style["_textRuns"] = self.slide["notesRuns"].clone();
        // Ruler coordinates affect only this preview. Keep authored indents intact for output.
        let text = self.slide["notes"].as_str().unwrap_or("").to_owned();
        let base = &self.slide["notesTextStyle"];
        let mut paragraphs = Vec::new();
        for index in 0..=text.matches('\n').count() {
            let [left, first, right] = preview.positions(base, index);
            let mut patch = base["textParagraphStyles"][index]
                .as_object()
                .cloned()
                .unwrap_or_default();
            patch.remove("textRightIndent");
            patch.insert("textLeftIndent".into(), json!(left));
            patch.insert("textFirstLineIndent".into(), json!(first - left));
            patch.insert("textAbsoluteRightEdge".into(), json!(right));
            paragraphs.push(Value::Object(patch));
        }
        style["textParagraphStyles"] = Value::Array(paragraphs);
        style.as_object_mut().unwrap().remove("editorRuler");
        let mut renderer = std::mem::take(&mut preview.renderer);
        preview.busy = true;
        let task = cx.background_spawn(async move {
            let result = renderer
                .render(text, style.as_object().unwrap().clone(), width, ink)
                .and_then(|(pixels, layout)| {
                    let height = pixels.len() / (width * 4);
                    let image = orbit_ui::bgra_image(
                        FrameSize {
                            width: width as u32,
                            height: height as u32,
                        },
                        pixels,
                    )?;
                    Ok((image, height as f32, layout))
                });
            (renderer, result)
        });
        cx.spawn(async move |view, cx| {
            let (renderer, result) = task.await;
            view.update(cx, |view, cx| {
                let preview = &mut view.editor.notes;
                preview.busy = false;
                preview.renderer = renderer;
                if preview.document != document
                    || preview.width != width
                    || preview.drag != drag
                    || ["notes", "notesTextStyle", "notesRuns"]
                        .iter()
                        .any(|k| slide[*k] != view.slide[*k])
                {
                    preview.requested = None;
                    cx.notify();
                    return;
                }
                match result {
                    Ok((image, height, layout)) => {
                        preview.layout = layout;
                        preview.image = Some((image, height));
                        preview.last_caret = None;
                    }
                    Err(error) => {
                        view.status = error;
                        preview.image = None;
                        preview.last_caret = None;
                        preview.layout = CanvasTextLayout::default();
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
    fn finish_ruler_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.editor.notes.drag.take() else {
            return;
        };
        if self
            .editor
            .notes
            .positions(&self.slide["notesTextStyle"], drag.paragraph)[drag.index]
            == drag.position
        {
            return;
        }
        let mut next = (*self.slide).clone();
        match super::editing::note_override(&mut next, drag.paragraph, true) {
            Ok(patch) => {
                patch[STOPS[drag.index]] = json!(drag.position);
                self.draft(next, cx);
            }
            Err(error) => {
                self.status = error;
                cx.notify();
            }
        }
    }
    fn notes_ruler(
        &self,
        paragraph: usize,
        height: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let preview = &self.editor.notes;
        let mut ruler = div()
            .id("notes-ruler-track")
            .when(!preview.ruler_hidden, |el| {
                el.debug_selector(|| "notes-measure".into())
            })
            .relative()
            .w_full()
            .h(height)
            .overflow_hidden()
            .bg(if preview.ruler_hidden {
                theme.colors.panel_bg
            } else {
                theme.ruler_background()
            });
        if !preview.ruler_hidden {
            for tick in (0..preview.width).step_by(10) {
                let major = tick % 100 == 0;
                ruler = ruler.child(
                    div()
                        .absolute()
                        .left(px(tick as f32))
                        .top_0()
                        .w(px(TICK_WIDTH))
                        .h(px(if major { 8. } else { 4. }))
                        .bg(if major {
                            theme.colors.text_muted
                        } else {
                            theme.colors.text_subtle
                        }),
                );
                if major {
                    ruler = ruler.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left(px(tick as f32 + 2.))
                            .text_size(px(10.))
                            .text_color(theme.colors.text_muted)
                            .child(tick.to_string()),
                    );
                }
            }
        }
        let stops = preview.positions(&self.slide["notesTextStyle"], paragraph);
        for (index, x) in stops.into_iter().enumerate() {
            let color = theme.colors.accent;
            ruler = ruler.child(
                div()
                    .id(("notes-stop", index))
                    .debug_selector(move || format!("notes-stop-{index}"))
                    .absolute()
                    .left(px((x - 6.).clamp(0., (preview.width as f32 - 12.).max(0.))))
                    .w(px(12.))
                    .top(px(if index == 1 { 0. } else { 8. }))
                    .h(px(8.))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, _, _, cx| {
                            view.editor.notes.drag = Some(Drag {
                                paragraph,
                                index,
                                position: x,
                            });
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        gpui::canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let mut path = gpui::PathBuilder::fill();
                                let points: &[(f32, f32)] = if index == 1 {
                                    &[
                                        (0., 0.),
                                        (12., 0.),
                                        (12., 2.),
                                        (7., 2.),
                                        (7., 7.),
                                        (5., 7.),
                                        (5., 2.),
                                        (0., 2.),
                                    ]
                                } else {
                                    &[(0., 0.), (12., 0.), (6., 7.)]
                                };
                                for (i, (x, y)) in points.iter().copied().enumerate() {
                                    let p = bounds.origin + gpui::point(px(x), px(y));
                                    if i == 0 {
                                        path.move_to(p);
                                    } else {
                                        path.line_to(p);
                                    }
                                }
                                path.close();
                                if let Ok(path) = path.build() {
                                    window.paint_path(path, color);
                                }
                            },
                        )
                        .size_full(),
                    ),
            );
        }
        ruler
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                let preview = &mut view.editor.notes;
                let Some(mut drag) = preview.drag else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    view.finish_ruler_drag(cx);
                    return;
                }
                let pos = preview.positions(&view.slide["notesTextStyle"], drag.paragraph);
                let x = f32::from(event.position.x - preview.origin.x).round();
                drag.position = if drag.index == 2 {
                    x.clamp(
                        (pos[0].max(pos[1]) + 24.).max(36.),
                        preview.width.max(64) as f32,
                    )
                } else {
                    x.clamp(0., pos[2] - 24.)
                };
                preview.drag = Some(drag);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, _, _, cx| view.finish_ruler_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, _, cx| view.finish_ruler_drag(cx)),
            )
            .into_any_element()
    }
    pub(super) fn notes_editor(
        &mut self,
        notes: Entity<RichText>,
        background: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.request_notes(cx);
        let theme = *cx.theme();
        let mut bg = theme.colors.panel_bg;
        if !is_transparent(&background) {
            bg =
                bg.blend(data_color(&background).opacity(f32::from(hex_alpha(&background)) / 255.));
        }
        let owner = cx.weak_entity();
        let preview = &mut self.editor.notes;
        let caret = notes.read(cx).canvas_caret(cx).0;
        let paragraph = self.slide["notes"]
            .as_str()
            .and_then(|text| text.get(..caret))
            .map_or(0, |prefix| prefix.matches('\n').count());
        // The input field has no ruler indents. Keep the caret on the displayed image until
        // its replacement and the corresponding native caret positions arrive together.
        if !preview.busy && preview.last_caret != Some(caret) {
            if let Some(pos) = preview.layout.carets.iter().find(|p| p.offset == caret) {
                let mut offset = preview.scroll.offset();
                let y = f32::from(offset.y);
                if pos.top.1 + y < 0. {
                    offset.y = px(-pos.top.1);
                } else if pos.bottom.1 + y > preview.height {
                    offset.y = px((preview.height - pos.bottom.1).min(0.));
                }
                preview.scroll.set_offset(offset);
                preview.last_caret = Some(caret);
            }
        }
        let mut content = div()
            .relative()
            .w_full()
            .h(px(preview
                .image
                .as_ref()
                .map_or(0., |(_, h)| *h)
                .max(preview.height)))
            .flex_none();
        if let Some((image, height)) = &preview.image {
            content = content.child(
                gpui::img(image.clone())
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(*height))
                    .debug_selector(|| "notes-rendered-text".into()),
            );
        }
        let marks = preview.last_caret.map(|offset| {
            Self::text_marks(
                &notes,
                &preview.layout,
                offset,
                |(x, y)| Point::new(x, y),
                cx,
            )
        });
        let ruler_height = if preview.ruler_hidden {
            px(16.)
        } else {
            theme.metrics.row_height
        };
        let scroll = preview.scroll.clone();
        let editor = div()
            .id("notes-content")
            .debug_selector(|| "notes-content".into())
            .relative()
            .w_full()
            .h(theme.metrics.row_height * 9. - ruler_height)
            .bg(bg)
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .cursor_text()
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        owner
                            .update(cx, |view, cx| {
                                let preview = &mut view.editor.notes;
                                preview.origin = bounds.origin - preview.scroll.offset();
                                let width = f32::from(bounds.size.width) as usize;
                                let height = f32::from(bounds.size.height);
                                if preview.width != width || preview.height != height {
                                    preview.width = width;
                                    preview.height = height;
                                    cx.notify();
                                }
                            })
                            .ok();
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .capture_any_mouse_down(cx.listener(|view, event: &MouseDownEvent, window, cx| {
                if event.button != MouseButton::Left || event.click_count != 1 {
                    return;
                }
                let Some(rich) = &view.rich else {
                    return;
                };
                let preview = &mut view.editor.notes;
                let text = rich.notes.read(cx);
                let selection = text.canvas_selection(cx);
                view.editor.editing_notes = true;
                text.input_focus(cx).focus(window, cx);
                if let Some(head) = preview.offset(event.position) {
                    let anchor = if event.modifiers.shift {
                        selection.start
                    } else {
                        head
                    };
                    preview.anchor = Some(anchor);
                    rich.notes
                        .update(cx, |text, cx| text.select_canvas_range(anchor, head, cx));
                }
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let preview = &view.editor.notes;
                if let (Some(anchor), Some(rich)) = (preview.anchor, &view.rich) {
                    if let Some(head) = preview.offset(event.position) {
                        rich.notes
                            .update(cx, |notes, cx| notes.select_canvas_range(anchor, head, cx));
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, _, _, _| view.editor.notes.anchor = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, _, _| view.editor.notes.anchor = None),
            )
            .child(
                content
                    .child(div().absolute().size_full().child(notes))
                    .children(marks),
            );
        div()
            .child(self.notes_ruler(paragraph, ruler_height, cx))
            .child(
                div()
                    .relative()
                    .child(editor)
                    .child(orbit_ui::controls::Scrollbar::vertical(
                        "notes-scrollbar",
                        &scroll,
                    )),
            )
            .into_any_element()
    }
}
