//! The macro palette, the audience message list, and the countdown timer list of the utility panel, with their
//! authoring editors. Every run button is the same semantic action React runs (`macro`, `message`,
//! `clear messages`, `timer`), so it goes through the one runner. Editing works on a JSON draft in a [`Form`];
//! saving validates like React, then queues one workspace write.

use gpui::{div, prelude::*, px, Context, Entity, FocusHandle, KeyDownEvent, SharedString, Window};
use orbit_ui::controls::{
    list_row, ActionButton, ButtonVariant, CollectionAction, CollectionOption, CollectionPicker,
    EmptyState, Field, FilterInput, IconButton, InputEvent, InputState, PanelHeader,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::editors;
use super::form::Form;
use super::macros::{self, Clipboard, Library};
use super::validate;
use super::{action_list, action_palette, media_drop};
use crate::collections::selection::dismiss_on_click_outside;
use crate::state::runtime::Runtime;
use crate::state::view_state::NamedScroll;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Macros,
    Messages,
    Timers,
}

struct Editor {
    panel: Panel,
    /// The saved entry the editor opened, `Null` for a new one.
    original: Value,
}

#[derive(Clone)]
struct MessageDrag {
    id: String,
    title: String,
}

struct MessageResize;

pub struct MessageListResized(pub gpui::Pixels);

impl Render for MessageResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Render for MessageDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px(theme.metrics.space_sm)
            .py(theme.metrics.space_2xs)
            .bg(theme.colors.popover_bg)
            .text_color(theme.colors.text)
            .text_size(theme.metrics.font_sm)
            .child(self.title.clone())
    }
}

mod macro_menu;
mod message_details;
mod message_menu;
mod timer_panel;

use super::save::Build;
use macro_menu::{MacroEditor, MacroRename};
use message_details::MessageRename;
use timer_panel::{TimerEdit, TimerMutation};

pub struct Panels {
    runtime: Runtime,
    pub panel: Panel,
    form: Form,
    editor: Option<Editor>,
    status: String,
    busy: bool,
    pub collection: String,
    clipboard: Option<Clipboard>,
    hotkey_focus: FocusHandle,
    timer_edits: std::collections::HashMap<String, Entity<TimerEdit>>,
    timer_expanded: Option<String>,
    timer_menu: Option<(String, gpui::Point<gpui::Pixels>)>,
    timer_drop: Option<(String, bool)>,
    timer_mutations: std::collections::VecDeque<TimerMutation>,
    timer_active: Option<Value>,
    timer_scroll: gpui::ScrollHandle,
    macro_selection: crate::collections::selection::RowSelection,
    macro_focus: FocusHandle,
    macro_menu: Option<(Option<String>, gpui::Point<gpui::Pixels>)>,
    macro_editor: Option<MacroEditor>,
    macro_rename: Option<MacroRename>,
    macro_scroll: gpui::ScrollHandle,
    macro_columns: u16,
    macro_drop: Option<(String, bool)>,
    macro_media_drop: Option<media_drop::Target>,
    message_rename: Option<MessageRename>,
    message_autosave: Option<Value>,
    message_drop: Option<(String, bool)>,
    message_context: Option<(String, gpui::Point<gpui::Pixels>)>,
    message_clipboard: Option<(String, Vec<Value>)>,
    message_selected: Vec<String>,
    message_anchor: Option<String>,
    message_scroll: gpui::ScrollHandle,
    message_list_height: Option<gpui::Pixels>,
    message_picker: Option<gpui::Bounds<gpui::Pixels>>,
    message_timer_format: Option<(usize, &'static str, gpui::Bounds<gpui::Pixels>)>,
    message_resize_anchor: (gpui::Pixels, gpui::Pixels),
    message_resize_changed: bool,
    message_detail_scroll: gpui::ScrollHandle,
    message_countdown: Option<u64>,
    message_focus: FocusHandle,
    message_dismiss: Option<(gpui::Bounds<gpui::Pixels>, Entity<InputState>)>,
    message_token_input: Option<Entity<InputState>>,
    message_token_menu: Option<gpui::Point<gpui::Pixels>>,
    message_transition: Entity<crate::transitions::TransitionDefaults>,
    filter: Option<Entity<InputState>>,
    query: String,
    table: bool,
    details_open: bool,
    images:
        std::collections::HashMap<String, (String, Result<std::sync::Arc<gpui::Image>, String>)>,
}

impl gpui::EventEmitter<action_palette::Request> for Panels {}
impl gpui::EventEmitter<MessageListResized> for Panels {}
impl gpui::EventEmitter<crate::media::MacroMedia> for Panels {}

fn draft_form(panels: &mut Panels) -> &mut Form {
    &mut panels.form
}

fn button(
    id: impl Into<SharedString>,
    label: String,
    variant: ButtonVariant,
    cx: &mut Context<Panels>,
    act: impl Fn(&mut Panels, &mut Context<Panels>) + 'static,
) -> ActionButton {
    ActionButton::new(id.into(), label)
        .variant(variant)
        .on_click(cx.listener(move |panels, _, _, cx| act(panels, cx)))
}

fn message_countdown(live: &Value) -> Option<u64> {
    live["activeMessageId"].as_str()?;
    let at = live["activeMessageDefinition"]["autoHideAtMs"].as_f64()?;
    Some(
        ((at - super::announcements::now_ms()) / 1000.)
            .ceil()
            .max(0.) as u64,
    )
}

impl Panels {
    pub fn new(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        let mut generation = runtime.content.read(cx).load_generation;
        cx.observe(&runtime.content, move |this, content, cx| {
            let current = content.read(cx).load_generation;
            if generation != current {
                generation = current;
                this.macro_selection = Default::default();
                this.timer_mutations.clear();
                this.timer_active = None;
                this.timer_edits.clear();
                this.timer_expanded = None;
                this.timer_drop = None;
                this.timer_menu = None;
                if this
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.panel == Panel::Messages)
                {
                    this.close_editor();
                }
            }
            this.images.clear();
            cx.notify();
        })
        .detach();
        cx.observe(&runtime.output, |_, _, cx| cx.notify()).detach();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            if this
                .update(cx, |this, cx| {
                    this.poll_timers(cx);
                    if this.panel == Panel::Timers {
                        cx.notify();
                    }
                    if this.panel == Panel::Messages {
                        let countdown = message_countdown(&this.runtime.output.read(cx).live);
                        if this.message_countdown != countdown {
                            this.message_countdown = countdown;
                            cx.notify();
                        }
                    }
                    if this.form.message_text_changed.is_none_or(|changed| {
                        cx.background_executor()
                            .now()
                            .saturating_duration_since(changed)
                            >= std::time::Duration::from_millis(250)
                    }) {
                        this.autosave_message(cx);
                    }
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
        let message_transition = cx.new(|cx| {
            crate::transitions::TransitionDefaults::new(
                crate::transitions::Kind::Messages,
                runtime.clone(),
                cx,
            )
        });
        Self {
            runtime,
            panel: Panel::Macros,
            form: Form::default(),
            editor: None,
            status: String::new(),
            busy: false,
            collection: String::new(),
            clipboard: None,
            hotkey_focus: cx.focus_handle(),
            timer_edits: std::collections::HashMap::new(),
            timer_expanded: None,
            timer_menu: None,
            timer_drop: None,
            timer_mutations: Default::default(),
            timer_active: None,
            timer_scroll: gpui::ScrollHandle::new(),
            macro_selection: Default::default(),
            macro_focus: cx.focus_handle().tab_stop(true),
            macro_menu: None,
            macro_editor: None,
            macro_rename: None,
            macro_scroll: gpui::ScrollHandle::new(),
            macro_columns: 1,
            macro_drop: None,
            macro_media_drop: None,
            message_rename: None,
            message_autosave: None,
            message_drop: None,
            message_context: None,
            message_clipboard: None,
            message_selected: Vec::new(),
            message_anchor: None,
            message_scroll: gpui::ScrollHandle::new(),
            message_list_height: None,
            message_picker: None,
            message_timer_format: None,
            message_resize_anchor: Default::default(),
            message_resize_changed: false,
            message_detail_scroll: gpui::ScrollHandle::new(),
            message_countdown: None,
            message_focus: cx.focus_handle().tab_stop(true),
            message_dismiss: None,
            message_token_input: None,
            message_token_menu: None,
            message_transition,
            filter: None,
            query: String::new(),
            table: false,
            details_open: true,
            images: std::collections::HashMap::new(),
        }
    }

    pub fn run(&self, actions: Vec<Value>, cx: &mut Context<Self>) {
        crate::automation::run_operator(&self.runtime, actions, cx);
    }

    fn workspace(&self, cx: &Context<Self>) -> crate::state::workspace::Workspace {
        self.runtime.content.read(cx).workspace.clone()
    }

    pub(crate) fn select_all(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let focus = match self.panel {
            Panel::Macros => &self.macro_focus,
            Panel::Messages => &self.message_focus,
            Panel::Timers => return false,
        };
        if !focus.contains_focused(window, cx) {
            return false;
        }
        let ids: Vec<_> = self.rows(cx).0.into_iter().map(|(id, _)| id).collect();
        if self.panel == Panel::Messages {
            if self.editor.is_none() {
                if let Some(id) = ids.first() {
                    self.edit(id, cx);
                    self.message_anchor = Some(id.clone());
                }
            }
            self.message_selected = ids;
        } else {
            self.macro_selection.select_all(ids);
        }
        cx.notify();
        true
    }

    /// Reports whether the panel must be drawn again.
    pub(crate) fn set_panel(
        &mut self,
        panel: Panel,
        width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = cx.theme().metrics;
        let tile = m.control_height * 2. + m.space_sm;
        let columns = ((width - m.space_sm * 2. + m.space_xs) / (tile + m.space_xs))
            .floor()
            .max(1.) as u16;
        let changed = self.panel != panel || self.macro_columns != columns;
        if changed {
            self.panel = panel;
            self.macro_columns = columns;
            cx.notify();
        }
        changed
    }

    pub fn scroll_lists(&self) -> Vec<NamedScroll> {
        vec![
            ("timers", self.timer_scroll.clone()),
            ("messages", self.message_scroll.clone()),
            ("macros", self.macro_scroll.clone()),
        ]
    }

    fn clear_macro_selection(&mut self, cx: &mut Context<Self>) {
        if self.macro_selection.clear() {
            cx.notify();
        }
    }

    fn rows(&self, cx: &Context<Self>) -> (Vec<(String, String)>, &'static str) {
        let workspace = self.workspace(cx);
        let (key, empty) = match self.panel {
            Panel::Macros => ("macros", "automation.macros.empty"),
            Panel::Messages => ("messages", "automation.messages.empty"),
            Panel::Timers => ("countdownTimers", "timer.empty"),
        };
        let macro_entries;
        let entries = if self.panel == Panel::Macros {
            macro_entries =
                macros::collection_macros(&Library::of(&workspace), &self.active_collection(cx))
                    .unwrap_or_default();
            macro_entries.as_slice()
        } else {
            workspace[key]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
        };
        let draft = self
            .editor
            .as_ref()
            .filter(|editor| editor.panel == Panel::Messages)
            .map(|_| &self.form.draft);
        let unsaved = draft.filter(|draft| {
            !entries.iter().any(|entry| entry["id"] == draft["id"])
                && self
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.original.is_null())
        });
        let query = self.query.trim().to_lowercase();
        let rows = entries
            .iter()
            .map(|entry| {
                draft
                    .filter(|draft| draft["id"] == entry["id"])
                    .unwrap_or(entry)
            })
            .chain(unsaved)
            .filter(|entry| {
                self.panel != Panel::Macros
                    || entry["title"]
                        .as_str()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&query)
            })
            .filter_map(|entry| {
                Some((
                    entry["id"].as_str()?.to_string(),
                    entry["title"]
                        .as_str()
                        .or_else(|| entry["name"].as_str())?
                        .to_string(),
                ))
            })
            .collect();
        (rows, empty)
    }

    fn active_collection(&self, cx: &Context<Self>) -> String {
        macros::active_collection(
            Library::of(&self.workspace(cx)).collections,
            &self.collection,
        )
    }

    /// The actions a button of a row sends.
    pub fn action(panel: Panel, id: &str, command: &str, live_message: &Value) -> Value {
        match (panel, command) {
            (Panel::Macros, _) => {
                json!({"id": format!("palette-{id}"), "type": "macro", "targetId": id})
            }
            (Panel::Messages, "clear") => {
                json!({"id": format!("clear-{id}"), "type": "clear", "targetLayer": "messages",
                "details": {"expectedMessageInstanceId": live_message}})
            }
            (Panel::Messages, _) => {
                json!({"id": format!("show-{id}"), "type": "message", "targetId": id})
            }
            (Panel::Timers, command) => {
                json!({"id": format!("timer-{id}"), "type": "timer", "targetId": id, "value": command})
            }
        }
    }

    // ----- saving -----

    fn autosave_message(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self
            .editor
            .as_ref()
            .filter(|editor| editor.panel == Panel::Messages)
        else {
            return;
        };
        if self.form.draft == editor.original {
            return;
        }
        let saved = editors::message_to_save(&self.form.draft);
        if saved == editor.original || self.message_autosave.as_ref() == Some(&saved) {
            return;
        }
        let workspace = self.workspace(cx);
        if validate::message_error(&workspace, &saved).is_some() {
            return;
        }
        let mut messages = workspace["messages"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let current = messages.iter().position(|row| row["id"] == saved["id"]);
        if current.map_or(&Value::Null, |index| &messages[index]) != &editor.original {
            self.message_autosave = Some(saved);
            self.status = "automation.messages.stale".into();
            cx.notify();
            return;
        }
        if let Some(index) = current {
            messages[index] = saved.clone();
        } else {
            messages.push(saved.clone());
        }
        self.message_autosave = Some(saved.clone());
        if self.save_messages(messages, cx) {
            if let Some(editor) = &mut self.editor {
                editor.original = saved;
            }
            editors::prune_message_tokens(&mut self.form.draft);
        }
    }

    fn save_messages(&mut self, messages: Vec<Value>, cx: &mut Context<Self>) -> bool {
        let result = super::save::save_content(
            &self.runtime,
            json!({"messages": messages}),
            cx,
            |this, result, cx| {
                if let Err(error) = result {
                    let draft = &this.form.draft;
                    if let Some(editor) = this
                        .editor
                        .as_mut()
                        .filter(|editor| editor.panel == Panel::Messages)
                    {
                        let workspace = this.runtime.content.read(cx);
                        editor.original = workspace.workspace["messages"]
                            .as_array()
                            .and_then(|rows| rows.iter().find(|row| row["id"] == draft["id"]))
                            .cloned()
                            .unwrap_or(Value::Null);
                    }
                    this.status = error;
                    cx.notify();
                }
            },
        );
        if let Err(error) = result {
            self.status = error;
            cx.notify();
            return false;
        }
        self.status.clear();
        cx.notify();
        true
    }

    fn show_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_message_rename(false, false, window, cx);
        let draft = editors::message_to_save(&self.form.draft);
        if let Some(error) = validate::message_error(&self.workspace(cx), &draft) {
            self.status = error;
            cx.notify();
            return;
        }
        let Some(id) = draft["id"].as_str() else {
            return;
        };
        self.autosave_message(cx);
        super::run_message_operator(
            &self.runtime,
            Self::action(Panel::Messages, id, "show", &Value::Null),
            Some(draft),
            cx,
        );
    }

    /// Runs one save through [`super::save::commit`]; one save runs at a time.
    fn commit(&mut self, needs_settings: bool, close: bool, build: Build, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status.clear();
        let submitted = self.form.draft.clone();
        super::save::commit(
            &self.runtime,
            needs_settings,
            build,
            cx,
            move |this, outcome, cx| this.finished(outcome, close, &submitted, cx),
        );
        cx.notify();
    }

    fn finished(
        &mut self,
        outcome: Result<(), String>,
        close: bool,
        submitted: &Value,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        match outcome {
            Ok(()) if close && &self.form.draft == submitted => self.close_editor(),
            Ok(()) => {}
            Err(error) => self.status = error,
        }
        cx.notify();
    }

    fn close_editor(&mut self) {
        self.message_picker = None;
        self.message_timer_format = None;
        self.editor = None;
        self.macro_editor = None;
        self.message_token_input = None;
        self.message_token_menu = None;
        self.message_dismiss = None;
        self.message_context = None;
        self.message_rename = None;
        self.message_autosave = None;
        self.status.clear();
        self.form.reset(Value::Null);
    }

    fn save_change(&mut self, change: Result<macros::Change, String>, cx: &mut Context<Self>) {
        match change {
            Ok(change) => {
                let patch = change.patch();
                if let Err(error) =
                    super::save::save_content(&self.runtime, patch, cx, |this, outcome, cx| {
                        if let Err(error) = outcome {
                            this.status = error;
                        }
                        cx.notify();
                    })
                {
                    self.status = error;
                }
                cx.notify();
            }
            Err(error) => {
                self.status = error;
                cx.notify();
            }
        }
    }

    // ----- macros -----

    fn open(&mut self, panel: Panel, original: Value, draft: Value) {
        self.message_timer_format = None;
        self.status.clear();
        self.message_rename = None;
        self.message_autosave = None;
        self.macro_editor = None;
        self.message_token_input = None;
        self.message_token_menu = None;
        self.message_dismiss = None;
        self.message_context = None;
        if panel == Panel::Messages {
            self.message_detail_scroll
                .set_offset(gpui::Point::default());
        }
        self.editor = Some(Editor { panel, original });
        self.form.reset(draft);
    }

    fn default_message_theme(&mut self, cx: &gpui::App) {
        if self.form.draft["themeId"]
            .as_str()
            .is_none_or(str::is_empty)
        {
            let content = self.runtime.content.read(cx);
            let assignment = crate::theme_picker::default_message_assignment(
                &content.workspace,
                &content.themes,
            );
            editors::choose_message_theme(&mut self.form, &assignment);
        }
    }

    fn create_message(&mut self, cx: &mut Context<Self>) {
        self.autosave_message(cx);
        let id = uuid::Uuid::new_v4().to_string();
        self.open(
            Panel::Messages,
            Value::Null,
            json!({"id": id, "title": Runtime::translator(cx).t("automation.messages.new"), "text": "", "clearType": "manual"}),
        );
        self.default_message_theme(cx);
        self.message_selected = vec![id.clone()];
        self.message_anchor = Some(id);
        self.details_open = true;
        self.autosave_message(cx);
        self.message_scroll
            .scroll_to_item(self.rows(cx).0.len().saturating_sub(1));
        cx.notify();
    }

    fn edit(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.editor.is_some() && self.form.draft["id"] == id {
            return;
        }
        self.autosave_message(cx);
        let workspace = self.workspace(cx);
        let key = match self.panel {
            Panel::Macros => "macros",
            Panel::Messages => "messages",
            Panel::Timers => "countdownTimers",
        };
        if let Some(entry) = workspace[key]
            .as_array()
            .and_then(|list| list.iter().find(|entry| entry["id"] == id))
        {
            self.open(self.panel, entry.clone(), entry.clone());
            if self.panel == Panel::Messages {
                self.default_message_theme(cx);
            }
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let (panel, original) = (editor.panel, editor.original.clone());
        let mut draft = self.form.draft.clone();
        match panel {
            Panel::Macros => {
                let new_id = uuid::Uuid::new_v4().to_string();
                let selected = self.collection.clone();
                let path = self.runtime.content.read(cx).workspace_path.clone();
                self.commit(
                    true,
                    true,
                    Box::new(move |runtime, settings, cx| {
                        if runtime.content.read(cx).workspace_path != path {
                            return Err("automation.macros.stale".into());
                        }
                        let facts = super::facts(runtime, cx);
                        let current = Library::of(&facts.workspace)
                            .macros
                            .iter()
                            .find(|entry| entry["id"] == draft["id"]);
                        if current.unwrap_or(&Value::Null) != &original {
                            return Err("automation.macros.stale".into());
                        }
                        let mut workspace = facts.workspace.clone();
                        let ensured =
                            macros::ensure_default(&Library::of(&workspace), true, &new_id);
                        if let Some(change) = &ensured {
                            workspace["macros"] = json!(change.macros);
                            workspace["macroCollections"] = json!(change.collections);
                        }
                        let collections = Library::of(&workspace).collections.to_vec();
                        if draft["collectionIds"].as_array().is_none_or(Vec::is_empty) {
                            draft["collectionIds"] =
                                json!([macros::active_collection(&collections, &selected)]);
                        }
                        let facts = super::runner::Facts {
                            workspace: workspace.clone(),
                            ..facts
                        };
                        if let Some(error) = validate::macro_error(&facts, settings, &draft) {
                            return Err(error);
                        }
                        let mut change = macros::save(
                            &Library::of(&workspace),
                            &draft,
                            validate::canonical_shortcut,
                        );
                        if ensured.is_some() && change.collections.is_none() {
                            change.collections = Some(collections);
                        }
                        Ok(change.patch())
                    }),
                    cx,
                );
            }
            Panel::Messages => self.autosave_message(cx),
            Panel::Timers => {}
        }
    }

    // ----- timers -----

    fn mutate_timer(
        &mut self,
        mutation: Value,
        then: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.timer_mutations.push_back(TimerMutation {
            mutation,
            then: Box::new(then),
        });
        self.poll_timers(cx);
        cx.notify();
    }

    fn send_timer(&mut self, pending: TimerMutation, cx: &mut Context<Self>) {
        let TimerMutation { mutation, then } = pending;
        self.timer_active = Some(mutation.clone());
        self.status.clear();
        let runtime = self.runtime.clone();
        let generation = runtime.content.read(cx).load_generation;
        cx.spawn(async move |this, cx| {
            let outcome =
                super::save::mutation(&runtime, cx, "mutateCountdownTimers", mutation).await;
            let _ = this.update(cx, |this, cx| {
                if this.runtime.content.read(cx).load_generation != generation {
                    return;
                }
                this.timer_active = None;
                match outcome {
                    Ok(response) => {
                        let removed: Vec<String> = response["removedTimerIds"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|id| id.as_str().map(str::to_string))
                            .collect();
                        if !removed.is_empty() {
                            crate::cues::actions::edit_native(&this.runtime, cx, move |live| {
                                for id in &removed {
                                    if let Some(runs) = live["countdownTimerRuns"].as_object_mut() {
                                        runs.remove(id);
                                    }
                                }
                                Ok(())
                            });
                        }
                        then(this, response, cx);
                    }
                    Err(error) => {
                        this.status = error;
                    }
                }
                if let Some(next) = this.timer_mutations.pop_front() {
                    this.send_timer(next, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn create_timer(&mut self, cx: &mut Context<Self>) {
        let base = Runtime::translator(cx).t("timer.defaultName");
        self.mutate_timer(
            json!({"type": "create", "baseName": base}),
            |this, response, cx| {
                if let Some(id) = response["createdTimerId"].as_str() {
                    this.open_timer(id, true, cx);
                }
            },
            cx,
        );
    }

    // ----- list operations -----

    fn reorder_message(&mut self, source: &str, target: &str, after: bool, cx: &mut Context<Self>) {
        let ids = self.message_targets(source);
        if ids.iter().any(|id| id == target) {
            return;
        }
        let workspace = self.workspace(cx);
        let Some(messages) = workspace["messages"].as_array() else {
            return;
        };
        let (moved, mut remaining): (Vec<_>, Vec<_>) = messages
            .iter()
            .cloned()
            .partition(|message| ids.iter().any(|id| message["id"] == *id));
        let Some(index) = remaining.iter().position(|message| message["id"] == target) else {
            return;
        };
        remaining.splice(
            index + usize::from(after)..index + usize::from(after),
            moved,
        );
        if &remaining != messages {
            self.save_messages(remaining, cx);
        }
    }

    fn delete_messages(&mut self, ids: &[String], cx: &mut Context<Self>) {
        if ids.iter().any(|id| self.form.draft["id"] == *id) {
            self.close_editor();
        }
        self.message_selected.retain(|id| !ids.contains(id));
        if self
            .message_anchor
            .as_ref()
            .is_some_and(|id| ids.contains(id))
        {
            self.message_anchor = None;
        }
        if let Some(mut messages) = self.workspace(cx)["messages"].as_array().cloned() {
            let before = messages.len();
            messages.retain(|entry| {
                !entry["id"]
                    .as_str()
                    .is_some_and(|id| ids.iter().any(|target| target == id))
            });
            if messages.len() != before {
                self.save_messages(messages, cx);
            }
        }
        cx.notify();
    }

    fn delete(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.panel {
            Panel::Macros => {
                let workspace = self.workspace(cx);
                let order: Vec<_> = self.rows(cx).0.into_iter().map(|(id, _)| id).collect();
                let ids = self.macro_selection.targets(id, &order);
                let change = macros::delete(&Library::of(&workspace), &ids);
                self.save_change(change, cx);
            }
            Panel::Messages => self.delete_messages(&[id.to_owned()], cx),
            Panel::Timers => self.remove_timer(id, cx),
        }
    }

    fn duplicate_macro(&mut self, id: &str, cx: &mut Context<Self>) {
        let workspace = self.workspace(cx);
        let library = Library::of(&workspace);
        if let Some(entry) = library.macros.iter().find(|entry| entry["id"] == id) {
            let copy = macros::duplicate(entry, || uuid::Uuid::new_v4().to_string());
            self.save_change(
                Ok(macros::save(&library, &copy, validate::canonical_shortcut)),
                cx,
            );
        }
    }

    fn copy_macro(&mut self, id: &str, cut: bool, cx: &mut Context<Self>) {
        let workspace = self.workspace(cx);
        let path = self.runtime.content.read(cx).workspace_path.clone();
        match macros::copy(
            &Library::of(&workspace),
            &path,
            id,
            &self.active_collection(cx),
            cut,
        ) {
            Ok(clipboard) => self.clipboard = Some(clipboard),
            Err(error) => self.status = error,
        }
        cx.notify();
    }

    fn paste_macro(&mut self, cx: &mut Context<Self>) {
        let workspace = self.workspace(cx);
        let path = self.runtime.content.read(cx).workspace_path.clone();
        let result = macros::paste(
            &Library::of(&workspace),
            &path,
            self.clipboard.as_ref(),
            &self.active_collection(cx),
            || uuid::Uuid::new_v4().to_string(),
            validate::canonical_shortcut,
        );
        match result {
            Ok((_, change)) => {
                if self
                    .clipboard
                    .as_ref()
                    .is_some_and(|clipboard| clipboard.cut)
                {
                    self.clipboard = None;
                }
                self.save_change(Ok(change), cx);
            }
            Err(error) => {
                self.status = error;
                cx.notify();
            }
        }
    }

    fn ensure_default_collection(&mut self, cx: &mut Context<Self>) {
        let workspace = self.workspace(cx);
        if self.busy || self.runtime.content.read(cx).workspace_path.is_empty() {
            return;
        }
        if let Some(change) = macros::ensure_default(
            &Library::of(&workspace),
            false,
            &uuid::Uuid::new_v4().to_string(),
        ) {
            self.save_change(Ok(change), cx);
        }
    }

    fn collection_action(&mut self, action: CollectionAction, cx: &mut Context<Self>) {
        self.finish_macro_rename(cx);
        let workspace = self.workspace(cx);
        let library = Library::of(&workspace);
        match action {
            CollectionAction::Select(id) => {
                self.collection = id;
                self.macro_selection = Default::default();
                cx.notify();
            }
            CollectionAction::Create => {
                let id = uuid::Uuid::new_v4().to_string();
                let (_, change) =
                    macros::create_collection(&library, &id, macros::new_collection_title());
                self.collection = id;
                self.save_change(Ok(change), cx);
            }
            CollectionAction::Rename { id, title } => {
                self.save_change(macros::rename_collection(&library, &id, &title), cx)
            }
            CollectionAction::Duplicate(id) => {
                let new_id = uuid::Uuid::new_v4().to_string();
                let change = macros::duplicate_collection(&library, &id, &new_id);
                if change.is_ok() {
                    self.collection = new_id;
                }
                self.save_change(change, cx);
            }
            CollectionAction::Delete(id) => {
                self.save_change(macros::delete_collection(&library, &id), cx)
            }
            CollectionAction::Reorder {
                source,
                target,
                after,
            } => {
                let mut order: Vec<String> = library
                    .collections
                    .iter()
                    .filter_map(|entry| entry["id"].as_str().map(str::to_string))
                    .collect();
                let Some(from) = order.iter().position(|id| id == &source) else {
                    self.status = "automation.macros.collections.targetInvalid".into();
                    cx.notify();
                    return;
                };
                let id = order.remove(from);
                let Some(to) = order.iter().position(|id| id == &target) else {
                    self.status = "automation.macros.collections.targetInvalid".into();
                    cx.notify();
                    return;
                };
                order.insert(to + usize::from(after), id);
                self.save_change(macros::reorder_collections(&library, &order), cx);
            }
        }
    }

    // ----- rendering -----

    fn collection_bar(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let t = Runtime::translator(cx);
        let workspace = self.workspace(cx);
        let library = Library::of(&workspace);
        let active = self.active_collection(cx);
        let options = library
            .collections
            .iter()
            .map(|entry| {
                let mut option = CollectionOption::new(
                    entry["id"].as_str().unwrap_or(""),
                    entry["title"].as_str().unwrap_or(""),
                );
                option.delete = library.collections.len() > 1;
                option
            })
            .collect();
        let owner = cx.weak_entity();
        div().child(
            PanelHeader::new("")
                .prominent()
                .title_control(
                    CollectionPicker::new(
                        "macro-collections",
                        t.t("automation.macros.collections.title"),
                        options,
                        active,
                        t.t("automation.macros.collections.confirmDelete"),
                    )
                    .disabled(self.runtime.content.read(cx).workspace_path.is_empty())
                    .on_action(move |action, _, cx| {
                        owner
                            .update(cx, |this, cx| this.collection_action(action, cx))
                            .ok();
                    }),
                )
                .action(
                    IconButton::new("macro-create", "plus", t.t("automation.macros.new"))
                        .large_icon()
                        .disabled(
                            self.busy || self.runtime.content.read(cx).workspace_path.is_empty(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.create_macro(window, cx))),
                ),
        )
    }
    fn status_line(&self, t: Translator) -> Option<gpui::AnyElement> {
        (!self.status.is_empty()).then(|| {
            div()
                .id("automation-status")
                .role(gpui::Role::Alert)
                .child(t.t(&self.status))
                .into_any_element()
        })
    }

    fn macro_footer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = Runtime::translator(cx);
        let input = self
            .filter
            .get_or_insert_with(|| {
                let input = orbit_ui::controls::filter_state("", window, cx);
                cx.subscribe(&input, |view, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        view.query = input.read(cx).value().to_string();
                        cx.notify();
                    }
                })
                .detach();
                input
            })
            .clone();
        let theme = *cx.theme();
        div()
            .id("macro-footer")
            .debug_selector(|| "macro-footer".into())
            .flex()
            .flex_none()
            .p(theme.metrics.space_xs)
            .border_t_1()
            .border_color(theme.colors.border_soft)
            .bg(theme.colors.panel_bg)
            .items_center()
            .gap(cx.theme().metrics.space_xs)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(FilterInput::new("macro-search", &input)),
            )
            .child(
                IconButton::new("macro-grid", "layout-grid", t.t("cue.view.grid"))
                    .selected(!self.table)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.table = false;
                        cx.notify();
                    })),
            )
            .child(
                IconButton::new("macro-table", "list", t.t("cue.view.table"))
                    .selected(self.table)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.table = true;
                        cx.notify();
                    })),
            )
    }

    pub fn restore_message_list_height(&mut self, height: Option<f32>, cx: &mut Context<Self>) {
        self.message_list_height = height.map(px);
        cx.notify();
    }

    fn finish_message_resize(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.message_resize_changed) {
            return;
        }
        if let Some(height) = self.message_list_height {
            cx.emit(MessageListResized(height));
        }
    }

    fn message_divider(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        orbit_ui::controls::resize_handle(id, false, false, cx)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                    let height = if this.message_list_height == Some(px(0.)) {
                        px(0.)
                    } else {
                        this.message_scroll.bounds().size.height
                    };
                    this.message_resize_anchor = (event.position.y, height);
                }),
            )
            .on_drag(MessageResize, |_, _, _, cx| cx.new(|_| MessageResize))
    }

    fn messages_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = Runtime::translator(cx);
        let theme = *cx.theme();
        let workspace = self.workspace(cx);
        let (rows, empty) = self.rows(cx);
        let compact = self.message_list_height == Some(px(0.));
        let live = self.runtime.output.read(cx).live.clone();
        let hide = live["activeMessageId"].is_string()
            && (self.editor.is_none() || self.form.draft["id"] == live["activeMessageId"]);
        let live_instance = live["activeMessageInstanceId"].clone();
        let countdown = message_countdown(&live);

        let disabled = self.runtime.content.read(cx).workspace_path.is_empty();
        let mut list = div()
            .id("messages-list")
            .track_focus(&self.message_focus)
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                dismiss_on_click_outside(cx, |this, cx| {
                    if !this.message_selected.is_empty() {
                        this.message_selected.clear();
                        this.message_anchor = None;
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(Self::message_key_down))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.message_scroll)
            .pr(theme.metrics.space_md)
            .role(gpui::Role::ListBox)
            .on_drag_move::<MessageDrag>(cx.listener(|this, _, _, cx| {
                if this.message_drop.take().is_some() {
                    cx.notify();
                }
            }));
        if rows.is_empty() {
            list = list.child(EmptyState::new(t.t(empty)));
        }
        let selected_ids = self
            .message_selected
            .iter()
            .map(String::as_str)
            .collect::<std::collections::HashSet<_>>();
        let mut header = PanelHeader::new(t.t("automation.messages.title")).prominent();
        let picker_menu = if compact {
            self.message_picker_menu(&rows, cx)
        } else {
            None
        };
        if compact {
            header = header.compact_title_control(self.message_picker_trigger(&rows, cx));
        }
        for (id, title) in rows.into_iter().filter(|_| !compact) {
            let active = self.editor.is_some() && self.form.draft["id"] == id;
            let selected = selected_ids.contains(id.as_str());
            let new = active
                && self
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.original.is_null());
            let title = if title.trim().is_empty() {
                t.t("automation.messages.new")
            } else {
                title
            };
            let on_air = live["activeMessageId"] == id;
            let timed = on_air
                && (countdown.is_some()
                    || live["activeMessageDefinition"]["clearType"] == "after-timers");
            let edit_id = id.clone();
            let over = id.clone();
            let target = id.clone();
            let selector = format!("message-{id}");
            let title_selector = format!("message-title-{id}");
            let renaming = active && self.message_rename.is_some();
            let drag = MessageDrag {
                id: id.clone(),
                title: title.clone(),
            };
            list = list.child(
                list_row(SharedString::from(format!("message-{id}")), selected, cx)
                    .relative()
                    .debug_selector(move || selector.clone())
                    .when(new, |row| row.debug_selector(|| "message-draft".into()))
                    .role(gpui::Role::ListBoxOption)
                    .aria_selected(selected)
                    .when(active && !selected, |row| {
                        row.bg(theme.colors.selected.opacity(0.20))
                    })
                    .when(on_air, |row| {
                        row.child(
                            div()
                                .debug_selector(|| "message-live-frame".into())
                                .absolute()
                                .inset_0()
                                .border_2()
                                .border_color(theme.colors.live),
                        )
                    })
                    .when_some(
                        self.message_drop
                            .as_ref()
                            .filter(|(target, _)| target == &id && cx.has_active_drag()),
                        |row, (_, after)| {
                            row.child(
                                div()
                                    .debug_selector(|| "message-drop-line".into())
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .h(theme.metrics.space_2xs)
                                    .bg(theme.colors.accent)
                                    .when(*after, |line| line.bottom_0())
                                    .when(!*after, |line| line.top_0()),
                            )
                        },
                    )
                    .when_else(
                        renaming,
                        |row| row.child(self.message_title_field(cx)),
                        |row| {
                            row.cursor_grab().child(
                                div()
                                    .debug_selector(move || title_selector.clone())
                                    .min_w_0()
                                    .truncate()
                                    .child(title.clone()),
                            )
                        },
                    )
                    .when(timed, |row| {
                        row.justify_between().child(
                            div()
                                .debug_selector(|| "message-live-timer".into())
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(theme.metrics.space_xs)
                                .text_color(theme.colors.text)
                                .child(orbit_ui::icon("clock").size(theme.metrics.font_sm))
                                .children(countdown.map(|seconds| {
                                    format!("{}:{:02}", seconds / 60, seconds % 60)
                                })),
                        )
                    })
                    .when(!disabled && !new && !renaming, |row| {
                        row.on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    })
                    .on_drag_move::<MessageDrag>(cx.listener(
                        move |this, event: &gpui::DragMoveEvent<MessageDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position) || new {
                                return;
                            }
                            cx.stop_propagation();
                            let source = &event.drag(cx).id;
                            let same_group = this.message_selected.contains(source)
                                && this.message_selected.contains(&over);
                            this.message_drop = (source != &over && !same_group).then(|| {
                                (
                                    over.clone(),
                                    event.event.position.y > event.bounds.center().y,
                                )
                            });
                            cx.notify();
                        },
                    ))
                    .on_drop::<MessageDrag>(cx.listener(move |this, drag: &MessageDrag, _, cx| {
                        cx.stop_propagation();
                        if let Some((id, after)) =
                            this.message_drop.take().filter(|(id, _)| id == &target)
                        {
                            this.reorder_message(&drag.id, &id, after, cx);
                        }
                        cx.notify();
                    }))
                    .on_click(
                        cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            if renaming {
                                return;
                            }
                            let modifiers =
                                crate::collections::selection::Modifiers::from(event.modifiers());
                            this.message_focus.focus(window, cx);
                            this.select_message(&edit_id, modifiers, cx);
                            if event.click_count() >= 2 && !modifiers.range && !modifiers.toggle {
                                this.rename_message(&edit_id, window, cx);
                            }
                        }),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            if !this.message_selected.contains(&id) {
                                this.select_message(&id, Default::default(), cx);
                            }
                            this.message_context = Some((id.clone(), event.position));
                            cx.notify();
                        }),
                    ),
            );
        }
        let mut details = div()
            .id("message-details")
            .debug_selector(|| "message-details".into())
            .flex()
            .flex_col()
            .gap(theme.metrics.space_sm)
            .p(theme.metrics.space_sm)
            .pr(theme.metrics.space_sm + theme.metrics.space_md);
        if self.editor.is_some() {
            details = self.message_details(details, &workspace, window, cx);
        } else {
            details = details.child(EmptyState::new(t.t("automation.messages.selectMessage")));
        }
        div()
            .id("messages-panel")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .on_drag_move::<MessageResize>(cx.listener(
                move |this, event: &gpui::DragMoveEvent<MessageResize>, _, cx| {
                    let (start, height) = this.message_resize_anchor;
                    let minimum = theme.metrics.row_height;
                    let maximum = (event.bounds.size.height
                        - theme.metrics.header_height * 3.
                        - theme.metrics.control_height * 2.)
                        .max(minimum);
                    let wanted = height + event.event.position.y - start;
                    let height = if wanted < minimum {
                        px(0.)
                    } else {
                        wanted.min(maximum)
                    };
                    if this.message_list_height != Some(height) {
                        this.message_list_height = Some(height);
                        this.message_picker = None;
                        this.message_resize_changed = true;
                        cx.notify();
                    }
                },
            ))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_message_resize(cx)),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_message_resize(cx)),
            )
            .child(
                header.action(
                    IconButton::new("message-create", "plus", t.t("automation.messages.new"))
                        .large_icon()
                        .disabled(disabled)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.create_message(cx);
                            if let Some(id) = this.form.draft["id"].as_str().map(str::to_owned) {
                                if this.message_list_height == Some(px(0.)) {
                                    this.message_list_height = None;
                                }
                                this.rename_message(&id, window, cx);
                            }
                        })),
                ),
            )
            .when(!compact, |panel| {
                panel.child(
                    div()
                        .debug_selector(|| "message-list-viewport".into())
                        .relative()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .when_some(self.message_list_height, |list, height| {
                            list.h(height).max_h(gpui::relative(0.8))
                        })
                        .when(self.message_list_height.is_none(), |list| {
                            list.max_h(gpui::relative(0.42))
                        })
                        .child(list)
                        .child(orbit_ui::controls::Scrollbar::vertical(
                            "message-list-scroll",
                            &self.message_scroll,
                        )),
                )
            })
            .child(self.message_divider("message-details-resize-top", cx))
            .child(
                div()
                    .px(theme.metrics.space_sm)
                    .text_size(theme.metrics.font_sm)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(t.t("automation.messages.details"))
                    .child(
                        ActionButton::new(
                            "message-details-toggle",
                            t.t("automation.messages.edit"),
                        )
                        .variant(ButtonVariant::Ghost)
                        .compact()
                        .icon(if self.details_open {
                            "chevron-up"
                        } else {
                            "chevron-down"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.details_open = !this.details_open;
                            this.message_timer_format = None;
                            cx.notify();
                        })),
                    ),
            )
            .child(self.message_divider("message-details-resize-bottom", cx))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("message-detail-scroll")
                            .debug_selector(|| "message-detail-scroll".into())
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.message_detail_scroll)
                            .when(self.details_open, |region| region.child(details)),
                    )
                    .when(self.details_open, |viewport| {
                        viewport.child(
                            div()
                                .debug_selector(|| "message-detail-scrollbar".into())
                                .absolute()
                                .inset_0()
                                .child(orbit_ui::controls::Scrollbar::vertical(
                                    "message-detail-scroll",
                                    &self.message_detail_scroll,
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p(theme.metrics.space_xs)
                    .flex_none()
                    .border_t_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.panel_bg_strong)
                    .child(self.message_transition.clone())
                    .child(
                        ActionButton::new(
                            if hide { "message-hide" } else { "message-show" },
                            t.t(if hide {
                                "stage.hide"
                            } else {
                                "automation.messages.show"
                            }),
                        )
                        .variant(if hide {
                            ButtonVariant::Danger
                        } else {
                            ButtonVariant::Primary
                        })
                        .icon(if hide { "eye-off" } else { "send" })
                        .disabled(disabled || (!hide && self.editor.is_none()))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if hide {
                                    super::run_message_operator(
                                        &this.runtime,
                                        Self::action(Panel::Messages, "", "clear", &live_instance),
                                        None,
                                        cx,
                                    );
                                } else {
                                    this.show_message(window, cx);
                                }
                            },
                        )),
                    ),
            )
            .children(self.message_tokens_menu(&workspace, cx))
            .children(picker_menu)
            .children(self.message_timer_format_menu(cx))
            .children(self.message_dismiss_menu(cx))
            .children(self.message_context_menu(cx))
            .children(self.status_line(t))
            .into_any_element()
    }

    fn editor_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = Runtime::translator(cx);
        let workspace = self.workspace(cx);
        let panel = self
            .editor
            .as_ref()
            .map_or(Panel::Macros, |editor| editor.panel);
        let gap = cx.theme().metrics.space_xs;
        let draft = self.form.draft.clone();
        let (specs, title) = match panel {
            Panel::Macros => (
                editors::macro_specs(&draft, Library::of(&workspace).collections, t),
                "automation.macros.edit",
            ),
            Panel::Messages => (
                vec![editors::message_text_spec(t)],
                "automation.messages.edit",
            ),
            Panel::Timers => (Vec::new(), "automation.macros.edit"),
        };
        let mut body = div()
            .id("automation-editor")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(gap)
            .p(gap)
            .child(div().child(t.t(title)));
        if let Some(mode) = self.macro_editor.clone() {
            body = self.macro_editor_fields(mode, &draft, &workspace, window, cx);
        } else {
            let mut inserted_hotkey = false;
            for spec in &specs {
                body = body.child(self.form.field("editor", spec, draft_form, window, cx));
                if panel == Panel::Macros && spec.path == "title" && !inserted_hotkey {
                    inserted_hotkey = true;
                    body = body.child(self.hotkey_row(&draft, t, cx));
                }
            }
            if panel == Panel::Macros {
                body = body.child(self.image_row(&draft, t, cx));
                let id = draft["id"].as_str().unwrap_or("").to_string();
                body = body.child(action_list::render(
                    &mut self.form,
                    "editor-actions",
                    "actions",
                    &workspace,
                    &id,
                    draft_form,
                    window,
                    cx,
                ));
            }
        }
        let save_label = t.t(if panel == Panel::Messages {
            "automation.messages.save"
        } else {
            "automation.macros.save"
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(body)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .p(gap)
                    .children(self.status_line(t))
                    .child(
                        div()
                            .flex()
                            .gap(gap)
                            .child(
                                button(
                                    "editor-save",
                                    save_label,
                                    ButtonVariant::Primary,
                                    cx,
                                    |this, cx| this.save(cx),
                                )
                                .disabled(self.busy),
                            )
                            .child(button(
                                "editor-cancel",
                                t.t("common.cancel"),
                                ButtonVariant::Secondary,
                                cx,
                                |this, cx| {
                                    this.close_editor();
                                    cx.notify();
                                },
                            )),
                    ),
            )
            .into_any_element()
    }

    /// `selectMacroImage`: a picture replaces the built-in icon; removing it brings the icon back.
    fn image_row(
        &mut self,
        draft: &Value,
        t: Translator,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let gap = cx.theme().metrics.space_xs;
        let has_image = draft["imageData"].is_string();
        let mut row = div().flex().gap(gap).child(button(
            "macro-image",
            t.t("automation.macros.image"),
            ButtonVariant::Secondary,
            cx,
            |this, cx| {
                let (host, path) = (
                    this.runtime.host.clone(),
                    this.runtime.content.read(cx).workspace_path.clone(),
                );
                let id = this.form.draft["id"].clone();
                let workspace = path.clone();
                cx.spawn(async move |this, cx| {
                    let picked = cx
                        .background_spawn(async move {
                            host.invoke("selectMacroImage", vec![json!(path)])
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.form.draft["id"] != id
                            || this.runtime.content.read(cx).workspace_path != workspace
                        {
                            return;
                        }
                        match picked {
                            Ok(image) if image["imageData"].is_string() => {
                                this.form.set("imageData", image["imageData"].clone());
                                this.form.set("imageType", image["imageType"].clone());
                            }
                            Ok(_) => {}
                            Err(error) => this.status = error,
                        }
                        cx.notify();
                    });
                })
                .detach();
            },
        ));
        if has_image {
            row = row.child(button(
                "macro-image-remove",
                t.t("automation.macros.imageRemove"),
                ButtonVariant::Secondary,
                cx,
                |this, cx| {
                    this.form.set("imageData", Value::Null);
                    this.form.set("imageType", Value::Null);
                    cx.notify();
                },
            ));
        }
        row.into_any_element()
    }

    fn hotkey_row(
        &mut self,
        draft: &Value,
        t: Translator,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = *cx.theme();
        let hotkey = draft["hotkey"].as_str().unwrap_or("");
        let shown = if hotkey.is_empty() {
            t.t("settings.keys.none")
        } else {
            crate::keys::format_shortcut_label(hotkey)
        };
        let focus = self.hotkey_focus.clone();
        div()
            .flex()
            .items_center()
            .gap(theme.metrics.space_xs)
            .child(
                Field::new(
                    t.t("automation.macros.hotkey"),
                    div()
                        .id("macro-hotkey")
                        .track_focus(&focus)
                        .tab_stop(true)
                        .w(px(160.))
                        .h(theme.metrics.control_height)
                        .px(theme.metrics.field_padding_x)
                        .flex()
                        .items_center()
                        .bg(theme.colors.field_bg)
                        .border_1()
                        .border_color(theme.colors.control_border)
                        .rounded(theme.metrics.radius_sm)
                        .child(shown)
                        .on_click(cx.listener({
                            let focus = focus.clone();
                            move |_, _, window, cx| window.focus(&focus, cx)
                        }))
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            cx.stop_propagation();
                            if event.is_held {
                                return;
                            }
                            if let Some(shortcut) =
                                crate::keys::shortcut_from_keystroke(&event.keystroke)
                            {
                                this.form.set("hotkey", json!(shortcut));
                                cx.notify();
                            }
                        })),
                )
                .inline(),
            )
            .child(button(
                "macro-hotkey-clear",
                t.t("settings.general.clear"),
                ButtonVariant::Secondary,
                cx,
                |this, cx| {
                    this.form.set("hotkey", Value::Null);
                    cx.notify();
                },
            ))
            .into_any_element()
    }
}

impl Render for Panels {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Runtime::translator(cx);
        if self.panel == Panel::Macros && self.editor.is_none() {
            self.ensure_default_collection(cx);
        }
        if self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.panel != self.panel && editor.panel != Panel::Messages)
        {
            self.close_editor();
        }
        if self.panel != Panel::Macros {
            self.macro_menu = None;
        }
        if self.panel != Panel::Macros || !cx.has_active_drag() {
            self.macro_drop = None;
            self.macro_media_drop = None;
        }
        if self.panel == Panel::Messages {
            return self.messages_view(window, cx);
        }
        self.message_picker = None;
        self.message_timer_format = None;
        if self.panel == Panel::Timers {
            return self.timers_view(window, cx);
        }
        self.timer_menu = None;
        self.timer_drop = None;
        self.message_context = None;
        self.message_dismiss = None;
        if self.panel == Panel::Macros
            && self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.panel == Panel::Macros)
        {
            return self.editor_view(window, cx);
        }
        let (rows, _) = self.rows(cx);
        let column = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(self.collection_bar(window, cx))
            .children(self.status_line(t));
        let workspace = self.workspace(cx);
        let table = self.table;
        let footer = self.macro_footer(window, cx);
        let menu = self.render_macro_menu(&workspace, cx);
        let collection = self.active_collection(cx);
        let selection_order: std::sync::Arc<[String]> =
            rows.iter().map(|(id, _)| id.clone()).collect();
        let theme = *cx.theme();
        let media_drops = media_drop::List::new(table);
        column
            .child({
                let list = div()
                    .id("automation-rows")
                    .debug_selector(|| "macro-rows".into())
                    .track_focus(&self.macro_focus)
                    .on_mouse_up_out(
                        gpui::MouseButton::Left,
                        dismiss_on_click_outside(cx, Self::clear_macro_selection),
                    )
                    .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                        if !matches!(event, gpui::ClickEvent::Keyboard(_)) {
                            this.clear_macro_selection(cx);
                        }
                    }))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            this.clear_macro_selection(cx);
                            this.macro_menu = Some((None, event.position));
                            cx.notify();
                        }),
                    )
                    .when(!table, |list| {
                        list.grid()
                            .grid_cols(self.macro_columns)
                            .content_start()
                            .items_start()
                            .gap_x(theme.metrics.space_xs)
                            .gap_y(theme.metrics.space_sm)
                            .px(theme.metrics.space_sm)
                            .py(theme.metrics.space_md)
                    })
                    .when(table, |list| list.flex().flex_col())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.macro_scroll)
                    .children(rows.into_iter().enumerate().map(|(index, (id, title))| {
                        let rename = self.macro_rename.as_ref().filter(|rename| rename.id == id);
                        let renaming = rename.is_some();
                        let menu_id = id.clone();
                        let selected = self.macro_selection.contains(&id);
                        let selection_order = selection_order.clone();
                        let row =
                            list_row(SharedString::from(format!("automation-{id}")), selected, cx)
                                .on_mouse_down(
                                    gpui::MouseButton::Right,
                                    cx.listener(
                                        move |this, event: &gpui::MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.macro_selection.context(&menu_id);
                                            this.macro_menu =
                                                Some((Some(menu_id.clone()), event.position));
                                            cx.notify();
                                        },
                                    ),
                                );
                        let entry = workspace["macros"]
                            .as_array()
                            .and_then(|list| list.iter().find(|entry| entry["id"] == id));
                        let run_id = id.clone();
                        let drop_id = id.clone();
                        let row = row
                            .relative()
                            .drag_over::<action_palette::Drag>(move |style, _, _, _| {
                                style.bg(theme.colors.accent_soft)
                            })
                            .on_drop::<action_palette::Drag>(cx.listener(
                                move |_, drag: &action_palette::Drag, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(action_palette::Request::Apply(
                                        action_palette::Target::Macro(drop_id.clone()),
                                        drag.clone(),
                                    ));
                                },
                            ))
                            .when(!collection.is_empty(), |row| {
                                self.draggable_macro(row, &id, &title, &collection)
                            })
                            .debug_selector({
                                let id = id.clone();
                                move || format!("macro-entry-{id}")
                            })
                            .when(!table, |row| {
                                row.flex_col()
                                    .h_auto()
                                    .w(theme.metrics.control_height * 2. + theme.metrics.space_sm)
                                    .px(theme.metrics.space_xs)
                                    .pt(theme.metrics.space_snug)
                                    .gap_0()
                                    .text_size(theme.metrics.font_xs)
                            })
                            .when(table, |row| {
                                let metrics = cx.theme().metrics;
                                row.flex_row()
                                    .flex_wrap()
                                    .h_auto()
                                    .min_h(metrics.control_height + metrics.space_sm * 3.)
                                    .py(metrics.space_sm)
                                    .gap(metrics.space_sm)
                                    .border_b_1()
                                    .border_color(cx.theme().colors.border_soft)
                            })
                            .child(
                                div()
                                    .debug_selector({
                                        let id = id.clone();
                                        move || format!("macro-icon-{id}")
                                    })
                                    .when(!table, |icon| {
                                        icon.flex_none()
                                            .size(
                                                theme.metrics.control_height * 2.
                                                    - theme.metrics.space_xs,
                                            )
                                            .rounded(cx.theme().metrics.radius_sm)
                                    })
                                    .when(table, |icon| {
                                        icon.flex_none()
                                            .size(
                                                cx.theme().metrics.control_height
                                                    + cx.theme().metrics.space_sm,
                                            )
                                            .rounded(cx.theme().metrics.radius_sm)
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(entry
                                        .and_then(|entry| entry["color"].as_str())
                                        .map(orbit_ui::controls::data_color)
                                        .unwrap_or(cx.theme().colors.control_bg))
                                    .child({
                                        if let Some(data) =
                                            entry.and_then(|entry| entry["imageData"].as_str())
                                        {
                                            let cached =
                                                self.images.entry(id.clone()).or_insert_with(
                                                    || (String::new(), Err(String::new())),
                                                );
                                            if cached.0 != data {
                                                cached.0 = data.to_string();
                                                cached.1 =
                                                    orbit_host::decode_macro_image_data(data)
                                                        .and_then(|bytes| {
                                                            let format = if bytes
                                                                .starts_with(b"\x89PNG\r\n\x1a\n")
                                                            {
                                                                gpui::ImageFormat::Png
                                                            } else if bytes
                                                                .starts_with(b"\xff\xd8\xff")
                                                            {
                                                                gpui::ImageFormat::Jpeg
                                                            } else {
                                                                return Err(t.t(
                                                            "automation.macros.imageUnavailable",
                                                        ));
                                                            };
                                                            Ok(std::sync::Arc::new(
                                                                gpui::Image::from_bytes(
                                                                    format, bytes,
                                                                ),
                                                            ))
                                                        });
                                            }
                                            match &cached.1 {
                                                Ok(image) => gpui::img(image.clone())
                                                    .size(cx.theme().metrics.space_lg * 2.)
                                                    .object_fit(gpui::ObjectFit::Contain)
                                                    .into_any_element(),
                                                Err(_) => div()
                                                    .id(SharedString::from(format!(
                                                        "macro-image-error-{id}"
                                                    )))
                                                    .role(gpui::Role::Alert)
                                                    .child(
                                                        t.t("automation.macros.imageUnavailable"),
                                                    )
                                                    .into_any_element(),
                                            }
                                        } else {
                                            let kind = entry
                                                .and_then(|entry| entry["imageType"].as_str())
                                                .unwrap_or("ImageTypeDefault");
                                            match kind {
                                                "ImageTypeDefault" => {
                                                    orbit_ui::icon("square-letter-m")
                                                        .size(cx.theme().metrics.space_lg * 2.)
                                                        .text_color(cx.theme().colors.text)
                                                        .into_any_element()
                                                }
                                                "ImageTypePlay" => orbit_ui::icon("player-play")
                                                    .text_color(cx.theme().colors.text)
                                                    .into_any_element(),
                                                "ImageTypeTimer" => orbit_ui::icon("clock")
                                                    .text_color(cx.theme().colors.text)
                                                    .into_any_element(),
                                                _ => div()
                                                    .text_size(cx.theme().metrics.font_3xl)
                                                    .child(
                                                        editors::icon_catalogue(t)
                                                            .into_iter()
                                                            .find(|(id, _)| id == kind)
                                                            .map(|(_, label)| {
                                                                label
                                                                    .split_whitespace()
                                                                    .next()
                                                                    .unwrap_or("")
                                                                    .to_string()
                                                            })
                                                            .unwrap_or_else(|| {
                                                                t.t("automation.macros.iconUnknown")
                                                            }),
                                                    )
                                                    .into_any_element(),
                                            }
                                        }
                                    }),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("macro-title-{id}")))
                                    .debug_selector({
                                        let id = id.clone();
                                        move || format!("macro-title-{id}")
                                    })
                                    .on_click(cx.listener({
                                        let id = id.clone();
                                        move |this, event: &gpui::ClickEvent, window, cx| {
                                            if renaming
                                                || event.click_count() != 2
                                                || event.modifiers().modified()
                                            {
                                                return;
                                            }
                                            // The first click ran the macro; the second must not run it again.
                                            cx.stop_propagation();
                                            this.rename_macro(&id, window, cx);
                                        }
                                    }))
                                    .min_w_0()
                                    .when(table, |title| title.flex_1())
                                    .when(!table, |title| {
                                        title
                                            .w_full()
                                            .text_center()
                                            .h(theme.metrics.control_height_compact)
                                            .line_height(theme.metrics.control_height_compact)
                                    })
                                    .when_else(
                                        renaming,
                                        |title| {
                                            title.child(
                                                div()
                                                    .debug_selector(|| "macro-inline-name".into())
                                                    .children(rename.map(|rename| {
                                                        orbit_ui::controls::TextInput::new(
                                                            SharedString::from(format!(
                                                                "macro-inline-name-{id}"
                                                            )),
                                                            &rename.input,
                                                        )
                                                        .label(t.t("automation.macros.name"))
                                                        .inline_rename()
                                                    })),
                                            )
                                        },
                                        |label| label.truncate().child(title.clone()),
                                    ),
                            )
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                if renaming {
                                    return;
                                }
                                let modifiers = event.modifiers();
                                this.macro_selection
                                    .select(&selection_order, &run_id, modifiers);
                                cx.notify();
                                if modifiers.shift || modifiers.control || modifiers.platform {
                                    return;
                                }
                                this.run(
                                    vec![Self::action(Panel::Macros, &run_id, "run", &Value::Null)],
                                    cx,
                                );
                            }));
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .when(table, |column| column.w_full())
                            .when(!table, |column| column.items_center().min_w_0())
                            .relative()
                            .when_some(
                                self.macro_drop
                                    .as_ref()
                                    .filter(|(target, _)| target == &id && cx.has_active_drag()),
                                |column, (_, after)| {
                                    let offset =
                                        -(theme.metrics.space_xs + theme.metrics.space_2xs) / 2.;
                                    column.child(
                                        div()
                                            .debug_selector(|| "macro-drop-line".into())
                                            .absolute()
                                            .bg(theme.colors.accent)
                                            .when(table, |line| {
                                                line.left_0()
                                                    .right_0()
                                                    .h(theme.metrics.space_2xs)
                                                    .when(*after, |line| line.bottom_0())
                                                    .when(!*after, |line| line.top_0())
                                            })
                                            .when(!table, |line| {
                                                line.top_0()
                                                    .bottom_0()
                                                    .w(theme.metrics.space_2xs)
                                                    .when(*after, |line| line.right(offset))
                                                    .when(!*after, |line| line.left(offset))
                                            }),
                                    )
                                },
                            )
                            .child(media_drops.row(
                                row,
                                index,
                                &id,
                                self.macro_media_drop.as_ref(),
                                cx,
                            ))
                    }));
                let list = self.macro_reordering(list, &media_drops, cx);
                media_drops.attach(
                    div()
                        .id("macros-media-drop")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .child(list),
                    self.macro_media_drop == Some(media_drop::Target::End),
                    |view| &mut view.macro_media_drop,
                    Self::accepts_media,
                    Self::drop_media,
                    cx,
                )
            })
            .child(footer)
            .children(menu)
            .into_any_element()
    }
}
