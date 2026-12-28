use crate::cues::actions;
use gpui::{
    div, prelude::*, Context, Entity, FocusHandle, MouseButton, Pixels, Point, Render,
    Subscription, WeakEntity, Window,
};
use orbit_ui::controls::NativeButton as Button;
use orbit_ui::controls::{tooltip_text, ContextMenu, EmptyState, MenuItem, Select, SelectOption};
use orbit_ui::{ActiveTheme, FrameSize, Translator};
use serde_json::Value;

use super::{
    clear_icons::ClearIcon,
    preview::{Preview, Source},
};
use crate::collections::model::natural_cmp;
use crate::state::runtime::Runtime;

/// `getPreviewScreenEntries`: audience first, then stage.
pub fn screens(snapshot: &Value) -> Vec<(String, Value)> {
    let Some(config) = snapshot["screenConfig"].as_object() else {
        return Vec::new();
    };
    let mut screens = config
        .iter()
        .map(|(id, config)| (id.clone(), config.clone()))
        .collect::<Vec<_>>();
    screens.sort_by(|(a, first), (b, second)| {
        let stage =
            |id: &str, config: &Value| config["type"] == "stage" || id.starts_with("stage-");
        stage(a, first)
            .cmp(&stage(b, second))
            .then_with(|| natural_cmp(a, b))
    });
    screens
}

/// Ignores `enabled`: turning outputs on or off must not switch the preview to another screen.
pub fn selected_screen<'a>(
    screens: &'a [(String, Value)],
    selected: &str,
) -> Option<&'a (String, Value)> {
    screens
        .iter()
        .find(|(id, _)| id == selected)
        .or(screens.first())
}

/// The documented `normalizeOutputSize` default.
pub fn screen_size(config: &Value) -> FrameSize {
    let (width, height) = if config["canvasSize"].is_object() {
        (
            &config["canvasSize"]["width"],
            &config["canvasSize"]["height"],
        )
    } else if config["targetType"] == "ndi" {
        (&config["ndiWidth"], &config["ndiHeight"])
    } else {
        (&config["width"], &config["height"])
    };
    match (width.as_f64(), height.as_f64()) {
        (Some(width), Some(height))
            if width.is_finite()
                && height.is_finite()
                && width.round() > 0.
                && height.round() > 0. =>
        {
            FrameSize {
                width: width.round() as u32,
                height: height.round() as u32,
            }
        }
        _ => FrameSize {
            width: 1920,
            height: 1080,
        },
    }
}

pub fn screen_size_for_displays(config: &Value, displays: &Value) -> FrameSize {
    if config["canvasSize"].is_object() {
        return screen_size(config);
    }
    if config["targetType"] == "display" {
        if let Some(display) = displays.as_array().and_then(|displays| {
            displays
                .iter()
                .find(|display| display["id"] == config["targetId"])
        }) {
            return screen_size(&display["size"]);
        }
    }
    screen_size(config)
}

// Grouped screens have no single physical picture of the entire canvas. A corner-pinned output carries a
// warped picture with black around it, so the preview renders the logical screen instead.
fn monitor_target(id: &str, config: &Value) -> Option<String> {
    let layout = &config["outputLayout"];
    if layout.is_null() {
        return Some(id.to_owned());
    }
    if !matches!(layout["mode"].as_str(), Some("single" | "mirror")) {
        return None;
    }
    let device = layout["outputs"]
        .as_array()?
        .iter()
        .find(|item| item["target"]["kind"] != "placeholder" && item["cornerPin"].is_null())?;
    Some(orbit_host::output_layout::physical_id(
        id,
        device["id"].as_str()?,
    ))
}

pub struct OutputView {
    runtime: Runtime,
    previews: std::collections::HashMap<String, Entity<Preview>>,
    expanded: Option<String>,
    expanded_focus: FocusHandle,
    list_focus: FocusHandle,
    scroll: gpui::ScrollHandle,
    meters: Option<Entity<super::meters::ProgramMeters>>,
    preview_menu: Option<Point<Pixels>>,
    _subscriptions: [Subscription; 2],
    menu: Option<Point<Pixels>>,
    freeze_menu: Option<gpui::Bounds<Pixels>>,
    focus: FocusHandle,
    owner: WeakEntity<crate::view::AppView>,
}

impl OutputView {
    pub fn new(
        runtime: Runtime,
        owner: WeakEntity<crate::view::AppView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.observe(&runtime.output, |_, _, cx| cx.notify()),
            cx.observe(&runtime.content, |_, _, cx| cx.notify()),
        ];
        Self {
            runtime,
            previews: Default::default(),
            expanded: None,
            expanded_focus: cx.focus_handle(),
            list_focus: cx.focus_handle(),
            scroll: gpui::ScrollHandle::new(),
            meters: None,
            preview_menu: None,
            _subscriptions: subscriptions,
            menu: None,
            freeze_menu: None,
            focus: cx.focus_handle(),
            owner,
        }
    }
}

impl OutputView {
    fn close_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.expanded = None;
        self.list_focus.focus(window, cx);
        cx.notify();
    }

    fn enlarged(
        &self,
        preview: Entity<Preview>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let viewport = window.viewport_size();
        let theme = *cx.theme();
        let close = cx.global::<Translator>().t("common.close");
        gpui::deferred(
            gpui::anchored().position(Point::default()).child(
                div()
                    .id("expanded-preview")
                    .relative()
                    .occlude()
                    .w(viewport.width)
                    .h(viewport.height)
                    .track_focus(&self.expanded_focus)
                    .on_click(cx.listener(|view, _, window, cx| view.close_preview(window, cx)))
                    .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            view.close_preview(window, cx);
                        }
                    }))
                    .child(preview)
                    .child(
                        div()
                            .absolute()
                            .top(theme.metrics.space_sm)
                            .right(theme.metrics.space_sm)
                            .bg(theme.colors.panel_bg)
                            .rounded(theme.metrics.radius_sm)
                            .child(
                                orbit_ui::controls::IconButton::new("close-preview", "x", close)
                                    .toolbar()
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.close_preview(window, cx)
                                    })),
                            ),
                    ),
            ),
        )
        .into_any_element()
    }

    fn meter_menu(&self, visible: bool, cx: &mut Context<Self>) -> Option<ContextMenu> {
        let position = self.preview_menu?;
        let owner = cx.weak_entity();
        let dismiss = owner.clone();
        let entry = MenuItem::new(cx.global::<Translator>().t("output.showMeters"))
            .checked(visible)
            .on_click(move |_, window, cx| {
                let _ = owner.update(cx, |view, cx| {
                    view.runtime
                        .edit_preview(cx, |output| output.preview.hide_meters = visible);
                    view.close_meter_menu(window, cx);
                });
            });
        Some(ContextMenu::new(
            "program-meter-menu",
            position,
            vec![entry.into()],
            move |_, window, cx| {
                let _ = dismiss.update(cx, |view, cx| view.close_meter_menu(window, cx));
            },
        ))
    }

    fn close_meter_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview_menu = None;
        self.list_focus.focus(window, cx);
        cx.notify();
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close_freeze_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.freeze_menu = None;
        self.list_focus.focus(window, cx);
        cx.notify();
    }

    fn freeze_menu(&self, releases: bool, cx: &mut Context<Self>) -> Option<ContextMenu> {
        let bounds = self.freeze_menu?;
        let t = *cx.global::<Translator>();
        let entries = [
            ("output.resetFreeze", false),
            ("output.resetFreezeAndRelease", true),
        ]
        .into_iter()
        .map(|(label, release)| {
            let owner = cx.weak_entity();
            MenuItem::new(t.t(label))
                .checked(release == releases)
                .on_click(move |_, window, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        view.runtime.edit_preview(cx, |output| {
                            output.preview.reset_releases_freeze = release;
                        });
                        view.close_freeze_menu(window, cx);
                    });
                })
                .into()
        })
        .collect();
        let dismiss = cx.weak_entity();
        Some(
            ContextMenu::new(
                "preview-freeze-menu",
                bounds.bottom_left(),
                entries,
                move |_, window, cx| {
                    let _ = dismiss.update(cx, |view, cx| view.close_freeze_menu(window, cx));
                },
            )
            .attached_to(bounds),
        )
    }

    fn clear_menu(&self, cx: &mut Context<Self>) -> Option<ContextMenu> {
        let position = self.menu?;
        let t = *cx.global::<Translator>();
        let weak = cx.weak_entity();
        let entries = vec![
            MenuItem::new(t.t("clearGroups.configure"))
                .on_click(move |_, window, cx| {
                    weak.update(cx, |view, cx| {
                        view.close_menu(window, cx);
                        crate::view::request_auxiliary(
                            view.runtime.host.clone(),
                            serde_json::json!({"kind":"settings","panel":crate::settings::CLEAR_GROUPS_PANEL}),
                            view.owner.clone(),
                            cx,
                        );
                    })
                    .ok();
                })
                .into(),
        ];
        let weak = cx.weak_entity();
        Some(ContextMenu::new(
            "preview-clear-menu",
            position,
            entries,
            move |_, window, cx| {
                weak.update(cx, |view, cx| view.close_menu(window, cx)).ok();
            },
        ))
    }
}

impl Render for OutputView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let output = self.runtime.output.read(cx);
        let entries = output
            .snapshot
            .as_ref()
            .map_or_else(Vec::new, |snapshot| screens(snapshot));
        let ids = output.preview_selection(&entries);
        let multiple = output.preview.multiple;
        let show_meters = !output.preview.hide_meters;
        let selected_id = ids.first().cloned();
        // The monitor shows the program. A preview that left a frozen program renders its own scene.
        let frozen_scene = output
            .snapshot
            .as_ref()
            .is_some_and(|scene| scene["outputFrozen"] == true);
        let pictures = ids
            .iter()
            .filter_map(|id| {
                let (_, config) = entries.iter().find(|(key, _)| key == id)?;
                Some((
                    id.clone(),
                    config["label"].as_str().unwrap_or(id).to_owned(),
                    Source::output(id, output),
                    monitor_target(id, config).filter(|_| {
                        !frozen_scene
                            || self
                                .runtime
                                .host
                                .preview_on_air(id)
                                .unwrap_or_else(|error| {
                                    eprintln!("Frozen preview: {error}");
                                    false
                                })
                    }),
                    screen_size_for_displays(config, &output.displays),
                ))
            })
            .collect::<Vec<_>>();
        let revision = output.committed_revision;
        let error = output
            .link_error
            .clone()
            .or_else(|| output.error.clone())
            .or_else(|| output.device_error.clone());
        let settings = output.settings.clone();
        let frozen = output.live["outputFrozen"] == true;
        let undoable = output.held.is_some();
        let reset_releases = output.preview.reset_releases_freeze;
        let reset_label = t.t(if reset_releases {
            "output.resetFreezeAndRelease"
        } else {
            "output.resetFreeze"
        });
        let content = self.runtime.content.read(cx);
        let all = content.workspace["clearGroups"]
            .as_array()
            .and_then(|groups| orbit_host::clear_groups::builtin(groups));
        let live = &output.live;
        let has_live = [
            ("slide", !live["liveSlideId"].is_null()),
            ("video-input", !live["liveVideoInputId"].is_null()),
            ("messages", !live["activeMessageId"].is_null()),
            ("stage-messages", live["stageMessage"]["state"] == "visible"),
            ("announcements", !live["announcements"].is_null()),
            (
                "audio",
                live["audioId"].as_str().is_some_and(|id| !id.is_empty()),
            ),
            (
                "background",
                live["backgroundId"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty()),
            ),
            (
                "prop",
                live["livePropIds"]
                    .as_array()
                    .is_some_and(|ids| !ids.is_empty()),
            ),
        ]
        .into_iter()
        .any(|(layer, active)| {
            active
                && all.is_none_or(|group| {
                    group["layers"]
                        .as_array()
                        .is_some_and(|layers| layers.iter().any(|item| item == layer))
                })
        });
        let clear_groups = preview_clear_groups(&content.workspace)
            .enumerate()
            .filter_map(|(index, group)| {
                let built_in = Some(group) == all;
                let active = built_in && has_live;
                let icon = ClearIcon::new(
                    group,
                    if built_in {
                        "x".to_owned()
                    } else {
                        (index + 1).to_string()
                    },
                    if active {
                        theme.colors.text_strong
                    } else {
                        theme.colors.text_muted
                    },
                    theme.metrics.space_lg,
                );
                Some((
                    group["id"].as_str()?.to_owned(),
                    super::clear_icons::title(group, &t),
                    built_in,
                    active,
                    icon,
                ))
            })
            .collect::<Vec<_>>();
        if show_meters {
            self.meters
                .get_or_insert_with(|| {
                    cx.new(|cx| super::meters::ProgramMeters::new(&self.runtime, cx))
                })
                .update(cx, |meters, cx| meters.set_layout(&settings, cx));
        } else {
            self.meters = None;
        }
        self.previews.retain(|id, _| ids.contains(id));
        if self.expanded.as_ref().is_some_and(|id| !ids.contains(id)) {
            self.close_preview(window, cx);
        }
        let mut tiles = Vec::new();
        let mut overlay = None;
        for (id, label, source, monitor, size) in pictures {
            let preview = self
                .previews
                .entry(id.clone())
                .or_insert_with(|| {
                    cx.new(|cx| {
                        Preview::new(self.runtime.host.clone(), self.runtime.frames.clone(), cx)
                    })
                })
                .clone();
            preview.update(cx, |view, cx| {
                view.monitor = monitor;
                view.set_source(Some(source), Some(size), revision, cx);
            });
            let expanded = self.expanded.as_ref() == Some(&id);
            if expanded {
                overlay = Some(self.enlarged(preview.clone(), window, cx));
            }
            let bounds = preview.read(cx).canvas_bounds.clone();
            let pointer = bounds.clone();
            let tile = Button::new(gpui::SharedString::from(format!("preview-{id}")))
                .accessibility_label(format!("{} · {label}", t.t("output.enlargePreview")))
                .relative()
                .w_full()
                .overflow_hidden()
                .when(ids.len() > 1, |el| {
                    el.flex_none()
                        .aspect_ratio(size.width as f32 / size.height as f32)
                })
                .when(ids.len() == 1, |el| el.h_full())
                .when(!expanded, |el| {
                    el.child(preview).child(
                        gpui::canvas(
                            move |_, window, _| {
                                window.insert_hitbox(pointer.get(), gpui::HitboxBehavior::Normal)
                            },
                            |_, hitbox, window, _| {
                                window.set_cursor_style(gpui::CursorStyle::PointingHand, &hitbox);
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                })
                .on_click(
                    cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                        if !matches!(event, gpui::ClickEvent::Keyboard(_))
                            && !bounds.get().contains(&event.position())
                        {
                            return;
                        }
                        view.expanded = Some(id.clone());
                        view.expanded_focus.focus(window, cx);
                        cx.notify();
                    }),
                );
            tiles.push(
                div()
                    .w_full()
                    .flex_none()
                    .when(ids.len() == 1, |el| el.h_full())
                    .when(ids.len() > 1, |el| {
                        el.child(
                            div()
                                .h(theme.metrics.row_height)
                                .px(theme.metrics.space_xs)
                                .text_size(theme.metrics.font_sm)
                                .text_color(theme.colors.text)
                                .truncate()
                                .child(label),
                        )
                    })
                    .child(tile),
            );
        }
        let toggle = self.runtime.clone();
        let checked = ids.clone();
        let summary = (ids.len() > 1).then(|| {
            entries
                .iter()
                .filter(|(id, _)| ids.contains(id))
                .map(|(id, config)| config["label"].as_str().unwrap_or(id))
                .collect::<Vec<_>>()
                .join(", ")
        });
        let runtime = self.runtime.clone();
        let settings_host = self.runtime.host.clone();
        let settings_owner = self.owner.clone();
        let options = entries
            .iter()
            .map(|(id, config)| {
                SelectOption::new(
                    id.clone(),
                    config["label"].as_str().unwrap_or(id).to_string(),
                )
            })
            .collect();
        let ready = revision > 0;
        let clear_rail = (!clear_groups.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .h_full()
                .min_h_0()
                .w(theme.metrics.control_height)
                .bg(theme.colors.panel_bg)
                .children(clear_groups.into_iter().enumerate().map(
                    |(index, (id, title, built_in, active, icon))| {
                        let runtime = self.runtime.clone();
                        let selector = if built_in {
                            "cue-clear-all".into()
                        } else {
                            format!("cue-clear-group-{id}")
                        };
                        let bounds = std::rc::Rc::new(std::cell::Cell::new(
                            gpui::Bounds::<Pixels>::default(),
                        ));
                        let anchor = bounds.clone();
                        let background = if active {
                            theme.colors.danger
                        } else {
                            theme.colors.panel_bg
                        };
                        Button::new(gpui::SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .when(index == 0, |button| button.track_focus(&self.focus))
                            .accessibility_label(title.clone())
                            .tooltip(tooltip_text(title))
                            .disabled(!ready)
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .bg(background)
                            .when(index > 0, |button| {
                                button.border_t_1().border_color(theme.colors.border_strong)
                            })
                            .hover(|style| {
                                style.bg(if active {
                                    theme.colors.danger
                                } else {
                                    theme.colors.control_bg_hover
                                })
                            })
                            .focus_visible(|style| {
                                style.border_2().border_color(theme.colors.focus_ring)
                            })
                            .child(
                                div()
                                    .when(active, |el| {
                                        el.debug_selector(|| "cue-clear-all-live".into())
                                    })
                                    .child(icon),
                            )
                            .child(
                                gpui::canvas(move |rect, _, _| bounds.set(rect), |_, _, _, _| {})
                                    .absolute()
                                    .size_full(),
                            )
                            .on_click(move |_, _, cx| actions::clear_group(&runtime, &id, cx))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|view, event: &gpui::MouseDownEvent, _, cx| {
                                    view.menu = Some(event.position);
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            )
                            .on_key_down(cx.listener(
                                move |view, event: &gpui::KeyDownEvent, _, cx| {
                                    if event.keystroke.key == "contextmenu"
                                        || (event.keystroke.key == "f10"
                                            && event.keystroke.modifiers.shift)
                                    {
                                        view.menu = Some(anchor.get().bottom_left());
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                },
                            ))
                    },
                ))
        });
        let menu = self.clear_menu(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .overflow_hidden()
                    .child(
                        div()
                            .debug_selector(|| "program-preview".into())
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|view, event: &gpui::MouseDownEvent, _, cx| {
                                    view.preview_menu = Some(event.position);
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            )
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .relative()
                            .bg(theme.colors.canvas_bg)
                            .child(
                                div()
                                    .id("preview-list")
                                    .track_focus(&self.list_focus)
                                    .size_full()
                                    .when(ids.len() > 1, |list| {
                                        list.overflow_y_scroll().track_scroll(&self.scroll)
                                    })
                                    .children(tiles),
                            )
                            .when(ids.len() > 1, |el| {
                                el.child(orbit_ui::controls::Scrollbar::vertical(
                                    "preview-scroll",
                                    &self.scroll,
                                ))
                            })
                            .children(self.meters.clone()),
                    )
                    .children(clear_rail)
                    .child(crate::cues::layer_rail(&self.runtime, cx)),
            )
            .when_some(error, |element, error| {
                element.child(
                    div()
                        .id("output-clear-error")
                        .role(gpui::Role::Alert)
                        .child(EmptyState::new(t.t(&error))),
                )
            })
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(theme.colors.border_soft)
                    .pl(theme.metrics.space_xs)
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .debug_selector(|| "preview-screen-controls".into())
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .child(
                                div().flex_1().min_w_0().child(
                                    Select::new("preview-screen", options, selected_id)
                                        .when(multiple, |select| select.multiple(checked))
                                        .value_label(summary)
                                        .scrollbar(8)
                                        .compact()
                                        .disabled(entries.is_empty())
                                        .label(t.t("output.previewScreen"))
                                        .on_change(move |id, _, cx| {
                                            runtime.edit_preview(cx, |output| {
                                                output.choose_preview(id)
                                            })
                                        }),
                                ),
                            )
                            .child(
                                orbit_ui::controls::IconButton::new(
                                    "preview-multiple",
                                    "layout-grid",
                                    t.t("output.multiplePreviews"),
                                )
                                .selected(multiple)
                                .disabled(entries.is_empty())
                                .on_click(move |_, _, cx| {
                                    toggle.edit_preview(cx, |output| {
                                        if !multiple && output.preview.screens.is_empty() {
                                            output.preview.screens = ids.clone();
                                        }
                                        output.preview.multiple = !multiple;
                                    })
                                }),
                            )
                            .child(
                                orbit_ui::controls::IconButton::new(
                                    "preview-screen-settings",
                                    "settings",
                                    t.t("settings.nav.video"),
                                )
                                .on_click(move |_, _, cx| {
                                    crate::view::request_auxiliary(
                                        settings_host.clone(),
                                        serde_json::json!({"kind":"settings","panel":"video"}),
                                        settings_owner.clone(),
                                        cx,
                                    )
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(gpui::relative(0.28))
                            .min_w_0()
                            .border_l_1()
                            .border_color(theme.colors.border_soft)
                            .flex()
                            .child(
                                preview_action(
                                    "preview-freeze",
                                    t.t("output.freeze"),
                                    "player-pause",
                                    ready,
                                    frozen,
                                    cx,
                                )
                                .when(frozen, |button| button.w(gpui::relative(0.8)))
                                .child(div().min_w_0().truncate().child(t.t("output.freeze")))
                                .tooltip(tooltip_text(t.t(if frozen {
                                    "output.unfreeze"
                                } else {
                                    "output.freeze"
                                })))
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        super::scene::toggle_freeze(&this.runtime, cx);
                                    },
                                )),
                            )
                            .when(frozen, |el| {
                                let bounds = std::rc::Rc::new(std::cell::Cell::new(
                                    gpui::Bounds::<Pixels>::default(),
                                ));
                                let anchor = bounds.clone();
                                let key_anchor = bounds.clone();
                                el.child(
                                    preview_action(
                                        "preview-freeze-undo",
                                        reset_label.clone(),
                                        "arrow-back-up",
                                        ready && undoable,
                                        false,
                                        cx,
                                    )
                                    .w(gpui::relative(0.2))
                                    .px_0()
                                    .border_l_1()
                                    .border_color(theme.colors.border_soft)
                                    .tooltip(tooltip_text(reset_label))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        super::scene::reset_freeze(
                                            &this.runtime,
                                            reset_releases,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        gpui::canvas(
                                            move |rect, _, _| bounds.set(rect),
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .size_full(),
                                    )
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(
                                            move |view, _: &gpui::MouseDownEvent, _, cx| {
                                                view.freeze_menu = Some(anchor.get());
                                                cx.stop_propagation();
                                                cx.notify();
                                            },
                                        ),
                                    )
                                    .on_key_down(cx.listener(
                                        move |view, event: &gpui::KeyDownEvent, _, cx| {
                                            if event.keystroke.key == "contextmenu"
                                                || (event.keystroke.key == "f10"
                                                    && event.keystroke.modifiers.shift)
                                            {
                                                view.freeze_menu = Some(key_anchor.get());
                                                cx.stop_propagation();
                                                cx.notify();
                                            }
                                        },
                                    )),
                                )
                            }),
                    ),
            )
            .when_some(menu, |el, menu| el.child(menu))
            .children(self.meter_menu(show_meters, cx))
            .children(self.freeze_menu(reset_releases, cx))
            .children(overlay)
    }
}

fn preview_clear_groups(
    workspace: &impl orbit_host::WorkspaceRead,
) -> impl Iterator<Item = &Value> {
    let groups = workspace["clearGroups"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    groups
        .iter()
        .filter(|group| group["hiddenInPreview"] != true)
        .take(5)
}

fn preview_action(
    id: &'static str,
    label: String,
    icon: &'static str,
    enabled: bool,
    selected: bool,
    cx: &gpui::App,
) -> Button {
    let theme = cx.theme();
    Button::new(id)
        .debug_selector(move || id.into())
        .accessibility_label(label)
        .disabled(!enabled)
        .selected(selected)
        .w_full()
        .min_w_0()
        .h(theme.metrics.control_height_compact)
        .flex()
        .items_center()
        .justify_center()
        .gap(theme.metrics.space_xs)
        .px(theme.metrics.space_xs)
        .bg(if selected {
            theme.colors.selected
        } else {
            theme.colors.control_bg
        })
        .text_color(theme.colors.text)
        .text_size(theme.metrics.font_sm)
        .hover(|style| {
            style.bg(if selected {
                theme.colors.selected
            } else {
                theme.colors.control_bg_hover
            })
        })
        .focus_visible(|style| style.border_2().border_color(theme.colors.focus_ring))
        .child(orbit_ui::icon(icon).text_color(theme.colors.text))
}
