use super::{
    catalog::{Field as Spec, Kind, Target},
    content_document::DocumentKind,
    view::{CanvasEvent, SlideCanvas},
};
use crate::{media::video_loop::RETRIGGER, settings::rows::Choices};
use gpui::{div, prelude::*, AnyElement, Context, SharedString, Window};
use orbit_ui::{
    controls::{
        ActionButton, ButtonVariant, EmptyState, Field, IconButton, MenuItem, PanelHeader, Select,
        SelectOption,
    },
    ActiveTheme, Translator,
};
use serde_json::{json, Value};

/// Stands in for the action ID of the media that is connected to the slide itself.
const SLIDE_MEDIA: &str = "slide-media";

pub(super) struct PendingMedia {
    pub asset: Value,
    navigation: u64,
    action: Option<String>,
}

impl SlideCanvas {
    pub(super) fn pending_media(&self) -> Option<&PendingMedia> {
        self.editor
            .pending_media
            .as_ref()
            .filter(|pending| pending.navigation == self.navigation_id)
    }

    pub(super) fn media_preview_slide(&self) -> Option<Value> {
        let pending = self.pending_media()?;
        patch_action(
            &self.slide,
            "media",
            pending.action.as_deref(),
            pending.asset["id"].as_str(),
            std::slice::from_ref(&pending.asset),
        )
        .ok()
    }

    pub(super) fn theme_media_action(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let label = t.t("gpui.editor.mediaAction");
        let disabled = self.document_controls_disabled();
        let action = self.slide["actions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|action| action["type"] == "media");
        let action_id = action
            .and_then(|action| action["id"].as_str())
            .map(str::to_owned);
        let target_id = action
            .and_then(|action| action["targetId"].as_str())
            .map(str::to_owned);
        let content = self.runtime.content.read(cx);
        let media = content.workspace["media"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|asset| matches!(asset["type"].as_str(), Some("image" | "video")));
        let current = target_id
            .as_deref()
            .and_then(|id| media.clone().find(|asset| asset["id"] == id));
        let title = current
            .and_then(|asset| asset["title"].as_str())
            .or(target_id.as_deref())
            .map(str::to_owned);
        let has_asset = current.is_some();
        let active = self.editor.action_picker == "theme-media";
        let mut section = div().flex().flex_col().gap(theme.metrics.space_xs);
        let header = PanelHeader::new(label.clone());
        if let Some(id) = action_id.clone() {
            section = section.child(
                header.action(
                    IconButton::new("theme-media-action-remove", "trash", t.t("common.remove"))
                        .disabled(disabled)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.patch_inline_action("media", Some(&id), None, cx);
                        })),
                ),
            );
        } else {
            section = section.child(
                header.action(
                    IconButton::new("theme-media-action-add", "plus", label.clone())
                        .selected(active)
                        .disabled(disabled)
                        .on_click(cx.listener(|view, _, _, cx| view.toggle_theme_media_picker(cx))),
                ),
            );
        }
        if let Some(title) = title {
            section = section
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme.metrics.space_xs)
                        .child(orbit_ui::icon("polaroid").text_color(theme.colors.text_muted))
                        .child(div().min_w_0().truncate().child(title)),
                )
                .child(
                    div()
                        .flex()
                        .gap(theme.metrics.space_xs)
                        .child(half_width(
                            ActionButton::new(
                                "theme-media-action-inspect",
                                t.t("theme.mediaAction.inspect"),
                            )
                            .compact()
                            .variant(ButtonVariant::Secondary)
                            .disabled(disabled || !has_asset)
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    if let Some(id) = target_id.clone() {
                                        cx.emit(CanvasEvent::InspectMedia(id));
                                    }
                                },
                            )),
                        ))
                        .child(half_width(
                            ActionButton::new(
                                "theme-media-action-choose",
                                t.t("theme.mediaAction.choose"),
                            )
                            .compact()
                            .variant(ButtonVariant::Secondary)
                            .disabled(disabled)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.toggle_theme_media_picker(cx);
                            })),
                        )),
                );
        }
        if active {
            let mut options = vec![SelectOption::new(
                String::new(),
                t.t("automation.macros.chooseTarget"),
            )];
            options.extend(media.filter_map(|asset| {
                Some(SelectOption::new(
                    asset["id"].as_str()?.to_owned(),
                    asset["title"].as_str()?.to_owned(),
                ))
            }));
            section = if options.len() == 1 {
                section.child(EmptyState::new(t.t("gpui.editor.noActionTargets")))
            } else {
                let weak = cx.weak_entity();
                section.child(
                    Select::new("theme-media-action-picker", options, String::new())
                        .compact()
                        .label(label)
                        .disabled(disabled)
                        .on_change(move |target, _, cx| {
                            weak.update(cx, |view, cx| {
                                view.patch_inline_action(
                                    "media",
                                    action_id.as_deref(),
                                    Some(&target),
                                    cx,
                                );
                            })
                            .ok();
                        }),
                )
            };
        }
        section.into_any_element()
    }

    fn toggle_theme_media_picker(&mut self, cx: &mut Context<Self>) {
        if self.editor.action_picker == "theme-media" {
            self.editor.action_picker.clear();
        } else {
            self.editor.action_picker = "theme-media".into();
        }
        cx.notify();
    }

    pub(super) fn document_inspector(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let mut body = div()
            .id("document-inspector-fields")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .p(theme.metrics.space_sm)
            .gap(theme.metrics.space_sm);
        let mut fields = self.document_fields(cx);
        macro_rules! append {
            ($keys:expr, $body:expr) => {{
                $keys.iter().fold($body, |body, key| {
                    if let Some(index) = fields.iter().position(|field| field.key == *key) {
                        body.child(self.inspector_field(fields.remove(index), window, cx))
                    } else {
                        body
                    }
                })
            }};
        }
        match self.document_tab() {
            "presentation" => {
                body = body.children(
                    self.root_document(cx)
                        .map(|root| self.background_field(Some(&root), cx)),
                );
                body = body.child(separator(cx));
                body = append!(&["presentation:size"], body);
                let mut widgets = self.document_tab_widgets(window, cx).into_iter();
                if let Some(transition) = widgets.next() {
                    body = body.child(separator(cx)).child(transition);
                }
                let display = self
                    .root_document(cx)
                    .is_some_and(|root| root["ccli"]["display"] != false);
                let weak = cx.weak_entity();
                body = body.child(separator(cx)).child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(t.t("gpui.editor.copyright"))
                        .child(
                            orbit_ui::controls::CheckboxField::new(
                                "ccli-display",
                                t.t("gpui.editor.ccliDisplay"),
                                display,
                            )
                            .disabled(self.document_controls_disabled())
                            .on_change(move |value, _, cx| {
                                weak.update(cx, |view, cx| {
                                    view.patch_document_field(
                                        &Spec::new(
                                            "presentation:display",
                                            Target::Document,
                                            Kind::Bool,
                                            json!(display),
                                        ),
                                        &json!(value),
                                        cx,
                                    );
                                })
                                .ok();
                            }),
                        ),
                );
                body = append!(
                    &[
                        "ccli:title",
                        "presentation:artistCredits",
                        "ccli:author",
                        "presentation:album",
                        "ccli:publisher",
                        "ccli:songNumber",
                        "ccli:copyrightYear"
                    ],
                    body
                );
                body = body.child(self.artwork_preview(cx));
                if let Some(artwork) = widgets.next() {
                    body = body.child(artwork);
                }
            }
            "slide" => {
                body = append!(&["slideEnabled"], body).child(separator(cx));
                body = append!(&["slideShortcut"], body).child(separator(cx));
                let label = fields
                    .iter()
                    .position(|field| field.key == "slideLabel")
                    .map(|index| fields.remove(index));
                let color = fields
                    .iter()
                    .position(|field| field.key == "labelColor")
                    .map(|index| fields.remove(index));
                if let (Some(label), Some(color)) = (label, color) {
                    let mut options =
                        vec![SelectOption::new(String::new(), t.t("cue.menu.noLabel"))];
                    let labels = crate::settings::slide_labels(&self.runtime, cx);
                    let selected = labels
                        .iter()
                        .find(|entry| label.value == entry.name && color.value == entry.color)
                        .map(|entry| entry.id.clone())
                        .unwrap_or_default();
                    options.extend(labels.iter().map(|entry| {
                        let title = if labels.iter().any(|other| {
                            other.id != entry.id
                                && other.name == entry.name
                                && other.color != entry.color
                        }) {
                            format!("{} ({})", entry.name, entry.color)
                        } else {
                            entry.name.clone()
                        };
                        SelectOption::new(entry.id.clone(), title)
                    }));
                    let weak = cx.weak_entity();
                    let field = label.clone();
                    let picker = Select::new("editor-slide-labels", options, selected)
                        .compact()
                        .value_label(Some(String::new()))
                        .label(t.t("gpui.editor.slideLabel"))
                        .disabled(self.document_controls_disabled())
                        .on_change(move |id, window, cx| {
                            let preset = labels.iter().find(|entry| entry.id == id);
                            let name = preset.map(|entry| entry.name.clone()).unwrap_or_default();
                            let value = preset
                                .map(|entry| json!({"name":entry.name,"color":entry.color}))
                                .unwrap_or_else(|| json!(""));
                            weak.update(cx, |view, cx| {
                                if let Some(input) = view.editor.inputs.get("slideLabel") {
                                    input.update(cx, |input, cx| {
                                        input.set_value(name.clone(), window, cx)
                                    });
                                }
                                view.patch_document_field(&field, &value, cx);
                            })
                            .ok();
                        });
                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.metrics.space_xs)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.inspector_field(label, window, cx)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .w(theme.metrics.control_height)
                                    .child(picker),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .w(theme.metrics.control_height * 2.)
                                    .child(self.inspector_field(color, window, cx)),
                            ),
                    );
                }
                body = body.child(separator(cx));
                body = body.child(self.background_field(None, cx));
                if let Some(chart) = self.document_tab_widgets(window, cx).into_iter().next() {
                    body = body.child(separator(cx)).child(chart);
                }
                for kind in ["media", "video-input"] {
                    body = body
                        .child(separator(cx))
                        .child(self.document_action_section(kind, window, cx));
                }
            }
            "build" => {
                let transition = match &self.editor.slide_transition {
                    Some(transition) => transition.clone(),
                    None => {
                        let runtime = self.runtime.clone();
                        let transition = cx.new(|cx| {
                            crate::transitions::TransitionDefaults::new(
                                crate::transitions::Kind::Slide,
                                runtime,
                                cx,
                            )
                        });
                        self.editor.slide_transition = Some(transition.clone());
                        transition
                    }
                };
                let preview = self.slide["transition"].clone();
                let expected = (self.theme_id.clone(), self.slide_id.clone());
                let owner = cx.weak_entity();
                transition.update(cx, |transition, _| {
                    transition.preview = Some(preview);
                    transition.on_change = Some(std::rc::Rc::new(move |value, cx| {
                        owner
                            .update(cx, |view, cx| {
                                if (view.theme_id.clone(), view.slide_id.clone()) == expected {
                                    view.set_inspector_transition(value, true, cx);
                                }
                            })
                            .ok();
                    }));
                    transition.item_id = Some(self.theme_id.clone());
                    transition.slide_id = Some(self.slide_id.clone());
                    transition.inspector = true;
                });
                body = body.child(transition);
                return div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(body)
                    .child(self.build_order(window, cx))
                    .into_any_element();
            }
            _ => {}
        }
        body.into_any_element()
    }

    pub(super) fn import_action_media(
        &mut self,
        mut media: Value,
        action: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = media["id"].as_str().map(str::to_owned) else {
            self.status = "Selected media has no ID.".into();
            return;
        };
        if let Some(fields) = media.as_object_mut() {
            orbit_host::apply_media_import_defaults(fields);
        }
        let runtime = self.runtime.clone();
        let host = runtime.host.clone();
        let path = self.workspace.clone();
        let scope = path.clone();
        let navigation = self.navigation_id;
        self.editor.picking_media_file = true;
        self.editor.pending_media = Some(PendingMedia {
            asset: media.clone(),
            navigation,
            action: action.clone(),
        });
        self.request_raster(cx);
        cx.notify();
        let answer = runtime.lanes.workspace(&path, move |_| {
            let mut snapshot = host.invoke(
                "readWorkspaceKeys",
                vec![
                    json!(scope),
                    json!(["media", "mediaLibraries"]),
                    Value::Null,
                ],
            )?;
            let revision = snapshot["revision"]
                .as_u64()
                .ok_or("Workspace revision is required.")?;
            if snapshot["workspace"]["mediaLibraries"]
                .as_array()
                .is_some_and(|libs| libs.iter().any(|lib| lib["id"] == "default-graphics"))
            {
                media["libraryId"] = json!("default-graphics");
            }
            let assets = snapshot["workspace"]["media"]
                .as_array_mut()
                .ok_or("Workspace media must be an array.")?;
            assets.push(media);
            host.invoke(
                "saveMediaSettings",
                vec![
                    json!(scope),
                    snapshot["workspace"]["media"].take(),
                    json!(revision),
                ],
            )
        });
        cx.spawn(async move |view, cx| {
            let result = match answer.await {
                Ok(Ok(mut response)) if response["workspace"]["media"].is_array() => {
                    Ok(response["workspace"]["media"].take())
                }
                Ok(Ok(_)) => Err("Saved workspace media must be an array.".into()),
                Ok(Err(error)) => Err(error),
                Err(_) => Err("The workspace queue stopped.".into()),
            };
            view.update(cx, |view, cx| {
                view.editor.picking_media_file = false;
                view.editor.pending_media = None;
                cx.notify();
                if runtime.content.read(cx).workspace_path != path {
                    return;
                }
                match result {
                    Ok(assets) => {
                        runtime.set_workspace_keys_then(
                            vec![("media".into(), assets)],
                            |content| content.items_generation += 1,
                            cx,
                        );
                        if view.active
                            && view.navigation_id == navigation
                            && view.document.is_some()
                        {
                            view.patch_inline_action("media", action.as_deref(), Some(&id), cx);
                        }
                    }
                    Err(error) => {
                        view.status = error;
                        view.request_raster(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn document_action_section(
        &self,
        kind: &'static str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let media = kind == "media";
        let label = t.t(if media {
            "gpui.editor.mediaAction"
        } else {
            "gpui.editor.videoInputAction"
        });
        let disabled = self.document_controls_disabled() || self.editor.picking_media_file;
        let mut section = div().flex().flex_col().gap(theme.metrics.space_xs);
        let preview = media.then(|| self.media_preview_slide()).flatten();
        let slide = preview.as_ref().unwrap_or(&self.slide);
        let connected = slide["mediaBackgroundId"]
            .as_str()
            .filter(|id| media && !id.is_empty())
            .map(|id| {
                let behavior = if slide["mediaBackgroundOnly"] == true {
                    json!("background")
                } else {
                    slide["mediaBackgroundBehavior"].clone()
                };
                json!({"id":SLIDE_MEDIA,"targetId":id,"details":{"backgroundBehavior":behavior}})
            });
        let actions = connected.iter().chain(
            slide["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| a["type"] == kind),
        );
        let pending = self.editor.action_picker == kind;
        let action_row = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .h(theme.metrics.header_height)
                .text_size(theme.metrics.font_sm)
                .child(div().min_w_0().truncate().child(label.clone()))
        };
        let empty = actions.clone().next().is_none();
        if empty && !pending {
            return section
                .child(
                    action_row().child(
                        IconButton::new(
                            SharedString::from(format!("add-{kind}-action")),
                            "plus",
                            label,
                        )
                        .disabled(disabled)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if media {
                                view.pick_visual_file(None, None, cx);
                            } else {
                                view.editor.action_picker = kind.into();
                                cx.notify();
                            }
                        })),
                    ),
                )
                .into_any_element();
        }
        for action in actions.map(Some).chain(pending.then_some(None)) {
            let id = action.and_then(|a| a["id"].as_str()).map(str::to_owned);
            let remove = id.clone();
            section = section.child(
                action_row().child(
                    IconButton::new(
                        SharedString::from(format!("remove-{kind}-{:?}", id)),
                        "trash",
                        t.t("common.remove"),
                    )
                    .disabled(disabled)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(id) = &remove {
                            view.patch_inline_action(kind, Some(id), None, cx);
                        } else {
                            view.editor.action_picker.clear();
                            cx.notify();
                        }
                    })),
                ),
            );
            let target = action.and_then(|a| a["targetId"].as_str()).unwrap_or("");
            let workspace = &self.runtime.content.read(cx).workspace;
            let mut behavior = if media { "foreground" } else { "video-input" };
            let mut transport = None;
            if media {
                let asset = workspace["media"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .chain(self.pending_media().map(|pending| &pending.asset))
                    .find(|a| a["id"] == target || a["sourceId"] == target);
                let path = asset
                    .and_then(|a| a["sourcePath"].as_str())
                    .map(str::to_owned);
                let title = path
                    .as_deref()
                    .and_then(|path| std::path::Path::new(path).file_name()?.to_str())
                    .or_else(|| asset?["title"].as_str())
                    .unwrap_or(target)
                    .to_owned();
                let inspect_slide = id.as_deref() == Some(SLIDE_MEDIA);
                let inspect = id.clone().filter(|_| !inspect_slide);
                let choose = id.clone();
                section = section
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.metrics.space_xs)
                            .child(orbit_ui::icon("polaroid").text_color(theme.colors.text_muted))
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .child(
                                IconButton::new(
                                    SharedString::from(format!("reveal-{id:?}")),
                                    "search",
                                    t.t("media.action.openFileLocation"),
                                )
                                .disabled(path.is_none())
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        if let Some(path) = &path {
                                            crate::media::reveal_asset(
                                                &view.runtime,
                                                path.clone(),
                                                cx,
                                            )
                                        }
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(theme.metrics.space_xs)
                            .child(half_width(
                                ActionButton::new(
                                    SharedString::from(format!("inspect-{id:?}")),
                                    t.t("theme.mediaAction.inspect"),
                                )
                                .compact()
                                .variant(ButtonVariant::Secondary)
                                .disabled(disabled || asset.is_none())
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        cx.emit(CanvasEvent::InspectSlideMedia {
                                            item: view.theme_id.clone(),
                                            slide: view.slide_id.clone(),
                                            action: inspect.clone(),
                                        })
                                    },
                                )),
                            ))
                            .child(half_width(
                                ActionButton::new(
                                    SharedString::from(format!("choose-{id:?}")),
                                    t.t("theme.mediaAction.choose"),
                                )
                                .compact()
                                .variant(ButtonVariant::Secondary)
                                .disabled(disabled)
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.pick_visual_file(None, choose.clone(), cx)
                                    },
                                )),
                            )),
                    );
                if asset.is_some_and(|a| a["type"] == "audio") {
                    continue;
                }
                if asset.is_some_and(|a| a["backgroundBehavior"] == "background") {
                    behavior = "background";
                }
                if let Some(asset) = asset.filter(|a| a["type"] == "video") {
                    let own = if inspect_slide {
                        orbit_host::slide_media_asset(slide, asset)["mediaTransport"].clone()
                    } else {
                        orbit_host::media_action_transport(
                            action.and_then(|a| a["details"].get("mediaTransport")),
                            asset,
                        )
                        .unwrap_or_default()
                    };
                    transport = Some(if own.is_null() {
                        orbit_host::default_media_transport()
                    } else {
                        own
                    });
                }
            } else {
                let inputs = workspace["videoInputs"].as_array().into_iter().flatten();
                let mut options = vec![SelectOption::new(
                    String::new(),
                    t.t("inputs.video.noSource"),
                )];
                let mut selected = String::new();
                let mut missing = true;
                for (i, input) in inputs.enumerate() {
                    let Some(source) = input["id"].as_str() else {
                        continue;
                    };
                    if source == target {
                        selected = source.to_owned();
                        missing = input["ndiSource"].is_null() && input["cameraSource"].is_null();
                    }
                    options.push(SelectOption::new(
                        source.to_owned(),
                        crate::media::video_inputs::video_input_label(input, i, &t),
                    ));
                }
                let change = id.clone();
                let inspect = action.cloned();
                let selected_input_missing = selected.is_empty();
                let host = self.runtime.host.clone();
                section = section
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .when(missing, |row| {
                                row.child(
                                    orbit_ui::icon("clear-exclamation")
                                        .text_color(theme.colors.warning),
                                )
                            })
                            .child(div().flex_1().min_w_0().child(self.editor.action_menu.render(
                                Choices {id:format!("slide-input-{id:?}"), options, selected, disabled,
                                    extra:Some(MenuItem::new(t.t("inputs.video.configure")).on_click(move |_,_,_| crate::media::video_inputs::open_video_input_settings(&host)))},
                                |view: &mut Self| &mut view.editor.action_menu,
                                move |view, target, cx| {
                                    view.patch_inline_action(
                                        kind,
                                        change.as_deref(),
                                        (!target.is_empty()).then_some(target),
                                        cx,
                                    )
                                },
                                cx,
                            ))),
                    )
                    .child(
                        ActionButton::new(
                            SharedString::from(format!("inspect-input-{id:?}")),
                            t.t("theme.mediaAction.inspect"),
                        )
                        .compact()
                        .variant(ButtonVariant::Secondary)
                        .disabled(disabled || selected_input_missing)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(action) = &inspect {
                                cx.emit(CanvasEvent::InspectVideoAction(
                                    action.clone(),
                                    view.navigation_id,
                                ));
                            }
                        })),
                    );
            }
            let key = if media {
                "backgroundBehavior"
            } else {
                "videoInputBehavior"
            };
            let behavior = action
                .and_then(|a| a["details"][key].as_str())
                .unwrap_or(behavior);
            let retrigger_action = id.clone();
            let mut choices = vec![
                SelectOption::new("foreground".to_owned(), t.t("media.behavior.foreground")),
                SelectOption::new("background".to_owned(), t.t("media.behavior.background")),
            ];
            if !media {
                choices.push(SelectOption::new(
                    "video-input".to_owned(),
                    t.t("inputs.video.behavior"),
                ));
            }
            section = section.child(Field::new(
                t.t("media.behavior"),
                self.editor.action_menu.render(
                    Choices {
                        id: format!("{kind}-behavior-{id:?}"),
                        options: choices,
                        selected: behavior.to_owned(),
                        disabled: disabled || id.is_none(),
                        extra: None,
                    },
                    |view: &mut Self| &mut view.editor.action_menu,
                    move |view, value, cx| {
                        view.patch_action_detail(kind, id.as_deref(), key, json!(value), cx)
                    },
                    cx,
                ),
            ));
            if let Some(transport) = transport {
                let id = retrigger_action;
                section = section.child(Field::new(
                    t.t("media.transport.retrigger"),
                    self.editor.action_menu.render(
                        Choices {
                            id: format!("media-retrigger-{id:?}"),
                            options: RETRIGGER
                                .map(|(value, label)| {
                                    SelectOption::new(value.to_owned(), t.t(label))
                                })
                                .to_vec(),
                            selected: transport["retrigger"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                            disabled: disabled || id.is_none(),
                            extra: None,
                        },
                        |view: &mut Self| &mut view.editor.action_menu,
                        move |view, value, cx| {
                            let mut transport = transport.clone();
                            transport["retrigger"] = json!(value);
                            view.patch_action_detail(
                                kind,
                                id.as_deref(),
                                "mediaTransport",
                                transport,
                                cx,
                            )
                        },
                        cx,
                    ),
                ));
            }
        }
        section.into_any_element()
    }

    pub(crate) fn patch_video_setting(
        &mut self,
        navigation: u64,
        id: &str,
        key: &str,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        if self.active
            && self.navigation_id == navigation
            && matches!(key, "scale" | "mediaEffects")
        {
            self.patch_action_detail("video-input", Some(id), key, value, cx);
        }
    }

    fn patch_action_detail(
        &mut self,
        kind: &str,
        id: Option<&str>,
        key: &str,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        let mut slide = (*self.slide).clone();
        if id == Some(SLIDE_MEDIA) {
            if key == "mediaTransport" {
                let workspace = &self.runtime.content.read(cx).workspace;
                let Some(asset) = workspace["media"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|asset| asset["id"] == slide["mediaBackgroundId"])
                else {
                    return;
                };
                let mut asset = orbit_host::slide_media_asset(&slide, asset).into_owned();
                asset[key] = value;
                orbit_host::store_slide_media(&mut slide, &asset);
            } else {
                slide["mediaBackgroundOnly"] = json!(value == "background");
                slide["mediaBackgroundBehavior"] = value;
            }
            self.save_inspector_slide(slide, cx);
            return;
        }
        if let Some(action) = slide["actions"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .find(|a| a["type"] == kind && a["id"].as_str() == id)
        {
            if !action["details"].is_null() && !action["details"].is_object() {
                self.status = "Action details must be an object.".into();
                cx.notify();
                return;
            }
            action["details"][key] = value;
            self.save_inspector_slide(slide, cx);
        }
    }

    fn patch_inline_action(
        &mut self,
        kind: &str,
        id: Option<&str>,
        target: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.document_controls_disabled() || target == Some("") {
            return;
        }
        if let Some(target) = target {
            let content = self.runtime.content.read(cx);
            // Slide actions can reference an input before its camera or NDI source is configured.
            let valid = match kind {
                "video-input" => content.workspace["videoInputs"]
                    .as_array()
                    .is_some_and(|inputs| inputs.iter().any(|entry| entry["id"] == target)),
                "media" => content.workspace["media"].as_array().is_some_and(|assets| {
                    assets.iter().any(|entry| {
                        entry["id"] == target
                            && matches!(entry["type"].as_str(), Some("image" | "video"))
                    })
                }),
                _ => false,
            };
            if !valid {
                self.status = cx
                    .global::<Translator>()
                    .t("automation.macros.targetInvalid");
                cx.notify();
                return;
            }
        }
        let library = self.runtime.content.read(cx).workspace["media"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let patched = patch_action(&self.slide, kind, id, target, library);
        match patched {
            Ok(slide) => {
                self.editor.action_picker.clear();
                if self.kind == DocumentKind::Theme {
                    self.draft(slide, cx);
                } else {
                    self.save_inspector_slide(slide, cx);
                }
            }
            Err(error) => {
                self.status = error;
                cx.notify();
            }
        }
    }

    fn artwork_preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let data = self
            .root_document(cx)
            .and_then(|root| root["ccli"]["artwork"].as_str().map(str::to_string));
        if data.is_none() {
            self.editor.artwork_data.clear();
            self.editor.artwork_image = None;
        }
        if let Some(data) = data.filter(|data| self.editor.artwork_data != *data) {
            self.editor.artwork_data = data.clone();
            self.editor.artwork_image = None;
            cx.spawn(async move |view, cx| {
                let current = data.clone();
                let result = cx
                    .background_spawn(async move {
                        let bytes = orbit_host::decode_macro_image_data(&data)?;
                        let format = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                            gpui::ImageFormat::Png
                        } else if bytes.starts_with(b"\xff\xd8\xff") {
                            gpui::ImageFormat::Jpeg
                        } else {
                            return Err("Artwork must be PNG or JPEG.".to_string());
                        };
                        Ok(std::sync::Arc::new(gpui::Image::from_bytes(format, bytes)))
                    })
                    .await;
                view.update(cx, |view, cx| {
                    if view.editor.artwork_data == current {
                        view.editor.artwork_image = Some(result);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        let mut preview = div()
            .w(theme.metrics.control_height * 3.)
            .h(theme.metrics.control_height * 3.)
            .border_1()
            .border_color(theme.colors.border)
            .bg(theme.colors.preview_matte_bg);
        if let Some(Ok(image)) = &self.editor.artwork_image {
            if self
                .root_document(cx)
                .is_some_and(|root| root["ccli"]["artwork"].is_string())
            {
                preview = preview.child(
                    gpui::img(image.clone())
                        .size_full()
                        .object_fit(gpui::ObjectFit::Contain),
                );
            }
        }
        if let Some(Err(error)) = &self.editor.artwork_image {
            preview = preview.child(error.clone());
        }
        Field::new(cx.global::<Translator>().t("gpui.editor.artwork"), preview)
            .inline()
            .into_any_element()
    }
}

/// Stretches a button over an equal share of its row.
fn half_width(button: ActionButton) -> impl IntoElement {
    div().flex_1().min_w_0().flex().flex_col().child(button)
}

fn separator(cx: &gpui::App) -> impl IntoElement {
    div()
        .w_full()
        .flex_none()
        .h(gpui::px(1.))
        .bg(cx.theme().colors.border)
}

fn patch_action(
    slide: &Value,
    kind: &str,
    id: Option<&str>,
    target: Option<&str>,
    library: &[Value],
) -> Result<Value, String> {
    if !matches!(kind, "media" | "video-input") {
        return Err("Unsupported inline action type.".into());
    }
    let mut slide = slide.clone();
    if id == Some(SLIDE_MEDIA) {
        let asset = target
            .map(|target| {
                library
                    .iter()
                    .find(|asset| asset["id"] == target)
                    .ok_or("The selected media was removed.")
            })
            .transpose()?;
        orbit_host::connect_slide_media(&mut slide, library, asset);
        return Ok(slide);
    }
    if slide.get("actions").is_none() {
        slide["actions"] = json!([]);
    }
    let actions = slide["actions"]
        .as_array_mut()
        .ok_or("Slide actions must be an array.")?;
    if let Some(id) = id {
        let index = actions
            .iter()
            .position(|action| action["id"] == id && action["type"] == kind)
            .ok_or("The slide action was removed.")?;
        if let Some(target) = target {
            if kind == "media" && actions[index]["targetId"] != target {
                if let Some(details) = actions[index]["details"].as_object_mut() {
                    details.remove("mediaTransport");
                    details.remove("unsupportedMediaTransport");
                    for key in orbit_host::ACTION_MEDIA_FIELDS {
                        details.remove(key);
                    }
                }
            }
            actions[index]["targetId"] = json!(target);
        } else {
            actions.remove(index);
        }
    } else if let Some(target) = target {
        actions.push(json!({"id":uuid::Uuid::new_v4().to_string(),"type":kind,"targetId":target,"enabled":true,"delaySeconds":0}));
    }
    Ok(slide)
}
