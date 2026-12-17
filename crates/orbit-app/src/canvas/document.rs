use crate::state::runtime::Runtime;
use gpui::{App, Task};
use serde_json::{json, Value};
use std::rc::Rc;
use std::sync::Arc;

pub trait CanvasDocument {
    fn key(&self) -> String;
    fn slide(&self) -> Arc<Value>;
    fn commit(&self, slide: Value, cx: &mut App) -> Task<Result<Rc<dyn CanvasDocument>, String>>;
}

/// The inspector writes into these fields by key, which only works when each is absent or an object.
const OBJECT_FIELDS: [&str; 5] = [
    "build",
    "buildOut",
    "textReveal",
    "textStyle",
    "captureStatusColors",
];

/// Rejects a slide whose layer list or layer fields the editing code could not write into.
pub(super) fn validate_layer_shapes(slide: &Value) -> Result<(), String> {
    let absent_or_object = |value: &Value| value.is_null() || value.is_object();
    if !absent_or_object(&slide["textStyle"])
        || !absent_or_object(&slide["transition"])
        || !absent_or_object(&slide["transition"]["variables"])
    {
        return Err("The slide text style and transition must be objects.".into());
    }
    for layer in slide["layers"]
        .as_array()
        .ok_or("The slide has no layer list.")?
    {
        if !layer.is_object() {
            return Err("Canvas layers must be objects.".into());
        }
        for field in OBJECT_FIELDS {
            if !absent_or_object(&layer[field]) {
                return Err(format!("The layer field '{field}' must be an object."));
            }
        }
        for field in ["build", "buildOut"] {
            let transition = &layer[field]["transition"];
            if !absent_or_object(transition) || !absent_or_object(&transition["variables"]) {
                return Err(format!("The layer {field} transition must be an object."));
            }
        }
    }
    Ok(())
}

pub struct ThemeDocument {
    runtime: Runtime,
    workspace: String,
    theme: Arc<Value>,
    slide: Arc<Value>,
}
impl ThemeDocument {
    pub fn open(
        runtime: &Runtime,
        theme_id: &str,
        slide_id: &str,
        cx: &App,
    ) -> Result<Rc<dyn CanvasDocument>, String> {
        let content = runtime.content.read(cx);
        let theme = content.workspace["themes"]
            .as_array()
            .and_then(|themes| themes.iter().find(|theme| theme["id"] == theme_id))
            .ok_or("The selected theme is unavailable.")?;
        let slide = theme["slides"]
            .as_array()
            .and_then(|slides| slides.iter().find(|slide| slide["id"] == slide_id))
            .ok_or("The selected theme slide is unavailable.")?;
        validate_layer_shapes(slide)?;
        for layer in slide["layers"].as_array().into_iter().flatten() {
            if !layer.is_object() || layer["id"].as_str().is_none_or(str::is_empty) {
                return Err("Canvas layers must have an identity.".into());
            }
            if let Some(points) = layer.get("pathPoints").filter(|points| !points.is_null()) {
                if !points.as_array().is_some_and(|points| {
                    points.iter().all(|point| {
                        point.is_object()
                            && ["q0", "q1"].into_iter().all(|key| {
                                point
                                    .get(key)
                                    .is_none_or(|control| control.is_null() || control.is_object())
                            })
                    })
                }) {
                    return Err("Canvas path points and controls must be objects.".into());
                }
            }
        }
        Ok(Rc::new(Self {
            runtime: runtime.clone(),
            workspace: content.workspace_path.clone(),
            theme: Arc::new(theme.clone()),
            slide: Arc::new(slide.clone()),
        }))
    }
}
impl CanvasDocument for ThemeDocument {
    fn key(&self) -> String {
        format!(
            "{}:{}:{}",
            self.workspace, self.theme["id"], self.slide["id"]
        )
    }
    fn slide(&self) -> Arc<Value> {
        self.slide.clone()
    }
    fn commit(
        &self,
        mut slide: Value,
        cx: &mut App,
    ) -> Task<Result<Rc<dyn CanvasDocument>, String>> {
        let Some(slide_id) = self.slide["id"].as_str().map(str::to_string) else {
            return Task::ready(Err("The theme slide has no identity.".into()));
        };
        let Some(theme_id) = self.theme["id"].as_str().map(str::to_string) else {
            return Task::ready(Err("The theme has no identity.".into()));
        };
        let expected_theme = self.theme.clone();
        let expected_slide = self.slide.clone();
        let edited_id = slide_id.clone();
        crate::state::text_files::overlay(&mut slide, &self.runtime.text_files.read(cx).entries);
        let save = Self::mutate(
            &self.runtime,
            &theme_id,
            move |current, _| {
                let mut theme = current.cloned().ok_or("The theme was removed.")?;
                let target = theme["slides"]
                    .as_array_mut()
                    .and_then(|slides| slides.iter_mut().find(|entry| entry["id"] == edited_id))
                    .ok_or("The theme slide was removed.")?;
                if target != expected_slide.as_ref() {
                    return Err("The theme slide changed during this canvas edit.".into());
                }
                let size_changed =
                    target["width"] != slide["width"] || target["height"] != slide["height"];
                let next_size = json!({"width":slide["width"],"height":slide["height"]});
                *target = slide;
                if size_changed {
                    if theme["size"] != expected_theme["size"] {
                        return Err("The theme size changed during this canvas edit.".into());
                    }
                    theme["size"] = next_size;
                }
                Ok(theme)
            },
            cx,
        );
        let runtime = self.runtime.clone();
        let workspace = self.workspace.clone();
        cx.spawn(async move |cx| {
            save.await?;
            cx.update(|cx| {
                if runtime.content.read(cx).workspace_path != workspace {
                    return Err("The canvas workspace changed while saving.".into());
                }
                Self::open(&runtime, &theme_id, &slide_id, cx)
            })
        })
    }
}

impl ThemeDocument {
    pub fn mutate(
        runtime: &Runtime,
        theme_id: &str,
        edit: impl FnOnce(Option<&Value>, &[Value]) -> Result<Value, String> + Send + 'static,
        cx: &mut App,
    ) -> Task<Result<(), String>> {
        let runtime = runtime.clone();
        let content = runtime.content.read(cx);
        let workspace = content.workspace_path.clone();
        let generation = content.load_generation;
        let host = runtime.host.clone();
        let path = workspace.clone();
        let theme_id = theme_id.to_string();
        let revisions = runtime.lanes.revisions().clone();
        let answer = runtime.lanes.workspace(&workspace, move |revision| {
            let current = host.invoke(
                "readWorkspaceKeys",
                vec![json!(path), json!(["themes"]), Value::Null],
            )?;
            let themes = current["workspace"]["themes"]
                .as_array()
                .ok_or("The workspace has no theme list.")?;
            let current_theme = themes.iter().find(|theme| theme["id"] == theme_id);
            let theme = edit(current_theme, themes)?;
            let saved = host.invoke("saveTheme", vec![json!(path), theme, json!(revision)])?;
            revisions.remember(&path, &saved);
            Ok(saved)
        });
        cx.spawn(async move |cx| {
            let response = answer
                .await
                .map_err(|_| "The canvas save worker stopped.".to_string())??;
            let (revision, snapshot) = Self::answered(&runtime, &workspace, response, cx).await?;
            cx.update(|cx| {
                let content = runtime.content.read(cx);
                if content.workspace_path != workspace || content.load_generation != generation {
                    return Err("The canvas workspace changed while saving.".into());
                }
                Self::publish_snapshot(&runtime, revision, snapshot, cx);
                Ok(())
            })
        })
    }

    pub(super) fn reorder(
        runtime: &Runtime,
        movement: super::sidebar::ThemeSlideMove,
        cx: &mut App,
    ) -> Task<Result<(), String>> {
        let runtime = runtime.clone();
        let content = runtime.content.read(cx);
        let workspace = content.workspace_path.clone();
        let generation = content.load_generation;
        let path = workspace.clone();
        let host = runtime.host.clone();
        let revisions = runtime.lanes.revisions().clone();
        let answer = runtime.lanes.workspace(&workspace, move |revision| {
            let current = host.invoke(
                "readWorkspaceKeys",
                vec![json!(path), json!(["themes"]), Value::Null],
            )?;
            let mut themes = current["workspace"]["themes"]
                .as_array()
                .cloned()
                .ok_or("The workspace has no theme list.")?;
            movement.apply(&mut themes, |theme| theme["id"].as_str())?;
            let saved = host.invoke(
                "saveWorkspaceContent",
                vec![json!(path), json!({"themes":themes}), json!(revision)],
            )?;
            revisions.remember(&path, &saved);
            Ok(saved)
        });
        cx.spawn(async move |cx| {
            let response = answer
                .await
                .map_err(|_| "The theme order save worker stopped.")??;
            let (revision, snapshot) = Self::answered(&runtime, &workspace, response, cx).await?;
            cx.update(|cx| {
                let content = runtime.content.read(cx);
                if content.workspace_path == workspace && content.load_generation == generation {
                    Self::publish_snapshot(&runtime, revision, snapshot, cx);
                }
            });
            Ok(())
        })
    }

    /// The revision and workspace a theme write answers with.
    pub async fn answered(
        runtime: &Runtime,
        path: &str,
        response: Value,
        cx: &gpui::AsyncApp,
    ) -> Result<(u64, crate::collections::model::Snapshot), String> {
        let revision = response["revision"]
            .as_u64()
            .ok_or("The theme save returned no workspace revision.")?;
        Ok((
            revision,
            runtime.answered_snapshot(cx, path, response).await?,
        ))
    }

    pub fn publish_snapshot(
        runtime: &Runtime,
        revision: u64,
        snapshot: crate::collections::model::Snapshot,
        cx: &mut App,
    ) {
        if runtime.content.read(cx).theme_revision >= revision {
            return;
        }
        runtime.content.update(cx, |content, cx| {
            content.theme_revision = revision;
            content.apply_document(snapshot);
            cx.notify();
        });
    }
}
