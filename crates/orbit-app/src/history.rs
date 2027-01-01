//! Undo, Redo and the History window. The host keeps the changes of the open workspace
//! (`orbit-host/src/workspace_history.rs`); this lists them and takes them back.

use chrono::{DateTime, FixedOffset, Local};
use gpui::{
    div, list, prelude::*, px, App, Context, FontWeight, ListAlignment, ListState, SharedString,
    Task, Window,
};
use orbit_ui::controls::{
    list_row_without_hover, ActionButton, ButtonVariant, EmptyState, Scrollbar,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use crate::auxiliary::AuxiliaryWindows;
use crate::canvas::ThemeDocument;
use crate::state::runtime::Runtime;
use crate::windows::Kind;

/// Takes back a change, or does it again, and reports it in the status line and the answer. Without `id` this is
/// the last one.
pub fn change(runtime: &Runtime, undo: bool, id: Option<u64>, cx: &mut App) -> Task<String> {
    let path = runtime.content.read(cx).workspace_path.clone();
    if path.is_empty() {
        return Task::ready(String::new());
    }
    let (host, scope) = (runtime.host.clone(), path.clone());
    let answer = runtime.lanes.workspace(&path, move |_| {
        host.invoke(
            "changeWorkspaceHistory",
            vec![json!(scope), json!(undo), json!(id)],
        )
    });
    let runtime = runtime.clone();
    cx.spawn(async move |cx| {
        let result = match answer.await {
            Ok(Ok(response)) if response["changed"] == true => {
                let revision = response["revision"].as_u64().unwrap_or_default();
                let entry = response["entry"].clone();
                runtime
                    .answered_snapshot(cx, &path, response)
                    .await
                    .map(|snapshot| Ok((revision, entry, snapshot)))
            }
            Ok(Ok(response)) => Ok(Err(response["blocked"].clone())),
            Ok(Err(error)) => Err(error),
            Err(_) => Err("The workspace queue stopped.".to_string()),
        };
        cx.update(|cx| {
            if runtime.content.read(cx).workspace_path != path {
                return String::new();
            }
            let t = *cx.global::<Translator>();
            let message = match result {
                Ok(Ok((revision, entry, snapshot))) => {
                    ThemeDocument::publish_snapshot(&runtime, revision, snapshot, cx);
                    runtime.drop_missing_items(cx);
                    let (name, detail) = describe(&entry, t);
                    let key = if undo {
                        "history.undone"
                    } else {
                        "history.redone"
                    };
                    t.format(key, &[("change", &format!("{name} ({detail})"))])
                }
                Ok(Err(reason)) => t.t(&match reason.as_str() {
                    Some("empty") if undo => "history.blocked.empty.undo".to_string(),
                    Some("empty") => "history.blocked.empty.redo".to_string(),
                    reason => format!("history.blocked.{}", reason.unwrap_or("changed")),
                }),
                Err(error) => t.format("history.failed", &[("error", &error)]),
            };
            runtime.status.update(cx, |status, cx| {
                status.message = message.clone();
                cx.notify();
            });
            message
        })
    })
}

/// The name of the changed content, and its kind with what happened to it.
fn describe(entry: &Value, t: Translator) -> (String, String) {
    let kind = t.t(&format!(
        "history.type.{}",
        entry["key"].as_str().unwrap_or_default()
    ));
    let name = entry["name"].as_str().unwrap_or(&kind).to_string();
    let count = entry["count"].as_u64().unwrap_or_default();
    let name = if count > 1 {
        t.format(
            "history.more",
            &[("name", &name), ("count", &(count - 1).to_string())],
        )
    } else {
        name
    };
    let slides = entry["slides"] == true;
    let mut parts = Vec::new();
    if let Some(previous) = entry["renamed"].as_str() {
        parts.push(t.format("history.renamed", &[("name", previous)]));
    }
    for (field, slide_key, item_key) in [
        ("added", "history.slidesAdded", "history.itemsAdded"),
        ("removed", "history.slidesRemoved", "history.itemsRemoved"),
    ] {
        if let Some(count) = entry[field].as_u64().filter(|count| *count > 0) {
            let key = if slides { slide_key } else { item_key };
            parts.push(t.format(key, &[("count", &count.to_string())]));
        }
    }
    if let Some(changed) = entry["changed"].as_array().filter(|list| !list.is_empty()) {
        parts.push(if slides {
            let mut numbers: Vec<String> = changed.iter().take(5).map(Value::to_string).collect();
            if changed.len() > numbers.len() {
                numbers.push("…".into());
            }
            t.format("history.slidesChanged", &[("numbers", &numbers.join(", "))])
        } else {
            t.format(
                "history.itemsChanged",
                &[("count", &changed.len().to_string())],
            )
        });
    }
    if entry["moved"] == true {
        parts.push(t.t("history.moved"));
    }
    if parts.is_empty() {
        parts.push(t.t(&format!(
            "history.{}",
            entry["action"].as_str().unwrap_or("changed")
        )));
    }
    (name, format!("{kind} · {}", parts.join(" · ")))
}

/// One line of the window: a day, or a change by its place in `entries`.
enum Row {
    Day(String),
    Change(usize),
}

fn local_time(entry: &Value) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(entry["at"].as_str()?).ok()
}

fn rows(entries: &[Value], t: Translator) -> Vec<Row> {
    let today = Local::now().date_naive();
    let mut rows = Vec::new();
    let mut shown = None;
    for (index, entry) in entries.iter().enumerate() {
        let day = local_time(entry).map(|at| at.date_naive());
        if let Some(day) = day.filter(|day| shown != Some(*day)) {
            shown = Some(day);
            rows.push(Row::Day(if day == today {
                t.t("history.today")
            } else if today.pred_opt() == Some(day) {
                t.t("history.yesterday")
            } else {
                day.format("%d-%m-%Y").to_string()
            }));
        }
        rows.push(Row::Change(index));
    }
    rows
}

pub struct HistoryView {
    runtime: Runtime,
    entries: Vec<Value>,
    rows: Vec<Row>,
    error: Option<String>,
    /// The result of the last button pressed here.
    message: String,
    /// Drops the answer of an older request.
    request: u64,
    scroll: ListState,
}

impl HistoryView {
    pub fn new(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        cx.observe(&runtime.content, |view, _, cx| {
            if AuxiliaryWindows::is_open(cx, Kind::History) {
                view.refresh(cx);
            }
        })
        .detach();
        Self {
            runtime,
            entries: Vec::new(),
            rows: Vec::new(),
            error: None,
            message: String::new(),
            request: 0,
            scroll: ListState::new(0, ListAlignment::Top, px(300.)),
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.request += 1;
        let request = self.request;
        let path = self.runtime.content.read(cx).workspace_path.clone();
        if path.is_empty() {
            return;
        }
        let host = self.runtime.host.clone();
        cx.spawn(async move |view, cx| {
            let listed = cx
                .background_spawn(
                    async move { host.invoke("listWorkspaceHistory", vec![json!(path)]) },
                )
                .await;
            view.update(cx, |view, cx| {
                if view.request != request {
                    return;
                }
                match listed {
                    Ok(mut listed) => {
                        view.error = None;
                        view.entries = match listed["entries"].take() {
                            Value::Array(entries) => entries,
                            _ => Vec::new(),
                        };
                        let rows = rows(&view.entries, *cx.global::<Translator>());
                        if rows.len() != view.rows.len() {
                            view.scroll.reset(rows.len());
                        }
                        view.rows = rows;
                    }
                    Err(error) => view.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn row(&self, row: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let index = match self.rows.get(row) {
            Some(Row::Change(index)) => *index,
            Some(Row::Day(day)) => {
                return div()
                    .w_full()
                    .px(theme.metrics.space_sm)
                    .py(theme.metrics.space_xs)
                    .bg(theme.colors.panel_bg)
                    .text_size(theme.metrics.font_sm)
                    .text_color(theme.colors.text_muted)
                    .child(day.clone())
                    .into_any_element()
            }
            None => return div().into_any_element(),
        };
        let entry = &self.entries[index];
        let undone = entry["undone"] == true;
        let id = entry["id"].as_u64();
        let blocked = entry["blocked"].as_str();
        let (name, mut detail) = describe(entry, t);
        if let Some(at) = local_time(entry) {
            detail = format!("{detail} · {}", at.format("%H:%M:%S"));
        }
        // An undone change can only wait for the ones before it, which needs no reason.
        if let Some(reason) = blocked.filter(|reason| !undone || *reason != "changed") {
            detail = format!("{detail} · {}", t.t(&format!("history.blocked.{reason}")));
        }
        let label = t.t(if undone {
            "history.redo"
        } else {
            "history.undo"
        });
        list_row_without_hover(
            SharedString::from(format!("history-row-{index}")),
            false,
            cx,
        )
        .h_auto()
        .py(theme.metrics.space_xs)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .when(undone, |name| {
                            name.line_through().text_color(theme.colors.text_muted)
                        })
                        .child(name),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(theme.metrics.font_sm)
                        .text_color(theme.colors.text_muted)
                        .child(detail),
                ),
        )
        .child(
            ActionButton::new(SharedString::from(format!("history-change-{index}")), label)
                .variant(ButtonVariant::Secondary)
                .compact()
                .disabled(blocked.is_some())
                .on_click(cx.listener(move |view, _, _, cx| {
                    let changed = change(&view.runtime, !undone, id, cx);
                    cx.spawn(async move |view, cx| {
                        let message = changed.await;
                        view.update(cx, |view, cx| {
                            view.message = message;
                            cx.notify();
                        })
                        .ok();
                    })
                    .detach();
                })),
        )
        .into_any_element()
    }
}

impl Render for HistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        if let Some(error) = &self.error {
            return EmptyState::new(error.clone()).into_any_element();
        }
        if self.entries.is_empty() {
            return EmptyState::new(t.t("history.empty")).into_any_element();
        }
        let message = self.message.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .pr(theme.metrics.scrollbar_width())
                    .child(
                        list(
                            self.scroll.clone(),
                            cx.processor(|view, row, _, cx| view.row(row, cx)),
                        )
                        .size_full(),
                    )
                    .child(Scrollbar::vertical("history-scroll", &self.scroll)),
            )
            .when(!message.is_empty(), |view| {
                view.child(
                    div()
                        .flex_none()
                        .border_t_1()
                        .border_color(theme.colors.border)
                        .px(theme.metrics.panel_padding)
                        .py(theme.metrics.space_sm)
                        .text_size(theme.metrics.font_sm)
                        .text_color(theme.colors.text_muted)
                        .child(message),
                )
            })
            .into_any_element()
    }
}
