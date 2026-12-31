//! The question about error reports, shown until the operator has answered it, and after a crash the question
//! whether to send that crash file. A crash during a show is asked about at the next start.

use gpui::{div, prelude::*, Context, Window};
use orbit_ui::controls::{ActionButton, ButtonVariant, Dialog};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::crashes::{self, Crash};
use crate::settings::persist;
use crate::state::runtime::Runtime;

pub struct ErrorReportsNotice {
    runtime: Runtime,
    /// The saved choice; `None` until the settings are loaded.
    choice: Option<Value>,
    crashes: Vec<Crash>,
    dismissed: bool,
    error: Option<String>,
}

impl ErrorReportsNotice {
    pub fn new(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        if super::configured() {
            cx.observe(&runtime.output, |this, output, cx| {
                // Null is the host's "not answered"; the key is absent until the settings are loaded.
                let choice = output.read(cx).settings["generalSettings"].get("errorReports");
                if this.choice.as_ref() != choice {
                    this.choice = choice.cloned();
                    cx.notify();
                }
            })
            .detach();
            cx.spawn(async move |this, cx| {
                match cx.background_spawn(async { crashes::waiting() }).await {
                    Ok(crashes) => {
                        let _ = this.update(cx, |this, cx| {
                            this.crashes = crashes;
                            cx.notify();
                        });
                    }
                    Err(error) => eprintln!("[error-reports] {error}"),
                }
            })
            .detach();
        }
        Self {
            runtime,
            choice: None,
            crashes: Vec::new(),
            dismissed: false,
            error: None,
        }
    }

    fn answer(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let settings = persist::shown(&self.runtime, cx);
        let payload = persist::general_payload(&settings, &json!({ "errorReports": enabled }));
        let task = persist::save(&self.runtime, cx, payload);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.error = result.err();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_privacy(&self, cx: &mut Context<Self>) {
        let host = self.runtime.host.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    host.invoke("openExternalUrl", vec![json!(crate::settings::PRIVACY_URL)])
                })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(error);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn answer_crashes(&mut self, send: bool, cx: &mut Context<Self>) {
        let crashes = self.crashes.clone();
        let task = cx.background_spawn(async move {
            if send {
                crashes::send(&crashes)
            } else {
                crashes::delete(&crashes)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.crashes.clear(),
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// What happened, and what the crash files hold.
pub fn crash_texts(crashes: &[Crash], t: Translator) -> Vec<String> {
    let bytes: u64 = crashes.iter().map(|crash| crash.bytes).sum();
    let size = format!("{:.1} MB", bytes as f64 / 1_000_000.);
    let mut texts: Vec<String> = crashes
        .iter()
        .map(|crash| {
            let key = match (crash.process.as_str(), crash.kind.as_str()) {
                (_, "hang") => "crashReport.hang",
                ("output", _) => "crashReport.output",
                _ => "crashReport.app",
            };
            let time = chrono::DateTime::<chrono::Local>::from(crash.time);
            t.format(key, &[("time", &time.format("%Y-%m-%d %H:%M").to_string())])
        })
        .collect();
    texts.extend([
        t.t("crashReport.purpose"),
        t.format("crashReport.contents", &[("size", &size)]),
        t.t("crashReport.private"),
    ]);
    texts
}

impl Render for ErrorReportsNotice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unanswered = self.choice == Some(Value::Null);
        let crashed = self.choice == Some(Value::Bool(true)) && !self.crashes.is_empty();
        if self.dismissed || !(unanswered || crashed) {
            return div().into_any_element();
        }
        let t = *cx.global::<Translator>();
        let (title, texts, off, on) = if unanswered {
            (
                "errorReports.title",
                vec![t.t("errorReports.purpose"), t.t("errorReports.contents")],
                "errorReports.off",
                "errorReports.on",
            )
        } else {
            (
                "crashReport.title",
                crash_texts(&self.crashes, t),
                "crashReport.off",
                "crashReport.on",
            )
        };
        let answer = move |this: &mut Self, yes: bool, cx: &mut Context<Self>| {
            if unanswered {
                this.answer(yes, cx);
            } else {
                this.answer_crashes(yes, cx);
            }
        };
        let theme = *cx.theme();
        let weak = cx.weak_entity();
        Dialog::new(
            "error-reports",
            t.t(title),
            t.t("errorReports.later"),
            move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.dismissed = true;
                    cx.notify();
                });
            },
        )
        .width(gpui::px(440.))
        .close_on_backdrop(false)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(theme.metrics.space_md)
                .children(texts.into_iter().map(|text| div().child(text)))
                .child(
                    div().flex().child(
                        ActionButton::new("error-reports-privacy", t.t("legal.privacy"))
                            .variant(ButtonVariant::Secondary)
                            .on_click(cx.listener(|this, _, _, cx| this.open_privacy(cx))),
                    ),
                )
                .children(self.error.clone().map(|error| {
                    div()
                        .id("error-reports-error")
                        .text_color(theme.colors.warning)
                        .child(error)
                })),
        )
        .footer(
            ActionButton::new("error-reports-off", t.t(off))
                .variant(ButtonVariant::Secondary)
                .on_click(cx.listener(move |this, _, _, cx| answer(this, false, cx))),
        )
        .footer(
            ActionButton::new("error-reports-on", t.t(on))
                .on_click(cx.listener(move |this, _, _, cx| answer(this, true, cx))),
        )
        .into_any_element()
    }
}
