use super::*;
use gpui::{AnyElement, DragMoveEvent, MouseButton, MouseDownEvent};
use orbit_ui::controls::{list_row_without_hover, ContextMenu, MenuItem};

type OnTimerSaved = Box<dyn FnOnce(&mut Panels, Value, &mut Context<Panels>)>;

pub(super) struct TimerMutation {
    pub mutation: Value,
    pub then: OnTimerSaved,
}

pub(super) struct TimerEdit {
    form: Form,
    original: Value,
    attempted: Option<Value>,
}

fn timer_form(edit: &mut TimerEdit) -> &mut Form {
    &mut edit.form
}

#[derive(Clone)]
struct TimerDrag(String);

impl Panels {
    pub(super) fn open_timer(&mut self, id: &str, focus_title: bool, cx: &mut Context<Self>) {
        let workspace = self.workspace(cx);
        let Some(timer) = workspace["countdownTimers"]
            .as_array()
            .and_then(|timers| timers.iter().find(|timer| timer["id"] == id))
        else {
            return;
        };
        let edit = self.timer_edits.entry(id.to_owned()).or_insert_with(|| {
            let edit = cx.new(|_| {
                let mut form = Form::default();
                form.reset(timer.clone());
                TimerEdit {
                    form,
                    original: timer.clone(),
                    attempted: None,
                }
            });
            cx.observe(&edit, |_, _, cx| cx.notify()).detach();
            edit
        });
        if focus_title {
            edit.update(cx, |edit, _| edit.form.request_focus("name"));
        }
        self.timer_expanded = Some(id.to_owned());
        cx.notify();
    }

    pub(super) fn remove_timer(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_owned();
        self.mutate_timer(
            json!({"type": "delete", "timerId": id}),
            move |this, _, _| {
                this.timer_edits.remove(&id);
                if this.timer_expanded.as_ref() == Some(&id) {
                    this.timer_expanded = None;
                }
            },
            cx,
        );
    }

    pub(super) fn poll_timers(&mut self, cx: &mut Context<Self>) {
        if self.timer_active.is_some() {
            return;
        }
        if let Some(pending) = self.timer_mutations.pop_front() {
            self.send_timer(pending, cx);
            return;
        }
        let workspace = self.workspace(cx);
        let timers = workspace["countdownTimers"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let pending = self.timer_edits.iter().find_map(|(id, entity)| {
            let original = timers.iter().find(|timer| timer["id"] == id.as_str())?;
            let edit = entity.read(cx);
            let mut draft = edit.form.draft.clone();
            let name = draft["name"].as_str().unwrap_or("").trim();
            draft["name"] = if name.is_empty() {
                original["name"].clone()
            } else {
                json!(name)
            };
            // Only write fields edited here. External changes to other fields keep their saved value.
            let mut patch = editors::timer_patch(&edit.original, &draft)?;
            patch
                .as_object_mut()?
                .retain(|key, value| original[key.as_str()] != *value);
            (!patch.as_object()?.is_empty() && edit.attempted.as_ref() != Some(&patch))
                .then(|| (id.clone(), patch, entity.clone()))
        });
        if let Some((id, patch, edit)) = pending {
            edit.update(cx, |edit, _| edit.attempted = Some(patch.clone()));
            let renamed_only = patch
                .as_object()
                .is_some_and(|patch| patch.keys().all(|key| key == "name"));
            self.mutate_timer(
                json!({"type": "update", "timerId": id, "patch": patch}),
                move |this, response, cx| {
                    if !renamed_only {
                        let action = json!({"type": "timer-definition", "targetId": id});
                        crate::cues::actions::share_action(&this.runtime, action, cx);
                    }
                    let Some(saved) = response["workspace"]["countdownTimers"]
                        .as_array()
                        .and_then(|timers| timers.iter().find(|timer| timer["id"] == id))
                    else {
                        return;
                    };
                    edit.update(cx, |edit, _| {
                        if let Some(fields) = edit.attempted.take() {
                            for (field, _) in fields.as_object().into_iter().flatten() {
                                edit.original[field] = saved[field].clone();
                            }
                        }
                    });
                },
                cx,
            );
        } else {
            self.timer_edits.retain(|id, edit| {
                let edit = edit.read(cx);
                self.timer_expanded.as_ref() == Some(id)
                    || editors::timer_patch(&edit.original, &edit.form.draft).is_some()
            });
        }
    }

    fn control_timer(&mut self, id: &str, command: &'static str, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let action = Self::action(Panel::Timers, id, command, &Value::Null);
        super::super::timeline::record_operator(&runtime, std::slice::from_ref(&action), cx);
        crate::cues::actions::share_action(&runtime, action, cx);
        super::super::timeline::suppress_operator(true, cx);
        let path = runtime.content.read(cx).workspace_path.clone();
        let (host, scope, id) = (runtime.host.clone(), path.clone(), id.to_owned());
        let reply = runtime
            .lanes
            .operator(move || host.execute_operator_timer(&scope, &id, command));
        cx.spawn(async move |_, cx| {
            let result = reply
                .await
                .unwrap_or_else(|_| Err("The operator command worker stopped.".into()));
            cx.update(|cx| {
                super::super::timeline::suppress_operator(false, cx);
                if runtime.content.read(cx).workspace_path != path {
                    return;
                }
                match result {
                    Ok(patch) => runtime.output.update(cx, |output, cx| {
                        if let Err(error) = output.accept_native_patch(&patch) {
                            output.error = Some(error);
                        }
                        cx.notify();
                    }),
                    Err(error) => crate::cues::actions::error(&runtime, cx, error),
                }
            });
        })
        .detach();
        self.poll_timers(cx);
    }

    fn timer_context_menu(&self, cx: &Context<Self>) -> Option<ContextMenu> {
        let (id, point) = self.timer_menu.clone()?;
        let owner = cx.weak_entity();
        let delete = owner.clone();
        let label = Runtime::translator(cx).t("common.delete");
        Some(ContextMenu::new(
            "timer-menu",
            point,
            vec![MenuItem::new(label)
                .on_click(move |_, _, cx| {
                    let _ = delete.update(cx, |this, cx| this.remove_timer(&id, cx));
                })
                .into()],
            move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.timer_menu = None;
                    cx.notify();
                });
            },
        ))
    }

    pub(super) fn timers_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = Runtime::translator(cx);
        let theme = *cx.theme();
        let m = theme.metrics;
        let workspace = self.workspace(cx);
        let mut timers: Vec<_> = workspace["countdownTimers"]
            .as_array()
            .into_iter()
            .flatten()
            .collect();
        for mutation in self
            .timer_active
            .iter()
            .chain(self.timer_mutations.iter().map(|pending| &pending.mutation))
        {
            let Some(from) = timers
                .iter()
                .position(|timer| timer["id"] == mutation["timerId"])
            else {
                continue;
            };
            if mutation["type"] == "delete" {
                timers.remove(from);
            } else if mutation["type"] == "reorder"
                && timers
                    .iter()
                    .any(|timer| timer["id"] == mutation["targetTimerId"])
            {
                let timer = timers.remove(from);
                if let Some(to) = timers
                    .iter()
                    .position(|timer| timer["id"] == mutation["targetTimerId"])
                {
                    timers.insert(to + usize::from(mutation["placement"] == "after"), timer);
                } else {
                    timers.insert(from, timer);
                }
            }
        }
        let live = self.runtime.output.read(cx).live.clone();
        let now = super::super::announcements::now_ms();
        let disabled = self.runtime.content.read(cx).workspace_path.is_empty();
        let mut list = div()
            .id("timer-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.timer_scroll)
            .on_drag_move::<TimerDrag>(cx.listener(|this, _, _, cx| {
                if this.timer_drop.take().is_some() {
                    cx.notify();
                }
            }));
        if timers.is_empty() {
            list = list.child(EmptyState::new(t.t("timer.empty")));
        }
        for timer in timers {
            let Some(id) = timer["id"].as_str() else {
                continue;
            };
            let id = id.to_owned();
            let edit = self.timer_edits.get(&id).cloned();
            let expanded = self.timer_expanded.as_ref() == Some(&id);
            let draft = edit
                .as_ref()
                .map(|edit| &edit.read(cx).form.draft)
                .unwrap_or(timer);
            let title = draft["name"]
                .as_str()
                .filter(|name| !name.trim().is_empty())
                .or_else(|| timer["name"].as_str())
                .unwrap_or_default()
                .to_owned();
            let run = &live["countdownTimerRuns"][&id];
            let elapsed = draft["type"] == "elapsed";
            let target = draft["type"] == "countdown-to-time";
            let shown = if draft["durationSeconds"].is_null() && !target && !elapsed {
                timer
            } else {
                draft
            };
            let millis = super::super::countdown::milliseconds(shown, run, now);
            let running = run.is_object()
                && run["paused"] != true
                && (elapsed || millis > 0. || timer["allowsOverrun"] == true);
            let period = (target && !run.is_object())
                .then(|| super::super::form::ClockPeriod::from_timer(draft));
            let display = if let Some(period) = period {
                period.display_seconds(draft["targetTimeSeconds"].as_f64().unwrap_or_default())
                    * 1000.
            } else {
                millis
            };
            let value = super::super::countdown::display(display);
            let positive = value.trim_start_matches('\u{2212}');
            let clock = if positive.matches(':').count() == 1 {
                format!(
                    "{}00:{positive:0>5}",
                    if display < 0. { "\u{2212}" } else { "" }
                )
            } else {
                value
            };
            let clock = period.map_or(clock.clone(), |period| {
                format!("{clock} {}", period.label(t))
            });
            let timer_type = t.t(if elapsed {
                "timer.type.elapsed"
            } else if target {
                "timer.type.countdownToTime"
            } else {
                "timer.type.countdown"
            });
            let summary = div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(m.space_xs)
                .text_color(theme.colors.text_muted)
                .debug_selector({
                    let id = id.clone();
                    move || format!("timer-summary-{id}")
                })
                .child(
                    orbit_ui::icon(if target { "clock-play" } else { "clock" })
                        .size(m.font_sm)
                        .flex_none(),
                )
                .child(div().truncate().child(timer_type))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.colors.text_strong)
                        .child(clock),
                );
            let (expand_id, context_id, drag_id, hover_id, drop_id) =
                (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
            let preview = MessageDrag {
                id: id.clone(),
                title: title.clone(),
            };
            let label = if expanded {
                edit.as_ref().map(|edit| {
                    edit.update(cx, |edit, cx| {
                        let mut spec = super::super::form::Spec::new(
                            "name",
                            t.t("timer.name"),
                            super::super::form::Kind::Text,
                        );
                        spec.bare = true;
                        edit.form
                            .field(&format!("timer-{id}"), &spec, timer_form, window, cx)
                    })
                })
            } else {
                None
            };
            let mut row = list_row_without_hover(SharedString::from(format!("timer-row-{id}")), expanded && !running, cx)
                .when(running, |row| row.bg(theme.colors.panel_bg.blend(theme.colors.success.opacity(0.25))))
                .when(!expanded && !running, |row| row.hover(|style| style.bg(theme.colors.accent_soft)))
                .debug_selector({ let id = id.clone(); move || format!("timer-row-{id}") })
                .relative().h_auto().py(m.space_xs).border_b_1().border_color(theme.colors.border_soft)
                .cursor_grab()
                .on_drag(TimerDrag(drag_id), move |_, _, _, cx| cx.new(|_| preview.clone()))
                .on_drag_move::<TimerDrag>(cx.listener(move |this, event: &DragMoveEvent<TimerDrag>, _, cx| {
                    if !event.bounds.contains(&event.event.position) { return; }
                    cx.stop_propagation();
                    let next = (event.drag(cx).0 != hover_id).then(|| (hover_id.clone(), event.event.position.y > event.bounds.center().y));
                    if this.timer_drop != next { this.timer_drop = next; cx.notify(); }
                }))
                .on_drop::<TimerDrag>(cx.listener(move |this, source: &TimerDrag, _, cx| {
                    cx.stop_propagation();
                    if let Some((_, after)) = this.timer_drop.take().filter(|(id, _)| id == &drop_id) {
                        this.mutate_timer(json!({"type": "reorder", "timerId": source.0,
                            "targetTimerId": drop_id, "placement":if after { "after" } else { "before" }}), |_, _, _| {}, cx);
                    }
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.timer_menu = Some((context_id.clone(), event.position));
                    cx.notify();
                }))
                .when_some(self.timer_drop.as_ref().filter(|(target, _)| target == &id && cx.has_active_drag()),
                    |row, (_, after)| row.child(div().debug_selector(|| "timer-drop-line".into())
                        .absolute().left_0().right_0().h(m.space_2xs).bg(theme.colors.accent)
                        .when(*after, |line| line.bottom_0()).when(!*after, |line| line.top_0())))
                .child(IconButton::new(SharedString::from(format!("timer-expand-{id}")),
                    if expanded { "chevron-down" } else { "chevron-right" }, t.t("timer.expand"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.timer_expanded.as_ref() == Some(&expand_id) {
                            this.timer_expanded = None;
                        } else {
                            this.open_timer(&expand_id, false, cx);
                        }
                        this.poll_timers(cx);
                        cx.notify();
                    })))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(m.space_2xs)
                    .child(label.unwrap_or_else(|| {
                        let name_id = id.clone();
                        div().id(SharedString::from(format!("timer-title-{id}")))
                            .truncate().child(title)
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                if event.click_count() >= 2 { this.open_timer(&name_id, true, cx); }
                            })).into_any_element()
                    }))
                    .child(summary));
            for (name, command, image, label) in [
                ("reset", "reset", "media-jump-start", "timer.reset"),
                (
                    "start",
                    if running { "stop" } else { "start" },
                    if running {
                        "player-pause"
                    } else {
                        "player-play"
                    },
                    if running {
                        "timer.pause"
                    } else {
                        "timer.start"
                    },
                ),
            ] {
                let target = id.clone();
                row = row.child(
                    IconButton::new(
                        SharedString::from(format!("{name}-{id}")),
                        image,
                        t.t(label),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.control_timer(&target, command, cx);
                    })),
                );
            }
            list = list.child(row);
            if let Some(edit) = edit.filter(|_| expanded) {
                let settings = edit.update(cx, |edit, cx| {
                    let mut section = div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .gap(m.space_2xs)
                        .px(m.space_lg)
                        .py(m.space_xs);
                    let label_width = m.control_height * 3.9;
                    let mut specs =
                        editors::timer_configuration_specs(&edit.form.draft, t).into_iter();
                    while let Some(mut spec) = specs.next() {
                        spec.label_width = Some(label_width);
                        let field =
                            edit.form
                                .field(&format!("timer-{id}"), &spec, timer_form, window, cx);
                        let field = if spec.path == "allowsOverrun" {
                            div()
                                .h(m.control_height_compact)
                                .flex()
                                .items_center()
                                .pl(label_width + m.space_sm)
                                .debug_selector({
                                    let id = id.clone();
                                    move || format!("timer-overrun-{id}")
                                })
                                .child(field)
                        } else {
                            let control_width =
                                m.control_height * if spec.path == "type" { 6. } else { 3.5 };
                            let control = div()
                                .flex_none()
                                .w(label_width + m.space_sm + control_width)
                                .max_w_full()
                                .child(field);
                            let mut row = div().flex().flex_wrap().gap(m.space_xs).child(control);
                            if spec.path == "targetTimeSeconds" {
                                if let Some(format) = specs.next() {
                                    row = row.child(div().w(m.control_height * 3.5).child(
                                        edit.form.field(
                                            &format!("timer-{id}"),
                                            &format,
                                            timer_form,
                                            window,
                                            cx,
                                        ),
                                    ));
                                }
                            }
                            row
                        };
                        section = section.child(field);
                    }
                    section
                });
                list = list.child(settings);
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                PanelHeader::new(t.t("timer.countdowns"))
                    .prominent()
                    .action(
                        IconButton::new("automation-new", "plus", t.t("timer.new"))
                            .large_icon()
                            .disabled(disabled)
                            .on_click(cx.listener(|this, _, _, cx| this.create_timer(cx))),
                    ),
            )
            .child(list)
            .children(self.status_line(t))
            .children(self.timer_context_menu(cx))
            .into_any_element()
    }
}
