use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use crate::resolution::{self, SizeDialog};
use futures::StreamExt;
use gpui::{
    div, prelude::*, AnyElement, AnyWindowHandle, App, Bounds, Context, DisplayId, Pixels,
    SharedString, Size, WeakEntity, Window,
};
use orbit_ui::{
    controls::{
        ActionButton, ButtonVariant, CheckboxField, ContextMenu, Dialog, Field, MenuItem,
        ProgressBar, Root,
    },
    ActiveTheme, Translator,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{
    call, choices, duplicate_titles, entries, form, text_mutation, Imports, Kind, Runtime, Spec,
};

/// General setting with the library and playlist of the last file import, by workspace path.
const DESTINATIONS: &str = "importDestinations";

pub(super) enum FileImport {
    Choosing,
    Text(PathBuf),
    Files(Vec<PathBuf>),
    Running(Box<Batch>),
    Done(FileReport),
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum PickedFile {
    Text { file_path: PathBuf, text: String },
    Files { paths: Vec<PathBuf> },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileRequest<'a> {
    sources: &'a [PathBuf],
    powerpoint: Option<Value>,
    library_id: &'a str,
    playlist_id: Option<&'a str>,
    placeholder_id: Option<&'a str>,
    after_entry: Option<&'a str>,
    text_draft: Option<&'a Value>,
    first_duplicate: Option<&'a str>,
    duplicate: Option<&'a str>,
}

pub(super) struct Batch {
    pending: VecDeque<PathBuf>,
    active: usize,
    slides: (usize, usize),
    cancelled: Arc<AtomicBool>,
    library_id: String,
    playlist_id: Option<String>,
    after_entry: Option<String>,
    text_draft: Option<Value>,
    duplicate_choice: Option<&'static str>,
    report: FileReport,
}

#[derive(Default)]
pub(super) struct FileReport {
    total: usize,
    imported_files: usize,
    warnings: Vec<String>,
    failures: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupReport {
    after_entry: Option<String>,
    imported_files: usize,
    warnings: Vec<String>,
    failures: Vec<String>,
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn window_options(
    title: String,
    display_id: Option<DisplayId>,
    size: Size<Pixels>,
    cx: &App,
) -> gpui::WindowOptions {
    gpui::WindowOptions {
        kind: gpui::WindowKind::Floating,
        display_id,
        window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::centered(
            display_id, size, cx,
        ))),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: true,
            ..Default::default()
        }),
        app_owns_titlebar_drag: true,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    }
}

struct FileConflict {
    import: WeakEntity<Imports>,
    titles: Vec<String>,
    apply_all: bool,
}

impl Render for FileConflict {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Runtime::translator(cx);
        let m = cx.theme().metrics;
        let cancel = {
            let import = self.import.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = import.update(cx, |this, cx| this.dismiss_import(cx));
            }
        };
        let close = cancel.clone();
        let escape = cancel.clone();
        let focus = window
            .use_keyed_state("file-conflict-focus", cx, |window, cx| {
                let focus = cx.focus_handle();
                let initial = focus.clone();
                window.defer(cx, move |window, cx| initial.focus(window, cx));
                focus
            })
            .read(cx)
            .clone();
        let actions = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(m.control_gap)
            .child(
                ActionButton::new("file-conflict-cancel", t.t("common.cancel"))
                    .variant(ButtonVariant::Secondary)
                    .on_click(move |_, window, cx| cancel(window, cx)),
            )
            .children(
                [
                    ("useExisting", ButtonVariant::Secondary),
                    ("keepBoth", ButtonVariant::Secondary),
                    ("replace", ButtonVariant::Danger),
                ]
                .map(|(choice, variant)| {
                    ActionButton::new(
                        SharedString::from(format!("file-import-{choice}")),
                        t.t(&format!("portableBundle.duplicate.{choice}")),
                    )
                    .variant(variant)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        let _ = view.import.update(cx, |this, cx| {
                            if let Some(FileImport::Running(batch)) = &mut this.file {
                                if view.apply_all {
                                    batch.duplicate_choice = Some(choice);
                                }
                                this.file_conflict_window = None;
                                this.import_next(Some(choice), cx);
                            }
                        });
                        window.remove_window();
                    }))
                }),
            );
        div()
            .id("file-import-conflict")
            .size_full()
            .track_focus(&focus)
            .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    escape(window, cx);
                }
            })
            .child(
                Dialog::new(
                    "file-conflict",
                    t.t("fileImport.duplicateTitle"),
                    t.t("common.close"),
                    move |_, window, cx| close(window, cx),
                )
                .standalone()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(m.space_md)
                        .child(div().child(t.format(
                            "fileImport.duplicate",
                            &[("titles", &self.titles.join(", "))],
                        )))
                        .child(
                            div()
                                .self_start()
                                .debug_selector(|| "file-import-apply-all".into())
                                .child(
                                    CheckboxField::new(
                                        "file-import-apply-all",
                                        t.t("fileImport.applyToAllDuplicates"),
                                        self.apply_all,
                                    )
                                    .on_change({
                                        let view = cx.weak_entity();
                                        move |checked, _, cx| {
                                            let _ = view.update(cx, |view, cx| {
                                                view.apply_all = checked;
                                                cx.notify();
                                            });
                                        }
                                    }),
                                ),
                        ),
                )
                .footer(actions),
            )
    }
}

pub(super) fn text_fields(t: Translator) -> [Spec; 9] {
    [
        Spec::new("title", t.t("textImport.presentationTitle"), Kind::Text),
        Spec::new("content", t.t("cue.editSlides"), Kind::Multiline),
        Spec::new("author", t.t("textImport.author"), Kind::Text),
        Spec::new("operatorNotes", t.t("cue.operatorNotes"), Kind::Multiline),
        Spec::new(
            "splitMode",
            t.t("textImport.splitBy"),
            Kind::Choice(
                [
                    ("paragraph", "textImport.paragraphs"),
                    ("line", "textImport.lines"),
                    ("marker", "textImport.marker"),
                ]
                .into_iter()
                .map(|(value, key)| (value.into(), t.t(key)))
                .collect(),
            ),
        ),
        Spec::new("splitMarker", t.t("textImport.marker"), Kind::Text),
        Spec::new("splitUnits", t.t("textImport.perSlide"), Kind::Number),
        Spec::new(
            "createPlaylist",
            t.t("textImport.createPlaylist"),
            Kind::Check,
        ),
        Spec::new("playlistTitle", t.t("textImport.playlistTitle"), Kind::Text),
    ]
}

impl Imports {
    pub fn uses_import_window(&self) -> bool {
        self.file.is_some() || self.clipboard.is_some()
    }

    pub fn import_window(&self) -> Option<AnyWindowHandle> {
        self.import_window
    }

    pub fn file_conflict_window(&self) -> Option<AnyWindowHandle> {
        self.file_conflict_window
    }

    fn open_file_conflict(&self, titles: Vec<String>, cx: &mut Context<Self>) {
        let import = cx.weak_entity();
        cx.defer(move |cx| {
            let Some(entity) = import.upgrade() else {
                return;
            };
            let Some(parent) = entity.read(cx).import_window else {
                return;
            };
            let Ok((display_id, width)) = parent.update(cx, |_, window, cx| {
                (
                    window.display(cx).map(|display| display.id()),
                    window.viewport_size().width,
                )
            }) else {
                return;
            };
            let title = Runtime::translator(cx).t("fileImport.duplicateTitle");
            let size = gpui::size(width, cx.theme().metrics.control_height * 8.);
            let options = window_options(title, display_id, size, cx);
            let close = import.clone();
            let opening = cx.open_window(options, move |window, cx| {
                window.on_window_should_close(cx, move |_, cx| {
                    let _ = close.update(cx, |this, cx| this.dismiss_import(cx));
                    false
                });
                let view = cx.new(|_| FileConflict {
                    import,
                    titles,
                    apply_all: false,
                });
                cx.new(|cx| Root::new(view, window, cx))
            });
            cx.spawn(async move |cx| {
                let opened = opening.await;
                entity.update(cx, |this, cx| match opened {
                    // The import can be dismissed while its window opens.
                    Ok(window) if this.import_window.is_none() => {
                        let _ = window.update(cx, |_, window, _| window.remove_window());
                    }
                    Ok(window) => this.file_conflict_window = Some(window.into()),
                    Err(error) => {
                        this.status = error.to_string();
                        cx.notify();
                    }
                });
            })
            .detach();
        });
    }

    pub fn pick_file(
        &mut self,
        display: Option<DisplayId>,
        target: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.file = Some(FileImport::Choosing);
        let content = self.runtime.content.read(cx);
        let scope = content.workspace_path.clone();
        if scope.is_empty() {
            self.status = "status.import.chooseWorkspace".into();
            self.open_import_window(display, cx);
            return;
        }
        let last = &self.runtime.output.read(cx).settings["generalSettings"][DESTINATIONS][&scope];
        let library = last["libraryId"]
            .as_str()
            .and_then(|id| content.library(id))
            .or_else(|| content.library(&self.runtime.ui.read(cx).selected_library_id))
            .or_else(|| content.libraries.first());
        let last_playlist = last["playlistId"]
            .as_str()
            .and_then(|id| content.playlist(id))
            .map_or("", |playlist| &playlist.id);
        self.form.draft["libraryId"] = json!(library.map(|library| &library.id));
        if let Some((playlist, entry)) = target {
            self.form.draft["playlistId"] = json!(playlist);
            self.form.draft["placeholderId"] = json!(entry);
        } else {
            self.form.draft["playlistId"] = json!(last_playlist);
        }
        let (picker, filter) = if let Some(mode) = self.powerpoint {
            ("selectPowerPointFiles", json!(mode))
        } else {
            ("selectPresentationImportFiles", json!(false))
        };
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let picked = call(&runtime, cx, picker, vec![filter], false)
                .await
                .and_then(|value| {
                    if value["canceled"] == true {
                        return Ok(None);
                    }
                    serde_json::from_value::<PickedFile>(value)
                        .map(Some)
                        .map_err(|error| error.to_string())
                });
            let _ = this.update(cx, |this, cx| {
                if runtime.content.read(cx).workspace_path != scope {
                    return;
                }
                match picked {
                    Ok(None) => return this.dismiss_import(cx),
                    Ok(Some(PickedFile::Text { file_path, text })) if !text.trim().is_empty() => {
                        let t = Runtime::translator(cx);
                        let title = file_path
                            .file_stem()
                            .and_then(|name| name.to_str())
                            .map(str::to_string)
                            .unwrap_or_else(|| t.t("collections.default.textFilePresentation"));
                        this.form.draft["title"] = json!(title);
                        this.form.draft["content"] = json!(text.trim());
                        this.form.refresh();
                        this.file = Some(FileImport::Text(file_path));
                    }
                    Ok(Some(PickedFile::Text { .. })) => {
                        this.status = "status.import.textFileEmpty".into();
                    }
                    Ok(Some(PickedFile::Files { paths })) if paths.is_empty() => {
                        return this.dismiss_import(cx)
                    }
                    Ok(Some(PickedFile::Files { paths })) => {
                        this.file = Some(FileImport::Files(paths))
                    }
                    Err(error) => this.status = error,
                }
                this.open_import_window(display, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn open_import_window(&self, display_id: Option<DisplayId>, cx: &mut Context<Self>) {
        let entity = cx.entity();
        cx.defer(move |cx| {
            let import = entity.read(cx);
            if !import.uses_import_window() {
                return;
            }
            let title = import.import_title(Runtime::translator(cx));
            let text = matches!(import.file, Some(FileImport::Text(_)));
            let height = cx.theme().metrics.control_height;
            let size = if let Some(clipboard) = &import.clipboard {
                clipboard.window_size(height)
            } else if import.powerpoint.is_some() {
                gpui::size(height * 12., height * 8.)
            } else {
                gpui::size(height * 17., height * if text { 17. } else { 8. })
            };
            let options = window_options(title, display_id, size, cx);
            let view = entity.clone();
            let weak = view.downgrade();
            let opening = cx.open_window(options, move |window, cx| {
                window.on_window_should_close(cx, move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if this.clipboard.is_none() || !this.busy {
                            this.dismiss_import(cx);
                        }
                    });
                    false
                });
                cx.new(|cx| Root::new(view, window, cx))
            });
            cx.spawn(async move |cx| {
                let opened = opening.await;
                entity.update(cx, |this, cx| match opened {
                    // The import can be dismissed while its window opens.
                    Ok(handle) if !this.uses_import_window() => {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    }
                    Ok(handle) => {
                        if let Some(previous) = this.import_window.replace(handle.into()) {
                            let _ = previous.update(cx, |_, window, _| window.remove_window());
                        }
                    }
                    Err(error) => {
                        this.runtime.status.update(cx, |status, cx| {
                            status.message = error.to_string();
                            cx.notify();
                        });
                        this.dismiss_import(cx);
                    }
                });
            })
            .detach();
        });
    }

    pub(super) fn dismiss_import(&mut self, cx: &mut Context<Self>) {
        if let Some(FileImport::Running(batch)) = self.file.take() {
            batch.cancelled.store(true, Ordering::Release);
        }
        let windows = [self.file_conflict_window.take(), self.import_window.take()];
        let close = self.close.clone();
        cx.defer(move |cx| {
            for window in windows.into_iter().flatten() {
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
            close(cx);
        });
    }

    fn remember_destination(&self, cx: &mut Context<Self>) {
        let draft = &self.form.draft;
        let settings = crate::settings::persist::shown(&self.runtime, cx);
        let path = self.runtime.content.read(cx).workspace_path.clone();
        let mut destinations = settings["generalSettings"][DESTINATIONS].clone();
        let mut destination = destinations[&path].clone();
        destination["libraryId"] = draft["libraryId"].clone();
        // A placeholder and a new playlist fix the playlist, so they say nothing about the next import.
        if !draft["placeholderId"].is_string() && draft["createPlaylist"] != true {
            destination["playlistId"] = draft["playlistId"].clone();
        }
        if destinations[&path] == destination {
            return;
        }
        destinations[&path] = destination;
        let payload = crate::settings::persist::general_payload(
            &settings,
            &json!({DESTINATIONS: destinations}),
        );
        let task = crate::settings::persist::save(&self.runtime, cx, payload);
        let runtime = self.runtime.clone();
        cx.spawn(async move |_, cx| {
            if let Err(error) = task.await {
                cx.update(|cx| crate::cues::actions::error(&runtime, cx, error));
            }
        })
        .detach();
    }

    fn import_file(&mut self, cx: &mut Context<Self>) {
        let (paths, draft) = match &self.file {
            Some(FileImport::Files(paths)) => (paths.clone(), None),
            Some(FileImport::Text(path)) => {
                match text_mutation(&self.runtime.content.read(cx).workspace, &self.form.draft) {
                    Ok(draft) => (vec![path.clone()], Some(draft)),
                    Err(error) => {
                        self.status = error;
                        cx.notify();
                        return;
                    }
                }
            }
            _ => return,
        };
        let Some(library_id) = self.form.draft["libraryId"]
            .as_str()
            .filter(|id| !id.is_empty())
        else {
            self.status = "presentationExport.choose".into();
            cx.notify();
            return;
        };
        let playlist_id = self.form.draft["playlistId"]
            .as_str()
            .filter(|id| !id.is_empty() && self.form.draft["createPlaylist"] != true)
            .map(str::to_owned);
        self.remember_destination(cx);
        self.status.clear();
        self.file_menu = None;
        self.file = Some(FileImport::Running(Box::new(Batch {
            report: FileReport {
                total: paths.len(),
                ..Default::default()
            },
            pending: paths.into(),
            active: 0,
            slides: (0, 0),
            cancelled: Arc::default(),
            library_id: library_id.to_string(),
            playlist_id,
            after_entry: None,
            text_draft: draft,
            duplicate_choice: None,
        })));
        self.import_next(None, cx);
    }

    fn import_next(&mut self, duplicate: Option<&'static str>, cx: &mut Context<Self>) {
        let Some(FileImport::Running(batch)) = &mut self.file else {
            return;
        };
        if batch.pending.is_empty() {
            if batch.report.failures.is_empty() && batch.report.warnings.is_empty() {
                self.dismiss_import(cx);
            } else {
                self.file = Some(FileImport::Done(std::mem::take(&mut batch.report)));
            }
            cx.notify();
            return;
        }
        batch.active = 0;
        batch.slides = (0, 0);
        // The importer keeps each file's own proportions and fits them within this size.
        let powerpoint_size = match self.powerpoint_size {
            resolution::AUTOMATIC => resolution::COMMON[0],
            size => size,
        };
        let request = json!(FileRequest {
            sources: batch.pending.make_contiguous(),
            powerpoint: self
                .powerpoint
                .map(|mode| json!({"mode":mode,"resolution":powerpoint_size})),
            library_id: &batch.library_id,
            playlist_id: batch.playlist_id.as_deref(),
            placeholder_id: self.form.draft["placeholderId"].as_str(),
            after_entry: batch.after_entry.as_deref(),
            text_draft: batch.text_draft.as_ref(),
            first_duplicate: duplicate,
            duplicate: batch.duplicate_choice,
        });
        let runtime = self.runtime.clone();
        let path = runtime.content.read(cx).workspace_path.clone();
        let cancelled = batch.cancelled.clone();
        let (sender, mut events) = futures::channel::mpsc::unbounded();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let import = crate::services::call_workspace(&runtime, cx, move |host, revision| {
                host.import_presentation_files_with_progress(
                    &[json!(path), request, json!(revision)],
                    move |index, done, total| {
                        !cancelled.load(Ordering::Acquire)
                            && sender.unbounded_send((index, done, total)).is_ok()
                    },
                )
            });
            let mut progress_cx = cx.clone();
            let progress = async {
                while let Some((index, done, total)) = events.next().await {
                    let _ = this.update(&mut progress_cx, |this, cx| {
                        if let Some(FileImport::Running(batch)) = &mut this.file {
                            batch.active = index;
                            batch.slides = (done, total);
                            cx.notify();
                        }
                    });
                }
            };
            let (answer, ()) = futures::join!(import, progress);
            let answer = answer.and_then(|value| {
                let conflicts = duplicate_titles(&value)?;
                let report = serde_json::from_value::<GroupReport>(value)
                    .map_err(|error| error.to_string())?;
                Ok((report, conflicts))
            });
            let _ = this.update(cx, |this, cx| {
                let Some(FileImport::Running(batch)) = &mut this.file else {
                    return;
                };
                match answer {
                    Ok((report, conflicts)) => {
                        let processed = report.imported_files.saturating_add(report.failures.len());
                        if processed > batch.pending.len() {
                            this.status = "portableBundle.incomplete".into();
                        } else {
                            batch.pending.drain(..processed);
                            batch.after_entry = report.after_entry;
                            batch.report.imported_files += report.imported_files;
                            batch.report.warnings.extend(report.warnings);
                            batch.report.failures.extend(report.failures);
                            if let Some(conflicts) = conflicts {
                                batch.active = 0;
                                this.open_file_conflict(conflicts, cx);
                                cx.notify();
                                return;
                            }
                            if batch.pending.is_empty() {
                                this.import_next(None, cx);
                                return;
                            }
                            this.status = "portableBundle.incomplete".into();
                        }
                    }
                    Err(error) => this.status = error,
                }
                this.file = Some(FileImport::Done(std::mem::take(&mut batch.report)));
                cx.notify();
            });
        })
        .detach();
    }

    fn destination_field(
        &self,
        key: &'static str,
        label: String,
        options: &[(String, String)],
        cx: &Context<Self>,
    ) -> Field {
        let current = options
            .iter()
            .find(|(id, _)| self.form.draft[key] == *id)
            .map_or_else(
                || Runtime::translator(cx).t("presentationExport.choose"),
                |(_, name)| name.clone(),
            );
        let this = cx.weak_entity();
        let trigger =
            crate::settings::rows::source_menu_trigger(key, current, move |bounds, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.file_menu = Some((key, *bounds));
                    cx.notify();
                });
            });
        Field::new(label, trigger)
            .inline()
            .label_width(cx.theme().metrics.control_height * 4.)
    }

    fn destination_menu(
        &self,
        key: &'static str,
        bounds: Bounds<Pixels>,
        options: Vec<(String, String)>,
        cx: &Context<Self>,
    ) -> ContextMenu {
        let owner = cx.weak_entity();
        let entries = options
            .into_iter()
            .map(|(id, label)| {
                let owner = owner.clone();
                MenuItem::new(label)
                    .checked(self.form.draft[key] == id)
                    .on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.form.draft[key] = json!(id);
                            this.file_menu = None;
                            cx.notify();
                        });
                    })
                    .into()
            })
            .collect();
        ContextMenu::new(
            "file-import-menu",
            bounds.bottom_left(),
            entries,
            move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.file_menu = None;
                    cx.notify();
                });
            },
        )
        .attached_to(bounds)
    }

    fn import_title(&self, t: Translator) -> String {
        t.t(if self.clipboard.is_some() {
            "appMenu.import"
        } else if self.powerpoint.is_some() {
            "powerPoint.title"
        } else {
            "fileImport.title"
        })
    }
    pub(super) fn file_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = Runtime::translator(cx);
        let theme = *cx.theme();
        let m = theme.metrics;
        let owner = cx.weak_entity();
        let dialog = Dialog::new(
            "import-file",
            self.import_title(t),
            t.t("common.close"),
            move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| this.dismiss_import(cx));
            },
        )
        .standalone();
        let mut body = div().flex().flex_col().gap(m.space_sm);
        let finished = matches!(self.file, Some(FileImport::Done(_)));
        let mut menu = None;
        match &self.file {
            Some(FileImport::Running(batch)) => {
                if let Some(path) = batch.pending.get(batch.active) {
                    let file = file_name(path);
                    let total = batch.report.total.to_string();
                    let completed = batch.report.total - batch.pending.len() + batch.active;
                    let index = (completed + 1).to_string();
                    let progress = t.format("fileImport.progress", &[("name", &file)]);
                    let (done, slide_count) = batch.slides;
                    let fraction = if slide_count > 0 {
                        done as f32 / slide_count as f32
                    } else {
                        0.
                    };
                    let overall = (completed as f32 + fraction) / batch.report.total as f32;
                    let position = if self.powerpoint.is_some() {
                        format!("{index} / {total} · {}%", (overall * 100.).floor() as u32)
                    } else {
                        format!("{index} / {total}")
                    };
                    body = body
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .gap(m.space_sm)
                                .child(div().min_w_0().truncate().child(progress.clone()))
                                .child(div().flex_none().child(position.clone())),
                        )
                        .child(ProgressBar::new(
                            "file-import-progress",
                            format!("{progress} ({position})"),
                            overall,
                        ))
                        .when(self.powerpoint.is_some() && slide_count > 0, |body| {
                            body.child(t.format(
                                "powerPoint.slides",
                                &[
                                    ("done", &done.to_string()),
                                    ("total", &slide_count.to_string()),
                                ],
                            ))
                        });
                }
            }
            Some(FileImport::Done(report)) => {
                body = body
                    .child(t.format(
                        "fileImport.result",
                        &[
                            ("count", &report.imported_files.to_string()),
                            ("total", &report.total.to_string()),
                        ],
                    ))
                    .children(
                        report
                            .failures
                            .iter()
                            .chain(&report.warnings)
                            .map(|warning| {
                                div()
                                    .text_color(theme.colors.warning)
                                    .child(warning.clone())
                            }),
                    );
            }
            Some(FileImport::Text(_) | FileImport::Files(_)) => {
                let workspace = &self.runtime.content.read(cx).workspace;
                let libraries = choices(&workspace["libraries"], "title");
                let playlists = std::iter::once((String::new(), t.t("bible.noPlaylist")))
                    .chain(
                        entries(&workspace["playlist"])
                            .into_iter()
                            .filter(|playlist| playlist["type"] != "folder")
                            .map(|playlist| {
                                (
                                    super::text(&playlist, "id"),
                                    super::text(&playlist, "title"),
                                )
                            }),
                    )
                    .collect::<Vec<_>>();
                body = body.child(self.destination_field(
                    "libraryId",
                    t.t("textImport.library"),
                    &libraries,
                    cx,
                ));
                let linking = self.form.draft["placeholderId"].is_string();
                if !linking && self.form.draft["createPlaylist"] != true {
                    body = body.child(self.destination_field(
                        "playlistId",
                        t.t("handout.playlist"),
                        &playlists,
                        cx,
                    ));
                }
                if let Some(mode) = self.powerpoint {
                    let current = self.powerpoint_size;
                    let owner = cx.weak_entity();
                    let picker = resolution::select_with(
                        "powerpoint-size",
                        Some(current),
                        &self.runtime,
                        cx,
                        Some(t.t("powerPoint.automaticSize")),
                        &[(3840, 2160)],
                        |size| mode.supports_size(size),
                    )
                    .on_change(move |size, window, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            if size == resolution::CUSTOM {
                                let owner = cx.weak_entity();
                                let (supports, error): (fn(resolution::Size) -> bool, _) =
                                    match mode {
                                        orbit_host::PowerPointMode::Images => (
                                            |size| {
                                                orbit_host::PowerPointMode::Images
                                                    .supports_size(size)
                                            },
                                            "powerPoint.invalidSize",
                                        ),
                                        orbit_host::PowerPointMode::Presentation => {
                                            (|_| true, "resolution.invalid")
                                        }
                                    };
                                this.custom_size = Some(SizeDialog::new_validated(
                                    if current == resolution::AUTOMATIC {
                                        resolution::COMMON[0]
                                    } else {
                                        current
                                    },
                                    window,
                                    cx,
                                    supports,
                                    error,
                                    move |size, cx| {
                                        let _ = owner.update(cx, |this, cx| {
                                            this.custom_size = None;
                                            if let Some(size) = size {
                                                this.powerpoint_size = size;
                                            }
                                            cx.notify();
                                        });
                                    },
                                ));
                            } else {
                                this.powerpoint_size = size;
                            }
                            cx.notify();
                        });
                    });
                    body = body.child(
                        Field::new(t.t("powerPoint.size"), picker)
                            .inline()
                            .label_width(m.control_height * 4.),
                    );
                }
                if let Some((key, bounds)) = self.file_menu {
                    menu = Some(self.destination_menu(
                        key,
                        bounds,
                        if key == "libraryId" {
                            libraries
                        } else {
                            playlists
                        },
                        cx,
                    ));
                }
                if self.powerpoint.is_none() {
                    if let Some(FileImport::Files(paths)) = &self.file {
                        let summary = match paths.as_slice() {
                            [path] => file_name(path),
                            _ => t.format(
                                "fileImport.selection",
                                &[("count", &paths.len().to_string())],
                            ),
                        };
                        body = body.child(
                            div()
                                .text_color(theme.colors.text_muted)
                                .truncate()
                                .child(summary),
                        );
                    } else {
                        for spec in text_fields(t) {
                            if linking
                                && (spec.path == "createPlaylist" || spec.path == "playlistTitle")
                            {
                                continue;
                            }
                            if spec.path != "playlistTitle"
                                || self.form.draft["createPlaylist"] == true
                            {
                                body = body.child(self.form.field(
                                    "file-import",
                                    &spec,
                                    form,
                                    window,
                                    cx,
                                ));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        if !self.status.is_empty() {
            body = body.child(
                div()
                    .text_color(theme.colors.warning)
                    .child(t.t(&self.status)),
            );
        }
        let mut dialog = dialog.footer(
            ActionButton::new(
                "file-import-close",
                t.t(if finished {
                    "common.done"
                } else {
                    "common.cancel"
                }),
            )
            .variant(ButtonVariant::Secondary)
            .on_click(cx.listener(|this, _, _, cx| this.dismiss_import(cx))),
        );
        if matches!(self.file, Some(FileImport::Text(_) | FileImport::Files(_))) {
            dialog = dialog.footer(
                ActionButton::new(
                    "file-import-confirm",
                    t.t(if self.powerpoint.is_some() {
                        "common.ok"
                    } else {
                        "fileImport.confirm"
                    }),
                )
                .on_click(cx.listener(|this, _, _, cx| this.import_file(cx))),
            );
        }
        let focus = window
            .use_keyed_state("file-import-focus", cx, |window, cx| {
                let focus = cx.focus_handle();
                let initial = focus.clone();
                window.defer(cx, move |window, cx| initial.focus(window, cx));
                focus
            })
            .read(cx)
            .clone();
        div()
            .id("file-import-window")
            .track_focus(&focus)
            .size_full()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape"
                    && this.file_menu.is_none()
                    && this.custom_size.is_none()
                {
                    this.dismiss_import(cx);
                }
            }))
            .child(dialog.child(body))
            .children(menu)
            .children(self.custom_size.clone())
            .into_any_element()
    }
}
