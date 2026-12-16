//! The screen picker routes a temporary pattern through the output scene.
use super::rows::{group, setting_row, toggle_row};
use super::ui::Field;
use crate::output::preview::Source;
use gpui::{prelude::*, AnyElement, Context, SharedString, Window};

use orbit_ui::controls::{range_state, RangeInput, SliderEvent, SliderState};
use orbit_ui::controls::{ColorPicker, Select, SelectOption};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::ui::{muted, stack};
use super::view::SettingsView;

pub const KINDS: [&str; 10] = [
    "blend-grid",
    "color-bars",
    "focus",
    "gray-scale",
    "custom",
    "lines",
    "radar",
    "logo-bounce",
    "text",
    "audio-video-sync",
];

/// `createTestPattern`: the defaults follow ProPresenter's test pattern configuration.
fn create_pattern(kind: &str, t: Translator) -> Value {
    let motion = |extra: Value| {
        let mut base =
            json!({"kind": kind, "color": "#ffff00", "background": "#000000", "speed": 50});
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().cloned().unwrap_or_default());
        base
    };
    match kind {
        "audio-video-sync" => {
            json!({"kind":kind,"labels":[t.t("testPatterns.videoLate"),t.t("testPatterns.audioLate")]})
        }
        "blend-grid" => {
            json!({"kind": kind, "spacing": 40, "centerCircle": true, "centerLines": true, "inverted": false, "grid": true})
        }
        "focus" => json!({"kind": kind, "grid": true, "spacing": 40}),
        "custom" => json!({"kind": kind, "color": "#0000ff"}),
        "lines" => motion(json!({})),
        "radar" => motion(json!({"grid": true, "spacing": 40})),
        "logo-bounce" => json!({"kind": kind, "speed": 50}),
        "text" => json!({"kind": kind, "text": "Presenter Orbit", "font": "Arial"}),
        _ => json!({"kind": kind}),
    }
}

/// The screens a target names: every screen, every screen of a type, or one screen.
pub fn target_ids(configs: &Value, target: &str) -> Vec<String> {
    if target.is_empty() {
        return Vec::new();
    }
    configs
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(id, config)| target == "all" || target == id.as_str() || config["type"] == target)
        .map(|(id, _)| id.clone())
        .collect()
}

#[derive(Default)]
pub struct Patterns {
    speed: Option<gpui::Entity<SliderState>>,
    fonts: Vec<String>,

    pub error: Option<String>,
}

impl SettingsView {
    fn pattern_draft(&self, cx: &gpui::App) -> Value {
        self.runtime
            .output
            .read(cx)
            .pattern_draft
            .clone()
            .unwrap_or_else(|| create_pattern("blend-grid", *cx.global::<Translator>()))
    }

    fn pattern_edit(&mut self, change: impl FnOnce(&mut Value), cx: &mut Context<Self>) {
        let mut draft = self.pattern_draft(cx);
        let previous = draft.clone();
        change(&mut draft);
        if draft["speed"].is_number()
            && (draft["speed"] != previous["speed"] || draft["kind"] != previous["kind"])
        {
            orbit_host::native_compositor::anchor_pattern_motion(&previous, &mut draft);
        }
        if draft["kind"] == "text"
            && draft["text"]
                .as_str()
                .is_none_or(|text| text.trim().is_empty())
        {
            self.patterns.error = Some(cx.global::<Translator>().t("testPatterns.textRequired"));
            cx.notify();
            return;
        }
        self.patterns.error = None;
        self.runtime.output.update(cx, |output, cx| {
            output.pattern_draft = Some(draft);
            if !output.pattern_target.is_empty() {
                output.invalidate_scene();
            }
            cx.notify();
        });
        cx.notify();
    }

    fn pattern_target(&mut self, target: &str, cx: &mut Context<Self>) {
        self.patterns.error = None;
        let draft = self.pattern_draft(cx);
        self.runtime.output.update(cx, |output, cx| {
            output.pattern_target = target.to_owned();
            output.pattern_draft = Some(draft);
            output.invalidate_scene();
            cx.notify();
        });
        cx.notify();
    }

    fn pattern_logo(&self, draft: &Value, cx: &Context<Self>) -> Select<String> {
        let t = *cx.global::<Translator>();
        let current = draft["logo"].as_str().unwrap_or("");
        let mut options = vec![
            SelectOption::new(String::new(), t.t("common.none")),
            SelectOption::new("orbit".to_string(), "Presenter Orbit"),
        ];
        if !current.is_empty() && current != "orbit" {
            let name = std::path::Path::new(current)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(current);
            options.push(SelectOption::new(current.to_owned(), name.to_owned()));
        }
        options.push(
            SelectOption::new("import".to_owned(), t.t("testPatterns.importLogo"))
                .separator_before(),
        );
        let weak = cx.weak_entity();
        Select::new("pattern-logo", options, current.to_owned()).on_change(move |value, _, cx| {
            weak.update(cx, |view, cx| {
                if value == "import" {
                    view.host_call("selectLogoImage", Vec::new(), cx, |view, result, cx| {
                        match result {
                            Ok(r) if r["canceled"] == true => {}
                            Ok(r) => {
                                if let Some(path) = r["filePath"]
                                    .as_str()
                                    .filter(|s| std::path::Path::new(s).is_absolute())
                                {
                                    view.pattern_edit(|d| d["logo"] = json!(path), cx);
                                } else {
                                    view.patterns.error =
                                        Some(cx.global::<Translator>().t("testPatterns.failed"));
                                }
                            }
                            Err(error) => view.patterns.error = Some(error),
                        }
                    });
                } else {
                    view.pattern_edit(
                        |d| {
                            if value.is_empty() {
                                if let Some(o) = d.as_object_mut() {
                                    o.remove("logo");
                                }
                            } else {
                                d["logo"] = json!(value);
                            }
                        },
                        cx,
                    );
                }
            })
            .ok();
        })
    }

    fn pattern_delays(
        &mut self,
        ids: &[String],
        configs: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use orbit_host::output_layout::OutputLayout;
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let audio = self.audio_settings(cx);
        let mut audio_rows = Vec::new();
        for bus in ["main", "sdiNdi"] {
            audio_rows.push(self.audio_delay_row(
                bus,
                &audio[bus],
                t.t(&format!("settings.audio.{bus}")),
                window,
                cx,
            ));
        }
        let mut panel = stack(cx)
            .child(super::ui::heading(t.t("testPatterns.audioDelay"), cx))
            .child(muted(t.t("testPatterns.audioHelp"), cx))
            .child(group(audio_rows, cx));
        let mut video_rows = Vec::new();
        let all;
        let ids = if ids.is_empty() {
            all = target_ids(configs, "all");
            &all
        } else {
            ids
        };
        for id in ids {
            let config = &configs[id];
            let layout = match OutputLayout::from_screen(id, config) {
                Ok(layout) => layout,
                Err(error) => {
                    video_rows.push(muted(error, cx).into_any_element());
                    continue;
                }
            };
            for (index, device) in layout.outputs.iter().enumerate() {
                if device.target.kind == "placeholder" {
                    continue;
                }
                let owner = id.clone();
                let device_id = device.id.clone();
                let control = self.number_control(
                    &format!("pattern-delay-{id}-{device_id}"),
                    &device.target.video_delay.to_string(),
                    (0., 120.),
                    1.,
                    window,
                    cx,
                    move |view, text, cx| {
                        let Ok(delay) = text.trim().parse::<usize>() else {
                            return;
                        };
                        if delay > 120 {
                            return;
                        }
                        if view.screen_configs(cx)[&owner]["outputLayout"].is_null() {
                            view.update_screen(&owner, json!({"videoDelay":delay}), cx);
                        } else {
                            view.edit_layout(
                                &owner,
                                |layout| {
                                    if let Some(output) =
                                        layout.outputs.iter_mut().find(|item| item.id == device_id)
                                    {
                                        output.target.video_delay = delay;
                                        if let Some(alpha) = &mut output.alpha {
                                            alpha.target.video_delay = delay;
                                        }
                                    }
                                },
                                cx,
                            );
                        }
                    },
                );
                let mut label = config["label"].as_str().unwrap_or(id).to_owned();
                if layout.outputs.len() > 1 {
                    label.push_str(&format!(
                        " · {}. {}",
                        index + 1,
                        self.device_title(&device.target, cx)
                    ));
                }
                video_rows.push(setting_row(
                    label,
                    None,
                    gpui::div()
                        .flex()
                        .items_center()
                        .gap(theme.metrics.space_sm)
                        .child(gpui::div().w(theme.metrics.space_lg * 5.).child(control))
                        .child(t.t("screenSettings.frames")),
                    cx,
                ));
            }
        }
        if !video_rows.is_empty() {
            panel = panel
                .child(super::ui::heading(t.t("screenSettings.videoDelay"), cx))
                .child(muted(t.t("testPatterns.videoHelp"), cx))
                .child(group(video_rows, cx));
        }
        panel.into_any_element()
    }

    pub(super) fn patterns_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let configs = self.screen_configs(cx);
        let draft = self.pattern_draft(cx);
        let kind = draft["kind"].as_str().unwrap_or("blend-grid").to_string();
        let weak = cx.weak_entity();
        let mut targets = vec![SelectOption::new(String::new(), t.t("common.none"))];
        for value in ["all", "audience", "stage"] {
            targets.push(SelectOption::new(
                value.to_string(),
                t.t(&format!("testPatterns.target.{value}")),
            ));
        }
        for (index, (id, config)) in configs.as_object().into_iter().flatten().enumerate() {
            let option = SelectOption::new(
                id.clone(),
                config["label"].as_str().unwrap_or(id).to_string(),
            );
            targets.push(if index == 0 {
                option.separator_before()
            } else {
                option
            });
        }
        let (target_weak, kind_weak) = (weak.clone(), weak.clone());
        let warning = cx.theme().colors.warning;
        let theme = *cx.theme();
        let output = self.runtime.output.read(cx);
        let target = output.pattern_target.clone();
        let ids = target_ids(&configs, &target);
        let screens = crate::output::view::screens(&json!({"screenConfig":configs}));
        let candidates = screens
            .into_iter()
            .filter(|(id, _)| ids.is_empty() || ids.contains(id))
            .collect::<Vec<_>>();
        let selected = crate::output::view::selected_screen(&candidates, output.preview.primary());
        let label = selected
            .map(|(id, config)| config["label"].as_str().unwrap_or(id).to_owned())
            .unwrap_or_default();
        let size = selected.map_or_else(
            || crate::output::view::screen_size(&Value::Null),
            |(_, config)| crate::output::view::screen_size_for_displays(config, &output.displays),
        );
        let preview = self.video_sample(
            "pattern".into(),
            pattern_source(draft.clone(), label, true),
            size,
        )(true, window, cx);
        let monitor = stack(cx)
            .flex_1()
            .min_w(theme.metrics.space_lg * 16.)
            .child(
                gpui::div()
                    .relative()
                    .w_full()
                    .aspect_ratio(size.width as f32 / size.height as f32)
                    .bg(theme.colors.preview_matte_bg)
                    .child(gpui::div().absolute().size_full().child(preview)),
            )
            .child(muted(t.t("testPatterns.help"), cx));
        let target = Select::new("pattern-target", targets, target)
            .scrollbar(12)
            .on_change(move |value, _, cx| {
                target_weak
                    .update(cx, |view, cx| view.pattern_target(&value, cx))
                    .ok();
            });
        let identify_weak = weak.clone();
        let identify = toggle_row(
            "pattern-identify",
            t.t("testPatterns.identify"),
            None,
            draft["identify"] == true,
            move |on, _, cx| {
                identify_weak
                    .update(cx, |view, cx| {
                        view.pattern_edit(|d| d["identify"] = json!(on), cx)
                    })
                    .ok();
            },
            cx,
        );
        let logo = self.pattern_logo(&draft, cx);
        let inline = |label, control: Select<String>| {
            super::rows::row_frame(cx)
                .child(
                    gpui::div().flex_1().min_w_0().child(
                        orbit_ui::controls::Field::new(label, control)
                            .inline()
                            .label_width(theme.metrics.space_lg * 4.),
                    ),
                )
                .into_any_element()
        };
        let mut panel = stack(cx)
            .flex_1()
            .min_w(theme.metrics.space_lg * 18.)
            .child(group(
                [
                    inline(t.t("testPatterns.screen"), target),
                    identify,
                    inline(t.t("testPatterns.logo"), logo),
                ],
                cx,
            ))
            .child(Field::new(
                t.t("testPatterns.pattern"),
                Select::new(
                    "pattern-kind",
                    KINDS
                        .iter()
                        .map(|k| {
                            let option = SelectOption::new(
                                k.to_string(),
                                t.t(&format!("testPatterns.kind.{k}")),
                            );
                            option.thumbnail(self.video_sample(
                                format!("pattern-{k}"),
                                pattern_source(create_pattern(k, t), String::new(), false),
                                size,
                            ))
                        })
                        .collect(),
                    kind.clone(),
                )
                .scrollbar(14)
                .on_change(move |kind, _, cx| {
                    kind_weak
                        .update(cx, |view, cx| {
                            let old = view.pattern_draft(cx);
                            let mut next = create_pattern(&kind, t);
                            for key in ["identify", "logo"] {
                                if !old[key].is_null() {
                                    next[key] = old[key].clone();
                                }
                            }
                            view.pattern_edit(|draft| *draft = next, cx);
                        })
                        .ok();
                }),
            ));
        let mut rows = Vec::new();
        for key in [
            "centerCircle",
            "centerLines",
            "color",
            "background",
            "grid",
            "spacing",
            "inverted",
            "speed",
            "text",
            "font",
        ] {
            let Some(value) = draft.get(key) else {
                continue;
            };
            if key == "spacing" && draft["grid"] == false {
                continue;
            }
            let label = t.t(&format!("testPatterns.{key}"));
            let id = SharedString::from(format!("pattern-{key}"));
            let owner = weak.clone();
            rows.push(match value {
                Value::Bool(on) => toggle_row(
                    id,
                    label,
                    None,
                    *on,
                    move |on, _, cx| {
                        owner
                            .update(cx, |view, cx| view.pattern_edit(|d| d[key] = json!(on), cx))
                            .ok();
                    },
                    cx,
                ),
                Value::Number(number) if key == "speed" => {
                    let Some(speed) = number.as_f64() else {
                        continue;
                    };
                    let state = self.patterns.speed.get_or_insert_with(|| {
                        let state = range_state(0., 100., 1., speed as f32, cx);
                        cx.subscribe(&state, |view, _, event: &SliderEvent, cx| {
                            if let SliderEvent::Change(value) = event {
                                view.pattern_edit(|d| d["speed"] = json!(value.end()), cx);
                            }
                        })
                        .detach();
                        state
                    });
                    if (state.read(cx).value().end() - speed as f32).abs() > 0.5 {
                        state.update(cx, |slider, cx| slider.set_value(speed as f32, window, cx));
                    }
                    let slider = gpui::div()
                        .flex()
                        .items_center()
                        .gap(theme.metrics.space_sm)
                        .child(
                            gpui::div()
                                .w(theme.metrics.space_lg * 7.)
                                .child(RangeInput::new(state).label(label.clone())),
                        )
                        .child(format!("{speed:.0}%"));
                    setting_row(label, None, slider, cx)
                }
                Value::Number(number) => {
                    let (min, max) = (2., 4096.);
                    let control = self.number_control(
                        &id,
                        &number.to_string(),
                        (min, max),
                        1.,
                        window,
                        cx,
                        move |view, text, cx| {
                            if let Some(n) = text
                                .trim()
                                .parse::<f64>()
                                .ok()
                                .filter(|n| n.is_finite() && *n >= min && *n <= max)
                            {
                                let value = if key == "spacing" {
                                    json!(n.round() as usize)
                                } else {
                                    json!(n)
                                };
                                view.pattern_edit(|d| d[key] = value, cx);
                            }
                        },
                    );
                    setting_row(
                        label,
                        None,
                        gpui::div().w(theme.metrics.space_lg * 5.).child(control),
                        cx,
                    )
                }
                Value::String(text) if matches!(key, "color" | "background") => {
                    let picker = ColorPicker::new(id, label.clone(), text.clone())
                        .compact()
                        .close_on_selection()
                        .on_change(move |color, _, cx| {
                            owner
                                .update(cx, |view, cx| {
                                    if color.starts_with('#') && color.len() == 7 {
                                        view.patterns.error = None;
                                        view.pattern_edit(|d| d[key] = json!(color), cx);
                                    } else {
                                        view.patterns.error = Some(
                                            cx.global::<Translator>().t("testPatterns.opaque"),
                                        );
                                        cx.notify();
                                    }
                                })
                                .ok();
                        });
                    setting_row(label, None, picker, cx)
                }
                Value::String(text) if key == "font" => {
                    if self.patterns.fonts.is_empty() {
                        self.patterns.fonts = window.text_system().all_font_names();
                        self.patterns.fonts.sort_unstable();
                        self.patterns.fonts.dedup();
                    }
                    let options = self
                        .patterns
                        .fonts
                        .iter()
                        .map(|name| SelectOption::new(name.clone(), name.clone()))
                        .collect();
                    let select = Select::new(id, options, text.clone())
                        .scrollbar(10)
                        .value_label(Some(text.clone()))
                        .on_change(move |font, _, cx| {
                            owner
                                .update(cx, |view, cx| {
                                    view.pattern_edit(|d| d["font"] = json!(font), cx)
                                })
                                .ok();
                        });
                    super::rows::row_frame(cx)
                        .child(
                            gpui::div()
                                .flex_1()
                                .min_w_0()
                                .child(Field::new(label, select)),
                        )
                        .into_any_element()
                }
                Value::String(text) => {
                    let field =
                        self.text_field(&id, label, text, window, cx, move |view, text, cx| {
                            view.pattern_edit(|d| d[key] = json!(text), cx)
                        });
                    super::rows::row_frame(cx)
                        .child(gpui::div().flex_1().min_w_0().child(field))
                        .into_any_element()
                }
                _ => continue,
            });
        }
        if !rows.is_empty() {
            panel = panel.child(group(rows, cx));
        }
        if kind == "audio-video-sync" {
            panel = panel.child(self.pattern_delays(&ids, &configs, window, cx));
        }
        let controls = panel
            .children(
                self.patterns
                    .error
                    .clone()
                    .map(|e| gpui::div().id("pattern-error").text_color(warning).child(e)),
            )
            .into_any_element();
        gpui::div()
            .id("settings-test-patterns")
            .flex()
            .flex_wrap()
            .items_start()
            .gap(theme.metrics.panel_padding)
            .child(monitor)
            .child(controls)
            .into_any_element()
    }
}

fn pattern_source(draft: Value, label: String, animate: bool) -> Source {
    Source::Pattern {
        key: format!("pattern:{draft}:{label}"),
        draft: draft.into(),
        label,
        animate,
    }
}
