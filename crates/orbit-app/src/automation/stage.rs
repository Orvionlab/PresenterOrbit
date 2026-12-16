//! The Stage utility tab (`StageOutputPanel.tsx`, `stage-content-controller.ts`): which layout each stage screen
//! shows, new layouts, and the stage message. Screen edits are `mutateScreenConfig` intents, layout and message
//! edits are `mutateStageContent` intents; a message edit also reaches the operator's live state so the stage
//! screens show it.

use std::collections::{hash_map::DefaultHasher, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use gpui::{
    div, prelude::*, Bounds, Context, Entity, Pixels, Point, SharedString, Subscription, Window,
};
use orbit_host::output_layout::DeviceTarget;
use orbit_ui::controls::{
    textarea_state, ActionButton, ButtonVariant, ContextMenu, EmptyState, Field, IconButton,
    InputEvent, MenuEntry, MenuItem, NativeButton, PanelHeader, Textarea, TextareaState,
};
use orbit_ui::{icon, ActiveTheme, FrameSize, Translator};
use serde_json::{json, Value};

use super::form::{get, Form, Kind, Spec};
use super::props::Opener;
use crate::canvas::DocumentKind;
use crate::collections::selection::RowSelection;
use crate::output::preview::{Frames, Preview, Source};
use crate::state::runtime::Runtime;

/// `getStageEntries`: the stage screens of a screen configuration, in its order.
pub fn stage_screens(config: &Value) -> Vec<(String, Value)> {
    config
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(id, screen)| screen["type"] == "stage" || id.starts_with("stage-"))
        .map(|(id, screen)| (id.clone(), screen.clone()))
        .collect()
}

/// The saved assignments with one screen's layout set.
fn with_assignment(assignments: &Value, screen_id: &str, layout_id: &str) -> Value {
    let mut next: Vec<Value> = assignments
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["screenId"] != screen_id)
        .cloned()
        .collect();
    next.push(json!({"screenId": screen_id, "layoutId": layout_id}));
    Value::Array(next)
}

/// Shows the layout at once in the row and the stage output, then saves it; a rejected save restores the old list.
fn assign_layout(runtime: &Runtime, screen_id: &str, layout_id: &str, cx: &mut gpui::App) {
    let previous = runtime.content.read(cx).workspace["stageScreenAssignments"].clone();
    let next = with_assignment(&previous, screen_id, layout_id);
    let set = |value: Value| {
        let runtime = runtime.clone();
        move |cx: &mut gpui::App| {
            // An automation stage action keeps its own copy in the live state, which wins over the workspace.
            runtime.output.update(cx, |output, cx| {
                if output.live.get("stageScreenAssignments").is_some() {
                    output.edit_live(|live| live["stageScreenAssignments"] = value.clone());
                    cx.notify();
                }
            });
            runtime.content.update(cx, |content, cx| {
                Arc::make_mut(&mut content.workspace)["stageScreenAssignments"] = value;
                cx.notify();
            });
        }
    };
    set(next)(cx);
    crate::output::windows::mutate_config_with(
        runtime,
        json!({"type": "setStageAssignment", "screenId": screen_id, "layoutId": layout_id}),
        Some(Box::new(set(previous))),
        cx,
    );
}

pub struct StagePanel {
    runtime: Runtime,
    open: Opener,
    configure: std::rc::Rc<dyn Fn(&mut gpui::App)>,
    status: String,
    busy: bool,
    form: Form,
    /// The screen being renamed.
    renaming: Option<String>,
    selection: RowSelection,
    menu: Option<(Option<String>, Point<Pixels>)>,
    picker: Option<(String, Bounds<Pixels>)>,
    screen_scroll: gpui::ScrollHandle,
    /// Its own bitmap cache, so thumbnails never queue behind the cue grid's stills.
    frames: Frames,
    /// Row thumbnails by screen id and picker thumbnails by layout id; the picker's are dropped when it closes.
    previews: HashMap<String, Entity<Preview>>,
    creating: bool,
    message: Option<(Entity<TextareaState>, Subscription)>,
}

pub(crate) fn stage_source(layout: &Value, workspace_path: &str) -> Option<(Source, FrameSize)> {
    let slide = layout["slide"].clone();
    let size = FrameSize {
        width: slide["width"].as_f64().filter(|w| *w >= 1.)?.ceil() as u32,
        height: slide["height"].as_f64().filter(|h| *h >= 1.)?.ceil() as u32,
    };
    // The key carries the layout's content, so an edited layout never shows a stale bitmap.
    let mut hasher = DefaultHasher::new();
    slide.to_string().hash(&mut hasher);
    let source = Source::StageLayout {
        key: format!(
            "stage-layout:{}:{}:{:x}",
            workspace_path,
            layout["id"].as_str()?,
            hasher.finish()
        ),
        slide: Arc::new(slide),
    };
    Some((source, size))
}

fn title_form(panel: &mut StagePanel) -> &mut Form {
    &mut panel.form
}

/// A layout preview on a matte.
fn thumbnail(preview: Option<Entity<Preview>>, cx: &mut Context<StagePanel>) -> gpui::Div {
    let theme = *cx.theme();
    div()
        .relative()
        .w_full()
        .aspect_ratio(16. / 9.)
        .overflow_hidden()
        .rounded(theme.metrics.radius_xs)
        .border_1()
        .border_color(theme.colors.border_soft)
        .bg(theme.colors.preview_matte_bg)
        .children(preview.map(|preview| div().absolute().size_full().child(preview)))
}

fn small(
    id: impl Into<SharedString>,
    label: String,
    variant: ButtonVariant,
    cx: &mut Context<StagePanel>,
    act: impl Fn(&mut StagePanel, &mut Context<StagePanel>) + 'static,
) -> ActionButton {
    ActionButton::new(id.into(), label)
        .variant(variant)
        .on_click(cx.listener(move |panel, _, _, cx| act(panel, cx)))
}

impl StagePanel {
    pub fn new(
        runtime: Runtime,
        open: Opener,
        configure: impl Fn(&mut gpui::App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut generation = runtime.content.read(cx).load_generation;
        cx.observe(&runtime.content, move |this, content, cx| {
            let current = content.read(cx).load_generation;
            if generation != current {
                generation = current;
                this.selection = RowSelection::default();
                this.menu = None;
                this.renaming = None;
                this.message = None;
                this.busy = false;
                this.status.clear();
                this.set_picker(None, cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe(&runtime.output, |_, _, cx| cx.notify()).detach();
        let mut form = Form::default();
        form.reset(json!({"title": ""}));
        Self {
            runtime,
            open,
            configure: std::rc::Rc::new(configure),
            status: String::new(),
            busy: false,
            form,
            renaming: None,
            selection: RowSelection::default(),
            menu: None,
            picker: None,
            screen_scroll: gpui::ScrollHandle::new(),
            frames: Frames::default(),
            previews: HashMap::new(),
            creating: false,
            message: None,
        }
    }

    fn screens(&self, cx: &Context<Self>) -> Value {
        crate::settings::persist::shown(&self.runtime, cx)["screenConfig"].clone()
    }

    fn stage(&mut self, mutation: Value, cx: &mut Context<Self>) {
        let creating_layout = mutation["type"] == "createLayout";
        if creating_layout {
            if self.busy {
                return;
            }
            self.busy = true;
        }
        self.status.clear();
        let runtime = self.runtime.clone();
        let generation = runtime.content.read(cx).load_generation;
        cx.spawn(async move |this, cx| {
            let outcome = super::save::mutation(&runtime, cx, "mutateStageContent", mutation).await;
            let _ = this.update(cx, |this, cx| {
                if this.runtime.content.read(cx).load_generation != generation {
                    return;
                }
                if creating_layout {
                    this.busy = false;
                }
                if let Err(error) = outcome {
                    this.status = error;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn context_menu(&self, cx: &Context<Self>) -> Option<ContextMenu> {
        let (screen, point) = self.menu.as_ref()?;
        let t = Runtime::translator(cx);
        let owner = cx.weak_entity();
        let configure = self.configure.clone();
        let configure_item = || {
            let configure = configure.clone();
            MenuItem::new(t.t("screens.configure"))
                .on_click(move |_, _, cx| configure(cx))
                .into()
        };
        let mut entries = Vec::new();
        if let Some(id) = screen {
            let screens = self.screens(cx);
            let config = screens.get(id)?;
            let label = config["label"]
                .as_str()
                .filter(|label| !label.is_empty())
                .unwrap_or(id)
                .to_owned();
            let workspace = &self.runtime.content.read(cx).workspace;
            let rename_position = stage_screens(&screens)
                .iter()
                .position(|(screen, _)| screen == id);
            let rename = owner.clone();
            let rename_id = id.clone();
            let order: Vec<_> = stage_screens(&screens)
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            let targets = self.selection.targets(id, &order);
            entries.push(
                MenuItem::new(t.t("common.rename"))
                    .on_click(move |_, _, cx| {
                        let _ = rename.update(cx, |this, cx| {
                            this.renaming = Some(rename_id.clone());
                            this.form.reset(json!({"title": label}));
                            this.form.request_focus("title");
                            if let Some(position) = rename_position {
                                this.screen_scroll.scroll_to_item(position + 1);
                            }
                            cx.notify();
                        });
                    })
                    .into(),
            );
            let runtime = self.runtime.clone();
            entries.push(
                MenuItem::new(t.t("common.delete"))
                    .on_click(move |_, _, cx| {
                        for id in &targets {
                            crate::output::windows::mutate_config(
                                &runtime,
                                json!({"type": "delete", "screenId": id}),
                                cx,
                            );
                        }
                    })
                    .into(),
            );
            if let Some(layout) =
                crate::settings::video_extra::effective_stage_layout(config, workspace, id)
            {
                if let Some((id, slide)) = layout["id"].as_str().zip(layout["slide"]["id"].as_str())
                {
                    let (id, slide, open) = (id.to_owned(), slide.to_owned(), self.open.clone());
                    entries.push(
                        MenuItem::new(t.t("stage.configureScreen"))
                            .on_click(move |_, _, cx| open(DocumentKind::Stage, &id, &slide, cx))
                            .into(),
                    );
                }
            }
        } else {
            let add = |title: String, target: DeviceTarget| {
                let owner = owner.clone();
                let base = t.t("screenSettings.stage");
                MenuItem::new(title).on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.renaming = None;
                        this.screen_scroll.scroll_to_item(stage_screens(&this.screens(cx)).len());
                        crate::output::windows::mutate_config(&this.runtime,
                            json!({"type": "add", "screenType": "stage", "baseLabel": base, "outputTarget": target}),
                            cx);
                    });
                })
            };
            let output = self.runtime.output.read(cx);
            let displays = output
                .displays
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let mut outputs = vec![MenuEntry::Header(t.t("screenTargets.system").into())];
            for display in displays {
                let Some(id) = display["id"].as_str() else {
                    continue;
                };
                let (Some(width), Some(height)) = (
                    display["size"]["width"].as_u64(),
                    display["size"]["height"].as_u64(),
                ) else {
                    continue;
                };
                let label = display["label"].as_str().unwrap_or(id);
                let mut target = DeviceTarget::placeholder(width as usize, height as usize);
                target.kind = "display".into();
                target.id = id.to_owned();
                target.name = label.to_owned();
                outputs.push(
                    add(label.to_owned(), target)
                        .content(
                            div()
                                .flex()
                                .items_center()
                                .gap(cx.theme().metrics.space_sm)
                                .child(crate::settings::video_targets::monitor_preview(
                                    displays, id, cx,
                                ))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(label.to_owned())
                                        .child(format!("{width} × {height}")),
                                ),
                        )
                        .into(),
                );
            }
            if outputs.len() == 1 {
                outputs.push(
                    MenuItem::new(t.t("screenSettings.noDisplays"))
                        .disabled(true)
                        .into(),
                );
            }
            for (heading, label, kind) in [
                ("NDI".to_string(), "screenTargets.newNdi", "ndi"),
                (
                    t.t("screenTargets.placeholder"),
                    "screenTargets.newPlaceholder",
                    "placeholder",
                ),
            ] {
                outputs.push(MenuEntry::Header(heading.into()));
                if kind == "placeholder" {
                    outputs.push(
                        add(
                            t.t("screenTargets.placeholder"),
                            DeviceTarget::placeholder(1920, 1080),
                        )
                        .into(),
                    );
                }
                outputs.push(MenuEntry::Submenu {
                    label: t.t(label).into(),
                    disabled: false,
                    entries: crate::settings::video_extra::NDI_PRESETS
                        .iter()
                        .map(|(name, width, height, rate)| {
                            let mut target =
                                DeviceTarget::placeholder(*width as usize, *height as usize);
                            target.kind = kind.into();
                            target.frame_rate = *rate;
                            add((*name).into(), target).into()
                        })
                        .collect(),
                });
            }
            entries.push(MenuEntry::Submenu {
                label: t.t("stage.addScreen").into(),
                disabled: false,
                entries: outputs,
            });
            let create = owner.clone();
            entries.push(
                MenuItem::new(t.t("stage.newLayout"))
                    .on_click(move |_, _, cx| {
                        let _ = create.update(cx, |this, cx| {
                            this.creating = true;
                            this.renaming = None;
                            this.form.reset(json!({"title": t.t("stage.newLayout")}));
                            this.form.request_focus("title");
                            cx.notify();
                        });
                    })
                    .into(),
            );
        }
        entries.push(MenuEntry::Separator);
        entries.push(configure_item());
        Some(
            ContextMenu::new("stage-context", *point, entries, move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                });
            })
            .submenu_width(cx.theme().metrics.control_height * 12.),
        )
    }

    fn set_picker(&mut self, picker: Option<(String, Bounds<Pixels>)>, cx: &mut Context<Self>) {
        self.previews.retain(|key, _| !key.starts_with("pick:"));
        self.picker = picker;
        cx.notify();
    }

    /// The thumbnail of a layout, created the first time it is shown. `None` when the layout has no valid size.
    fn preview(
        &mut self,
        key: String,
        layout: &Value,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Preview>> {
        // The test dispatcher never parks while native stills render on their own threads.
        if cfg!(test) {
            return None;
        }
        let (source, size) = stage_source(layout, &self.runtime.content.read(cx).workspace_path)?;
        let (host, frames) = (self.runtime.host.clone(), self.frames.clone());
        let preview = self
            .previews
            .entry(key)
            .or_insert_with(|| cx.new(|cx| Preview::new(host, frames, cx)))
            .clone();
        preview.update(cx, |preview, cx| {
            preview.set_source(Some(source), Some(size), 0, cx)
        });
        Some(preview)
    }

    fn screen_patch(&mut self, screen_id: &str, patch: Value, cx: &mut Context<Self>) {
        let screens = self.screens(cx);
        let Some(current) = screens.get(screen_id) else {
            return;
        };
        let mutation = crate::settings::video::update_mutation(screen_id, current, patch);
        crate::output::windows::mutate_config(&self.runtime, mutation, cx);
    }

    /// The stage message field keeps its own state; each edit is saved as typed, in order, as React does.
    fn message_field(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        if let Some((state, _)) = &self.message {
            return state.clone();
        }
        let state = textarea_state(text.to_string(), window, cx);
        let subscription = cx.subscribe(&state, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = state.read(cx).value().to_string();
                let mutation = json!({"type": "setMessageText", "text": text});
                crate::cues::actions::edit_native_before_save(&this.runtime, cx, move |live| {
                    live["stageMessage"]["text"] = json!(text);
                    Ok(())
                });
                this.stage(mutation, cx);
            }
        });
        self.message = Some((state.clone(), subscription));
        state
    }

    fn set_message_visibility(&mut self, visible: bool, cx: &mut Context<Self>) {
        let Some((area, _)) = &self.message else {
            return;
        };
        let text = area.read(cx).value().to_string();
        let state = if visible { "visible" } else { "hidden" };
        crate::cues::actions::edit_native_before_save(&self.runtime, cx, move |live| {
            live["stageMessage"] = json!({"text": text, "state": state});
            Ok(())
        });
        self.stage(json!({"type": "setMessageState", "state": state}), cx);
    }
}

impl Render for StagePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t: Translator = Runtime::translator(cx);
        let theme = *cx.theme();
        let gap = theme.metrics.space_xs;
        let secondary = ButtonVariant::Secondary;
        let workspace = self.runtime.content.read(cx).workspace.clone();
        let layouts = workspace["stageLayouts"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let screens = stage_screens(&self.screens(cx));
        let order: Arc<[String]> = screens.iter().map(|(id, _)| id.clone()).collect();
        let message = workspace["stageMessage"].clone();
        let visible = self.runtime.output.read(cx).live["stageMessage"]["state"]
            .as_str()
            .or_else(|| message["state"].as_str())
            == Some("visible");
        let workspace_open = !self.runtime.content.read(cx).workspace_path.is_empty();
        let mut layout_menu = None;
        let mut column = div()
            .id("stage-panel")
            .debug_selector(|| "stage-panel".into())
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0();
        column = column.child(
            PanelHeader::new(t.t("utilityPanels.stage"))
                .prominent()
                .action(
                    IconButton::new("stage-create", "plus", t.t("stage.addScreen"))
                        .large_icon()
                        .disabled(!workspace_open)
                        .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                            this.set_picker(None, cx);
                            this.menu = Some((None, event.position()));
                            cx.notify();
                        })),
                ),
        );
        if self.creating {
            column = column
                .child(self.form.field(
                    "stage-new-layout",
                    &Spec::new("title", t.t("stage.newLayout"), Kind::Text),
                    title_form,
                    window,
                    cx,
                ))
                .child(small(
                    "stage-new-layout-save",
                    t.t("toolbar.editor.stage"),
                    ButtonVariant::Primary,
                    cx,
                    |this, cx| {
                        let title = get(&this.form.draft, "title")
                            .as_str()
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if !title.is_empty() {
                            this.creating = false;
                            this.stage(json!({"type":"createLayout", "title": title}), cx);
                        }
                    },
                ));
        }
        let mut screen_list = div()
            .id("stage-screens")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.screen_scroll)
            .px(theme.metrics.space_sm);
        if screens.is_empty() {
            screen_list = screen_list.child(EmptyState::new(t.t("stage.noScreens")));
        }
        for (id, screen) in screens {
            let label = screen["label"]
                .as_str()
                .filter(|label| !label.is_empty())
                .unwrap_or(&id)
                .to_string();
            let weak = cx.weak_entity();
            let menu_id = id.clone();
            let select_id = id.clone();
            let order = order.clone();
            let highlighted = self.selection.contains(&id);
            let chosen =
                crate::settings::video_extra::effective_stage_layout(&screen, &workspace, &id);
            let selected = chosen.and_then(|layout| layout["id"].as_str());
            let title = chosen
                .and_then(|layout| layout["title"].as_str())
                .map_or_else(|| t.t("stage.noLayout"), str::to_string);
            let shown = chosen.and_then(|layout| self.preview(format!("row:{id}"), layout, cx));
            let bounds = std::rc::Rc::new(std::cell::Cell::new(None));
            let measured = bounds.clone();
            let trigger = NativeButton::new(SharedString::from(format!("stage-picker-{id}")))
                .debug_selector(|| format!("stage-picker-{id}"))
                .accessibility_label(t.t("stage.theme"))
                .disabled(layouts.is_empty())
                .relative()
                .w_full()
                .flex()
                .items_center()
                .gap(gap)
                .child(
                    gpui::canvas(
                        move |bounds, _, _| measured.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .child(icon("arrows-up-down").text_color(theme.colors.text_muted))
                .child(div().flex_1().min_w_0().child(thumbnail(shown, cx)))
                .on_click(cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.menu = None;
                        this.set_picker(bounds.get().map(|bounds| (id.clone(), bounds)), cx);
                    }
                }));
            if let Some((_, bounds)) = self
                .picker
                .as_ref()
                .filter(|(screen, _)| screen == &id)
                .cloned()
            {
                let mut entries = Vec::new();
                if let Some((layout, slide)) = chosen
                    .and_then(|layout| layout["id"].as_str().zip(layout["slide"]["id"].as_str()))
                {
                    let (layout, slide, open) =
                        (layout.to_owned(), slide.to_owned(), self.open.clone());
                    entries.push(
                        MenuItem::new(t.t("stage.editSelectedLayout"))
                            .on_click(move |_, _, cx| {
                                open(DocumentKind::Stage, &layout, &slide, cx)
                            })
                            .into(),
                    );
                    entries.push(MenuEntry::Separator);
                }
                entries.extend(layouts.iter().filter_map(|layout| {
                    let value = layout["id"].as_str()?.to_owned();
                    let name = layout["title"].as_str()?.to_owned();
                    let preview = self.preview(format!("pick:{value}"), layout, cx);
                    let current = Some(value.as_str()) == selected;
                    let (runtime, screen_id) = (self.runtime.clone(), id.clone());
                    let item = MenuItem::new(name.clone());
                    let item = if current { item.icon("check") } else { item };
                    Some(
                        item.content(
                            div()
                                .debug_selector(|| format!("stage-pick-{id}-{value}"))
                                .flex()
                                .items_center()
                                .gap(theme.metrics.space_sm)
                                .py(gap)
                                .child(
                                    div()
                                        .flex_none()
                                        .w(theme.metrics.space_lg * 5.)
                                        .child(thumbnail(preview, cx)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .pr(theme.metrics.space_sm)
                                        .truncate()
                                        .child(name),
                                ),
                        )
                        .on_click(move |_, _, cx| assign_layout(&runtime, &screen_id, &value, cx))
                        .into(),
                    )
                }));
                layout_menu = Some(
                    ContextMenu::new(
                        "stage-layout-menu",
                        bounds.bottom_left(),
                        entries,
                        move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| this.set_picker(None, cx));
                        },
                    )
                    .attached_to(bounds)
                    .width(theme.metrics.space_lg * 18.)
                    .max_height(theme.metrics.control_height_compact * 14.),
                );
            }
            let row = div()
                .id(SharedString::from(format!("stage-row-{id}")))
                .debug_selector({
                    let id = id.clone();
                    move || format!("stage-row-{id}")
                })
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        this.selection.context(&menu_id);
                        this.set_picker(None, cx);
                        this.menu = Some((Some(menu_id.clone()), event.position));
                        cx.notify();
                    }),
                )
                .flex()
                .items_center()
                .gap(gap)
                .py(gap)
                .when(highlighted, |row| row.bg(theme.colors.selected))
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    this.selection.select(&order, &select_id, event.modifiers());
                    cx.notify();
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().child(label.clone()))
                        .child(
                            div()
                                .truncate()
                                .text_size(theme.metrics.font_sm)
                                .text_color(theme.colors.text_muted)
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .w(theme.metrics.space_lg * 8.)
                        .child(trigger),
                );
            screen_list = screen_list.child(row);
            if self.renaming.as_deref() == Some(id.as_str()) {
                screen_list = screen_list.child(
                    div()
                        .flex()
                        .gap(gap)
                        .child(self.form.field(
                            "stage-name",
                            &Spec::new("title", t.t("common.rename"), Kind::Text),
                            title_form,
                            window,
                            cx,
                        ))
                        .child(small(
                            format!("stage-rename-save-{id}"),
                            t.t("automation.macros.save"),
                            ButtonVariant::Primary,
                            cx,
                            {
                                let id = id.clone();
                                move |this, cx| {
                                    let label = get(&this.form.draft, "title")
                                        .as_str()
                                        .unwrap_or("")
                                        .trim()
                                        .to_string();
                                    this.renaming = None;
                                    if !label.is_empty() {
                                        this.screen_patch(&id, json!({"label": label}), cx);
                                    }
                                    this.form.reset(json!({"title": ""}));
                                    cx.notify();
                                }
                            },
                        ))
                        .child(small(
                            format!("stage-rename-cancel-{id}"),
                            t.t("common.cancel"),
                            secondary,
                            cx,
                            |this, cx| {
                                this.renaming = None;
                                this.form.reset(json!({"title": ""}));
                                cx.notify();
                            },
                        )),
                );
            }
        }
        column = column.child(screen_list);
        let area = self.message_field(message["text"].as_str().unwrap_or(""), window, cx);
        column = column.child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(gap)
                .p(theme.metrics.space_sm)
                .border_t_1()
                .border_color(if visible {
                    theme.colors.live
                } else {
                    theme.colors.border_strong
                })
                .bg(theme.colors.panel_bg_strong)
                .child(Field::new(
                    t.t("stage.message"),
                    div().debug_selector(|| "stage-message".into()).child(
                        Textarea::new("stage-message", &area)
                            .rows(2.)
                            .disabled(!workspace_open),
                    ),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(gap)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(theme.metrics.font_sm)
                                .text_color(theme.colors.text_muted)
                                .child(t.t("stage.messageHelp")),
                        )
                        .child(
                            small(
                                "stage-message-toggle",
                                t.t(if visible { "stage.hide" } else { "stage.show" }),
                                if visible {
                                    ButtonVariant::Danger
                                } else {
                                    ButtonVariant::Primary
                                },
                                cx,
                                move |this, cx| this.set_message_visibility(!visible, cx),
                            )
                            .compact()
                            .disabled(!workspace_open),
                        ),
                ),
        );
        if !self.status.is_empty() {
            column = column.child(
                div()
                    .id("stage-status")
                    .role(gpui::Role::Alert)
                    .child(t.t(&self.status)),
            );
        }
        column.children(self.context_menu(cx)).children(layout_menu)
    }
}
