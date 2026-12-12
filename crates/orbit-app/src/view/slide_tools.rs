use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use gpui::{
    canvas, div, prelude::*, AnyElement, App, Context, Entity, FocusHandle, Subscription, Task,
    Window,
};
use orbit_ui::controls::{
    input_state, AngleDial, ColorPicker, Field, InputEvent, InputState, NumberInput, Popover,
    SegmentedControl, SegmentedOption, Select, SelectOption, ToolButton,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Map, Value};

use crate::canvas::{catalog, editing};
use crate::collections::selection::{selected_library_ids, selected_playlist_ids};
use crate::cues::{self, CueView};
use crate::state::{runtime::Runtime, slices::Content};
use crate::theme_picker::ThemePicker;

const GROUPS: [&[&[&str]]; 4] = [
    &[
        &["fontFamily"],
        &["fontWeight", "textColor"],
        &["capitalization", "fontSize"],
    ],
    &[&["textHorizontalAlign"], &["textVerticalAlign"]],
    &[&["strokeEnabled"], &["strokeWidth", "strokeColor"]],
    &[
        &["shadowEnabled"],
        &["shadowBlur", "shadowOpacity", "shadowColor"],
        &["shadowAngle", "shadowOffset"],
    ],
];

#[derive(Clone)]
struct Selection {
    load: u64,
    presentations: BTreeSet<String>,
    ids: Option<std::collections::HashSet<String>>,
}

impl Selection {
    fn new(runtime: &Runtime, cues: &CueView, cx: &App) -> Self {
        let content = runtime.content.read(cx);
        let ui = runtime.ui.read(cx);
        let presentations = if let Some(id) = cues.toolbar_presentation() {
            BTreeSet::from([id.to_owned()])
        } else if !ui.selected_documents.is_empty() {
            let playlist = content.playlist(&ui.selected_playlist_id);
            let documents = ui.selected_documents.iter().filter_map(|row| {
                if let Some(playlist) = playlist {
                    playlist
                        .entries
                        .iter()
                        .find(|entry| entry.id == row.item_id || entry.item_id == row.item_id)?
                        .linked_document()
                } else {
                    Some(row.item_id.as_str())
                }
            });
            documents
                .filter(|id| *id == ui.selected_library_item_id)
                .map(str::to_owned)
                .collect()
        } else if !ui.selected_playlist_id.is_empty() {
            let mut selected: BTreeSet<_> =
                selected_playlist_ids(content, ui).into_iter().collect();
            if selected.is_empty() {
                selected.insert(ui.selected_playlist_id.clone());
            }
            loop {
                let descendants: Vec<_> = content
                    .playlists
                    .iter()
                    .filter(|playlist| {
                        selected.contains(&playlist.parent_id) && !selected.contains(&playlist.id)
                    })
                    .map(|playlist| playlist.id.clone())
                    .collect();
                if descendants.is_empty() {
                    break;
                }
                selected.extend(descendants);
            }
            content
                .playlists
                .iter()
                .filter(|playlist| selected.contains(&playlist.id))
                .flat_map(|playlist| &playlist.entries)
                .filter_map(|entry| entry.linked_document())
                .map(str::to_owned)
                .collect()
        } else {
            let mut selected = selected_library_ids(content, ui);
            if selected.is_empty() {
                selected.push(ui.selected_library_id.clone());
            }
            selected
                .iter()
                .filter_map(|id| content.library(id))
                .flat_map(|library| library.item_ids.iter().cloned())
                .collect()
        };
        Self {
            load: content.load_generation,
            presentations,
            ids: None,
        }
    }

    fn includes(&self, slide: &Value) -> bool {
        self.ids
            .as_ref()
            .is_none_or(|ids| slide["id"].as_str().is_some_and(|id| ids.contains(id)))
    }

    fn in_presentation<'a>(content: &'a Content, id: &str) -> impl Iterator<Item = &'a Value> {
        content
            .items
            .get(id)
            .and_then(|item| item.value["slides"].as_array())
            .into_iter()
            .flatten()
    }

    fn slides<'a>(&'a self, content: &'a Content) -> impl Iterator<Item = &'a Value> {
        self.presentations
            .iter()
            .flat_map(|id| Self::in_presentation(content, id))
            .filter(|s| self.includes(s))
    }

    fn apply_theme(&self, runtime: &Runtime, assignment: &str, cx: &mut App) {
        if self.load != runtime.content.read(cx).load_generation {
            return;
        }
        for id in &self.presentations {
            let slides: Vec<_> = Self::in_presentation(runtime.content.read(cx), id)
                .filter(|s| self.includes(s))
                .filter_map(|slide| slide["id"].as_str().map(str::to_owned))
                .collect();
            if !slides.is_empty() {
                cues::actions::preview_context_edit(
                    runtime,
                    id,
                    json!({"type":"setSlidesTheme","slideIds":slides,"assignment":assignment}),
                    cx,
                )
                .detach();
            }
        }
    }
}

struct TextPanel {
    selection: Selection,
    fields: HashMap<String, catalog::Kind>,
    inputs: HashMap<String, Entity<InputState>>,
    values: Map<String, Value>,
    invalid: bool,
    _subscriptions: Vec<Subscription>,
}

impl TextPanel {
    fn new(selection: Selection, window: &mut Window, cx: &mut Context<SlideTools>) -> Self {
        let fields: HashMap<_, _> = catalog::text_fields()
            .into_iter()
            .filter(|(key, _)| {
                GROUPS
                    .iter()
                    .flat_map(|group| *group)
                    .any(|row| row.contains(&key.as_str()))
            })
            .collect();
        let mut subscriptions = Vec::new();
        let inputs = fields
            .iter()
            .filter_map(|(key, kind)| {
                if !matches!(kind, catalog::Kind::Number(..)) {
                    return None;
                }
                let input = input_state("", window, cx);
                subscriptions.push(cx.subscribe(&input, |tools, _, event, cx| match event {
                    InputEvent::Change => tools.schedule_numbers(cx),
                    InputEvent::Blur | InputEvent::PressEnter { .. } => tools.commit_numbers(cx),
                    _ => {}
                }));
                Some((key.clone(), input))
            })
            .collect();
        Self {
            selection,
            fields,
            inputs,
            values: Map::new(),
            invalid: false,
            _subscriptions: subscriptions,
        }
    }

    fn number_changes(&mut self, cx: &App) -> Map<String, Value> {
        self.invalid = false;
        let mut changes = Map::new();
        for (key, input) in &self.inputs {
            let value = input.read(cx).value();
            let text = value.trim();
            if text.is_empty() {
                continue;
            }
            let catalog::Kind::Number(min, max) = &self.fields[key] else {
                continue;
            };
            let Some(number) = text
                .parse::<f64>()
                .ok()
                .filter(|n| (*min..=*max).contains(n))
            else {
                self.invalid = true;
                continue;
            };
            let value = editing::numeric(number);
            if self.values.get(key) != Some(&value) {
                changes.insert(key.clone(), value);
            }
        }
        self.values.extend(changes.clone());
        changes
    }
}

pub(super) struct SlideTools {
    runtime: Runtime,
    cues: Entity<CueView>,
    theme: Entity<ThemePicker>,
    text: Option<TextPanel>,
    number_commit: Option<Task<()>>,
    fonts: Option<Vec<String>>,
    focus: FocusHandle,
    disabled: bool,
    editing: bool,
    editor: Entity<crate::canvas::SlideCanvas>,
    _subscriptions: Vec<Subscription>,
}

impl SlideTools {
    pub(super) fn install(
        runtime: &Runtime,
        cues: &Entity<CueView>,
        editor: &Entity<crate::canvas::SlideCanvas>,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx: &mut Context<Self>| {
            let theme =
                cx.new(|cx| ThemePicker::new(runtime.clone(), "toolbar-theme", cx).toolbar());
            Self {
                runtime: runtime.clone(),
                cues: cues.clone(),
                text: None,
                number_commit: None,
                fonts: None,
                focus: cx.focus_handle(),
                disabled: false,
                editing: false,
                editor: editor.clone(),
                _subscriptions: vec![
                    cx.observe(editor, |tools, _, cx| {
                        if tools.editing {
                            cx.notify()
                        }
                    }),
                    cx.observe(cues, |_, _, cx| cx.notify()),
                    cx.observe(&runtime.ui, |_, _, cx| cx.notify()),
                    cx.observe(&runtime.content, |_, _, cx| cx.notify()),
                    cx.observe(&theme, |tools, _, cx| tools.update_exclusion(cx)),
                ],
                theme,
            }
        })
    }

    fn selection(&self, cx: &App) -> Selection {
        if self.editing {
            let (item, ids) = self.editor.read(cx).toolbar_slides();
            Selection {
                load: self.runtime.content.read(cx).load_generation,
                presentations: BTreeSet::from([item]),
                ids: Some(ids),
            }
        } else {
            Selection::new(&self.runtime, self.cues.read(cx), cx)
        }
    }
    pub(super) fn set_mode(&mut self, disabled: bool, editing: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled || self.editing != editing {
            self.close_text(cx);
            self.editing = editing;
            self.disabled = disabled;
            cx.notify();
        }
    }

    fn update_exclusion(&self, cx: &App) {
        self.cues
            .read(cx)
            .selection_tool_open
            .set(self.text.is_some() || self.theme.read(cx).is_open());
    }

    fn load_fonts(&mut self, cx: &mut Context<Self>) {
        if self.fonts.is_some() {
            return;
        }
        self.fonts = Some(Vec::new());
        let host = self.runtime.host.clone();
        cx.spawn(async move |tools, cx| {
            let result = cx
                .background_spawn(async move { host.invoke("listInstalledFonts", Vec::new()) })
                .await;
            let _ = tools.update(cx, |tools, cx| match result {
                Ok(fonts) => {
                    tools.fonts = fonts.as_array().map(|fonts| {
                        fonts
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    });
                    cx.notify();
                }
                Err(error) => {
                    tools.fonts = None;
                    cues::actions::error(&tools.runtime, cx, error);
                }
            });
        })
        .detach();
    }

    fn schedule_numbers(&mut self, cx: &mut Context<Self>) {
        self.number_commit = Some(cx.spawn(async move |tools, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            let _ = tools.update(cx, |tools, cx| tools.commit_numbers(cx));
        }));
        cx.notify();
    }

    fn commit_numbers(&mut self, cx: &mut Context<Self>) {
        self.number_commit = None;
        if let Some(panel) = &mut self.text {
            let patch = panel.number_changes(cx);
            self.apply_text(patch, cx);
            cx.notify();
        }
    }

    fn close_text(&mut self, cx: &mut Context<Self>) {
        self.commit_numbers(cx);
        self.text = None;
        self.update_exclusion(cx);
        cx.notify();
    }

    fn apply_text(&self, mut patch: Map<String, Value>, cx: &mut App) {
        let Some(panel) = &self.text else { return };
        let content = self.runtime.content.read(cx);
        if patch.is_empty() || panel.selection.load != content.load_generation {
            return;
        }
        if let Some(weight) = patch.remove("fontWeight") {
            patch.insert("bold".into(), json!(weight == "Bold"));
        }
        if patch.contains_key("textColor") {
            patch.insert("textFillMode".into(), json!("Text Color"));
        }
        let workspace = content.workspace.clone();
        for id in &panel.selection.presentations {
            let mut error = None;
            cues::edit_slides(&self.runtime, id, cx, |slides| {
                let changes = slides
                    .iter()
                    .map(|slide| {
                        if !panel.selection.includes(slide) {
                            return Ok(slide.clone());
                        }
                        let theme = orbit_host::authoring::slide_theme(&workspace, slide);
                        let mut edited = orbit_host::authoring::compose(slide, theme.clone())?;
                        editing::apply_text_style(&mut edited, &patch);
                        orbit_host::authoring::store(slide, &edited, theme.as_ref())
                    })
                    .collect::<Result<Vec<_>, _>>();
                match changes {
                    Ok(changes) => {
                        for (slide, changed) in slides.iter_mut().zip(changes) {
                            *slide = changed;
                        }
                    }
                    Err(message) => error = Some(message),
                }
            });
            if let Some(error) = error {
                cues::actions::error(&self.runtime, cx, error);
            }
        }
    }

    fn field(&self, draft: &TextPanel, key: &str, t: Translator, cx: &Context<Self>) -> AnyElement {
        let label = match key {
            "fontSize" => t.t("theme.size"),
            "strokeWidth" => t.t("theme.width"),
            "shadowBlur" => t.t("theme.blur"),
            "shadowOpacity" => t.t("theme.opacity"),
            "shadowAngle" => t.t("theme.angle"),
            "shadowOffset" => t.t("theme.offset"),
            _ => t.t(&format!("theme.gpui.{key}")),
        };
        let id = gpui::SharedString::from(format!("toolbar-text-{key}"));
        let value = draft.values.get(key);
        let owner = cx.weak_entity();
        let field = key.to_owned();
        let change = move |value, _: &mut Window, cx: &mut App| {
            let _ = owner.update(cx, |tools, cx| {
                let Some(draft) = &mut tools.text else { return };
                if draft.values.get(&field) == Some(&value) {
                    return;
                }
                draft.values.insert(field.clone(), value.clone());
                tools.apply_text(Map::from_iter([(field.clone(), value)]), cx);
                cx.notify();
            });
        };
        let control: AnyElement = match &draft.fields[key] {
            catalog::Kind::Text => {
                let fonts = self.fonts.as_deref().unwrap_or_default();
                let mut options = fonts
                    .iter()
                    .map(|font| SelectOption::new(json!(font), font.clone()))
                    .collect::<Vec<_>>();
                if let Some(font) = value
                    .and_then(Value::as_str)
                    .filter(|font| !fonts.iter().any(|installed| installed == font))
                {
                    options.insert(0, SelectOption::new(json!(font), font.to_owned()));
                }
                Select::new(id, options, value.cloned())
                    .disabled(fonts.is_empty())
                    .value_label(value.is_none().then(|| label.clone()))
                    .label(label.clone())
                    .compact()
                    .scrollbar(8)
                    .on_change(change)
                    .into_any_element()
            }
            catalog::Kind::Number(min, max) => {
                let input = &draft.inputs[key];
                let step = cx.weak_entity();
                let numeric = div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector({
                        let id = id.to_string();
                        move || id.clone()
                    })
                    .child(
                        NumberInput::new(id, input)
                            .label(label.clone())
                            .range(*min, *max)
                            .stepper()
                            .on_step(move |_, _, cx| {
                                let _ = step.update(cx, |tools, cx| tools.commit_numbers(cx));
                            }),
                    );
                if key == "shadowAngle" {
                    let degrees = input
                        .read(cx)
                        .value()
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|value| (*min..=*max).contains(value));
                    let input = input.clone();
                    let owner = cx.weak_entity();
                    let dial =
                        AngleDial::new("toolbar-text-shadow-angle-dial", label.clone(), degrees)
                            .on_change(move |angle, window, cx| {
                                input.update(cx, |input, cx| {
                                    input.set_value(angle.to_string(), window, cx)
                                });
                                let _ = owner.update(cx, |tools, cx| tools.schedule_numbers(cx));
                            });
                    div()
                        .flex()
                        .items_center()
                        .gap(cx.theme().metrics.space_xs)
                        .child(dial)
                        .child(numeric)
                        .into_any_element()
                } else {
                    numeric.into_any_element()
                }
            }
            catalog::Kind::Color => ColorPicker::new(
                id,
                label.clone(),
                value.and_then(Value::as_str).unwrap_or("transparent"),
            )
            .close_on_selection()
            .on_change(move |color, window, cx| change(json!(color), window, cx))
            .into_any_element(),
            catalog::Kind::Bool => {
                let theme = cx.theme();
                let heading = t.t(if key == "strokeEnabled" {
                    "theme.stroke"
                } else {
                    "theme.shadow"
                });
                return div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(theme.metrics.font_sm)
                    .text_color(theme.colors.text_strong)
                    .child(heading)
                    .child(
                        div().w(theme.metrics.control_height * 4.).child(
                            SegmentedControl::new(
                                id,
                                label,
                                vec![
                                    SegmentedOption::text(Value::Bool(true), t.t("common.on")),
                                    SegmentedOption::text(Value::Bool(false), t.t("common.off")),
                                ],
                                value.cloned().unwrap_or(Value::Null),
                            )
                            .filled()
                            .on_change(change),
                        ),
                    )
                    .into_any_element();
            }
            catalog::Kind::Choice(choices)
                if matches!(key, "textHorizontalAlign" | "textVerticalAlign") =>
            {
                let selector = id.clone();
                return div()
                    .debug_selector(move || selector.to_string())
                    .child(
                        SegmentedControl::new(
                            id,
                            label,
                            choices
                                .iter()
                                .filter_map(|(value, _)| {
                                    let (icon, title) = catalog::text_alignment_icon(value)?;
                                    Some(SegmentedOption::icon(json!(value), icon, t.t(title)))
                                })
                                .collect(),
                            value.cloned().unwrap_or(Value::Null),
                        )
                        .filled()
                        .on_change(change),
                    )
                    .into_any_element();
            }
            catalog::Kind::Choice(choices) => Select::new(
                id,
                choices
                    .iter()
                    .map(|(value, label)| {
                        SelectOption::new(
                            json!(value),
                            label
                                .strip_prefix("i18n:")
                                .map_or_else(|| label.clone(), |key| t.t(key)),
                        )
                    })
                    .collect(),
                value.cloned(),
            )
            .value_label((key == "fontWeight" && value.is_none()).then(|| label.clone()))
            .label(label.clone())
            .compact()
            .on_change(change)
            .into_any_element(),
            _ => unreachable!("toolbar text fields use editable controls"),
        };
        if matches!(key, "fontFamily" | "fontWeight" | "textColor") {
            control
        } else {
            Field::new(label, control).into_any_element()
        }
    }
}

impl Render for SlideTools {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let content = self.runtime.content.read(cx);
        let selection = self.selection(cx);
        let first = selection.slides(content).next();
        let disabled = self.disabled || first.is_none();
        let theme_disabled = disabled || content.themes.is_empty();
        let current = first
            .and_then(|slide| slide["presentationThemeId"].as_str())
            .unwrap_or_default()
            .to_owned();
        let runtime = self.runtime.clone();
        self.theme.update(cx, |picker, _| {
            if !picker.is_open() {
                picker.sync(&current, theme_disabled, move |assignment, _, cx| {
                    selection.apply_theme(&runtime, &assignment, cx)
                });
            }
        });
        let toggle = cx.weak_entity();
        let trigger = ToolButton::new("tool-text", "letter-t", t.t("toolbar.textStyle"))
            .active(self.text.is_some())
            .disabled(disabled)
            .on_click(move |_, window, cx| {
                let _ = toggle.update(cx, |tools, cx| {
                    if tools.text.is_some() {
                        tools.close_text(cx);
                        return;
                    }
                    let selection = tools.selection(cx);
                    tools.load_fonts(cx);
                    tools.text = Some(TextPanel::new(selection, window, cx));
                    tools.focus.focus(window, cx);
                    tools.update_exclusion(cx);
                    cx.notify();
                });
            });
        let close = cx.weak_entity();
        let trigger = div()
            .flex()
            .debug_selector(|| "tool-text".into())
            .child(trigger);
        let mut text = Popover::new("toolbar-text-style", trigger).on_dismiss(move |_, _, cx| {
            let _ = close.update(cx, |tools, cx| {
                tools.close_text(cx);
            });
        });
        if let Some(draft) = &self.text {
            let m = theme.metrics;
            text = text.content(
                div()
                    .id("toolbar-text-panel")
                    .track_focus(&self.focus)
                    .debug_selector(|| "toolbar-text-panel".into())
                    .flex()
                    .flex_col()
                    .gap(m.space_sm)
                    .w(m.control_height * 10.)
                    .p(m.space_sm)
                    .border_1()
                    .border_color(theme.colors.border)
                    .rounded(m.radius_md)
                    .bg(theme.colors.popover_bg)
                    .shadow(theme.shadow_soft())
                    .children(GROUPS.iter().enumerate().map(|(index, group)| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(m.space_xs)
                            .when(index == 0, |section| {
                                section.child(
                                    div()
                                        .text_size(m.font_sm)
                                        .text_color(theme.colors.text_strong)
                                        .child(t.t("theme.text.font")),
                                )
                            })
                            .when(index > 0, |section| {
                                section
                                    .border_t_1()
                                    .border_color(theme.colors.border)
                                    .pt(m.space_sm)
                            })
                            .children(group.iter().map(|row| {
                                div().flex().gap(m.space_xs).children(row.iter().map(|key| {
                                    div()
                                        .min_w_0()
                                        .when(matches!(*key, "textColor" | "fontSize"), |field| {
                                            field.flex_none().w(m.control_height * 3.)
                                        })
                                        .when(!matches!(*key, "textColor" | "fontSize"), |field| {
                                            field.flex_1()
                                        })
                                        .child(self.field(draft, key, t, cx))
                                }))
                            }))
                    }))
                    .when(draft.invalid, |panel| {
                        panel.text_color(theme.colors.text).child(
                            div()
                                .text_color(theme.colors.warning)
                                .child(t.t("toolbar.textStyle.invalid")),
                        )
                    }),
            );
        }
        let bounds = self.cues.read(cx).selection_tools.clone();
        div()
            .relative()
            .flex()
            .flex_none()
            .items_stretch()
            .child(
                canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(text)
            .child(self.theme.clone())
    }
}
