use super::video_loop::{LoopNumber, LOOP_COUNT, LOOP_TIME};
use super::*;
use crate::view::titlebar;
use orbit_ui::controls::{
    range_state, CheckboxField, Field, InputEvent, NumberInput, RangeInput, SliderEvent,
};
use std::collections::{HashMap, VecDeque};

const PLAY_RATE: &str = "playRate";

pub(super) type Inputs = HashMap<String, (Entity<InputState>, Subscription)>;

pub(super) struct Waveform {
    key: [String; 3],
    pending: Option<u64>,
    windows: VecDeque<(u64, Result<Arc<WaveformWindow>, String>)>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WaveformWindow {
    bucket_seconds: f64,
    channels: Vec<Vec<f32>>,
}

impl MediaBin {
    fn audio_waveform(&mut self, item: &Value, cx: &mut Context<Self>) -> impl IntoElement {
        const VISIBLE_SECONDS: f64 = 3.;
        let key = [
            self.workspace.clone(),
            self.selected.clone(),
            text(item, "sourcePath").to_owned(),
        ];
        if !self
            .inspector_waveform
            .as_ref()
            .is_some_and(|waveform| waveform.key == key)
        {
            self.inspector_waveform = Some(Waveform {
                key: key.clone(),
                pending: None,
                windows: VecDeque::new(),
            });
        }
        let position = self.preview_position;
        let duration = self.preview_duration();
        let start = (position / VISIBLE_SECONDS).floor() as u64 * VISIBLE_SECONDS as u64;
        let next = start + VISIBLE_SECONDS as u64;
        let waveform = self
            .inspector_waveform
            .as_mut()
            .expect("waveform state is initialized");
        let loaded = |start| waveform.windows.iter().any(|(window, _)| *window == start);
        let requested = if !loaded(start) {
            Some(start)
        } else if self.preview_playing
            && position >= next as f64 - 1.
            && duration.is_none_or(|duration| (next as f64) < duration)
            && !loaded(next)
        {
            Some(next)
        } else {
            None
        };
        if let Some(requested) = requested.filter(|requested| waveform.pending != Some(*requested))
        {
            waveform.pending = Some(requested);
            let host = self.runtime.host.clone();
            let [workspace, id, _] = key.clone();
            let result = cx.background_spawn(async move {
                let waveform = host.invoke(
                    "getMediaWaveformWindow",
                    vec![json!(workspace), json!(id), json!(requested)],
                )?;
                serde_json::from_value::<WaveformWindow>(waveform)
                    .map(Arc::new)
                    .map_err(|error| error.to_string())
            });
            cx.spawn(async move |this, cx| {
                let result = result.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(waveform) = this.inspector_waveform.as_mut().filter(|waveform| {
                        waveform.key == key && waveform.pending == Some(requested)
                    }) {
                        waveform.pending = None;
                        waveform.windows.push_back((requested, result));
                        if waveform.windows.len() > 2 {
                            waveform.windows.pop_front();
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let state = waveform
            .windows
            .iter()
            .find(|(window, _)| *window == start)
            .or_else(|| {
                waveform.windows.iter().rev().find(|(window, result)| {
                    result.is_ok()
                        && *window <= start
                        && position < *window as f64 + VISIBLE_SECONDS * 2.
                })
            });
        div()
            .size_full()
            .p(theme.metrics.panel_padding)
            .child(match state {
                Some((start, Ok(window))) => {
                    let start = *start;
                    let window_data = window.clone();
                    div()
                        .debug_selector(|| "audio-inspector-waveform".into())
                        .child(
                            div()
                                .absolute()
                                .debug_selector(move || format!("audio-waveform-window-{start}")),
                        )
                        .size_full()
                        .child(
                            gpui::canvas(
                                |_, _, _| (),
                                move |bounds, (), window, _| {
                                    let lane_height = bounds.size.height
                                        / window_data.channels.len().max(1) as f32;
                                    let mut waveform = gpui::PathBuilder::stroke(gpui::px(1.));
                                    for (index, peaks) in window_data.channels.iter().enumerate() {
                                        let center =
                                            bounds.top() + lane_height * (index as f32 + 0.5);
                                        for (bucket, peak) in peaks.iter().enumerate() {
                                            let time = start as f64
                                                + (bucket as f64 + 0.5)
                                                    * window_data.bucket_seconds
                                                - position;
                                            if !(0. ..=VISIBLE_SECONDS).contains(&time) {
                                                continue;
                                            }
                                            let x = bounds.left()
                                                + bounds.size.width
                                                    * (time / VISIBLE_SECONDS) as f32;
                                            let amplitude =
                                                (lane_height * 0.42 * *peak).max(gpui::px(0.5));
                                            waveform.move_to(gpui::point(x, center - amplitude));
                                            waveform.line_to(gpui::point(x, center + amplitude));
                                        }
                                    }
                                    if let Ok(path) = waveform.build() {
                                        window.paint_path(path, theme.colors.accent);
                                    }
                                },
                            )
                            .size_full(),
                        )
                        .into_any_element()
                }
                Some((_, Err(error))) => div()
                    .id("inspector-waveform-error")
                    .tooltip(orbit_ui::controls::tooltip_text(error.clone()))
                    .child(orbit_ui::controls::EmptyState::new(
                        t.t("media.inspector.waveformUnavailable"),
                    ))
                    .into_any_element(),
                None => orbit_ui::controls::EmptyState::new(t.t("media.inspector.waveformLoading"))
                    .into_any_element(),
            })
    }

    pub(super) fn patch_asset(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        self.drop_released_crop();
        if let Some(edit) = &mut self.video_action {
            if matches!(key, "scale" | "mediaEffects") {
                let Some(id) = edit.action["id"].as_str().map(str::to_owned) else {
                    return;
                };
                if !edit.action["details"].is_null() && !edit.action["details"].is_object() {
                    this_status(self, cx, "Action details must be an object.".into());
                    return;
                }
                edit.action["details"][key] = value.clone();
                edit.canvas
                    .update(cx, |canvas, cx| {
                        canvas.patch_video_setting(edit.navigation, &id, key, value, cx)
                    })
                    .ok();
                cx.notify();
            }
            return;
        }
        if self.inspector_video_input {
            if matches!(key, "title" | "scale" | "behavior" | "delaySeconds")
                || orbit_host::VIDEO_INPUT_VISUAL_FIELDS.contains(&key)
            {
                let key = key.to_owned();
                let id = self.selected.clone();
                self.video_inputs.update(cx, |panel, cx| {
                    panel.edit_media_item(id, move |items, index| items[index][key] = value, cx);
                });
            }
            return;
        }
        let Some(item) = self.inspector_asset() else {
            return;
        };
        let (key, value) =
            if let Some(field) = key.strip_prefix("mediaTransport.") {
                let mut transport = item.get("mediaTransport").cloned().unwrap_or_else(|| json!({
                "inSeconds":0,"outSeconds":null,"rate":1,"delaySeconds":0,"retrigger":"restart"
            }));
                transport[field] = value;
                if orbit_host::validate_preview_media_transport(&transport).is_err() {
                    this_status(
                        self,
                        cx,
                        cx.global::<Translator>().t("media.transport.invalid"),
                    );
                    return;
                }
                ("mediaTransport", transport)
            } else {
                (key, value)
            };
        if item[key] == value {
            return;
        }
        self.patch_fields(vec![(key, value)], cx);
    }

    /// Saves fields of the inspected image, video or audio together.
    pub(super) fn patch_fields(&mut self, fields: Vec<(&str, Value)>, cx: &mut Context<Self>) {
        if fields.is_empty() {
            return;
        }
        if let Some(edit) = &mut self.macro_media {
            for (key, value) in fields {
                edit.patch(key, value, cx);
            }
        } else if let Some(edit) = &mut self.slide_media {
            for (key, value) in fields {
                set_asset_field(&mut edit.asset, key, value);
            }
            edit.save(&self.runtime, cx);
            cx.notify();
        } else {
            let mut media = self.media.clone();
            let Some(item) = media.iter_mut().find(|item| item["id"] == self.selected) else {
                return;
            };
            for (key, value) in fields {
                set_asset_field(item, key, value);
            }
            self.mutate("saveMediaSettings", vec![json!(media)], cx);
        }
    }

    /// A choice from the context menu goes to every selected item of the given types.
    pub(super) fn patch_selected_assets(
        &mut self,
        types: &[&str],
        key: &str,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        let ids = self.selected_ids();
        let mut media = self.media.clone();
        for item in media.iter_mut().filter(|item| {
            types.contains(&text(item, "type")) && ids.iter().any(|id| item["id"] == *id)
        }) {
            set_asset_field(item, key, value.clone());
        }
        if media != self.media {
            self.mutate("saveMediaSettings", vec![json!(media)], cx);
        }
    }

    pub(super) fn numeric_input(
        &mut self,
        key: &str,
        value: f64,
        (min, max): (f64, f64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> NumberInput {
        let input = if let Some((input, _)) = self.inputs.get(key) {
            input.clone()
        } else {
            let input = input_state(value.to_string(), window, cx);
            let last_value = std::cell::Cell::new(value);
            let owner = self.selected.clone();
            let field = key.to_string();
            let subscription = cx.subscribe_in(
                &input,
                window,
                move |this, input, event: &InputEvent, window, cx| {
                    if this.selected != owner
                        || !matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. })
                    {
                        return;
                    }
                    let text = input.read(cx).value();
                    if let Some(value) = numeric_value(&field, &text, (min, max)) {
                        if text.trim().is_empty() {
                            input.update(cx, |input, cx| {
                                input.set_value(value.to_string(), window, cx)
                            });
                        }
                        // These also change through a stepper or slider, which `last_value` does not see.
                        if field == LOOP_COUNT {
                            this.set_loop_number(LoopNumber::PlayCount, json!(value as u64), cx);
                            return;
                        }
                        if field == PLAY_RATE {
                            this.type_play_rate(value, window, cx);
                            return;
                        }
                        if !field.starts_with("route:") && last_value.replace(value) == value {
                            return;
                        }
                        if field.starts_with("route:") {
                            this.route_field(&field, json!(value), cx);
                        } else if field.starts_with("effect:") {
                            this.effect_variable(&field, json!(value), cx);
                        } else {
                            this.patch_asset(&field, json!(value), cx);
                        }
                    } else {
                        this.runtime.status.update(cx, |status, cx| {
                            status.message = cx.global::<Translator>().t("media.transport.invalid");
                            cx.notify();
                        });
                    }
                },
            );
            self.inputs
                .insert(key.to_string(), (input.clone(), subscription));
            input
        };
        let invalid = numeric_value(key, &input.read(cx).value(), (min, max)).is_none();
        NumberInput::new(SharedString::from(key.to_string()), &input)
            .invalid(invalid)
            .step(0.1)
            .range(min, max)
            .disabled(self.edits_blocked())
    }
    fn choice(
        &self,
        key: &'static str,
        label: &str,
        value: &str,
        options: &[(&str, &str)],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.choice_with_disabled(key, label, value, options, false, cx)
    }

    pub(super) fn choice_with_disabled(
        &self,
        key: &'static str,
        label: &str,
        value: &str,
        options: &[(&str, &str)],
        disabled: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let t = *cx.global::<Translator>();
        let weak = cx.weak_entity();
        Field::new(
            t.t(label),
            Select::new(
                key,
                options
                    .iter()
                    .map(|(value, label)| SelectOption::new(value.to_string(), t.t(label)))
                    .collect(),
                value.to_string(),
            )
            .compact()
            .disabled(disabled || self.edits_blocked())
            .on_change(move |value, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    let value = if key == "mediaRotation" {
                        let Ok(angle) = value.parse::<f64>() else {
                            return;
                        };
                        json!(angle)
                    } else {
                        json!(value)
                    };
                    this.patch_asset(key, value, cx);
                });
            }),
        )
        .inline()
        .label_width(cx.theme().metrics.space_lg * 8.)
        .into_any_element()
    }
    pub(super) fn property_time(
        &mut self,
        (key, label): (&'static str, &'static str),
        seconds: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let formatted = property_clock(seconds);
        let input = if let Some((input, _)) = self.inputs.get(key) {
            input.clone()
        } else {
            let input = input_state(formatted, window, cx);
            let owner = self.selected.clone();
            let subscription = cx.subscribe_in(
                &input,
                window,
                move |this, input, event: &InputEvent, window, cx| {
                    if this.selected != owner
                        || !matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. })
                    {
                        return;
                    }
                    let Some(item) = this.inspected_item(cx) else {
                        return;
                    };
                    let duration = this.preview_duration();
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        window.blur(cx);
                    }
                    let text = input.read(cx).value().trim().to_owned();
                    let Some(seconds) = requested_time(key, &text, &item, duration) else {
                        this_status(
                            this,
                            cx,
                            cx.global::<Translator>().t("media.transport.invalid"),
                        );
                        return;
                    };
                    if current_time(key, &item, duration)
                        .is_some_and(|current| text == property_clock(current))
                    {
                        return;
                    }
                    input.update(cx, |state, cx| {
                        state.set_value(property_clock(seconds), window, cx)
                    });
                    if matches!(
                        key,
                        "delaySeconds"
                            | "mediaTransport.delaySeconds"
                            | LOOP_TIME
                            | next_cue::PICTURE_DELAY
                            | next_cue::PICTURE_DURATION
                    ) {
                        if key == LOOP_TIME {
                            this.set_loop_number(LoopNumber::LoopTime, json!(seconds), cx);
                        } else {
                            this.patch_asset(key, json!(seconds), cx);
                        }
                    } else if let Some(duration) = duration {
                        let mut range =
                            super::preview_timeline::TrimRange::from_asset(&item, duration);
                        if key == "preview-in-point" {
                            range.start = seconds;
                        } else {
                            range.end = seconds;
                        }
                        this.commit_preview_trim(range, duration, cx);
                    }
                },
            );
            self.inputs
                .insert(key.into(), (input.clone(), subscription));
            input
        };
        let invalid = self.inspected_item(cx).is_some_and(|item| {
            let text = input.read(cx).value();
            requested_time(key, text.trim(), &item, self.preview_duration()).is_none()
        });
        let t = *cx.global::<Translator>();
        let label = t.t(label);
        let mark = match key {
            "preview-in-point" => Some(("preview-mark-in", "media.transport.markIn")),
            "preview-out-point" => Some(("preview-mark-out", "media.transport.markOut")),
            _ => None,
        };
        Field::new(
            label.clone(),
            div()
                .debug_selector(move || key.into())
                .flex()
                .items_center()
                .gap(cx.theme().metrics.space_xs)
                .child(
                    crate::settings::rows::blur_on_outside(
                        div()
                            .id(SharedString::from(format!("{key}-field")))
                            .flex_1()
                            .min_w_0(),
                        &input,
                    )
                    .child(
                        TextInput::new(key, &input)
                            .compact()
                            .label(label)
                            .disabled(self.edits_blocked())
                            .invalid(invalid)
                            .when(key == LOOP_TIME, TextInput::select_on_focus),
                    ),
                )
                .children(mark.map(|(id, label)| {
                    IconButton::new(id, "media-marker-tag", t.t(label))
                        .disabled(self.edits_blocked())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mark_preview_trim(key == "preview-in-point", cx)
                        }))
                })),
        )
        .inline()
        .label_width(cx.theme().metrics.space_lg * 8.)
    }

    /// Moves the in or out point to where the preview is now.
    fn mark_preview_trim(&mut self, start: bool, cx: &mut Context<Self>) {
        let Some((duration, mut range)) = self.preview_duration().zip(self.preview_range()) else {
            return;
        };
        let edge = if start {
            &mut range.start
        } else {
            &mut range.end
        };
        *edge = self.preview_position;
        if range.start < range.end {
            self.commit_preview_trim(range, duration, cx);
        } else {
            let message = cx.global::<Translator>().t("media.transport.invalid");
            this_status(self, cx, message);
        }
    }

    fn type_play_rate(&mut self, percent: f64, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .inspector_asset()
            .map(|item| rate_percent(item["mediaTransport"]["rate"].as_f64().unwrap_or(1.)));
        if current == Some(percent) {
            return;
        }
        if let Some((slider, _)) = &self.transport_rate_slider {
            slider.update(cx, |slider, cx| {
                slider.set_value(percent as f32, window, cx)
            });
        }
        self.patch_asset("mediaTransport.rate", json!(percent / 100.), cx);
    }

    fn playback_rate(
        &mut self,
        rate: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let disabled = self.edits_blocked();
        let (slider, _) = self.transport_rate_slider.get_or_insert_with(|| {
            let slider = range_state(10., 400., 1., (rate * 100.) as f32, cx);
            let subscription = cx.subscribe_in(
                &slider,
                window,
                |this, _, event: &SliderEvent, window, cx| match event {
                    SliderEvent::Change(value) => {
                        if let Some((input, _)) = this.inputs.get(PLAY_RATE) {
                            input.clone().update(cx, |input, cx| {
                                input.set_value(format!("{:.0}", value.end()), window, cx)
                            });
                        }
                        cx.notify();
                    }
                    SliderEvent::Release(value) => this.patch_asset(
                        "mediaTransport.rate",
                        json!(f64::from(value.end()) / 100.),
                        cx,
                    ),
                },
            );
            (slider, subscription)
        });
        let slider = slider.clone();
        let label = cx.global::<Translator>().t("media.transport.playRate");
        let input = self
            .numeric_input(PLAY_RATE, rate_percent(rate), (10., 400.), window, cx)
            .label(label.clone())
            .suffix("%");
        let m = cx.theme().metrics;
        Field::new(
            label.clone(),
            div()
                .flex()
                .items_center()
                .gap(m.space_sm)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(RangeInput::new(&slider).label(label).disabled(disabled)),
                )
                .child(div().flex_none().w(m.space_lg * 4.5).child(input)),
        )
        .inline()
        .label_width(m.space_lg * 8.)
    }

    pub(super) fn inspected_item(&self, cx: &gpui::App) -> Option<Value> {
        if self.inspector_video_input {
            return self.video_inspector_item(cx).map(|(_, _, item)| item);
        }
        self.inspector_asset().cloned()
    }

    fn inspector_name(
        &mut self,
        item: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Field {
        let theme = *cx.theme();
        let action_name = cx.global::<Translator>().t("media.inspector.actionName");
        let input = if let Some((input, _)) = self.inputs.get("inspector-action-name") {
            input.clone()
        } else {
            let name = if self.inspector_video_input {
                inspector_title(item)
            } else {
                text(item, "title").to_owned()
            };
            let input = input_state(name, window, cx);
            let owner = self.selected.clone();
            let subscription = cx.subscribe_in(
                &input,
                window,
                move |this, input, event: &InputEvent, window, cx| {
                    if this.selected != owner
                        || !matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. })
                    {
                        return;
                    }
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        window.blur(cx);
                    }
                    let Some(item) = this.inspected_item(cx) else {
                        return;
                    };
                    let current = if this.inspector_video_input {
                        inspector_title(&item)
                    } else {
                        text(&item, "title").to_owned()
                    };
                    let name = input.read(cx).value().trim().to_owned();
                    let missing = name.is_empty() && !this.inspector_video_input;
                    if !missing && name != current {
                        this.patch_asset("title", json!(name), cx);
                    }
                },
            );
            self.inputs.insert(
                "inspector-action-name".into(),
                (input.clone(), subscription),
            );
            input
        };
        if self.inspector_rename {
            input.update(cx, |field, cx| field.select_all(window, cx));
        }
        let invalid = !self.inspector_video_input && input.read(cx).value().trim().is_empty();
        Field::new(
            action_name.clone(),
            crate::settings::rows::blur_on_outside(
                div()
                    .id("media-inspector-name-field")
                    .debug_selector(|| "inspector-action-name".into()),
                &input,
            )
            .child(
                TextInput::new("inspector-action-name", &input)
                    .label(action_name)
                    .invalid(invalid)
                    .compact(),
            ),
        )
        .inline()
        .label_width(theme.metrics.space_lg * 6.)
    }

    fn freesound_credit(source: &Value, t: Translator, cx: &Context<Self>) -> gpui::AnyElement {
        let credit = match orbit_host::soundboard::FreesoundCredit::from_media(source) {
            Ok(credit) => credit,
            Err(error) => {
                return div()
                    .id("media-inspector-credit-error")
                    .role(gpui::Role::Alert)
                    .child(error)
                    .into_any_element()
            }
        };
        let theme = *cx.theme();
        let title = format!("{} · {}", credit.name, credit.username);
        let license = format!("{} #{} · CC0 1.0", t.t("soundboard.freesound"), credit.id);
        let attribution = format!("{title}\n{license}\n{}\n{}", credit.url, credit.license);
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(theme.metrics.space_xs)
            .child(title)
            .child(license)
            .child(
                div()
                    .text_size(theme.metrics.font_sm)
                    .text_color(theme.colors.text_muted)
                    .child(credit.url.replace('/', "/\u{200b}")),
            )
            .child(
                ActionButton::new("copy-freesound-credit", t.t("media.inspector.copyCredit"))
                    .compact()
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(attribution.clone()));
                    }),
            )
            .into_any_element()
    }

    fn inspector_info(
        &mut self,
        item: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let m = theme.metrics;
        let label_width = m.space_lg * 6.;
        // The name belongs to the library, not to the slide.
        let name = self
            .slide_media
            .is_none()
            .then(|| self.inspector_name(item, window, cx));
        let details = self.inspector_details();
        let metadata = |key: &str| {
            details
                .map(|details| &details.metadata[key])
                .unwrap_or(&Value::Null)
        };
        let source = text(item, "sourcePath");
        let source = if cfg!(windows) {
            orbit_host::strip_windows_verbatim_prefix(source)
        } else {
            source.to_owned()
        };
        let row = |label: String, content: gpui::AnyElement| {
            div()
                .flex()
                .items_start()
                .gap(m.space_sm)
                .child(
                    div()
                        .w(label_width)
                        .flex_none()
                        .text_right()
                        .text_color(theme.colors.text_muted)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().child(content))
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(m.space_sm)
            .children(name)
            .child(row(
                t.t("media.inspector.filePath"),
                div()
                    .flex()
                    .items_end()
                    .gap(m.space_xs)
                    .child(
                        div()
                            .id("media-inspector-source-path")
                            .flex_1()
                            .min_w_0()
                            .text_size(m.font_sm)
                            .child(source.replace('\\', "\\\u{200b}")),
                    )
                    .when(!source.is_empty(), |line| {
                        let path = source.clone();
                        line.child(
                            orbit_ui::controls::IconButton::new(
                                "media-inspector-reveal",
                                "search",
                                t.t("media.action.openFileLocation"),
                            )
                            .foreground_hover(false)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    super::reveal_asset(&this.runtime, path.clone(), cx)
                                },
                            )),
                        )
                    })
                    .into_any_element(),
            ));
        if let Some(source) = item.get("freesound") {
            body = body.child(row(
                t.t("media.inspector.credit"),
                Self::freesound_credit(source, t, cx),
            ));
        }
        if matches!(item["type"].as_str(), Some("image" | "video")) {
            let image = details.and_then(|details| details.image.clone());
            // The picture keeps its own shape inside a 16:9 frame.
            let ratio = image.as_ref().map_or(1., |image| {
                let size = image.size(0);
                size.width.0 as f32 / size.height.0 as f32 / (16. / 9.)
            });
            let (width, height) = (ratio.min(1.), (1. / ratio).min(1.));
            let mut thumbnail = div().flex().flex_col().gap(m.space_xs).child(
                div()
                    .relative()
                    .w_full()
                    .aspect_ratio(16. / 9.)
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme.colors.text_subtle)
                    .child(
                        div()
                            .absolute()
                            .left(gpui::relative((1. - width) / 2.))
                            .top(gpui::relative((1. - height) / 2.))
                            .w(gpui::relative(width))
                            .h(gpui::relative(height))
                            .when(
                                details.is_some_and(|details| details.see_through),
                                |frame| {
                                    frame.child(assets::transparency_background(&self.selected, cx))
                                },
                            )
                            .children(image.map(|image| {
                                gpui::img(image)
                                    .debug_selector(|| "media-inspector-thumbnail".into())
                                    .absolute()
                                    .inset_0()
                                    .size_full()
                                    .object_fit(gpui::ObjectFit::Fill)
                            })),
                    ),
            );
            if self.inspects_library() && item["type"] == "video" {
                let mut actions = div().flex().flex_wrap().gap(m.space_xs).child(
                    ActionButton::new("media.thumbnail.capture", t.t("media.thumbnail.capture"))
                        .compact()
                        .variant(orbit_ui::controls::ButtonVariant::Soft)
                        .on_click(cx.listener(|this, _, _, cx| this.capture_thumbnail(cx))),
                );
                if item["thumbnailFile"].is_string() {
                    actions = actions.child(
                        ActionButton::new("media.thumbnail.reset", t.t("media.thumbnail.reset"))
                            .compact()
                            .variant(orbit_ui::controls::ButtonVariant::Ghost)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mutate("resetVideoThumbnail", vec![json!(this.selected)], cx);
                            })),
                    );
                }
                thumbnail = thumbnail.child(actions);
            }
            if !self.thumbnail_status.is_empty() {
                thumbnail = thumbnail.child(
                    div()
                        .id("thumbnail-status")
                        .role(gpui::Role::Status)
                        .child(self.thumbnail_status.clone()),
                );
            }
            body = body.child(row(
                t.t("media.inspector.thumbnail"),
                thumbnail.into_any_element(),
            ));
        }

        let detail = |value: Option<String>, applicable| {
            value.unwrap_or_else(|| {
                t.t(if applicable {
                    "common.unknown"
                } else {
                    "media.inspector.notApplicable"
                })
            })
        };
        let file_type = std::path::Path::new(&source)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_uppercase);
        let duration = metadata("durationSeconds")
            .as_f64()
            .map(crate::automation::form::format_time);
        let size = metadata("width")
            .as_f64()
            .zip(metadata("height").as_f64())
            .map(|(width, height)| format!("{width:.0} \u{00d7} {height:.0}"));
        let fps = metadata("fps").as_f64().map(|fps| format!("{fps:.2}"));
        let video = item["type"] == "video";
        let still = item["type"] == "image";
        let values = [
            ("media.inspector.type", detail(file_type, true)),
            ("media.inspector.duration", detail(duration, true)),
            (
                "media.inspector.codec",
                detail(metadata("codec").as_str().map(str::to_owned), true),
            ),
            ("media.inspector.size", detail(size, video || still)),
            ("media.inspector.fps", detail(fps, video)),
            (
                "media.inspector.format",
                if still {
                    "SDR".to_owned()
                } else {
                    detail(metadata("dynamicRange").as_str().map(str::to_owned), video)
                },
            ),
        ]
        .into_iter()
        .filter(|(key, _)| {
            !still
                || matches!(
                    *key,
                    "media.inspector.type" | "media.inspector.size" | "media.inspector.format"
                )
        });
        let metadata_rows = div().flex().flex_col().children(values.map(|(key, value)| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(m.space_xs)
                .py(m.space_2xs)
                .border_b_1()
                .border_color(theme.colors.border_soft)
                .child(t.t(key))
                .child(div().text_color(theme.colors.text_strong).child(value))
        }));
        body = body.child(row(
            t.t("media.inspector.details"),
            metadata_rows.into_any_element(),
        ));
        if let Some(details) = details.filter(|details| !details.error.is_empty()) {
            body = body.child(
                div()
                    .id("media-probe-error")
                    .role(gpui::Role::Alert)
                    .child(details.error.clone()),
            );
        }
        body.into_any_element()
    }

    fn transition_field(&mut self, item: &Value, cx: &mut Context<Self>) -> impl IntoElement {
        let id = text(item, "id");
        if self
            .inspector_transition
            .as_ref()
            .is_none_or(|picker| !picker.read(cx).is_for_media(id))
        {
            let weak = cx.weak_entity();
            let id = id.to_owned();
            let runtime = self.runtime.clone();
            let workspace = self.workspace.clone();
            self.inspector_transition = Some(cx.new(|cx| {
                crate::transitions::TransitionDefaults::for_media(
                    runtime,
                    id.clone(),
                    std::rc::Rc::new(move |transition, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if this.selected != id || this.workspace != workspace {
                                return;
                            }
                            let encoded = match transition["effectId"].as_str() {
                                None => "none".to_owned(),
                                Some(orbit_host::native_transitions::CUT_ID) => "cut".to_owned(),
                                Some(id) => {
                                    let Some(seconds) = transition["durationSeconds"].as_f64()
                                    else {
                                        return;
                                    };
                                    format!("fade:{seconds}:{id}")
                                }
                            };
                            this.patch_asset("backgroundTransition", json!(encoded), cx);
                        });
                    }),
                    cx,
                )
            }));
        }
        if let Some(picker) = &self.inspector_transition {
            picker.update(cx, |picker, cx| {
                picker.sync_media(item["backgroundTransition"].as_str().unwrap_or("none"), cx)
            });
        }
        div().w_full().children(self.inspector_transition.clone())
    }

    /// The title and content of the inspector window, or nothing when it has to close.
    pub(super) fn inspector(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(String, gpui::AnyElement)> {
        if !self.inspector_open {
            return None;
        }
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let video = self
            .inspector_video_input
            .then(|| self.video_inspector_item(cx))
            .flatten();
        let item = match &video {
            Some((_, _, item)) => Some(item.clone()),
            None if self.inspector_video_input => None,
            None => self.inspected_item(cx),
        };
        let Some(item) = item else {
            // The inspector stays closed when the selected asset no longer exists.
            self.clear_macro_inspector();
            self.inspector_open = false;
            self.stop_video_inspection(cx);
            self.audition(false, cx);
            return None;
        };
        let is_macro = self.macro_media.is_some();
        let is_slide = self.slide_media.is_some();
        let offered = |tab| {
            inspector_tab_offered(&item, tab)
                && !(is_slide && tab == 3)
                && !(is_macro && item["type"] == "audio" && matches!(tab, 1 | 4))
        };
        let tab = if offered(self.inspector_tab) {
            self.inspector_tab
        } else {
            0
        };
        let metrics = theme.metrics;
        let viewport = window.viewport_size();
        let visual = matches!(item["type"].as_str(), Some("image" | "video"));
        let playable = matches!(item["type"].as_str(), Some("audio" | "video"));
        let settings_width = settings_width(&metrics);
        let split = viewport.width >= settings_width * 2.;
        if video.is_none() {
            self.request_details_as(self.inspector_details_id(), &item, cx);
        }

        let weak = cx.weak_entity();
        let tabs = orbit_ui::controls::TabList::new(
            "media-inspector-tabs",
            t.t("media.inspector.tabs"),
            [
                (0, "media.inspector.info", "info-circle"),
                (
                    1,
                    if video.is_some() {
                        "settings.title"
                    } else {
                        "media.inspector.properties"
                    },
                    "settings",
                ),
                (5, "transition.picker.title", "transition-right"),
                (2, "media.effects.title", "icons"),
                (4, "media.audio", "music"),
                (3, "media.markers.tab", "media-marker-tag"),
            ]
            .into_iter()
            .filter(|(index, _, _)| offered(*index))
            .map(|(index, key, icon)| orbit_ui::controls::TabItem::new(index, t.t(key)).icon(icon))
            .collect(),
            tab,
        )
        .on_change(move |tab, _, cx| {
            let _ = weak.update(cx, |this, cx| {
                if this.inspector_tab != tab {
                    this.inspector_tab = tab;
                    this.routing_open = false;
                    this.marker_menu = None;
                    this.effect_menu = None;
                    this.effect_preset_dialog = None;
                    this.inspector_transition = None;
                    cx.notify();
                }
            });
        });
        let mut body = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(metrics.space_xs)
            .p(metrics.space_sm);
        if tab == 0 {
            if let Some((inputs, source, _)) = &video {
                if self.video_action.is_none() {
                    body = body.child(self.inspector_name(&item, window, cx));
                }
                body = body.child(self.video_inspector_info(inputs, source, window, cx));
            } else {
                body = body.child(self.inspector_info(&item, window, cx));
            }
        }
        if tab == 1 && visual && (is_macro || is_slide) {
            body = body.child(self.choice(
                "backgroundBehavior",
                "media.behavior",
                item["backgroundBehavior"].as_str().unwrap_or("foreground"),
                &[
                    ("background", "media.behavior.background"),
                    ("foreground", "media.behavior.foreground"),
                ],
                cx,
            ));
        }
        if tab == 1 && visual && is_macro {
            body = body.child(self.choice(
                "backgroundScale",
                "media.scaling",
                item["backgroundScale"].as_str().unwrap_or("fit"),
                &model::MEDIA_SCALES,
                cx,
            ));
        }
        if tab == 1 && self.video_action.is_some() {
            let choices = crate::settings::rows::Choices {
                id: "action-video-scale".into(),
                options: model::MEDIA_SCALES
                    .iter()
                    .map(|(value, label)| SelectOption::new(value.to_string(), t.t(label)))
                    .collect(),
                selected: item["scale"].as_str().unwrap_or("fit").to_owned(),
                disabled: self.edits_blocked(),
                extra: None,
            };
            body = body.child(Field::new(
                t.t("media.scaling"),
                self.inspector_choice.render(
                    choices,
                    |view: &mut Self| &mut view.inspector_choice,
                    |view, scale, cx| view.patch_asset("scale", json!(scale), cx),
                    cx,
                ),
            ));
        }
        if tab == 1 && self.video_action.is_none() && (visual || video.is_some()) {
            let (field, default) = if video.is_some() {
                ("scale", "fit")
            } else {
                ("mediaScale", "Scale to Fit")
            };
            let scales = model::MEDIA_SCALES.map(|(value, label)| {
                (
                    if video.is_some() {
                        value
                    } else {
                        orbit_host::video_input_media_scale(value)
                    },
                    label,
                )
            });
            if !is_macro {
                body = body.child(self.choice(
                    field,
                    "media.scaling",
                    item[field].as_str().unwrap_or(default),
                    &scales,
                    cx,
                ));
            }
            body = body.child(self.choice(
                "mediaAlignment",
                "media.alignment",
                item["mediaAlignment"].as_str().unwrap_or("Middle Center"),
                &[
                    ("Top Left", "media.alignment.top.left"),
                    ("Top Center", "media.alignment.top.center"),
                    ("Top Right", "media.alignment.top.right"),
                    ("Middle Left", "media.alignment.middle.left"),
                    ("Middle Center", "media.alignment.middle.center"),
                    ("Middle Right", "media.alignment.middle.right"),
                    ("Bottom Left", "media.alignment.bottom.left"),
                    ("Bottom Center", "media.alignment.bottom.center"),
                    ("Bottom Right", "media.alignment.bottom.right"),
                ],
                cx,
            ));
            for (key, label) in [
                ("mediaFlipX", "media.flipHorizontal"),
                ("mediaFlipY", "media.flipVertical"),
                ("mediaCrop", "media.crop"),
            ] {
                if key == "mediaCrop" && !visual {
                    continue;
                }
                let weak = cx.weak_entity();
                // The row keeps the checkbox as wide as its label, so only those two take clicks.
                body = body.child(
                    div()
                        .flex()
                        .pl(metrics.space_lg * 8. + metrics.space_sm)
                        .child(
                            CheckboxField::new(key, t.t(label), item[key] == true)
                                .compact()
                                .disabled(self.edits_blocked())
                                .on_change(move |checked, _, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        this.patch_asset(key, json!(checked), cx)
                                    });
                                }),
                        ),
                );
            }
        }
        if tab == 1 && video.is_some() && self.video_action.is_none() {
            body = body
                .child(
                    div()
                        .border_t_1()
                        .border_color(theme.colors.border_soft)
                        .my(metrics.space_xs),
                )
                .child(
                    Field::new(
                        t.t("media.inspector.duration"),
                        div()
                            .text_color(theme.colors.disabled_text)
                            .child(property_clock(0.)),
                    )
                    .inline()
                    .label_width(metrics.space_lg * 8.),
                )
                .child(self.property_time(
                    ("delaySeconds", "media.transport.delayTime"),
                    item["delaySeconds"].as_f64().unwrap_or(0.),
                    window,
                    cx,
                ));
        }
        self.settle_crop(&item);
        if tab == 1 && visual {
            if item["mediaCrop"] == true {
                let crop = self.displayed_crop(&item);
                let rows: [&[(&str, &str)]; 3] = [
                    &[("mediaCropTop", "media.crop.top")],
                    &[
                        ("mediaCropLeft", "media.crop.left"),
                        ("mediaCropRight", "media.crop.right"),
                    ],
                    &[("mediaCropBottom", "media.crop.bottom")],
                ];
                for sides in rows {
                    let mut row = div().flex().justify_center().gap(metrics.space_md);
                    for (key, label) in sides {
                        let label = t.t(label);
                        let value = super::crop::CROP_SIDES
                            .iter()
                            .position(|side| side == key)
                            .map_or(0., |index| crop[index]);
                        let input = self
                            .numeric_input(key, value, (0., f64::MAX), window, cx)
                            .label(label.clone())
                            .suffix("px")
                            .align_right();
                        row = row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(metrics.space_xs)
                                .child(label)
                                .child(div().w(metrics.space_lg * 5.).child(input)),
                        );
                    }
                    body = body.child(row);
                }
            }
            let rotation = item["mediaRotation"].as_f64().unwrap_or(0.).to_string();
            let mut angles = vec![
                ("0", "media.rotation.0"),
                ("90", "media.rotation.90"),
                ("180", "media.rotation.180"),
                ("270", "media.rotation.270"),
            ];
            if !angles.iter().any(|(value, _)| *value == rotation) {
                angles.push((&rotation, &rotation));
            }
            body =
                body.child(self.choice("mediaRotation", "media.rotation", &rotation, &angles, cx));
        }
        if tab == 1 && item["type"] == "image" {
            body = body
                .child(orbit_ui::controls::separator(&theme).my(metrics.space_xs))
                .child(self.property_time(
                    (next_cue::PICTURE_DURATION, "media.inspector.duration"),
                    next_cue::picture_duration(&item),
                    window,
                    cx,
                ))
                .child(self.property_time(
                    (next_cue::PICTURE_DELAY, "media.transport.delayTime"),
                    next_cue::picture_delay(&item),
                    window,
                    cx,
                ));
        }
        if tab == 5 {
            body = body.child(self.transition_field(&item, cx));
        }
        if tab == 2 {
            body = body.child(self.effects(&item, window, cx));
        }
        if tab == 4 {
            body = body.child(self.routing(&item, window, cx));
        }
        if tab == 1 && item["type"] == "audio" {
            body = body.child(self.choice(
                "audioPlayback",
                "media.audioPlaylist.end",
                model::audio_behavior(&item, &self.libraries, &self.audio_library),
                &[
                    ("stop", "media.audioPlaylist.stop"),
                    ("loop", "media.playback.loop"),
                    ("next", "media.playback.next"),
                ],
                cx,
            ));
        }
        if tab == 1 && item["type"] == "video" {
            body = body
                .child(orbit_ui::controls::separator(&theme).my(metrics.space_xs))
                .child(self.video_loop_fields(&item, window, cx));
        }
        if tab == 1 && playable {
            if let Some(duration) = self.preview_duration() {
                let range = self.displayed_preview_trim(&item, duration);
                body = body
                    .child(self.property_time(
                        ("preview-in-point", "media.transport.inPoint"),
                        range.start,
                        window,
                        cx,
                    ))
                    .child(self.property_time(
                        ("preview-out-point", "media.transport.outPoint"),
                        range.end,
                        window,
                        cx,
                    ))
                    .child(
                        Field::new(
                            t.t("media.inspector.duration"),
                            property_clock(range.end - range.start),
                        )
                        .inline()
                        .label_width(metrics.space_lg * 8.),
                    );
            }
        }
        if tab == 1 && item["type"] == "video" {
            let transport = &item["mediaTransport"];
            let delay = transport["delaySeconds"].as_f64().unwrap_or(0.);
            let rate = transport["rate"].as_f64().unwrap_or(1.);
            body = body
                .child(self.property_time(
                    ("mediaTransport.delaySeconds", "media.transport.delayTime"),
                    delay,
                    window,
                    cx,
                ))
                .child(self.playback_rate(rate, window, cx))
                .child(
                    self.choice(
                        "mediaHardwareDecoding",
                        "media.transport.hardwareDecoding",
                        orbit_host::motion_background::media_decoding_mode(&item)
                            .unwrap_or("automatic"),
                        &[
                            ("automatic", "common.automatic"),
                            ("disabled", "media.transport.hardwareDisabled"),
                        ],
                        cx,
                    ),
                );
        }
        if tab == 3 && (item["type"] == "audio" || item["type"] == "video") {
            body = body.child(self.markers(&item, window, cx));
        }
        let preview = {
            let mut pane = div()
                .flex()
                .flex_col()
                .min_w_0()
                .min_h_0()
                .gap(metrics.space_xs)
                .p(metrics.space_sm)
                .bg(theme.colors.panel_bg)
                .when(split, |pane| {
                    pane.flex_1()
                        .border_r_1()
                        .border_color(theme.colors.border_soft)
                })
                .when(!split, |pane| {
                    pane.flex_none()
                        .border_b_1()
                        .border_color(theme.colors.border_soft)
                });
            let surface = div()
                .id("media-inspector-preview")
                .debug_selector(|| "media-inspector-preview".into())
                .relative()
                .min_h_0()
                .overflow_hidden()
                .rounded(metrics.radius_sm)
                .when(video.is_some() || !visual, |surface| {
                    surface.bg(theme.colors.preview_matte_bg)
                })
                .when(split, |surface| surface.flex_1())
                .when(!split, |surface| surface.h(viewport.height * 0.26));
            let surface = if let Some((_, source, _)) = &video {
                surface.child(self.video_inspector_preview(source, window, cx))
            } else if visual {
                self.request_effect_preview(&item, cx);
                surface
                    .child(self.effect_preview.clone())
                    .children(self.crop_frame(&item, cx))
            } else {
                surface.child(self.audio_waveform(&item, cx))
            };
            pane = pane.child(
                surface.children(
                    (item["type"] == "audio"
                        || (item["type"] == "video"
                            && self
                                .inspector_details()
                                .is_some_and(|details| details.metadata["hasAudio"] == true)))
                    .then(|| {
                        let audio = crate::settings::audio_logic::get_audio_settings(
                            &self.runtime.output.read(cx).settings,
                        );
                        let bars = audio["inspector"]["routing"]["deviceChannels"]
                            .as_u64()
                            .unwrap_or(2) as usize;
                        let levels = self
                            .preview
                            .try_lock()
                            .ok()
                            .filter(|_| self.preview_playing)
                            .map(|preview| preview.channel_levels())
                            .unwrap_or_default();
                        crate::output::meters::overlay(
                            &levels,
                            bars,
                            0.,
                            "inspector-audio-meters",
                            cx,
                        )
                    }),
                ),
            );
            if playable {
                pane = pane.child(self.preview_controls(&item, cx));
            }
            pane
        };
        let settings = div()
            .id(("media-inspector-scroll", tab))
            .debug_selector(|| "media-inspector-scroll".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .when(split, |pane| pane.flex_none().w(settings_width))
            .bg(theme.colors.panel_bg_strong)
            .overflow_y_scroll()
            .child(body);
        let title = inspector_title(&item);
        let integrated = titlebar::integrated(window);
        let picker = self
            .inspector_title_picker(&item, &title, cx)
            .map(|picker| picker.flex().items_center().pl(metrics.space_xs));
        let single = picker.is_none();
        let header = div()
            .flex()
            .flex_none()
            .items_stretch()
            .h(metrics.control_height)
            .border_b_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.panel_bg_strong)
            .when(integrated && cfg!(target_os = "macos"), |header| {
                header.pl(gpui::px(titlebar::TRAFFIC_LIGHTS_WIDTH))
            })
            .children(picker)
            .child(
                titlebar::drag_area(window)
                    .flex()
                    .items_center()
                    .min_w(metrics.control_height)
                    .px(metrics.space_sm)
                    .when(single, |area| {
                        area.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(metrics.font_lg)
                                .text_color(theme.colors.text_strong)
                                .font_weight(gpui::FontWeight::BOLD)
                                .child(title.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_stretch()
                    .when(split, |strip| strip.w(settings_width))
                    .child(
                        div()
                            .id("media-inspector-tab-bar")
                            .debug_selector(|| "media-inspector-tab-bar".into())
                            .flex()
                            .flex_none()
                            .items_center()
                            .child(tabs),
                    )
                    .when(integrated, |strip| {
                        strip.child(titlebar::controls(window, &theme))
                    }),
            );
        if self.inspector_rename {
            if let Some((input, _)) = self.inputs.get("inspector-action-name") {
                let focus = input.read(cx).focus_handle(cx);
                window.defer(cx, move |window, cx| focus.focus(window, cx));
            }
            self.inspector_rename = false;
        }
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(!split, |pane| pane.flex_col())
                    .child(preview)
                    .child(settings),
            )
            .children(self.effect_menu(&item, cx))
            .children(self.effect_preset_dialog(cx))
            .into_any_element();
        Some((title, content))
    }
}

/// Wide enough for the longest label on one line.
pub(super) fn settings_width(metrics: &orbit_ui::Metrics) -> gpui::Pixels {
    metrics.control_height * 12.
}

pub(super) fn set_asset_field(item: &mut Value, key: &str, value: Value) {
    if key == "backgroundScale" {
        if let Some(scale) = value.as_str() {
            item["mediaScale"] = json!(orbit_host::video_input_media_scale(scale));
        }
    } else if key == "mediaScale" {
        if let Some((scale, _)) = model::MEDIA_SCALES
            .iter()
            .find(|(scale, _)| value == orbit_host::video_input_media_scale(scale))
        {
            item["backgroundScale"] = json!(scale);
        }
    }
    item[key] = value;
}

pub(super) fn inspector_tab_offered(item: &Value, tab: usize) -> bool {
    match tab {
        2 => matches!(
            item["type"].as_str(),
            Some("image" | "video" | "video-input")
        ),
        5 => matches!(item["type"].as_str(), Some("image" | "video")),
        3 | 4 => matches!(item["type"].as_str(), Some("audio" | "video")),
        _ => tab < 2,
    }
}

/// The number a field would save. An empty field means 0 where that is allowed.
fn numeric_value(key: &str, text: &str, (min, max): (f64, f64)) -> Option<f64> {
    let text = text.trim();
    let value = if text.is_empty() {
        0.
    } else {
        text.parse::<f64>().ok()?
    };
    (value.is_finite()
        && value >= min
        && value <= max
        && (key != LOOP_COUNT || value.fract() == 0.))
        .then_some(value)
}

fn current_time(key: &str, item: &Value, duration: Option<f64>) -> Option<f64> {
    let range =
        || duration.map(|duration| super::preview_timeline::TrimRange::from_asset(item, duration));
    match key {
        "preview-in-point" => range().map(|range| range.start),
        "preview-out-point" => range().map(|range| range.end),
        LOOP_TIME => item["mediaTransport"]["loopOptions"]["seconds"].as_f64(),
        "delaySeconds" => Some(item["delaySeconds"].as_f64().unwrap_or(0.)),
        next_cue::PICTURE_DELAY => Some(next_cue::picture_delay(item)),
        next_cue::PICTURE_DURATION => Some(next_cue::picture_duration(item)),
        _ => Some(
            item["mediaTransport"]["delaySeconds"]
                .as_f64()
                .unwrap_or(0.),
        ),
    }
}

/// The time a field would save. Empty trim points mean the start and end of the file, an empty delay none.
fn requested_time(key: &str, text: &str, item: &Value, duration: Option<f64>) -> Option<f64> {
    // The shown time is rounded, so it may lie just outside the range that a typed time must keep to.
    if let Some(current) = current_time(key, item, duration) {
        if text == property_clock(current) {
            return Some(current);
        }
    }
    let seconds = match key {
        "preview-out-point" if text.is_empty() => duration?,
        LOOP_TIME | next_cue::PICTURE_DURATION => parse_property_time(text)?,
        _ if text.is_empty() => 0.,
        _ => parse_property_time(text)?,
    };
    let valid = match key {
        "preview-in-point" => {
            seconds < super::preview_timeline::TrimRange::from_asset(item, duration?).end
        }
        "preview-out-point" => {
            let duration = duration?;
            seconds > super::preview_timeline::TrimRange::from_asset(item, duration).start
                && seconds <= duration
        }
        LOOP_TIME | next_cue::PICTURE_DURATION => seconds > 0.,
        _ => true,
    };
    valid.then_some(seconds)
}

fn rate_percent(rate: f64) -> f64 {
    (rate * 10_000.).round() / 100.
}

fn property_clock(seconds: f64) -> String {
    let millis = (seconds * 1000.).round() as u64;
    format!(
        "{}.{:03}",
        crate::automation::form::format_time((millis / 1000) as f64),
        millis % 1000
    )
}

fn parse_property_time(text: &str) -> Option<f64> {
    let seconds = if text.contains(':') {
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        if !fraction.bytes().all(|digit| digit.is_ascii_digit()) {
            return None;
        }
        let seconds = crate::automation::form::parse_time(whole)? as f64;
        seconds
            + if fraction.is_empty() {
                0.
            } else {
                format!("0.{fraction}").parse::<f64>().ok()?
            }
    } else {
        text.parse::<f64>().ok()?
    };
    (seconds.is_finite() && seconds >= 0.).then_some(seconds)
}

fn this_status(this: &MediaBin, cx: &mut Context<MediaBin>, error: String) {
    this.runtime.status.update(cx, |status, cx| {
        status.message = error;
        cx.notify();
    });
}

/// The title, else the name, else the id.
pub(super) fn inspector_title(item: &Value) -> String {
    ["title", "name", "id"]
        .iter()
        .map(|key| text(item, key))
        .find(|value| !value.is_empty())
        .unwrap_or_default()
        .to_string()
}
