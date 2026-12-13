use super::*;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    repository: String,
    direction: String,
    scopes: Vec<String>,
    replace: bool,
}

pub(super) fn select_repository() -> Result<Value, String> {
    let selected = FileDialog::new()
        .set_title("Choose dedicated Orbit synchronization repository")
        .pick_folder();
    Ok(json!({ "path": selected }))
}

pub(super) fn run(
    app: &Host,
    state: &AppState,
    args: &[Value],
    apply: bool,
) -> Result<Value, String> {
    let path = active_workspace(state, argument(args, 0)?)?;
    let request: Request = serde_json::from_value(argument(args, 1)?)
        .map_err(|error| format!("Invalid synchronization request: {error}"))?;
    let io = lock_workspace_io(state)?;
    io.require_active(&path)?;
    let repository = Path::new(&request.repository);
    if !apply {
        drop(io);
        return workspace_sync::preview(
            &path,
            repository,
            &request.direction,
            &request.scopes,
            request.replace,
        );
    }
    let token = argument(args, 2)?;
    let token = token
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or("A synchronization preview token is required.")?;
    let mut writer = if request.direction == "download" {
        Some(io)
    } else {
        drop(io);
        None
    };
    let (workspace, scopes) = workspace_sync::apply(
        &path,
        repository,
        &request.direction,
        &request.scopes,
        request.replace,
        token,
    )?;
    let revision = if let Some(io) = writer.as_mut() {
        io.advance_revision(&path)
    } else {
        lock_workspace_io(state)?.revision(&path)
    };
    if request.direction == "download" {
        app.emit(
            "workspace-sync-changed",
            json!({
                "workspacePath": path, "revision": revision,
                "scopes": scopes, "workspace": workspace,
            }),
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(json!({ "workspace": workspace, "revision": revision, "scopes": scopes }))
}

pub(super) fn package(
    app: &Host,
    state: &AppState,
    args: &[Value],
    progress: &mut dyn FnMut(PackageProgress),
) -> Result<Value, String> {
    let (workspace, action, selection, document) = match args {
        [workspace, action, selection] => (workspace, action, selection, None),
        [workspace, action, selection, Value::String(file)] if action == "import" => {
            let file = PathBuf::from(file);
            if !file.is_absolute()
                || file.extension().and_then(|s| s.to_str()) != Some("orbitpackage")
                || !file.is_file()
            {
                return Err("Invalid package path.".into());
            }
            (workspace, action, selection, Some(file))
        }
        _ => return Err("Invalid workspace package request.".into()),
    };
    if workspace.as_str().is_none_or(|s| s.trim().is_empty()) {
        return Err("Workspace path is required.".into());
    }
    let path = active_workspace(state, workspace.clone())?;
    let action = action.as_str().ok_or("Invalid package operation.")?;
    let scopes: Vec<String> =
        serde_json::from_value(selection.clone()).map_err(|e| e.to_string())?;
    if (action == "export") == scopes.is_empty() || !workspace_sync::valid_scopes(&scopes) {
        return Err("Invalid package selection.".into());
    }

    let canceled = json!({"canceled":true});
    match action {
        "export" => {
            let ext = "orbitpackage";
            let entries =
                workspace_registry::parse(&read_settings(app)?["presenterOrbitWorkspaces"])?;
            let name = entries
                .iter()
                .find(|entry| Path::new(&entry.path) == path)
                .map(|entry| format!("Presenter Orbit - {}", entry.name))
                .unwrap_or_else(|| "Presenter Orbit".to_owned());
            let Some(target) = FileDialog::new()
                .add_filter(ext, &[ext])
                .set_file_name(format!("{name}.{ext}"))
                .save_file()
            else {
                return Ok(canceled);
            };
            lock_workspace_io(state)?.require_active(&path)?;
            let report =
                workspace_package::export(&path, &target, &scopes, target.is_file(), progress)
                    .map_err(|e| e.to_string())?;
            Ok(json!({"canceled":false, "report":report}))
        }
        "import" => {
            let Some(file) = document.or_else(|| {
                FileDialog::new()
                    .add_filter("Orbit", &["orbitpackage"])
                    .pick_file()
            }) else {
                return Ok(canceled);
            };
            let folder = workspace_package::open_package(&file)?;
            let scopes = workspace_sync::package_scopes(
                &folder.path().canonicalize().map_err(|e| e.to_string())?,
            )?;
            Ok(json!({"path":file,"scopes":scopes}))
        }
        _ => Err("Invalid package operation.".into()),
    }
}
