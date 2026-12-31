//! The conditional visibility section of the shape inspector (`ObjectVisibilityControls`).
use super::{
    catalog::{self, Field as Spec, Kind, Target},
    SlideCanvas,
};
use crate::canvas::object_fields;
use gpui::{div, prelude::*, AnyElement, Context, SharedString, Window};
use orbit_ui::controls::IconButton;
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

const KINDS: [&str; 6] = [
    "timer",
    "element",
    "video",
    "audio",
    "capture",
    "video-input",
];

impl SlideCanvas {
    pub(super) fn visibility_controls(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let gap = theme.metrics.space_xs;
        let layer = self.slide["layers"][index].clone();
        let link = layer["visibilityLink"].clone();
        let mut body = div()
            .debug_selector(|| "object-conditional-visibility".into())
            .flex()
            .flex_col()
            .gap(gap)
            .py(gap)
            .border_t_1()
            .border_color(theme.colors.border)
            .child(
                self.inspector_field(
                    Spec::new(
                        "visibilityEnabled",
                        Target::Object,
                        Kind::Bool,
                        json!(link.is_object()),
                    )
                    .named("theme.visibility.conditional"),
                    window,
                    cx,
                ),
            );
        if !link.is_object() {
            return body.into_any_element();
        }
        let timers: Vec<(String, String)> = self.runtime.content.read(cx).workspace
            ["countdownTimers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|timer| {
                Some((timer["id"].as_str()?.into(), timer["name"].as_str()?.into()))
            })
            .collect();
        let inputs: Vec<(String, String)> = self.runtime.content.read(cx).workspace["videoInputs"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(index, input)| {
                Some((
                    input["id"].as_str()?.into(),
                    crate::media::video_inputs::video_input_label(input, index, &t),
                ))
            })
            .collect();
        let objects: Vec<(String, String)> = self.slide["layers"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(position, _)| *position != index)
            .filter_map(|(_, other)| {
                let id = other["id"].as_str()?;
                Some((
                    id.into(),
                    crate::canvas::editing::object_title(&self.slide, other),
                ))
            })
            .collect();
        let conditions = link["conditions"].as_array().cloned().unwrap_or_default();
        let weak = cx.weak_entity();
        let disabled = self.document_controls_disabled();
        let condition_button = |id: SharedString, icon, label, key: &str| {
            let weak = weak.clone();
            let spec = Spec::new(key, Target::Object, Kind::Bool, Value::Null);
            IconButton::new(id, icon, t.t(label))
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    weak.update(cx, |view, cx| view.patch_inspector(&spec, Value::Null, cx))
                        .ok();
                })
        };
        let add_button =
            |id| condition_button(id, "plus", "theme.visibility.addCondition", "visibilityAdd");
        let criterion = self.inspector_field(
            Spec::new(
                "visibilityCriterion",
                Target::Object,
                catalog::labeled(&[
                    ("all", "theme.visibility.all"),
                    ("any", "theme.visibility.any"),
                    ("none", "theme.visibility.none"),
                ]),
                link["criterion"].clone(),
            )
            .named("theme.visibility.showWhen"),
            window,
            cx,
        );
        body = body.child(
            div()
                .flex()
                .gap(theme.metrics.space_2xs)
                .child(div().flex_1().min_w_0().child(criterion))
                .when(conditions.is_empty(), |row| {
                    row.child(add_button("visibility-add".into()))
                }),
        );
        for (row, condition) in conditions.iter().enumerate() {
            let kind = object_fields::kind(condition);
            let available = |name: &str| match name {
                "timer" => !timers.is_empty(),
                "element" => !objects.is_empty(),
                "video-input" => !inputs.is_empty(),
                _ => true,
            };
            let kinds = KINDS
                .into_iter()
                .filter(|name| *name == kind || available(name))
                .map(|name| {
                    (
                        name.to_string(),
                        format!("i18n:theme.visibility.kind.{name}"),
                    )
                })
                .collect();
            let mut fields = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme.metrics.space_2xs)
                .child(
                    self.inspector_field(
                        Spec::new(
                            &format!("visibilityKind:{row}"),
                            Target::Object,
                            Kind::Choice(kinds),
                            json!(kind),
                        )
                        .named("theme.visibility.kind"),
                        window,
                        cx,
                    ),
                );
            // A reference that no longer resolves stays selectable under its stored name, as in the renderer.
            let reference = |key: &str, name: &str, known: &[(String, String)]| {
                let mut options = known.to_vec();
                let id = condition[key].as_str().unwrap_or("");
                if !options.iter().any(|(option, _)| option == id) {
                    options.insert(
                        0,
                        (
                            id.to_string(),
                            condition[name]
                                .as_str()
                                .filter(|n| !n.is_empty())
                                .unwrap_or(id)
                                .into(),
                        ),
                    );
                }
                Kind::Choice(options)
            };
            match kind {
                "timer" => {
                    fields = fields.child(
                        self.inspector_field(
                            Spec::new(
                                &format!("visibilityTimer:{row}"),
                                Target::Object,
                                reference("timerId", "timerName", &timers),
                                condition["timerId"].clone(),
                            )
                            .named("theme.linkedText.countdownTimer"),
                            window,
                            cx,
                        ),
                    );
                }
                "element" => {
                    fields = fields.child(
                        self.inspector_field(
                            Spec::new(
                                &format!("visibilityObject:{row}"),
                                Target::Object,
                                reference("objectId", "objectName", &objects),
                                condition["objectId"].clone(),
                            )
                            .named("theme.visibility.element"),
                            window,
                            cx,
                        ),
                    );
                }
                "video-input" => {
                    let id = condition["inputId"].as_str().unwrap_or("");
                    let mut options = inputs.clone();
                    if !options.iter().any(|(option, _)| option == id) {
                        options.insert(
                            0,
                            (
                                id.to_string(),
                                t.format(
                                    "theme.visibility.unmappedInput",
                                    &[("index", &condition["inputIndex"].to_string())],
                                ),
                            ),
                        );
                    }
                    fields = fields.child(
                        self.inspector_field(
                            Spec::new(
                                &format!("visibilityInput:{row}"),
                                Target::Object,
                                Kind::Choice(options),
                                json!(id),
                            )
                            .named("theme.visibility.videoInput"),
                            window,
                            cx,
                        ),
                    );
                }
                _ => {}
            }
            let criteria = object_fields::criteria(kind)
                .into_iter()
                .map(|criterion| {
                    (
                        criterion.to_string(),
                        format!("i18n:theme.visibility.{criterion}"),
                    )
                })
                .collect();
            fields = fields.child(
                self.inspector_field(
                    Spec::new(
                        &format!("visibilityCondition:{row}"),
                        Target::Object,
                        Kind::Choice(criteria),
                        condition["criterion"].clone(),
                    )
                    .named("theme.visibility.condition"),
                    window,
                    cx,
                ),
            );
            body = body.child(
                div()
                    .flex()
                    .items_start()
                    .gap(theme.metrics.space_2xs)
                    .child(fields)
                    .child(condition_button(
                        format!("visibility-remove-{row}").into(),
                        "minus",
                        "theme.visibility.removeCondition",
                        &format!("visibilityRemove:{row}"),
                    ))
                    .child(add_button(format!("visibility-add-{row}").into())),
            );
        }
        body.into_any_element()
    }
}
