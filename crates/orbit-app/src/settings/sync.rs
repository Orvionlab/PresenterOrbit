//! `WorkspaceSyncSettingsPanel.tsx`, `use-workspace-sync.ts`, and `workspace-sync-runtime.ts`. A preview is bound
//! to the exact request and workspace it was made for; any change to the controls drops it, and applying needs a
//! current one. A download refreshes the content scopes it carried and nothing else.

use std::collections::HashMap;

use super::ui::{Field, OutputField};
use futures::StreamExt;
use gpui::{div, prelude::*, AnyElement, Context, Global, SharedString, Window};
use orbit_host::PackageProgress;
use orbit_ui::controls::{
    ActionButton, CheckboxField, ProgressBar, SegmentedControl, SegmentedOption, Select,
    SelectOption,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::ui::{action_row, muted, path_for_display, stack, subheading, title};
use super::view::SettingsView;
use crate::collections::model::Snapshot;
use crate::state::runtime::Runtime;

pub const SCOPES: [&str; 7] = [
    "libraries",
    "playlists",
    "media",
    "themes",
    "controls",
    "layouts",
    "presets",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Select,
    Package,
    Preview,
    Apply,
}

impl Operation {
    fn key(self) -> &'static str {
        match self {
            Self::Package => "package",
            Self::Select => "select",
            Self::Preview => "preview",
            Self::Apply => "apply",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Binding {
    generation: u64,
    request: Value,
    workspace: String,
}

#[derive(Debug)]
pub struct SyncPanel {
    folder_mode: bool,
    package: Option<String>,
    pub direction: String,
    pub scopes: Vec<&'static str>,
    pub replace: bool,
    pub preview: Option<Value>,
    export_report: Option<Value>,
    progress: Option<PackageProgress>,
    pub busy: Option<Operation>,
    pub error: String,
    pub status: Option<&'static str>,
    generation: u64,
    binding: Option<Binding>,
    in_flight: bool,
}

impl Default for SyncPanel {
    fn default() -> Self {
        Self {
            folder_mode: false,
            package: None,
            direction: "upload".into(),
            scopes: SCOPES[..4].to_vec(),
            replace: false,
            preview: None,
            export_report: None,
            progress: None,
            busy: None,
            error: String::new(),
            status: None,
            generation: 0,
            binding: None,
            in_flight: false,
        }
    }
}

impl SyncPanel {
    pub fn invalidate(&mut self) {
        self.generation += 1;
        self.binding = None;
        self.export_report = None;
        self.preview = None;
        self.error.clear();
        self.status = None;
    }

    pub fn set_direction(&mut self, direction: &str) {
        if self.direction != direction {
            self.direction = direction.to_string();
            self.invalidate();
        }
    }

    /// `updateScopes`: the list keeps the canonical scope order.
    pub fn set_scope(&mut self, scope: &'static str, enabled: bool) {
        self.scopes = SCOPES
            .into_iter()
            .filter(|candidate| {
                if *candidate == scope {
                    enabled
                } else {
                    self.scopes.contains(candidate)
                }
            })
            .collect();
        self.invalidate();
    }

    pub fn set_replace(&mut self, replace: bool) {
        if self.replace != replace {
            self.replace = replace;
            self.invalidate();
        }
    }

    pub fn repository_changed(&mut self) {
        self.invalidate();
    }

    pub fn request(&self, repository: &str) -> Option<Value> {
        (!repository.is_empty() && !self.scopes.is_empty()).then(|| {
            json!({
                "repository": repository,
                "direction": self.direction,
                "scopes": self.scopes,
                "replace": self.replace,
            })
        })
    }

    /// The preview shown: only one made for the current request, workspace, and generation.
    pub fn current_preview(&self, repository: &str, workspace: &str) -> Option<&Value> {
        let binding = self.binding.as_ref()?;
        let current = binding.generation == self.generation
            && binding.workspace == workspace
            && Some(&binding.request) == self.request(repository).as_ref();
        current.then_some(self.preview.as_ref()).flatten()
    }

    pub fn can_preview(&self, repository: &str, workspace: &str) -> bool {
        !workspace.is_empty() && self.request(repository).is_some() && self.busy.is_none()
    }

    pub fn can_apply(&self, repository: &str, workspace: &str) -> bool {
        self.current_preview(repository, workspace)
            .is_some_and(|preview| {
                preview["token"].as_str().is_some_and(|t| !t.is_empty())
                    && preview["blockers"].as_array().is_some_and(Vec::is_empty)
            })
            && self.busy.is_none()
            && !self.in_flight
    }

    pub fn begin_select(&mut self) -> bool {
        if self.in_flight {
            return false;
        }
        self.in_flight = true;
        self.busy = Some(Operation::Select);
        self.error.clear();
        self.status = None;
        true
    }

    pub fn finish_select(&mut self) {
        self.in_flight = false;
        self.busy = None;
    }

    /// Starts a preview: the request, workspace, and generation the answer must still match.
    pub fn begin_preview(&mut self, repository: &str, workspace: &str) -> Option<(Value, u64)> {
        let request = self.request(repository)?;
        if workspace.is_empty() || self.in_flight {
            return None;
        }
        self.in_flight = true;
        self.busy = Some(Operation::Preview);
        self.error.clear();
        self.status = None;
        self.export_report = None;
        self.preview = None;
        Some((request, self.generation))
    }

    pub fn finish_preview(
        &mut self,
        generation: u64,
        request: Value,
        workspace: &str,
        result: Result<Value, String>,
    ) {
        self.in_flight = false;
        self.busy = None;
        if generation != self.generation {
            return;
        }
        match result {
            Ok(preview) => {
                self.binding = Some(Binding {
                    generation,
                    request,
                    workspace: workspace.to_string(),
                });
                self.preview = Some(preview);
            }
            Err(error) => self.error = error,
        }
    }

    pub fn begin_apply(
        &mut self,
        repository: &str,
        workspace: &str,
    ) -> Option<(Value, u64, String)> {
        if !self.can_apply(repository, workspace) {
            return None;
        }
        let request = self.request(repository)?;
        let token = self.preview.as_ref()?["token"].as_str()?.to_string();
        self.in_flight = true;
        self.busy = Some(Operation::Apply);
        self.error.clear();
        self.status = None;
        Some((request, self.generation, token))
    }

    pub fn finish_apply(&mut self, generation: u64, applied: bool, error: Option<String>) {
        self.in_flight = false;
        self.busy = None;
        if generation != self.generation {
            return;
        }
        match error {
            Some(error) => self.error = error,
            None if applied => {
                self.export_report = None;
                self.preview = None;
                self.binding = None;
                self.status = Some("applied");
            }
            None => {}
        }
    }
}

/// The last revision of each workspace whose sync event was taken, so an older or repeated one is ignored.
#[derive(Default)]
struct Seen(HashMap<String, i64>);

impl Global for Seen {}

fn scope_keys(scope: &str) -> &'static [&'static str] {
    match scope {
        "libraries" => &["libraries", "library"],
        "playlists" => &["playlist"],
        "media" => &["media", "mediaLibraries"],
        "themes" => &["themes"],
        "controls" => &[
            "props",
            "propFolders",
            "macros",
            "macroCollections",
            "messages",
            "countdownTimers",
            "clearGroups",
        ],
        "layouts" => &["stageLayouts", "masks", "audienceLooks"],
        "presets" => &["mediaEffectPresets", "transitionPresets"],

        _ => &[],
    }
}

/// `acceptWorkspaceSync`: the scopes a download carried replace those parts of the content. Live output, timers,
/// and machine settings stay as they are.
pub fn accept(runtime: &Runtime, event: &Value, cx: &mut gpui::App) -> Result<(), String> {
    let path = event["workspacePath"].as_str().unwrap_or("");
    let (current_path, workspace) = {
        let content = runtime.content.read(cx);
        (content.workspace_path.clone(), content.workspace.clone())
    };
    if current_path != path {
        return Ok(());
    }
    let revision = event["revision"]
        .as_i64()
        .ok_or("The synchronized workspace has no valid revision.")?;
    if revision
        <= cx
            .default_global::<Seen>()
            .0
            .get(path)
            .copied()
            .unwrap_or(-1)
    {
        return Ok(());
    }
    let scopes: Vec<&str> = event["scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut merged = workspace.clone();
    for key in scopes.iter().flat_map(|scope| scope_keys(scope)) {
        if !event["workspace"][key].is_array() {
            return Err("Synchronized workspace content is invalid.".into());
        }
        merged.set(key, event["workspace"][key].clone());
    }
    let snapshot = Snapshot::from_workspace(merged)?;
    cx.default_global::<Seen>()
        .0
        .insert(path.to_string(), revision);
    runtime.content.update(cx, |content, cx| {
        if scopes.contains(&"themes") {
            content.load(snapshot);
        } else {
            content.apply_canonical(snapshot);
        }
        cx.notify();
    });
    Ok(())
}

impl SettingsView {
    fn sync_repository(&self, cx: &gpui::App) -> String {
        if let Some(path) = &self.sync.package {
            return path.clone();
        }
        self.settings(cx)["generalSettings"]["syncRepositoryPath"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    fn sync_workspace(&self, cx: &gpui::App) -> String {
        self.runtime.content.read(cx).workspace_path.clone()
    }

    pub(crate) fn sharing_busy(&self) -> bool {
        self.sync.in_flight
    }
    pub(crate) fn workspace_package(
        &mut self,
        action: &'static str,
        document: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.sync.begin_select() {
            return;
        }
        self.sync.busy = Some(Operation::Package);
        self.sync.export_report = None;
        let workspace = self.sync_workspace(cx);
        let selection = if action == "export" {
            self.sync.scopes.clone()
        } else {
            Vec::new()
        };
        cx.notify();
        let mut args = vec![json!(workspace), json!(action), json!(selection)];
        if let Some(path) = document {
            args.push(json!(path));
        }
        let host = self.runtime.host.clone();
        let (sender, mut events) = futures::channel::mpsc::unbounded();
        cx.spawn(async move |this, cx| {
            let job = cx.background_spawn(async move {
                host.workspace_package_with_progress(&args, move |event| {
                    let _ = sender.unbounded_send(event);
                })
            });
            while let Some(event) = events.next().await {
                let _ = this.update(cx, |view, cx| {
                    if view.sync_workspace(cx) == workspace {
                        view.sync.progress = Some(event);
                        cx.notify();
                    }
                });
            }
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                view.sync.progress = None;
                view.sync.finish_select();
                if view.sync_workspace(cx) == workspace {
                    match result {
                        Ok(value) if value["canceled"] == true => {}
                        Ok(value) if action == "import" => {
                            view.sync.invalidate();
                            view.sync.folder_mode = false;
                            view.sync.package = value["path"].as_str().map(str::to_owned);
                            view.sync.direction = "download".into();
                            view.sync.replace = false;
                            view.sync.scopes = SCOPES
                                .into_iter()
                                .filter(|key| {
                                    value["scopes"]
                                        .as_array()
                                        .is_some_and(|items| items.iter().any(|item| item == key))
                                })
                                .collect();
                            if view.sync.package.is_some() {
                                view.create_sync_preview(cx);
                            }
                        }
                        Ok(value) => {
                            view.sync.invalidate();
                            view.sync.export_report = value.get("report").cloned();
                            view.sync.status = Some(action);
                        }
                        Err(error) => view.sync.error = error,
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn choose_sync_repository(&mut self, cx: &mut Context<Self>) {
        if !self.sync.begin_select() {
            return;
        }
        cx.notify();
        self.host_call(
            "selectSyncRepository",
            Vec::new(),
            cx,
            |view, result, cx| {
                view.sync.finish_select();
                match result {
                    Ok(chosen) => {
                        if let Some(path) = chosen["path"].as_str() {
                            view.set_sync_repository(path, cx);
                        }
                    }
                    Err(error) => view.sync.error = error,
                }
                cx.notify();
            },
        );
    }

    pub(super) fn set_sync_repository(&mut self, path: &str, cx: &mut Context<Self>) {
        self.sync.package = None;
        self.sync.invalidate();
        if self.sync_repository(cx) == path {
            return;
        }
        self.patch_general(json!({ "syncRepositoryPath": path }), cx);
        self.sync.repository_changed();
    }

    pub(super) fn create_sync_preview(&mut self, cx: &mut Context<Self>) {
        let (repository, workspace) = (self.sync_repository(cx), self.sync_workspace(cx));
        let Some((request, generation)) = self.sync.begin_preview(&repository, &workspace) else {
            return;
        };
        cx.notify();
        let sent = request.clone();
        self.host_call(
            "previewWorkspaceSync",
            vec![json!(workspace.clone()), sent],
            cx,
            move |view, result, cx| {
                view.sync
                    .finish_preview(generation, request, &workspace, result);
                cx.notify();
            },
        );
    }

    pub(super) fn apply_sync_preview(&mut self, cx: &mut Context<Self>) {
        let (repository, workspace) = (self.sync_repository(cx), self.sync_workspace(cx));
        let Some((request, generation, token)) = self.sync.begin_apply(&repository, &workspace)
        else {
            return;
        };
        cx.notify();
        #[cfg(test)]
        self.runtime
            .sent
            .borrow_mut()
            .push(("applyWorkspaceSync", json!([workspace, request, token])));
        let (host, runtime) = (self.runtime.host.clone(), self.runtime.clone());
        let (path, sent, download) = (
            workspace.clone(),
            request.clone(),
            request["direction"] == "download",
        );
        let apply =
            move || host.invoke("applyWorkspaceSync", vec![json!(path), sent, json!(token)]);
        let lanes = runtime.lanes.clone();
        cx.spawn(async move |view, cx| {
            let result = if download {
                lanes
                    .workspace(&workspace, move |_| apply())
                    .await
                    .map_err(|_| "The workspace queue stopped.".to_string())
                    .and_then(|result| result)
            } else {
                cx.background_spawn(async move { apply() }).await
            };
            view.update(cx, |view, cx| {
                let t = *cx.global::<Translator>();
                let error = match &result {
                    Ok(applied) if download => {
                        let revision = applied["revision"].as_i64();
                        match revision {
                            None => Some(t.t("settings.sync.missingRevision")),
                            Some(revision) => accept(
                                &runtime,
                                &json!({
                                    "workspacePath": workspace,
                                    "revision": revision,
                                    "scopes": applied["scopes"],
                                    "workspace": applied["workspace"],
                                }),
                                cx,
                            )
                            .err(),
                        }
                    }
                    Ok(_) => None,
                    Err(error) => Some(error.clone()),
                };
                view.sync.finish_apply(generation, result.is_ok(), error);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn sync_panel(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let (repository, workspace) = (self.sync_repository(cx), self.sync_workspace(cx));
        let busy = self.sync.busy;
        let applying = matches!(busy, Some(Operation::Apply | Operation::Package));
        let weak = cx.weak_entity();
        let (direction_weak, replace_weak) = (weak.clone(), weak.clone());
        let mut scopes = stack(cx).child(
            div()
                .text_size(theme.metrics.font_lg)
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme.colors.text_strong)
                .child(t.t("settings.sync.scopes")),
        );
        for scope in SCOPES {
            let weak = weak.clone();
            scopes = scopes.child(
                CheckboxField::new(
                    SharedString::from(format!("sync-scope-{scope}")),
                    t.t(&format!("settings.sync.scope.{scope}")),
                    self.sync.scopes.contains(&scope),
                )
                .disabled(applying)
                .on_change(move |checked, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.sync.set_scope(scope, checked);
                        cx.notify();
                    })
                    .ok();
                }),
            );
        }
        let preview = self
            .sync
            .current_preview(&repository, &workspace)
            .or(self.sync.export_report.as_ref())
            .cloned()
            .map(|preview| {
                let count = |key: &str| preview[key].to_string();
                let mut block = stack(cx)
                    .id("sync-preview")
                    .child(subheading(
                        t.t(if self.sync.export_report.is_some() {
                            "settings.sync.exportTitle"
                        } else {
                            "settings.sync.previewTitle"
                        }),
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(theme.metrics.panel_gap)
                            .child(format!("{} {}", t.t("settings.sync.added"), count("added")))
                            .child(format!(
                                "{} {}",
                                t.t("settings.sync.updated"),
                                count("updated")
                            ))
                            .child(format!(
                                "{} {}",
                                t.t("settings.sync.conflicts"),
                                count("conflicts")
                            ))
                            .child(format!(
                                "{} {}",
                                t.t("settings.sync.unchanged"),
                                count("unchanged")
                            )),
                    );
                for scope in preview["linkedScopes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    block = block.child(div().child(format!(
                        "{}  {}",
                        t.t("settings.sync.includedFrom"),
                        t.t(&format!("settings.sync.scope.{scope}"))
                    )));
                }
                if preview["linkedMediaIncluded"] == true {
                    block = block.child(div().child(t.t("settings.sync.linkedMedia")));
                }
                if preview["missingMedia"]
                    .as_u64()
                    .is_some_and(|count| count > 0)
                {
                    block = block.child(div().text_color(theme.colors.warning).child(format!(
                        "{} {}",
                        t.t("settings.sync.missingMedia"),
                        count("missingMedia")
                    )));
                }
                if preview["unresolvedMediaCount"]
                    .as_u64()
                    .is_some_and(|count| count > 0)
                {
                    block = block.child(div().text_color(theme.colors.warning).child(format!(
                        "{} {}",
                        t.t("settings.sync.unresolvedMediaCount"),
                        count("unresolvedMediaCount")
                    )));
                }
                if let Some(files) = preview["missingFiles"]
                    .as_array()
                    .filter(|files| !files.is_empty())
                {
                    let names = files
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ");
                    block = block.child(div().child(format!(
                        "{} — {}",
                        t.t("settings.sync.missingFiles"),
                        names
                    )));
                }
                for title in preview["unresolvedTitles"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    block = block.child(div().text_color(theme.colors.warning).child(format!(
                        "{} {}",
                        t.t("settings.sync.unresolvedIn"),
                        title
                    )));
                }
                if let Some(links) = preview["missingLinks"]
                    .as_object()
                    .filter(|links| !links.is_empty())
                {
                    block = block.child(
                        div()
                            .text_color(theme.colors.warning)
                            .child(t.t("settings.sync.linkWarning")),
                    );
                    for (kind, owners) in links {
                        let titles = owners
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ");
                        let label = t.t(&format!("settings.sync.link.{kind}"));
                        block = block.child(div().child(if titles.is_empty() {
                            label.to_string()
                        } else {
                            format!("{label} — {titles}")
                        }));
                    }
                }
                for error in preview["blockers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    block = block.child(
                        div()
                            .text_color(theme.colors.warning)
                            .child(format!("{} {error}", t.t("settings.sync.blocked"))),
                    );
                }
                if preview["conflicts"].as_u64().unwrap_or(0) > 0 {
                    block = block.child(subheading(t.t("settings.sync.conflictDetails"), cx));
                    for entry in preview["entries"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|entry| entry["status"] == "conflict")
                    {
                        block = block.child(div().child(format!(
                            "{}  {}",
                            entry["title"].as_str().unwrap_or(""),
                            t.t(&format!(
                                "settings.sync.scope.{}",
                                entry["scope"].as_str().unwrap_or("")
                            ))
                        )));
                    }
                }
                block
            });
        let (can_preview, can_apply) = (
            self.sync.can_preview(&repository, &workspace),
            self.sync.can_apply(&repository, &workspace),
        );
        let folder_mode = self.sync.folder_mode;
        let has_file = self.sync.package.is_some();
        let method = SegmentedControl::new(
            "share-method",
            t.t("settings.nav.sync"),
            vec![
                SegmentedOption::text(false, t.t("settings.sync.fileMode")),
                SegmentedOption::text(true, t.t("settings.sync.folderMode")),
            ],
            folder_mode,
        )
        .on_change(move |folder, _, cx| {
            weak.update(cx, |v, cx| {
                if v.sync.busy.is_none() && v.sync.folder_mode != folder {
                    v.sync.folder_mode = folder;
                    v.sync.package = None;
                    v.sync.direction = "upload".into();
                    v.sync.replace = false;
                    v.sync.invalidate();
                    cx.notify();
                }
            })
            .ok();
        });
        stack(cx)
            .id("settings-sync")
            .child(title(t.t("settings.sync.title"), cx))
            .child(div().self_start().child(method))
            .child(muted(
                t.t(if folder_mode {
                    "settings.sync.folderHelp"
                } else {
                    "settings.sync.description"
                }),
                cx,
            ))
            .when(!folder_mode, |panel| {
                panel.child(
                    action_row(cx).children(["export", "import"].into_iter().map(|action| {
                        ActionButton::new(action, t.t(&format!("settings.sync.package.{action}")))
                            .disabled(
                                busy.is_some()
                                    || workspace.is_empty()
                                    || (action == "export" && self.sync.scopes.is_empty()),
                            )
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.workspace_package(action, None, cx)
                            }))
                    })),
                )
            })
            .when(folder_mode || has_file, |panel| {
                panel.child(OutputField::new(
                    t.t("settings.sync.repository"),
                    if repository.is_empty() {
                        t.t("settings.sync.noRepository")
                    } else {
                        path_for_display(&repository)
                    },
                ))
            })
            .when(folder_mode, |panel| {
                panel
                    .child(
                        action_row(cx)
                            .child(
                                ActionButton::new(
                                    "sync-choose",
                                    t.t("settings.sync.chooseRepository"),
                                )
                                .icon("folder")
                                .disabled(busy.is_some())
                                .on_click(
                                    cx.listener(|view, _, _, cx| view.choose_sync_repository(cx)),
                                ),
                            )
                            .children(busy.map(|busy| {
                                muted(t.t(&format!("settings.sync.busy.{}", busy.key())), cx)
                            })),
                    )
                    .child(Field::new(
                        t.t("settings.sync.direction"),
                        Select::new(
                            "sync-direction",
                            vec![
                                SelectOption::new(
                                    "upload".to_string(),
                                    t.t("settings.sync.upload"),
                                ),
                                SelectOption::new(
                                    "download".to_string(),
                                    t.t("settings.sync.download"),
                                ),
                            ],
                            self.sync.direction.clone(),
                        )
                        .disabled(applying || self.sync.package.is_some())
                        .on_change(move |value, _, cx| {
                            direction_weak
                                .update(cx, |view, cx| {
                                    view.sync.set_direction(&value);
                                    cx.notify();
                                })
                                .ok();
                        }),
                    ))
            })
            .when(!folder_mode, |panel| {
                panel.children(busy.map(|busy| {
                    let (label, percent) = match self.sync.progress {
                        Some(PackageProgress::Reading) => (t.t("settings.sync.reading"), None),
                        Some(PackageProgress::Checking(count)) => {
                            (format!("{} {count}", t.t("settings.sync.checking")), None)
                        }
                        Some(PackageProgress::Writing(percent)) => (
                            format!("{} {percent}%", t.t("settings.sync.writing")),
                            Some(percent),
                        ),
                        Some(PackageProgress::Finishing) => (t.t("settings.sync.finishing"), None),
                        None => (t.t(&format!("settings.sync.busy.{}", busy.key())), None),
                    };
                    stack(cx)
                        .child(muted(label.clone(), cx))
                        .children(percent.map(|p| {
                            ProgressBar::new("share-write-progress", label, f32::from(p) / 100.0)
                        }))
                }))
            })
            .child(scopes)
            .when(folder_mode || has_file, |panel| {
                panel
                    .child(
                        CheckboxField::new(
                            "sync-replace",
                            t.t("settings.sync.replaceConflicts"),
                            self.sync.replace,
                        )
                        .disabled(applying)
                        .on_change(move |checked, _, cx| {
                            replace_weak
                                .update(cx, |view, cx| {
                                    view.sync.set_replace(checked);
                                    cx.notify();
                                })
                                .ok();
                        }),
                    )
                    .child(muted(t.t("settings.sync.scopeHelp"), cx))
                    .child(
                        action_row(cx)
                            .child(
                                ActionButton::new(
                                    "sync-preview-button",
                                    t.t("settings.sync.preview"),
                                )
                                .disabled(!can_preview)
                                .on_click(
                                    cx.listener(|view, _, _, cx| view.create_sync_preview(cx)),
                                ),
                            )
                            .child(
                                ActionButton::new("sync-apply", t.t("settings.sync.apply"))
                                    .disabled(!can_apply)
                                    .on_click(
                                        cx.listener(|view, _, _, cx| view.apply_sync_preview(cx)),
                                    ),
                            ),
                    )
            })
            .children(
                workspace
                    .is_empty()
                    .then(|| muted(t.t("settings.sync.noWorkspace"), cx)),
            )
            .children((!self.sync.error.is_empty()).then(|| {
                div()
                    .id("sync-error")
                    .text_color(theme.colors.warning)
                    .child(format!(
                        "{} {}",
                        t.t("settings.sync.error"),
                        self.sync.error
                    ))
            }))
            .children(
                self.sync
                    .status
                    .map(|status| muted(t.t(&format!("settings.sync.status.{status}")), cx)),
            )
            .children(preview)
            .into_any_element()
    }
}
