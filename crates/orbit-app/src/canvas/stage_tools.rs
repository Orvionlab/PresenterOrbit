use super::{content_document::DocumentKind, editing, view::SlideCanvas};
use gpui::{div, prelude::*, AnyElement, Context};
use orbit_ui::{
    controls::{ContextMenu, IconButton, MenuEntry, MenuItem},
    ActiveTheme, Translator,
};
use serde_json::json;
use std::{cell::Cell, collections::HashSet, rc::Rc};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum StageMenu {
    Current,
    Next,
    Screen,
    Timer,
    Marker,
    More,
}

impl StageMenu {
    const ALL: [Self; 5] = [
        Self::Current,
        Self::Next,
        Self::Screen,
        Self::Timer,
        Self::Marker,
    ];

    fn button(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Current => (
                "stage-insert-current",
                "stage-current-slide",
                "theme.linkedText.currentSlide",
            ),
            Self::Next => (
                "stage-insert-next",
                "stage-next-slide",
                "theme.linkedText.nextSlide",
            ),
            Self::Screen => (
                "stage-insert-screen",
                "stage-screen-preview",
                "theme.fillType.screenPreview",
            ),
            Self::Timer => ("stage-insert-timer", "clock", "utilityPanels.timers"),
            Self::Marker => (
                "stage-insert-marker",
                "media-marker-tag",
                "stage.playbackMarkers",
            ),
            Self::More => ("stage-insert-more", "dots", "stage.moreSources"),
        }
    }
}

enum Source {
    Text(&'static str),
    Group(&'static str),
    Fill(String),
    Timer(String),
}

impl Source {
    fn icon(&self) -> &'static str {
        match self {
            Self::Text("Slide Notes" | "Next Slide Notes") => "notes",
            Self::Text(
                "Time to First Marker"
                | "Time to Previous Marker"
                | "Time to Next Marker"
                | "Time to Last Marker",
            ) => "media-marker-tag",
            Self::Text("System Clock" | "Slide Timer" | "Video Countdown" | "Audio Countdown")
            | Self::Timer(_) => "clock",
            Self::Text(_) | Self::Group(_) => "letter-t",
            Self::Fill(fill) if fill == "chord-chart" => "music",
            Self::Fill(fill) if fill.starts_with("screen-preview:") => "stage-screen-preview",
            Self::Fill(_) => "polaroid",
        }
    }
}

impl SlideCanvas {
    pub(super) fn stage_tools(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        StageMenu::ALL
            .into_iter()
            .map(|menu| self.stage_menu_button(menu, cx))
            .collect()
    }

    pub(super) fn stage_more_tools(&self, cx: &Context<Self>) -> AnyElement {
        self.stage_menu_button(StageMenu::More, cx)
    }

    fn stage_menu_button(&self, menu: StageMenu, cx: &Context<Self>) -> AnyElement {
        let t = *cx.global::<Translator>();
        let disabled = self.saving || self.document.is_none();
        let open = self.editor.stage_menu.map(|(menu, _)| menu);
        let owner = cx.weak_entity();
        let (id, icon, key) = menu.button();
        let bounds = Rc::new(Cell::new(None));
        let measured = bounds.clone();
        div()
            .relative()
            .child(
                gpui::canvas(
                    move |bounds, _, _| measured.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                IconButton::new(id, icon, t.t(key))
                    .toolbar()
                    .dropdown()
                    .selected(open == Some(menu))
                    .disabled(disabled)
                    .on_click(move |_, _, cx| {
                        owner
                            .update(cx, |view, cx| {
                                view.editor.stage_menu = if view
                                    .editor
                                    .stage_menu
                                    .is_some_and(|(active, _)| active == menu)
                                {
                                    None
                                } else {
                                    bounds.get().map(|bounds| (menu, bounds))
                                };
                                cx.notify();
                            })
                            .ok();
                    }),
            )
            .into_any_element()
    }

    pub(super) fn stage_source_menu(&self, cx: &Context<Self>) -> Option<ContextMenu> {
        let (menu, bounds) = self.editor.stage_menu?;
        if self.kind != DocumentKind::Stage || self.document.is_none() {
            return None;
        }
        let t = *cx.global::<Translator>();
        let owner = cx.weak_entity();
        let navigation = self.navigation_id;
        let item = |label: String, name: String, source: Source| {
            let icon = source.icon();
            let owner = owner.clone();
            MenuItem::new(label)
                .icon(icon)
                .on_click(move |_, _, cx| {
                    owner
                        .update(cx, |view, cx| {
                            if view.navigation_id == navigation && view.kind == DocumentKind::Stage
                            {
                                view.insert_stage_source(&name, &source, cx);
                            }
                        })
                        .ok();
                })
                .into()
        };
        let text = |key, source| item(t.t(key), t.t(key), Source::Text(source));
        let fill = |key, source: &str| item(t.t(key), t.t(key), Source::Fill(source.into()));
        let mut entries = match menu {
            StageMenu::Current | StageMenu::Next => {
                let (text_key, text_source, image_key, image_source, notes_key, notes_source) =
                    if menu == StageMenu::Current {
                        (
                            "theme.linkedText.currentSlide",
                            "Current Slide",
                            "theme.fillType.currentSlideImage",
                            "current-slide-image",
                            "theme.linkedText.slideNotes",
                            "Slide Notes",
                        )
                    } else {
                        (
                            "theme.linkedText.nextSlide",
                            "Next Slide",
                            "theme.fillType.nextSlideImage",
                            "next-slide-image",
                            "theme.linkedText.nextSlideNotes",
                            "Next Slide Notes",
                        )
                    };
                vec![
                    item(
                        t.t("theme.tool.text"),
                        t.t(text_key),
                        Source::Text(text_source),
                    ),
                    item(
                        t.t("stage.previewImage"),
                        t.t(image_key),
                        Source::Fill(image_source.into()),
                    ),
                    item(
                        t.t("stage.slideNotes"),
                        t.t(notes_key),
                        Source::Text(notes_source),
                    ),
                ]
            }
            StageMenu::Screen => self.stage_screen_entries(item, t, cx),
            StageMenu::Timer => {
                let mut entries = vec![
                    text("theme.linkedText.systemClock", "System Clock"),
                    text("theme.linkedText.slideTimer", "Slide Timer"),
                    text("theme.linkedText.videoCountdown", "Video Countdown"),
                    text("theme.linkedText.audioCountdown", "Audio Countdown"),
                ];
                let workspace = &self.runtime.content.read(cx).workspace;
                let timers = workspace["countdownTimers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|timer| Some((timer["id"].as_str()?, timer["name"].as_str()?)));
                for (index, (id, name)) in timers.enumerate() {
                    if index == 0 {
                        entries.push(MenuEntry::Separator);
                    }
                    entries.push(item(name.into(), name.into(), Source::Timer(id.into())));
                }
                entries
            }
            StageMenu::Marker => [
                ("theme.linkedText.firstMarkerTime", "Time to First Marker"),
                (
                    "theme.linkedText.previousMarkerTime",
                    "Time to Previous Marker",
                ),
                ("theme.linkedText.nextMarkerTime", "Time to Next Marker"),
                ("theme.linkedText.lastMarkerTime", "Time to Last Marker"),
            ]
            .into_iter()
            .map(|(key, source)| text(key, source))
            .collect(),
            StageMenu::More => {
                let submenu = |key, entries| MenuEntry::Submenu {
                    label: t.t(key).into(),
                    disabled: false,
                    entries,
                };
                let group = |key, source| item(t.t(key), t.t(key), Source::Group(source));
                let label = |key, name, source| item(t.t(key), t.t(name), Source::Text(source));
                vec![
                    fill("theme.fillType.chordChart", "chord-chart"),
                    text("theme.linkedText.stageMessage", "Stage Message"),
                    text("theme.linkedText.timecode", "Timecode"),
                    submenu(
                        "theme.linkedText.group",
                        vec![
                            group("theme.linkedText.groupSource.currentSlide", "Current Slide"),
                            group("theme.linkedText.groupSource.nextSlide", "Next Slide"),
                            group(
                                "theme.linkedText.groupSource.nextInArrangement",
                                "Next in Arrangement",
                            ),
                        ],
                    ),
                    submenu(
                        "stage.slideLabels",
                        vec![
                            label(
                                "theme.linkedText.currentSlide",
                                "theme.linkedText.slideLabel",
                                "Slide Label",
                            ),
                            label(
                                "theme.linkedText.nextSlide",
                                "theme.linkedText.nextSlideLabel",
                                "Next Slide Label",
                            ),
                        ],
                    ),
                    fill("theme.fillType.captureStatusColor", "capture-status-color"),
                ]
            }
        };
        if menu != StageMenu::More {
            entries.insert(0, MenuEntry::Header(t.t(menu.button().2).into()));
        }
        Some(
            ContextMenu::new(
                "stage-source-menu",
                bounds.bottom_left(),
                entries,
                move |_, _, cx| {
                    owner
                        .update(cx, |view, cx| {
                            view.editor.stage_menu = None;
                            cx.notify();
                        })
                        .ok();
                },
            )
            .width(cx.theme().metrics.control_height * 8.)
            .attached_to(bounds),
        )
    }

    fn stage_screen_entries(
        &self,
        item: impl Fn(String, String, Source) -> MenuEntry,
        t: Translator,
        cx: &Context<Self>,
    ) -> Vec<MenuEntry> {
        let settings = crate::settings::persist::shown(&self.runtime, cx);
        let workspace = &self.runtime.content.read(cx).workspace;
        let Some(screens) = settings["screenConfig"].as_object() else {
            return vec![MenuItem::new(t.t("stage.noPreviewScreens"))
                .disabled(true)
                .into()];
        };
        let layouts = workspace["stageLayouts"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let assignments = workspace["stageScreenAssignments"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let stage_layouts = screens
            .iter()
            .filter_map(|(id, screen)| {
                (screen["type"] == "stage")
                    .then(|| {
                        orbit_host::resolve_stage_layout(
                            screen["stageLayoutId"].as_str(),
                            id,
                            assignments,
                            layouts,
                        )
                        .map(|layout| (id.as_str(), &layout["slide"]))
                    })
                    .flatten()
            })
            .collect::<Vec<_>>();
        let mut excluded = stage_layouts
            .iter()
            .filter(|(_, slide)| slide["id"] == self.slide["id"])
            .map(|(id, _)| *id)
            .collect::<HashSet<_>>();
        // A stage screen that reaches this layout through another preview would also recurse.
        loop {
            let previous = excluded.len();
            for (id, slide) in &stage_layouts {
                if slide["layers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|layer| {
                        layer["fillType"] == "screen-preview"
                            && layer["previewScreenId"]
                                .as_str()
                                .is_some_and(|source| excluded.contains(source))
                    })
                {
                    excluded.insert(id);
                }
            }
            if excluded.len() == previous {
                break;
            }
        }
        let mut entries = screens
            .iter()
            .filter(|(id, _)| !excluded.contains(id.as_str()))
            .map(|(id, screen)| {
                let label = screen["label"]
                    .as_str()
                    .filter(|label| !label.is_empty())
                    .unwrap_or(id);
                item(
                    label.into(),
                    label.into(),
                    Source::Fill(format!("screen-preview:{id}")),
                )
            })
            .collect::<Vec<_>>();
        if entries.is_empty() {
            entries.push(
                MenuItem::new(t.t("stage.noPreviewScreens"))
                    .disabled(true)
                    .into(),
            );
        }
        entries
    }

    fn insert_stage_source(&mut self, name: &str, source: &Source, cx: &mut Context<Self>) {
        let shape = if matches!(source, Source::Fill(_)) {
            "rectangle"
        } else {
            "text"
        };
        self.insert_object(
            shape,
            |layer| {
                layer["name"] = json!(name);
                match source {
                    Source::Text(source) => {
                        layer["textStyle"]["linkedTextEnabled"] = json!(true);
                        layer["textStyle"]["linkedTextSource"] = json!(source);
                    }
                    Source::Group(source) => {
                        layer["textStyle"]["linkedTextEnabled"] = json!(true);
                        layer["textStyle"]["linkedTextSource"] = json!("Group");
                        layer["textStyle"]["linkedTextGroupSource"] = json!(source);
                    }
                    Source::Timer(id) => {
                        layer["textStyle"]["linkedTextEnabled"] = json!(true);
                        layer["textStyle"]["linkedTextSource"] = json!("Countdown Timer");
                        layer["textStyle"]["linkedTextTimerId"] = json!(id);
                        layer["textStyle"]["linkedTextTimerName"] = json!(name);
                    }
                    Source::Fill(fill) => {
                        layer["stroke"] = json!("");
                        editing::fill_type(layer, fill)?;
                        layer["mediaScale"] = json!("Scale to Fit");
                    }
                }
                Ok(())
            },
            cx,
        );
    }
}
