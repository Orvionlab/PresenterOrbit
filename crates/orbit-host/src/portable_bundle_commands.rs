use super::*;
use crate::workspace_import::{same_title, Duplicate};
use workspace::presentation_files::{self, has_extension, is_text};

/// Source picked by an import that stopped to ask how duplicate titles are handled, keyed by workspace.
static PENDING_DUPLICATE_IMPORT: Mutex<Option<(PathBuf, PathBuf)>> = Mutex::new(None);

pub(super) struct ExternalImport {
    pub source: PathBuf,
    pub title: String,
    pub id: String,
    pub reuse: bool,
}

pub(super) enum ExternalSelection {
    Ready(ExternalImport),
    Answer(Value),
}

static PENDING_EXTERNAL: Mutex<Option<(Vec<Value>, PathBuf)>> = Mutex::new(None);

pub(super) fn external_selection(
    path: &Path,
    library: &str,
    args: &[Value],
    count: usize,
    dialog: FileDialog,
) -> Result<ExternalSelection, String> {
    let (source, choice) = match args.get(count) {
        None => {
            let Some(source) = dialog.pick_file() else {
                return Ok(ExternalSelection::Answer(json!({"canceled":true})));
            };
            (source, None)
        }
        Some(value) => {
            let choice = Duplicate::parse(value.as_str().ok_or("Invalid duplicate choice.")?)?;
            let (_, source) = PENDING_EXTERNAL
                .lock()
                .map_err(|_| "Import lock failed.")?
                .take()
                // The last argument is the revision, which may have moved while the question was open.
                .filter(|(request, _)| request[..count - 1] == args[..count - 1])
                .ok_or("The pending import changed. Select the file again.")?;
            (source, Some(choice))
        }
    };
    let title = source
        .file_stem()
        .and_then(|v| v.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("Missing presentation title.")?
        .to_owned();
    let workspace = workspace::shared_workspace(path)?;
    let (id, title, reuse) = match (same_title(&workspace, library, &title), choice) {
        (Some(_), None) => {
            *PENDING_EXTERNAL.lock().map_err(|_| "Import lock failed.")? =
                Some((args.to_vec(), source));
            return Ok(ExternalSelection::Answer(
                json!({"canceled":false,"duplicates":[title]}),
            ));
        }
        (Some(id), Some(Duplicate::UseExisting)) => (id, title, true),
        (Some(id), Some(Duplicate::Replace)) => (id, title, false),
        _ => (
            uuid::Uuid::new_v4().to_string(),
            crate::workspace_import::unique_import_title(&title, |name| {
                same_title(&workspace, library, name).is_some()
            }),
            false,
        ),
    };
    Ok(ExternalSelection::Ready(ExternalImport {
        source,
        title,
        id,
        reuse,
    }))
}

pub(super) fn export(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let path = active_workspace(state, argument(args, 0)?)?;
    let item = argument(args, 1)?
        .as_str()
        .ok_or("Presentation id is required.")?
        .to_string();
    let (revision, reviewed) = {
        let mut io = lock_workspace_io(state)?;
        io.require_active(&path)?;
        (
            io.revision(&path),
            portable_bundle::prepare(&workspace::read_workspace(&path)?, &item)?,
        )
    };
    let Some(destination) = FileDialog::new()
        .set_title("Export portable presentation bundle (new file)")
        .add_filter("Orbit presentation bundle", &["orbitbundle"])
        .set_file_name("presentation.orbitbundle")
        .save_file()
    else {
        return Ok(json!({"canceled":true}));
    };
    let mut io = lock_workspace_io(state)?;
    io.require_revision(&path, revision)?;
    let current = portable_bundle::prepare(&workspace::read_workspace(&path)?, &item)?;
    if current != reviewed {
        return Err("Presentation or assets changed after bundle review. Export again.".into());
    }
    portable_bundle::write(&current, &destination)?;
    Ok(json!({"canceled":false,"destinationPath":destination}))
}

pub(super) fn import(state: &AppState, args: &[Value]) -> Result<Value, String> {
    let path = active_workspace(state, argument(args, 0)?)?;
    let library_id = argument(args, 1)?
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or("Destination library id is required.")?
        .to_string();
    let revision = expected_workspace_revision(args, 2)?;
    let duplicate = args
        .get(3)
        .and_then(Value::as_str)
        .map(Duplicate::parse)
        .transpose()?;
    lock_workspace_io(state)?.require_active(&path)?;
    let source = match duplicate {
        None if args.len() > 3 => {
            let [_, _, _, Value::Null, Value::String(file)] = args else {
                return Err("Invalid presentation bundle request.".into());
            };
            let file = PathBuf::from(file);
            if !file.is_absolute() || !has_extension(&file, &["orbitbundle"]) || !file.is_file() {
                return Err("Invalid presentation bundle.".into());
            }
            file
        }
        Some(_) => PENDING_DUPLICATE_IMPORT
            .lock()
            .map_err(|_| "Pending import lock is poisoned.")?
            .take()
            .filter(|(workspace, _)| *workspace == path)
            .map(|(_, source)| source)
            .ok_or("No import is waiting for a duplicate choice.")?,
        None => {
            let Some(source) = FileDialog::new()
                .set_title("Import presentation bundle")
                .add_filter(
                    "Presentation bundle",
                    &[
                        &["orbitbundle", "probundle", "proplaylist"],
                        PowerPointMode::Presentation.extensions(),
                    ]
                    .concat(),
                )
                .pick_file()
            else {
                return Ok(json!({"canceled":true}));
            };
            source
        }
    };
    let powerpoint = has_extension(&source, PowerPointMode::Presentation.extensions());
    let bundle = if powerpoint || has_extension(&source, &["probundle", "proplaylist"]) {
        None
    } else {
        Some(portable_bundle::read(&source)?)
    };
    if duplicate.is_none() {
        let titles = match &bundle {
            Some(bundle) => portable_bundle::title(bundle)
                .map(str::to_string)
                .into_iter()
                .collect(),
            None if powerpoint => vec![workspace::pptx_title(&source).to_string()],
            None => workspace::pro_presenter_archive_titles(&source)?,
        };
        let current = workspace::shared_workspace(&path)?;
        let duplicates = titles
            .into_iter()
            .filter(|title| same_title(&current, &library_id, title).is_some())
            .collect::<Vec<_>>();
        if !duplicates.is_empty() {
            *PENDING_DUPLICATE_IMPORT
                .lock()
                .map_err(|_| "Pending import lock is poisoned.")? = Some((path, source));
            return Ok(json!({"canceled":false,"duplicates":duplicates}));
        }
    }
    let duplicate = duplicate.unwrap_or(Duplicate::KeepBoth);
    let mut io = lock_workspace_io(state)?;
    io.require_active(&path)?;
    let mut report = Vec::new();
    let before = io.answer_base(&path, revision, workspace::shared_workspace(&path)?);
    match bundle {
        Some(bundle) => drop(portable_bundle::import(
            &path,
            &bundle,
            &library_id,
            duplicate,
        )?),
        None if powerpoint => {
            let (saved, losses) = workspace::import_pptx(&path, &source, &library_id, duplicate)?;
            drop(saved);
            report = losses;
        }
        None => {
            let (saved, warnings) = workspace::import_pro_presenter_archive(
                &path,
                &source,
                &library_id,
                None,
                duplicate,
            )?;
            drop(saved);
            report = warnings;
        }
    }
    let revision = io.advance_revision(&path);
    drop(io);
    if !report.is_empty() {
        let shown = report.iter().take(20).cloned().collect::<Vec<_>>().join(
            "
",
        );
        let more = report.len().saturating_sub(20);
        MessageDialog::new()
            .set_title(if powerpoint {
                "PowerPoint import report"
            } else {
                "ProPresenter import report"
            })
            .set_description(format!(
                "Not imported or approximated:
{shown}{}",
                if more > 0 {
                    format!(
                        "
(+{more} more, see the workspace import warnings)"
                    )
                } else {
                    String::new()
                }
            ))
            .set_level(MessageLevel::Info)
            .set_buttons(MessageButtons::Ok)
            .show();
    }
    let mut response = json!({"canceled":false,"revision":revision});
    crate::answer_workspace(
        &mut response,
        before,
        true,
        &workspace::shared_workspace(&path)?,
    );
    Ok(response)
}

pub(super) fn select_powerpoint(mode: PowerPointMode) -> Result<Value, String> {
    let extensions = mode.extensions();
    let dialog = FileDialog::new()
        .set_title("Import PowerPoint")
        .add_filter("PowerPoint", extensions);
    pick_files(dialog, extensions)
}

pub(super) fn select_files(pro_presenter_only: bool) -> Result<Value, String> {
    let extensions = if pro_presenter_only {
        presentation_files::pro_presenter_extensions()
    } else {
        presentation_files::extensions()
    };
    let mut dialog = FileDialog::new()
        .set_title("Import presentation files")
        .add_filter(
            if pro_presenter_only {
                "ProPresenter files"
            } else {
                "All supported files"
            },
            &extensions,
        );
    if !pro_presenter_only {
        for (label, kinds) in presentation_files::GROUPS {
            dialog = dialog.add_filter(*label, kinds);
        }
    }
    pick_files(dialog, &extensions)
}
fn pick_files(dialog: FileDialog, extensions: &[&str]) -> Result<Value, String> {
    let Some(paths) = dialog.pick_files() else {
        return Ok(json!({"canceled": true}));
    };
    if paths.iter().any(|path| !has_extension(path, extensions)) {
        return Err("Unsupported presentation file type.".into());
    }
    if let [path] = paths.as_slice() {
        if is_text(path) {
            return Ok(
                json!({"type": "text", "filePath": path, "text": presentation_files::read_text(path)?}),
            );
        }
    }
    Ok(json!({"type": "files", "paths": paths}))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PresentationFileImport {
    sources: Vec<PathBuf>,
    powerpoint: Option<presentation_files::PowerPointOptions>,
    library_id: String,
    playlist_id: Option<String>,
    placeholder_id: Option<String>,
    after_entry: Option<String>,
    text_draft: Option<serde_json::Map<String, Value>>,
    first_duplicate: Option<String>,
    duplicate: Option<String>,
}

pub(super) fn import_files(
    app: &Host,
    state: &AppState,
    args: &[Value],
    progress: impl Fn(usize, usize, usize) -> bool + Send + Sync + 'static,
) -> Result<Value, String> {
    use workspace::propresenter_archive::{prepare_import, Import};

    let path = active_workspace(state, argument(args, 0)?)?;
    let request: PresentationFileImport =
        serde_json::from_value(argument(args, 1)?).map_err(|error| error.to_string())?;
    let extensions = presentation_files::extensions();
    let extensions = request
        .powerpoint
        .as_ref()
        .map_or(extensions.as_slice(), |options| options.mode.extensions());
    let pro_presenter = presentation_files::pro_presenter_extensions();
    if request
        .powerpoint
        .as_ref()
        .is_some_and(|options| !options.mode.supports_size(options.resolution))
    {
        return Err("Invalid PowerPoint slide dimensions.".into());
    }
    if request.sources.is_empty()
        || request
            .sources
            .iter()
            .any(|source| !source.is_absolute() || !has_extension(source, extensions))
        || request.text_draft.is_some()
            && !matches!(request.sources.as_slice(), [source] if is_text(source))
        || request.library_id.trim().is_empty()
        || request
            .playlist_id
            .as_ref()
            .is_some_and(|id| id.trim().is_empty())
    {
        return Err(
            "Presentation import requires supported absolute file paths and valid destination IDs."
                .into(),
        );
    }
    let duplicate = request
        .duplicate
        .as_deref()
        .map(Duplicate::parse)
        .transpose()?;
    let mut first_duplicate = request
        .first_duplicate
        .as_deref()
        .map(Duplicate::parse)
        .transpose()?;
    let revision = expected_workspace_revision(args, 2)?;
    let mut io = lock_workspace_io(state)?;
    // The import adds to the workspace read under this lock and answers with all of it, so the caller's revision
    // may be behind. An unchanged answer repeats that revision, because it carries no content to catch up with.
    io.require_active(&path)?;
    let original = workspace::shared_workspace(&path)?;
    if !original["libraries"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|library| library["id"] == request.library_id)
    {
        return Err("Selected destination library is missing.".into());
    }
    if let Some(id) = &request.playlist_id {
        if !original["playlist"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|playlist| playlist["id"] == *id && playlist["type"] != "folder")
        {
            return Err("Selected destination playlist is missing.".into());
        }
    }

    let mut after_entry = request.after_entry.clone();
    if request.placeholder_id.is_some() && request.playlist_id.is_none()
        || after_entry.is_some() && request.placeholder_id.is_none()
        || request
            .placeholder_id
            .as_ref()
            .is_some_and(|id| id.trim().is_empty())
        || after_entry.as_ref().is_some_and(|id| id.trim().is_empty())
        || request.text_draft.as_ref().is_some_and(|draft| {
            draft.contains_key("placeholderId")
                || request.placeholder_id.is_some() && draft.contains_key("playlistTitle")
        })
    {
        return Err("Invalid placeholder import destination.".into());
    }
    let mut current = original.clone();
    let mut changed = serde_json::Map::new();
    let mut unchanged = true;
    let mut roots = Vec::new();
    let mut warnings = Vec::new();
    let mut failures = Vec::new();
    let mut imported = 0;
    let progress = std::sync::Arc::new(progress);
    let mut duplicates = None;
    for (index, source) in request.sources.iter().enumerate() {
        if !progress(index, 0, 0) {
            break;
        }
        let choice = first_duplicate.take().or(duplicate);
        let prepared = if is_text(source) {
            prepare_text_import(&current, source, &request, choice)
        } else if !has_extension(source, &pro_presenter) {
            presentation_files::prepare(
                app,
                &path,
                &current,
                source,
                &request.library_id,
                presentation_files::ImportTarget {
                    playlist_id: request.playlist_id.as_deref(),
                    powerpoint: request.powerpoint.as_ref(),
                    progress: {
                        let progress = progress.clone();
                        std::sync::Arc::new(move |done, total| progress(index, done, total))
                    },
                },
                choice,
            )
        } else {
            prepare_import(
                &path,
                &current,
                source,
                &request.library_id,
                request.playlist_id.as_deref(),
                choice,
            )
        };
        match prepared {
            Ok(Import::Conflicts(titles)) => {
                duplicates = Some(titles);
                break;
            }
            Ok(Import::Prepared {
                records,
                mut patch,
                warnings: file_warnings,
                assets,
            }) => {
                if let (Some(playlist), Some(placeholder)) =
                    (&request.playlist_id, &request.placeholder_id)
                {
                    match presentation_files::position_import(
                        &current,
                        &mut patch,
                        playlist,
                        placeholder,
                        after_entry.as_deref(),
                    ) {
                        Ok(cursor) => after_entry = Some(cursor),
                        Err(error) => {
                            failures.push(format!("{}: {error}", source.display()));
                            continue;
                        }
                    }
                }
                unchanged &= patch.is_empty() && records.is_empty();
                for (key, value) in &patch {
                    current.set_key(key, value.clone())?;
                }
                changed.extend(patch);
                workspace::put_records(&mut current, records);
                roots.extend(assets);
                if request.powerpoint.is_some() {
                    let name = source
                        .file_name()
                        .ok_or("Missing PowerPoint file name.")?
                        .to_string_lossy();
                    warnings.extend(
                        file_warnings
                            .into_iter()
                            .map(|message| format!("{name}: {message}")),
                    );
                } else {
                    warnings.extend(file_warnings);
                }
                imported += 1;
            }
            Err(error) => failures.push(format!("{}: {error}", source.display())),
        }
    }
    let mut answer = json!({
        "afterEntry":after_entry,
        "importedFiles": imported,
        "warnings": warnings,
        "failures": failures,
        "revision": revision,
        "unchanged": unchanged,
    });
    if let Some(titles) = duplicates {
        answer["duplicates"] = json!(titles);
    }
    if unchanged {
        return Ok(answer);
    }
    let saved = workspace::save_read_document(&path, current, &Value::Object(changed))?;
    for root in roots {
        root.commit();
    }
    let before = io.answer_base(&path, revision, original);
    let revision = io.advance_revision(&path);
    drop(io);
    answer["revision"] = json!(revision);
    if before.is_some() {
        crate::answer_workspace(&mut answer, before, true, &saved);
        return Ok(answer);
    }
    match workspace_snapshot(app, state, &path, Some((revision, saved.to_value()))) {
        Ok(mut snapshot) => {
            answer["revision"] = snapshot["revision"].take();
            answer["workspaceSnapshot"] = snapshot["workspace"].take();
        }
        // The write committed even if the snapshot could not be published.
        Err(error) => answer["snapshotError"] = json!(error),
    }
    Ok(answer)
}

fn prepare_text_import(
    workspace: &workspace_document::WorkspaceDocument,
    source: &Path,
    request: &PresentationFileImport,
    duplicate: Option<Duplicate>,
) -> Result<workspace::propresenter_archive::Import, String> {
    use workspace::propresenter_archive::Import;
    let mut draft = match &request.text_draft {
        Some(draft) => draft.clone(),
        None => {
            let text = presentation_files::read_text(source)?;
            if text.trim().is_empty() {
                return Err("The selected file contains no presentation text.".into());
            }
            let title = source
                .file_stem()
                .and_then(|name| name.to_str())
                .ok_or("Presentation file name is invalid.")?;
            serde_json::Map::from_iter([
                ("title".into(), json!(title)),
                ("content".into(), json!(text.trim())),
                ("splitMode".into(), json!("paragraph")),
                ("splitMarker".into(), json!("")),
                ("splitUnits".into(), json!(1)),
            ])
        }
    };
    draft.insert("type".into(), json!("createPresentation"));
    draft.insert("libraryId".into(), json!(request.library_id));
    if let Some(id) = &request.playlist_id {
        draft.insert("playlistId".into(), json!(id));
    } else {
        draft.remove("playlistId");
    }
    let title = draft
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.trim().is_empty())
        .ok_or("Presentation creation title is required.")?;
    if duplicate.is_none() && same_title(workspace, &request.library_id, title).is_some() {
        return Ok(Import::Conflicts(vec![title.to_string()]));
    }
    let (item, patch) = workspace::import_text_presentation(
        workspace,
        &draft,
        duplicate.unwrap_or(Duplicate::KeepBoth),
    )?;
    Ok(Import::Prepared {
        records: item.into_iter().map(|item| ("library", item)).collect(),
        patch,
        warnings: Vec::new(),
        assets: None,
    })
}
