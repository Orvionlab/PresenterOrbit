use super::*;
use crate::automation::action_palette;

pub enum SlideMenuRequest {
    Actions {
        item: String,
        slide: String,
        section: Option<&'static str>,
        selected: Vec<String>,
    },
    InspectMedia(String),
    Settings(&'static str),
}

impl gpui::EventEmitter<SlideMenuRequest> for CueView {}
impl gpui::EventEmitter<action_palette::Request> for CueView {}

pub(super) fn colored_choice(name: &str, color: Option<gpui::Rgba>, cx: &App) -> MenuItem {
    let theme = cx.theme();
    MenuItem::new(name.to_owned()).content(
        div()
            .flex()
            .items_center()
            .gap(theme.metrics.space_snug)
            .child(
                div()
                    .flex_none()
                    .size(theme.metrics.space_md)
                    .border_1()
                    .border_color(theme.colors.border)
                    .when_some(color, |el, color| el.bg(color)),
            )
            .child(div().min_w_0().truncate().child(name.to_owned())),
    )
}

pub(super) fn ordered_groups(
    groups: Option<&serde_json::Map<String, Value>>,
) -> Vec<(&String, &Value)> {
    groups.into_iter().flatten().collect()
}

pub(crate) fn group_choices<F: Fn((), &mut Window, &mut App) + 'static>(
    groups: Option<&serde_json::Map<String, Value>>,
    assigned: Option<&str>,
    cx: &App,
    assign: impl Fn(Option<String>) -> F,
) -> Vec<MenuEntry> {
    let theme = cx.theme();
    ordered_groups(groups)
        .into_iter()
        .map(|(id, group)| {
            let label = group["name"].as_str().unwrap_or(id).to_owned();
            let color = group["color"]
                .as_str()
                .and_then(parse_hex_color)
                .unwrap_or(theme.colors.cue_default);
            colored_choice(&label, Some(color), cx)
                .checked(assigned == Some(id))
                .on_click(assign(Some(id.clone())))
                .into()
        })
        .collect()
}
pub(crate) fn slide_menus<V: SlideEditor>(
    view: &V,
    item: &Item,
    cue: &Value,
    selected: Vec<String>,
    anchor: Point<Pixels>,
    cx: &Context<V>,
) -> [MenuEntry; 2] {
    let t = *cx.global::<Translator>();

    let slide = cue["id"].as_str().unwrap_or_default();
    let groups = view
        .runtime()
        .output
        .read(cx)
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot["groupSettings"].as_object());
    let current = item.value["slides"].as_array().and_then(|slides| {
        let index = slides.iter().position(|value| value["id"] == slide)?;
        orbit_host::authoring::effective_slide_group(slides, index)
    });
    let assigned = current.as_ref().map(|(_, id)| id.as_str());
    let new_group = || {
        quick_edit::edit_item(
            quick_edit::Target::NewGroup(item.id.clone(), slide.to_owned()),
            "",
            crate::settings::DEFAULT_GROUP_COLOR,
            anchor,
            cx,
        )
    };
    let assign = |group: Option<String>| {
        let (owner, item, slide) = (cx.weak_entity(), item.id.clone(), slide.to_owned());
        move |_, _: &mut Window, cx: &mut App| {
            let _ = owner.update(cx, |v, cx| {
                v.assign_group(&item, &slide, group.as_deref(), cx)
            });
        }
    };
    let mut entries = vec![
        if let Some((marker, id)) = &current {
            let local = orbit_host::authoring::is_local_group(id);
            let setting = groups.and_then(|groups| groups.get(id));
            let name = if local {
                marker["groupName"].as_str()
            } else {
                setting.and_then(|g| g["name"].as_str())
            }
            .unwrap_or(id);
            let color = if local {
                marker["groupColor"].as_str()
            } else {
                setting.and_then(|g| g["color"].as_str())
            }
            .unwrap_or(crate::settings::DEFAULT_GROUP_COLOR);
            quick_edit::edit_item(
                quick_edit::Target::Group {
                    item: item.id.clone(),
                    slide: marker["id"].as_str().unwrap_or(slide).into(),
                    id: id.clone(),
                    name: name.into(),
                    color: color.into(),
                },
                name,
                color,
                anchor,
                cx,
            )
        } else {
            new_group()
        },
        MenuEntry::Separator,
        MenuItem::new(t.t("cue.menu.ungroup"))
            .on_click(assign(None))
            .into(),
        MenuEntry::Separator,
    ];
    entries.extend(group_choices(groups, assigned, cx, assign));
    entries.push(quick_edit::new_group_item(&item.id, slide, anchor, cx));
    entries.push(MenuEntry::Separator);
    entries.push(quick_edit::settings_item("groups", cx));
    let group = MenuEntry::Submenu {
        label: t.t("cue.menu.group").into(),
        disabled: slide.is_empty(),
        entries,
    };
    let labels = crate::settings::slide_labels(view.runtime(), cx);
    let assign = |label: Option<(String, String)>| {
        let (owner, item, slides) = (cx.weak_entity(), item.id.clone(), selected.clone());
        move |_, _: &mut Window, cx: &mut App| {
            let _ = owner.update(cx, |v, cx| {
                v.assign_labels(&item, slides.clone(), label.clone(), cx)
            });
        }
    };
    let mut choices = vec![
        quick_edit::edit_item(
            quick_edit::Target::Labels(item.id.clone(), selected.clone()),
            cue["label"].as_str().unwrap_or_default(),
            cue["labelColor"].as_str().unwrap_or("transparent"),
            anchor,
            cx,
        ),
        MenuEntry::Separator,
    ];
    choices.extend(label_choices(labels, cue, cx, assign));
    choices.push(MenuEntry::Separator);
    choices.push(quick_edit::settings_item("slideLabels", cx));
    [
        group,
        MenuEntry::Submenu {
            label: t.t("cue.menu.label").into(),
            disabled: false,
            entries: choices,
        },
    ]
}

const BEHAVIORS: [(&str, &str); 2] = [
    ("background", "media.behavior.background"),
    ("foreground", "media.behavior.foreground"),
];
const SCALES: [(&str, &str); 4] = [
    ("fit", "media.scale.fit"),
    ("fill", "media.scale.fill"),
    ("stretch", "media.scale.stretch"),
    ("blur", "media.scale.blur"),
];

#[derive(Clone)]
struct SlideMedia {
    asset: Value,
    action_id: Option<String>,
}

impl SlideMedia {
    fn details<'a>(&self, slide: &'a Value) -> Option<&'a Value> {
        let id = self.action_id.as_ref()?;
        slide["actions"]
            .as_array()?
            .iter()
            .find(|action| action["id"] == *id)
            .map(|action| &action["details"])
    }

    fn remove(&self, slide: &mut Value) {
        if let Some(id) = &self.action_id {
            if let Some(actions) = slide["actions"].as_array_mut() {
                actions.retain(|action| action["id"] != *id);
            }
        } else if let Some(slide) = slide.as_object_mut() {
            slide.remove("mediaBackgroundId");
            slide.remove("mediaBackgroundOnly");
            slide.remove("mediaBackgroundBehavior");
            slide.remove("mediaBackgroundScale");
        }
    }

    fn set_option(&self, slide: &mut Value, field: &str, value: &str) {
        if let Some(id) = &self.action_id {
            if let Some(action) = slide["actions"]
                .as_array_mut()
                .and_then(|actions| actions.iter_mut().find(|action| action["id"] == *id))
            {
                if action["details"].is_null() {
                    action["details"] = json!({});
                }
                if let Some(details) = action["details"].as_object_mut() {
                    details.insert(field.into(), json!(value));
                }
            }
        } else if slide["mediaBackgroundId"] == self.asset["id"] {
            if field == "backgroundBehavior" {
                slide["mediaBackgroundOnly"] = json!(value == "background");
                slide["mediaBackgroundBehavior"] = json!(value);
            } else {
                slide["mediaBackgroundScale"] = json!(value);
            }
        }
    }

    fn scale<'a>(&'a self, slide: &'a Value) -> &'a str {
        let value = if self.action_id.is_some() {
            self.details(slide)
                .and_then(|details| details["backgroundScale"].as_str())
        } else {
            slide["mediaBackgroundScale"].as_str()
        };
        value
            .or(self.asset["backgroundScale"].as_str())
            .unwrap_or("fit")
    }

    fn behavior<'a>(&'a self, slide: &'a Value) -> &'a str {
        let value = self
            .details(slide)
            .map(|details| &details["backgroundBehavior"]);
        media_behavior(slide, &self.asset, self.action_id.is_some(), value)
    }

    fn convert(&self, slide: &mut Value) {
        let Some(source) = self.asset["sourcePath"].as_str() else {
            return;
        };
        let (width, height) =
            orbit_host::authoring::slide_size(slide, slide.get("presentationThemeSnapshot"));
        let media_scale = match self.scale(slide) {
            "fill" => "Scale to Fill",
            "stretch" => "Stretch to Fill",
            _ => "Scale to Fit",
        };
        let layer = json!({
            "id": uuid::Uuid::new_v4().to_string(),
            "type":"Shape", "shape":"rectangle", "fillType":"media", "fill":"Media",
            "mediaType":self.asset["type"], "mediaTitle":self.asset["title"],
            "sourcePath":source, "mediaUrl":self.asset["sourceUrl"], "mediaScale":media_scale,
            "bounds":{"x":0,"y":0,"width":width,"height":height},
        });
        if slide["layers"].is_null() {
            slide["layers"] = json!([]);
        }
        if let Some(layers) = slide["layers"].as_array_mut() {
            layers.insert(0, layer);
            self.remove(slide);
        }
    }
}

fn media_assets(workspace: &impl orbit_host::WorkspaceRead) -> impl Iterator<Item = &Value> {
    workspace["media"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|asset| matches!(asset["type"].as_str(), Some("image" | "video" | "audio")))
}

pub(in crate::cues) fn connected_media<'a>(
    workspace: &'a impl orbit_host::WorkspaceRead,
    slide: &'a Value,
) -> impl Iterator<Item = (&'a Value, Option<&'a Value>)> {
    let attached = slide["mediaBackgroundId"].as_str().map(|id| (id, None));
    let actions = slide["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|action| action["type"] == "media")
        .filter_map(|action| Some((action["targetId"].as_str()?, Some(action))));
    attached
        .into_iter()
        .chain(actions)
        .filter_map(|(id, action)| {
            let asset = media_assets(workspace)
                .find(|asset| asset["id"] == id || asset["sourceId"] == id)?;
            Some((asset, action))
        })
}

/// Whether the slide refers to media that was deleted or whose file is missing.
pub(super) fn missing_media(workspace: &impl orbit_host::WorkspaceRead, slide: &Value) -> bool {
    let attached = slide["mediaBackgroundId"].as_str();
    let actions = slide["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|action| action["type"] == "media" && action["enabled"] != false)
        .filter_map(|action| action["targetId"].as_str());
    attached
        .into_iter()
        .chain(actions)
        .filter(|id| !id.is_empty())
        .any(|id| {
            media_assets(workspace)
                .find(|asset| asset["id"] == id || asset["sourceId"] == id)
                .is_none_or(|asset| asset["missing"] == true)
        })
}

fn media_behavior<'a>(
    slide: &'a Value,
    asset: &'a Value,
    is_action: bool,
    action_behavior: Option<&'a Value>,
) -> &'a str {
    let value = if is_action {
        action_behavior.and_then(Value::as_str)
    } else if slide["mediaBackgroundOnly"] == true {
        Some("background")
    } else {
        slide["mediaBackgroundBehavior"].as_str()
    };
    value
        .or(asset["backgroundBehavior"].as_str())
        .unwrap_or("foreground")
}

pub(super) fn connected_visual_layers(
    workspace: &impl orbit_host::WorkspaceRead,
    slide: &Value,
) -> [bool; 3] {
    let mut layers = [false; 3];
    layers[2] = slide["actions"].as_array().is_some_and(|actions| {
        actions
            .iter()
            .any(|action| action["type"] == "video-input" && action["enabled"] != false)
    });
    for (asset, action) in
        connected_media(workspace, slide).filter(|(asset, _)| asset["type"] != "audio")
    {
        let behavior = media_behavior(
            slide,
            asset,
            action.is_some(),
            action.map(|action| &action["details"]["backgroundBehavior"]),
        );
        layers[usize::from(behavior == "foreground")] = true;
    }
    layers
}

pub(crate) fn edit_slides(
    runtime: &Runtime,
    item_id: &str,
    cx: &mut App,
    edit: impl FnOnce(&mut [Value]),
) {
    let Some(item) = runtime.content.read(cx).items.get(item_id) else {
        return;
    };
    let Some(before) = item.value["slides"].as_array() else {
        return;
    };
    let mut slides = before.clone();
    edit(&mut slides);
    if slides == *before {
        return;
    }
    let id = item_id.to_owned();
    let mutation = json!({"type":"mutateItem","itemId":id,"operation":{
        "type":"setSlideDocument","slides":slides,"expectedSlides":before
    }});
    runtime.save_mutation(cx, Kind::Library, mutation).detach();
}

fn edit_slide(
    runtime: &Runtime,
    item_id: &str,
    slide_id: &str,
    cx: &mut App,
    edit: impl FnOnce(&mut Value),
) {
    edit_slides(runtime, item_id, cx, |slides| {
        if let Some(slide) = slides.iter_mut().find(|slide| slide["id"] == slide_id) {
            edit(slide);
        }
    });
}

struct ShortcutConflict {
    original: String,
    letter: String,
}

type CloseShortcut = Rc<dyn Fn(&mut App)>;

pub(crate) struct SlideShortcut {
    draft: Option<crate::automation::slide_authoring::DraftSlides>,
    close: Option<CloseShortcut>,
    runtime: Runtime,
    workspace: String,
    item: String,
    slide: String,
    input: Entity<InputState>,
    conflict: Option<ShortcutConflict>,
    _theme: Option<[Subscription; 2]>,
}

impl SlideShortcut {
    pub(crate) fn draft(
        runtime: Runtime,
        slide: String,
        draft: crate::automation::slide_authoring::DraftSlides,
        close: impl Fn(&mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspace = runtime.content.read(cx).workspace_path.clone();
        let value = draft.item["slides"]
            .as_array()
            .and_then(|slides| slides.iter().find(|s| s["id"] == slide))
            .and_then(|s| s["shortcut"].as_str())
            .unwrap_or_default()
            .to_ascii_uppercase();
        let input = input_state(value, window, cx);
        input.update(cx, |field, cx| field.set_readonly(true, cx));
        Self {
            runtime,
            workspace,
            item: String::new(),
            slide,
            input,
            conflict: None,
            draft: Some(draft),
            close: Some(Rc::new(close)),
            _theme: None,
        }
    }

    fn dismiss(&self, window: &mut Window, cx: &mut App) {
        if let Some(close) = &self.close {
            close(cx);
        } else {
            window.remove_window();
        }
    }
    fn set_input(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        self.conflict = None;
        self.input
            .update(cx, |input, cx| input.set_value(value, window, cx));
        cx.notify();
    }

    fn save(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let content = self.runtime.content.read(cx);
        if content.workspace_path != self.workspace {
            self.dismiss(window, cx);
            return;
        }
        let value = self.input.read(cx).value();
        let mut operation =
            json!({"type":"setSlideShortcut","slideId":self.slide,"shortcut":value.trim()});
        if replace {
            let Some(conflict) = self.conflict.as_ref() else {
                return;
            };
            operation["shortcut"] = json!(conflict.letter);
            operation["replaceSlideId"] = json!(conflict.original);
        } else {
            if self.conflict.is_some() && value.is_empty() {
                return;
            }
            let original = self
                .draft
                .as_ref()
                .map(|d| &d.item)
                .or_else(|| content.items.get(&self.item).map(|i| i.value.as_ref()))
                .and_then(|item| item["slides"].as_array())
                .into_iter()
                .flatten()
                .find(|slide| {
                    slide["id"] != self.slide
                        && !value.is_empty()
                        && slide["shortcut"]
                            .as_str()
                            .is_some_and(|assigned| assigned.eq_ignore_ascii_case(&value))
                })
                .and_then(|slide| slide["id"].as_str())
                .map(str::to_owned);
            if let Some(original) = original {
                self.conflict = Some(ShortcutConflict {
                    original,
                    letter: value.to_string(),
                });
                self.input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
                cx.notify();
                return;
            }
        }
        if let Some(draft) = &self.draft {
            let mut item = draft.item.clone();
            if let Err(error) = orbit_host::authoring::preview_slide_shortcut(&mut item, &operation)
            {
                actions::error(&self.runtime, cx, error);
                return;
            }
            if let Some(pages) = item["slides"].as_array() {
                (draft.apply)(pages.clone(), cx);
            }
            self.dismiss(window, cx);
            return;
        }
        let item = self.item.clone();
        let mutation = json!({"type":"mutateItem","itemId":item,"operation":operation});
        let task = self.runtime.save_checked(cx, Kind::Library, mutation);
        let runtime = self.runtime.clone();
        let workspace = self.workspace.clone();
        cx.spawn(async move |_, cx| {
            if !task.await {
                cx.update(|cx| {
                    if runtime.content.read(cx).workspace_path == workspace {
                        let error = runtime.status.read(cx).message.clone();
                        actions::error(&runtime, cx, error);
                    }
                });
            }
        })
        .detach();
        window.remove_window();
    }
}

impl Render for SlideShortcut {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let control = div()
            .debug_selector(|| "cue-shortcut-input".into())
            .capture_key_down(cx.listener(move |view, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "tab" | "escape" => return,
                    "enter" => {
                        if !event.is_held {
                            view.save(view.conflict.is_some(), window, cx);
                        }
                    }
                    _ => {
                        if let Some(letter) = crate::canvas::slide_shortcut_key(&event.keystroke) {
                            view.set_input(letter, window, cx);
                        }
                    }
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
            .child(TextInput::new("cue-field-0", &self.input).label(t.t("cue.shortcutLetters")));
        let close = self.close.clone();
        let mut dialog = Dialog::new(
            "cue-form",
            t.t("gpui.editor.slideShortcut"),
            t.t("common.close"),
            move |_, window, cx| {
                if let Some(close) = &close {
                    close(cx);
                } else {
                    window.remove_window();
                }
            },
        )
        .child(Field::new(t.t("cue.shortcutLetters"), control));
        if self.draft.is_some() {
            dialog = dialog
                .dim_backdrop(false)
                .initial_focus(self.input.read(cx).focus_handle(cx))
                .close_on_enter(false);
        } else {
            dialog = dialog.standalone();
        }
        let conflict = self.conflict.is_some();
        if conflict {
            dialog = dialog.child(
                div()
                    .debug_selector(|| "cue-shortcut-error".into())
                    .pt(theme.metrics.space_sm)
                    .whitespace_normal()
                    .text_color(theme.colors.text_strong)
                    .child(t.t("cue.shortcutConflict")),
            );
        }
        div()
            .id("slide-shortcut-window")
            .when(self.draft.is_none(), |el| el.size_full())
            .debug_selector(|| "slide-shortcut-window".into())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.dismiss(window, cx);
                }
            }))
            .child(
                dialog
                    .footer(
                        ActionButton::new("cue-shortcut-cancel", t.t("common.cancel"))
                            .variant(ButtonVariant::Ghost)
                            .on_click(cx.listener(|this, _, window, cx| this.dismiss(window, cx))),
                    )
                    .footer(
                        ActionButton::new(
                            if conflict {
                                "cue-shortcut-replace"
                            } else {
                                "cue-form-save"
                            },
                            t.t(if conflict {
                                "cue.shortcutReplace"
                            } else {
                                "common.done"
                            }),
                        )
                        .on_click(cx.listener(
                            move |view, _, window, cx| {
                                view.save(conflict, window, cx);
                            },
                        )),
                    ),
            )
    }
}

impl CueView {
    pub(super) fn open_slide_shortcut(
        &mut self,
        item: &Item,
        slide: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.slide_shortcut.is_some_and(|handle| {
            handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
        }) {
            return;
        }
        let Some(shortcut_slide) = item.value["slides"]
            .as_array()
            .and_then(|slides| slides.iter().find(|candidate| candidate["id"] == slide))
        else {
            return;
        };
        let value = shortcut_slide["shortcut"]
            .as_str()
            .unwrap_or("")
            .to_ascii_uppercase();
        let title = Runtime::translator(cx).t("gpui.editor.slideShortcut");
        let height = cx.theme().metrics.control_height;
        let runtime = self.runtime.clone();
        let workspace = runtime.content.read(cx).workspace_path.clone();
        let item = item.id.clone();
        let display_id = window.display(cx).map(|display| display.id());
        let options = gpui::WindowOptions {
            kind: gpui::WindowKind::Dialog,
            display_id,
            window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::centered(
                display_id,
                gpui::size(height * 17., height * 8.),
                cx,
            ))),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some(title.into()),
                appears_transparent: true,
                ..Default::default()
            }),
            app_owns_titlebar_drag: true,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| {
                let input = input_state(value, window, cx);
                input.update(cx, |input, cx| input.set_readonly(true, cx));
                let focus = input.read(cx).focus_handle(cx);
                window.defer(cx, move |window, cx| focus.focus(window, cx));
                SlideShortcut {
                    runtime,
                    workspace,
                    item,
                    slide,
                    input,
                    conflict: None,
                    draft: None,
                    close: None,
                    _theme: Some(orbit_ui::follow_theme(window, cx)),
                }
            });
            cx.new(|cx| orbit_ui::controls::Root::new(view, window, cx))
        });
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            let _ = this.update(cx, |this, cx| match opened {
                Ok(handle) => {
                    if let Some(previous) = this.slide_shortcut.replace(handle.into()) {
                        let _ = previous.update(cx, |_, window, _| window.remove_window());
                    }
                }
                Err(error) => actions::error(&this.runtime, cx, error.to_string()),
            });
        })
        .detach();
    }

    pub(super) fn open_slide_transition(
        &mut self,
        item: String,
        slide: String,
        selected: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.runtime.clone();
        self.slide_transition = Some(cx.new(|cx| {
            let mut picker = crate::transitions::TransitionDefaults::new(
                crate::transitions::Kind::Slide,
                runtime,
                cx,
            );
            picker.open_slide(item, slide, selected, window, cx);
            picker
        }));
    }

    pub(super) fn slide_transition_element(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.slide_transition.clone()?;
        let t = *cx.global::<Translator>();
        let owner = cx.weak_entity();
        Some(
            Dialog::new(
                "slide-transition-dialog",
                t.t("transition.title"),
                t.t("common.close"),
                move |_, _, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        view.slide_transition = None;
                        cx.notify();
                    });
                },
            )
            .close_on_enter(false)
            .flush()
            .width(cx.theme().metrics.control_height * 30.)
            .child(picker)
            .into_any_element(),
        )
    }

    pub(super) fn copy_slide_style(&mut self, item: &Item, id: &str) {
        let Some(slide) = item.value["slides"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|slide| slide["id"] == id)
        else {
            return;
        };
        let layer = slide["layers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|layer| crate::canvas::editing::is_text(layer));
        let mut style = crate::canvas::editing::style(slide, layer);
        if let Some(style) = style.as_object_mut() {
            style.retain(|key, _| !key.starts_with("linkedText"));
        }
        self.text_style_clipboard = Some(style);
    }

    pub(super) fn paste_slide_style(&self, item_id: &str, ids: &[String], cx: &mut App) {
        let Some(style) = &self.text_style_clipboard else {
            return;
        };
        edit_slides(&self.runtime, item_id, cx, |slides| {
            for slide in slides
                .iter_mut()
                .filter(|slide| ids.iter().any(|id| slide["id"] == *id))
            {
                let target = slide["layers"]
                    .as_array()
                    .and_then(|layers| layers.iter().position(crate::canvas::editing::is_text));
                let text_style = match target {
                    Some(index) => &mut slide["layers"][index]["textStyle"],
                    None => &mut slide["textStyle"],
                };
                let mut updated = style.clone();
                if let Some(existing) = text_style.as_object() {
                    for (key, value) in existing
                        .iter()
                        .filter(|(key, _)| key.starts_with("linkedText"))
                    {
                        updated[key] = value.clone();
                    }
                }
                *text_style = updated;
            }
        });
    }

    pub fn add_palette_action(
        &self,
        item: &str,
        slide: &str,
        choice: action_palette::Choice,
        cx: &mut App,
    ) {
        edit_slide(&self.runtime, item, slide, cx, |slide| {
            if slide["actions"].is_null() {
                slide["actions"] = json!([]);
            }
            if let Some(actions) = slide["actions"].as_array_mut() {
                actions.push(choice.draft());
            }
        });
    }

    pub(super) fn slide_action_entries(
        &self,
        item: &Item,
        cue: &Value,
        cx: &Context<Self>,
    ) -> Vec<MenuEntry> {
        let Some(slide_id) = cue["id"].as_str() else {
            return Vec::new();
        };
        let slide_id = slide_id.to_owned();
        let slide = item.value["slides"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|slide| slide["id"] == slide_id)
            .unwrap_or(cue);
        let t = *cx.global::<Translator>();
        let workspace = &self.runtime.content.read(cx).workspace;
        let action_entry = |label, section| {
            let (owner, item, slide) = (cx.weak_entity(), item.id.clone(), slide_id.clone());
            MenuItem::new(label)
                .on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |_, cx| {
                        cx.emit(SlideMenuRequest::Actions {
                            item: item.clone(),
                            slide: slide.clone(),
                            section,
                            selected: Vec::new(),
                        })
                    });
                })
                .into()
        };
        let mut categories: Vec<_> = crate::automation::action_list::MENU_CATEGORIES
            .into_iter()
            .map(|(kind, label)| action_entry(t.t(label), Some(kind)))
            .collect();
        categories.push(MenuEntry::Separator);
        let owner = cx.weak_entity();
        let target = action_palette::Target::Slide(item.id.clone(), slide_id.clone());
        categories.push(
            MenuItem::new(t.t("cue.menu.actionPalette"))
                .on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |_, cx| {
                        cx.emit(action_palette::Request::Open(target.clone()));
                    });
                })
                .into(),
        );
        let media_choices: Vec<_> = media_assets(workspace)
            .filter_map(|asset| {
                let id = asset["id"].as_str()?.to_owned();
                let name = asset["title"].as_str().unwrap_or(&id).to_owned();
                let (runtime, item, slide) =
                    (self.runtime.clone(), item.id.clone(), slide_id.clone());
                Some(
                    MenuItem::new(name)
                        .on_click(move |_, _, cx| {
                            let id = id.clone();
                            edit_slide(&runtime, &item, &slide, cx, |slide| {
                                if slide["actions"].is_null() {
                                    slide["actions"] = json!([]);
                                }
                                if let Some(actions) = slide["actions"].as_array_mut() {
                                    actions.push(json!({
                            "id":uuid::Uuid::new_v4().to_string(),"type":"media","targetId":id,
                            "enabled":true,"delaySeconds":0
                        }));
                                }
                            });
                        })
                        .into(),
                )
            })
            .collect();
        let mut entries = vec![
            MenuEntry::Submenu {
                label: t.t("automation.macros.addActionMenu").into(),
                disabled: false,
                entries: categories,
            },
            MenuEntry::Submenu {
                label: t.t("cue.menu.addMediaAction").into(),
                disabled: media_choices.is_empty(),
                entries: media_choices,
            },
        ];
        for (asset, action) in connected_media(workspace, slide) {
            let action_id = match action {
                Some(action) => {
                    let Some(id) = action["id"].as_str() else {
                        continue;
                    };
                    Some(id.to_owned())
                }
                None => None,
            };
            let media = SlideMedia {
                asset: asset.clone(),
                action_id,
            };
            self.add_media_entries(&mut entries, item, slide, media, cx);
        }
        entries
    }

    fn add_media_entries(
        &self,
        entries: &mut Vec<MenuEntry>,
        item: &Item,
        slide: &Value,
        media: SlideMedia,
        cx: &Context<Self>,
    ) {
        let Some(slide_id) = slide["id"].as_str() else {
            return;
        };
        let Some(asset_id) = media.asset["id"].as_str() else {
            return;
        };
        let t = *cx.global::<Translator>();
        let path = media.asset["sourcePath"].as_str();
        let name = path
            .and_then(|path| std::path::Path::new(path).file_name())
            .and_then(|name| name.to_str())
            .or_else(|| media.asset["title"].as_str())
            .unwrap_or(asset_id);
        let asset_id = asset_id.to_owned();
        let edit = |label, change: fn(&SlideMedia, &mut Value), disabled| {
            let (runtime, item, slide, media) = (
                self.runtime.clone(),
                item.id.clone(),
                slide_id.to_owned(),
                media.clone(),
            );
            MenuItem::new(label)
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    edit_slide(&runtime, &item, &slide, cx, |slide| change(&media, slide));
                })
                .into()
        };
        let remove = || {
            edit(
                t.format("cue.menu.removeAction", &[("name", name)]),
                SlideMedia::remove,
                false,
            )
        };
        let inspect = || {
            let (owner, id) = (cx.weak_entity(), asset_id.clone());
            MenuItem::new(t.t("media.action.inspector"))
                .on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |_, cx| {
                        cx.emit(SlideMenuRequest::InspectMedia(id.clone()))
                    });
                })
                .into()
        };
        let options =
            |label, field: &'static str, current: &str, choices: &[(&'static str, &str)]| {
                let entries = choices
                    .iter()
                    .map(|&(value, label)| {
                        let (runtime, item, slide, media) = (
                            self.runtime.clone(),
                            item.id.clone(),
                            slide_id.to_owned(),
                            media.clone(),
                        );
                        MenuItem::new(t.t(label))
                            .checked(value == current)
                            .on_click(move |_, _, cx| {
                                edit_slide(&runtime, &item, &slide, cx, |slide| {
                                    media.set_option(slide, field, value)
                                });
                            })
                            .into()
                    })
                    .collect();
                MenuEntry::Submenu {
                    label: t.t(label).into(),
                    disabled: false,
                    entries,
                }
            };
        let mut submenu = vec![inspect(), MenuEntry::Separator];
        if media.asset["type"] != "audio" {
            submenu.extend([
                options(
                    "media.behavior",
                    "backgroundBehavior",
                    media.behavior(slide),
                    &BEHAVIORS,
                ),
                options(
                    "media.scaling",
                    "backgroundScale",
                    media.scale(slide),
                    &SCALES,
                ),
                MenuEntry::Separator,
                edit(
                    t.t("cue.menu.convertMediaAction"),
                    SlideMedia::convert,
                    path.is_none() || media.scale(slide) == "blur",
                ),
            ]);
        }
        let runtime = self.runtime.clone();
        let path = path.map(str::to_owned);
        submenu.push(
            MenuItem::new(t.t("media.action.openFileLocation"))
                .disabled(path.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(path) = &path {
                        crate::media::reveal_asset(&runtime, path.clone(), cx);
                    }
                })
                .into(),
        );
        submenu.extend([MenuEntry::Separator, remove()]);
        entries.extend([
            MenuEntry::Separator,
            MenuEntry::Submenu {
                label: t.format("cue.menu.editAction", &[("name", name)]).into(),
                disabled: false,
                entries: submenu,
            },
            remove(),
            MenuEntry::Separator,
            inspect(),
        ]);
    }
}
