use super::*;
use gpui::{DragMoveEvent, Focusable, Stateful, Subscription, WeakEntity};
use orbit_ui::controls::{CheckboxField, ColorPicker, ContextMenu, MenuEntry, MenuItem, Popover};

#[path = "macro_media_menu.rs"]
mod media_menu;

#[derive(Clone)]
pub(super) enum MacroEditor {
    Icon,
    Action(Value, Option<action_palette::Choice>),
    MediaNumber(Value, crate::media::video_loop::LoopNumber),
}

/// The editor of one macro setting, in a popover at the macro. The panel's form holds the edited macro.
pub(super) struct MacroPopup {
    pub macro_id: String,
    mode: MacroEditor,
    /// The macro in the workspace, and the draft as it opened: they differ when the popover adds an action.
    saved: Value,
    opened: Value,
    error: String,
    focus: bool,
}

pub(super) type MacroEdit = (String, Box<dyn FnOnce(&mut Value)>);

pub(super) struct MacroRename {
    pub id: String,
    pub input: Entity<InputState>,
    _submit: Subscription,
    _blur: Subscription,
}

#[derive(Clone)]
pub(in crate::automation) struct MacroDrag {
    pub(in crate::automation) id: String,
    collection: String,
}

fn submenu(label: String, entries: Vec<MenuEntry>) -> MenuEntry {
    MenuEntry::Submenu {
        label: label.into(),
        disabled: entries.is_empty(),
        entries,
    }
}

fn command(
    owner: &WeakEntity<Panels>,
    label: String,
    act: impl Fn(&mut Panels, &mut Context<Panels>) + 'static,
) -> MenuItem {
    let owner = owner.clone();
    MenuItem::new(label).on_click(move |_, _, cx| {
        let _ = owner.update(cx, |this, cx| act(this, cx));
    })
}

fn target_name(entry: &Value) -> &str {
    entry["title"]
        .as_str()
        .or_else(|| entry["name"].as_str())
        .or_else(|| entry["id"].as_str())
        .unwrap_or("")
}

fn action_name(
    action: &Value,
    workspace: &impl orbit_host::WorkspaceRead,
    t: Translator,
) -> String {
    if let Some(title) = action["title"].as_str().filter(|title| !title.is_empty()) {
        return title.to_string();
    }
    let kind = action["type"].as_str().unwrap_or("");
    let target = validate::target_options(workspace, kind, "")
        .into_iter()
        .find(|entry| entry["id"] == action["targetId"]);
    if let Some(target) = target {
        return target_name(&target).to_string();
    }
    let label = action_list::MENU_CATEGORIES
        .iter()
        .find(|(category, _)| *category == kind)
        .map_or(
            match kind {
                "media" => "automation.macros.addActionCategory.media",
                "audio-playlist" => "automation.macros.audioPlaylist",
                "clear-group" => "clearGroups.title",
                "slide-destination" => "automation.macros.slideDestination",
                _ => "automation.macros.type",
            },
            |(_, label)| label,
        );
    if kind == "clear" {
        if let Some((_, label, _)) =
            action_palette::clear_layers().find(|(layer, ..)| action["targetLayer"] == *layer)
        {
            return t.t(label);
        }
        return t.t("presentation.command.clearAll");
    }
    t.t(label)
}

pub(super) fn primary_shortcut(key: &str) -> String {
    format!(
        "{}+{key}",
        if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        }
    )
}

/// The icon of an action in the menu; a media action shows the kind of its file.
fn action_icon(action: &Value, workspace: &impl orbit_host::WorkspaceRead) -> &'static str {
    let kind = action["type"].as_str().unwrap_or("");
    if kind == "clear" {
        if let Some((.., icon)) =
            action_palette::clear_layers().find(|(layer, ..)| action["targetLayer"] == *layer)
        {
            return icon;
        }
    }
    let audio = kind == "media"
        && workspace["media"].as_array().is_some_and(|media| {
            media.iter().any(|asset| {
                asset["type"] == "audio"
                    && action["targetId"]
                        .as_str()
                        .is_some_and(|id| super::super::runner::source_matches(asset, id))
            })
        });
    action_palette::icon(if audio { "audio" } else { kind })
}

/// What a clear action clears: a clear group or one layer, chosen from one list.
fn clear_target_spec(
    path: &str,
    action: &Value,
    workspace: &impl orbit_host::WorkspaceRead,
    t: Translator,
) -> super::super::form::Spec {
    let current = if action["type"] == "clear" {
        format!("layer:{}", action["targetLayer"].as_str().unwrap_or("all"))
    } else {
        format!("group:{}", action["targetId"].as_str().unwrap_or(""))
    };
    let mut options: Vec<_> = validate::target_options(workspace, "clear-group", "")
        .iter()
        .filter_map(|group| {
            let id = group["id"].as_str()?;
            Some((format!("group:{id}"), target_name(group).to_owned()))
        })
        .chain(
            action_palette::clear_layers()
                .map(|(layer, label, _)| (format!("layer:{layer}"), t.t(label))),
        )
        .collect();
    if !options.iter().any(|(value, _)| *value == current) {
        let label = match current.as_str() {
            "layer:all" => "presentation.command.clearAll",
            "group:" => "automation.macros.chooseTarget",
            _ => "automation.macros.targetInvalid",
        };
        options.insert(0, (current.clone(), t.t(label)));
    }
    super::super::form::Spec::new(
        path,
        t.t("automation.macros.target"),
        super::super::form::Kind::Hook(options, set_clear_target, current),
    )
}

fn set_clear_target(form: &mut Form, path: &str, chosen: &str) {
    let (kind, field, other, target) = match chosen.split_once(':') {
        Some(("layer", layer)) => ("clear", "targetLayer", "targetId", layer),
        Some(("group", group)) => ("clear-group", "targetId", "targetLayer", group),
        _ => return,
    };
    form.set(&format!("{path}.type"), json!(kind));
    form.set(&format!("{path}.{field}"), json!(target));
    form.set(&format!("{path}.{other}"), Value::Null);
    // An imported title names the old target.
    form.set(&format!("{path}.title"), Value::Null);
}

fn action(kind: &str, fields: Value) -> Value {
    let mut entry = json!({
        "id": uuid::Uuid::new_v4().to_string(), "type": kind, "enabled": true, "delaySeconds": 0
    });
    if let Some(fields) = fields.as_object() {
        for (key, value) in fields {
            entry[key] = value.clone();
        }
    }
    entry
}

impl Panels {
    pub(super) fn accepts_media(&self, drag: &crate::media::AssetDrag, cx: &gpui::App) -> bool {
        let content = self.runtime.content.read(cx);
        super::media_drop::asset(drag, &content.workspace_path, &content.workspace, true).is_some()
    }

    pub(super) fn drop_media(
        &mut self,
        target: super::media_drop::Target,
        drag: &crate::media::AssetDrag,
        cx: &mut Context<Self>,
    ) {
        self.finish_macro_rename(cx);
        let workspace = self.workspace(cx);
        let mut fields = json!({"targetId": drag.id});
        if let Some(settings) = &drag.video_settings {
            fields["details"] = settings.clone();
        }
        self.save_change(
            macros::drop_media(
                &Library::of(&workspace),
                &self.active_collection(cx),
                target,
                action("media", fields),
            ),
            cx,
        );
    }

    pub(super) fn draggable_macro(
        &self,
        row: Stateful<gpui::Div>,
        id: &str,
        title: &str,
        collection: &str,
    ) -> Stateful<gpui::Div> {
        let drag = MacroDrag {
            id: id.to_owned(),
            collection: collection.to_owned(),
        };
        let preview = MessageDrag {
            id: id.to_owned(),
            title: title.to_owned(),
        };
        row.on_drag(drag, move |_, _, _, cx| cx.new(|_| preview.clone()))
    }

    pub(super) fn macro_reordering(
        &self,
        list: Stateful<gpui::Div>,
        tiles: &media_drop::List,
        cx: &Context<Self>,
    ) -> Stateful<gpui::Div> {
        let moving = tiles.clone();
        let dropping = tiles.clone();
        list.on_drag_move::<MacroDrag>(cx.listener(
            move |this, event: &DragMoveEvent<MacroDrag>, _, cx| {
                let drag = event.drag(cx);
                let next = moving.insertion(event.event.position).filter(|(id, _)| {
                    id != &drag.id && this.active_collection(cx) == drag.collection
                });
                if this.macro_drop != next {
                    this.macro_drop = next;
                    cx.notify();
                }
            },
        ))
        .on_drop::<MacroDrag>(cx.listener(move |this, drag: &MacroDrag, window, cx| {
            cx.stop_propagation();
            this.macro_drop = None;
            cx.notify();
            let Some((target, after)) = dropping.insertion(window.mouse_position()) else {
                return;
            };
            if this.active_collection(cx) != drag.collection {
                return;
            }
            let workspace = this.workspace(cx);
            match macros::reorder(
                &Library::of(&workspace),
                &drag.id,
                &target,
                after,
                &drag.collection,
            ) {
                Ok(Some(change)) => this.save_change(Ok(change), cx),
                Ok(None) => {}
                Err(error) => this.save_change(Err(error), cx),
            }
        }))
    }

    pub(super) fn create_macro(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_macro_rename(cx);
        let workspace = self.workspace(cx);
        let library = Library::of(&workspace);
        let prepared = macros::ensure_default(&library, true, &uuid::Uuid::new_v4().to_string());
        let prepared_library = Library {
            macros: prepared
                .as_ref()
                .map_or(library.macros, |change| &change.macros),
            collections: prepared
                .as_ref()
                .and_then(|change| change.collections.as_deref())
                .unwrap_or(library.collections),
        };
        let active = macros::active_collection(prepared_library.collections, &self.collection);
        let (id, entry) = macros::new_macro(
            Runtime::translator(cx).t("automation.macros.new"),
            &active,
            vec![],
        );
        let mut change = macros::save(&prepared_library, &entry, validate::canonical_shortcut);
        if change.collections.is_none() {
            change.collections = prepared.and_then(|change| change.collections);
        }
        self.save_change(Ok(change), cx);
        self.rename_macro(&id, window, cx);
    }

    pub(super) fn rename_macro(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .macro_rename
            .as_ref()
            .is_some_and(|rename| rename.id == id)
        {
            return;
        }
        self.finish_macro_rename(cx);
        let workspace = self.workspace(cx);
        let Some(title) = Library::of(&workspace)
            .macros
            .iter()
            .find(|entry| entry["id"] == id)
            .and_then(|entry| entry["title"].as_str())
        else {
            return;
        };
        if let Some(index) = self.rows(cx).0.iter().position(|(row, _)| row == id) {
            self.macro_scroll.scroll_to_item(index);
        }
        let input = orbit_ui::controls::input_state(title, window, cx);
        let submit = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.finish_macro_rename(cx);
            }
        });
        let focus = input.read(cx).focus_handle(cx);
        let blur = cx.on_blur(&focus, window, |this, _, cx| this.finish_macro_rename(cx));
        self.macro_rename = Some(MacroRename {
            id: id.to_owned(),
            input: input.clone(),
            _submit: submit,
            _blur: blur,
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    pub(super) fn finish_macro_rename(&mut self, cx: &mut Context<Self>) {
        let Some(rename) = self.macro_rename.take() else {
            return;
        };
        let name = rename.input.read(cx).value().trim().to_owned();
        if !name.is_empty() {
            let workspace = self.workspace(cx);
            if Library::of(&workspace)
                .macros
                .iter()
                .any(|entry| entry["id"] == rename.id && entry["title"] != name)
            {
                self.change_macro(&rename.id, cx, move |entry| entry["title"] = json!(name));
            }
        }
        cx.notify();
    }

    fn change_macro(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Value) + 'static,
    ) {
        self.macro_edits.push_back((id.to_owned(), Box::new(edit)));
        self.apply_macro_edits(cx);
    }

    /// Applies the waiting edits one save at a time: a save replaces every macro, so an edit that started from
    /// the macros before the previous save would undo it.
    pub(super) fn apply_macro_edits(&mut self, cx: &mut Context<Self>) {
        while self.macro_saves == 0 {
            let Some((id, edit)) = self.macro_edits.pop_front() else {
                return;
            };
            let workspace = self.workspace(cx);
            let library = Library::of(&workspace);
            let Some(mut entry) = library
                .macros
                .iter()
                .find(|entry| entry["id"] == id)
                .cloned()
            else {
                continue;
            };
            edit(&mut entry);
            self.save_change(
                Ok(macros::save(&library, &entry, validate::canonical_shortcut)),
                cx,
            );
        }
    }

    pub(crate) fn update_media_action(
        &mut self,
        edit: &crate::media::MacroMedia,
        cx: &mut Context<Self>,
    ) {
        let edited = edit.action.clone();
        let store = move |entry: &mut Value| {
            if let Some(index) = media_menu::action_index(entry, &edited["id"]) {
                let action = &mut entry["actions"][index];
                if action["targetId"] == edited["targetId"] {
                    *action = edited;
                }
            }
        };
        match &edit.owner {
            crate::media::ActionOwner::Macro(id) => self.change_macro(id, cx, store),
            crate::media::ActionOwner::Slide { item, slide } => {
                crate::cues::edit_slides(&self.runtime, item, cx, |slides| {
                    if let Some(entry) = slides.iter_mut().find(|entry| entry["id"] == *slide) {
                        store(entry);
                    }
                })
            }
        }
    }

    fn remove_macro_action(&mut self, id: &str, action_id: &str, cx: &mut Context<Self>) {
        let action_id = action_id.to_owned();
        self.change_macro(id, cx, move |entry| {
            if let Some(actions) = entry["actions"].as_array_mut() {
                actions.retain(|action| action["id"] != action_id);
            }
        });
    }

    pub fn apply_palette_action(
        &mut self,
        id: &str,
        choice: action_palette::Choice,
        cx: &mut Context<Self>,
    ) {
        let action = choice.draft();
        if matches!(choice, action_palette::Choice::Clear(_)) {
            self.append_macro_action(id, action, cx);
        } else {
            self.macro_editor(
                id,
                MacroEditor::Action(action["id"].clone(), Some(choice)),
                Some(action),
                cx,
            );
        }
    }

    fn append_macro_action(&mut self, id: &str, action: Value, cx: &mut Context<Self>) {
        let facts = super::super::facts(&self.runtime, cx);
        if let Some(error) = validate::action_error(&action, &facts, id) {
            self.status = error;
            cx.notify();
            return;
        }
        self.change_macro(id, cx, move |entry| {
            let mut actions = entry["actions"].as_array().cloned().unwrap_or_default();
            macros::insert_action(&mut actions, action);
            entry["actions"] = json!(actions);
        });
    }

    fn macro_editor(
        &mut self,
        id: &str,
        mode: MacroEditor,
        add: Option<Value>,
        cx: &mut Context<Self>,
    ) {
        self.autosave_message(cx);
        self.close_editor();
        let workspace = self.workspace(cx);
        let Some(saved) = Library::of(&workspace)
            .macros
            .iter()
            .find(|entry| entry["id"] == id)
            .cloned()
        else {
            cx.notify();
            return;
        };
        let mut draft = saved.clone();
        if let Some(action) = add {
            let mut actions = draft["actions"].as_array().cloned().unwrap_or_default();
            macros::insert_action(&mut actions, action);
            draft["actions"] = json!(actions);
        }
        self.form.reset(draft.clone());
        self.macro_popup = Some(MacroPopup {
            macro_id: id.to_owned(),
            mode,
            saved,
            opened: draft,
            error: String::new(),
            focus: true,
        });
        cx.notify();
    }

    /// Saves what the popover edits and closes it. A new action that was left without its target is dropped;
    /// any other invalid value keeps the popover open with the reason.
    fn apply_macro_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(popup) = &self.macro_popup else {
            return;
        };
        let (id, draft) = (popup.macro_id.clone(), self.form.draft.clone());
        if draft == popup.saved {
            self.dismiss_macro_popup(window, cx);
            return;
        }
        let action_id = match &popup.mode {
            MacroEditor::Icon => {
                self.dismiss_macro_popup(window, cx);
                self.change_macro(&id, cx, move |entry| {
                    for key in ["imageType", "imageData"] {
                        super::super::form::set(entry, key, draft[key].clone());
                    }
                });
                return;
            }
            MacroEditor::Action(action_id, _) | MacroEditor::MediaNumber(action_id, _) => action_id,
        };
        let find = |entry: &Value| {
            entry["actions"]
                .as_array()
                .and_then(|actions| actions.iter().find(|action| action["id"] == *action_id))
                .cloned()
        };
        let Some(action) = find(&draft) else {
            return;
        };
        let new = find(&popup.saved).is_none();
        let untouched = draft == popup.opened;
        let facts = super::super::facts(&self.runtime, cx);
        if let Some(error) = validate::action_error(&action, &facts, &id) {
            if untouched {
                self.dismiss_macro_popup(window, cx);
            } else if let Some(popup) = &mut self.macro_popup {
                popup.error = error;
                cx.notify();
            }
            return;
        }
        self.dismiss_macro_popup(window, cx);
        self.change_macro(&id, cx, move |entry| {
            let mut actions = entry["actions"].as_array().cloned().unwrap_or_default();
            if new {
                macros::insert_action(&mut actions, action);
            } else if let Some(known) = actions.iter_mut().find(|known| known["id"] == action["id"])
            {
                *known = action;
            }
            entry["actions"] = json!(actions);
        });
    }

    fn dismiss_macro_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_editor();
        window.focus(&self.macro_focus, cx);
        cx.notify();
    }

    /// The popover at the macro in row `index`, opening away from the nearest window edge.
    pub(super) fn macro_popup_view(
        &mut self,
        index: usize,
        table: bool,
        workspace: &impl orbit_host::WorkspaceRead,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let popup = self.macro_popup.as_mut()?;
        let (mode, error) = (popup.mode.clone(), popup.error.clone());
        if std::mem::take(&mut popup.focus) {
            window.focus(&self.macro_popup_focus, cx);
        }
        let above = self
            .macro_scroll
            .bounds_for_item(index)
            .is_some_and(|bounds| {
                bounds.center().y + self.macro_scroll.offset().y
                    > window.viewport_size().height / 2.
            });
        let fields = self.macro_editor_fields(mode, workspace, window, cx);
        let theme = *cx.theme();
        let m = theme.metrics;
        let panel = div()
            .debug_selector(|| "macro-popover".into())
            .track_focus(&self.macro_popup_focus)
            .w(m.control_height * 11.)
            .p(m.space_sm)
            .bg(theme.colors.popover_bg)
            .border_1()
            .border_color(theme.colors.border)
            .rounded(m.radius_md)
            .child(fields)
            .when(!error.is_empty(), |panel| {
                panel.child(
                    div()
                        .pt(m.space_xs)
                        .text_size(m.font_sm)
                        .text_color(theme.colors.warning)
                        .child(Runtime::translator(cx).t(&error)),
                )
            });
        let popover = Popover::new("macro-popover", div().size_0())
            .anchor(if above {
                gpui::Anchor::BottomCenter
            } else {
                gpui::Anchor::TopCenter
            })
            .pointer()
            .content(panel)
            .on_outside_press(
                cx.processor(|this, _, window, cx| this.apply_macro_popup(window, cx)),
            )
            .on_dismiss(cx.processor(|this, _, window, cx| this.dismiss_macro_popup(window, cx)));
        Some(
            div()
                .absolute()
                .when_else(above, |at| at.top_0(), |at| at.bottom_0())
                .when_else(
                    table,
                    |at| at.left(m.control_height),
                    |at| at.left(gpui::relative(0.5)),
                )
                .child(popover),
        )
    }

    fn macro_editor_fields(
        &mut self,
        mode: MacroEditor,
        workspace: &impl orbit_host::WorkspaceRead,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let t = Runtime::translator(cx);
        let draft = self.form.draft.clone();
        let mut body = div().flex().flex_col().gap(cx.theme().metrics.space_xs);
        match &mode {
            MacroEditor::Icon => {
                let spec = editors::macro_icon_spec(&draft, t);
                body.child(self.form.field("editor", &spec, draft_form, window, cx))
                    .child(self.image_row(&draft, t, cx))
            }
            MacroEditor::Action(id, choice) => {
                let Some((index, action)) = draft["actions"].as_array().and_then(|actions| {
                    actions
                        .iter()
                        .enumerate()
                        .find(|(_, action)| action["id"] == *id)
                }) else {
                    return body;
                };
                let path = format!("actions.{index}");
                let macro_id = draft["id"].as_str().unwrap_or("");
                let mut specs = match choice {
                    Some(choice) => choice.specs(&path, action, workspace, macro_id, t),
                    None => action_list::specs(&path, action, workspace, macro_id, t),
                };
                specs.retain(|spec| spec.path != format!("{path}.type"));
                if matches!(action["type"].as_str(), Some("clear" | "clear-group")) {
                    specs.retain(|spec| {
                        !spec.path.ends_with(".targetId") && !spec.path.ends_with(".targetLayer")
                    });
                    specs.insert(0, clear_target_spec(&path, action, workspace, t));
                }
                for spec in &specs {
                    if action["type"] == "timer" && spec.path == format!("{path}.delaySeconds") {
                        body = body.child(
                            self.timer_configuration_fields(&path, action, workspace, window, cx),
                        );
                    }
                    body = body.child(self.form.field("editor", spec, draft_form, window, cx));
                }
                body
            }
            MacroEditor::MediaNumber(id, field) => {
                let Some(index) = media_menu::action_index(&draft, id) else {
                    return body;
                };
                let spec = super::super::form::Spec::new(
                    format!(
                        "actions.{index}.details.mediaTransport.loopOptions.{}",
                        field.transport_key()
                    ),
                    t.t(field.label()),
                    super::super::form::Kind::Number,
                );
                body.child(self.form.field("editor", &spec, draft_form, window, cx))
            }
        }
    }

    /// Whether the action configures the timer before it controls it, and that configuration.
    fn timer_configuration_fields(
        &mut self,
        path: &str,
        action: &Value,
        workspace: &impl orbit_host::WorkspaceRead,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = *cx.theme();
        let m = theme.metrics;
        let t = Runtime::translator(cx);
        let configuration = &action["details"]["configuration"];
        let path = format!("{path}.details.configuration");
        let definition = workspace["countdownTimers"]
            .as_array()
            .and_then(|timers| {
                timers
                    .iter()
                    .find(|timer| timer["id"] == action["targetId"])
            })
            .map(editors::timer_action_configuration);
        let mut section = div().flex().flex_col().gap(m.space_xs).child(
            CheckboxField::new(
                "macro-timer-configuration",
                t.t("playlistHeader.setConfiguration"),
                configuration.is_object(),
            )
            .disabled(definition.is_none())
            .on_change({
                let path = path.clone();
                cx.processor(move |this, enabled, _, cx| {
                    let value = definition.clone().filter(|_| enabled);
                    this.form.set(&path, value.unwrap_or(Value::Null));
                    this.form.refresh();
                    cx.notify();
                })
            }),
        );
        if configuration.is_object() {
            let mut fields = div()
                .flex()
                .flex_col()
                .gap(m.space_xs)
                .p(m.space_xs)
                .border_1()
                .border_color(theme.colors.border)
                .rounded(m.radius_sm);
            let mut specs =
                editors::timer_specs_at(configuration, &format!("{path}."), t).into_iter();
            while let Some(spec) = specs.next() {
                let field = self.form.field("editor", &spec, draft_form, window, cx);
                if !spec.path.ends_with(".targetTimeSeconds") {
                    fields = fields.child(field);
                    continue;
                }
                // The clock period follows its time on the same row.
                let period = specs
                    .next()
                    .map(|period| self.form.field("editor", &period, draft_form, window, cx));
                fields = fields.child(
                    div()
                        .flex()
                        .gap(m.space_xs)
                        .child(div().flex_1().min_w_0().child(field))
                        .children(
                            period.map(|period| div().w(m.control_height * 3.).child(period)),
                        ),
                );
            }
            section = section.child(fields);
        }
        section
    }

    pub(super) fn render_macro_menu(
        &self,
        workspace: &impl orbit_host::WorkspaceRead,
        cx: &Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let (id, position) = self.macro_menu.as_ref()?;
        let owner = cx.weak_entity();
        let t = Runtime::translator(cx);
        let can_paste = self.clipboard.as_ref().is_some_and(|clipboard| {
            clipboard.workspace == self.runtime.content.read(cx).workspace_path
        });
        let paste = || {
            command(&owner, t.t("common.paste"), Self::paste_macro)
                .meta(primary_shortcut("V"))
                .disabled(!can_paste)
        };
        let library = Library::of(workspace);
        let entry = id
            .as_ref()
            .and_then(|id| library.macros.iter().find(|entry| entry["id"] == *id));
        let item = |label: String, act: fn(&mut Panels, &str, &mut Context<Panels>)| {
            let Some(target) = id.clone().filter(|_| entry.is_some()) else {
                return MenuItem::new(label).disabled(true);
            };
            command(&owner, label, move |this, cx| act(this, &target, cx))
        };
        let mut entries = if let (Some(id), Some(entry)) = (id, entry) {
            let membership = |move_to: bool| {
                library
                    .collections
                    .iter()
                    .filter_map(|collection| {
                        let destination = collection["id"].as_str()?;
                        let memberships = entry["collectionIds"].as_array();
                        let already =
                            memberships.is_some_and(|ids| ids.iter().any(|id| id == destination));
                        let disabled =
                            already && (!move_to || memberships.is_some_and(|ids| ids.len() == 1));
                        let (id, destination) = (id.clone(), destination.to_owned());
                        Some(
                            command(
                                &owner,
                                target_name(collection).to_owned(),
                                move |this, cx| {
                                    let destination = destination.clone();
                                    this.change_macro(&id, cx, move |entry| {
                                        let mut memberships = if move_to {
                                            Vec::new()
                                        } else {
                                            entry["collectionIds"]
                                                .as_array()
                                                .cloned()
                                                .unwrap_or_default()
                                        };
                                        memberships.push(json!(destination));
                                        entry["collectionIds"] = json!(memberships);
                                    });
                                },
                            )
                            .disabled(disabled)
                            .into(),
                        )
                    })
                    .collect()
            };
            let color_label = t.t("media.markers.changeColor");
            let color_owner = owner.clone();
            let color_id = id.clone();
            let color = ColorPicker::new(
                "macro-menu-color",
                color_label.clone(),
                entry["color"].as_str().unwrap_or("transparent"),
            )
            .compact()
            .close_on_selection()
            .on_change(move |color, _, cx| {
                let _ = color_owner.update(cx, |this, cx| {
                    this.change_macro(&color_id, cx, move |entry| entry["color"] = json!(color));
                });
            });
            let startup = entry["triggerOnStartup"] == true;
            let mut entries = vec![
                submenu(t.t("automation.macros.addTo"), membership(false)),
                submenu(t.t("automation.macros.moveTo"), membership(true)),
                MenuEntry::Separator,
                MenuItem::new(t.t("common.rename"))
                    .on_click({
                        let owner = owner.clone();
                        let id = id.clone();
                        move |_, window, cx| {
                            let _ = owner.update(cx, |this, cx| this.rename_macro(&id, window, cx));
                        }
                    })
                    .into(),
                MenuEntry::Control {
                    label: color_label.into(),
                    control: div()
                        .debug_selector(|| "macro-menu-color-picker".into())
                        .child(color)
                        .into_any_element(),
                },
                item(t.t("automation.macros.changeIcon"), |this, id, cx| {
                    this.macro_editor(id, MacroEditor::Icon, None, cx)
                })
                .into(),
                item(t.t("automation.macros.startup"), |this, id, cx| {
                    this.change_macro(id, cx, |entry| {
                        entry["triggerOnStartup"] = json!(entry["triggerOnStartup"] != true);
                    })
                })
                .checked(startup)
                .into(),
                MenuEntry::Separator,
            ];
            entries.extend(self.macro_action_entries(id, workspace, cx));
            let mut edits = Vec::new();
            let mut removals = Vec::new();
            let actions = entry["actions"].as_array().map_or(&[][..], Vec::as_slice);
            for (index, action) in actions.iter().enumerate() {
                let Some(action_id) = action["id"].as_str() else {
                    continue;
                };
                let name = action_name(action, workspace, t);
                let icon = action_icon(action, workspace);
                if action["type"] == "media" {
                    edits.extend(
                        media_menu::entry(id, action, icon, workspace, cx)
                            .map(|edit| (index, edit)),
                    );
                } else {
                    let (edit_id, edit_action) = (id.clone(), json!(action_id));
                    edits.push((
                        index,
                        command(
                            &owner,
                            t.format("cue.menu.editAction", &[("name", &name)]),
                            move |this, cx| {
                                this.macro_editor(
                                    &edit_id,
                                    MacroEditor::Action(edit_action.clone(), None),
                                    None,
                                    cx,
                                );
                            },
                        )
                        .icon(icon)
                        .into(),
                    ));
                }
                let (id, action_id) = (id.clone(), action_id.to_owned());
                removals.push(
                    command(&owner, name, move |this, cx| {
                        this.remove_macro_action(&id, &action_id, cx)
                    })
                    .icon(icon)
                    .into(),
                );
            }
            if !removals.is_empty() {
                removals.push(MenuEntry::Separator);
                removals.push(
                    item(t.t("automation.macros.removeAllActions"), |this, id, cx| {
                        this.change_macro(id, cx, |entry| entry["actions"] = json!([]))
                    })
                    .into(),
                );
                entries.push(MenuEntry::Separator);
                let ids: std::rc::Rc<[Value]> =
                    actions.iter().map(|action| action["id"].clone()).collect();
                entries.extend(edits.into_iter().map(|(index, edit): (usize, MenuEntry)| {
                    let (owner, id, ids) = (owner.clone(), id.clone(), ids.clone());
                    edit.reorder(index, move |from, to, cx| {
                        let (moved, target) = (ids[from].clone(), ids[to].clone());
                        let _ = owner.update(cx, |this, cx| {
                            this.change_macro(&id, cx, move |entry| {
                                macros::move_action(entry, &moved, &target)
                            })
                        });
                    })
                }));
                entries.push(MenuEntry::Separator);
                entries.push(submenu(t.t("automation.macros.removeActions"), removals));
            }
            entries
        } else {
            [
                "common.rename",
                "media.markers.changeColor",
                "automation.macros.changeIcon",
                "automation.macros.startup",
            ]
            .map(|key| MenuItem::new(t.t(key)).disabled(true).into())
            .into_iter()
            .collect()
        };
        entries.extend([
            MenuEntry::Separator,
            item(t.t("common.cut"), |this, id, cx| {
                this.copy_macro(id, true, cx)
            })
            .meta(primary_shortcut("X"))
            .into(),
            item(t.t("common.copy"), |this, id, cx| {
                this.copy_macro(id, false, cx)
            })
            .meta(primary_shortcut("C"))
            .into(),
            paste().into(),
            item(t.t("common.duplicate"), Self::duplicate_macro)
                .meta(primary_shortcut("D"))
                .into(),
            MenuEntry::Separator,
            item(t.t("common.delete"), Self::delete)
                .meta("Delete")
                .into(),
        ]);
        let menu = ContextMenu::new("macro-context", *position, entries, move |_, _, cx| {
            let _ = owner.update(cx, |this, cx| {
                this.macro_menu = None;
                cx.notify();
            });
        });
        let id = id.clone();
        Some(
            div()
                .id("macro-context-keys")
                .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if event.is_held || orbit_ui::controls::text_entry_focused(window) {
                        return;
                    }
                    let keys = &event.keystroke.modifiers;
                    let primary = if cfg!(target_os = "macos") {
                        keys.platform && !keys.control
                    } else {
                        keys.control && !keys.platform
                    };
                    if keys.alt || keys.shift {
                        return;
                    }
                    match (event.keystroke.key.as_str(), primary, id.as_deref()) {
                        ("x", true, Some(id)) => this.copy_macro(id, true, cx),
                        ("c", true, Some(id)) => this.copy_macro(id, false, cx),
                        ("v", true, _) if can_paste => this.paste_macro(cx),
                        ("d", true, Some(id)) => this.duplicate_macro(id, cx),
                        ("delete", false, Some(id)) if !keys.control && !keys.platform => {
                            this.delete(id, cx)
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                    this.macro_menu = None;
                    cx.notify();
                }))
                .child(menu)
                .into_any_element(),
        )
    }

    fn macro_action_entries(
        &self,
        id: &str,
        workspace: &impl orbit_host::WorkspaceRead,
        cx: &Context<Self>,
    ) -> [MenuEntry; 2] {
        let owner = cx.weak_entity();
        let t = Runtime::translator(cx);
        let add = |label: String, kind: &'static str, fields: Value, configure: bool| {
            let id = id.to_owned();
            command(&owner, label, move |this, cx| {
                let action = action(kind, fields.clone());
                if configure {
                    this.macro_editor(
                        &id,
                        MacroEditor::Action(action["id"].clone(), None),
                        Some(action),
                        cx,
                    );
                    return;
                }
                this.append_macro_action(&id, action, cx);
            })
            .into()
        };
        let targets = |kind, configure| -> Vec<MenuEntry> {
            validate::target_options(workspace, kind, id)
                .iter()
                .map(|entry| {
                    add(
                        target_name(entry).to_owned(),
                        kind,
                        json!({"targetId": entry["id"]}),
                        configure,
                    )
                })
                .collect()
        };
        let libraries = workspace["mediaLibraries"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let media = workspace["media"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let graphics = || {
            libraries
                .iter()
                .filter(|entry| entry["type"] == "playlist" && entry["mediaType"] == "graphics")
                .filter_map(|library| {
                    let id = library["id"].as_str()?;
                    let entries = crate::media::model::selection(media, libraries, false, id)
                        .into_iter()
                        .map(|asset| {
                            add(
                                target_name(asset).to_owned(),
                                "media",
                                json!({"targetId": asset["id"]}),
                                false,
                            )
                        })
                        .collect::<Vec<_>>();
                    (!entries.is_empty()).then(|| submenu(target_name(library).to_owned(), entries))
                })
                .collect()
        };
        let mut categories = Vec::new();
        for (kind, label) in action_list::MENU_CATEGORIES {
            if kind == "playlist" {
                categories.extend([
                    submenu(t.t("automation.macros.mediaPlaylist"), graphics()),
                    submenu(
                        t.t("automation.macros.audioPlaylist"),
                        targets("audio-playlist", false),
                    ),
                ]);
                continue;
            }
            let entries = match kind {
                "clear" => {
                    let mut entries = vec![submenu(
                        t.t("clearGroups.title"),
                        targets("clear-group", false),
                    )];
                    entries.push(MenuEntry::Separator);
                    entries.extend(action_palette::clear_layers().map(|(layer, label, _)| {
                        add(t.t(label), "clear", json!({"targetLayer": layer}), false)
                    }));
                    entries
                }
                "capture" => vec![add(
                    t.t("automation.macros.addActionCategory.capture"),
                    kind,
                    json!({"details":{"start":{"presetIdentification":""}}}),
                    true,
                )],
                _ => targets(
                    kind,
                    matches!(
                        kind,
                        "timer" | "prop" | "message" | "audio-input" | "video-input"
                    ),
                ),
            };
            categories.push(submenu(t.t(label), entries));
            if kind == "stage" {
                categories.push(submenu(
                    t.t("automation.macros.slideDestination"),
                    action_list::SLIDE_DESTINATIONS
                        .into_iter()
                        .map(|(value, label)| {
                            add(
                                t.t(label),
                                "slide-destination",
                                json!({"value": value}),
                                false,
                            )
                        })
                        .collect(),
                ));
            }
        }
        categories.push(MenuEntry::Separator);
        let id = id.to_owned();
        categories.push(
            command(&owner, t.t("cue.menu.actionPalette"), move |_, cx| {
                cx.emit(action_palette::Request::Open(
                    action_palette::Target::Macro(id.clone()),
                ));
            })
            .into(),
        );
        [
            submenu(t.t("automation.macros.addActionMenu"), categories),
            submenu(t.t("cue.menu.addMediaAction"), targets("media", false)),
        ]
    }
}
