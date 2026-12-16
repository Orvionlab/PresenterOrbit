use super::*;
use orbit_ui::controls::{ContextMenu, MenuEntry, MenuItem};

pub(crate) fn reveal_asset(runtime: &Runtime, path: String, cx: &mut gpui::App) {
    let (host, runtime) = (runtime.host.clone(), runtime.clone());
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move { host.invoke("showItemInFolder", vec![json!(path)]) })
            .await;
        if let Err(error) = result {
            cx.update(|cx| crate::cues::actions::error(&runtime, cx, error));
        }
    })
    .detach();
}

impl MediaBin {
    /// Nothing is copied, or the copied media has no playlist to be pasted into.
    pub(super) fn paste_blocked(&self) -> bool {
        self.clipboard.as_ref().is_none_or(|item| {
            matches!(item["type"].as_str(), Some("image" | "video" | "audio"))
                && !model::has_playlist(&self.libraries, item["type"] == "audio")
        })
    }
    pub(super) fn menu_action(&mut self, action: &str, cx: &mut Context<Self>) {
        self.menu_position = None;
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
                "cut" | "delete" => backgrounds.retain(|item| item["id"] != self.selected),
                "duplicate" | "paste" => {
                    let Some(mut source) = (if action == "paste" {
                        self.clipboard.clone()
                    } else {
                        item
                    }) else {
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
            "cut" | "delete" => {
                let targets = if self.audio && action == "delete" {
                    self.audio_item_selection
                        .targets(&self.selected, &self.audio_item_order())
                } else {
                    vec![self.selected.clone()]
                };
                if action == "delete" {
                    self.delete_dialog = Some(targets);
                    cx.notify();
                    return;
                }
                media.retain(|item| {
                    !item["id"]
                        .as_str()
                        .is_some_and(|id| targets.iter().any(|target| target == id))
                });
            }
            "paste" | "duplicate" => {
                let source = if action == "paste" {
                    self.clipboard.clone()
                } else {
                    item
                };
                let Some(mut source) = source else {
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
                media.push(source);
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
    fn remove_media(&mut self, targets: &[String], cx: &mut Context<Self>) {
        let mut media = self.media.clone();
        media.retain(|item| {
            !item["id"]
                .as_str()
                .is_some_and(|id| targets.iter().any(|target| target == id))
        });
        self.mutate("saveMediaSettings", vec![json!(media)], cx);
    }

    pub(super) fn render_delete_dialog(&self, cx: &Context<Self>) -> Option<Dialog> {
        let targets = self.delete_dialog.clone()?;
        let owner = cx.weak_entity();
        let t = *cx.global::<Translator>();
        let theme = cx.theme();
        let trash_targets = targets.clone();
        Some(
            Dialog::new(
                "media-delete-dialog",
                t.t("media.delete.title"),
                t.t("common.close"),
                move |_, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.delete_dialog = None;
                        cx.notify();
                    });
                },
            )
            .width(gpui::px(460.))
            .child(div().child(t.t("media.delete.message")))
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
                    .child(
                        ActionButton::new("media-delete-trash", t.t("media.delete.trash"))
                            .variant(ButtonVariant::Danger)
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_dialog = None;
                                this.mutate_saved(
                                    "trashMedia",
                                    vec![json!(trash_targets.clone())],
                                    cx,
                                );
                                cx.notify();
                            })),
                    )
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
                    if let Some(item) = this
                        .media
                        .iter()
                        .chain(this.rows.iter())
                        .find(|item| item["id"] == this.selected)
                    {
                        this.rename = Some((
                            this.selected.clone(),
                            input_state(text(item, "title").to_string(), window, cx),
                        ));
                    }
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
                                this.patch_asset(field, json!(value), cx);
                            });
                        })
                    },
                ));
                if field == "backgroundTransition" {
                    visual_options.push(MenuEntry::Separator);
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
                            this.patch_asset("audioPlayback", json!(value), cx);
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
                                this.open_motion_editor(true, window, cx);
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
