//! Macro, message, and timer fields as [`Spec`] lists over the JSON draft.

use orbit_ui::Translator;
use serde_json::{json, Value};

use super::form::{ClockPeriod, Form, Kind, Spec};

const ICONS: &str = include_str!("../../../orbit-host/assets/macro-icons.json");

/// `macroIconCatalogue`: `(id, label)` of the built-in icons, with a symbol or a translated name as the label.
pub fn icon_catalogue(t: Translator) -> Vec<(String, String)> {
    let data: Value = serde_json::from_str(ICONS).unwrap_or(Value::Null);
    let mut icons = Vec::new();
    for entry in data["symbols"].as_str().unwrap_or("").split('|') {
        if let Some((name, symbol)) = entry.split_once(':') {
            let label = t.t(&format!("automation.macros.icon.{name}"));
            icons.push((format!("ImageType{name}"), format!("{symbol} {label}")));
        }
    }
    for (index, name) in data["digits"].as_str().unwrap_or("").split('|').enumerate() {
        icons.push((format!("ImageType{name}"), ((index + 1) % 10).to_string()));
    }
    for letter in data["letters"].as_str().unwrap_or("").chars() {
        icons.push((format!("ImageTypeLetter{letter}"), letter.to_string()));
    }
    icons
}

fn choose_icon(form: &mut Form, _path: &str, id: &str) {
    form.set("imageType", json!(id));
    form.set("imageData", Value::Null);
}

pub fn macro_specs(draft: &Value, collections: &[Value], t: Translator) -> Vec<Spec> {
    let mut specs = vec![
        Spec::new("title", t.t("automation.macros.name"), Kind::Text),
        Spec::new(
            "triggerOnStartup",
            t.t("automation.macros.startup"),
            Kind::Check,
        ),
    ];
    for collection in collections {
        if let Some(id) = collection["id"].as_str() {
            specs.push(Spec::new(
                "collectionIds",
                collection["title"].as_str().unwrap_or(id),
                Kind::Member(id.to_string()),
            ));
        }
    }
    let current = if draft["imageData"].is_string() {
        String::new()
    } else {
        draft["imageType"]
            .as_str()
            .unwrap_or("ImageTypeDefault")
            .to_string()
    };
    specs.push(Spec::new(
        "imageType",
        t.t("automation.macros.builtInIcon"),
        Kind::Hook(icon_catalogue(t), choose_icon, current),
    ));
    specs
}

pub fn choose_message_theme(form: &mut Form, assignment: &str) {
    let (theme, slide) = assignment.split_once("::").unwrap_or(("", ""));
    form.set(
        "themeId",
        if theme.is_empty() {
            Value::Null
        } else {
            json!(theme)
        },
    );
    form.set(
        "themeSlideId",
        if slide.is_empty() {
            Value::Null
        } else {
            json!(slide)
        },
    );
}

pub fn set_message_dismiss(form: &mut Form, mode: &str, seconds: Option<f64>) {
    form.set("clearType", json!(mode));
    form.set("clearAfterSeconds", json!(seconds));
}

pub fn message_text_content(text: &str) -> orbit_ui::controls::InputContent {
    use orbit_ui::controls::{InlineToken, InputContent};
    let mut content = InputContent::new(text);
    for range in super::validate::placeholder_ranges(text) {
        let name = &text[range.start + 1..range.end - 1];
        let token = InlineToken::new(name, &text[range.clone()]).with_label(name);
        if let Ok(updated) = content.clone().with_token(range, token) {
            content = updated;
        }
    }
    content
}

pub fn message_text_spec(t: Translator) -> Spec {
    Spec::new("text", t.t("automation.messages.text"), Kind::MessageText)
}

pub fn message_value_spec(name: &str, t: Translator) -> Spec {
    Spec::new(
        format!("tokenValues.{name}"),
        t.t("automation.messages.tokenValue"),
        Kind::Text,
    )
}

pub fn message_token_specs(
    index: usize,
    tokens: &[Value],
    workspace: &Value,
    t: Translator,
) -> Vec<Spec> {
    let token = &tokens[index];
    let at = |field: &str| format!("tokens.{index}.{field}");
    let mut specs = Vec::new();
    match token["type"].as_str() {
        Some("text") => {
            if let Some(name) = token["name"].as_str().filter(|name| {
                !name.trim().is_empty()
                    && tokens.iter().filter(|token| token["name"] == *name).count() == 1
            }) {
                specs.push(message_value_spec(name, t));
            }
        }
        Some("clock") => {
            let options = |formats: &[(&str, &str)]| {
                formats
                    .iter()
                    .map(|(value, label)| (value.to_string(), t.t(label)))
                    .collect()
            };
            for (field, label, default, formats) in [
                (
                    "dateFormat",
                    "automation.messages.clockDate",
                    "hidden",
                    &[
                        ("hidden", "theme.linkedText.timerFormat.none"),
                        ("dmy", "automation.messages.clockDateDmy"),
                        ("mdy", "automation.messages.clockDateMdy"),
                        ("iso", "automation.messages.clockDateIso"),
                    ][..],
                ),
                (
                    "timeFormat",
                    "automation.messages.clockTime",
                    "seconds",
                    &[
                        ("hidden", "theme.linkedText.timerFormat.none"),
                        ("minutes", "automation.messages.clockMinutes"),
                        ("seconds", "automation.messages.clockSeconds"),
                    ][..],
                ),
            ] {
                specs.push(Spec::new(
                    at(field),
                    t.t(label),
                    Kind::Hook(
                        options(formats),
                        set_clock_format,
                        token[field].as_str().unwrap_or(default).to_owned(),
                    ),
                ));
            }
            if token["timeFormat"] != "hidden" {
                specs.push(Spec::new(
                    at("use24Hour"),
                    t.t("theme.linkedText.timerFormat.use24Hour"),
                    Kind::On,
                ));
            }
        }
        Some("timer") => {
            let timers = std::iter::once((String::new(), t.t("automation.messages.chooseTimer")))
                .chain(
                    workspace["countdownTimers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|timer| {
                            Some((
                                timer["id"].as_str()?.to_owned(),
                                timer["name"].as_str()?.to_owned(),
                            ))
                        }),
                )
                .collect();
            specs.push(Spec::new(
                at("timerId"),
                t.t("automation.messages.timer"),
                Kind::Choice(timers),
            ));
        }
        _ => {}
    }
    specs
}

fn set_clock_format(form: &mut Form, path: &str, value: &str) {
    form.set(path, json!(value));
}

pub fn add_quick_token(form: &mut Form, name: &str, kind: &str, timer_id: Option<&str>) {
    if name.trim().is_empty() || name.contains(['{', '}']) {
        return;
    }
    prune_message_tokens(&mut form.draft);
    let mut tokens = form.draft["tokens"].as_array().cloned().unwrap_or_default();
    if !tokens.iter().any(|token| token["name"] == name) {
        let mut token = json!({"id":uuid::Uuid::new_v4().to_string(), "name":name, "type":kind});
        if let Some(id) = timer_id {
            token["timerId"] = json!(id);
        }
        tokens.push(token);
        form.set("tokens", json!(tokens));
        if kind == "text" {
            if form.draft["tokenValues"].is_null() {
                form.set("tokenValues", json!({}));
            }
            if let Some(values) = form.draft["tokenValues"].as_object_mut() {
                values.entry(name).or_insert(json!(""));
            }
        }
    }
    let text = form.draft["text"].as_str().unwrap_or("");
    let separator = if text.is_empty() || text.ends_with(char::is_whitespace) {
        ""
    } else {
        " "
    };
    form.set("text", json!(format!("{text}{separator}{{{name}}}")));
    form.refresh();
}

pub(super) fn prune_message_tokens(draft: &mut Value) {
    let Some(fields) = draft.as_object_mut() else {
        return;
    };
    let text = fields
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let names = super::validate::placeholders(&text);
    if let Some(tokens) = fields.get_mut("tokens").and_then(Value::as_array_mut) {
        tokens.retain(|token| {
            token["name"]
                .as_str()
                .is_some_and(|name| names.contains(&name))
        });
    }
    if let Some(values) = fields.get_mut("tokenValues").and_then(Value::as_object_mut) {
        values.retain(|name, _| names.contains(&name.as_str()));
    }
}

/// `saveMessage`: manual and after-timers messages carry no duration; the title is trimmed.
pub fn message_to_save(draft: &Value) -> Value {
    let mut saved = draft.clone();
    prune_message_tokens(&mut saved);
    saved["title"] = json!(draft["title"].as_str().unwrap_or("").trim());
    if matches!(draft["clearType"].as_str(), Some("manual" | "after-timers")) {
        if let Some(object) = saved.as_object_mut() {
            object.remove("clearAfterSeconds");
        }
    }
    saved
}

fn set_timer_type(form: &mut Form, _path: &str, kind: &str) {
    let seconds = {
        use chrono::Timelike;
        chrono::Local::now().num_seconds_from_midnight()
    };
    let patch = super::validate::timer_type_patch(kind, seconds);
    for (key, value) in patch.as_object().into_iter().flatten() {
        form.set(key, value.clone());
    }
    if form.draft["format"]["targetTimePeriod"].is_string() {
        form.set("format.targetTimePeriod", Value::Null);
    }
    // The fields of the other types do not apply any more.
    for key in [
        "durationSeconds",
        "targetTimeSeconds",
        "elapsedStartSeconds",
        "elapsedEndSeconds",
    ] {
        if !patch
            .as_object()
            .is_some_and(|fields| fields.contains_key(key))
        {
            form.set(key, Value::Null);
        }
    }
}

fn set_timer_period(form: &mut Form, path: &str, value: &str) {
    form.set(path, json!(value));
    if let Some(seconds) = form.draft["targetTimeSeconds"].as_f64() {
        let period = ClockPeriod::from_timer(&form.draft);
        let adjusted = period.retarget(seconds);
        if adjusted != seconds {
            form.set("targetTimeSeconds", json!(adjusted));
        }
    }
}

pub fn timer_configuration_specs(draft: &Value, t: Translator) -> Vec<Spec> {
    let kind = draft["type"].as_str().unwrap_or("countdown");
    let mut specs = vec![Spec::new(
        "type",
        t.t("timer.type"),
        Kind::Hook(
            [
                ("countdown", "timer.type.countdown"),
                ("countdown-to-time", "timer.type.countdownToTime"),
                ("elapsed", "timer.type.elapsed"),
            ]
            .iter()
            .map(|(value, key)| (value.to_string(), t.t(key)))
            .collect(),
            set_timer_type,
            kind.to_string(),
        ),
    )];
    match kind {
        "countdown-to-time" => {
            let period = ClockPeriod::from_timer(draft);
            specs.push(Spec::new(
                "targetTimeSeconds",
                t.t("timer.targetTime"),
                Kind::ClockTime(period),
            ));
            let mut format = Spec::new(
                "format.targetTimePeriod",
                t.t("timer.period.fullDay"),
                Kind::Hook(
                    [ClockPeriod::Am, ClockPeriod::Pm, ClockPeriod::FullDay]
                        .map(|option| (option.key().to_owned(), option.label(t)))
                        .into(),
                    set_timer_period,
                    period.key().to_owned(),
                ),
            );
            format.bare = true;
            specs.push(format);
        }
        "elapsed" => specs.extend([
            Spec::new("elapsedStartSeconds", t.t("timer.startAt"), Kind::Time),
            Spec::new("elapsedEndSeconds", t.t("timer.endAt"), Kind::Time),
        ]),
        _ => specs.push(Spec::new(
            "durationSeconds",
            t.t("timer.duration"),
            Kind::Time,
        )),
    }
    specs.push(Spec::new(
        "allowsOverrun",
        t.t("timer.allowOverrun"),
        Kind::Check,
    ));
    specs
}

const TIMER_FIELDS: [&str; 8] = [
    "name",
    "allowsOverrun",
    "durationSeconds",
    "type",
    "targetTimeSeconds",
    "elapsedEndSeconds",
    "elapsedStartSeconds",
    "format",
];

/// The `update` patch of an edited timer: every definition field that differs from the saved one, with `null` for
/// the optional fields that were cleared. `None` when nothing changed.
pub fn timer_patch(original: &Value, draft: &Value) -> Option<Value> {
    let mut patch = serde_json::Map::new();
    for key in TIMER_FIELDS {
        if original[key] != draft[key] {
            patch.insert(key.to_string(), draft[key].clone());
        }
    }
    if patch.get("durationSeconds").is_some_and(Value::is_null) {
        patch.remove("durationSeconds");
    }
    (!patch.is_empty()).then(|| Value::Object(patch))
}
