//! The ProPresenter import dialogs: choose what to import from the scanned folder, then read the result.
//! The host reports diagnostics as flat `location: message` lines; `group_diagnostics` folds them by reason.

use std::collections::BTreeSet;

use gpui::{
    div, prelude::*, px, AnyElement, AnyWindowHandle, App, AppContext, Context, Entity, Global,
    Window,
};
use orbit_ui::controls::{
    ActionButton, BusyDialog, ButtonVariant, CheckboxField, Dialog, Disclosure, EmptyState,
    IconButton, SegmentedControl, SegmentedOption,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::ui::{muted, path_for_display, subheading};
use super::view::SettingsView;

/// Categories besides libraries, in the order the dialogs list them. The keys are the host's.
pub const CATEGORIES: [&str; 12] = [
    "playlists",
    "media",
    "themes",
    "stageLayouts",
    "props",
    "masks",
    "macros",
    "messages",
    "groups",
    "timers",
    "presets",
    "settings",
];

/// Lines shown per group before "and N more".
const LOCATION_LIMIT: usize = 100;

type Toggle = Box<dyn Fn(bool, &mut SettingsView, &mut Context<SettingsView>)>;

pub struct Item {
    pub id: String,
    pub name: String,
    pub checked: bool,
}

/// A library or category. Without `items` (settings) it is all or nothing and `count` is shown.
pub struct Choice {
    pub key: String,
    pub count: usize,
    pub checked: bool,
    pub items: Vec<Item>,
    pub open: bool,
}

impl Choice {
    pub fn selected(&self) -> usize {
        if self.items.is_empty() {
            return usize::from(self.checked) * self.count;
        }
        self.items.iter().filter(|item| item.checked).count()
    }

    pub fn is_checked(&self) -> bool {
        if self.items.is_empty() {
            self.checked
        } else {
            self.selected() > 0
        }
    }

    pub fn is_mixed(&self) -> bool {
        !self.items.is_empty() && (1..self.items.len()).contains(&self.selected())
    }

    pub fn set_all(&mut self, checked: bool) {
        self.checked = checked;
        for item in &mut self.items {
            item.checked = checked;
        }
    }
}

fn items_from(list: &Value) -> Vec<Item> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Item {
                id: item["id"].as_str()?.to_string(),
                name: item["name"].as_str()?.to_string(),
                checked: true,
            })
        })
        .collect()
}

#[derive(serde::Deserialize)]
pub(super) struct WorkspaceEntry {
    pub title: String,
    pub path: String,
}

pub(super) enum ProImport {
    Scanning,
    /// The local workspaces, or why they could not be listed.
    ChooseWorkspace(Result<Vec<WorkspaceEntry>, String>),
    Select {
        path: String,
        libraries: Vec<Choice>,
        categories: Vec<Choice>,
        /// Collection names in the ProPresenter workspace, from the scan.
        collections: Value,
    },
    Conflicts(Conflicts),
    Importing,
    /// The review or the export to ProPresenter, which share the progress of the import.
    Exporting,
    ExportReview(ExportReview),
    Exported {
        path: String,
        missing: u64,
    },
}

/// What the export would lose, shown before it starts.
pub(super) struct ExportReview {
    pub revision: Value,
    pub losses: Value,
    pub groups: Vec<Group>,
    pub open: BTreeSet<usize>,
    /// The new folder inside ProPresenter's own folder; absent when ProPresenter is not installed.
    pub folder: Option<String>,
    pub in_pro_presenter: bool,
}

impl ExportReview {
    pub fn parse(mut review: Value) -> Result<Self, String> {
        let losses = review["losses"].take();
        let lines = losses
            .as_array()
            .ok_or("The export review has no losses list.")?
            .iter()
            .map(|line| line.as_str().ok_or("An export loss is not text."))
            .collect::<Result<Vec<_>, _>>()?;
        let folder = review["folder"].as_str().map(str::to_string);
        Ok(Self {
            groups: group_diagnostics(&lines, ""),
            revision: review["revision"].take(),
            open: BTreeSet::new(),
            in_pro_presenter: folder.is_some(),
            folder,
            losses,
        })
    }
}

/// One disclosure per group; `toggle` receives the group and whether it opens.
fn group_list(
    groups: &[Group],
    open: &BTreeSet<usize>,
    toggle: impl Fn(usize, bool, &mut App) + Clone + 'static,
    cx: &App,
) -> gpui::Div {
    let t = *cx.global::<Translator>();
    let theme = *cx.theme();
    let column = || {
        div()
            .flex()
            .flex_col()
            .gap(theme.metrics.space_sm)
            .min_w_0()
    };
    let mut details = column();
    for (index, group) in groups.iter().enumerate() {
        let open = open.contains(&index);
        let toggle = toggle.clone();
        let mut disclosure = Disclosure::new(
            format!("pro-import-group-{index}"),
            t.format(
                "settings.import.result.group",
                &[
                    ("reason", &group.reason),
                    ("count", &group.locations.len().to_string()),
                ],
            ),
            open,
        )
        .on_toggle(move |open, _, cx| toggle(index, open, cx));
        if open {
            let mut lines = column().pl(theme.metrics.space_lg);
            for location in group.locations.iter().take(LOCATION_LIMIT) {
                lines = lines.child(
                    div()
                        .text_size(theme.metrics.font_sm)
                        .text_color(theme.colors.text_muted)
                        .child(location.clone()),
                );
            }
            if group.locations.len() > LOCATION_LIMIT {
                lines = lines.child(div().text_size(theme.metrics.font_sm).child(t.format(
                    "settings.import.result.more",
                    &[(
                        "count",
                        &(group.locations.len() - LOCATION_LIMIT).to_string(),
                    )],
                )));
            }
            disclosure = disclosure.child(lines);
        }
        details = details.child(disclosure);
    }
    details
}

/// An imported collection whose name the workspace already has.
pub struct Conflict {
    pub list: &'static str,
    /// The library of a presentation conflict.
    pub library: Option<String>,
    pub name: String,
}

pub struct Conflicts {
    pub path: String,
    pub selection: Value,
    pub queue: Vec<Conflict>,
    pub index: usize,
    pub apply_all: bool,
    /// Choices that apply to every later conflict of their list.
    pub all: Vec<(&'static str, &'static str)>,
    pub answers: Value,
}

impl Conflicts {
    pub fn new(path: String, selection: Value, queue: Vec<Conflict>) -> Self {
        let mut conflicts = Self {
            path,
            selection,
            queue,
            index: 0,
            apply_all: false,
            all: Vec::new(),
            answers: json!({}),
        };
        conflicts.settle();
        conflicts
    }

    pub fn current(&self) -> Option<&Conflict> {
        self.queue.get(self.index)
    }

    pub fn choices(list: &str) -> [&'static str; 3] {
        match list {
            "presentations" => ["useExisting", "keepBoth", "replace"],
            "playlists" => ["skip", "rename", "replace"],
            _ => ["skip", "rename", "merge"],
        }
    }

    pub fn answer(&mut self, choice: &'static str) {
        let Some(conflict) = self.current() else {
            return;
        };
        if self.apply_all {
            self.all.push((conflict.list, choice));
        }
        self.record(self.index, choice);
        self.index += 1;
        self.apply_all = false;
        self.settle();
    }

    /// The host's selection with the choices made.
    pub fn selection(&self) -> Value {
        let mut selection = self.selection.clone();
        selection["conflicts"] = self.answers.clone();
        selection
    }

    fn record(&mut self, index: usize, choice: &str) {
        let conflict = &self.queue[index];
        let mut answers = &mut self.answers[conflict.list];
        if let Some(library) = &conflict.library {
            answers = &mut answers[library.as_str()];
        }
        answers[conflict.name.as_str()] = json!(choice);
    }

    /// Moves past conflicts that need no question: presentations of libraries that are not
    /// merged, and conflicts an earlier choice applies to.
    fn settle(&mut self) {
        while let Some(conflict) = self.current() {
            let library_merged = conflict
                .library
                .as_ref()
                .is_none_or(|library| self.answers["libraries"][library.as_str()] == "merge");
            if !library_merged {
                self.index += 1;
                continue;
            }
            let Some((_, choice)) = self.all.iter().find(|(list, _)| *list == conflict.list) else {
                return;
            };
            self.record(self.index, choice);
            self.index += 1;
        }
    }
}

/// Conflicts in question order: libraries, presentations of those libraries, then macro, prop
/// and theme collections and top-level playlists. Names are compared without case.
pub fn conflicts(
    workspace: &impl orbit_host::WorkspaceRead,
    libraries: &[Choice],
    categories: &[Choice],
    collections: &Value,
) -> Vec<Conflict> {
    let key = |name: &str| name.trim().to_lowercase();
    let titles = |values: &mut dyn Iterator<Item = &Value>| {
        values
            .filter_map(|value| value["title"].as_str().map(key))
            .collect::<BTreeSet<_>>()
    };
    let list = |name: &str| workspace[name].as_array().into_iter().flatten();
    let mut queue = Vec::new();
    let mut presentations = Vec::new();
    for library in libraries.iter().filter(|library| library.is_checked()) {
        let Some(existing) = list("libraries")
            .find(|existing| existing["title"].as_str().map(key) == Some(key(&library.key)))
        else {
            continue;
        };
        queue.push(Conflict {
            list: "libraries",
            library: None,
            name: library.key.clone(),
        });
        let ids = existing["itemIds"].as_array().into_iter().flatten();
        let taken = titles(&mut ids.filter_map(|id| workspace.presentation(id)));
        for item in library.items.iter().filter(|item| item.checked) {
            if taken.contains(&key(&item.name)) {
                presentations.push(Conflict {
                    list: "presentations",
                    library: Some(library.key.clone()),
                    name: item.name.clone(),
                });
            }
        }
    }
    queue.extend(presentations);
    let wanted = |category: &str| {
        categories
            .iter()
            .any(|choice| choice.key == category && choice.is_checked())
    };
    let top_level = |playlist: &&Value| playlist["parentId"].as_str().is_none_or(str::is_empty);
    let prop_folders = workspace["propFolders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .chain(list("props").filter_map(|prop| prop["folder"].as_str()))
        .map(key)
        .collect::<BTreeSet<_>>();
    for (list_name, category, taken) in [
        (
            "macroCollections",
            "macros",
            titles(&mut list("macroCollections")),
        ),
        ("propFolders", "props", prop_folders),
        (
            "themes",
            "themes",
            titles(&mut orbit_host::authoring::reusable_themes(
                &workspace["themes"],
            )),
        ),
        (
            "playlists",
            "playlists",
            titles(&mut list("playlist").filter(top_level)),
        ),
    ] {
        if !wanted(category) {
            continue;
        }
        for name in collections[list_name]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if taken.contains(&key(name)) {
                queue.push(Conflict {
                    list: list_name,
                    library: None,
                    name: name.to_string(),
                });
            }
        }
    }
    queue
}

pub struct Report {
    pub counts: Vec<(&'static str, usize)>,
    pub presentations: usize,
    pub source_versions: String,
    pub sqlite_workspace: bool,
    pub groups: Vec<Group>,
    /// Referenced files that are not on this computer, as the ProPresenter files name them.
    pub missing: Vec<String>,
    pub partial: usize,
    pub skipped: u64,
    pub open: BTreeSet<usize>,
}

#[derive(Debug, PartialEq)]
pub struct Group {
    pub reason: String,
    pub locations: Vec<String>,
}

/// The selection the host validates: checked libraries and categories, and the checked ids of
/// every list that has an unchecked item.
pub fn selection(libraries: &[Choice], categories: &[Choice]) -> Value {
    let checked = |choices: &[Choice]| {
        choices
            .iter()
            .filter(|choice| choice.is_checked())
            .map(|choice| json!(choice.key))
            .collect::<Vec<_>>()
    };
    let ids = |choices: &[&Choice]| {
        choices
            .iter()
            .flat_map(|choice| &choice.items)
            .filter(|item| item.checked)
            .map(|item| json!(item.id))
            .collect::<Vec<_>>()
    };
    let narrowed = |choice: &Choice| choice.is_mixed();
    let mut items = serde_json::Map::new();
    if libraries.iter().any(narrowed) {
        let chosen = libraries.iter().filter(|library| library.is_checked());
        items.insert(
            "presentations".into(),
            json!(ids(&chosen.collect::<Vec<_>>())),
        );
    }
    for category in categories.iter().filter(|category| narrowed(category)) {
        items.insert(category.key.clone(), json!(ids(&[category])));
    }
    json!({ "libraries": checked(libraries), "categories": checked(categories), "items": items })
}

pub fn choices_from_inventory(inventory: &Value) -> (Vec<Choice>, Vec<Choice>) {
    let libraries = inventory["libraries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|library| {
            let items = items_from(&library["presentations"]);
            Some(Choice {
                key: library["title"].as_str()?.to_string(),
                count: items.len(),
                checked: true,
                items,
                open: false,
            })
        })
        .collect();
    let categories = CATEGORIES
        .iter()
        .filter_map(|key| {
            let count = inventory["counts"][key].as_u64()? as usize;
            (count > 0).then(|| {
                let items = items_from(&inventory["items"][key]);
                Choice {
                    key: key.to_string(),
                    count,
                    checked: true,
                    items,
                    open: false,
                }
            })
        })
        .collect();
    (libraries, categories)
}

/// Folds `location: message` diagnostics by reason. A `ProPresenter content [..]` line holds one reason per
/// list entry; quoted names and file URLs are replaced so that equal problems share a group.
pub fn group_diagnostics(warnings: &[&str], root: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for warning in warnings {
        let (location, message) = warning.split_once(": ").unwrap_or(("", warning));
        let location = display_location(location, root);
        for reason in reasons(message) {
            match groups.iter_mut().find(|group| group.reason == reason) {
                Some(group) => group.locations.push(location.clone()),
                None => groups.push(Group {
                    reason,
                    locations: vec![location.clone()],
                }),
            }
        }
    }
    groups.sort_by_key(|group| std::cmp::Reverse(group.locations.len()));
    groups
}

fn reasons(message: &str) -> Vec<String> {
    let listed = message
        .strip_prefix("ProPresenter content ")
        .and_then(|rest| rest.strip_suffix(" was not imported"))
        .and_then(|list| serde_json::from_str::<Vec<String>>(list).ok());
    match listed {
        Some(list) if !list.is_empty() => list,
        _ => vec![generalize(message)],
    }
}

fn generalize(message: &str) -> String {
    if let Some((head, tail)) = message.rsplit_once(": ") {
        let bytes = tail.as_bytes();
        if tail.starts_with(r"\\") || (bytes.len() > 2 && bytes[1] == b':' && bytes[2] == b'\\') {
            return format!("{head}: …");
        }
    }
    let mut out = String::new();
    let mut quoted = false;
    for part in message.split('"') {
        if quoted {
            out.push('…');
        } else {
            out.push_str(part);
        }
        quoted = !quoted;
    }
    out.split(' ')
        .map(|word| {
            if word.starts_with("file://") {
                "…"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The path relative to the ProPresenter folder, without the verbatim prefix, using `/`.
fn display_location(location: &str, root: &str) -> String {
    let location = path_for_display(location).replace('\\', "/");
    let root = path_for_display(root).replace('\\', "/");
    let root = root.trim_end_matches('/');
    match location.get(..root.len()) {
        Some(head) if !root.is_empty() && head.eq_ignore_ascii_case(root) => {
            location[root.len()..].trim_start_matches('/').to_string()
        }
        _ => location,
    }
}

/// Files or records that lost something: the owner of a location is what precedes its `/slides` part.
fn partly_imported(groups: &[Group]) -> usize {
    groups
        .iter()
        .flat_map(|group| &group.locations)
        .map(|location| location.split("/slides").next().unwrap_or(location))
        .collect::<BTreeSet<_>>()
        .len()
}

/// The file referenced by a missing-media diagnostic from a layer or a playlist.
fn missing_file(warning: &str) -> Option<&str> {
    let (_, message) = warning.split_once(": ")?;
    let rest = message
        .strip_prefix("media ")
        .or_else(|| message.strip_prefix("Media "))?;
    if let Some((reference, _)) = rest.split_once(" is unavailable on this system") {
        return Some(reference);
    }
    let (reference, location) =
        rest.split_once(" is unavailable; its playlist entry was retained")?;
    Some(
        location
            .strip_prefix(" (")
            .and_then(|path| path.strip_suffix(')'))
            .unwrap_or(reference),
    )
}

pub fn report_from(workspace: &Value) -> Report {
    let (missing, warnings): (Vec<&str>, Vec<&str>) = workspace["importWarnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .partition(|warning| missing_file(warning).is_some());
    let mut files = Vec::new();
    for reference in missing.into_iter().filter_map(missing_file) {
        let file = path_for_display(reference);
        if !files.contains(&file) {
            files.push(file);
        }
    }
    let groups = group_diagnostics(&warnings, workspace["importedFrom"].as_str().unwrap_or(""));
    // The workspace also holds what it had before; the host counts what this import added.
    let len = |key: &str| {
        workspace["stats"]["imported"][key]
            .as_u64()
            .map_or(0, |count| count as usize)
    };
    let counts = [
        ("libraries", len("libraries")),
        ("playlists", len("playlist")),
        ("media", len("media")),
        (
            "themes",
            workspace["stats"]["importedThemeCount"]
                .as_u64()
                .unwrap_or(0) as usize,
        ),
        (
            "stageLayouts",
            workspace["stats"]["importedStageLayoutCount"]
                .as_u64()
                .unwrap_or(0) as usize,
        ),
        ("props", len("props")),
        (
            "masks",
            workspace["stats"]["importedMaskCount"]
                .as_u64()
                .unwrap_or(0) as usize,
        ),
        ("macros", len("macros")),
        ("messages", len("messages")),
        ("groups", len("groups")),
        ("timers", len("countdownTimers")),
        (
            "presets",
            len("mediaEffectPresets") + len("transitionPresets"),
        ),
        (
            "settings",
            len("triggerBindings")
                + len("communicationDevices")
                + len("clearGroups")
                + workspace["stats"]["importedGlobalLabelCount"]
                    .as_u64()
                    .unwrap_or(0) as usize,
        ),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .collect();
    Report {
        counts,
        presentations: len("library"),
        source_versions: workspace["stats"]["proPresenterVersions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        sqlite_workspace: workspace["stats"]["proPresenterStorage"] == "sqlite-v1",
        missing: files,
        partial: partly_imported(&groups),
        skipped: workspace["stats"]["skippedFileCount"].as_u64().unwrap_or(0),
        groups,
        open: BTreeSet::new(),
    }
}

impl ProImport {
    fn choices_mut(&mut self, library: bool, index: usize) -> Option<&mut Choice> {
        match self {
            ProImport::Select {
                libraries,
                categories,
                ..
            } => if library { libraries } else { categories }.get_mut(index),
            _ => None,
        }
    }
}

impl SettingsView {
    pub(super) fn pro_import_dialog(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let weak = cx.weak_entity();
        let close = {
            let weak = weak.clone();
            move |_, _: &mut Window, cx: &mut gpui::App| {
                weak.update(cx, |view, cx| {
                    view.services.pro_import = None;
                    cx.notify();
                })
                .ok();
            }
        };
        let max_height = window.viewport_size().height * 0.6;
        let scroll =
            |id: &'static str, body: gpui::Div| body.id(id).max_h(max_height).overflow_y_scroll();
        let column = || {
            div()
                .flex()
                .flex_col()
                .gap(theme.metrics.space_sm)
                .min_w_0()
        };
        match self.services.pro_import.as_ref()? {
            ProImport::Scanning => Some(
                BusyDialog::new("pro-import-scanning", t.t("status.import.scanning"))
                    .into_any_element(),
            ),
            ProImport::ChooseWorkspace(workspaces) => {
                let mut body = column();
                let (workspaces, empty) = match workspaces {
                    Ok(workspaces) => (
                        workspaces.as_slice(),
                        t.t("settings.import.workspaces.empty"),
                    ),
                    Err(error) => (
                        &[][..],
                        t.format("status.import.failed", &[("error", error)]),
                    ),
                };
                if workspaces.is_empty() {
                    body = body.child(EmptyState::new(empty));
                }
                for (index, workspace) in workspaces.iter().enumerate() {
                    let path = workspace.path.clone();
                    let title = if workspaces
                        .iter()
                        .filter(|entry| entry.title == workspace.title)
                        .count()
                        > 1
                    {
                        format!("{} ({})", workspace.title, path_for_display(&path))
                    } else {
                        workspace.title.clone()
                    };
                    body = body.child(
                        ActionButton::new(format!("pro-import-workspace-{index}"), title)
                            .variant(ButtonVariant::Secondary)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.scan_pro_import(Some(&path), cx);
                            })),
                    );
                }
                Some(
                    Dialog::new(
                        "pro-import-workspaces",
                        t.t("settings.import.workspaces.title"),
                        t.t("common.close"),
                        close,
                    )
                    .close_on_enter(false)
                    .child(scroll("pro-import-workspaces-scroll", body))
                    .child(
                        column()
                            .mt(theme.metrics.space_md)
                            .pt(theme.metrics.space_md)
                            .border_t_1()
                            .border_color(theme.colors.border)
                            .child(
                                ActionButton::new(
                                    "import-legacy-pro-presenter",
                                    t.t("settings.import.importLegacyProPresenter"),
                                )
                                .variant(ButtonVariant::Secondary)
                                .on_click(
                                    cx.listener(|view, _, _, cx| view.scan_pro_import(None, cx)),
                                ),
                            ),
                    )
                    .into_any_element(),
                )
            }
            ProImport::Conflicts(conflicts) => {
                let conflict = conflicts.current()?;
                let list = conflict.list;
                let message = t.format(
                    &format!("settings.import.conflict.message.{list}"),
                    &[
                        ("name", &conflict.name),
                        ("library", conflict.library.as_deref().unwrap_or_default()),
                    ],
                );
                let apply_all = CheckboxField::new(
                    "pro-import-conflict-apply-all",
                    t.t(&format!("settings.import.conflict.applyToAll.{list}")),
                    conflicts.apply_all,
                )
                .on_change({
                    let weak = weak.clone();
                    move |checked, _, cx| {
                        weak.update(cx, |view, cx| {
                            if let Some(ProImport::Conflicts(conflicts)) =
                                &mut view.services.pro_import
                            {
                                conflicts.apply_all = checked;
                            }
                            cx.notify();
                        })
                        .ok();
                    }
                });
                let mut dialog = Dialog::new(
                    "pro-import-conflict",
                    t.t(&format!("settings.import.conflict.title.{list}")),
                    t.t("common.close"),
                    close,
                )
                .width(px(520.))
                .close_on_backdrop(false)
                .close_on_enter(false)
                .child(
                    column()
                        .gap(theme.metrics.space_md)
                        .child(div().child(message))
                        .child(div().self_start().child(apply_all)),
                )
                .footer(
                    ActionButton::new("pro-import-conflict-cancel", t.t("common.cancel"))
                        .variant(ButtonVariant::Secondary)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.services.pro_import = None;
                            cx.notify();
                        })),
                );
                for choice in Conflicts::choices(list) {
                    let variant = if choice == "replace" {
                        ButtonVariant::Danger
                    } else {
                        ButtonVariant::Secondary
                    };
                    dialog = dialog.footer(
                        ActionButton::new(
                            format!("pro-import-conflict-{choice}"),
                            t.t(&format!("settings.import.conflict.choice.{choice}")),
                        )
                        .variant(variant)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.answer_pro_conflict(choice, cx);
                        })),
                    );
                }
                Some(dialog.into_any_element())
            }
            ProImport::Importing => {
                // One bar for the whole import: reading presentations fills the first 40%, stickers and
                // slide media 10% each, and the uncounted save eases toward the end until the workspace is loaded.
                let (message, fraction) = match &self.runtime.status.read(cx).import_progress {
                    Some(progress) if progress.phase == "saving" => {
                        window.request_animation_frame();
                        let seconds = progress.since.elapsed().as_secs_f32();
                        let eased = 0.6 + 0.38 * (1. - (-seconds / 4.).exp());
                        (t.t("status.import.progress.saving"), eased)
                    }
                    Some(progress) if progress.total > 0 => {
                        let (done, total) = (progress.done.to_string(), progress.total.to_string());
                        let values = [("done", done.as_str()), ("total", total.as_str())];
                        let part = progress.done as f32 / progress.total as f32;
                        let (key, start, width) = match progress.phase.as_str() {
                            "stickers" => ("status.import.progress.stickers", 0.4, 0.1),
                            "media" => ("status.import.progress.media", 0.5, 0.1),
                            _ => ("status.import.progress.presentations", 0., 0.4),
                        };
                        (t.format(key, &values), start + width * part)
                    }
                    _ => (t.t("status.import.reading"), 0.),
                };
                Some(
                    BusyDialog::new("pro-import-busy", message)
                        .progress(Some(fraction))
                        .into_any_element(),
                )
            }
            ProImport::ExportReview(review) => {
                let mut target = column().child(subheading(t.t("settings.export.target"), cx));
                if review.folder.is_some() {
                    let weak = weak.clone();
                    target = target.child(
                        div().flex().child(
                            SegmentedControl::new(
                                "pro-export-target",
                                t.t("settings.export.target"),
                                vec![
                                    SegmentedOption::text(
                                        true,
                                        t.t("settings.export.target.proPresenter"),
                                    ),
                                    SegmentedOption::text(
                                        false,
                                        t.t("settings.export.target.choose"),
                                    ),
                                ],
                                review.in_pro_presenter,
                            )
                            .on_change(move |value, _, cx| {
                                weak.update(cx, |view, cx| {
                                    if let Some(ProImport::ExportReview(review)) =
                                        &mut view.services.pro_import
                                    {
                                        review.in_pro_presenter = value;
                                    }
                                    cx.notify();
                                })
                                .ok();
                            }),
                        ),
                    );
                }
                target = target.child(muted(
                    match &review.folder {
                        Some(folder) if review.in_pro_presenter => path_for_display(folder),
                        _ => t.t("settings.export.target.chooseHelp"),
                    },
                    cx,
                ));
                let mut body = column().gap(theme.metrics.space_md).child(target);
                if review.groups.is_empty() {
                    body = body.child(div().child(t.t("settings.export.clean")));
                } else {
                    body = body
                        .child(subheading(t.t("settings.export.losses"), cx))
                        .child(group_list(
                            &review.groups,
                            &review.open,
                            move |index, open, cx| {
                                weak.update(cx, |view, cx| {
                                    if let Some(ProImport::ExportReview(review)) =
                                        &mut view.services.pro_import
                                    {
                                        if open {
                                            review.open.insert(index);
                                        } else {
                                            review.open.remove(&index);
                                        }
                                    }
                                    cx.notify();
                                })
                                .ok();
                            },
                            cx,
                        ));
                }
                Some(
                    Dialog::new(
                        "pro-export-review",
                        t.t("settings.export.title"),
                        t.t("common.close"),
                        close,
                    )
                    .width(px(640.))
                    .close_on_backdrop(false)
                    .close_on_enter(false)
                    .child(scroll("pro-export-review-scroll", body))
                    .footer(
                        ActionButton::new("pro-export-cancel", t.t("common.cancel"))
                            .variant(ButtonVariant::Secondary)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.services.pro_import = None;
                                cx.notify();
                            })),
                    )
                    .footer(
                        ActionButton::new("pro-export-run", t.t("settings.export.confirm"))
                            .on_click(cx.listener(|view, _, _, cx| view.run_pro_export(cx))),
                    )
                    .into_any_element(),
                )
            }
            ProImport::Exported { path, missing } => {
                let mut body = column().child(div().child(t.format(
                    "presentationExport.saved",
                    &[("path", &path_for_display(path))],
                )));
                if *missing > 0 {
                    body = body.child(div().child(t.format(
                        "settings.import.exportMissing",
                        &[("count", &missing.to_string())],
                    )));
                }
                let path = path.clone();
                Some(
                    Dialog::new(
                        "pro-export-result",
                        t.t("settings.export.title"),
                        t.t("common.close"),
                        close,
                    )
                    .width(px(520.))
                    .child(body.child(muted(t.t("settings.export.nextStep"), cx)))
                    .footer(
                        ActionButton::new("pro-export-reveal", t.t("settings.export.reveal"))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.host_call(
                                    "showItemInFolder",
                                    vec![json!(path)],
                                    cx,
                                    |view, result, cx| {
                                        if let Err(error) = result {
                                            view.fail(error, cx);
                                        }
                                    },
                                );
                            })),
                    )
                    .into_any_element(),
                )
            }
            ProImport::Exporting => {
                // The review fills the first 30%, the presentations run to 80%, and the uncounted media
                // and settings ease toward the end.
                let (message, fraction) = match &self.runtime.status.read(cx).import_progress {
                    Some(progress) if progress.phase == "exportMedia" => {
                        window.request_animation_frame();
                        let seconds = progress.since.elapsed().as_secs_f32();
                        let eased = 0.8 + 0.18 * (1. - (-seconds / 4.).exp());
                        (t.t("status.export.progress.media"), eased)
                    }
                    Some(progress) if progress.total > 0 => {
                        let (done, total) = (progress.done.to_string(), progress.total.to_string());
                        let values = [("done", done.as_str()), ("total", total.as_str())];
                        let part = progress.done as f32 / progress.total as f32;
                        if progress.phase == "exportReview" {
                            (
                                t.format("status.export.progress.review", &values),
                                0.3 * part,
                            )
                        } else {
                            (
                                t.format("status.export.progress.presentations", &values),
                                0.3 + 0.5 * part,
                            )
                        }
                    }
                    _ => (t.t("settings.import.exporting"), 0.),
                };
                Some(
                    BusyDialog::new("pro-export-busy", message)
                        .progress(Some(fraction))
                        .into_any_element(),
                )
            }
            ProImport::Select {
                path,
                libraries,
                categories,
                ..
            } => {
                let row = |id: String, label: String, choice: &Choice, on: Toggle, open: Toggle| {
                    let (weak, open_weak) = (weak.clone(), weak.clone());
                    let count = if choice.items.is_empty() {
                        choice.count.to_string()
                    } else {
                        format!("{}/{}", choice.selected(), choice.items.len())
                    };
                    let chevron = if choice.items.is_empty() {
                        div().size(theme.metrics.control_height_compact).flex_none()
                    } else {
                        let label = t.t(if choice.open {
                            "settings.import.select.collapse"
                        } else {
                            "settings.import.select.expand"
                        });
                        let opened = !choice.open;
                        div().flex_none().child(
                            IconButton::new(
                                format!("{id}-open"),
                                if choice.open {
                                    "chevron-down"
                                } else {
                                    "chevron-right"
                                },
                                label,
                            )
                            .on_click(move |_, _, cx| {
                                let _ = open_weak.update(cx, |view, cx| open(opened, view, cx));
                            }),
                        )
                    };
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(theme.metrics.space_md)
                        .child(
                            div().flex().items_center().min_w_0().child(chevron).child(
                                CheckboxField::new(
                                    id,
                                    label,
                                    choice.is_checked() && !choice.is_mixed(),
                                )
                                .mixed(choice.is_mixed())
                                .on_change(move |value, _, cx| {
                                    let _ = weak.update(cx, |view, cx| on(value, view, cx));
                                }),
                            ),
                        )
                        .child(
                            div()
                                .text_size(theme.metrics.font_sm)
                                .text_color(theme.colors.text_muted)
                                .child(count),
                        )
                };
                let item_list = |kind: &'static str, index: usize, choice: &Choice| {
                    let mut items = column().gap(px(0.));
                    for (position, item) in choice.items.iter().enumerate() {
                        let weak = weak.clone();
                        items = items.child(
                            CheckboxField::new(
                                format!("pro-import-{kind}-{index}-item-{position}"),
                                item.name.clone(),
                                item.checked,
                            )
                            .label_style(theme.metrics.font_sm, gpui::FontWeight::NORMAL)
                            .on_change(move |value, _, cx| {
                                let _ = weak.update(cx, |view, cx| {
                                    if let Some(choice) =
                                        view.services.pro_import.as_mut().and_then(|import| {
                                            import.choices_mut(kind == "library", index)
                                        })
                                    {
                                        choice.items[position].checked = value;
                                    }
                                    cx.notify();
                                });
                            }),
                        );
                    }
                    div()
                        .id(format!("pro-import-{kind}-{index}-items"))
                        .pl(theme.metrics.control_height_compact + theme.metrics.space_md)
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .child(items)
                };
                let group =
                    |kind: &'static str, index: usize, choice: &Choice, label: String| {
                        let toggle =
                            move |check: bool,
                                  view: &mut SettingsView,
                                  cx: &mut Context<SettingsView>| {
                                if let Some(choice) =
                                    view.services.pro_import.as_mut().and_then(|import| {
                                        import.choices_mut(kind == "library", index)
                                    })
                                {
                                    choice.set_all(check);
                                }
                                cx.notify();
                            };
                        let open =
                            move |open: bool,
                                  view: &mut SettingsView,
                                  cx: &mut Context<SettingsView>| {
                                if let Some(choice) =
                                    view.services.pro_import.as_mut().and_then(|import| {
                                        import.choices_mut(kind == "library", index)
                                    })
                                {
                                    choice.open = open;
                                }
                                cx.notify();
                            };
                        column()
                            .gap(px(0.))
                            .child(row(
                                format!("pro-import-{kind}-{index}"),
                                label,
                                choice,
                                Box::new(toggle),
                                Box::new(open),
                            ))
                            .when(choice.open, |group| {
                                group.child(item_list(kind, index, choice))
                            })
                    };
                let toggle = |select: bool, on: &'static str| {
                    let label = t.t(on);
                    ActionButton::new(format!("pro-import-all-{select}"), label)
                        .variant(ButtonVariant::Secondary)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(ProImport::Select {
                                libraries,
                                categories,
                                ..
                            }) = view.services.pro_import.as_mut()
                            {
                                for choice in libraries.iter_mut().chain(categories.iter_mut()) {
                                    choice.set_all(select);
                                }
                            }
                            cx.notify();
                        }))
                };
                let mut body = column().child(
                    div()
                        .text_size(theme.metrics.font_sm)
                        .text_color(theme.colors.text_muted)
                        .child(t.format(
                            "settings.import.select.source",
                            &[("path", &path_for_display(path))],
                        )),
                );
                let mut list = column().child(subheading(t.t("settings.import.libraries"), cx));
                for (index, library) in libraries.iter().enumerate() {
                    list = list.child(group("library", index, library, library.key.clone()));
                }
                body = body.child(list);
                let mut others =
                    column().child(subheading(t.t("settings.import.select.other"), cx));
                for (index, category) in categories.iter().enumerate() {
                    others = others.child(group(
                        "category",
                        index,
                        category,
                        t.t(&format!("settings.import.category.{}", category.key)),
                    ));
                }
                if !categories.is_empty() {
                    body = body.child(others);
                }
                let any = libraries.iter().chain(categories).any(Choice::is_checked);
                Some(
                    Dialog::new(
                        "pro-import-select",
                        t.t("settings.import.select.title"),
                        t.t("common.close"),
                        close,
                    )
                    .width(px(520.))
                    .close_on_backdrop(false)
                    .child(scroll("pro-import-select-scroll", body))
                    .footer(toggle(true, "settings.import.select.all"))
                    .footer(toggle(false, "settings.import.select.none"))
                    .footer(
                        ActionButton::new("pro-import-cancel", t.t("common.cancel"))
                            .variant(ButtonVariant::Secondary)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.services.pro_import = None;
                                cx.notify();
                            })),
                    )
                    .footer(
                        ActionButton::new("pro-import-run", t.t("settings.import.select.confirm"))
                            .disabled(!any)
                            .on_click(cx.listener(|view, _, _, cx| view.start_pro_import(cx))),
                    )
                    .into_any_element(),
                )
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct ImportReport(Option<Report>);

struct ReportWindow {
    view: Entity<ImportReport>,
    window: AnyWindowHandle,
}

impl Global for ReportWindow {}

impl ImportReport {
    pub fn install(window: AnyWindowHandle, cx: &mut App) -> Entity<Self> {
        let view = cx.new(|_| Self::default());
        cx.set_global(ReportWindow {
            view: view.clone(),
            window,
        });
        view
    }

    pub(super) fn show(report: Report, cx: &mut App) {
        let target = cx.global::<ReportWindow>();
        let (view, window) = (target.view.clone(), target.window);
        view.update(cx, |view, cx| {
            view.0 = Some(report);
            cx.notify();
        });
        if let Err(error) = window.update(cx, |_, window, _| window.activate_window()) {
            eprintln!("[pro-presenter-import] {error}");
        }
    }
}

impl Render for ImportReport {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(report) = self.0.as_ref() else {
            return div().into_any_element();
        };
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let weak = cx.weak_entity();
        let close = {
            let weak = weak.clone();
            move |_, _: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| {
                    view.0 = None;
                    cx.notify();
                });
            }
        };
        let column = || {
            div()
                .flex()
                .flex_col()
                .gap(theme.metrics.space_sm)
                .min_w_0()
        };
        let max_height = window.viewport_size().height * 0.6;
        let scroll =
            |id: &'static str, body: gpui::Div| body.id(id).max_h(max_height).overflow_y_scroll();
        let mut body = column().child(
            div()
                .text_size(theme.metrics.font_sm)
                .text_color(theme.colors.text_muted)
                .child(if report.sqlite_workspace {
                    t.t("settings.import.result.sqlite_workspace")
                } else if report.source_versions.is_empty() {
                    t.t("settings.import.result.source_version_unknown")
                } else {
                    t.format(
                        "settings.import.result.source_versions",
                        &[("versions", &report.source_versions)],
                    )
                }),
        );
        let mut counts = column().child(subheading(t.t("settings.import.result.imported"), cx));
        let line = |label: String, count: usize| {
            div()
                .flex()
                .justify_between()
                .gap(theme.metrics.space_md)
                .child(div().child(label))
                .child(
                    div()
                        .text_color(theme.colors.text_muted)
                        .child(count.to_string()),
                )
        };
        for (key, count) in &report.counts {
            counts = counts.child(line(
                t.t(&format!("settings.import.category.{key}")),
                *count,
            ));
            if *key == "libraries" {
                counts = counts.child(line(
                    t.t("settings.import.result.presentations"),
                    report.presentations,
                ));
            }
        }
        body = body.child(counts);
        if report.partial == 0 && report.skipped == 0 {
            body = body.child(div().child(t.t("settings.import.result.clean")));
        } else {
            body = body
                .child(div().child(t.format(
                    "settings.import.result.partial",
                    &[("count", &report.partial.to_string())],
                )))
                .child(div().child(t.format(
                    "settings.import.result.skipped",
                    &[("count", &report.skipped.to_string())],
                )));
        }
        if !report.missing.is_empty() {
            let mut lines = column();
            for file in report.missing.iter().take(LOCATION_LIMIT) {
                lines = lines.child(
                    div()
                        .text_size(theme.metrics.font_sm)
                        .text_color(theme.colors.text_muted)
                        .child(file.clone()),
                );
            }
            if report.missing.len() > LOCATION_LIMIT {
                lines = lines.child(div().text_size(theme.metrics.font_sm).child(t.format(
                    "settings.import.result.more",
                    &[(
                        "count",
                        &(report.missing.len() - LOCATION_LIMIT).to_string(),
                    )],
                )));
            }
            body = body.child(
                column()
                    .child(subheading(
                        t.format(
                            "settings.import.result.missing",
                            &[("count", &report.missing.len().to_string())],
                        ),
                        cx,
                    ))
                    .child(
                        div()
                            .text_color(theme.colors.text_muted)
                            .child(t.t("settings.import.result.missingHelp")),
                    )
                    .child(lines),
            );
        }
        if !report.groups.is_empty() {
            let mut details = column().child(subheading(t.t("settings.import.result.details"), cx));
            details = details.child(group_list(
                &report.groups,
                &report.open,
                move |index, open, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        if let Some(report) = view.0.as_mut() {
                            if open {
                                report.open.insert(index);
                            } else {
                                report.open.remove(&index);
                            }
                        }
                        cx.notify();
                    });
                },
                cx,
            ));
            body = body.child(details).child(
                div()
                    .text_size(theme.metrics.font_sm)
                    .text_color(theme.colors.text_muted)
                    .child(t.t("settings.import.result.baseline")),
            );
        }
        Dialog::new(
            "pro-import-result",
            t.t("settings.import.result.title"),
            t.t("common.close"),
            close,
        )
        .width(px(640.))
        .close_on_backdrop(false)
        .child(scroll("pro-import-result-scroll", body))
        .footer(
            ActionButton::new("pro-import-done", t.t("common.close")).on_click(cx.listener(
                |view, _, _, cx| {
                    view.0 = None;
                    cx.notify();
                },
            )),
        )
        .into_any_element()
    }
}
