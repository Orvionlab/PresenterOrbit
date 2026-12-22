use super::*;
use chrono::{Days, Local, Months, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub folder: PathBuf,
    pub workspaces: Option<Vec<String>>,
    pub scopes: Option<Vec<String>>,
    pub frequency: String,
    pub months: u32,
    pub keep: usize,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            folder: PathBuf::new(),
            workspaces: None,
            scopes: None,
            frequency: "manual".into(),
            months: 1,
            keep: 5,
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Copy {
    workspace: String,
    name: String,
    path: PathBuf,
    stamp: String,
    hash: String,
    full: bool,
    scopes: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Catalog {
    plan: Plan,
    copies: Vec<Copy>,
    error: Option<String>,
}

fn read(app: &Host) -> Result<Catalog, String> {
    let file = settings_path(app)?.with_file_name("backups.json");
    match fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Catalog::default()),
        Err(e) => Err(e.to_string()),
    }
}

fn save(app: &Host, c: &Catalog) -> Result<(), String> {
    write_settings_file(
        &settings_path(app)?.with_file_name("backups.json"),
        &serde_json::to_vec_pretty(c).map_err(|e| e.to_string())?,
    )
}

fn next(plan: &Plan, stamp: &str) -> Result<Option<NaiveDate>, String> {
    let day = chrono::DateTime::parse_from_rfc3339(stamp)
        .map_err(|e| e.to_string())?
        .date_naive();
    let date = match plan.frequency.as_str() {
        "manual" => return Ok(None),
        "daily" => day.checked_add_days(Days::new(1)),
        "weekly" => day.checked_add_days(Days::new(7)),
        "monthly" => day.checked_add_months(Months::new(plan.months)),
        _ => return Err("Invalid backup frequency.".into()),
    };
    Ok(Some(date.ok_or("Invalid backup date.")?))
}

fn entries(app: &Host) -> Result<Vec<workspace_registry::Entry>, String> {
    let mut entries = workspace_registry::parse(&read_settings(app)?["presenterOrbitWorkspaces"])?;
    // Workspaces in the retired JSON format stay registered, but Orbit cannot open or back them up.
    entries.retain(|entry| legacy_workspace_file(Path::new(&entry.path)).is_none());
    Ok(entries)
}

fn validate(
    plan: &Plan,
    entries: &[workspace_registry::Entry],
    saving: bool,
) -> Result<(), String> {
    if !(1..=100).contains(&plan.keep)
        || !(1..=36).contains(&plan.months)
        || !plan.folder.is_absolute()
        || plan
            .scopes
            .as_ref()
            .is_some_and(|s| s.is_empty() || !workspace_sync::valid_scopes(s))
        || plan.workspaces.as_ref().is_some_and(Vec::is_empty)
    {
        return Err("Invalid backup selection.".into());
    }
    next(plan, &Local::now().to_rfc3339())?;
    if saving && plan.frequency == "manual" && !plan.folder.exists() {
        return Ok(());
    }
    if !plan.folder.is_dir() {
        return Err("Backup folder is unavailable.".into());
    }
    let folder = plan.folder.canonicalize().map_err(|e| e.to_string())?;
    for entry in entries {
        if let Some(parent) = Path::new(&entry.path).parent().filter(|p| p.exists()) {
            if folder.starts_with(parent.canonicalize().map_err(|e| e.to_string())?) {
                return Err("Choose a backup folder outside your workspaces.".into());
            }
        }
    }
    Ok(())
}

fn fingerprint(path: &Path) -> Result<String, String> {
    workspace_sync::asset_fingerprint(path).map(|p| p.0)
}

fn prune(c: &mut Catalog, workspace: &str) -> Result<(), String> {
    let mut count = 0;
    for i in (0..c.copies.len()).rev() {
        let item = &c.copies[i];
        if item.workspace != workspace
            || item.path.parent() != Some(c.plan.folder.as_path())
            || item.full != c.plan.scopes.is_none()
        {
            continue;
        }
        if !item.path.try_exists().map_err(|e| e.to_string())? {
            c.copies.remove(i);
            continue;
        }
        count += 1;
        if count <= c.plan.keep {
            continue;
        }
        if !matches!(
            item.path.extension().and_then(|e| e.to_str()),
            Some("orbitpackage" | "orbitworkspace")
        ) || fingerprint(&item.path)? != item.hash
        {
            return Err("An older backup was modified and has been kept.".into());
        }
        fs::remove_file(&item.path).map_err(|e| e.to_string())?;
        c.copies.remove(i);
    }
    Ok(())
}

fn run(app: &Host, c: &mut Catalog, automatic: bool) -> Result<(), String> {
    let entries = entries(app)?;
    let now = Local::now();
    if entries.is_empty() {
        return Err("No registered workspace.".into());
    }
    validate(&c.plan, &entries, false)?;
    let mut changed = false;
    let mut errors = Vec::new();
    for entry in entries {
        if c.plan
            .workspaces
            .as_ref()
            .is_some_and(|paths| !paths.contains(&entry.path))
        {
            continue;
        }
        let full = c.plan.scopes.is_none();
        if automatic {
            if let Some(last) = c.copies.iter().rev().find(|r| {
                r.workspace == entry.path
                    && r.scopes == c.plan.scopes
                    && r.path.parent() == Some(c.plan.folder.as_path())
                    && r.path.is_file()
            }) {
                if next(&c.plan, &last.stamp)?.is_none_or(|date| date > now.date_naive()) {
                    continue;
                }
            }
        }
        changed = true;
        let ext = if full {
            "orbitworkspace"
        } else {
            "orbitpackage"
        };
        let filename = format!(
            "{} - {} - {}.{ext}",
            workspace::safe_name(&entry.name, "Orbit"),
            now.format("%Y-%m-%d %H-%M-%S"),
            uuid::Uuid::new_v4().simple()
        );
        let target = c.plan.folder.join(filename);
        let db = Path::new(&entry.path);
        let result = (|| -> Result<(), String> {
            let _guard = lock_workspace_io(app.state::<AppState>())?;
            match &c.plan.scopes {
                None => workspace_package::backup(db, &target),
                Some(selection) => {
                    workspace_package::export(db, &target, selection, false, &mut |_| {})
                        .map(|_| ())
                }
            }
            .map_err(|e| e.to_string())?;
            drop(_guard);
            let hash = fingerprint(&target)?;
            c.copies.push(Copy {
                workspace: entry.path.clone(),
                name: entry.name.clone(),
                path: target,
                stamp: now.to_rfc3339(),
                hash,
                full,
                scopes: c.plan.scopes.clone(),
            });
            save(app, c)?;
            prune(c, &entry.path)
        })();
        if let Err(e) = result {
            errors.push(format!("{} — {e}", entry.name));
        }
    }
    if !changed {
        return Ok(());
    }
    c.error = (!errors.is_empty()).then(|| errors.join("\n"));
    save(app, c)
}

/// A backup's path without the `.zip` that browsers and cloud storage add when downloading one.
fn without_zip(file: &Path) -> PathBuf {
    if file
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
    {
        file.with_extension("")
    } else {
        file.to_owned()
    }
}

fn restore(app: &Host, files: Vec<(PathBuf, String)>) -> Result<(), String> {
    let state = app.state::<AppState>();
    let root = default_workspaces_folder(app)?;
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let staging = tempfile::tempdir_in(&root).map_err(|e| e.to_string())?;
    let mut prepared = Vec::new();
    for (file, name) in files {
        let id = uuid::Uuid::new_v4();
        let folder = staging.path().join(id.to_string());
        let database = workspace::workspace_path(&folder);
        match without_zip(&file).extension().and_then(|e| e.to_str()) {
            Some("orbitworkspace") => {
                let source = staging.path().join(uuid::Uuid::new_v4().to_string());
                workspace_package::restore(&file, &source).map_err(|e| e.to_string())?;
                workspace::duplicate_workspace(&workspace::workspace_path(&source), &database, id)?;
            }
            Some("orbitpackage") => {
                fs::create_dir(&folder).map_err(|e| e.to_string())?;
                workspace::ensure_workspace_with_id(&database, id)?;
                let package = workspace_package::open_package(&file)?;
                let repo = package.path().canonicalize().map_err(|e| e.to_string())?;
                let scopes = workspace_sync::package_scopes(&repo)?;
                let plan = workspace_sync::preview(&database, &repo, "download", &scopes, true)?;
                workspace_sync::apply(
                    &database,
                    &repo,
                    "download",
                    &scopes,
                    true,
                    plan["token"].as_str().ok_or("Missing restore token.")?,
                )?;
            }
            _ => return Err("Invalid backup file.".into()),
        }
        prepared.push((
            folder,
            root.join(id.to_string()),
            workspace_registry::validate_name(&name)?,
        ));
    }
    let mut published = Vec::new();
    let result = update_orbit_workspace_registry(app, state, |registry, _| {
        for (from, to, name) in &prepared {
            fs::rename(from, to).map_err(|e| e.to_string())?;
            published.push((from, to));
            let path = workspace::workspace_path(to)
                .canonicalize()
                .map_err(|e| e.to_string())?;
            workspace_registry::register(
                registry,
                path.to_str().ok_or("Invalid restore path.")?,
                name,
            );
        }
        Ok(())
    });
    if let Err(error) = result {
        let registered = entries(app)?;
        for (from, to) in published {
            let path = workspace::workspace_path(to)
                .canonicalize()
                .map_err(|e| e.to_string())?;
            if !registered
                .iter()
                .any(|entry| Path::new(&entry.path) == path)
            {
                fs::rename(to, from).map_err(|e| e.to_string())?;
            }
        }
        return Err(error);
    }
    Ok(())
}

pub(super) fn command(app: &Host, args: &[Value]) -> Result<Value, String> {
    let state = app.state::<AppState>();
    let _operation = state
        .backup_operations
        .lock()
        .map_err(|_| "Backup lock failed.")?;
    let mut catalog = read(app)?;
    let Some(action) = args.first().and_then(Value::as_str) else {
        return Err("Missing backup operation.".into());
    };
    match (action, args) {
        ("load", [_]) => {}
        ("folder", [_]) => return Ok(json!(FileDialog::new().pick_folder())),
        ("save" | "now", [_, value]) => {
            let mut plan: Plan =
                serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            let entries = entries(app)?;
            // A chosen workspace may have been removed since; the picker no longer lists it.
            if let Some(paths) = &mut plan.workspaces {
                paths.retain(|path| entries.iter().any(|e| &e.path == path));
            }
            validate(&plan, &entries, true)?;
            catalog.plan = plan;
            catalog.error = None;
            save(app, &catalog)?;
            if action == "now" {
                run(app, &mut catalog, false)?;
            }
        }
        ("restore", [_, selection]) => {
            let selected: Vec<PathBuf> =
                serde_json::from_value(selection.clone()).map_err(|e| e.to_string())?;
            let mut files = Vec::new();
            for item in &catalog.copies {
                if selected.contains(&item.path) {
                    if fingerprint(&item.path)? != item.hash {
                        return Err("Backup checksum mismatch.".into());
                    }
                    files.push((item.path.clone(), item.name.clone()));
                }
            }
            if files.is_empty() || files.len() != selected.len() {
                return Err("Invalid restore selection.".into());
            }
            restore(app, files)?;
        }
        ("import", [_, Value::String(file)]) => {
            let path = PathBuf::from(file);
            if !path.is_absolute()
                || path.extension().and_then(|s| s.to_str()) != Some("orbitworkspace")
                || !path.is_file()
            {
                return Err("Invalid workspace backup.".into());
            }
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or("Invalid file name.")?
                .to_owned();
            restore(app, vec![(path, name)])?;
        }
        ("import", [_]) => {
            let Some(paths) = FileDialog::new()
                .add_filter("Orbit", &["orbitworkspace", "orbitpackage", "zip"])
                .pick_files()
            else {
                return Ok(Value::Null);
            };
            let mut files = Vec::new();
            for path in paths {
                let name = without_zip(&path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or("Invalid file name.")?
                    .to_owned();
                files.push((path, name));
            }
            restore(app, files)?;
        }
        _ => return Err("Invalid backup operation.".into()),
    }
    Ok(
        json!({"plan":catalog.plan,"copies":catalog.copies,"error":catalog.error,"entries":entries(app)?}),
    )
}

pub(super) fn start(app: &Host) -> std::io::Result<()> {
    let app = app.downgrade();
    std::thread::Builder::new()
        .name("orbit-backups".into())
        .spawn(move || {
            while let Some(app) = app.upgrade() {
                let state = app.state::<AppState>();
                if state.ndi_ticker_stop.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(_guard) = state.backup_operations.try_lock() {
                    match read(&app) {
                        Ok(mut catalog) if catalog.plan.frequency != "manual" => {
                            if let Err(error) = run(&app, &mut catalog, true) {
                                catalog.error = Some(error);
                                if let Err(e) = save(&app, &catalog) {
                                    eprintln!("Backup: {e}");
                                }
                            }
                        }
                        Err(e) => eprintln!("Backup: {e}"),
                        _ => {}
                    }
                }
                drop(app);
                std::thread::sleep(std::time::Duration::from_secs(300));
            }
        })?;
    Ok(())
}
