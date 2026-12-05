use super::{Kind, SlideCanvas, Spec};
use gpui::{div, prelude::*, AnyElement, Context};
use orbit_ui::{
    controls::{ActionButton, ButtonVariant, ContextMenu, MenuEntry, MenuItem},
    ActiveTheme, Translator,
};
use serde_json::json;
use std::{cell::Cell, rc::Rc};

impl SlideCanvas {
    pub(super) fn fill_menu(&self, spec: Spec, cx: &mut Context<Self>) -> AnyElement {
        let (Some(index), Kind::Choice(options)) = (self.selected, &spec.kind) else {
            return div().into_any_element();
        };
        let layer = &self.slide["layers"][index];
        let Some(layer_id) = layer["id"].as_str() else {
            return div().into_any_element();
        };
        let t = *cx.global::<Translator>();
        let current = match spec.value.as_str() {
            Some("ndi") => "video-input",
            Some(value) => value,
            None => "color",
        };
        let label = |label: &str| {
            label
                .strip_prefix("i18n:")
                .map_or_else(|| label.to_string(), |key| t.t(key))
        };
        let title = options
            .iter()
            .find(|(value, _)| value == current)
            .map_or_else(|| current.to_string(), |(_, name)| label(name));
        let anchor = Rc::new(Cell::new(None));
        let measured = anchor.clone();
        let id = layer_id.to_string();
        let button = ActionButton::new("canvas-fill-type", title)
            .menu_trigger()
            .compact()
            .variant(ButtonVariant::Secondary)
            .disabled(self.document_controls_disabled() || self.ccli_field_read_only(&spec))
            .on_click(cx.listener(move |view, _, _, cx| {
                view.editor.fill_menu = anchor.get().map(|position| (id.clone(), position));
                cx.notify();
            }));
        let mut trigger = div()
            .id("canvas-fill-anchor")
            .debug_selector(|| "object-field-fillType".into())
            .flex()
            .flex_col()
            .min_w_0()
            .relative()
            .child(
                gpui::canvas(
                    move |bounds, _, _| {
                        measured.set(Some(gpui::point(bounds.left(), bounds.bottom())));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(button);
        if let Some((owner, position)) = self
            .editor
            .fill_menu
            .as_ref()
            .filter(|(owner, _)| owner == layer_id)
        {
            let weak = cx.weak_entity();
            let selected = owner.clone();
            let navigation = self.navigation_id;
            let make_item = |name: String, value: String, checked: bool| {
                let weak = weak.clone();
                let selected = selected.clone();
                let spec = spec.clone();
                MenuItem::new(name)
                    .checked(checked)
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |view, cx| {
                            let Some(index) = view.selected.filter(|index| {
                                view.navigation_id == navigation
                                    && view.slide["layers"][*index]["id"] == selected
                            }) else {
                                return;
                            };
                            if value == "media" {
                                view.choose_canvas_media("shape".into(), cx);
                            } else if value != "video-input"
                                || view.slide["layers"][index]["fillType"] != "ndi"
                            {
                                view.patch_inspector(&spec, json!(value), cx);
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .into()
            };
            let submenu = |label: String, entries: Vec<MenuEntry>| MenuEntry::Submenu {
                label: label.into(),
                disabled: entries.is_empty(),
                entries,
            };
            let mut entries = Vec::new();
            for (value, option_label) in options {
                let name = label(option_label);
                let checked = current == value;
                let entry = match value.as_str() {
                    "background-effect" => {
                        entries.push(MenuEntry::Separator);
                        submenu(
                            name,
                            [
                                ("blur", "theme.fillType.backgroundBlur"),
                                ("invert", "theme.fillType.backgroundInvert"),
                            ]
                            .into_iter()
                            .map(|(effect, key)| {
                                make_item(
                                    t.t(key),
                                    format!("background-effect:{effect}"),
                                    checked
                                        && (layer["backgroundEffect"] == "invert")
                                            == (effect == "invert"),
                                )
                            })
                            .collect(),
                        )
                    }
                    "slide-object" => submenu(
                        name,
                        self.slide["layers"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|target| {
                                let id = target["id"].as_str()?;
                                (id != layer_id).then(|| {
                                    make_item(
                                        target["name"].as_str().unwrap_or(id).to_string(),
                                        format!("slide-object:{id}"),
                                        checked && layer["fillObjectId"] == id,
                                    )
                                })
                            })
                            .collect(),
                    ),
                    "screen-preview" => {
                        let settings = &self.runtime.output.read(cx).settings;
                        let workspace = &self.runtime.content.read(cx).workspace;
                        let mut screens = settings["screenConfig"]
                            .as_object()
                            .cloned()
                            .unwrap_or_default();
                        if let Some(local) = workspace["screenConfig"].as_object() {
                            screens.extend(local.clone());
                        }
                        let mut audience = Vec::new();
                        let mut stage = Vec::new();
                        for (id, screen) in screens {
                            let entry = make_item(
                                screen["label"].as_str().unwrap_or(&id).to_string(),
                                format!("screen-preview:{id}"),
                                checked && layer["previewScreenId"] == id,
                            );
                            if screen["type"] == "stage" || id.starts_with("stage-") {
                                stage.push(entry);
                            } else {
                                audience.push(entry);
                            }
                        }
                        let mut groups = Vec::new();
                        if !audience.is_empty() {
                            groups.push(submenu(t.t("common.audience"), audience));
                        }
                        if !stage.is_empty() {
                            groups.push(submenu(t.t("common.stage"), stage));
                        }
                        entries.push(MenuEntry::Separator);
                        submenu(name, groups)
                    }
                    _ => make_item(name, value.clone(), checked),
                };
                entries.push(entry);
            }
            trigger = trigger.child(
                ContextMenu::new("canvas-fill-menu", *position, entries, move |_, _, cx| {
                    weak.update(cx, |view, cx| {
                        view.editor.fill_menu = None;
                        cx.notify();
                    })
                    .ok();
                })
                .width(cx.theme().metrics.space_lg * 13.),
            );
        }
        trigger.into_any_element()
    }
}
