use super::ui::{action_row, heading, muted, path_for_display, stack, Field, OutputField};
use super::view::SettingsView;
use gpui::{div, prelude::*, AnyElement, Context, SharedString};
use orbit_host::backup::Plan;
use orbit_ui::controls::{
    ActionButton, ButtonVariant, CheckboxField, SegmentedControl, SegmentedOption, Select,
    SelectOption,
};
use orbit_ui::{ActiveTheme, Translator};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct Entry {
    name: String,
    path: String,
}
#[derive(Deserialize)]
struct CopyInfo {
    name: String,
    path: String,
    stamp: String,
    scopes: Option<Vec<String>>,
}
#[derive(Default, Deserialize)]
struct State {
    plan: Plan,
    entries: Vec<Entry>,
    copies: Vec<CopyInfo>,
    error: Option<String>,
}
#[derive(Default)]
pub(super) struct Backup {
    data: State,
    busy: bool,
    restoring: bool,
    selected: Vec<String>,
    /// The individual choices, kept while the plan covers everything.
    workspaces: Vec<String>,
    scopes: Vec<String>,
    stamp: String,
    status: Option<&'static str>,
    loaded: bool,
    document: Option<String>,
}

fn toggle(list: &mut Vec<String>, value: &str, enabled: bool) {
    list.retain(|v| v != value);
    if enabled {
        list.push(value.to_owned());
    }
}

fn switch_mode(choice: &mut Option<Vec<String>>, kept: &mut Vec<String>, all: bool) {
    if all {
        if let Some(list) = choice.take() {
            *kept = list;
        }
    } else if choice.is_none() {
        *choice = Some(std::mem::take(kept));
    }
}

fn display_date(stamp: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(stamp)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%d-%m-%Y  %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|_| stamp.to_owned())
}

impl Backup {
    fn batch(&mut self, stamp: String) {
        self.selected = self
            .data
            .copies
            .iter()
            .filter(|c| c.stamp == stamp)
            .map(|c| c.path.clone())
            .collect();
        self.stamp = stamp;
    }
    fn receive(&mut self, action: &'static str, result: Value) -> Result<(), String> {
        if result.is_null() {
            return Ok(());
        }
        if action == "folder" {
            self.data.plan.folder = result.as_str().ok_or("Invalid folder.")?.into();
            return Ok(());
        }
        let draft = self.data.plan.clone();
        self.data = serde_json::from_value(result).map_err(|e| e.to_string())?;
        if matches!(action, "restore" | "import") {
            self.data.plan = draft;
        }
        if action == "import" {
            self.document = None;
        }
        self.loaded = true;
        if let Some(copy) = self.data.copies.last() {
            self.batch(copy.stamp.clone());
        }
        if action != "load" && self.data.error.is_none() {
            self.status = Some(action);
        }
        Ok(())
    }
}

impl SettingsView {
    pub(crate) fn backup_busy(&self) -> bool {
        self.backup.busy
    }
    pub(crate) fn open_backup(&mut self, path: String, cx: &mut Context<Self>) {
        self.backup.document = Some(path);
        self.backup.restoring = true;
        self.backup.status = None;
        cx.notify();
    }

    pub(super) fn load_backup(&mut self, cx: &mut Context<Self>) {
        self.backup_action("load", cx);
    }

    fn backup_action(&mut self, action: &'static str, cx: &mut Context<Self>) {
        if self.backup.busy {
            return;
        }
        self.backup.busy = true;
        self.backup.status = None;
        self.backup.data.error = None;
        let mut args = vec![json!(action)];
        match action {
            "save" | "now" => args.push(json!(self.backup.data.plan)),
            "import" if self.backup.document.is_some() => args.push(json!(self.backup.document)),
            "restore" => args.push(json!(self.backup.selected)),
            _ => {}
        }
        cx.notify();
        self.host_call("backup", args, cx, move |view, result, cx| {
            view.backup.busy = false;
            if let Err(e) = result.and_then(|answer| view.backup.receive(action, answer)) {
                view.backup.data.error = Some(e);
            }
            cx.notify();
        });
    }

    fn backup_button(
        &self,
        action: &'static str,
        disabled: bool,
        primary: bool,
        cx: &mut Context<Self>,
    ) -> ActionButton {
        let t = cx.global::<Translator>();
        ActionButton::new(
            SharedString::from(format!("backup-{action}")),
            t.t(&format!("backup.{action}")),
        )
        .variant(if primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        })
        .disabled(self.backup.busy || disabled)
        .on_click(cx.listener(move |view, _, _, cx| view.backup_action(action, cx)))
    }

    fn backup_choice<T: Clone + PartialEq + 'static>(
        &self,
        key: &'static str,
        options: Vec<SelectOption<T>>,
        value: T,
        change: impl Fn(&mut Backup, T) + 'static,
        cx: &mut Context<Self>,
    ) -> Field {
        let weak = cx.weak_entity();
        Field::new(
            cx.global::<Translator>().t(key),
            Select::new(key, options, value)
                .disabled(self.backup.busy)
                .on_change(move |value, _, cx| {
                    weak.update(cx, |v, cx| {
                        change(&mut v.backup, value);
                        v.backup.status = None;
                        cx.notify();
                    })
                    .ok();
                }),
        )
    }

    fn backup_check(
        &self,
        id: String,
        label: String,
        checked: bool,
        change: impl Fn(&mut Backup, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> CheckboxField {
        let weak = cx.weak_entity();
        CheckboxField::new(SharedString::from(id), label, checked)
            .disabled(self.backup.busy)
            .on_change(move |value, _, cx| {
                weak.update(cx, |v, cx| {
                    change(&mut v.backup, value);
                    v.backup.status = None;
                    cx.notify();
                })
                .ok();
            })
    }

    fn backup_picker(
        &self,
        id: &'static str,
        items: Vec<(&String, &String)>,
        checked: &[String],
        change: impl Fn(&mut Backup, String) + 'static,
        cx: &mut Context<Self>,
    ) -> Select<String> {
        let t = *cx.global::<Translator>();
        let chosen: Vec<_> = items
            .iter()
            .filter(|(path, _)| checked.contains(path))
            .map(|(_, name)| name.as_str())
            .collect();
        let mut summary = t.format(
            "backup.chosen",
            &[
                ("count", &chosen.len().to_string()),
                ("total", &items.len().to_string()),
            ],
        );
        if !chosen.is_empty() {
            summary = format!("{summary}: {}", chosen.join(", "));
        }
        let options = items
            .into_iter()
            .map(|(path, name)| SelectOption::new(path.clone(), name.clone()))
            .collect();
        let weak = cx.weak_entity();
        Select::new(id, options, None)
            .multiple(checked.to_vec())
            .value_label(Some(summary))
            .scrollbar(8)
            .label(t.t("backup.which"))
            .disabled(self.backup.busy)
            .on_change(move |path, _, cx| {
                weak.update(cx, |view, cx| {
                    change(&mut view.backup, path);
                    view.backup.status = None;
                    cx.notify();
                })
                .ok();
            })
    }

    pub(super) fn backup_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let weak = cx.weak_entity();
        let mut panel = stack(cx).id("backup-settings").child(
            div().self_start().child(
                SegmentedControl::new(
                    "backup-view",
                    t.t("settings.nav.backup"),
                    vec![
                        SegmentedOption::text(false, t.t("backup.create")),
                        SegmentedOption::text(true, t.t("backup.restoreTab")),
                    ],
                    self.backup.restoring,
                )
                .on_change(move |restore, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.backup.restoring = restore;
                        view.backup.status = None;
                        cx.notify();
                    })
                    .ok();
                }),
            ),
        );
        if self.backup.loaded {
            panel = panel.child(if self.backup.restoring {
                self.restore_form(cx)
            } else {
                self.backup_form(cx)
            });
        }
        if self.backup.busy {
            panel = panel.child(muted(t.t("backup.busy"), cx));
        }
        if let Some(error) = &self.backup.data.error {
            panel = panel.child(
                div()
                    .text_color(cx.theme().colors.warning)
                    .child(error.clone()),
            );
        }
        if let Some(key) = self.backup.status {
            panel = panel.child(muted(t.t(&format!("backup.done.{key}")), cx));
        }
        panel.into_any_element()
    }

    fn backup_mode(
        &self,
        id: &'static str,
        label: &str,
        all: bool,
        change: impl Fn(&mut Backup, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let weak = cx.weak_entity();
        let t = *cx.global::<Translator>();
        div()
            .self_start()
            .child(
                SegmentedControl::new(
                    id,
                    t.t(label),
                    vec![
                        SegmentedOption::text(true, t.t(label)),
                        SegmentedOption::text(false, t.t("backup.custom")),
                    ],
                    all,
                )
                .on_change(move |value, _, cx| {
                    weak.update(cx, |view, cx| {
                        if !view.backup.busy {
                            change(&mut view.backup, value);
                            view.backup.status = None;
                            cx.notify();
                        }
                    })
                    .ok();
                }),
            )
            .into_any_element()
    }

    fn backup_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let data = &self.backup.data;
        let plan = &data.plan;
        let missing = plan.folder.as_os_str().is_empty();
        let mut form = stack(cx)
            .child(OutputField::new(
                t.t("backup.destination"),
                if missing {
                    t.t("backup.emptyFolder")
                } else {
                    path_for_display(&plan.folder.to_string_lossy())
                },
            ))
            .child(action_row(cx).child(self.backup_button("folder", false, false, cx)))
            .child(heading(t.t("backup.which"), cx))
            .child(self.backup_mode(
                "backup-all",
                "backup.all",
                plan.workspaces.is_none(),
                |b, all| switch_mode(&mut b.data.plan.workspaces, &mut b.workspaces, all),
                cx,
            ));
        if let Some(paths) = &plan.workspaces {
            form = form.child(self.backup_picker(
                "backup-workspaces",
                data.entries.iter().map(|e| (&e.path, &e.name)).collect(),
                paths,
                |b, path| {
                    if let Some(list) = &mut b.data.plan.workspaces {
                        let on = !list.contains(&path);
                        toggle(list, &path, on);
                    }
                },
                cx,
            ));
        }
        form = form
            .child(heading(t.t("backup.what"), cx))
            .child(self.backup_mode(
                "backup-full",
                "backup.full",
                plan.scopes.is_none(),
                |b, all| switch_mode(&mut b.data.plan.scopes, &mut b.scopes, all),
                cx,
            ));
        if let Some(scopes) = &plan.scopes {
            for scope in super::sync::SCOPES {
                form = form.child(self.backup_check(
                    format!("backup-scope-{scope}"),
                    t.t(&format!("backup.scope.{scope}")),
                    scopes.iter().any(|v| v == scope),
                    move |b, on| {
                        if let Some(list) = &mut b.data.plan.scopes {
                            toggle(list, scope, on);
                        }
                    },
                    cx,
                ));
            }
            form = form.child(muted(t.t("backup.dependencies"), cx));
        } else {
            form = form.child(muted(t.t("backup.included"), cx));
        }
        let options = ["manual", "daily", "weekly", "monthly"]
            .into_iter()
            .map(|v| SelectOption::new(v.to_owned(), t.t(&format!("backup.{v}"))))
            .collect();
        form = form.child(self.backup_choice(
            "backup.frequency",
            options,
            plan.frequency.clone(),
            |b, v| b.data.plan.frequency = v,
            cx,
        ));
        if plan.frequency == "monthly" {
            form = form.child(
                self.backup_choice(
                    "backup.months",
                    (1..=36u32)
                        .map(|v| SelectOption::new(v, v.to_string()))
                        .collect(),
                    plan.months,
                    |b, v| b.data.plan.months = v,
                    cx,
                ),
            );
        }
        if plan.frequency != "manual" {
            form = form.child(muted(t.t("backup.open"), cx));
        }
        form = form
            .child(
                self.backup_choice(
                    "backup.keep",
                    (1..=100usize)
                        .map(|v| SelectOption::new(v, v.to_string()))
                        .collect(),
                    plan.keep,
                    |b, v| b.data.plan.keep = v,
                    cx,
                ),
            )
            .child(muted(t.t("backup.retention"), cx));
        let invalid = missing
            || data.entries.is_empty()
            || plan
                .workspaces
                .as_ref()
                .is_some_and(|paths| !data.entries.iter().any(|e| paths.contains(&e.path)))
            || plan.scopes.as_ref().is_some_and(Vec::is_empty);
        form = form.child(
            action_row(cx)
                .child(self.backup_button("now", invalid, true, cx))
                .child(self.backup_button("save", invalid, false, cx)),
        );
        if let Some(last) = data.copies.last() {
            form = form.child(OutputField::new(
                t.t("backup.last"),
                display_date(&last.stamp),
            ));
        }
        form.into_any_element()
    }

    fn restore_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let b = &self.backup;
        let mut form = stack(cx).child(muted(t.t("backup.safe"), cx));
        if let Some(path) = &b.document {
            return form
                .child(div().child(path.clone()))
                .child(
                    action_row(cx)
                        .child(
                            ActionButton::new("import-document", t.t("backup.openDocument"))
                                .disabled(b.busy)
                                .on_click(
                                    cx.listener(|view, _, _, cx| view.backup_action("import", cx)),
                                ),
                        )
                        .child(
                            ActionButton::new("cancel-document", t.t("common.cancel"))
                                .disabled(b.busy)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.backup.document = None;
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element();
        }
        if b.data.copies.is_empty() {
            form = form.child(muted(t.t("backup.none"), cx));
        } else {
            let mut dates: Vec<_> = b
                .data
                .copies
                .iter()
                .rev()
                .map(|c| c.stamp.clone())
                .collect();
            dates.dedup();
            form = form.child(
                self.backup_choice(
                    "backup.date",
                    dates
                        .into_iter()
                        .map(|d| SelectOption::new(d.clone(), display_date(&d)))
                        .collect(),
                    b.stamp.clone(),
                    Backup::batch,
                    cx,
                ),
            );
            let copies: Vec<_> = b
                .data
                .copies
                .iter()
                .filter(|c| c.stamp == b.stamp)
                .collect();
            form = form
                .child(heading(t.t("backup.which"), cx))
                .child(self.backup_picker(
                    "restore-workspaces",
                    copies.iter().map(|c| (&c.path, &c.name)).collect(),
                    &b.selected,
                    |b, path| {
                        let on = !b.selected.contains(&path);
                        toggle(&mut b.selected, &path, on);
                    },
                    cx,
                ));
            // Copies with one stamp come from one run, so they share their scopes.
            if let Some(copy) = copies.first() {
                let kind = match &copy.scopes {
                    None => t.t("backup.complete"),
                    Some(scopes) => scopes
                        .iter()
                        .map(|name| t.t(&format!("backup.scope.{name}")))
                        .collect::<Vec<_>>()
                        .join(", "),
                };
                form = form.child(muted(kind, cx));
            }
            form = form.child(action_row(cx).child(self.backup_button(
                "restore",
                b.selected.is_empty(),
                true,
                cx,
            )));
        }
        form.child(action_row(cx).child(self.backup_button("import", false, false, cx)))
            .into_any_element()
    }
}
