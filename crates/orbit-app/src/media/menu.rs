use super::*;
use orbit_ui::controls::{ContextMenu, MenuEntry, MenuItem};

/// Shows the file selected in the file manager of the operating system.
pub(crate) fn reveal_asset(runtime: &Runtime, path: String, cx: &mut gpui::App) {
    let runtime = runtime.clone();
    // The Windows shell accepts neither a verbatim prefix nor forward slashes.
    let path = if cfg!(windows) {
        orbit_host::strip_windows_verbatim_prefix(&path).replace('/', "\\")
    } else {
        path
    };
    let path = std::path::PathBuf::from(path);
    cx.spawn(async move |cx| {
        let file = path.clone();
        let found = cx.background_spawn(async move { file.metadata() }).await;
        cx.update(|cx| match found {
            Ok(_) => cx.reveal_path(&path),
            Err(error) => {
                crate::cues::actions::error(&runtime, cx, format!("{}: {error}", path.display()))
            }
        });
    })
    .detach();
}

#[derive(Clone, Default)]
pub(super) struct DeleteTargets {
    media: HashSet<String>,
    can_trash: bool,
    pub(super) backgrounds: HashSet<String>,
}

impl DeleteTargets {
    pub(super) fn contains(&self, item: &Value) -> bool {
        let id = text(item, "id");
        self.media.contains(id) || self.backgrounds.contains(id)
    }
}

fn copy_title(title: &str, names: &mut HashSet<String>) -> String {
    let name = crate::collections::model::available_copy_name(title, |candidate| {
        names.contains(candidate)
    });
    names.insert(name.clone());
    name
}

impl MediaBin {
    pub(crate) fn edit_focused(
        &mut self,
        action: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.graphics_items_focus.contains_focused(window, cx) {
            self.audio = false;
        } else if self.audio_items_focus.contains_focused(window, cx) {
            self.audio = true;
        } else {
            return false;
        }
        if self.rename.is_none() && !orbit_ui::controls::text_entry_focused(window) {
            self.menu_action(action, cx);
        }
        true
    }

    fn selected_items(&self) -> impl Iterator<Item = &Value> {
        self.selected_items_in(self.audio)
    }

    pub(super) fn selected_items_in(&self, audio: bool) -> impl Iterator<Item = &Value> {
        let (rows, visible) = if audio {
            (&self.audio_rows, &self.audio_visible)
        } else {
            (&self.rows, &self.visible)
        };
        visible
            .iter()
            .map(|&index| &rows[index])
            .filter(move |item| {
                let id = text(item, "id");
                if audio {
                    self.audio_item_selection.contains(id)
                        || self.audio_item_selection.is_empty() && id == self.selected
                } else {
                    self.graphics_selected.contains(id)
                }
            })
    }

    pub(super) fn selected_ids(&self) -> Vec<String> {
        self.selected_items()
            .map(|item| text(item, "id").to_owned())
            .collect()
    }

    fn duplicate_selected(&mut self, cx: &mut Context<Self>) {
        let mut media = Vec::new();
        let mut backgrounds = Vec::new();
        let mut names: HashSet<_> = self
            .media
            .iter()
            .map(|item| text(item, "title").trim().to_owned())
            .collect();
        let mut background_names: HashSet<_> = self
            .backgrounds
            .iter()
            .map(|item| text(item, "name").trim().to_owned())
            .collect();
        for item in self.selected_items() {
            let mut copy = item.clone();
            copy["id"] = json!(uuid::Uuid::new_v4().to_string());
            if item["type"] == "background" {
                copy["name"] = json!(copy_title(text(item, "name"), &mut background_names));
                if let Some(object) = copy.as_object_mut() {
                    object.remove("type");
                    object.remove("title");
                }
                backgrounds.push(copy);
            } else {
                copy["title"] = json!(copy_title(text(item, "title"), &mut names));
                media.push(copy);
            }
        }
        let audio = self.audio;
        let active = self.active_item(audio);
        let copies: Vec<_> = media
            .iter()
            .map(|item| text(item, "id").to_owned())
            .collect();
        let combined = (!media.is_empty()).then(|| {
            let mut combined = self.media.clone();
            combined.extend(media);
            combined
        });
        self.save_media_edit(combined, None, cx, move |this, cx| {
            this.refresh(cx);
            this.place_new_items(audio, &copies, active, &[], cx);
            if !backgrounds.is_empty() {
                let mut combined = this.backgrounds.clone();
                combined.extend(backgrounds);
                this.runtime.output.update(cx, |output, cx| {
                    output.edit_live(|live| live["backgrounds"] = json!(combined));
                    cx.notify();
                });
            }
        });
    }

    fn request_delete(&mut self, cx: &mut Context<Self>) {
        let mut targets = DeleteTargets::default();
        for item in self.selected_items() {
            let id = text(item, "id").to_owned();
            if item["type"] == "background" {
                targets.backgrounds.insert(id);
            } else {
                targets.media.insert(id);
            }
        }
        if !targets.media.is_empty() || !targets.backgrounds.is_empty() {
            if !targets.media.is_empty() {
                let ids = targets.media.iter().map(String::as_str).collect();
                targets.can_trash =
                    !orbit_host::media_trash_candidates(&self.media, &ids).is_empty();
            }
            self.menu_position = None;
            self.delete_dialog = Some(targets);
            cx.notify();
        }
    }

    pub(super) fn remove_backgrounds(&self, ids: &HashSet<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        self.runtime.output.update(cx, |output, cx| {
            output.edit_live(|live| {
                if let Some(items) = live["backgrounds"].as_array_mut() {
                    items.retain(|item| !item["id"].as_str().is_some_and(|id| ids.contains(id)));
                }
            });
            cx.notify();
        });
    }

    /// Nothing is copied, or the copied media has no playlist to be pasted into.
    pub(super) fn paste_blocked(&self) -> bool {
        self.clipboard.as_ref().is_none_or(|item| {
            matches!(item["type"].as_str(), Some("image" | "video" | "audio"))
                && !model::has_playlist(&self.libraries, item["type"] == "audio")
        })
    }
    pub(super) fn menu_action(&mut self, action: &str, cx: &mut Context<Self>) {
        self.menu_position = None;
        if matches!(action, "delete" | "duplicate") {
            if self.edits_blocked()
                || self.delete_dialog.is_some()
                || self.marquee.is_some()
                || self.workspace.is_empty()
            {
                return;
            }
            if action == "duplicate" {
                self.duplicate_selected(cx);
            } else {
                self.request_delete(cx);
            }
            return;
        }
        let item = self
            .media
            .iter()
            .chain(self.rows.iter())
            .find(|item| item["id"] == self.selected)
            .cloned();
        if action == "paste" && self.paste_blocked() {
            return;
        }
        if action == "copy" || action == "cut" {
            self.clipboard = item.clone();
        }
        if action == "copy" {
            cx.notify();
            return;
        }
        if item
            .as_ref()
            .is_some_and(|item| item["type"] == "background")
            || action == "paste"
                && self
                    .clipboard
                    .as_ref()
                    .is_some_and(|item| item["type"] == "background")
        {
            let mut backgrounds = self.backgrounds.clone();
            match action {
                "cut" => backgrounds.retain(|item| item["id"] != self.selected),
                "paste" => {
                    let Some(mut source) = self.clipboard.clone() else {
                        return;
                    };
                    source["id"] = json!(uuid::Uuid::new_v4().to_string());
                    source["name"] = json!(crate::collections::model::copy_name(
                        text(&source, "name"),
                        &backgrounds
                            .iter()
                            .map(|item| text(item, "name"))
                            .collect::<Vec<_>>()
                    ));
                    if let Some(object) = source.as_object_mut() {
                        object.remove("type");
                        object.remove("title");
                    }
                    backgrounds.push(source);
                }
                _ => return,
            }
            self.runtime.output.update(cx, |output, cx| {
                output.edit_live(|live| live["backgrounds"] = json!(backgrounds));
                cx.notify();
            });
            return;
        }
        let mut media = self.media.clone();
        match action {
            "cut" => media.retain(|item| item["id"] != self.selected),
            "paste" => {
                let Some(mut source) = self.clipboard.clone() else {
                    return;
                };
                source["title"] = json!(crate::collections::model::copy_name(
                    text(&source, "title"),
                    &media
                        .iter()
                        .map(|item| text(item, "title"))
                        .collect::<Vec<_>>()
                ));
                source["id"] = json!(uuid::Uuid::new_v4().to_string());
                if !self.edits_blocked() && !self.workspace.is_empty() {
                    self.add_media(vec![source], cx);
                }
                return;
            }
            "open-location" => {
                let Some(path) =
                    item.and_then(|item| item["sourcePath"].as_str().map(str::to_string))
                else {
                    return;
                };
                reveal_asset(&self.runtime, path, cx);
                return;
            }
            _ => return,
        }
        self.mutate("saveMediaSettings", vec![json!(media)], cx);
    }

    /// Removes the items from the media bin only; their files stay where they are.
    fn remove_media(&mut self, targets: &DeleteTargets, cx: &mut Context<Self>) {
        let media = (!targets.media.is_empty()).then(|| {
            self.media
                .iter()
                .filter(|item| !targets.contains(item))
                .cloned()
                .collect()
        });
        let backgrounds = targets.backgrounds.clone();
        self.save_media_edit(media, None, cx, move |this, cx| {
            this.remove_backgrounds(&backgrounds, cx)
        });
    }

    pub(super) fn render_delete_dialog(&self, cx: &Context<Self>) -> Option<Dialog> {
        let targets = self.delete_dialog.clone()?;
        let owner = cx.weak_entity();
        let t = *cx.global::<Translator>();
        let theme = cx.theme();

        let count = (targets.media.len() + targets.backgrounds.len()).to_string();
        Some(
            Dialog::new(
                "media-delete-dialog",
                t.format("media.delete.title", &[("count", &count)]),
                t.t("common.close"),
                move |_, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.delete_dialog = None;
                        cx.notify();
                    });
                },
            )
            .width(gpui::px(460.))
            .when(!targets.media.is_empty(), |dialog| {
                dialog.child(div().child(t.t(if targets.can_trash {
                    "media.delete.message"
                } else {
                    "media.delete.shared"
                })))
            })
            .child(
                div()
                    .mt(theme.metrics.space_md)
                    .flex()
                    .justify_end()
                    .gap(theme.metrics.space_xs)
                    .child(
                        ActionButton::new("media-delete-cancel", t.t("common.cancel"))
                            .variant(ButtonVariant::Secondary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.delete_dialog = None;
                                cx.notify();
                            })),
                    )
                    .when(targets.can_trash, |row| {
                        row.child(
                            ActionButton::new("media-delete-trash", t.t("media.delete.trash"))
                                .variant(ButtonVariant::Danger)
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.busy || this.workspace.is_empty() {
                                        return;
                                    }
                                    let Some(targets) = this.delete_dialog.take() else {
                                        return;
                                    };
                                    let ids = json!(targets.media);
                                    this.pending_trash = Some(targets);
                                    this.mutate_saved("trashMedia", vec![ids], cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        ActionButton::new("media-delete-remove", t.t("media.delete.remove"))
                            .disabled(self.edits_blocked())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_dialog = None;
                                this.remove_media(&targets, cx);
                                cx.notify();
                            })),
                    ),
            ),
        )
    }

    pub(super) fn menu(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let position = self.menu_position?;
        let t = *cx.global::<Translator>();
        let item = self
            .media
            .iter()
            .chain(self.rows.iter())
            .find(|item| item["id"] == self.selected)?;
        let weak = cx.weak_entity();
        let blocked = self.edits_blocked();
        let rename = MenuItem::new(t.t("common.rename"))
            .disabled(blocked)
            .on_click(move |_, window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.begin_item_rename(window, cx);
                    this.menu_position = None;
                    cx.notify();
                });
            })
            .into();
        let weak = cx.weak_entity();
        let inspector = MenuItem::new(t.t("media.action.inspector"))
            .disabled(item["type"] == "background")
            .on_click(move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.open_inspector(&this.selected.clone(), cx);
                });
            })
            .into();
        let file_action = |action: &'static str, key| -> MenuEntry {
            let weak = cx.weak_entity();
            let mut entry = MenuItem::new(t.t(key));
            if action == "delete" {
                entry = entry.meta("Delete");
            }
            entry
                .disabled(
                    blocked
                        || action == "paste" && self.paste_blocked()
                        || action == "open-location" && item["sourcePath"].is_null(),
                )
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |this, cx| this.menu_action(action, cx));
                })
                .into()
        };
        let delete = file_action("delete", "common.delete");
        let location = file_action("open-location", "media.action.openFileLocation");
        let live = self.runtime.output.read(cx).live.clone();
        let mut visual_options = Vec::new();
        if item["type"] == "image" || item["type"] == "video" {
            for (field, label, options) in [
                (
                    "backgroundTransition",
                    "media.transitions",
                    vec![
                        ("none", "media.transition.layerDefault"),
                        ("dissolve", "media.transition.dissolve"),
                        ("cut", "media.transition.cut"),
                    ],
                ),
                (
                    "backgroundBehavior",
                    "media.behavior",
                    vec![
                        ("background", "media.behavior.background"),
                        ("foreground", "media.behavior.foreground"),
                    ],
                ),
                (
                    "backgroundScale",
                    "media.scaling",
                    model::MEDIA_SCALES.to_vec(),
                ),
                (
                    "backgroundEndBehavior",
                    "media.endBehavior",
                    super::video_loop::BIN_END.to_vec(),
                ),
            ] {
                if field == "backgroundEndBehavior" {
                    if item["type"] != "video" {
                        visual_options.push(self.next_cue_entry(item, cx));
                        continue;
                    }
                    visual_options.extend(self.video_loop_entries(item, cx));
                }
                let end = field == "backgroundEndBehavior";
                let current = if end {
                    item[field].as_str().unwrap_or("hold").to_owned()
                } else {
                    option_value(item, &live, field)
                };
                let unlimited = super::video_loop::bin_playback(item) == super::video_loop::LOOP;
                visual_options.push(choice_submenu(
                    t.t(label).into(),
                    options,
                    &current,
                    blocked || end && unlimited,
                    |value, label| {
                        let weak = cx.weak_entity();
                        MenuItem::new(t.t(label)).on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.menu_position = None;
                                let types: &[&str] =
                                    if end { &["video"] } else { &["image", "video"] };
                                this.patch_selected_assets(types, field, json!(value), cx);
                            });
                        })
                    },
                ));
                if field == "backgroundTransition" {
                    visual_options.push(MenuEntry::Separator);
                }
                if end {
                    visual_options.push(self.next_cue_entry(item, cx));
                }
            }
        }
        let entries = if item["type"] == "audio" {
            let current = model::audio_behavior(item, &self.libraries, &self.audio_library);
            let choices = [
                ("stop", "media.playback.stop"),
                ("loop", "media.playback.loop"),
                ("next", "media.playback.next"),
            ]
            .into_iter()
            .map(|(value, key)| {
                let weak = cx.weak_entity();
                MenuItem::new(t.t(key))
                    .checked(current == value)
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.menu_position = None;
                            this.patch_selected_assets(
                                &["audio"],
                                "audioPlayback",
                                json!(value),
                                cx,
                            );
                        });
                    })
                    .into()
            })
            .collect();
            vec![
                location,
                MenuEntry::Submenu {
                    label: t.t("media.playbackBehavior").into(),
                    disabled: false,
                    entries: choices,
                },
                inspector,
                file_action("duplicate", "common.duplicate"),
                rename,
                delete,
            ]
        } else {
            let mut entries = vec![inspector];
            if Self::can_edit_background(item) {
                let weak = cx.weak_entity();
                entries.push(
                    MenuItem::new(t.t("media.orbitContent.edit"))
                        .disabled(self.busy)
                        .on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.open_motion_editor(super::MotionStart::Selected, window, cx);
                            });
                        })
                        .into(),
                );
            }
            entries.extend(visual_options);
            entries.extend([
                MenuEntry::Separator,
                file_action("cut", "common.cut"),
                file_action("copy", "common.copy"),
                file_action("paste", "common.paste"),
                file_action("duplicate", "common.duplicate"),
                rename,
                delete,
                MenuEntry::Separator,
                location,
            ]);
            entries
        };
        let weak = cx.weak_entity();
        Some(
            ContextMenu::new("media-context", position, entries, move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.menu_position = None;
                    cx.notify();
                });
            })
            .into_any_element(),
        )
    }
}

pub(crate) fn choice_submenu(
    label: SharedString,
    choices: impl IntoIterator<Item = (&'static str, &'static str)>,
    selected: &str,
    disabled: bool,
    mut entry: impl FnMut(&'static str, &'static str) -> MenuItem,
) -> MenuEntry {
    MenuEntry::Submenu {
        label,
        disabled,
        entries: choices
            .into_iter()
            .map(|(value, label)| {
                entry(value, label)
                    .checked(value == selected)
                    .disabled(disabled)
                    .into()
            })
            .collect(),
    }
}

/// Mirrors React's menu defaults: saved asset value, else the live value while this asset is on air, else the default.
pub(super) fn option_value(item: &Value, live: &Value, field: &str) -> String {
    let default = match field {
        "backgroundScale" => "fit",
        "backgroundBehavior" => "foreground",
        "backgroundTransition" => "none",
        "backgroundPlayback" => "stop",
        _ => "hold",
    };
    let value = if field == "backgroundBehavior" {
        // React only distinguishes "background"; any other saved value reads as foreground.
        return if item[field] == "background" {
            "background"
        } else {
            default
        }
        .into();
    } else if let Some(value) = item[field].as_str() {
        value
    } else if live["backgroundId"] == item["id"] {
        live[field].as_str().unwrap_or(default)
    } else {
        default
    };
    value.into()
}
