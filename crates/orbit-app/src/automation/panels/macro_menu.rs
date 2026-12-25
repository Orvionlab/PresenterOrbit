use super::*;
use gpui::{DragMoveEvent, Focusable, Stateful, Subscription, WeakEntity};
use orbit_ui::controls::{ColorPicker, ContextMenu, MenuEntry, MenuItem};

#[path = "macro_media_menu.rs"]
mod media_menu;

#[derive(Clone)]
pub(super) enum MacroEditor {
    Icon,
    Action(Value, Option<action_palette::Choice>),
    MediaNumber(Value, crate::media::video_loop::LoopNumber),
}

pub(super) struct MacroRename {
    pub id: String,
    pub input: Entity<InputState>,
    _submit: Subscription,
    _blur: Subscription,
}

#[derive(Clone)]
struct MacroDrag {
    id: String,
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
        if let Some((_, layer)) = CLEAR_CHOICES
            .iter()
            .find(|(value, _)| action["targetLayer"] == *value)
        {
            return format!("{} / {}", t.t(label), t.t(layer));
        }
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

const CLEAR_CHOICES: [(&str, &str); 7] = [
    ("audio", "automation.macros.clearAudio"),
    ("background", "automation.macros.addActionCategory.media"),
    ("video-input", "clearGroups.layer.video-input"),
    ("prop", "clearGroups.layer.prop"),
    ("slide", "automation.macros.clearSlide"),
    ("messages", "clearGroups.layer.messages"),
    ("announcements", "clearGroups.layer.announcements"),
];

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

    fn change_macro(&mut self, id: &str, cx: &mut Context<Self>, edit: impl FnOnce(&mut Value)) {
        let workspace = self.workspace(cx);
        let library = Library::of(&workspace);
        let Some(mut entry) = library
            .macros
            .iter()
            .find(|entry| entry["id"] == id)
            .cloned()
        else {
            return;
        };
        edit(&mut entry);
        self.save_change(
            Ok(macros::save(&library, &entry, validate::canonical_shortcut)),
            cx,
        );
    }

    pub(crate) fn update_media_action(
        &mut self,
        edit: &crate::media::MacroMedia,
        cx: &mut Context<Self>,
    ) {
        self.change_macro(&edit.macro_id, cx, |entry| {
            if let Some(index) = media_menu::action_index(entry, &edit.action["id"]) {
                let action = &mut entry["actions"][index];
                if action["targetId"] == edit.action["targetId"] {
                    *action = edit.action.clone();
                }
            }
        });
    }

    fn remove_macro_action(&mut self, id: &str, action_id: &str, cx: &mut Context<Self>) {
        self.change_macro(id, cx, |entry| {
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
        self.change_macro(id, cx, |entry| {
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
        self.edit(id, cx);
        if self.form.draft["id"] != id {
            return;
        }
        if let Some(action) = add {
            let mut actions = self.form.draft["actions"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            macros::insert_action(&mut actions, action);
            self.form.set("actions", json!(actions));
        }
        self.macro_editor = Some(mode);
        cx.notify();
    }

    pub(super) fn macro_editor_fields(
        &mut self,
        mode: MacroEditor,
        draft: &Value,
        workspace: &impl orbit_host::WorkspaceRead,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = Runtime::translator(cx);
        let (title, specs) = match &mode {
            MacroEditor::Icon => (
                "automation.macros.changeIcon",
                editors::macro_specs(draft, &[], t)
                    .into_iter()
                    .filter(|spec| spec.path == "imageType")
                    .collect(),
            ),
            MacroEditor::Action(id, choice) => {
                let specs = draft["actions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .find(|(_, action)| action["id"] == *id)
                    .map_or_else(Vec::new, |(index, action)| {
                        let path = format!("actions.{index}");
                        let id = draft["id"].as_str().unwrap_or("");
                        match choice {
                            Some(choice) => choice.specs(&path, action, workspace, id, t),
                            None => action_list::specs(&path, action, workspace, id, t),
                        }
                    });
                ("automation.macros.action", specs)
            }
            MacroEditor::MediaNumber(id, field) => (
                field.title(),
                media_menu::action_index(draft, id).map_or_else(Vec::new, |index| {
                    vec![super::super::form::Spec::new(
                        format!(
                            "actions.{index}.details.mediaTransport.loopOptions.{}",
                            field.transport_key()
                        ),
                        t.t(field.label()),
                        super::super::form::Kind::Number,
                    )]
                }),
            ),
        };
        let mut body = div()
            .id("automation-editor")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(cx.theme().metrics.space_xs)
            .p(cx.theme().metrics.space_xs)
            .child(PanelHeader::new(t.t(title)));
        for spec in &specs {
            body = body.child(self.form.field("editor", spec, draft_form, window, cx));
        }
        if matches!(mode, MacroEditor::Icon) {
            body = body.child(self.image_row(draft, t, cx));
        }
        body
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
                                    this.change_macro(&id, cx, |entry| {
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
                    this.change_macro(&color_id, cx, |entry| entry["color"] = json!(color));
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
            for action in entry["actions"].as_array().into_iter().flatten() {
                if action["type"] == "media" {
                    entries.extend(
                        media_menu::entries(id, action, workspace, cx)
                            .into_iter()
                            .flatten(),
                    );
                    continue;
                }
                let Some(action_id) = action["id"].as_str() else {
                    continue;
                };
                let name = action_name(action, workspace, t);
                let (id, action_id) = (id.clone(), action_id.to_owned());
                let (edit_id, edit_action) = (id.clone(), json!(action_id));
                entries.push(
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
                    .into(),
                );
                entries.push(
                    command(
                        &owner,
                        t.format("cue.menu.removeAction", &[("name", &name)]),
                        move |this, cx| this.remove_macro_action(&id, &action_id, cx),
                    )
                    .into(),
                );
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
                    entries.extend(CLEAR_CHOICES.into_iter().map(|(layer, label)| {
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
