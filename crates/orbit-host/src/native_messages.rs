use crate::native_timers::TimerRegistry;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct MessageRuntime {
    instance: Option<String>,
    deadline: Option<Instant>,
    message_timers: TimerRegistry,
}

impl MessageRuntime {
    pub fn refresh(
        &mut self,
        snapshot: &Value,
        timers: &mut TimerRegistry,
    ) -> Result<Option<(Value, Value)>, String> {
        self.refresh_at(snapshot, timers, Instant::now())
    }

    fn refresh_at(
        &mut self,
        snapshot: &Value,
        timers: &mut TimerRegistry,
        now: Instant,
    ) -> Result<Option<(Value, Value)>, String> {
        if snapshot
            .get("activeMessageId")
            .and_then(Value::as_str)
            .is_none()
        {
            self.instance = None;
            self.deadline = None;
            self.message_timers.clear();
            return Ok(None);
        }
        let instance = snapshot["activeMessageInstanceId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Active message instance is required.")?;
        if self.instance.as_deref() != Some(instance) {
            let message = snapshot
                .get("activeMessageDefinition")
                .filter(|value| value.is_object())
                .ok_or("Active message definition is required.")?;
            // Validate every token before starting any timer for this display instance.
            let mut message_timers = TimerRegistry::new();
            refresh(snapshot, timers, &message_timers)?;
            let policy = message.get("clearType").and_then(Value::as_str);
            if !matches!(
                policy,
                None | Some("manual" | "after-time" | "after-timers")
            ) {
                return Err("Unsupported message clear policy.".into());
            }
            let deadline = if policy == Some("after-time")
                || (policy.is_none() && message.get("clearAfterSeconds").is_some())
            {
                let seconds = message["clearAfterSeconds"]
                    .as_f64()
                    .filter(|value| value.is_finite() && *value > 0.0)
                    .ok_or("Message clear duration must be finite and greater than zero.")?;
                let duration = Duration::try_from_secs_f64(seconds)
                    .map_err(|_| "Message clear duration is out of range.")?;
                Some(
                    now.checked_add(duration)
                        .ok_or("Message clear duration is out of range.")?,
                )
            } else {
                None
            };
            let mut started = std::collections::HashSet::new();
            let mut next_timers = timers.clone();
            let mut runs = snapshot["countdownTimerRuns"]
                .as_object()
                .cloned()
                .ok_or("Message timer runs must be an object.")?;
            if let Some(tokens) = message["tokens"].as_array() {
                for token in tokens.iter().filter(|token| token["type"] == "timer") {
                    let (timer, local) = message_timer(token, snapshot)?;
                    let id = timer["id"]
                        .as_str()
                        .ok_or("Message timer target is required.")?;
                    if local {
                        start_message_timer(&mut message_timers, timer)?;
                        continue;
                    }
                    if started.insert(id) {
                        runs.insert(id.into(), start_message_timer(&mut next_timers, timer)?);
                    }
                }
            }
            *timers = next_timers;
            self.message_timers = message_timers;
            self.instance = Some(instance.into());
            self.deadline = deadline;
            if !started.is_empty() || deadline.is_some() {
                let (mut next, mut patch) = refresh(snapshot, timers, &self.message_timers)?
                    .unwrap_or_else(|| (snapshot.clone(), json!({})));
                if !started.is_empty() {
                    next["countdownTimerRuns"] = json!(runs);
                    patch["countdownTimerRuns"] = next["countdownTimerRuns"].clone();
                }
                if let Some(deadline) = deadline {
                    let wall_now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default();
                    let hide_at =
                        wall_now.as_secs_f64() + deadline.duration_since(now).as_secs_f64();
                    next["activeMessageDefinition"]["autoHideAtMs"] = json!(hide_at * 1000.);
                    patch["activeMessageDefinition"] = next["activeMessageDefinition"].clone();
                }
                return Ok(Some((next, patch)));
            }
        }
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            let patch = json!({"activeMessageId":null,"activeMessageInstanceId":null,"activeMessageText":""});
            let mut next = snapshot.clone();
            for (key, value) in patch.as_object().expect("object patch") {
                next[key] = value.clone();
            }
            self.instance = None;
            self.deadline = None;
            return Ok(Some((next, patch)));
        }
        refresh(snapshot, timers, &self.message_timers)
    }
}

fn start_message_timer(timers: &mut TimerRegistry, timer: &Value) -> Result<Value, String> {
    if timer["type"] == "elapsed" {
        timers.control(timer, "reset-to-start", None, 0.0)?;
    }
    timers.control(timer, "reset-and-start", None, 0.0)
}

fn message_timer<'a>(token: &'a Value, snapshot: &'a Value) -> Result<(&'a Value, bool), String> {
    if let Some(timer) = token.get("timer") {
        if timer["id"] != token["id"] || !valid_message_timer(timer) {
            return Err("Message timer configuration is invalid.".into());
        }
        return Ok((timer, true));
    }
    let id = token["timerId"]
        .as_str()
        .ok_or("Message timer target is required.")?;
    snapshot["countdownTimers"]
        .as_array()
        .and_then(|timers| timers.iter().find(|timer| timer["id"] == id))
        .map(|timer| (timer, false))
        .ok_or_else(|| format!("Message timer has been retired: {id}"))
}

pub fn valid_message_timer(timer: &Value) -> bool {
    let seconds = |key| {
        timer[key]
            .as_f64()
            .filter(|value| value.is_finite() && *value >= 0.)
    };
    timer["id"].as_str().is_some_and(|id| !id.is_empty())
        && timer["allowsOverrun"].is_boolean()
        && match timer["type"].as_str() {
            Some("countdown") => seconds("durationSeconds").is_some(),
            Some("countdown-to-time") => {
                seconds("targetTimeSeconds").is_some_and(|value| value < 86_400.)
            }
            Some("elapsed") => seconds("elapsedStartSeconds").is_some_and(|start| {
                timer["elapsedEndSeconds"].is_null()
                    || seconds("elapsedEndSeconds").is_some_and(|end| end >= start)
            }),
            _ => false,
        }
}

fn refresh(
    snapshot: &Value,
    timers: &TimerRegistry,
    message_timers: &TimerRegistry,
) -> Result<Option<(Value, Value)>, String> {
    let Some(id) = snapshot.get("activeMessageId").and_then(Value::as_str) else {
        return Ok(None);
    };
    let Some(message) = snapshot
        .get("activeMessageDefinition")
        .filter(|v| !v.is_null())
    else {
        return Ok(None);
    };
    if message.get("id").and_then(Value::as_str) != Some(id) {
        return Err("Active message definition does not match its id.".into());
    }
    let mut text = message
        .get("text")
        .and_then(Value::as_str)
        .ok_or("Message text is required.")?
        .to_string();
    let mut all_complete = true;
    let mut timer_count = 0;
    if let Some(tokens) = message.get("tokens").and_then(Value::as_array) {
        for token in tokens {
            let name = token
                .get("name")
                .and_then(Value::as_str)
                .ok_or("Message token name is required.")?;
            let value = match token.get("type").and_then(Value::as_str) {
                Some("clock") => clock_text(token)?,
                Some("text") => message
                    .get("tokenValues")
                    .and_then(|v| v.get(name))
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("Missing message token value: {name}"))?
                    .to_string(),
                Some("timer") => {
                    let (timer, local) = message_timer(token, snapshot)?;
                    let registry = if local { message_timers } else { timers };
                    let (millis, complete) = registry.message_value(timer)?;
                    timer_count += 1;
                    all_complete &= complete;
                    let millis = if timer["allowsOverrun"] == true {
                        millis
                    } else {
                        millis.max(0)
                    };
                    if local && !timer["format"]["hour"].is_null() {
                        let format = &timer["format"];
                        crate::native_compositor::format_wall_clock_timer(
                            millis,
                            timer["type"] == "elapsed",
                            chrono::Local::now(),
                            format,
                        )
                        .or_else(|| {
                            crate::native_compositor::format_timer_value_with_style(millis, format)
                        })
                        .unwrap_or_else(|| format_timer(millis))
                    } else {
                        format_timer(millis)
                    }
                }
                _ => return Err("Unsupported message token type.".into()),
            };
            text = text.replace(&format!("{{{name}}}"), &value);
        }
    }
    if let Some(values) = message.get("tokenValues").and_then(Value::as_object) {
        for (name, value) in values {
            if let Some(value) = value.as_str() {
                text = text.replace(&format!("{{{name}}}"), value);
            }
        }
    }
    if text.contains('{') && text.contains('}') {
        return Err("Message contains an unresolved token.".into());
    }
    let after_timers = message.get("clearType").and_then(Value::as_str) == Some("after-timers");
    if after_timers && timer_count == 0 {
        return Err("Clear after timers requires a timer token.".into());
    }
    let patch = if after_timers && all_complete {
        json!({"activeMessageId": null, "activeMessageInstanceId": null, "activeMessageText": ""})
    } else {
        if snapshot.get("activeMessageText").and_then(Value::as_str) == Some(&text) {
            return Ok(None);
        }
        json!({"activeMessageText": text})
    };
    let mut next = snapshot.clone();
    for (key, value) in patch.as_object().expect("object patch") {
        next[key] = value.clone();
    }
    Ok(Some((next, patch)))
}

fn clock_text(token: &Value) -> Result<String, String> {
    let date = token
        .get("dateFormat")
        .map_or(Some("hidden"), Value::as_str);
    let time = token
        .get("timeFormat")
        .map_or(Some("seconds"), Value::as_str);
    let use_24 = token
        .get("use24Hour")
        .map_or(Some(true), Value::as_bool)
        .ok_or("Message clock time preference must be a boolean.")?;
    let date = date
        .and_then(clock_date_pattern)
        .ok_or("Unsupported message clock date format.")?;
    let time = time
        .and_then(|style| clock_time_pattern(style, use_24))
        .ok_or("Unsupported message clock time format.")?;
    let format = [date, time]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(chrono::Local::now().format(&format).to_string())
}

pub fn clock_date_pattern(style: &str) -> Option<&'static str> {
    Some(match style {
        "hidden" => "",
        "dmy" => "%d/%m/%Y",
        "mdy" => "%m/%d/%Y",
        "iso" => "%Y-%m-%d",
        "short-month" => "%b %-d, %Y",
        "long-month" => "%B %-d, %Y",
        "full" => "%A, %-d %B %Y",
        _ => return None,
    })
}

pub fn clock_time_pattern(style: &str, use_24: bool) -> Option<&'static str> {
    Some(match (style, use_24) {
        ("hidden", _) => "",
        ("minutes", true) => "%H:%M",
        ("seconds", true) => "%H:%M:%S",
        ("minutes", false) => "%I:%M %p",
        ("seconds", false) => "%I:%M:%S %p",
        ("seconds-zone-short", true) => "%H:%M:%S %z",
        ("seconds-zone-short", false) => "%I:%M:%S %p %z",
        ("seconds-zone-long", true) => "%H:%M:%S UTC%:z",
        ("seconds-zone-long", false) => "%I:%M:%S %p UTC%:z",
        _ => return None,
    })
}

fn format_timer(milliseconds: i64) -> String {
    let seconds = milliseconds.unsigned_abs() / 1000;
    let hours = seconds / 3600;
    let minutes = seconds / 60 % 60;
    format!(
        "{}{}{minutes}:{:02}",
        if milliseconds < 0 { "−" } else { "" },
        if hours > 0 {
            format!("{hours}:")
        } else {
            String::new()
        },
        seconds % 60
    )
}
