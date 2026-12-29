//! The timeline panel: transport, ruler and the slide, media, soundtrack and action tracks.
use super::super::{
    action_list, action_palette, form, panels::MacroDrag, slide_authoring, transport,
};
use super::*;
use crate::media::AssetDrag;
use form::{Kind, Spec};
use orbit_ui::controls::{
    tooltip_text, ActionButton, ButtonVariant, ContextMenu, IconButton, MenuEntry, MenuItem,
    RangeInput, Scrollbar,
};
use std::collections::HashMap;

const LANES: [(&str, &str); 4] = [
    ("slides", "layout-grid"),
    ("media", "media-layer-photo"),
    ("soundtrack", "music"),
    ("actions", "bolt"),
];

/// A cue on its track, up to the next cue of that track.
struct Block<'a> {
    index: usize,
    cue: &'a Value,
    start: f64,
    end: f64,
}

fn by_id<'a>(values: &'a Value, keys: [&str; 2]) -> HashMap<&'a str, &'a Value> {
    let mut found = HashMap::new();
    for value in values.as_array().into_iter().flatten() {
        for key in keys {
            if let Some(id) = value[key].as_str() {
                found.entry(id).or_insert(value);
            }
        }
    }
    found
}

fn lane_of(cue: &Value, media: &HashMap<&str, &Value>) -> &'static str {
    let action = &cue["action"];
    if !action.is_object() {
        return "slides";
    }
    let visual = action["type"] == "video-input"
        || (action["type"] == "media"
            && action["targetId"]
                .as_str()
                .and_then(|id| media.get(id))
                .is_some_and(|asset| asset["type"] != "audio"));
    if visual {
        "media"
    } else {
        "actions"
    }
}

fn blocks<'a>(
    timeline: &'a Value,
    lane: &str,
    media: &HashMap<&str, &Value>,
    duration: f64,
) -> Vec<Block<'a>> {
    let mut blocks: Vec<_> = timeline["cues"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, cue)| lane_of(cue, media) == lane)
        .map(|(index, cue)| Block {
            index,
            cue,
            start: cue["timeSeconds"].as_f64().unwrap_or(0.),
            end: duration,
        })
        .collect();
    blocks.sort_by(|a, b| a.start.total_cmp(&b.start));
    for index in 1..blocks.len() {
        blocks[index - 1].end = blocks[index].start;
    }
    blocks
}

type Command = Box<dyn Fn(&mut Timeline, &mut Context<Timeline>)>;

impl Timeline {
    fn zoom_by(&mut self, amount: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom.update(cx, |zoom, cx| {
            let value = (zoom.value().end() + amount).clamp(0., 1.);
            zoom.set_value(value, window, cx);
        });
    }

    /// Updates the scale and keeps the zoom anchor and a moving playhead in view.
    fn place_view(&mut self, head: f64, duration: f64, window: &Window, cx: &App) {
        let bounds = self.scroll.bounds();
        let viewport = if bounds.size.width > px(0.) {
            bounds.size.width
        } else {
            window.viewport_size().width
        };
        let zoom = f64::from(self.zoom.read(cx).value().end());
        let scale = scale_at(zoom, f64::from(f32::from(viewport)), duration);
        let x = |seconds: f64, scale: f64| px((seconds * scale) as f32);
        let visible = |x: Pixels| x >= px(0.) && x <= viewport;
        let mut offset = self.scroll.offset();
        let moved = offset.x != self.scrolled;
        if self.scale > 0. && scale != self.scale {
            let head_x = x(head, self.scale) + offset.x;
            let anchor = self.zoom_anchor.map_or_else(
                || {
                    if visible(head_x) {
                        head_x
                    } else {
                        viewport / 2.
                    }
                },
                |x| x - bounds.left(),
            );
            let seconds = f64::from(f32::from(anchor - offset.x)) / self.scale;
            offset.x = anchor - x(seconds, scale);
        } else if self.drag.is_none()
            && self.playhead_visible
            && !moved
            && !visible(x(head, scale) + offset.x)
        {
            offset.x = viewport / 10. - x(head, scale);
        }
        self.zoom_anchor = None;
        self.scale = scale;
        let end = (viewport - x(duration, scale)).min(px(0.));
        offset.x = offset.x.clamp(end, px(0.));
        self.scroll.set_offset(offset);
        self.scrolled = offset.x;
        self.playhead_visible = visible(x(head, scale) + offset.x);
    }

    fn cue_label(&self, cue: &Value, media: &HashMap<&str, &Value>, cx: &App) -> String {
        let action = &cue["action"];
        let kind = action["type"].as_str().unwrap_or("");
        let named = |value: &Value| {
            ["title", "name"]
                .iter()
                .find_map(|key| value[*key].as_str().filter(|text| !text.is_empty()))
                .map(str::to_owned)
        };
        // Recorded actions without a title carry their type instead.
        if let Some(title) = named(cue).filter(|title| title != kind) {
            return title;
        }
        if !action.is_object() {
            return self
                .slide(cue)
                .map(|(_, slide)| {
                    ["label", "content"]
                        .iter()
                        .find_map(|key| slide[*key].as_str().filter(|text| !text.is_empty()))
                        .map_or_else(|| slide_authoring::label(slide), str::to_owned)
                })
                .unwrap_or_default();
        }
        let target = action["targetId"].as_str().unwrap_or("");
        let found = if kind == "media" {
            media.get(target).and_then(|asset| named(asset))
        } else {
            let workspace = &self.runtime.content.read(cx).workspace;
            super::super::validate::target_options(workspace, kind, "")
                .iter()
                .find(|option| option["id"] == target)
                .and_then(named)
        };
        found.unwrap_or_else(|| kind.to_owned())
    }

    fn slide(&self, cue: &Value) -> Option<(usize, &Value)> {
        self.item["slides"]
            .as_array()?
            .iter()
            .enumerate()
            .find(|(_, slide)| slide["id"] == cue["cueId"] || slide["sourceCueId"] == cue["cueId"])
    }

    fn cue_color(&self, cue: &Value, lane: &str, cx: &App) -> Option<gpui::Rgba> {
        if lane != "slides" {
            return (lane == "media").then_some(cx.theme().colors.accent);
        }
        let slides = self.item["slides"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let (index, _) = self.slide(cue)?;
        let group = crate::cues::model::effective_group(slides, index);
        let output = self.runtime.output.read(cx);
        let setting = output
            .snapshot
            .as_ref()
            .map_or(&Value::Null, |snapshot| &snapshot["groupSettings"][&group]);
        Some(crate::cues::model::group_style(&group, setting, slides, cx).1)
    }

    fn block(
        &self,
        block: &Block,
        lane: &str,
        media: &HashMap<&str, &Value>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *cx.theme();
        let index = block.index;
        let label = self
            .cue_label(block.cue, media, cx)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let color = self
            .cue_color(block.cue, lane, cx)
            .unwrap_or(theme.colors.border_strong);
        let width = px(((block.end - block.start) * self.scale) as f32).max(theme.metrics.space_sm);
        let icon = match lane {
            "slides" => None,
            _ => block.cue["action"]["type"]
                .as_str()
                .map(action_palette::icon),
        };
        let start = block.start;
        div()
            .id(format!("timeline-cue-{index}"))
            .debug_selector(move || format!("timeline-cue-{index}"))
            .absolute()
            .left(px((start * self.scale) as f32))
            .top_0()
            .bottom_0()
            // An action is a moment, so it only takes the space of its label.
            .map(|el| {
                if lane == "actions" {
                    el.max_w(width)
                } else {
                    el.w(width)
                }
            })
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(theme.metrics.space_2xs)
            .px(theme.metrics.space_2xs)
            .bg(color.opacity(0.3))
            .border_l_2()
            .border_color(color)
            .when(self.selected == Some(index), |el| {
                el.border_2().border_color(theme.colors.selected)
            })
            .text_size(theme.metrics.font_xs)
            .text_color(theme.colors.text)
            .cursor_pointer()
            .children(icon.map(|name| {
                div().flex_none().child(
                    orbit_ui::icon(name)
                        .size(theme.metrics.space_md)
                        .text_color(theme.colors.text),
                )
            }))
            .child(div().min_w_0().truncate().child(label.clone()))
            .when(self.drag.is_none(), |el| {
                el.tooltip(tooltip_text(format!(
                    "{label} · {}",
                    form::format_precise_time(start)
                )))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.focus, cx);
                    this.selected = Some(index);
                    this.fields_open |= event.click_count >= 2;
                    this.form.refresh();
                    if this.editable(cx) {
                        this.drag = Some(Drag::Cue {
                            index,
                            grab: this.time_at(event.position.x) - start,
                            origin: event.position.x,
                            moved: false,
                        });
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.focus, cx);
                    this.selected = Some(index);
                    this.form.refresh();
                    this.menu = Some(Menu {
                        position: event.position,
                        seconds: this.time_at(event.position.x),
                        cue: Some(index),
                    });
                    cx.notify();
                }),
            )
    }

    fn soundtrack_lane(&self, title: Option<String>, visible: (f64, f64), cx: &App) -> gpui::Div {
        let theme = *cx.theme();
        let t = Runtime::translator(cx);
        let scale = self.scale;
        let length = self.waveform["durationSeconds"].as_f64().unwrap_or(0.);
        let bars = self.waveform["peaks"]
            .as_array()
            .filter(|peaks| !peaks.is_empty() && length > 0.)
            .map(|peaks| {
                const STEP: f64 = 2.;
                let first = (visible.0 * scale / STEP).floor().max(0.) as usize;
                let last = (visible.1.min(length) * scale / STEP).ceil() as usize;
                let peak_at =
                    |bar: usize| (bar as f64 * STEP / scale / length * peaks.len() as f64) as usize;
                (first..last)
                    .map(|bar| {
                        // The loudest peak under the bar, so short hits stay visible when zoomed out.
                        let from = peak_at(bar).min(peaks.len() - 1);
                        let to = peak_at(bar + 1).clamp(from + 1, peaks.len());
                        let peak = peaks[from..to]
                            .iter()
                            .filter_map(Value::as_f64)
                            .fold(0., f64::max);
                        (px((bar as f64 * STEP) as f32), peak as f32)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let color = theme.colors.accent;
        div()
            .when(length > 0. && title.is_some(), |lane| {
                lane.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px((length * scale) as f32))
                        .bg(theme.colors.accent_soft),
                )
                .child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            for (x, peak) in &bars {
                                let height = (bounds.size.height * *peak).max(px(1.));
                                let origin = gpui::point(
                                    bounds.left() + *x,
                                    bounds.center().y - height / 2.,
                                );
                                let bar = gpui::Bounds::new(origin, gpui::size(px(1.), height));
                                window.paint_quad(gpui::fill(bar, color));
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .child(self.lane_hint(
                title.unwrap_or_else(|| t.t("automation.timeline.dropSoundtrack")),
                cx,
            ))
    }

    /// A label that stays at the left edge of the viewport while the tracks scroll.
    fn lane_hint(&self, text: String, cx: &App) -> gpui::Div {
        let metrics = cx.theme().metrics;
        div()
            .absolute()
            .left(-self.scrolled + metrics.space_xs)
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .text_size(metrics.font_xs)
            .text_color(cx.theme().colors.text_muted)
            .child(text)
    }

    fn ruler(&self, duration: f64, visible: (f64, f64), cx: &mut Context<Self>) -> gpui::Div {
        let theme = *cx.theme();
        let scale = self.scale;
        let spacing = f64::from(f32::from(theme.metrics.control_height * 2.));
        let step = [
            1., 2., 5., 10., 15., 30., 60., 120., 300., 600., 1800., 3600., 7200.,
        ]
        .into_iter()
        .find(|step| step * scale >= spacing)
        .unwrap_or(14400.);
        let tick = step / 4.;
        let first = (visible.0 / tick - 4.).floor().max(0.) as usize;
        let last = (visible.1.min(duration) / tick).floor() as usize;
        div()
            .debug_selector(|| "timeline-ruler".into())
            .relative()
            .w_full()
            .h(theme.metrics.row_height)
            .overflow_hidden()
            .bg(theme.colors.panel_bg_strong)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.focus, cx);
                    if this.editable(cx) {
                        this.drag = Some(Drag::Playhead);
                        this.form
                            .set("position", json!(this.time_at(event.position.x)));
                        cx.notify();
                    }
                }),
            )
            .children((first..=last).map(|index| {
                let seconds = index as f64 * tick;
                let major = index % 4 == 0;
                div()
                    .absolute()
                    .left(px((seconds * scale) as f32))
                    .bottom_0()
                    .h(if major {
                        theme.metrics.row_height
                    } else {
                        theme.metrics.space_xs
                    })
                    .border_l_1()
                    .border_color(theme.colors.border_strong)
                    .when(major, |mark| {
                        mark.pl(theme.metrics.space_2xs)
                            .text_size(theme.metrics.font_xs)
                            .text_color(theme.colors.text_muted)
                            .child(transport::clock(seconds))
                    })
            }))
    }

    fn tracks(&mut self, head: f64, duration: f64, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let t = Runtime::translator(cx);
        let recording = self.recording(cx);
        let editable = self.editable(cx);
        let scale = self.scale;
        let viewport = self.scroll.bounds().size.width;
        let from = f64::from(f32::from(-self.scrolled)) / scale;
        let shown = if viewport > px(0.) {
            f64::from(f32::from(viewport)) / scale
        } else {
            duration
        };
        let visible = (from, from + shown);
        let workspace = self.runtime.content.read(cx).workspace.clone();
        let media = by_id(&workspace["media"], ["id", "sourceId"]);
        let timeline = self.form.draft["timeline"].clone();
        let at = |seconds: f64| px((seconds * scale) as f32);
        let mut tracks = div()
            .id("timeline-surface")
            .debug_selector(|| "timeline-surface".into())
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(at(duration))
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, window, cx| {
                if event.modifiers.secondary(cx) {
                    cx.stop_propagation();
                    let delta = event.delta.pixel_delta(window.line_height());
                    this.zoom_anchor = Some(event.position.x);
                    this.zoom_by(f32::from(delta.y) / 1000., window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    this.selected = None;
                    this.fields_open = false;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.menu = Some(Menu {
                        position: event.position,
                        seconds: this.time_at(event.position.x),
                        cue: None,
                    });
                    cx.notify();
                }),
            )
            .child(self.ruler(duration, visible, cx));
        for (lane, _) in LANES {
            let row = div()
                .debug_selector(move || format!("timeline-lane-{lane}"))
                .relative()
                .w_full()
                .h(theme.metrics.control_height)
                .overflow_hidden()
                .border_t_1()
                .border_color(theme.colors.border);
            let row = if lane == "soundtrack" {
                let title = timeline["soundtrackMediaId"]
                    .as_str()
                    .and_then(|id| media.get(id))
                    .and_then(|asset| asset["title"].as_str())
                    .map(str::to_owned);
                row.child(
                    self.soundtrack_lane(title, visible, cx)
                        .relative()
                        .size_full(),
                )
            } else {
                let blocks = blocks(&timeline, lane, &media, duration);
                let hint = (lane == "media" && blocks.is_empty())
                    .then(|| self.lane_hint(t.t("automation.timeline.dropMedia"), cx));
                let blocks: Vec<_> = blocks
                    .iter()
                    .filter(|block| block.end >= visible.0 && block.start <= visible.1)
                    .map(|block| self.block(block, lane, &media, cx).into_any_element())
                    .collect();
                row.children(hint).children(blocks)
            };
            tracks = tracks.child(row);
        }
        let line = |seconds: f64, color: gpui::Rgba| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(at(seconds))
                .w(px(1.))
                .bg(color)
        };
        let has_drag = cx.has_active_drag();
        let drop = self
            .drop_at
            .as_ref()
            .filter(|drop| drop.slides || has_drag)
            .map(|drop| {
                line(drop.seconds, theme.colors.accent)
                    .w(theme.metrics.space_2xs)
                    .debug_selector(|| "timeline-drop".into())
            });
        tracks = tracks
            .child(
                line(
                    head.clamp(0., duration),
                    if recording {
                        theme.colors.live
                    } else {
                        theme.colors.text_strong
                    },
                )
                .debug_selector(|| "timeline-playhead-marker".into()),
            )
            .children(drop);
        let view = cx.weak_entity();
        let (moving, dragging) = (view.clone(), self.drag.is_some());
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .id("timeline-tracks")
                    .debug_selector(|| "timeline-tracks".into())
                    .size_full()
                    .flex()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .on_drag_move::<AssetDrag>(cx.listener(|this, event, _, cx| {
                        this.drag_over(event, cx);
                    }))
                    .on_drag_move::<action_palette::Drag>(cx.listener(|this, event, _, cx| {
                        this.drag_over(event, cx);
                    }))
                    .on_drag_move::<MacroDrag>(cx.listener(|this, event, _, cx| {
                        this.drag_over(event, cx);
                    }))
                    .when(editable, |el| {
                        el.on_drop(cx.listener(|this, drag: &AssetDrag, window, cx| {
                            this.drop_media(drag, window.mouse_position().x, cx);
                        }))
                        .on_drop(
                            cx.listener(|this, drag: &action_palette::Drag, window, cx| {
                                if drag.workspace == this.path {
                                    let seconds = this.time_at(window.mouse_position().x);
                                    let cue = json!({"action": drag.choice.draft()});
                                    this.add_cues(seconds, vec![cue], cx);
                                    this.fields_open = true;
                                }
                            }),
                        )
                        .on_drop(cx.listener(
                            |this, drag: &MacroDrag, window, cx| {
                                let seconds = this.time_at(window.mouse_position().x);
                                let mut action = action_palette::Choice::Action("macro").draft();
                                action["targetId"] = json!(drag.id);
                                this.add_cues(seconds, vec![json!({"action": action})], cx);
                            },
                        ))
                    })
                    .child(tracks),
            )
            .child(
                gpui::canvas(
                    move |bounds, window, _| {
                        // The scale follows the measured width, which is known after layout.
                        if (bounds.size.width - viewport).abs() > px(0.5) {
                            window.on_next_frame(move |_, cx| {
                                view.update(cx, |_, cx| cx.notify()).ok();
                            });
                        }
                    },
                    move |_, _, window, _| {
                        if !dragging {
                            return;
                        }
                        let ending = moving.clone();
                        window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                moving
                                    .update(cx, |this, cx| {
                                        if event.pressed_button == Some(MouseButton::Left) {
                                            this.drag_move(event.position.x, cx);
                                        } else {
                                            this.drag_end(cx);
                                        }
                                    })
                                    .ok();
                            }
                        });
                        window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Capture
                                && event.button == MouseButton::Left
                            {
                                ending.update(cx, |this, cx| this.drag_end(cx)).ok();
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(Scrollbar::horizontal("timeline-scroll", &self.scroll))
    }

    fn menu_element(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let menu = self.menu.as_ref()?;
        let t = Runtime::translator(cx);
        let owner = cx.weak_entity();
        let disabled = !self.editable(cx);
        let seconds = menu.seconds;
        let command = |label: String, run: Command| {
            let owner = owner.clone();
            MenuItem::new(label)
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    owner.update(cx, |this, cx| run(this, cx)).ok();
                })
        };
        let slides = slide_authoring::targets(&self.item)
            .into_iter()
            .enumerate()
            .map(|(index, (id, label))| {
                let label = label.lines().next().unwrap_or("");
                command(
                    format!("{}: {label}", index + 1),
                    Box::new(move |this, cx| {
                        this.add_cues(seconds, vec![json!({"cueId": id})], cx);
                    }),
                )
                .into()
            })
            .collect::<Vec<_>>();
        let mut entries = vec![
            MenuEntry::Submenu {
                label: t.t("automation.timeline.add.slides").into(),
                disabled: disabled || slides.is_empty(),
                entries: slides,
            },
            command(
                t.t("automation.timeline.add.actions"),
                Box::new(move |this, cx| {
                    let action = action_list::new_action(uuid::Uuid::new_v4().to_string());
                    this.add_cues(seconds, vec![json!({"action": action})], cx);
                    this.fields_open = true;
                }),
            )
            .into(),
        ];
        if let Some(index) = menu.cue {
            entries.extend([
                MenuEntry::Separator,
                command(
                    t.t("common.edit"),
                    Box::new(move |this, cx| {
                        this.selected = Some(index);
                        this.fields_open = true;
                        cx.notify();
                    }),
                )
                .into(),
                command(
                    t.t("automation.timeline.moveToPlayhead"),
                    Box::new(move |this, cx| {
                        let end = (this.duration() - 0.001).max(0.);
                        let seconds = this.head(cx).clamp(0., end);
                        this.form.set(
                            &format!("timeline.cues.{index}.timeSeconds"),
                            json!(rounded_time(seconds)),
                        );
                        this.form.refresh();
                        cx.notify();
                    }),
                )
                .into(),
                command(
                    t.t("common.delete"),
                    Box::new(move |this, cx| this.remove_cue(index, cx)),
                )
                .meta("Delete")
                .into(),
            ]);
        }
        Some(ContextMenu::new(
            "timeline-context",
            menu.position,
            entries,
            move |_, _, cx| {
                owner
                    .update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify();
                    })
                    .ok();
            },
        ))
    }

    fn head(&self, cx: &App) -> f64 {
        let transport = &self.runtime.output.read(cx).live["timelineTransport"];
        if transport["itemId"] == self.item["id"] && !matches!(self.drag, Some(Drag::Playhead)) {
            playhead(
                transport,
                &self.item["timeline"],
                super::super::announcements::now_ms(),
            )
        } else {
            self.form.draft["position"].as_f64().unwrap_or(0.)
        }
    }

    /// The fields of the selected cue.
    fn cue_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let index = self.selected.filter(|_| self.fields_open)?;
        let cue = self.form.draft["timeline"]["cues"].get(index)?.clone();
        let t = Runtime::translator(cx);
        let metrics = cx.theme().metrics;
        let path = format!("timeline.cues.{index}");
        let mut specs = vec![
            Spec::new(
                format!("{path}.timeSeconds"),
                t.t("automation.timeline.time"),
                Kind::PreciseTime,
            ),
            Spec::new(
                format!("{path}.title"),
                t.t("automation.macros.name"),
                Kind::Text,
            ),
        ];
        if cue["action"].is_object() {
            let workspace = self.runtime.content.read(cx).workspace.clone();
            specs.extend(action_list::specs(
                &format!("{path}.action"),
                &cue["action"],
                &workspace,
                "",
                t,
            ));
        } else {
            specs.push(Spec::new(
                format!("{path}.cueId"),
                t.t("automation.timeline.cue"),
                Kind::Choice(slide_authoring::targets(&self.item)),
            ));
        }
        let editable = self.editable(cx);
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(metrics.space_sm)
                .children(specs.iter().map(|spec| {
                    div().w(metrics.control_height * 9.).child(self.form.field(
                        "timeline-cue",
                        spec,
                        form,
                        window,
                        cx,
                    ))
                }))
                .child(
                    ActionButton::new("timeline-remove-cue", t.t("common.delete"))
                        .compact()
                        .disabled(!editable)
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_cue(index, cx))),
                ),
        )
    }

    fn controls(
        &mut self,
        head: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = Runtime::translator(cx);
        let theme = *cx.theme();
        let transport = self.runtime.output.read(cx).live["timelineTransport"].clone();
        let active = transport["itemId"] == self.item["id"];
        let recording = self.recording(cx);
        let now = super::super::announcements::now_ms();
        let finished = active
            && !recording
            && self.item["timeline"]["loop"] != true
            && self.item["timeline"]["durationSeconds"]
                .as_f64()
                .is_some_and(|end| position(&transport, now) >= end);
        let running = active && !finished && transport["startedAtMs"].is_number();
        let blocked = self.saving || self.retired;
        let dirty = self.form.draft["timeline"] != self.item["timeline"];
        let mut buttons = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(theme.metrics.space_2xs)
            .child(
                IconButton::new(
                    "timeline-rewind",
                    "player-skip-back",
                    t.t("automation.timeline.rewind"),
                )
                .variant(ButtonVariant::Soft)
                .disabled(blocked || recording)
                .on_click(cx.listener(|this, _, _, cx| this.seek(0., cx))),
            );
        let play = if running {
            ("pause", "player-pause", false)
        } else if active && !finished && !recording && !dirty {
            ("resume", "player-play", false)
        } else {
            ("play", "player-play", false)
        };
        for (name, icon, disabled) in [
            play,
            ("record", "player-record", recording || running),
            ("stop", "player-stop", !active),
        ] {
            buttons = buttons.child(
                IconButton::new(
                    format!("timeline-{name}"),
                    icon,
                    t.t(&format!("automation.timeline.{name}")),
                )
                .variant(if name == "record" && recording {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Soft
                })
                .disabled(disabled || (blocked && name != "stop"))
                .on_click(cx.listener(move |this, _, _, cx| this.control(name, cx))),
            );
        }
        let repeat = self.form.draft["timeline"]["loop"] == true;
        buttons = buttons
            .child(
                IconButton::new(
                    "timeline-repeat",
                    "rotate-clockwise",
                    t.t("automation.timeline.repeat"),
                )
                .variant(ButtonVariant::Soft)
                .selected(repeat)
                .disabled(blocked || recording || running)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.form.set("timeline.loop", json!(!repeat));
                    cx.notify();
                })),
            )
            .child(
                IconButton::new("timeline-add", "plus", t.t("automation.timeline.add"))
                    .variant(ButtonVariant::Soft)
                    .disabled(blocked || recording)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.menu = Some(Menu {
                            position: window.mouse_position(),
                            seconds: rounded_time(this.head(cx)),
                            cue: None,
                        });
                        cx.notify();
                    })),
            );
        let follow = Spec::new(
            "timeline.timecodeEnabled",
            t.t("automation.timecode.title"),
            Kind::Check,
        )
        .seed("timeline.timecodeOffsetSeconds", json!(0));
        let mut controls = div()
            .debug_selector(|| "timeline-transport".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme.metrics.space_sm)
            .px(theme.metrics.space_xs)
            .py(theme.metrics.space_2xs)
            .bg(theme.colors.panel_bg_soft)
            .child(buttons)
            .child(
                div()
                    .debug_selector(|| "timeline-playhead".into())
                    .w(theme.metrics.control_height * 2.5)
                    .text_color(if recording {
                        theme.colors.live
                    } else {
                        theme.colors.text
                    })
                    .text_size(theme.metrics.font_sm)
                    .child(format!(
                        "{}.{}",
                        form::format_time(head),
                        (head * 10.) as i64 % 10
                    )),
            )
            .child(self.form.field("timeline", &follow, form, window, cx));
        if self.form.draft["timeline"]["timecodeEnabled"] == true {
            let mut offset = Spec::new(
                "timeline.timecodeOffsetSeconds",
                t.t("automation.timecode.start"),
                Kind::PreciseTime,
            );
            offset.bare = true;
            let status = cx
                .try_global::<super::super::timecode::Chase>()
                .map_or(&Value::Null, |chase| &chase.status);
            let status = super::super::timecode::status_label(status, t);
            controls = controls
                .child(
                    div()
                        .id("timeline-timecode-offset")
                        .w(theme.metrics.control_height * 4.)
                        .tooltip(tooltip_text(t.t("automation.timecode.start")))
                        .child(self.form.field("timeline", &offset, form, window, cx)),
                )
                .child(
                    div()
                        .text_color(theme.colors.text_muted)
                        .text_size(theme.metrics.font_xs)
                        .child(status),
                );
        }
        let duration = Spec::new(
            "timeline.durationSeconds",
            t.t("automation.timeline.duration"),
            Kind::PreciseTime,
        );
        controls
            .child(
                div()
                    .w(theme.metrics.control_height * 5.5)
                    .child(self.form.field("timeline", &duration, form, window, cx)),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(theme.metrics.space_xs)
                    .child(
                        div()
                            .w(theme.metrics.control_height * 4.)
                            .debug_selector(|| "timeline-zoom".into())
                            .child(
                                RangeInput::new(&self.zoom).label(t.t("automation.timeline.zoom")),
                            ),
                    )
                    .child(
                        IconButton::new(
                            "timeline-timecode-input",
                            "clock",
                            t.t("automation.timecode.settings"),
                        )
                        .on_click(|_, window, cx| {
                            let commands = cx
                                .global::<super::super::inputs::Commands>()
                                .commands
                                .clone();
                            commands.run("open-timecode", false, window, cx);
                        }),
                    )
                    .child(
                        IconButton::new("timeline-settings", "settings", t.t("settings.title"))
                            .selected(self.settings_open)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_open = !this.settings_open;
                                cx.notify();
                            })),
                    )
                    .when(dirty, |el| {
                        el.child(
                            ActionButton::new("timeline-save", t.t("automation.macros.save"))
                                .compact()
                                .disabled(blocked)
                                .on_click(cx.listener(|this, _, _, cx| this.save(None, cx))),
                        )
                    }),
            )
    }

    fn settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Runtime::translator(cx);
        let metrics = cx.theme().metrics;
        let editable = self.editable(cx);
        let audio: Vec<_> = self.runtime.content.read(cx).workspace["media"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|asset| asset["type"] == "audio")
            .cloned()
            .collect();
        let soundtrack = Spec::new(
            "timeline.soundtrackMediaId",
            t.t("automation.timeline.soundtrack"),
            Kind::Choice(choices(&json!(audio), "title")),
        );
        let length = self.waveform["durationSeconds"]
            .as_f64()
            .filter(|length| *length > self.duration() && *length <= 86400.);
        let chosen = self.form.draft["timeline"]["soundtrackMediaId"].is_string();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(metrics.space_sm)
            .child(div().w(metrics.control_height * 12.).child(self.form.field(
                "timeline",
                &soundtrack,
                form,
                window,
                cx,
            )))
            .when(chosen, |el| {
                el.child(
                    ActionButton::new(
                        "timeline-remove-soundtrack",
                        t.t("automation.timeline.soundtrackNone"),
                    )
                    .compact()
                    .disabled(!editable)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(timeline) = this.form.draft["timeline"].as_object_mut() {
                            timeline.remove("soundtrackMediaId");
                        }
                        this.form.refresh();
                        cx.notify();
                    })),
                )
            })
            .when_some(length, |el, length| {
                el.child(
                    ActionButton::new(
                        "timeline-fit-soundtrack",
                        t.t("automation.timeline.fitSoundtrack"),
                    )
                    .compact()
                    .disabled(!editable)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.form.set("timeline.durationSeconds", json!(length));
                        this.form.refresh();
                        cx.notify();
                    })),
                )
            })
    }
}

impl Render for Timeline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Runtime::translator(cx);
        let theme = *cx.theme();
        self.waveform(cx);
        let duration = self.duration();
        let head = self.head(cx);
        self.place_view(head, duration, window, cx);
        let gutter = div()
            .flex_none()
            .w(theme.metrics.control_height)
            .bg(theme.colors.panel_bg_strong)
            .border_r_1()
            .border_color(theme.colors.border)
            .child(div().h(theme.metrics.row_height))
            .children(LANES.map(|(lane, icon)| {
                let label = t.t(&format!("automation.timeline.lane.{lane}"));
                div()
                    .id(format!("timeline-track-label-{lane}"))
                    .h(theme.metrics.control_height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_t_1()
                    .border_color(theme.colors.border)
                    .aria_label(label.clone())
                    .tooltip(tooltip_text(label))
                    .child(orbit_ui::icon(icon).text_color(theme.colors.text_muted))
            }));
        let height = theme.metrics.row_height
            + theme.metrics.control_height * LANES.len() as f32
            + theme.metrics.scrollbar_width();
        let tracks = self.tracks(head, duration, cx);
        let controls = self.controls(head, window, cx);
        let settings = self.settings_open.then(|| self.settings(window, cx));
        let fields = self.cue_fields(window, cx);
        let menu = self.menu_element(cx);
        div()
            .id("timeline-body")
            .debug_selector(|| "timeline-body".into())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if orbit_ui::controls::text_entry_focused(window) {
                    return;
                }
                if matches!(event.keystroke.key.as_str(), "delete" | "backspace") {
                    if let Some(index) = this.selected {
                        this.remove_cue(index, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .flex()
            .flex_col()
            .gap(theme.metrics.space_xs)
            .flex_none()
            .w_full()
            .min_w_0()
            .max_h(window.viewport_size().height * 0.41)
            .overflow_y_scroll()
            .p(theme.metrics.space_xs)
            .border_b_1()
            .border_color(theme.colors.border)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w_full()
                    .h(height)
                    .bg(theme.colors.field_bg)
                    .child(gutter)
                    .child(tracks),
            )
            .child(controls)
            .children(settings)
            .children(fields)
            .children(menu)
            .when(!self.status.is_empty(), |el| {
                el.child(
                    div()
                        .id("timeline-status")
                        .role(gpui::Role::Alert)
                        .child(t.t(&self.status)),
                )
            })
    }
}
