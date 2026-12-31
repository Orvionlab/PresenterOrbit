//! The question about error reports, shown until the operator has answered it.

use gpui::{div, prelude::*, Context, Window};
use orbit_ui::controls::{ActionButton, ButtonVariant, Dialog};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use crate::settings::persist;
use crate::state::runtime::Runtime;

pub struct ErrorReportsNotice {
    runtime: Runtime,
    unanswered: bool,
    dismissed: bool,
    error: Option<String>,
}

impl ErrorReportsNotice {
    pub fn new(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        if super::configured() {
            cx.observe(&runtime.output, |this, output, cx| {
                // Null is the host's "not answered"; the key is absent until the settings are loaded.
                let answer = output.read(cx).settings["generalSettings"].get("errorReports");
                let unanswered = answer == Some(&Value::Null);
                if this.unanswered != unanswered {
                    this.unanswered = unanswered;
                    cx.notify();
                }
            })
            .detach();
        }
        Self {
            runtime,
            unanswered: false,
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
}

impl Render for ErrorReportsNotice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.unanswered || self.dismissed {
            return div().into_any_element();
        }
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let weak = cx.weak_entity();
        Dialog::new(
            "error-reports",
            t.t("errorReports.title"),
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
                .child(div().child(t.t("errorReports.purpose")))
                .child(div().child(t.t("errorReports.contents")))
                .children(self.error.clone().map(|error| {
                    div()
                        .id("error-reports-error")
                        .text_color(theme.colors.warning)
                        .child(error)
                })),
        )
        .footer(
            ActionButton::new("error-reports-off", t.t("errorReports.off"))
                .variant(ButtonVariant::Secondary)
                .on_click(cx.listener(|this, _, _, cx| this.answer(false, cx))),
        )
        .footer(
            ActionButton::new("error-reports-on", t.t("errorReports.on"))
                .on_click(cx.listener(|this, _, _, cx| this.answer(true, cx))),
        )
        .into_any_element()
    }
}
