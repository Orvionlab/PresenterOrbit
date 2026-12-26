//! Status-derived values shared by the ProPresenter Remote and Stage Display handlers.

use serde_json::Value;

pub(super) fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value.get(field).and_then(Value::as_str).unwrap_or_default()
}

pub(super) fn array<'a>(status: &'a Value, field: &str) -> Result<&'a Vec<Value>, String> {
    status
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("Status {field} is unavailable."))
}

pub(super) fn workspace_path(status: &Value) -> Result<&str, String> {
    status
        .get("workspacePath")
        .and_then(Value::as_str)
        .ok_or_else(|| "An active workspace is required.".to_string())
}

pub(super) struct Resolved {
    pub slides: Vec<Value>,
    pub cue: Value,
}

pub(super) fn format_clock(milliseconds: i64) -> String {
    let seconds = milliseconds.unsigned_abs() / 1000;
    format!(
        "{}{}:{:02}:{:02}",
        if milliseconds < 0 { "-" } else { "" },
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}
