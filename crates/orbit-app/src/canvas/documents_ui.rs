use super::{
    catalog::{Field as Spec, Kind, Target},
    content_document::{open_document, DocumentKind},
    editing,
    sidebar::scrollable_document_list,
    view::{History, SlideCanvas},
};
use crate::collections::song_metadata;
use crate::cues::actions::paste_operation;
use gpui::{div, prelude::*, px, AnyElement, App, Context, Window};
use orbit_ui::{
    controls::{
        input_state, ActionButton, ButtonVariant, CollectionAction, CollectionOption,
        CollectionPicker, Field, IconButton, PanelHeader, SelectOption,
    },
    ActiveTheme, Translator,
};
use serde_json::{json, Value};

pub(super) fn presentation_size(root: &Value, slide: &Value) -> String {
    let size = root.get("size").unwrap_or(slide);
    let dimension = |key: &str| {
        size[key]
            .as_f64()
            .map(|n| n.to_string())
            .unwrap_or_else(|| size[key].to_string())
    };
    format!("{}x{}", dimension("width"), dimension("height"))
}
#[derive(Clone)]
pub struct DocumentOperation {
    pub(super) method: &'static str,
    pub(super) mutation: Value,
    pub(super) created: Option<&'static str>,
}
impl DocumentOperation {
    fn previews_masks(&self) -> bool {
        self.method == "mutateMasks"
            && (matches!(
                self.mutation["type"].as_str(),
                Some("create" | "reorder" | "delete")
            ) || (self.mutation["type"] == "updateDocument"
                && self.mutation.get("title").is_some()))
    }
}
impl SlideCanvas {
    pub(super) fn accepts_mask_list_changes(&self) -> bool {
        self.kind == DocumentKind::Mask && (!self.saving || !self.editor.mask_operations.is_empty())
    }

    pub(super) fn new_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.kind, DocumentKind::Stage | DocumentKind::Mask) {
            let mask = self.kind == DocumentKind::Mask;
            let base =
                cx.global::<Translator>()
                    .t(if mask { "mask.mask" } else { "stage.newLayout" });
            let layouts = self.document_choices(cx);
            let title = std::iter::once(base.clone())
                .chain((1..).map(|index| {
                    if mask {
                        format!("{base}-{index}")
                    } else {
                        format!("{base} {}", index + 1)
                    }
                }))
                .find(|title| layouts.iter().all(|(_, _, existing)| existing != title))
                .unwrap_or(base);
            self.run_document_operation(
                DocumentOperation {
                    method: if mask {
                        "mutateMasks"
                    } else {
                        "mutateStageContent"
                    },
                    mutation: if mask {
                        json!({"type":"create","baseTitle":title})
                    } else {
                        json!({"type":"createLayout","title":title})
                    },
                    created: Some(if mask {
                        "createdMaskId"
                    } else {
                        "createdLayoutId"
                    }),
                },
                cx,
            );
            return;
        }
        if self.kind == DocumentKind::Prop {
            let title = cx.global::<Translator>().t("props.new");
            let folder = self.selected_prop_collection(cx);
            self.save_prop_change(
                json!({"type":"create","baseTitle":title,"folder":folder}),
                cx,
            );
            return;
        }
        self.open_dialog("new-theme", input_state("", window, cx), cx);
    }
    pub fn editor_label(&self) -> &'static str {
        self.kind.label()
    }
    pub(super) fn document_choices(&self, cx: &App) -> Vec<(String, String, String)> {
        let content = self.runtime.content.read(cx);
        if self.kind == DocumentKind::Theme {
            return content
                .themes
                .iter()
                .map(|theme| {
                    (
                        theme.id.clone(),
                        theme
                            .slides
                            .first()
                            .map(|(id, _)| id.clone())
                            .unwrap_or_default(),
                        theme.title.clone(),
                    )
                })
                .collect();
        }
        if self.kind == DocumentKind::Slide {
            return content
                .items
                .iter()
                .filter_map(|item| {
                    Some((
                        item.id.clone(),
                        item.value["slides"]
                            .as_array()?
                            .first()
                            .and_then(|slide| slide["id"].as_str())
                            .unwrap_or("")
                            .to_string(),
                        item.title.clone(),
                    ))
                })
                .collect();
        }
        let folder = (self.kind == DocumentKind::Prop).then(|| self.selected_prop_collection(cx));
        let documents: &[Value] = if self.kind == DocumentKind::Mask {
            self.mask_documents(cx)
        } else {
            content.workspace[self.kind.collection()]
                .as_array()
                .map_or(&[], Vec::as_slice)
        };
        documents
            .iter()
            .filter(|document| {
                folder
                    .as_ref()
                    .is_none_or(|folder| document["folder"].as_str().unwrap_or("") == folder)
            })
            .filter_map(|document| {
                Some((
                    document["id"].as_str()?.into(),
                    document["slide"]["id"].as_str()?.into(),
                    document["title"].as_str()?.into(),
                ))
            })
            .collect()
    }

    pub(super) fn mask_documents<'a>(&'a self, cx: &'a App) -> &'a [Value] {
        self.runtime.content.read(cx).workspace["masks"]
            .as_array()
            .map_or(&[], Vec::as_slice)
    }
    pub(super) fn layout_choices(&self, cx: &App) -> Vec<SelectOption<String>> {
        let content = self.runtime.content.read(cx);
        if self.kind == DocumentKind::Theme {
            let mut choices = content
                .themes
                .iter()
                .find(|theme| theme.id == self.theme_id)
                .map(|theme| {
                    theme
                        .slides
                        .iter()
                        .map(|(id, name)| SelectOption::new(id.clone(), name.clone()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if let Some(moves) = self.theme_slide_moves.get(&self.theme_id) {
                for movement in moves {
                    // A concurrent deletion can make the pending move inapplicable to this snapshot.
                    let _ = movement.apply(&mut choices, |slide| Some(slide.value.as_str()));
                }
            }
            return choices;
        }
        if self.kind == DocumentKind::Slide {
            return content
                .items
                .get(&self.theme_id)
                .map(|item| item.value.as_ref())
                .and_then(|canonical| {
                    self.editor.document_preview.as_ref().unwrap_or(canonical)["slides"].as_array()
                })
                .into_iter()
                .flatten()
                .filter_map(|slide| {
                    Some(SelectOption::new(
                        slide["id"].as_str()?.to_string(),
                        slide["name"]
                            .as_str()
                            .or_else(|| slide["label"].as_str())
                            .unwrap_or(slide["id"].as_str()?)
                            .to_string(),
                    ))
                })
                .collect();
        }
        vec![SelectOption::new(
            self.slide_id.clone(),
            self.slide["name"]
                .as_str()
                .unwrap_or(&self.slide_id)
                .to_string(),
        )]
    }
    pub(super) fn document_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.kind == DocumentKind::Theme {
            return self.editor_sidebar(window, cx);
        }
        if self.kind == DocumentKind::Prop {
            return self.prop_sidebar(window, cx);
        }
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        if self.kind == DocumentKind::Ccli {
            let sidebar = div()
                .id("ccli-objects")
                .debug_selector(|| "ccli-objects".into())
                .w(px(self.sidebar_width))
                .flex_none()
                .min_h_0()
                .overflow_y_scroll()
                .bg(theme.colors.panel_bg)
                .border_r_1()
                .border_color(theme.colors.border)
                .child(self.object_list(cx));
            return self.track_rows(sidebar, cx).into_any_element();
        }
        let title = if self.kind == DocumentKind::Slide {
            self.runtime
                .content
                .read(cx)
                .items
                .get(&self.theme_id)
                .map(|item| item.title.clone())
                .unwrap_or_default()
        } else if self.kind == DocumentKind::Stage {
            t.t("stage.layouts")
        } else {
            t.t("mask.masks")
        };
        let mut header = PanelHeader::new(title);
        if self.kind != DocumentKind::Slide {
            header = header.action(
                IconButton::new("new-editor-document", "plus", t.t("common.new"))
                    .disabled(
                        (self.document_controls_disabled() && !self.accepts_mask_list_changes())
                            || self.runtime.content.read(cx).workspace_path.is_empty(),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.new_document(window, cx);
                    })),
            );
        } else {
            header = header.action(
                IconButton::new("editor-slide-insert", "plus", t.t("common.add"))
                    .disabled(self.saving || self.theme_id.is_empty())
                    .on_click(cx.listener(|view, _, _, cx| {
                        let slide = view.slide_id.clone();
                        view.presentation_slide_action(&slide, "insert", cx)
                    })),
            );
        }
        let sidebar = div()
            .id("authoring-sidebar")
            .w(px(self.sidebar_width))
            .flex_none()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(theme.colors.panel_bg)
            .border_r_1()
            .border_color(theme.colors.border)
            .child(header);
        let upper = div().flex().flex_col().flex_1().min_h_0();
        let upper = if self.kind == DocumentKind::Slide {
            let focus = self
                .editor
                .rows
                .slide_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            upper.track_focus(&focus).child(scrollable_document_list(
                "authoring-slides-scroll",
                self.slide_list(cx),
                window,
                cx,
            ))
        } else {
            let focus = self
                .editor
                .rows
                .list_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            upper.track_focus(&focus).child(scrollable_document_list(
                "authoring-layout-scroll",
                self.document_slide_list(cx),
                window,
                cx,
            ))
        };
        let sidebar = sidebar.child(self.sidebar_panels(upper, cx));
        self.track_rows(sidebar, cx).into_any_element()
    }

    fn prop_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let disabled = self.document_controls_disabled();
        let options = self
            .prop_collections(cx)
            .into_iter()
            .map(|folder| {
                let label = if folder.is_empty() {
                    t.t("props.defaultCollection")
                } else {
                    folder.clone()
                };
                let mut option = CollectionOption::new(folder, label);
                let custom = !option.id.is_empty();
                option.rename = custom;
                option.delete = custom;
                option.movable = custom;
                option
            })
            .collect();
        let owner = cx.weak_entity();
        let header = PanelHeader::new("")
            .title_control(
                div()
                    .debug_selector(|| "canvas-prop-collection-picker".into())
                    .child(
                        CollectionPicker::new(
                            "canvas-prop-collection",
                            t.t("props.collections.title"),
                            options,
                            self.selected_prop_collection(cx),
                            t.t("props.collections.confirmDelete"),
                        )
                        .management(
                            t.t("props.collections.new"),
                            t.t("props.collections.manage"),
                        )
                        .disabled(
                            disabled || self.runtime.content.read(cx).workspace_path.is_empty(),
                        )
                        .on_action(move |action, _, cx| {
                            let _ = owner
                                .update(cx, |view, cx| view.prop_collection_action(action, cx));
                        }),
                    ),
            )
            .action(
                IconButton::new("new-editor-document", "plus", t.t("props.new"))
                    .disabled(disabled || self.runtime.content.read(cx).workspace_path.is_empty())
                    .on_click(cx.listener(|view, _, window, cx| view.new_document(window, cx))),
            );
        let upper = scrollable_document_list(
            "authoring-props-scroll",
            self.document_slide_list(cx),
            window,
            cx,
        )
        .track_focus(
            self.editor
                .rows
                .list_focus
                .get_or_insert_with(|| cx.focus_handle()),
        );
        let sidebar = div()
            .id("authoring-sidebar")
            .w(px(self.sidebar_width))
            .flex_none()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(theme.colors.panel_bg)
            .border_r_1()
            .border_color(theme.colors.border)
            .child(header)
            .child(self.sidebar_panels(upper, cx));
        self.track_rows(sidebar, cx).into_any_element()
    }
    fn prop_collection_action(&mut self, action: CollectionAction, cx: &mut Context<Self>) {
        let mutation = match action {
            CollectionAction::Select(folder) => {
                if folder != self.selected_prop_collection(cx) {
                    self.open_prop_collection(&folder, cx);
                }
                return;
            }
            CollectionAction::Create => json!({
                "type":"createFolder", "baseTitle":cx.global::<Translator>().t("props.collections.new")
            }),
            CollectionAction::Rename { id, title } => {
                json!({"type":"renameFolder", "folder":id, "title":title.trim()})
            }
            CollectionAction::Duplicate(id) => json!({"type":"duplicateFolder", "folder":id}),
            CollectionAction::Delete(id) => json!({"type":"deleteFolder", "folder":id}),
            CollectionAction::Reorder {
                source,
                target,
                after,
            } => {
                let mut folders = self.prop_collections(cx);
                folders.retain(|id| !id.is_empty() && id != &source);
                let Some(target) = folders.iter().position(|id| id == &target) else {
                    return;
                };
                folders.insert(target + usize::from(after), source);
                json!({"type":"reorderFolders", "folders":folders})
            }
        };
        self.save_prop_change(mutation, cx);
    }

    fn save_prop_change(&mut self, mutation: Value, cx: &mut Context<Self>) {
        self.flush_rich(cx);
        if self.saving || self.editor.base.is_some() {
            self.editor.pending_prop_change = Some(mutation);
            if !self.saving {
                self.save((*self.slide).clone(), History::Edit, cx);
            }
            return;
        }
        let runtime = self.runtime.clone();
        let load = runtime.content.read(cx).load_generation;
        let current = self.selected_prop_collection(cx);
        let selected = self.theme_id.clone();
        let rename = if mutation["folder"] == current {
            match mutation["type"].as_str() {
                Some("deleteFolder") => Some(String::new()),
                Some("renameFolder") if selected.is_empty() => {
                    mutation["title"].as_str().map(str::to_owned)
                }
                _ => None,
            }
        } else {
            None
        };
        cx.spawn(async move |owner, cx| {
            if cx.update(|cx| runtime.content.read(cx).load_generation) != load {
                return;
            }
            let result =
                crate::automation::save::mutation(&runtime, cx, "mutateProps", mutation).await;
            let _ = owner.update(cx, |view, cx| {
                if runtime.content.read(cx).load_generation != load {
                    return;
                }
                match result {
                    Ok(response)
                        if view.kind == DocumentKind::Prop && view.theme_id == selected =>
                    {
                        if let Some(id) = response["createdPropId"].as_str() {
                            let slide = response["workspace"]["props"]
                                .as_array()
                                .and_then(|props| props.iter().find(|prop| prop["id"] == id))
                                .and_then(|prop| prop["slide"]["id"].as_str());
                            if let Some(slide) = slide {
                                view.open_kind(DocumentKind::Prop, id, slide, cx);
                            }
                        } else if let Some(folder) =
                            response["createdFolder"].as_str().or(rename.as_deref())
                        {
                            view.open_prop_collection(folder, cx);
                        }
                    }
                    Ok(_) => {}
                    Err(error) => {
                        view.status = error;
                        view.report_background_save_error(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn move_slide(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if self.kind == DocumentKind::Mask {
            let choices = self.document_choices(cx);
            let Some(((id, _, _), (target, _, _))) = choices.get(from).zip(choices.get(to)) else {
                return;
            };
            if from != to {
                self.mutate_mask(
                    json!({"type":"reorder","maskId":id,"targetMaskId":target,"before":to < from}),
                    cx,
                );
            }
            return;
        }
        if self.kind == DocumentKind::Theme {
            return self.move_theme_slide(from, to, cx);
        }
        let slides = self.layout_choices(cx);
        let Some(slide) = slides.get(from) else {
            return;
        };
        if to >= slides.len() || to == from {
            return;
        }
        let mutation = json!({"type":"mutateItem","itemId":self.theme_id,"operation":{"type":"reorderSlide","slideId":slide.value,"targetIndex":to}});
        self.run_document_operation(
            DocumentOperation {
                method: "mutatePresentationLibrary",
                mutation,
                created: None,
            },
            cx,
        );
    }

    /// The copied document, while the editor and workspace it came from are open.
    pub(super) fn document_clipboard(&self, cx: &App) -> Option<&Value> {
        self.editor
            .rows
            .document_clipboard
            .as_ref()
            .filter(|(kind, workspace, _)| {
                *kind == self.kind && workspace == &self.runtime.content.read(cx).workspace_path
            })
            .map(|(_, _, document)| document)
    }

    /// The list actions of a prop or stage layout.
    pub(super) fn document_action(&mut self, id: &str, action: &str, cx: &mut Context<Self>) {
        if self.document_changes_pending() {
            return;
        }
        let content = self.runtime.content.read(cx);
        let Some(mut document) = content.workspace[self.kind.collection()]
            .as_array()
            .and_then(|documents| documents.iter().find(|document| document["id"] == id))
            .cloned()
        else {
            return;
        };
        if self.theme_id == id {
            document["slide"] = (*self.slide).clone();
        }
        match action {
            "copy" => {
                self.editor.rows.document_clipboard =
                    Some((self.kind, content.workspace_path.clone(), document));
            }
            "paste" => {
                if let Some(copied) = self.document_clipboard(cx).cloned() {
                    self.insert_document_copy(copied, id, cx);
                }
            }
            "duplicate" => self.insert_document_copy(document, id, cx),
            "delete" => self.delete_document(id, cx),
            "copy-style" => {
                self.editor.style_clipboard = Some(editing::slide_text_style(&document["slide"]));
            }
            "paste-style" => {
                let Some(style) = self.editor.style_clipboard.clone() else {
                    return;
                };
                let mut slide = document["slide"].take();
                editing::paste_slide_text_style(&mut slide, &style);
                if self.theme_id == id {
                    self.editor.scope.clear();
                    self.save_object_edit(slide, cx);
                    return;
                }
                let (method, mutation) = if self.kind == DocumentKind::Prop {
                    (
                        "mutateProps",
                        json!({"type":"updateDocument","propId":id,"slide":slide}),
                    )
                } else {
                    (
                        "mutateStageContent",
                        json!({"type":"replaceLayout","layoutId":id,"layout":{"slide":slide}}),
                    )
                };
                self.run_document_operation(
                    DocumentOperation {
                        method,
                        mutation,
                        created: None,
                    },
                    cx,
                );
            }
            _ => {}
        }
        cx.notify();
    }

    /// Adds a copy of `document` below `after` and opens it.
    fn insert_document_copy(&mut self, mut document: Value, after: &str, cx: &mut Context<Self>) {
        let operation = if self.kind == DocumentKind::Prop {
            let folder = self.selected_prop_collection(cx);
            DocumentOperation {
                method: "mutateProps",
                mutation: json!({"type":"paste","prop":document,"folder":folder,"afterPropId":after}),
                created: Some("createdPropId"),
            }
        } else {
            let base = document["title"].as_str().unwrap_or_default().to_owned();
            let layouts = self.document_choices(cx);
            let Some(title) = std::iter::once(base.clone())
                .chain((2..).map(|suffix| format!("{base} {suffix}")))
                .find(|title| layouts.iter().all(|(_, _, existing)| existing != title))
            else {
                return;
            };
            document["slide"]["name"] = json!(title);
            DocumentOperation {
                method: "mutateStageContent",
                mutation: json!({"type":"createLayout","title":title,"slide":document["slide"],"afterLayoutId":after}),
                created: Some("createdLayoutId"),
            }
        };
        self.run_document_operation(operation, cx);
    }

    fn delete_document(&mut self, id: &str, cx: &mut Context<Self>) {
        let (method, mutation) = if self.kind == DocumentKind::Prop {
            ("mutateProps", json!({"type":"delete","propId":id}))
        } else {
            (
                "mutateStageContent",
                json!({"type":"deleteLayout","layoutId":id}),
            )
        };
        self.run_document_operation(
            DocumentOperation {
                method,
                mutation,
                created: None,
            },
            cx,
        );
    }

    pub(super) fn mask_action(&mut self, id: &str, action: &str, cx: &mut Context<Self>) {
        if !self.accepts_mask_list_changes()
            || (matches!(action, "duplicate" | "paste")
                && (self.saving || self.editor.pending_operation.is_some()))
        {
            return;
        }
        let content = self.runtime.content.read(cx);
        let Some(mask) = self.mask_documents(cx).iter().find(|mask| mask["id"] == id) else {
            return;
        };
        match action {
            "copy" => {
                let mut copy = mask.clone();
                if self.theme_id == id {
                    copy["slide"] = (*self.slide).clone();
                    copy["size"] =
                        json!({"width":self.slide["width"], "height":self.slide["height"]});
                }
                self.editor.rows.document_clipboard =
                    Some((self.kind, content.workspace_path.clone(), copy));
            }
            "paste" => {
                if let Some(mask) = self.document_clipboard(cx) {
                    self.mutate_mask(json!({"type":"paste","maskId":id,"mask":mask}), cx);
                }
            }
            "duplicate" | "delete" => self.mutate_mask(json!({"type":action,"maskId":id}), cx),
            _ => {}
        }
    }

    pub(super) fn rename_sidebar_document(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        let (method, mutation) = match self.kind {
            DocumentKind::Mask => {
                self.mutate_mask(
                    json!({"type":"updateDocument","maskId":id,"title":name}),
                    cx,
                );
                return;
            }
            DocumentKind::Theme => {
                self.rename_theme_slide(id, name, cx);
                return;
            }
            DocumentKind::Slide => (
                "mutatePresentationLibrary",
                json!({"type":"mutateItem","itemId":self.theme_id,"operation":{"type":"setSlideName","slideId":id,"name":name}}),
            ),
            DocumentKind::Prop => (
                "mutateProps",
                json!({"type":"rename","propId":id,"title":name}),
            ),
            DocumentKind::Stage => (
                "mutateStageContent",
                json!({"type":"replaceLayout","layoutId":id,"layout":{"title":name}}),
            ),
            DocumentKind::Ccli => return,
        };
        self.run_document_operation(
            DocumentOperation {
                method,
                mutation,
                created: None,
            },
            cx,
        );
    }

    pub(super) fn mutate_mask(&mut self, mutation: Value, cx: &mut Context<Self>) {
        let created = matches!(mutation["type"].as_str(), Some("duplicate" | "paste"))
            .then_some("createdMaskId");
        self.run_document_operation(
            DocumentOperation {
                method: "mutateMasks",
                mutation,
                created,
            },
            cx,
        );
    }
    /// The slides a menu or shortcut on `id` acts on, in presentation order.
    fn slide_targets(&self, id: &str, cx: &App) -> Vec<String> {
        let selection = &self.editor.rows.slide_selection;
        let selected = selection.contains(id);
        self.layout_choices(cx)
            .into_iter()
            .map(|slide| slide.value)
            .filter(|slide| slide == id || (selected && selection.contains(slide)))
            .collect()
    }

    /// The copied presentation slides, while the workspace they came from is open.
    pub(super) fn slide_clipboard(&self, cx: &App) -> Option<&[Value]> {
        self.editor
            .slide_clipboard
            .as_ref()
            .filter(|(workspace, _)| workspace == &self.runtime.content.read(cx).workspace_path)
            .map(|(_, slides)| slides.as_slice())
    }

    pub(super) fn presentation_slide_action(
        &mut self,
        id: &str,
        action: &str,
        cx: &mut Context<Self>,
    ) {
        if !matches!(action, "copy" | "copy-style") && self.document_changes_pending() {
            return;
        }
        let targets = self.slide_targets(id, cx);
        match action {
            "insert" => {
                let mut operation = json!({"type":"insertBlankSlide"});
                if !id.is_empty() {
                    operation["afterSlideId"] = json!(id);
                }
                self.mutate_slides(operation, Some("createdSlideId"), cx);
            }
            "copy" | "duplicate" => {
                self.flush_rich(cx);
                let Some(root) = self.edited_root(cx) else {
                    return;
                };
                let slides: Vec<Value> = root["slides"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|slide| targets.iter().any(|id| slide["id"] == *id))
                    .cloned()
                    .collect();
                if slides.is_empty() {
                    return;
                }
                if action == "duplicate" {
                    let operation = paste_operation(&json!(targets.last()), &slides);
                    self.mutate_slides(operation, Some("createdSlideId"), cx);
                } else {
                    let workspace = self.runtime.content.read(cx).workspace_path.clone();
                    self.editor.slide_clipboard = Some((workspace, slides));
                }
            }
            "paste" => {
                if let Some(slides) = self.slide_clipboard(cx) {
                    let operation = paste_operation(&json!(targets.last()), slides);
                    self.mutate_slides(operation, Some("createdSlideId"), cx);
                }
            }
            "delete" if !targets.is_empty() => {
                self.mutate_slides(json!({"type":"deleteSlides","slideIds":targets}), None, cx);
            }
            "copy-style" => {
                let slide = if self.slide_id == id {
                    Some((*self.slide).clone())
                } else {
                    self.thumb_document(&self.theme_id, id, cx)
                };
                if let Some(slide) = slide.filter(Value::is_object) {
                    self.editor.style_clipboard = Some(editing::slide_text_style(&slide));
                }
            }
            "paste-style" => {
                if let Some(style) = self.editor.style_clipboard.clone() {
                    self.paste_slides_text_style(&targets, &style, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn assign_slide_theme(
        &mut self,
        id: &str,
        assignment: &str,
        cx: &mut Context<Self>,
    ) {
        let targets = self.slide_targets(id, cx);
        if targets.is_empty() || self.document_changes_pending() {
            return;
        }
        self.mutate_slides(
            json!({"type":"setSlidesTheme","slideIds":targets,"assignment":assignment}),
            None,
            cx,
        );
        if targets.contains(&self.slide_id) {
            // Earlier edits hold the layers of the previous theme.
            self.undo.clear();
            self.redo.clear();
        }
    }

    pub(super) fn document_changes_pending(&self) -> bool {
        self.saving || self.editor.pending_operation.is_some()
    }

    fn paste_slides_text_style(
        &mut self,
        targets: &[String],
        style: &Value,
        cx: &mut Context<Self>,
    ) {
        let open = self.slide_id.clone();
        if targets.iter().any(|id| *id != open) {
            // This edit expects the published slides, which a running save is about to replace.
            if self.pending_saves > 0 {
                return;
            }
            let workspace = self.runtime.content.read(cx).workspace.clone();
            let mut failed = None;
            crate::cues::edit_slides(&self.runtime, &self.theme_id, cx, |slides| {
                for slide in slides.iter_mut().filter(|slide| {
                    slide["id"] != open && targets.iter().any(|id| slide["id"] == *id)
                }) {
                    let theme = orbit_host::authoring::slide_theme(&workspace, slide);
                    let changed = orbit_host::authoring::compose(slide, theme.clone()).and_then(
                        |mut edited| {
                            editing::paste_slide_text_style(&mut edited, style);
                            orbit_host::authoring::store(slide, &edited, theme.as_ref())
                        },
                    );
                    match changed {
                        Ok(changed) => *slide = changed,
                        Err(error) => failed = Some(error),
                    }
                }
            });
            if let Some(error) = failed {
                self.status = error;
            }
        }
        if targets.contains(&open) && self.document.is_some() {
            let mut slide = (*self.slide).clone();
            editing::paste_slide_text_style(&mut slide, style);
            self.editor.scope.clear();
            self.save_object_edit(slide, cx);
        }
    }

    fn mutate_slides(
        &mut self,
        operation: Value,
        created: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.run_document_operation(
            DocumentOperation {
                method: "mutatePresentationLibrary",
                mutation: json!({"type":"mutateItem","itemId":self.theme_id,"operation":operation}),
                created,
            },
            cx,
        );
    }

    /// The open document including the edits of the open slide that are not saved yet.
    fn edited_root(&mut self, cx: &mut Context<Self>) -> Option<Value> {
        let mut root = self.root_document(cx)?;
        if self.editor.base.is_some() || self.pending_saves > 0 {
            if let Err(error) = store_editor_slide(
                &mut root,
                &self.slide,
                &self.runtime.content.read(cx).workspace,
            ) {
                self.status = error;
                cx.notify();
                return None;
            }
        }
        Some(root)
    }

    pub(super) fn root_document(&self, cx: &App) -> Option<Value> {
        let content = self.runtime.content.read(cx);
        if self.kind == DocumentKind::Slide {
            self.editor.document_preview.clone().or_else(|| {
                content
                    .items
                    .get(&self.theme_id)
                    .map(|item| (*item.value).clone())
            })
        } else if self.kind == DocumentKind::Mask {
            self.mask_documents(cx)
                .iter()
                .find(|document| document["id"] == self.theme_id)
                .cloned()
        } else {
            content.workspace[self.kind.collection()]
                .as_array()?
                .iter()
                .find(|document| document["id"] == self.theme_id)
                .cloned()
        }
    }
    pub(super) fn document_fields(&self, cx: &App) -> Vec<Spec> {
        if self.kind == DocumentKind::Theme || self.selected.is_some() {
            return Vec::new();
        }
        let Some(root) = self.root_document(cx) else {
            return Vec::new();
        };
        let tab = self.document_tab();
        let mut fields = Vec::new();
        if self.kind != DocumentKind::Slide {
            fields.push(
                Spec::new(
                    "documentTitle",
                    Target::Document,
                    Kind::Text,
                    root["title"].clone(),
                )
                .named(if self.kind == DocumentKind::Slide {
                    "newPresentation.name"
                } else {
                    "theme.name"
                }),
            );
        }
        if self.kind == DocumentKind::Slide && tab == "presentation" {
            for (key, label, kind, value) in [
                (
                    "presentation:size",
                    "theme.size",
                    Kind::Choice(Vec::new()),
                    json!(presentation_size(&root, &self.slide)),
                ),
                (
                    "presentation:display",
                    "gpui.editor.ccliDisplay",
                    Kind::Bool,
                    json!(root["ccli"]["display"] != false),
                ),
                (
                    "presentation:artistCredits",
                    "gpui.editor.artist",
                    Kind::Text,
                    json!(root["ccli"]["artistCredits"].as_str().unwrap_or("")),
                ),
                (
                    "presentation:album",
                    "gpui.editor.album",
                    Kind::Text,
                    json!(root["ccli"]["album"].as_str().unwrap_or("")),
                ),
            ] {
                fields.push(Spec::new(key, Target::Document, kind, value).named(label));
            }
        }
        if self.kind == DocumentKind::Slide && tab == "presentation" {
            if let Some(mut item) = self
                .runtime
                .content
                .read(cx)
                .items
                .get(&self.theme_id)
                .cloned()
            {
                item.value = crate::collections::model::ItemValue::new(root.clone());
                let draft = song_metadata::draft(&item);
                for (key, label, value) in [
                    ("ccli:title", "gpui.editor.songTitle", draft.title),
                    ("ccli:author", "songMetadata.author", draft.author),
                    ("ccli:publisher", "gpui.editor.publisher", draft.publisher),
                    (
                        "ccli:copyrightYear",
                        "gpui.editor.year",
                        draft.copyright_year,
                    ),
                    (
                        "ccli:songNumber",
                        "gpui.editor.songNumber",
                        draft.song_number,
                    ),
                ] {
                    fields.push(
                        Spec::new(key, Target::Document, Kind::Text, json!(value)).named(label),
                    );
                }
            }
        }
        if self.kind == DocumentKind::Slide && tab == "slide" {
            let slide = root["slides"]
                .as_array()
                .and_then(|slides| slides.iter().find(|slide| slide["id"] == self.slide_id))
                .cloned()
                .unwrap_or(Value::Null);
            fields.push(
                Spec::new(
                    "slideShortcut",
                    Target::Document,
                    Kind::Text,
                    json!(slide["shortcut"]
                        .as_str()
                        .unwrap_or("")
                        .to_ascii_uppercase()),
                )
                .named("gpui.editor.slideShortcut"),
            );
            fields.push(
                Spec::new(
                    "slideEnabled",
                    Target::Document,
                    Kind::Bool,
                    json!(slide["disabled"] != true),
                )
                .named("gpui.editor.slideEnabled"),
            );
            fields.push(
                Spec::new(
                    "slideLabel",
                    Target::Document,
                    Kind::Text,
                    json!(slide["label"].as_str().unwrap_or("")),
                )
                .named("gpui.editor.slideLabel"),
            );
            fields.push(
                Spec::new(
                    "labelColor",
                    Target::Slide,
                    Kind::Color,
                    self.slide.get("labelColor").cloned().unwrap_or(json!("")),
                )
                .named("theme.objectLink.labelColor"),
            );
        }
        if self.kind == DocumentKind::Slide && tab == "build" {
            let fake = json!({"layers":[{"id":"transition","type":"Shape","build":{"step":1,"start":"on-click","delaySeconds":0,"transition":self.slide["transition"]}}]});
            for mut field in
                super::catalog::fields("build", &fake, Some(0), None, &self.editor.transitions)
            {
                if field.key.starts_with("buildTransition")
                    || field.key.starts_with("buildVariable:")
                {
                    field.key = field.key.replacen("build", "slide", 1);
                    field.target = Target::Slide;
                    if field.key == "slideTransition" {
                        field.label = "transition.effect".into();
                        if let Kind::Choice(options) = &mut field.kind {
                            options.insert(
                                0,
                                (
                                    String::new(),
                                    cx.global::<Translator>().t("transition.none"),
                                ),
                            );
                        }
                        if self.slide["transition"].is_null() {
                            field.value = json!("");
                        }
                    }
                    fields.push(field);
                }
            }
        }
        fields
    }
    pub(super) fn document_tabs(&self) -> bool {
        self.kind == DocumentKind::Slide && self.selected.is_none()
    }
    pub(super) fn document_tab(&self) -> &'static str {
        match self.editor.doc_tab.as_str() {
            "presentation" => "presentation",
            "build" => "build",
            _ => "slide",
        }
    }
    pub(super) fn document_tab_widgets(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let weak = cx.weak_entity();
        match self.document_tab() {
            "presentation" => {
                let transition = match self.editor.item_transition.clone() {
                    Some(transition) => transition,
                    None => {
                        let runtime = self.runtime.clone();
                        let transition = cx.new(|cx| {
                            crate::transitions::TransitionDefaults::new(
                                crate::transitions::Kind::Slide,
                                runtime,
                                cx,
                            )
                        });
                        self.editor.item_transition = Some(transition.clone());
                        transition
                    }
                };
                let item = self.theme_id.clone();
                let preview = self
                    .root_document(cx)
                    .map_or(Value::Null, |root| root["transition"].clone());
                let target = self.theme_id.clone();
                let owner = cx.weak_entity();
                transition.update(cx, |transition, _| {
                    transition.inspector = true;
                    transition.preview = Some(preview);
                    transition.on_change = Some(std::rc::Rc::new(move |value, cx| {
                        owner
                            .update(cx, |view, cx| {
                                if view.theme_id == target {
                                    view.set_inspector_transition(value, false, cx);
                                }
                            })
                            .ok();
                    }));
                    if transition.item_id.as_deref() != Some(&item) {
                        transition.item_id = Some(item);
                    }
                });
                let mut artwork = div().flex().gap(theme.metrics.space_xs).child(
                    ActionButton::new(
                        "presentation-artwork-choose",
                        t.t("gpui.editor.chooseArtwork"),
                    )
                    .disabled(self.document_controls_disabled())
                    .on_click({
                        let weak = weak.clone();
                        move |_, _, cx| {
                            weak.update(cx, |view, cx| view.choose_artwork(cx)).ok();
                        }
                    }),
                );
                if self
                    .root_document(cx)
                    .is_some_and(|root| root["ccli"]["artwork"].is_string())
                {
                    artwork = artwork.child(
                        ActionButton::new("presentation-artwork-remove", t.t("common.remove"))
                            .disabled(self.document_controls_disabled())
                            .on_click({
                                let weak = weak.clone();
                                move |_, _, cx| {
                                    weak.update(cx, |view, cx| {
                                        let spec = Spec::new(
                                            "presentation:artwork",
                                            Target::Document,
                                            Kind::Text,
                                            Value::Null,
                                        );
                                        view.patch_document_field(&spec, &Value::Null, cx);
                                    })
                                    .ok();
                                }
                            }),
                    );
                }
                vec![
                    Field::new(t.t("gpui.editor.presentationTransition"), transition)
                        .into_any_element(),
                    artwork.into_any_element(),
                ]
            }
            "slide" => {
                let chart = self
                    .root_document(cx)
                    .and_then(|root| {
                        root["slides"]
                            .as_array()?
                            .iter()
                            .find(|slide| slide["id"] == self.slide_id)
                            .map(|slide| slide["chordChart"].clone())
                    })
                    .unwrap_or(Value::Null);
                let mut chart_box = div().flex().items_start().gap(theme.metrics.space_sm);
                let mut preview = div()
                    .flex_none()
                    .w(theme.metrics.control_height * 2.)
                    .h(theme.metrics.control_height * 2.)
                    .bg(theme.colors.control_bg)
                    .border_1()
                    .border_color(theme.colors.border);
                if let Some(page) = chart["page"]
                    .as_u64()
                    .and_then(|index| chart["pagePaths"][index as usize].as_str())
                {
                    preview = preview.child(
                        gpui::img(std::path::PathBuf::from(page))
                            .object_fit(gpui::ObjectFit::Contain)
                            .w(theme.metrics.control_height * 2.)
                            .h(theme.metrics.control_height * 2.),
                    );
                }
                chart_box = chart_box.child(preview);
                let mut buttons = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap(theme.metrics.space_xs)
                    .child(
                        ActionButton::new("slide-chart-choose", t.t("gpui.editor.chooseChart"))
                            .disabled(self.document_controls_disabled())
                            .on_click({
                                let weak = weak.clone();
                                move |_, _, cx| {
                                    weak.update(cx, |view, cx| view.choose_chord_chart(cx)).ok();
                                }
                            }),
                    );
                buttons = buttons.child(
                    ActionButton::new("slide-chart-clear", t.t("common.remove"))
                        .variant(ButtonVariant::Ghost)
                        .disabled(self.saving || chart.is_null())
                        .on_click({
                            let weak = weak.clone();
                            move |_, _, cx| {
                                weak.update(cx, |view, cx| view.save_chord_chart(&Value::Null, cx))
                                    .ok();
                            }
                        }),
                );
                vec![
                    Field::new(t.t("chordChart.title"), chart_box.child(buttons))
                        .into_any_element(),
                ]
            }
            _ => Vec::new(),
        }
    }
    fn save_chord_chart(&mut self, chart: &Value, cx: &mut Context<Self>) {
        let Some(root) = self.edited_root(cx) else {
            return;
        };
        match crate::charts::mutation(&root, &self.slide_id, chart) {
            Ok(mutation) => self.run_document_operation(
                DocumentOperation {
                    method: "mutatePresentationLibrary",
                    mutation,
                    created: None,
                },
                cx,
            ),
            Err(key) => {
                self.status = cx.global::<Translator>().t(&key);
                cx.notify();
            }
        }
    }
    fn choose_artwork(&mut self, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = runtime.content.read(cx).workspace_path.clone();
        let current = (self.theme_id.clone(), self.slide_id.clone());
        cx.spawn(async move |view, cx| {
            let answer = crate::services::call(
                &runtime,
                cx,
                "choosePresentationArtwork",
                vec![json!(path)],
                false,
            )
            .await;
            view.update(cx, |view, cx| {
                if (view.theme_id.clone(), view.slide_id.clone()) != current
                    || runtime.content.read(cx).workspace_path != path
                {
                    return;
                }
                match answer {
                    Ok(answer) if answer["canceled"] == true => {}
                    Ok(answer) => {
                        let spec = Spec::new(
                            "presentation:artwork",
                            Target::Document,
                            Kind::Text,
                            Value::Null,
                        );
                        view.patch_document_field(&spec, &answer["artwork"], cx);
                    }
                    Err(error) => {
                        view.status = error;
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }
    fn choose_chord_chart(&mut self, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = runtime.content.read(cx).workspace_path.clone();
        let current = (self.theme_id.clone(), self.slide_id.clone());
        cx.spawn(async move |view, cx| {
            let answer =
                crate::services::call(&runtime, cx, "chooseChordChart", vec![json!(path)], false)
                    .await;
            view.update(cx, |view, cx| {
                if (view.theme_id.clone(), view.slide_id.clone()) != current {
                    return;
                }
                match answer {
                    Ok(answer) if answer["canceled"] == true => {}
                    Ok(answer) => view.save_chord_chart(&answer["chart"], cx),
                    Err(error) => {
                        view.status = error;
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }
    pub(super) fn patch_document_field(
        &mut self,
        spec: &Spec,
        value: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if spec.target != Target::Document {
            return false;
        }
        let Some(root) = self.root_document(cx) else {
            return true;
        };
        let (method, mutation) = match spec.key.as_str() {
            "documentTitle" => {
                let title = value.as_str().unwrap_or("").trim();
                if title.is_empty() {
                    self.status = cx.global::<Translator>().t("theme.gpui.nameRequired");
                    cx.notify();
                    return true;
                }
                if root["title"] == title {
                    return true;
                }
                if self.kind == DocumentKind::Slide
                    && crate::collections::names::item_conflict(
                        self.runtime.content.read(cx),
                        &self.theme_id,
                        title,
                    )
                {
                    crate::collections::names::error(&self.runtime, "names.presentationExists", cx);
                    return true;
                }
                match self.kind {
                    DocumentKind::Slide => (
                        "mutatePresentationLibrary",
                        json!({"type":"mutateItem","itemId":self.theme_id,"operation":{"type":"setTitle","title":title}}),
                    ),
                    DocumentKind::Prop => (
                        "mutateProps",
                        json!({"type":"rename","propId":self.theme_id,"title":title}),
                    ),
                    DocumentKind::Mask => (
                        "mutateMasks",
                        json!({"type":"updateDocument","maskId":self.theme_id,"title":title}),
                    ),
                    DocumentKind::Stage => (
                        "mutateStageContent",
                        json!({"type":"replaceLayout","layoutId":self.theme_id,"layout":{"title":title}}),
                    ),
                    DocumentKind::Theme | DocumentKind::Ccli => return true,
                }
            }
            key if key.starts_with("presentation:") => {
                let mut field = &key["presentation:".len()..];
                let mut value = value.clone();
                if field == "size" {
                    let dimensions = value
                        .as_str()
                        .and_then(|size| size.split_once('x'))
                        .and_then(|(width, height)| {
                            Some((width.parse::<u32>().ok()?, height.parse::<u32>().ok()?))
                        });
                    let Some((width, height)) = dimensions else {
                        self.status = cx.global::<Translator>().t("theme.gpui.invalidValue");
                        cx.notify();
                        return true;
                    };
                    value = json!({"width":width,"height":height});
                }
                if matches!(field, "width" | "height") {
                    let mut size = root.get("size").cloned().unwrap_or_else(
                        || json!({"width":self.slide["width"],"height":self.slide["height"]}),
                    );
                    size[field] = value;
                    value = size;
                    field = "size";
                }
                (
                    "mutatePresentationLibrary",
                    json!({"type":"mutateItem","itemId":self.theme_id,"operation":{"type":"setPresentationSetting","field":field,"value":value}}),
                )
            }
            "slideShortcut" => (
                "mutatePresentationLibrary",
                json!({"type":"mutateItem","itemId":self.theme_id,"operation":{"type":"setSlideShortcut","slideId":self.slide_id,"shortcut":value}}),
            ),
            "slideEnabled" => (
                "mutatePresentationLibrary",
                json!({"type":"mutateItem","itemId":self.theme_id,"operation":{"type":"setSlideEnabled","slideId":self.slide_id,"enabled":value}}),
            ),
            "slideLabel" if value.is_object() => (
                "mutatePresentationLibrary",
                json!({"type":"mutateItem","itemId":self.theme_id,"operation":{"type":"setSlidesLabel","slideIds":[self.slide_id],"label":value}}),
            ),
            "slideLabel" => {
                let name = value.as_str().unwrap_or("").trim();
                if root["slides"]
                    .as_array()
                    .and_then(|slides| slides.iter().find(|slide| slide["id"] == self.slide_id))
                    .and_then(|slide| slide["label"].as_str())
                    .unwrap_or("")
                    == name
                {
                    return true;
                }
                let labels = crate::settings::slide_labels(&self.runtime, cx);
                let label = if name.is_empty() {
                    Value::Null
                } else if let Some(label) = labels.iter().find(|l| l.name == name) {
                    json!({"name":name,"color":label.color})
                } else {
                    let mut next = crate::settings::add_label(&labels, name);
                    let Some(new) = next.last_mut() else {
                        return true;
                    };
                    new.name = name.to_owned();
                    let label = json!({"name":name,"color":new.color});
                    let save = crate::settings::save_slide_labels(&self.runtime, &next, cx);
                    let runtime = self.runtime.clone();
                    cx.spawn(async move |_, cx| {
                        if let Err(error) = save.await {
                            cx.update(|cx| crate::cues::actions::error(&runtime, cx, error));
                        }
                    })
                    .detach();
                    label
                };
                (
                    "mutatePresentationLibrary",
                    json!({"type":"mutateItem","itemId":self.theme_id,"operation":{"type":"setSlidesLabel","slideIds":[self.slide_id],"label":label}}),
                )
            }
            key if key.starts_with("ccli:") => {
                let Some(mut item) = self
                    .runtime
                    .content
                    .read(cx)
                    .items
                    .get(&self.theme_id)
                    .cloned()
                else {
                    return true;
                };
                item.value = crate::collections::model::ItemValue::new(root.clone());
                let mut draft = song_metadata::draft(&item);
                let text = value.as_str().unwrap_or("").to_string();
                match &key["ccli:".len()..] {
                    "title" => draft.title = text,
                    "author" => draft.author = text,
                    "publisher" => draft.publisher = text,
                    "copyrightYear" => draft.copyright_year = text,
                    "songNumber" => draft.song_number = text,
                    _ => return true,
                }
                if draft == song_metadata::draft(&item) {
                    return true;
                }
                match song_metadata::apply(&item.value, &draft) {
                    Ok(next) => (
                        "mutatePresentationLibrary",
                        json!({"type":"mutateItem","itemId":self.theme_id,"operation":{"type":"setPresentationSetting","field":&key["ccli:".len()..],"value":next["ccli"][&key["ccli:".len()..]]}}),
                    ),
                    Err(key) => {
                        self.status = cx.global::<Translator>().t(key);
                        cx.notify();
                        return true;
                    }
                }
            }
            _ => {
                self.status = "Unsupported authoring document field.".into();
                cx.notify();
                return true;
            }
        };
        let operation = DocumentOperation {
            method,
            mutation,
            created: None,
        };
        self.run_document_operation(operation, cx);
        true
    }
    fn preview_document_operation(&mut self, operation: DocumentOperation, cx: &mut Context<Self>) {
        self.flush_rich(cx);
        let Some(mut root) = self.edited_root(cx) else {
            return;
        };
        let setting = &operation.mutation["operation"];
        if let Err(error) = preview_item_operation(&mut root, setting) {
            self.status = error;
            cx.notify();
            return;
        }
        let raw = root["slides"]
            .as_array()
            .and_then(|slides| slides.iter().find(|slide| slide["id"] == self.slide_id));
        let Some(raw) = raw else {
            self.status = "The authoring slide was removed.".into();
            cx.notify();
            return;
        };
        let theme =
            orbit_host::authoring::slide_theme(&self.runtime.content.read(cx).workspace, raw);
        let preview = match orbit_host::authoring::compose(raw, theme) {
            Ok(slide) => slide,
            Err(error) => {
                self.status = error;
                cx.notify();
                return;
            }
        };
        if self.editor.document_preview.is_none() {
            self.editor.document_before_slide = Some(self.slide.clone());
        }
        self.editor.document_preview_revision += 1;
        self.editor.document_preview = Some(root);
        self.set_slide(std::sync::Arc::new(preview));
        if self
            .editor
            .document_operations
            .back()
            .is_some_and(|pending| {
                let pending = &pending.mutation;
                let next = &operation.mutation;
                pending["itemId"] == next["itemId"]
                    && ["type", "field", "slideId"]
                        .iter()
                        .all(|key| pending["operation"][key] == next["operation"][key])
            })
        {
            self.editor.document_operations.pop_back();
        }
        self.editor.document_operations.push_back(operation);
        self.request_raster(cx);
        cx.notify();
        if !self.saving && self.pending_saves == 0 {
            if self.editor.base.is_some() {
                self.save((*self.slide).clone(), History::Edit, cx);
            } else if let Some(operation) = self.editor.document_operations.pop_front() {
                self.save_document_operation(operation, cx);
            }
        }
    }

    pub(super) fn save_inspector_slide(&mut self, slide: Value, cx: &mut Context<Self>) {
        let Some(mut root) = self.root_document(cx) else {
            return;
        };
        if let Err(error) =
            store_editor_slide(&mut root, &slide, &self.runtime.content.read(cx).workspace)
        {
            self.status = error;
            cx.notify();
            return;
        }
        self.editor.document_history = true;
        self.run_document_operation(DocumentOperation {
            method: "mutatePresentationLibrary",
            mutation: json!({"type":"mutateItem","itemId":self.theme_id,"operation":{"type":"setSlideDocument","slides":root["slides"],"title":root["title"]}}),
            created: None,
        }, cx);
    }

    pub(super) fn set_inspector_transition(
        &mut self,
        transition: Value,
        slide: bool,
        cx: &mut Context<Self>,
    ) {
        let mut operation = json!({"type":"setTransition","transition":transition});
        if slide {
            operation["slideId"] = json!(self.slide_id);
        }
        self.run_document_operation(
            DocumentOperation {
                method: "mutatePresentationLibrary",
                mutation: json!({"type":"mutateItem","itemId":self.theme_id,"operation":operation}),
                created: None,
            },
            cx,
        );
    }

    fn refresh_document_preview(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.editor.document_preview.take().is_none() {
            return Ok(());
        }
        if !self.editor.document_operations.is_empty() {
            let mut root = self
                .root_document(cx)
                .ok_or("The presentation was removed.")?;
            for operation in &self.editor.document_operations {
                preview_item_operation(&mut root, &operation.mutation["operation"])?;
            }
            let raw = root["slides"]
                .as_array()
                .and_then(|slides| slides.iter().find(|slide| slide["id"] == self.slide_id))
                .ok_or("The authoring slide was removed.")?;
            let theme =
                orbit_host::authoring::slide_theme(&self.runtime.content.read(cx).workspace, raw);
            let slide = orbit_host::authoring::compose(raw, theme)?;
            self.editor.document_preview = Some(root);
            self.set_slide(std::sync::Arc::new(slide));
        } else {
            if self.editor.document_history {
                if let Some(before) = self.editor.document_before_slide.as_ref() {
                    self.undo.push(before.clone());
                    self.redo.clear();
                }
                self.editor.document_history = false;
            }
            self.editor.document_before_slide = None;
            let document =
                open_document(&self.runtime, self.kind, &self.theme_id, &self.slide_id, cx)?;
            self.set_slide(document.slide());
            self.document = Some(document);
        }
        self.request_raster(cx);
        Ok(())
    }

    pub(super) fn run_document_operation(
        &mut self,
        operation: DocumentOperation,
        cx: &mut Context<Self>,
    ) {
        if operation.previews_masks() {
            if !self.accepts_mask_list_changes() {
                return;
            }
            // Resolve queued IDs against earlier operations without publishing unconfirmed masks.
            let mut masks = self
                .editor
                .mask_preview
                .clone()
                .unwrap_or_else(|| self.mask_documents(cx).to_vec());
            let removed_selection = (operation.mutation["type"] == "delete")
                .then(|| {
                    self.editor
                        .navigate
                        .as_ref()
                        .map_or(self.theme_id.as_str(), |(_, id, _)| id)
                })
                .filter(|id| operation.mutation["maskId"] == *id)
                .and_then(|id| masks.iter().position(|mask| mask["id"] == id));
            match orbit_host::preview_mask_collection(&mut masks, &operation.mutation) {
                Ok(created) => {
                    if let Some(id) = &created {
                        let slide = masks
                            .iter()
                            .find(|mask| mask["id"] == id.as_str())
                            .and_then(|mask| mask["slide"]["id"].as_str());
                        if let Some(slide) = slide {
                            self.editor.navigate =
                                Some((DocumentKind::Mask, id.clone(), slide.to_owned()));
                        }
                    }
                    if let Some(position) = removed_selection {
                        let target = masks.get(position).or_else(|| masks.last());
                        self.editor.navigate = Some((
                            DocumentKind::Mask,
                            target
                                .and_then(|mask| mask["id"].as_str())
                                .unwrap_or_default()
                                .into(),
                            target
                                .and_then(|mask| mask["slide"]["id"].as_str())
                                .unwrap_or_default()
                                .into(),
                        ));
                    }
                    self.editor.mask_preview = Some(masks);
                    self.editor
                        .mask_operations
                        .push_back((operation.clone(), created));
                    if !self.saving && self.pending_saves == 0 {
                        self.save_document_operation(operation, cx);
                    }
                }
                Err(error) => self.status = error,
            }
            cx.notify();
            return;
        }
        let kind = operation.mutation["operation"]["type"].as_str();
        if operation.method == "mutatePresentationLibrary"
            && operation.created.is_none()
            && kind == Some("setSlideDocument")
        {
            self.preview_document_operation(operation, cx);
        } else {
            self.save_document_operation(operation, cx);
        }
    }

    fn save_document_operation(
        &mut self,
        mut operation: DocumentOperation,
        cx: &mut Context<Self>,
    ) {
        let previews_masks = operation.previews_masks();
        self.flush_rich(cx);
        if self.saving || self.pending_saves > 0 || self.editor.base.is_some() {
            if !previews_masks {
                self.editor.pending_operation = Some(operation);
            }
            if !self.saving && (!previews_masks || self.editor.base.is_some()) {
                self.save((*self.slide).clone(), History::Edit, cx);
            }
            return;
        }
        if operation.method == "mutatePresentationLibrary"
            && operation.mutation["operation"]["type"] == "setSlideDocument"
            && operation.created.is_none()
        {
            let edited = operation.mutation["operation"]["slides"]
                .as_array()
                .and_then(|slides| slides.iter().find(|slide| slide["id"] == self.slide_id))
                .cloned();
            let latest = self
                .runtime
                .content
                .read(cx)
                .items
                .get(&self.theme_id)
                .and_then(|item| item.value["slides"].as_array())
                .cloned();
            let Some((edited, mut slides)) = edited.zip(latest) else {
                self.status = "The authoring slide was removed.".into();
                cx.notify();
                return;
            };
            let Some(target) = slides.iter_mut().find(|slide| slide["id"] == self.slide_id) else {
                self.status = "The authoring slide was removed.".into();
                cx.notify();
                return;
            };
            *target = edited;
            operation.mutation["operation"]["slides"] = json!(slides);
        }
        let runtime = self.runtime.clone();
        let path = runtime.content.read(cx).workspace_path.clone();
        let scope = path.clone();
        let host = runtime.host.clone();
        let revisions = runtime.lanes.revisions().clone();
        let kind = self.kind;
        let current = (self.theme_id.clone(), self.slide_id.clone());
        let previewing = self.editor.document_preview.is_some();
        let deletes = matches!(
            operation.mutation["type"].as_str(),
            Some("delete" | "deleteLayout")
        );
        let answer = runtime.lanes.workspace(&path, move |revision| {
            let mut mutation = operation.mutation;
            if operation.method == "mutateStageContent" && mutation["type"] == "replaceLayout" {
                let latest = host.invoke(
                    "readWorkspaceKeys",
                    vec![json!(scope), json!(["stageLayouts"]), Value::Null],
                )?;
                let mut layout = latest["workspace"]["stageLayouts"]
                    .as_array()
                    .and_then(|layouts| {
                        layouts
                            .iter()
                            .find(|layout| layout["id"] == mutation["layoutId"])
                    })
                    .cloned()
                    .ok_or("The stage layout was removed.")?;
                for (key, value) in mutation["layout"].as_object().into_iter().flatten() {
                    layout[key] = value.clone();
                }
                mutation["layout"] = layout;
            }
            let mut args = vec![json!(scope), mutation, json!(revision)];
            if operation.method == "mutatePresentationLibrary" {
                args.push(json!("records"));
            }
            let result = host.invoke(operation.method, args)?;
            revisions.remember(&scope, &result);
            let selected = match operation.created {
                Some(key) => Some(
                    result[key]
                        .as_str()
                        .ok_or("The native creation returned no document identity.")?
                        .to_string(),
                ),
                None => None,
            };
            let selected_slide = result["selectedSlideId"].clone();
            let mut result = result;
            result["editorCreatedId"] = json!(selected);
            result["editorSelectedSlide"] = selected_slide;
            Ok(result)
        });
        self.saving = true;
        self.save_id += 1;
        let nonce = self.save_id;
        cx.spawn(async move |view, cx| {
            let result = answer
                .await
                .map_err(|_| "The document operation worker stopped.".to_string())
                .and_then(|result| result);
            let result = match result {
                Ok(result) => {
                    let created = result["editorCreatedId"].as_str().map(str::to_string);
                    let selected = result["editorSelectedSlide"].as_str().map(str::to_string);
                    runtime
                        .answered_snapshot(cx, &path, result)
                        .await
                        .map(|snapshot| (snapshot, created, selected))
                }
                Err(error) => Err(error),
            };
            view.update(cx, |view, cx| {
                if nonce != view.save_id || runtime.content.read(cx).workspace_path != path {
                    return;
                }
                view.saving = false;
                let expected_mask = if previews_masks {
                    view.editor
                        .mask_operations
                        .pop_front()
                        .and_then(|(_, created)| created)
                } else {
                    None
                };
                if previews_masks && view.editor.mask_operations.is_empty() {
                    view.editor.mask_preview = None;
                }
                match result {
                    Ok((snapshot, created, selected_slide)) => {
                        let previous_slides = view.layout_choices(cx);
                        let previous_documents = view.document_choices(cx);
                        runtime.content.update(cx, |content, cx| {
                            content.apply_document(snapshot);
                            cx.notify();
                        });
                        if previews_masks {
                            // Queued edits may target the ID assigned by the creation preview.
                            if created != expected_mask {
                                view.clear_mask_preview(cx);
                                view.finish_document_save(cx);
                                view.status = "The mask collection changed while saving.".into();
                                view.report_background_save_error(cx);
                                cx.notify();
                                return;
                            }
                            if !view.editor.mask_operations.is_empty() {
                                view.finish_document_save(cx);
                                return;
                            }
                        }
                        if previews_masks
                            && kind == DocumentKind::Mask
                            && !current.0.is_empty()
                            && !view
                                .mask_documents(cx)
                                .iter()
                                .any(|mask| mask["id"] == current.0)
                        {
                            view.finish_document_save(cx);
                            cx.notify();
                            return;
                        }
                        if deletes
                            && matches!(kind, DocumentKind::Prop | DocumentKind::Stage)
                            && view.root_document(cx).is_none()
                        {
                            // The open document was deleted: open the next one, or the one before it.
                            let index = previous_documents
                                .iter()
                                .position(|(owner, _, _)| *owner == current.0)
                                .unwrap_or(0);
                            let documents = view.document_choices(cx);
                            let (owner, slide, _) = documents
                                .get(index)
                                .or(documents.last())
                                .cloned()
                                .unwrap_or_default();
                            view.editor.navigate.get_or_insert((kind, owner, slide));
                            view.finish_document_save(cx);
                            cx.notify();
                            return;
                        }
                        let target = if kind == DocumentKind::Slide {
                            if let Some(slide) = created.or(selected_slide) {
                                (current.0.clone(), slide)
                            } else {
                                let slides = view.layout_choices(cx);
                                if slides.iter().any(|slide| slide.value == current.1) {
                                    current.clone()
                                } else {
                                    // The open slide was deleted: open the next one, or the one before it.
                                    let index = previous_slides
                                        .iter()
                                        .position(|slide| slide.value == current.1)
                                        .unwrap_or(0);
                                    let (before, after) = previous_slides.split_at(index);
                                    let next = after
                                        .iter()
                                        .chain(before.iter().rev())
                                        .find(|old| {
                                            slides.iter().any(|slide| slide.value == old.value)
                                        })
                                        .or(slides.first());
                                    (
                                        current.0.clone(),
                                        next.map(|slide| slide.value.clone()).unwrap_or_default(),
                                    )
                                }
                            }
                        } else if let Some(id) = created.filter(|_| !previews_masks) {
                            let Some((owner, slide, _)) = view
                                .document_choices(cx)
                                .into_iter()
                                .find(|(owner, _, _)| owner == &id)
                            else {
                                view.status =
                                    "The created authoring document is unavailable.".into();
                                cx.notify();
                                return;
                            };
                            (owner, slide)
                        } else {
                            current.clone()
                        };
                        if current.0.is_empty()
                            || current.1.is_empty()
                            || (kind == DocumentKind::Slide
                                && !view
                                    .layout_choices(cx)
                                    .iter()
                                    .any(|slide| slide.value == current.1))
                        {
                            view.rich = None;
                            view.open_kind(kind, &target.0, &target.1, cx);
                            view.finish_document_save(cx);
                        } else {
                            if target != current {
                                view.editor.navigate = Some((kind, target.0, target.1));
                            }
                            match open_document(&runtime, kind, &current.0, &current.1, cx) {
                                Ok(document) => {
                                    view.set_slide(document.slide());
                                    view.document = Some(document);
                                    if !previewing && !previews_masks {
                                        view.editor.scope.clear();
                                    }
                                    view.status.clear();
                                    view.flush_rich(cx);
                                    if view.editor.base.is_some() {
                                        view.save((*view.slide).clone(), History::Edit, cx);
                                    } else {
                                        view.finish_document_save(cx);
                                    }
                                }
                                Err(error) => view.status = error,
                            }
                        }
                    }
                    Err(error) => {
                        if previews_masks {
                            view.clear_mask_preview(cx);
                            view.finish_document_save(cx);
                        }
                        if view.editor.document_preview.is_some() {
                            view.editor.document_operations.clear();
                            view.editor.document_history = false;
                            if let Err(restore_error) = view.refresh_document_preview(cx) {
                                view.status = format!("{error} {restore_error}");
                            } else {
                                view.status = error;
                            }
                            view.editor.scope.clear();
                        } else {
                            view.status = error;
                        }
                    }
                }
                view.report_background_save_error(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
    fn clear_mask_preview(&mut self, cx: &App) {
        self.editor.mask_preview = None;
        self.editor.mask_operations.clear();
        if self.editor.navigate.as_ref().is_some_and(|(kind, id, _)| {
            *kind == DocumentKind::Mask
                && !self
                    .mask_documents(cx)
                    .iter()
                    .any(|mask| mask["id"] == id.as_str())
        }) {
            self.editor.navigate = None;
        }
    }

    pub(super) fn finish_document_save(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.refresh_document_preview(cx) {
            self.editor.document_operations.clear();
            self.status = error;
            cx.notify();
            return;
        }
        if let Some(operation) = self.editor.document_operations.pop_front() {
            self.save_document_operation(operation, cx);
            return;
        }
        if let Some((operation, _)) = self.editor.mask_operations.front().cloned() {
            self.save_document_operation(operation, cx);
            return;
        }
        if let Some(operation) = self.editor.pending_operation.take() {
            self.save_document_operation(operation, cx);
            return;
        }
        if let Some(mutation) = self.editor.pending_prop_change.take() {
            self.save_prop_change(mutation, cx);
        }
        self.finish_slide_action(cx);
        if let Some((kind, owner, slide)) = self.editor.navigate.take() {
            self.open_kind(kind, &owner, &slide, cx);
        }
        self.emit_close_if_requested(cx);
    }
}

fn store_editor_slide(
    root: &mut Value,
    edited: &Value,
    workspace: &impl orbit_host::WorkspaceRead,
) -> Result<(), String> {
    let raw = root["slides"]
        .as_array_mut()
        .and_then(|slides| slides.iter_mut().find(|slide| slide["id"] == edited["id"]))
        .ok_or("The authoring slide was removed.")?;
    let theme = orbit_host::authoring::slide_theme(workspace, raw);
    *raw = orbit_host::authoring::store(raw, edited, theme.as_ref())?;
    Ok(())
}

fn preview_item_operation(root: &mut Value, operation: &Value) -> Result<(), String> {
    let slides = operation["slides"]
        .as_array()
        .ok_or("Presentation slides must be an array.")?;
    root["slides"] = json!(slides);
    Ok(())
}
