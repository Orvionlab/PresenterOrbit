use super::tree_actions::translator;
use crate::state::slices::Content;
use gpui::{App, PromptButton, PromptLevel, Task, Window};
use serde_json::{json, Value};

pub fn same(left: &str, right: &str) -> bool {
    left.trim().to_lowercase() == right.trim().to_lowercase()
}

pub fn item_conflict(content: &Content, id: &str, title: &str) -> bool {
    content
        .libraries
        .iter()
        .filter(|l| l.item_ids.iter().any(|key| key == id))
        .any(|l| {
            content
                .items
                .by_ids(&l.item_ids)
                .any(|other| other.id != id && same(&other.title, title))
        })
}

pub fn error(runtime: &crate::state::runtime::Runtime, key: &'static str, cx: &mut App) {
    runtime.ui.update(cx, |ui, cx| {
        ui.name_error = Some(key);
        cx.notify();
    });
}

pub fn resolve(
    runtime: &crate::state::runtime::Runtime,
    library: &str,
    title: &str,
    window: &mut Window,
    cx: &mut App,
) -> Task<Option<Value>> {
    let content = runtime.content.read(cx);
    let conflict = content.library(library).and_then(|l| {
        content
            .items
            .by_ids(&l.item_ids)
            .find(|item| same(&item.title, title))
    });
    let Some(item) = conflict else {
        return Task::ready(Some(Value::Null));
    };
    let id = item.id.clone();
    let t = translator(cx);
    let answer = window.prompt(
        PromptLevel::Warning,
        &t.t("names.presentationExists"),
        Some(&t.format("names.resolve", &[("title", &item.title)])),
        &[
            PromptButton::new(t.t("portableBundle.duplicate.useExisting")),
            PromptButton::new(t.t("portableBundle.duplicate.keepBoth")),
            PromptButton::new(t.t("portableBundle.duplicate.replace")),
            PromptButton::cancel(t.t("common.cancel")),
        ],
        cx,
    );
    cx.spawn(async move |_| {
        let choice = ["useExisting", "keepBoth", "replace"].get(answer.await.ok()?)?;
        Some(json!({"itemId":id,"choice":choice}))
    })
}
