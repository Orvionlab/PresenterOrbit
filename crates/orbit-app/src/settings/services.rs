//! Updates, ProPresenter import and export, and media cleanup.

use std::time::Duration;

use gpui::{div, prelude::*, AnyElement, Context, SharedString, Window};
use orbit_ui::controls::{
    ActionButton, SegmentedControl, SegmentedOption, SelectOption, ToggleSwitch,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::pro_presenter_import::{
    choices_from_inventory, ExportReview, ProImport, WorkspaceEntry,
};
use super::rows::{column, group, select_row};
use super::ui::OutputField;
use super::ui::{action_row, heading, muted, stack, title};
use super::view::SettingsView;
use crate::auxiliary::AuxiliaryWindows;
use crate::collections::model::Snapshot;
use crate::updates::{can_install, install_progress, PROGRESS_INTERVAL};
use crate::windows::Kind;

pub const MEDIA_IMPORT_SCALES: [&str; 4] = ["fit", "fill", "stretch", "blur"];
pub const MEDIA_IMPORT_BEHAVIORS: [&str; 2] = ["foreground", "background"];
pub const MEDIA_IMPORT_PLAYBACKS: [&str; 2] = ["stop", "loop"];
pub const MEDIA_IMPORT_VIDEO_ENDS: [&str; 5] =
    ["hold", "black", "clear", "fade-black", "fade-clear"];

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImportSection {
    #[default]
    Import,
    Settings,
}

#[derive(Default)]
pub struct Services {
    pub import_section: ImportSection,
    pub update: Option<Value>,
    pub update_error: Option<String>,
    update_poll_error: Option<String>,
    pub update_busy: bool,
    #[cfg_attr(test, allow(dead_code))]
    polling: bool,
    pub import_status: Option<String>,
    pub(super) pro_import: Option<ProImport>,
    pub review: Option<Value>,
    pub cleanup_busy: bool,
    pub cleanup_error: Option<String>,
    pub recovery: Option<String>,
    cleanup_request: u64,
    cleanup_generation: u64,
    cleanup_path: String,
}

impl Services {
    pub(super) fn sync_cleanup_workspace(&mut self, content: &crate::state::slices::Content) {
        let generation = content.load_generation;
        let path = content.workspace_path.as_str();
        if self.cleanup_generation != generation || self.cleanup_path != path {
            self.cleanup_generation = generation;
            path.clone_into(&mut self.cleanup_path);
            self.cleanup_request += 1;
            self.review = None;
            self.cleanup_busy = false;
            self.cleanup_error = None;
            self.recovery = None;
        }
    }
}

/// `busy` of `useAppUpdates`: a running operation, or an update in a working state.
pub fn update_is_busy(update: Option<&Value>, pending: bool) -> bool {
    pending
        || matches!(
            update.and_then(|update| update["status"].as_str()),
            Some("checking" | "downloading" | "installing")
        )
}

impl SettingsView {
    /// Reads the update status once a second while the panel is shown, more often during an operation, and stops
    /// when it is not.
    #[cfg_attr(test, allow(dead_code))]
    fn poll_updates(&mut self, cx: &mut Context<Self>) {
        if self.services.polling {
            return;
        }
        self.services.polling = true;
        self.refresh_update_status(cx);
        cx.spawn(async move |view, cx| loop {
            let Ok(busy) = view.update(cx, |view, _| {
                update_is_busy(view.services.update.as_ref(), view.services.update_busy)
            }) else {
                break;
            };
            let interval = if busy {
                PROGRESS_INTERVAL
            } else {
                Duration::from_secs(1)
            };
            cx.background_executor().timer(interval).await;
            let keep = view.update(cx, |view, cx| {
                if view.panel != "updates" {
                    view.services.polling = false;
                    return false;
                }
                view.refresh_update_status(cx);
                true
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    pub(super) fn refresh_update_status(&mut self, cx: &mut Context<Self>) {
        let host = self.runtime.host.clone();
        cx.spawn(async move |view, cx| {
            let status = cx
                .background_spawn(async move { host.invoke("getAppUpdateStatus", Vec::new()) })
                .await;
            view.update(cx, |view, cx| {
                match status {
                    Ok(status) => {
                        view.services.update = Some(status);
                        view.services.update_poll_error = None;
                    }
                    Err(error) => view.services.update_poll_error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn run_update(&mut self, install: bool, cx: &mut Context<Self>) {
        if self.services.update_busy {
            return;
        }
        self.services.update_busy = true;
        self.services.update_error = None;
        self.services.update_poll_error = None;
        cx.notify();
        let method = if install {
            "installAppUpdate"
        } else {
            "checkAppUpdate"
        };
        self.host_call(method, Vec::new(), cx, |view, result, cx| {
            view.services.update_busy = false;
            match result {
                Ok(status) => view.services.update = Some(status),
                Err(error) => view.services.update_error = Some(error),
            }
            cx.notify();
        });
    }

    fn updates_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(not(test))]
        self.poll_updates(cx);
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let settings = self.settings(cx);
        let update = self.services.update.clone();
        let status = update.as_ref().and_then(|update| update["status"].as_str());
        let busy = update_is_busy(update.as_ref(), self.services.update_busy);
        let weak = cx.weak_entity();
        let version = update
            .as_ref()
            .and_then(|update| update["version"].as_str());
        let headline = match status {
            Some(status) => format!(
                "{}{}",
                t.t(&format!("settings.updates.{status}")),
                version
                    .map(|version| format!(" ({version})"))
                    .unwrap_or_default()
            ),
            None => t.t("settings.updates.loading"),
        };
        let error = self
            .services
            .update_error
            .clone()
            .or_else(|| self.services.update_poll_error.clone())
            .or_else(|| {
                update
                    .as_ref()
                    .and_then(|update| update["error"].as_str().map(str::to_string))
            });
        let mut panel = stack(cx)
            .id("settings-updates")
            .child(title(t.t("settings.updates.title"), cx));
        if let Some(update) = &update {
            panel = panel.child(
                div().w(gpui::px(220.)).child(OutputField::new(
                    t.t("settings.updates.version"),
                    update["currentVersion"]
                        .as_str()
                        .map_or_else(|| self.runtime.host.version().to_string(), str::to_string),
                )),
            );
        }
        let progress = update
            .as_ref()
            .and_then(|update| install_progress(update, cx));
        panel = match progress {
            Some(progress) => panel.child(progress),
            None => panel.child(muted(headline, cx).id("updates-status")),
        };
        panel = panel
            .children(error.map(|error| {
                div()
                    .id("updates-error")
                    .text_color(theme.colors.warning)
                    .child(error)
            }))
            .children(
                update
                    .as_ref()
                    .and_then(|update| update["notes"].as_str())
                    .map(|notes| muted(notes.to_string(), cx)),
            )
            .child(
                action_row(cx)
                    .child(
                        ActionButton::new("updates-check", t.t("settings.updates.check"))
                            .disabled(update.is_none() || busy || status == Some("unconfigured"))
                            .on_click(cx.listener(|view, _, _, cx| view.run_update(false, cx))),
                    )
                    .children(update.as_ref().is_some_and(can_install).then(|| {
                        ActionButton::new("updates-install", t.t("settings.updates.install"))
                            .disabled(busy)
                            .on_click(cx.listener(|view, _, _, cx| view.run_update(true, cx)))
                    })),
            )
            .child(
                action_row(cx)
                    .child(
                        ToggleSwitch::new(
                            "updates-check-on-startup",
                            t.t("settings.updates.checkOnStartup"),
                            settings["generalSettings"]["checkForUpdatesOnStartup"] == json!(true),
                        )
                        .bare()
                        .on_change(move |checked, _, cx| {
                            weak.update(cx, |view, cx| {
                                view.patch_general(json!({"checkForUpdatesOnStartup": checked}), cx)
                            })
                            .ok();
                        }),
                    )
                    .child(
                        div()
                            .text_size(theme.metrics.font_lg)
                            .child(t.t("settings.updates.checkOnStartup")),
                    ),
            )
            .child(muted(t.t("settings.updates.restartHint"), cx));
        panel.into_any_element()
    }

    fn can_start_pro_import(&mut self, cx: &mut Context<Self>) -> bool {
        if matches!(
            self.services.pro_import,
            Some(ProImport::Scanning | ProImport::Importing | ProImport::Exporting)
        ) {
            return false;
        }
        let t = *cx.global::<Translator>();
        if self.runtime.content.read(cx).workspace_path.is_empty() {
            self.services.import_status = Some(t.t("status.import.chooseWorkspace"));
            cx.notify();
            return false;
        }
        true
    }

    fn import_pro_presenter(&mut self, cx: &mut Context<Self>) {
        if !self.can_start_pro_import(cx) {
            return;
        }
        self.services.import_status = None;
        self.services.pro_import = Some(ProImport::Scanning);
        cx.notify();
        self.host_call(
            "listProPresenterWorkspaces",
            Vec::new(),
            cx,
            |view, result, cx| {
                view.services.pro_import =
                    Some(ProImport::ChooseWorkspace(result.and_then(|value| {
                        serde_json::from_value::<Vec<WorkspaceEntry>>(value)
                            .map_err(|error| error.to_string())
                    })));
                cx.notify();
            },
        );
    }

    fn pro_import_failed(&mut self, error: &str, cx: &Context<Self>) {
        let t = *cx.global::<Translator>();
        self.services.pro_import = None;
        self.services.import_status = Some(t.format("status.import.failed", &[("error", error)]));
    }

    pub(crate) fn scan_pro_import(&mut self, path: Option<&str>, cx: &mut Context<Self>) {
        if !self.can_start_pro_import(cx) {
            return;
        }
        self.services.import_status = None;
        self.services.pro_import = Some(ProImport::Scanning);
        cx.notify();
        self.host_call(
            "scanProPresenterWorkspace",
            path.into_iter().map(|path| json!(path)).collect(),
            cx,
            |view, result, cx| {
                let t = *cx.global::<Translator>();
                match result {
                    Ok(result) if result["canceled"] == json!(true) => {
                        view.services.pro_import = None;
                        view.services.import_status = Some(t.t("status.import.canceled"));
                    }
                    Ok(result) => {
                        if let Some(path) = result["path"].as_str() {
                            let (libraries, categories) =
                                choices_from_inventory(&result["inventory"]);
                            view.services.pro_import = Some(ProImport::Select {
                                path: path.to_string(),
                                libraries,
                                categories,
                                collections: result["inventory"]["collections"].clone(),
                            });
                        } else {
                            view.pro_import_failed("The ProPresenter workspace has no path.", cx);
                        }
                    }
                    Err(error) => view.pro_import_failed(&error, cx),
                }
                cx.notify();
            },
        );
    }

    /// Asks about collections the workspace already has, then imports.
    pub(super) fn start_pro_import(&mut self, cx: &mut Context<Self>) {
        use super::pro_presenter_import::{conflicts, selection, Conflicts};
        let Some(ProImport::Select {
            path,
            libraries,
            categories,
            collections,
        }) = self.services.pro_import.as_ref()
        else {
            return;
        };
        let queue = conflicts(
            &self.runtime.content.read(cx).workspace,
            libraries,
            categories,
            collections,
        );
        let conflicts = Conflicts::new(path.clone(), selection(libraries, categories), queue);
        self.services.pro_import = Some(ProImport::Conflicts(conflicts));
        self.continue_pro_import(cx);
    }

    pub(super) fn answer_pro_conflict(&mut self, choice: &'static str, cx: &mut Context<Self>) {
        if let Some(ProImport::Conflicts(conflicts)) = &mut self.services.pro_import {
            conflicts.answer(choice);
        }
        self.continue_pro_import(cx);
    }

    fn continue_pro_import(&mut self, cx: &mut Context<Self>) {
        let Some(ProImport::Conflicts(conflicts)) = &self.services.pro_import else {
            return;
        };
        if conflicts.current().is_some() {
            cx.notify();
            return;
        }
        let args = vec![json!(conflicts.path), conflicts.selection()];
        self.run_pro_import(args, cx);
    }

    fn run_pro_import(&mut self, args: Vec<Value>, cx: &mut Context<Self>) {
        use super::pro_presenter_import::{report_from, ImportReport};
        self.services.pro_import = Some(ProImport::Importing);
        self.runtime
            .status
            .update(cx, |status, _| status.import_progress = None);
        cx.notify();
        self.host_call(
            "selectProPresenterWorkspace",
            args,
            cx,
            |view, result, cx| {
                let t = *cx.global::<Translator>();
                match result {
                    Ok(result) => {
                        let report = report_from(&result["workspace"]);
                        view.runtime.lanes.revisions().remember_selected(&result);
                        let Some(path) = result["workspace"]["workspacePath"]
                            .as_str()
                            .map(str::to_string)
                        else {
                            view.services.pro_import = None;
                            view.services.import_status = Some(t.format(
                                "status.import.failed",
                                &[("error", "The imported workspace has no path.")],
                            ));
                            cx.notify();
                            return;
                        };
                        let host = view.runtime.host.clone();
                        let revisions = view.runtime.lanes.revisions().clone();
                        let runtime = view.runtime.clone();
                        cx.spawn(async move |view, cx| {
                            let loaded = cx
                                .background_spawn(async move {
                                    let loaded = host.invoke("loadWorkspace", vec![json!(path)])?;
                                    revisions.remember(&path, &loaded);
                                    Snapshot::parse(&loaded["workspace"])
                                })
                                .await;
                            view.update(cx, |view, cx| {
                                let t = *cx.global::<Translator>();
                                view.services.pro_import = None;
                                match loaded {
                                    Ok(snapshot) => {
                                        view.services.import_status = None;
                                        // Hiding Settings updates this view to suspend input previews.
                                        cx.defer(move |cx| {
                                            runtime.load_workspace(snapshot, cx);
                                            if let Err(error) =
                                                AuxiliaryWindows::dismiss_open(cx, Kind::Settings)
                                            {
                                                eprintln!("[pro-presenter-import] {error}");
                                            }
                                            ImportReport::show(report, cx);
                                        });
                                    }
                                    Err(error) => {
                                        view.services.import_status = Some(
                                            t.format("status.import.failed", &[("error", &error)]),
                                        )
                                    }
                                }
                                cx.notify();
                            })
                            .ok();
                        })
                        .detach();
                    }
                    Err(error) => {
                        view.services.pro_import = None;
                        view.services.import_status =
                            Some(t.format("status.import.failed", &[("error", &error)]));
                        cx.notify();
                    }
                }
            },
        );
    }

    fn show_export_progress(&mut self, cx: &mut Context<Self>) {
        self.services.pro_import = Some(ProImport::Exporting);
        self.services.import_status = None;
        self.status = None;
        self.runtime
            .status
            .update(cx, |status, _| status.import_progress = None);
        cx.notify();
    }

    /// Finds what the export would lose, then asks where to export to.
    pub(super) fn export_pro_presenter(&mut self, cx: &mut Context<Self>) {
        let path = self.runtime.content.read(cx).workspace_path.clone();
        if path.is_empty() || self.services.pro_import.is_some() {
            return;
        }
        self.show_export_progress(cx);
        let host = self.runtime.host.clone();
        cx.spawn(async move |view, cx| {
            let review = cx
                .background_spawn(async move {
                    ExportReview::parse(host.invoke("reviewProPresenterExport", vec![json!(path)])?)
                })
                .await;
            view.update(cx, |view, cx| {
                view.services.pro_import = None;
                match review {
                    Ok(review) => view.services.pro_import = Some(ProImport::ExportReview(review)),
                    Err(error) => view.fail(error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn run_pro_export(&mut self, cx: &mut Context<Self>) {
        let path = self.runtime.content.read(cx).workspace_path.clone();
        let Some(ProImport::ExportReview(review)) = self.services.pro_import.take() else {
            return;
        };
        let target = if review.in_pro_presenter {
            "proPresenter"
        } else {
            "choose"
        };
        self.show_export_progress(cx);
        self.host_call(
            "exportProPresenterWorkspace",
            vec![json!(path), review.revision, review.losses, json!(target)],
            cx,
            |view, result, cx| {
                let t = *cx.global::<Translator>();
                view.services.pro_import = None;
                match result {
                    Ok(result) if result["canceled"] == json!(true) => {
                        view.services.import_status = Some(t.t("presentationExport.canceled"));
                    }
                    Ok(result) => match (
                        result["destinationPath"].as_str(),
                        result["missingMedia"].as_u64(),
                    ) {
                        (Some(path), Some(missing)) => {
                            view.services.pro_import = Some(ProImport::Exported {
                                path: path.to_string(),
                                missing,
                            });
                        }
                        _ => view.fail("The ProPresenter export result is invalid.", cx),
                    },
                    Err(error) => view.fail(error, cx),
                }
                cx.notify();
            },
        );
    }

    fn import_panel(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let has_workspace = !self.runtime.content.read(cx).workspace_path.is_empty();
        let status = self
            .services
            .import_status
            .clone()
            .unwrap_or_else(|| t.t("settings.import.instructions"));
        let general = self.settings(cx)["generalSettings"].clone();
        let row = |key: &'static str,
                   label: &str,
                   values: &[&str],
                   option_key: &dyn Fn(&str) -> String,
                   cx: &mut Context<Self>| {
            let weak = cx.weak_entity();
            select_row(
                SharedString::from(format!("import-{key}")),
                label.to_string(),
                values
                    .iter()
                    .map(|value| SelectOption::new(value.to_string(), t.t(&option_key(value))))
                    .collect(),
                general[key].as_str().map(str::to_string),
                move |value, _, cx| {
                    weak.update(cx, |view, cx| view.patch_general(json!({ key: value }), cx))
                        .ok();
                },
                cx,
            )
        };
        let scale = |value: &str| format!("media.scale.{value}");
        let behavior = |value: &str| format!("media.behavior.{value}");
        let playback = |value: &str| format!("media.playback.{value}");
        let end = |value: &str| {
            match value {
                "fade-black" => "media.end.fadeBlack",
                "fade-clear" => "media.end.fadeClear",
                "hold" => "media.end.hold",
                "black" => "media.end.black",
                _ => "media.end.clear",
            }
            .to_string()
        };
        let scaling = group(
            [
                row(
                    "importScaleForeground",
                    &t.t("settings.import.foreground"),
                    &MEDIA_IMPORT_SCALES,
                    &scale,
                    cx,
                ),
                row(
                    "importScaleBackground",
                    &t.t("settings.import.background"),
                    &MEDIA_IMPORT_SCALES,
                    &scale,
                    cx,
                ),
            ],
            cx,
        );
        let image = group(
            [row(
                "importImageBehavior",
                &t.t("media.behavior"),
                &MEDIA_IMPORT_BEHAVIORS,
                &behavior,
                cx,
            )],
            cx,
        );
        let video = group(
            [
                row(
                    "importVideoBehavior",
                    &t.t("media.behavior"),
                    &MEDIA_IMPORT_BEHAVIORS,
                    &behavior,
                    cx,
                ),
                row(
                    "importVideoPlayback",
                    &t.t("media.playbackBehavior"),
                    &MEDIA_IMPORT_PLAYBACKS,
                    &playback,
                    cx,
                ),
                row(
                    "importVideoEndBehavior",
                    &t.t("media.endBehavior"),
                    &MEDIA_IMPORT_VIDEO_ENDS,
                    &end,
                    cx,
                ),
            ],
            cx,
        );
        let audio = group(
            [row(
                "importAudioPlayback",
                &t.t("media.playbackBehavior"),
                &MEDIA_IMPORT_PLAYBACKS,
                &playback,
                cx,
            )],
            cx,
        );
        let weak = cx.weak_entity();
        let sections = SegmentedControl::new(
            "import-sections",
            t.t("settings.import.sections"),
            vec![
                SegmentedOption::text("import", t.t("settings.nav.import")),
                SegmentedOption::text("settings", t.t("settings.title")),
            ],
            match self.services.import_section {
                ImportSection::Import => "import",
                ImportSection::Settings => "settings",
            },
        )
        .on_change(move |value, _, cx| {
            weak.update(cx, |view, cx| {
                view.services.import_section = match value {
                    "settings" => ImportSection::Settings,
                    _ => ImportSection::Import,
                };
                cx.notify();
            })
            .ok();
        });
        let panel = column(cx).id("settings-import").child(
            div()
                .flex()
                .p(cx.theme().metrics.panel_padding)
                .child(sections),
        );
        match self.services.import_section {
            ImportSection::Settings => panel
                .child(heading(t.t("media.scaling"), cx))
                .child(scaling)
                .child(heading(t.t("settings.import.image"), cx))
                .child(image)
                .child(heading(t.t("settings.import.video"), cx))
                .child(video)
                .child(heading(t.t("settings.import.audio"), cx))
                .child(audio),
            ImportSection::Import => panel
                .child(heading(t.t("settings.import.proPresenter"), cx))
                .child(
                    action_row(cx)
                        .child(
                            ActionButton::new(
                                "import-pro-presenter",
                                t.t("settings.import.importProPresenter"),
                            )
                            .icon("library")
                            .on_click(cx.listener(|view, _, _, cx| view.import_pro_presenter(cx))),
                        )
                        .child(
                            ActionButton::new(
                                "export-pro-presenter",
                                t.t("settings.import.exportProPresenter"),
                            )
                            .icon("send")
                            .disabled(!has_workspace)
                            .on_click(cx.listener(|view, _, _, cx| view.export_pro_presenter(cx))),
                        ),
                )
                .child(muted(status, cx)),
        }
        .children(self.pro_import_dialog(window, cx))
        .into_any_element()
    }

    /// Reviews unused managed media, then removes the reviewed files. A newer request retires the older one.
    pub(super) fn run_cleanup(&mut self, clean: bool, cx: &mut Context<Self>) {
        let content = self.runtime.content.read(cx);
        self.services.sync_cleanup_workspace(content);
        let path = content.workspace_path.clone();
        if path.is_empty() {
            return;
        }
        self.services.cleanup_request += 1;
        let request = self.services.cleanup_request;
        self.services.cleanup_busy = true;
        self.services.cleanup_error = None;
        self.services.recovery = None;
        cx.notify();
        if clean {
            let Some(review) = self.services.review.clone() else {
                self.services.cleanup_busy = false;
                return;
            };
            #[cfg(test)]
            self.runtime
                .sent
                .borrow_mut()
                .push(("cleanUnusedMedia", json!([path, review])));
            let (host, scope) = (self.runtime.host.clone(), path.clone());
            let answer = self.runtime.lanes.workspace(&path, move |_| {
                host.invoke("cleanUnusedMedia", vec![json!(scope), review])
            });
            let runtime = self.runtime.clone();
            cx.spawn(async move |view, cx| {
                let result = answer
                    .await
                    .map_err(|_| "The workspace queue stopped.".to_string())
                    .and_then(|result| result);
                view.update(cx, |view, cx| {
                    let content = runtime.content.read(cx);
                    view.services.sync_cleanup_workspace(content);
                    if view.services.cleanup_request != request {
                        return;
                    }
                    view.services.cleanup_busy = false;
                    match result {
                        Ok(done) => {
                            view.services.review = None;
                            view.services.recovery =
                                done["recoveryPath"].as_str().map(str::to_string);
                            if let Ok(snapshot) = Snapshot::parse(&done["workspace"]) {
                                runtime.content.update(cx, |content, cx| {
                                    content.apply_canonical(snapshot);
                                    cx.notify();
                                });
                            }
                        }
                        Err(error) => {
                            view.services.cleanup_error = Some(error);
                            view.services.review = None;
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        } else {
            self.host_call(
                "reviewMediaCleanup",
                vec![json!(path)],
                cx,
                move |view, result, cx| {
                    let content = view.runtime.content.read(cx);
                    view.services.sync_cleanup_workspace(content);
                    if view.services.cleanup_request != request {
                        return;
                    }
                    view.services.cleanup_busy = false;
                    match result {
                        Ok(review) => view.services.review = Some(review),
                        Err(error) => {
                            view.services.cleanup_error = Some(error);
                            view.services.review = None;
                        }
                    }
                    cx.notify();
                },
            );
        }
    }

    pub(super) fn service_panel(
        &mut self,
        panel: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(match panel {
            "updates" => self.updates_panel(cx),
            "import" => self.import_panel(window, cx),
            _ => return None,
        })
    }
}
