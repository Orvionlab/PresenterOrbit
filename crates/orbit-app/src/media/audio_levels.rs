use gpui::{div, prelude::*, AnyElement, Context, Entity, SharedString, Subscription, Window};
use orbit_ui::controls::{
    input_state, range_state, InputEvent, InputState, NumberInput, RangeInput, SliderEvent,
    SliderState,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Map, Value};

use super::AudioChannels;
use crate::settings::rows::{blur_on_outside, setting_field_row};

pub(super) struct AudioLevels {
    delay: Entity<InputState>,
    gain: Entity<InputState>,
    fader: Entity<SliderState>,
    _subscriptions: [Subscription; 3],
}

impl AudioChannels {
    pub(crate) fn render_levels(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [AnyElement; 2] {
        if self.levels.is_none() {
            self.levels = Some(self.create_levels(window, cx));
        }
        let levels = self.levels.as_ref().expect("audio controls initialized");
        let m = cx.theme().metrics;
        let t = cx.global::<Translator>();
        let disabled = self.capture.is_null();
        let delay_label = t.t("settings.audio.delay");
        let volume_label = t.t("theme.media.volume");
        let (delay_row, volume_row, delay_id, volume_id) = if self.prefix == "video-input" {
            (
                "video-input-audio-delay-row",
                "video-input-audio-volume-row",
                "video-input-audio-delay",
                "video-input-audio-volume",
            )
        } else {
            (
                "audio-input-delay-row",
                "audio-input-volume-row",
                "audio-input-delay",
                "audio-input-volume",
            )
        };
        let weak = cx.weak_entity();
        let delay = NumberInput::new(delay_id, &levels.delay)
            .label(delay_label.clone())
            .focus_ring(false)
            .range(0., 2000.)
            .stepper()
            .disabled(disabled)
            .on_step(move |value, _, cx| {
                weak.update(cx, |view, cx| {
                    view.save_level("delayMs", json!(value as u32), cx)
                })
                .ok();
            });
        let gain = NumberInput::new(volume_id, &levels.gain)
            .label(volume_label.clone())
            .range(-60., 6.)
            .suffix("dB")
            .disabled(disabled);
        [
            setting_field_row(
                delay_row,
                delay_label,
                div()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap(m.space_sm)
                    .child(
                        blur_on_outside(div().id(delay_id), &levels.delay)
                            .debug_selector(move || delay_id.into())
                            .w(m.control_height * 3.5)
                            .child(delay),
                    )
                    .child(div().text_size(m.font_sm).child("ms")),
                cx,
            ),
            setting_field_row(
                volume_row,
                volume_label.clone(),
                div()
                    .flex()
                    .items_center()
                    .gap(m.space_sm)
                    .child(
                        div().flex_1().min_w_0().child(
                            RangeInput::new(&levels.fader)
                                .label(volume_label)
                                .disabled(disabled),
                        ),
                    )
                    .child(
                        blur_on_outside(div().id(volume_id), &levels.gain)
                            .debug_selector(move || volume_id.into())
                            .w(m.control_height * 2.75)
                            .child(gain),
                    ),
                cx,
            ),
        ]
    }

    fn create_levels(&self, window: &mut Window, cx: &mut Context<Self>) -> AudioLevels {
        let delay = input_state(
            self.capture["delayMs"].as_u64().unwrap_or(0).to_string(),
            window,
            cx,
        );
        let level = self.capture["levelDb"].as_f64().unwrap_or(0.);
        let gain = input_state(format_gain(level), window, cx);
        let fader = range_state(-60., 6., 1., level as f32, cx);
        let delay_subscription =
            cx.subscribe_in(&delay, window, |view, field, event, window, cx| {
                if !committing(event)
                    || view
                        .levels
                        .as_ref()
                        .is_none_or(|levels| &levels.delay != field)
                {
                    return;
                }
                let value = field
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|value| *value <= 2000);
                if let Some(value) = value {
                    view.save_level("delayMs", json!(value), cx);
                }
                set_text(
                    field,
                    view.capture["delayMs"].as_u64().unwrap_or(0).to_string(),
                    window,
                    cx,
                );
            });
        let gain_subscription = cx.subscribe_in(&gain, window, |view, field, event, window, cx| {
            if !committing(event)
                || view
                    .levels
                    .as_ref()
                    .is_none_or(|levels| &levels.gain != field)
            {
                return;
            }
            let value = field
                .read(cx)
                .value()
                .trim()
                .replace(',', ".")
                .parse::<f32>()
                .ok()
                .filter(|value| (-60. ..=6.).contains(value));
            if let Some(value) = value {
                view.save_level("levelDb", json!(value), cx);
                if let Some(levels) = &view.levels {
                    levels
                        .fader
                        .update(cx, |fader, cx| fader.set_value(value, window, cx));
                }
            }
            set_text(
                field,
                format_gain(view.capture["levelDb"].as_f64().unwrap_or(0.)),
                window,
                cx,
            );
        });
        let fader_subscription =
            cx.subscribe_in(&fader, window, |view, slider, event, window, cx| {
                let Some(levels) = view
                    .levels
                    .as_ref()
                    .filter(|levels| &levels.fader == slider)
                else {
                    return;
                };
                let value = match event {
                    SliderEvent::Change(value) | SliderEvent::Release(value) => value.end(),
                };
                set_text(&levels.gain, format_gain(f64::from(value)), window, cx);
                if matches!(event, SliderEvent::Release(_)) {
                    view.save_level("levelDb", json!(value), cx);
                }
            });
        AudioLevels {
            delay,
            gain,
            fader,
            _subscriptions: [delay_subscription, gain_subscription, fader_subscription],
        }
    }

    fn save_level(&mut self, key: &'static str, value: Value, cx: &mut Context<Self>) {
        let target = self.target.clone();
        self.edit_audio_capture(&target, |_| Map::from_iter([(key.into(), value)]), cx);
    }
}

fn committing(event: &InputEvent) -> bool {
    matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur)
}

fn set_text(field: &Entity<InputState>, value: String, window: &mut Window, cx: &mut gpui::App) {
    if field.read(cx).value().as_str() != value {
        field.update(cx, |input, cx| {
            input.set_value(SharedString::from(value), window, cx)
        });
    }
}

fn format_gain(value: f64) -> String {
    // Audio gains are stored as f32 by the host. Format at that precision after reading JSON.
    (value as f32).to_string()
}
