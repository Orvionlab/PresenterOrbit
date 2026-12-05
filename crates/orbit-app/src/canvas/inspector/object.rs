use super::*;
use crate::canvas::geometry::Distribution;
use orbit_ui::controls::{
    AngleDial, Disclosure, RangeInput, SegmentedControl, SegmentedOption, SliderEvent,
};

pub(super) fn take(fields: &mut Vec<Spec>, key: &str) -> Option<Spec> {
    fields
        .iter()
        .position(|field| field.key == key)
        .map(|index| fields.remove(index))
}

fn group(tab: &str, key: &str) -> usize {
    if tab == "shape" {
        if key.starts_with("stroke") {
            1
        } else if key.starts_with("shadow") || key == "shapeShadowEnabled" {
            2
        } else if key.starts_with("feathering") || key == "shapeFeatheringEnabled" {
            3
        } else {
            0
        }
    } else {
        if key.starts_with("stroke") {
            3
        } else if key.starts_with("shadow") {
            4
        } else if key.starts_with("linesOnly") {
            5
        } else if key.starts_with("scroll") {
            6
        } else if key.starts_with("textList") {
            7
        } else if key.starts_with("linkedText")
            || key.starts_with("systemClock")
            || key.starts_with("videoCountdown")
            || key == "preserveNotesFormat"
        {
            8
        } else if key.starts_with("textGradient")
            || matches!(
                key,
                "textFillMode" | "textColor" | "backgroundBlurAmount" | "backgroundBlurSaturation"
            )
            || key.starts_with("mediaFill")
        {
            1
        } else if matches!(
            key,
            "fontFamily"
                | "fontSize"
                | "fontWeight"
                | "bold"
                | "italic"
                | "underline"
                | "strikethrough"
                | "capitalization"
        ) {
            0
        } else if matches!(
            key,
            "scaling"
                | "lineTransform"
                | "lineTransformDelimiter"
                | "textHorizontalAlign"
                | "textVerticalAlign"
        ) {
            2
        } else {
            9
        }
    }
}

impl SlideCanvas {
    fn change_star_points(&mut self, spec: &Spec, points: u64, cx: &mut Context<Self>) {
        let current = self
            .selected
            .and_then(|index| self.slide["layers"].get(index));
        if !self.document_controls_disabled()
            && orbit_host::native_compositor::STAR_POINTS.contains(&points)
            && current
                .and_then(catalog::star_points_field)
                .is_some_and(|field| field.value != points)
        {
            self.patch_inspector(spec, json!(points), cx);
        }
    }

    fn star_points_input(
        &mut self,
        id: &'static str,
        spec: &Spec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> NumberInput {
        let value = spec.value.to_string();
        let state = if let Some(state) = self.editor.inputs.get(id) {
            state.clone()
        } else {
            let state = input_state(value.clone(), window, cx);
            let scope = self.editor.scope.clone();
            let field = spec.clone();
            self.editor
                .subscriptions
                .push(cx.subscribe(&state, move |view, state, event, cx| {
                    if view.editor.scope == scope {
                        match event {
                            InputEvent::Change => {
                                if let Ok(points) = state.read(cx).value().parse() {
                                    view.change_star_points(&field, points, cx);
                                }
                            }
                            InputEvent::Blur => cx.notify(),
                            _ => {}
                        }
                    }
                }));
            self.editor.inputs.insert(id.into(), state.clone());
            state
        };
        let model_changed = window
            .use_keyed_state((id, state.entity_id()), cx, |_, _| Value::Null)
            .update(cx, |last, _| {
                let changed = *last != spec.value;
                *last = spec.value.clone();
                changed
            });
        let input = state.read(cx);
        if input.value().as_ref() != value
            && (model_changed || !input.focus_handle(cx).is_focused(window))
        {
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        let range = orbit_host::native_compositor::STAR_POINTS;
        let scope = self.editor.scope.clone();
        let weak = cx.weak_entity();
        let field = spec.clone();
        NumberInput::new(id, &state)
            .label(cx.global::<Translator>().t(&spec.label))
            .range(*range.start() as f64, *range.end() as f64)
            .stepper()
            .disabled(
                self.document_controls_disabled()
                    || self
                        .selected
                        .is_some_and(|index| self.slide["layers"][index]["locked"] == true),
            )
            .on_step(move |points, _, cx| {
                weak.update(cx, |view, cx| {
                    if view.editor.scope == scope {
                        view.change_star_points(&field, points as u64, cx);
                    }
                })
                .ok();
            })
    }

    pub(in crate::canvas) fn canvas_star_points(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.editor.pen_tool
            || self.has_multiple_layers_selected()
            || !matches!(self.gesture, Gesture::Idle)
        {
            return None;
        }
        let index = self.selected?;
        let layer = self.slide["layers"].get(index)?;
        if layer["hidden"] == true || layer["locked"] == true {
            return None;
        }
        let spec = catalog::star_points_field(layer)?;
        let range = orbit_host::native_compositor::STAR_POINTS;
        let value = spec.value.as_u64().filter(|value| range.contains(value))? as f32;
        let theme = *cx.theme();
        let bounds = self.shown_bounds(index);
        let top_left = self.view.to_view(Point::new(bounds.x, bounds.y));
        let bottom_right = self.view.to_view(Point::new(
            bounds.x + bounds.width,
            bounds.y + bounds.height,
        ));
        let viewport = self.view.viewport;
        let gap = theme.metrics.space_xs;
        let height = theme.metrics.control_height + theme.metrics.space_2xs;
        let width = (theme.metrics.control_height * 9.).min(px(viewport.x) - gap * 2.);
        if width < theme.metrics.control_height * 4.
            || px(viewport.y) < height + gap * 2.
            || bottom_right.x <= 0.
            || bottom_right.y <= 0.
            || top_left.x >= viewport.x
            || top_left.y >= viewport.y
        {
            return None;
        }
        let max_left = (px(viewport.x) - width - gap).max(gap);
        let left = (px((top_left.x + bottom_right.x) / 2.) - width / 2.).clamp(gap, max_left);
        let below = px(bottom_right.y) + gap;
        let top = if below + height + gap <= px(viewport.y) {
            below
        } else {
            (px(top_left.y) - height - gap).max(gap)
        };
        let slider_key = "canvas-star-points-slider";
        let slider = if let Some(state) = self.editor.ranges.get(slider_key) {
            state.clone()
        } else {
            let state = orbit_ui::controls::range_state(
                *range.start() as f32,
                *range.end() as f32,
                1.,
                value,
                cx,
            );
            let scope = self.editor.scope.clone();
            let field = spec.clone();
            self.editor.subscriptions.push(cx.subscribe(
                &state,
                move |view, _, event: &SliderEvent, cx| {
                    if view.editor.scope == scope {
                        if let SliderEvent::Change(value) = event {
                            view.change_star_points(&field, value.end() as u64, cx);
                        }
                    }
                },
            ));
            self.editor.ranges.insert(slider_key.into(), state.clone());
            state
        };
        if slider.read(cx).value().end() != value {
            slider.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        let label = cx.global::<Translator>().t(&spec.label);
        let number = self.star_points_input("canvas-star-points-number", &spec, window, cx);
        Some(
            div()
                .id("canvas-star-points")
                .debug_selector(|| "canvas-star-points".into())
                .occlude()
                .absolute()
                .left(left)
                .top(top)
                .w(width)
                .h(height)
                .flex()
                .items_center()
                .gap(theme.metrics.space_sm)
                .px(theme.metrics.space_sm)
                .rounded(theme.metrics.radius_sm)
                .border_1()
                .border_color(theme.colors.control_border)
                .bg(theme.colors.control_bg)
                .text_color(theme.colors.text)
                .text_size(theme.metrics.font_sm)
                .when(width >= theme.metrics.control_height * 6., |row| {
                    row.child(
                        div()
                            .max_w(theme.metrics.control_height * 3.)
                            .truncate()
                            .child(label.clone()),
                    )
                })
                .child(
                    div()
                        .debug_selector(|| slider_key.into())
                        .flex_1()
                        .min_w_0()
                        .child(
                            RangeInput::new(&slider)
                                .label(label)
                                .disabled(self.document_controls_disabled()),
                        ),
                )
                .child(
                    div()
                        .debug_selector(|| "canvas-star-points-number".into())
                        .flex_none()
                        .w(theme.metrics.control_height * 2.)
                        .child(number),
                )
                .into_any_element(),
        )
    }

    fn object_field(
        &mut self,
        field: Spec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = field.key.clone();
        let caption = match key.as_str() {
            "strokeWidth" => Some("theme.width"),
            "shadowBlur" => Some("theme.blur"),
            "shadowOpacity" => Some("theme.opacity"),
            "shadowAngle" | "fillAngle" | "textGradientAngle" => Some("theme.angle"),
            "shadowOffset" => Some("theme.offset"),
            "x" => Some("theme.gpui.x"),
            "y" => Some("theme.gpui.y"),
            "width" => Some("theme.width"),
            "height" => Some("theme.height"),
            "rotation" => Some("theme.rotation"),
            _ => None,
        }
        .map(|key| cx.global::<Translator>().t(key));
        let color = matches!(field.kind, Kind::Color);
        let dial = matches!(
            key.as_str(),
            "shadowAngle" | "fillAngle" | "textGradientAngle"
        )
        .then(|| self.object_angle_dial(&field, cx));
        let control = self.inspector_field(field, window, cx);
        div()
            .min_w_0()
            .debug_selector(move || format!("object-field-{key}"))
            .when(color, |row| row.flex().justify_end())
            .child(
                div()
                    .when(color, |control| control.w(cx.theme().metrics.space_lg * 3.))
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(cx.theme().metrics.space_2xs)
                    .child(
                        div()
                            .flex()
                            .gap(cx.theme().metrics.space_xs)
                            .children(dial)
                            .child(div().flex_1().min_w_0().child(control)),
                    )
                    .children(caption.map(|caption| {
                        div()
                            .text_center()
                            .min_w_0()
                            .truncate()
                            .text_size(cx.theme().metrics.font_xs)
                            .text_color(cx.theme().colors.text_muted)
                            .child(caption)
                    })),
            )
            .into_any_element()
    }

    fn text_settings_menu(
        &mut self,
        mut fields: Vec<Spec>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let open = self.editor.text_settings_scope.is_some();
        let trigger = IconButton::new(
            "object-text-settings",
            "settings",
            t.t("theme.text.settings"),
        )
        .variant(ButtonVariant::Secondary)
        .dropdown()
        .selected(open)
        .disabled(self.document_controls_disabled())
        .on_click(cx.listener(move |view, _, _, cx| {
            view.editor.text_settings_scope = (!open).then(|| view.editor.scope.clone());
            cx.notify();
        }));
        let weak = cx.weak_entity();
        let mut menu = Popover::new("object-text-settings-menu", trigger)
            .anchor(gpui::Anchor::TopRight)
            .on_dismiss(move |_, _, cx| {
                weak.update(cx, |view, cx| {
                    view.editor.text_settings_scope = None;
                    cx.notify();
                })
                .ok();
            });
        if open {
            let common = [
                "superscript",
                "letterSpacing",
                "textLineHeightMultiple",
                "textLineSpacing",
                "textParagraphSpacingBefore",
                "textParagraphSpacingAfter",
                "textMarginLeft",
                "textMarginTop",
                "textMarginBottom",
                "textMarginRight",
            ];
            fields.sort_by_key(|field| {
                common
                    .iter()
                    .position(|key| *key == field.key)
                    .unwrap_or(common.len())
            });
            let viewport = window.viewport_size();
            let margin = theme.metrics.space_lg;
            let width = (theme.metrics.control_height * 11.)
                .min((viewport.width - margin * 2.).max(theme.metrics.control_height));
            let height = (theme.metrics.control_height * 14.)
                .min((viewport.height - margin * 2.).max(theme.metrics.control_height));
            let mut panel = div()
                .id("object-text-settings-fields")
                .debug_selector(|| "object-text-settings-fields".into())
                .flex()
                .flex_col()
                .gap(theme.metrics.space_xs)
                .w(width)
                .max_h(height)
                .overflow_y_scroll()
                .p(theme.metrics.space_sm)
                .border_1()
                .border_color(theme.colors.border)
                .bg(theme.colors.popover_bg);
            for mut field in fields {
                if !self.show_object_field(&field) {
                    continue;
                }
                let key = field.key.clone();
                field.label = match key.as_str() {
                    "textLineHeightMultiple" => "theme.text.lineHeight".into(),
                    "textLineSpacing" => "theme.text.lineSpacing".into(),
                    "textMinimumLineHeight" => "theme.text.minimumLineHeight".into(),
                    "textMaximumLineHeight" => "theme.text.maximumLineHeight".into(),
                    _ => field.label,
                };
                panel = panel.child(
                    div()
                        .flex_none()
                        .debug_selector(move || format!("object-field-{key}"))
                        .child(self.inspector_field_with_label_width(
                            field,
                            Some(width * 0.56),
                            window,
                            cx,
                        )),
                );
            }
            menu = menu.content(panel.child(div().flex_none().child(self.editor_collections(
                "paragraph",
                window,
                cx,
            ))));
        }
        menu.into_any_element()
    }

    fn text_alignment(&mut self, field: Spec, cx: &mut Context<Self>) -> AnyElement {
        let Kind::Choice(options) = &field.kind else {
            return div().into_any_element();
        };
        let t = *cx.global::<Translator>();
        let disabled = self.document_controls_disabled()
            || self
                .selected
                .is_some_and(|index| self.slide["layers"][index]["locked"] == true);
        let options = options
            .iter()
            .filter_map(|(value, _)| {
                let (icon, label) = match value.as_str() {
                    "left" => ("align-left", "theme.text.alignLeft"),
                    "center" => ("align-center", "theme.text.alignCenter"),
                    "right" => ("align-right", "theme.text.alignRight"),
                    "justify" => ("align-justified", "theme.text.justify"),
                    "top" => ("text-align-top", "theme.gpui.align.top"),
                    "middle" => ("text-align-middle", "theme.gpui.align.middle"),
                    "bottom" => ("text-align-bottom", "theme.gpui.align.bottom"),
                    _ => return None,
                };
                let mut option = SegmentedOption::icon(value.clone(), icon, t.t(label));
                option.disabled = disabled;
                Some(option)
            })
            .collect();
        let value = field.value.as_str().unwrap_or("").to_string();
        let weak = cx.weak_entity();
        SegmentedControl::new(
            SharedString::from(format!("object-{}", field.key)),
            t.t(&field.label),
            options,
            value,
        )
        .filled()
        .on_change(move |value, _, cx| {
            let _ = weak.update(cx, |view, cx| {
                view.patch_inspector(&field, json!(value), cx)
            });
        })
        .into_any_element()
    }
    fn inspector_range(
        &mut self,
        spec: Spec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(value) = spec
            .value
            .as_f64()
            .filter(|value| value.is_finite() && (0. ..=100.).contains(value))
        else {
            let t = *cx.global::<Translator>();
            return orbit_ui::controls::OutputField::new(
                t.t(&spec.label),
                t.t("theme.gpui.invalidValue"),
            )
            .into_any_element();
        };
        let value = value as f32;
        let state = if let Some(state) = self.editor.ranges.get(&spec.key) {
            state.clone()
        } else {
            let state = orbit_ui::controls::range_state(0., 100., 1., value, cx);
            let field = spec.clone();
            let scope = self.editor.scope.clone();
            self.editor.subscriptions.push(cx.subscribe(
                &state,
                move |view, state, event: &SliderEvent, cx| {
                    if view.editor.scope == scope && matches!(event, SliderEvent::Change(_)) {
                        view.patch_inspector(&field, json!(state.read(cx).value().end()), cx);
                    }
                },
            ));
            self.editor.ranges.insert(spec.key.clone(), state.clone());
            state
        };
        if (state.read(cx).value().end() - value).abs() > 0.01 {
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        let label = cx.global::<Translator>().t(&spec.label);
        let key = spec.key.clone();
        let slider = RangeInput::new(&state)
            .disabled(self.document_controls_disabled())
            .label(label.clone());
        if key != "opacity" {
            return div()
                .min_w_0()
                .debug_selector(move || format!("object-{key}-control"))
                .child(slider)
                .into_any_element();
        }
        div()
            .debug_selector(|| "object-opacity-control".into())
            .border_t_1()
            .border_color(cx.theme().colors.border)
            .pt(cx.theme().metrics.space_sm)
            .pb(cx.theme().metrics.space_xs)
            .child(
                Field::new(
                    label,
                    div()
                        .flex()
                        .items_center()
                        .gap(cx.theme().metrics.space_xs)
                        .child(div().flex_1().min_w_0().child(slider))
                        .child(
                            div()
                                .flex_none()
                                .w(cx.theme().metrics.space_lg * 2.)
                                .text_right()
                                .text_size(cx.theme().metrics.font_sm)
                                .child(format!("{value:.0}%")),
                        ),
                )
                .inline()
                .label_width(cx.theme().metrics.space_lg * 4.),
            )
            .into_any_element()
    }

    fn inspector_pair(
        &mut self,
        fields: &mut Vec<Spec>,
        keys: [&str; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut row = div()
            .grid()
            .grid_cols(2)
            .gap(cx.theme().metrics.space_xs)
            .min_w_0();
        for key in keys {
            if let Some(field) = take(fields, key) {
                row = row.child(div().min_w_0().child(self.object_field(field, window, cx)));
            }
        }
        row.into_any_element()
    }

    fn object_alignment(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let group = || {
            div()
                .flex()
                .flex_none()
                .rounded(theme.metrics.radius_sm)
                .bg(theme.colors.control_bg)
        };
        let alignment_group = |axes: [(&'static str, &'static str); 3]| {
            group().children(axes.map(|(axis, icon)| {
                IconButton::new(
                    SharedString::from(format!("object-align-{axis}")),
                    icon,
                    t.t(&format!("theme.gpui.align.{axis}")),
                )
                .disabled(
                    self.saving
                        || self
                            .selected
                            .is_some_and(|index| self.slide["layers"][index]["locked"] == true),
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    let Some(index) = view.selected else {
                        return;
                    };
                    let mut bounds =
                        geometry::layer_bounds(&view.slide["layers"][index], view.view.slide);
                    match axis {
                        "left" => bounds.x = 0.,
                        "center" => bounds.x = (view.view.slide.x - bounds.width) / 2.,
                        "right" => bounds.x = view.view.slide.x - bounds.width,
                        "top" => bounds.y = 0.,
                        "middle" => bounds.y = (view.view.slide.y - bounds.height) / 2.,
                        _ => bounds.y = view.view.slide.y - bounds.height,
                    }
                    let mut slide = (*view.slide).clone();
                    slide["layers"][index] =
                        geometry::patch_bounds(&slide["layers"][index], view.view.slide, bounds);
                    view.editor.scope.clear();
                    view.save_object_edit(slide, cx);
                }))
            }))
        };
        let can_distribute = self.can_distribute_objects();
        let distribution = group().children(
            [
                (
                    Distribution::Horizontal,
                    "distribute-horizontal",
                    "canvas.distributeHorizontal",
                ),
                (
                    Distribution::Vertical,
                    "distribute-vertical",
                    "canvas.distributeVertical",
                ),
                (
                    Distribution::Diagonal,
                    "distribute-diagonal",
                    "canvas.distributeDiagonal",
                ),
            ]
            .map(|(mode, icon, key)| {
                IconButton::new(icon, icon, t.t(key))
                    .disabled(!can_distribute)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.distribute_objects(mode, cx);
                    }))
            }),
        );
        div()
            .flex()
            .flex_wrap()
            .gap(theme.metrics.space_xs)
            .child(alignment_group([
                ("left", "align-left"),
                ("center", "align-center"),
                ("right", "align-right"),
            ]))
            .child(alignment_group([
                ("top", "layout-align-top"),
                ("middle", "layout-align-middle"),
                ("bottom", "layout-align-bottom"),
            ]))
            .child(distribution)
            .into_any_element()
    }

    fn object_transform(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(index) = self.selected else {
            return div().into_any_element();
        };
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let layer = &self.slide["layers"][index];
        let disabled = self.document_controls_disabled() || layer["locked"] == true;
        let angle = layer["rotation"].as_f64().unwrap_or(0.).rem_euclid(360.);
        let mut buttons = div().flex().gap(theme.metrics.space_2xs);
        for (key, icon, label) in [
            ("flipX", "flip-horizontal", "theme.align.flipHorizontal"),
            ("flipY", "flip-vertical", "theme.align.flipVertical"),
        ] {
            let selected = layer[key] == true;
            let spec = Spec::new(key, Target::Layer, Kind::Bool, json!(selected));
            buttons = buttons.child(
                IconButton::new(
                    SharedString::from(format!("object-{key}")),
                    icon,
                    t.t(label),
                )
                .variant(ButtonVariant::Secondary)
                .selected(selected)
                .disabled(disabled)
                .on_click(cx.listener(move |view, _, _, cx| {
                    let value = view
                        .selected
                        .is_some_and(|i| view.slide["layers"][i][key] == true);
                    view.patch_inspector(&spec, json!(!value), cx);
                })),
            );
        }
        let rotation = Spec::new(
            "rotation",
            Target::Layer,
            Kind::Number(0., 360.),
            editing::numeric(angle),
        )
        .named("theme.rotation");
        let field = self.object_field(rotation.clone(), window, cx);
        let dial = self.object_angle_dial(&rotation, cx);
        self.geometry_row(
            t.t("theme.transform"),
            div()
                .flex()
                .min_w_0()
                .justify_end()
                .gap(theme.metrics.space_xs)
                .child(buttons)
                .child(dial)
                .child(div().w(theme.metrics.space_lg * 5.).min_w_0().child(field)),
            cx,
        )
    }

    fn geometry_row(&self, label: String, control: impl IntoElement, cx: &gpui::App) -> AnyElement {
        let theme = cx.theme();
        div()
            .flex()
            .gap(theme.metrics.space_sm)
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(theme.metrics.control_height_compact)
                    .w(theme.metrics.space_lg * 6.)
                    .flex_none()
                    .text_size(theme.metrics.font_md)
                    .child(label),
            )
            .child(div().flex_1().min_w_0().child(control))
            .into_any_element()
    }

    fn gradient_swap(&self, start: &Spec, end: &Spec, cx: &mut Context<Self>) -> IconButton {
        let start = start.clone();
        let end = end.clone();
        IconButton::new(
            "object-swap-gradient",
            "arrows-exchange",
            cx.global::<Translator>().t("theme.text.swapGradient"),
        )
        .disabled(self.document_controls_disabled())
        .on_click(cx.listener(move |view, _, _, cx| {
            let swap = |slide: &Value, field: &Spec, value: &Value| {
                if field.target == Target::Text {
                    editing::patch_text(
                        slide,
                        view.selected,
                        &field.key,
                        value.clone(),
                        view.editor.paragraph,
                    )
                } else {
                    let index = view.selected.ok_or("Select an object.")?;
                    editing::patch_shape(slide, index, &field.key, value.clone())
                }
            };
            match swap(&view.slide, &start, &end.value)
                .and_then(|slide| swap(&slide, &end, &start.value))
            {
                Ok(slide) => view.draft(slide, cx),
                Err(error) => {
                    view.status = error;
                    cx.notify();
                }
            }
        }))
    }

    fn object_angle_dial(&self, field: &Spec, cx: &mut Context<Self>) -> AngleDial {
        let label = cx.global::<Translator>().t(&field.label);
        let angle = field.value.as_f64().unwrap_or_default();
        let disabled = self.document_controls_disabled()
            || self
                .selected
                .is_some_and(|i| self.slide["layers"][i]["locked"] == true);
        let id = SharedString::from(format!("object-{}-dial", field.key));
        let field = field.clone();
        let scope = self.editor.scope.clone();
        AngleDial::new(id, label, angle)
            .disabled(disabled)
            .on_change(cx.listener(move |view, angle: &f64, window, cx| {
                if view.editor.scope != scope {
                    return;
                }
                if let Some(input) = view.editor.inputs.get(&field.key) {
                    input.update(cx, |input, cx| {
                        input.set_value(angle.to_string(), window, cx)
                    });
                }
                view.patch_inspector(&field, editing::numeric(*angle), cx);
            }))
    }

    pub(super) fn object_inspector(
        &mut self,
        mut specs: Vec<Spec>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let t = *cx.global::<Translator>();
        let tab = self.editor.tab.clone();
        let mut body = div()
            .id("object-inspector-fields")
            .debug_selector(|| "object-inspector-fields".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.editor.inspector_scroll)
            .flex()
            .flex_col()
            .gap(theme.metrics.space_xs)
            .p(theme.metrics.space_sm)
            .pr(theme.metrics.space_lg);
        if tab == "shape" {
            body = body.child(
                div()
                    .border_b_1()
                    .border_color(theme.colors.border)
                    .pb(theme.metrics.space_sm)
                    .mb(theme.metrics.space_xs)
                    .child(self.object_alignment(cx)),
            );
            for (label, keys) in [
                ("theme.position", ["x", "y"]),
                ("theme.size", ["width", "height"]),
            ] {
                let pair = self.inspector_pair(&mut specs, keys, window, cx);
                body = body.child(
                    self.geometry_row(
                        t.t(label),
                        div().flex().justify_end().child(
                            div()
                                .w(theme.metrics.space_lg * 10. + theme.metrics.space_xs)
                                .min_w_0()
                                .child(pair),
                        ),
                        cx,
                    ),
                );
            }
            body = body.child(self.object_transform(window, cx));
            if let Some(points) = take(&mut specs, "starPoints") {
                let label = t.t(&points.label);
                let number = self.star_points_input("theme-field-starPoints", &points, window, cx);
                body = body.child(
                    div()
                        .debug_selector(|| "object-field-starPoints".into())
                        .child(
                            Field::new(label, number)
                                .inline()
                                .label_width(theme.metrics.space_lg * 4.),
                        ),
                );
            }
            if let Some(opacity) = take(&mut specs, "opacity") {
                body = body.child(self.inspector_range(opacity, window, cx));
            }
        }
        if tab == "text" {
            let mut styles = div().flex().gap(theme.metrics.space_xs);
            for (action, key) in [
                ("style-copy", "theme.inspector.copyStyle"),
                ("style-paste", "theme.inspector.pasteStyle"),
            ] {
                styles = styles.child(
                    ActionButton::new(action, t.t(key))
                        .compact()
                        .disabled(
                            self.saving
                                || action == "style-paste" && self.editor.style_clipboard.is_none(),
                        )
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.editor_action(action, window, cx)
                        })),
                );
            }
            body = body.child(styles);
        }
        if tab == "build" {
            for (prefix, label) in [
                ("build", "build.enabled"),
                ("buildOut", "build.out.enabled"),
            ] {
                let enabled = take(&mut specs, &format!("{prefix}Enabled"));
                let active = enabled.as_ref().is_some_and(|field| field.value == true);
                let mut section = div()
                    .flex()
                    .flex_col()
                    .gap(theme.metrics.space_xs)
                    .py(theme.metrics.space_xs)
                    .border_b_1()
                    .border_color(theme.colors.border);
                if active {
                    if let Some(field) = enabled {
                        section = section.child(self.object_field(field, window, cx));
                    }
                } else if let Some(field) = enabled {
                    section = section.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(t.t(label))
                            .child(
                                ActionButton::new(
                                    SharedString::from(format!("{prefix}-add")),
                                    t.t("theme.inspector.addBuild"),
                                )
                                .compact()
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.patch_inspector(&field, json!(true), cx)
                                    },
                                )),
                            ),
                    );
                }
                let mut rest = Vec::new();
                for field in specs {
                    if field.key.starts_with(prefix)
                        && (prefix == "buildOut" || !field.key.starts_with("buildOut"))
                    {
                        section = section.child(self.object_field(field, window, cx));
                    } else {
                        rest.push(field);
                    }
                }
                specs = rest;
                body = body.child(section);
            }
            for field in specs {
                body = body.child(self.object_field(field, window, cx));
            }
            body = body
                .child(self.build_order(cx))
                .child(self.editor_collections("build", window, cx));
            return body.into_any_element();
        }
        let sections: &[(&str, Option<&str>)] = if tab == "shape" {
            &[
                ("theme.fill", Some("fillEnabled")),
                ("theme.stroke", Some("strokeEnabled")),
                ("theme.shadow", Some("shapeShadowEnabled")),
                ("theme.feathering", Some("shapeFeatheringEnabled")),
            ]
        } else {
            &[
                ("theme.text.font", None),
                ("theme.color", None),
                ("theme.text.scaling", None),
                ("theme.stroke", Some("strokeEnabled")),
                ("theme.shadow", Some("shadowEnabled")),
                ("theme.text.linesOnly", Some("linesOnlyEnabled")),
                ("theme.text.scrolling", Some("scrollingEnabled")),
                ("theme.text.listStyle", None),
                ("theme.text.linkedText", Some("linkedTextEnabled")),
                ("theme.text.paragraphScope", None),
            ]
        };
        for (number, (label, toggle)) in sections.iter().enumerate() {
            if tab == "text" && number == 9 {
                continue;
            }
            let mut fields: Vec<_> = specs
                .iter()
                .filter(|field| group(&tab, &field.key) == number)
                .cloned()
                .collect();
            if fields.is_empty() {
                continue;
            }
            let mut section = div()
                .flex()
                .flex_col()
                .gap(theme.metrics.space_xs)
                .py(theme.metrics.space_xs)
                .border_t_1()
                .border_color(theme.colors.border);
            let enabled = if tab == "text" && number == 7 {
                let field = fields
                    .iter()
                    .find(|field| field.key == "textListStyle")
                    .cloned();
                if let Some(field) = field {
                    let enabled = field
                        .value
                        .as_str()
                        .is_some_and(|style| style != "none" && !style.is_empty());
                    let weak = cx.weak_entity();
                    section = section.child(
                        CheckboxField::new("object-list-enabled", t.t(label), enabled).on_change(
                            move |enabled, _, cx| {
                                let _ = weak.update(cx, |view, cx| {
                                    view.patch_inspector(
                                        &field,
                                        json!(if enabled { "disc" } else { "none" }),
                                        cx,
                                    )
                                });
                            },
                        ),
                    );
                    enabled
                } else {
                    false
                }
            } else if let Some(key) = toggle {
                if let Some(mut field) = take(&mut fields, key) {
                    let enabled = field.value == true;
                    field.label = (*label).into();
                    let toggle = self.object_field(field, window, cx);
                    if tab == "shape" && number == 0 && enabled {
                        let mut header = div()
                            .flex()
                            .items_center()
                            .gap(theme.metrics.space_sm)
                            .child(div().flex_none().child(toggle));
                        if let Some(fill_type) = take(&mut fields, "fillType") {
                            header = header.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.fill_menu(fill_type, cx)),
                            );
                        }
                        section = section.child(header);
                    } else if tab == "shape" && number == 3 && enabled {
                        let mut header = div()
                            .flex()
                            .items_center()
                            .gap(theme.metrics.space_sm)
                            .child(div().flex_none().child(toggle));
                        if let Some(mut amount) = take(&mut fields, "featheringAmount") {
                            amount.label = "theme.feathering".into();
                            header = header.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.inspector_range(amount, window, cx)),
                            );
                        }
                        let _ = take(&mut fields, "featheringStyle");
                        section = section.child(header);
                    } else {
                        section = section.child(toggle);
                    }
                    enabled
                } else {
                    false
                }
            } else {
                true
            };
            if enabled {
                if tab == "text" && number == 0 {
                    if let Some(font) = take(&mut fields, "fontFamily") {
                        section = section.child(self.object_field(font, window, cx));
                    }
                    let mut font_style = div().flex().gap(theme.metrics.space_xs).min_w_0();
                    if let Some(weight) = take(&mut fields, "fontWeight") {
                        font_style = font_style.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.object_field(weight, window, cx)),
                        );
                    }
                    if let Some(size) = take(&mut fields, "fontSize") {
                        font_style = font_style.child(
                            div()
                                .flex_none()
                                .w(theme.metrics.control_height * 2.5)
                                .child(self.object_field(size, window, cx)),
                        );
                    }
                    section = section.child(font_style);
                    let mut formats = div().flex().gap(theme.metrics.space_2xs);
                    for key in ["bold", "italic", "underline", "strikethrough"] {
                        if let Some(field) = take(&mut fields, key) {
                            let active = field.value == true;
                            formats = formats.child(
                                IconButton::new(
                                    SharedString::from(format!("object-format-{key}")),
                                    key,
                                    t.t(&field.label),
                                )
                                .variant(ButtonVariant::Secondary)
                                .selected(active)
                                .disabled(self.saving)
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.patch_inspector(&field, json!(!active), cx)
                                    },
                                )),
                            );
                        }
                    }
                    let advanced = specs
                        .iter()
                        .filter(|field| group(&tab, &field.key) == 9)
                        .cloned()
                        .collect();
                    section = section.child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .gap(theme.metrics.space_xs)
                            .child(formats)
                            .child(self.text_settings_menu(advanced, window, cx)),
                    );
                }
                if tab == "text" && number == 1 {
                    if let Some(mode) = take(&mut fields, "textFillMode") {
                        let color = take(&mut fields, "textColor")
                            .filter(|field| self.show_object_field(field));
                        section = section.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(theme.metrics.space_sm)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .max_w(theme.metrics.control_height * 6.)
                                        .child(self.object_field(mode, window, cx)),
                                )
                                .children(color.map(|field| {
                                    div()
                                        .flex_none()
                                        .child(self.object_field(field, window, cx))
                                })),
                        );
                    }
                }
                let gradient = match (tab.as_str(), number) {
                    ("shape", 0) => Some(["fillStartColor", "fillEndColor", "fillAngle"]),
                    ("text", 1) => {
                        Some(["textGradientStart", "textGradientEnd", "textGradientAngle"])
                    }
                    _ => None,
                };
                if let Some([start, end, angle]) = gradient {
                    if let (Some(start), Some(end), Some(angle)) = (
                        take(&mut fields, start).filter(|field| self.show_object_field(field)),
                        take(&mut fields, end),
                        take(&mut fields, angle),
                    ) {
                        let swap = self.gradient_swap(&start, &end, cx);
                        section = section
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(theme.metrics.space_xs)
                                    .items_center()
                                    .child(self.object_field(start, window, cx))
                                    .child(swap)
                                    .child(self.object_field(end, window, cx)),
                            )
                            .child(
                                div().flex().justify_end().child(
                                    div()
                                        .w(theme.metrics.space_lg * 6.)
                                        .min_w_0()
                                        .child(self.object_field(angle, window, cx)),
                                ),
                            );
                    }
                }
                let compact_rows: &[&[&str]] =
                    if tab == "shape" && number == 1 || tab == "text" && number == 3 {
                        &[&["strokeStyle", "strokeWidth", "strokeColor"]]
                    } else if tab == "shape" && number == 2 || tab == "text" && number == 4 {
                        &[
                            &["shadowBlur", "shadowOpacity", "shadowColor"],
                            &["shadowAngle", "shadowOffset"],
                        ]
                    } else {
                        &[]
                    };
                for keys in compact_rows {
                    let mut row = div()
                        .flex()
                        .items_start()
                        .justify_end()
                        .gap(theme.metrics.space_sm);
                    for key in *keys {
                        if let Some(field) = take(&mut fields, key) {
                            let color = matches!(field.kind, Kind::Color);
                            row = row.child(
                                div()
                                    .min_w_0()
                                    .when(color, |field| field.flex_none())
                                    .when(!color, |field| {
                                        field.flex_none().w(theme.metrics.space_lg
                                            * if *key == "shadowAngle" { 6. } else { 4. })
                                    })
                                    .child(self.object_field(field, window, cx)),
                            );
                        }
                    }
                    section = section.child(row);
                }
                let fill_media =
                    if (tab == "shape" && number == 0) || (tab == "text" && number == 1) {
                        self.fill_media_controls(&mut fields, window, cx)
                    } else {
                        None
                    };
                for field in fields {
                    if self.show_object_field(&field) {
                        section = section.child(
                            if matches!(
                                field.key.as_str(),
                                "textHorizontalAlign" | "textVerticalAlign"
                            ) {
                                self.text_alignment(field, cx)
                            } else {
                                self.object_field(field, window, cx)
                            },
                        );
                    }
                }
                section = section.children(fill_media);
                if tab == "text" && number == 8 {
                    section = section.child(self.editor_collections("linked", window, cx));
                }
            }
            body = body.child(section);
        }
        if tab == "shape" {
            if let Some(index) = self.selected {
                body = body.child(self.visibility_controls(index, window, cx));
                if self.slide["layers"][index]["pathPoints"]
                    .as_array()
                    .is_some_and(|points| !points.is_empty())
                {
                    let extra = self.editor_collections("path", window, cx);
                    let key = "inspector-shape-path";
                    let open = self.editor.open_sections.get(key).copied().unwrap_or(false);
                    let weak = cx.weak_entity();
                    body = body.child(
                        Disclosure::new(key, t.t("theme.path.points"), open)
                            .child(extra)
                            .on_toggle(move |open, _, cx| {
                                let _ = weak.update(cx, |view, cx| {
                                    view.editor.open_sections.insert(key.into(), open);
                                    cx.notify();
                                });
                            }),
                    );
                }
            }
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(body)
            .child(orbit_ui::controls::Scrollbar::vertical(
                "editor-inspector-scroll",
                &self.editor.inspector_scroll,
            ))
            .into_any_element()
    }

    pub(super) fn show_object_field(&self, field: &Spec) -> bool {
        let Some(index) = self.selected else {
            return true;
        };
        let layer = &self.slide["layers"][index];
        let style = editing::style(&self.slide, Some(layer));
        match field.key.as_str() {
            "fillColor" => layer["fillType"]
                .as_str()
                .is_none_or(|kind| kind == "color"),
            "fillStartColor" | "fillEndColor" | "fillAngle" => layer["fillType"] == "gradient",
            "backgroundBlurAmount" | "backgroundBlurSaturation" => {
                if self.editor.tab == "text" {
                    style["textFillMode"] == "Background Blur"
                } else {
                    layer["fillType"] == "background-effect"
                        && layer["backgroundEffect"] != "invert"
                }
            }
            key if key.starts_with("capture") => layer["fillType"] == "capture-status-color",
            "textColor" => style["textFillMode"]
                .as_str()
                .is_none_or(|kind| kind == "Text Color"),
            key if key.starts_with("textGradient") => style["textFillMode"] == "Text Gradient",
            "webUrl" => layer["fillType"] == "web" || layer["type"] == "Web",
            "dataFillSource" => matches!(
                layer["fillType"].as_str(),
                Some("slide-object" | "group-color" | "label-color" | "chord-chart")
            ),
            key if key.starts_with("media") && !key.starts_with("mediaFill") => {
                layer["fillType"] == "media"
                    && (!matches!(
                        key,
                        "mediaCropTop" | "mediaCropRight" | "mediaCropBottom" | "mediaCropLeft"
                    ) || layer["mediaCrop"] == true)
            }
            _ => true,
        }
    }

    fn build_order(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let mut entries = Vec::new();
        for (index, layer) in self.slide["layers"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            for (key, label) in [
                ("build", "build.enabled"),
                ("buildOut", "build.out.enabled"),
            ] {
                if let Some(step) = layer[key]["step"].as_u64() {
                    entries.push((
                        step,
                        index,
                        label,
                        layer["name"].as_str().unwrap_or("").to_string(),
                    ));
                }
            }
        }
        entries.sort_by_key(|(step, index, _, _)| (*step, *index));
        let mut body = div()
            .flex()
            .flex_col()
            .min_h(cx.theme().metrics.row_height * 4.)
            .child(PanelHeader::new(t.t("theme.inspector.buildOrder")));
        for (step, index, label, name) in entries {
            body = body.child(
                list_row(
                    SharedString::from(format!("build-order-{index}-{label}")),
                    self.selected == Some(index),
                    cx,
                )
                .child(format!("{step}. {name} · {}", t.t(label)))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.select_only(Some(index));
                    view.editor.scope.clear();
                    cx.notify();
                })),
            );
        }
        body.into_any_element()
    }
}
