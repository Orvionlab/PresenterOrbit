//! The startup update dialog (`StartupUpdateDialog.tsx`): shown once when the startup check found an update.

use std::time::Duration;

use gpui::{div, prelude::*, AnyElement, App, Context, Window};
use orbit_ui::controls::{ActionButton, ButtonVariant, Dialog, ProgressBar};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::Value;

use crate::state::runtime::Runtime;

/// How often a running download is read for its progress.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// Whether an update waits to be installed. A failed installation keeps its version, so it can be tried again;
/// a failed check has none.
pub fn can_install(status: &Value) -> bool {
    matches!(status["status"].as_str(), Some("available" | "error"))
        && status["version"].is_string()
}

/// The current step of a running installation, with the size and percentage of the download.
pub fn install_progress(status: &Value, cx: &App) -> Option<AnyElement> {
    let state = status["status"].as_str()?;
    if !matches!(state, "downloading" | "installing") {
        return None;
    }
    let theme = cx.theme();
    let label = Runtime::translator(cx).t(&format!("settings.updates.{state}"));
    let megabytes = |bytes: f64| bytes / 1_000_000.;
    let downloaded = status["downloaded"].as_f64().unwrap_or(0.);
    let total = status["total"].as_f64().filter(|total| *total > 0.);
    let detail = (state == "downloading").then(|| match total {
        Some(total) => format!(
            "{:.0} / {:.0} MB · {:.0}%",
            megabytes(downloaded),
            megabytes(total),
            (downloaded / total * 100.).floor()
        ),
        None => format!("{:.0} MB", megabytes(downloaded)),
    });
    Some(
        div()
            .id("update-progress")
            .flex()
            .flex_col()
            .gap(theme.metrics.space_sm)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(theme.metrics.space_sm)
                    .child(div().min_w_0().child(label.clone()))
                    .children(detail.map(|detail| div().flex_none().child(detail))),
            )
            .children(total.map(|total| {
                ProgressBar::new("update-progress-bar", label, (downloaded / total) as f32)
            }))
            .into_any_element(),
    )
}

pub struct StartupUpdate {
    runtime: Runtime,
    status: Option<Value>,
    error: Option<String>,
    dismissed: bool,
    installing: bool,
}

impl StartupUpdate {
    pub fn new(runtime: Runtime) -> Self {
        Self {
            runtime,
            status: None,
            error: None,
            dismissed: false,
            installing: false,
        }
    }

    /// Takes the answer of the startup check; only an available update from that check opens the dialog.
    pub fn offer(&mut self, status: Value, cx: &mut Context<Self>) {
        if status["startupCheck"] == true && status["status"] == "available" {
            self.status = Some(status);
            cx.notify();
        }
    }

    fn visible(&self) -> bool {
        !self.dismissed && self.status.is_some()
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.installing {
            self.dismissed = true;
            cx.notify();
        }
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        if self.installing {
            return;
        }
        self.installing = true;
        self.error = None;
        cx.notify();
        let host = self.runtime.host.clone();
        cx.spawn(async move |this, cx| {
            let install = cx.background_spawn({
                let host = host.clone();
                async move { host.invoke("installAppUpdate", Vec::new()) }
            });
            let mut install = std::pin::pin!(futures::FutureExt::fuse(install));
            loop {
                let poll = cx.background_executor().timer(PROGRESS_INTERVAL);
                futures::select_biased! {
                    result = install => {
                        let _ = this.update(cx, |this, cx| {
                            this.installing = false;
                            match result {
                                Ok(status) => {
                                    // The installer runs and the application is closing.
                                    this.installing = status["status"] == "installing";
                                    this.error = status["error"].as_str().map(str::to_string);
                                    this.status = Some(status);
                                }
                                Err(error) => this.error = Some(error),
                            }
                            cx.notify();
                        });
                        break;
                    }
                    _ = futures::FutureExt::fuse(poll) => {
                        let host = host.clone();
                        let status = cx
                            .background_spawn(async move { host.invoke("getAppUpdateStatus", Vec::new()) })
                            .await;
                        if let Ok(status) = status {
                            let _ = this.update(cx, |this, cx| {
                                this.status = Some(status);
                                cx.notify();
                            });
                        }
                    }
                }
            }
        })
        .detach();
    }
}

impl Render for StartupUpdate {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible() {
            return div().into_any_element();
        }
        let t: Translator = Runtime::translator(cx);
        let status = self.status.clone().expect("visible implies a status");
        let theme = *cx.theme();
        let weak = cx.weak_entity();
        let error = self
            .error
            .clone()
            .or_else(|| status["error"].as_str().map(str::to_string));
        let busy = self.installing;
        Dialog::new(
            "startup-update",
            t.t("settings.updates.available"),
            t.t("settings.updates.installLater"),
            move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| this.dismiss(cx));
            },
        )
        .width(gpui::px(440.))
        .close_on_backdrop(false)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(theme.metrics.space_md)
                .children(status["version"].as_str().map(|version| {
                    div()
                        .id("startup-update-status")
                        .text_color(theme.colors.text_strong)
                        .child(format!("Presenter Orbit {version}"))
                }))
                .children(
                    status["notes"]
                        .as_str()
                        .map(|notes| div().child(notes.to_string())),
                )
                .children(install_progress(&status, cx))
                .children(error.map(|error| {
                    div()
                        .id("startup-update-error")
                        .text_color(theme.colors.warning)
                        .child(error)
                }))
                .child(
                    div()
                        .text_size(theme.metrics.font_sm)
                        .text_color(theme.colors.text_muted)
                        .child(t.t("settings.updates.restartHint")),
                ),
        )
        .footer(
            ActionButton::new("startup-update-later", t.t("settings.updates.installLater"))
                .variant(ButtonVariant::Secondary)
                .disabled(busy)
                .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))),
        )
        .footer(
            ActionButton::new("startup-update-install", t.t("settings.updates.installNow"))
                .disabled(busy || !can_install(&status))
                .on_click(cx.listener(|this, _, _, cx| this.install(cx))),
        )
        .into_any_element()
    }
}
