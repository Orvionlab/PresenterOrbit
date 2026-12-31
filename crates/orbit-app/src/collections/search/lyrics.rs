use super::*;
use crate::theme_picker::ThemePicker;
use orbit_host::lyrics::{Provider, Track};
use orbit_ui::controls::{
    growing_textarea_state, CheckboxField, Field, IconButton, NumberInput, Popover, Textarea,
    TextareaState,
};

use orbit_host::lyrics::split;
pub(super) use orbit_host::lyrics::{arrangement, Slide};

fn enabled_sources(runtime: &Runtime, cx: &App) -> Vec<Provider> {
    let output = runtime.output.read(cx);
    Provider::enabled(&output.settings)
}

const SIZE_SETTING: &str = "lyricsSize";
const LINES_SETTING: &str = "lyricsMaxLines";
const THEME_SETTING: &str = "lyricsTheme";

struct Dimensions {
    fields: [Entity<InputState>; 2],
    _subscriptions: Vec<Subscription>,
}

impl Dimensions {
    fn new(size: (u32, u32), window: &mut Window, cx: &mut Context<SearchView>) -> Self {
        let fields = [size.0, size.1].map(|n| input_state(n.to_string(), window, cx));
        let subscriptions = fields
            .iter()
            .map(|field| cx.subscribe(field, |_, _, _: &InputEvent, cx| cx.notify()))
            .collect();
        Self {
            fields,
            _subscriptions: subscriptions,
        }
    }

    fn value(&self, cx: &App) -> Option<(u32, u32)> {
        let [w, h] = self.fields.each_ref().map(|field| {
            field
                .read(cx)
                .value()
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=16384).contains(n))
        });
        w.zip(h)
    }
}

pub(super) struct Editor {
    preset: crate::resolution::Size,
    custom: Option<Dimensions>,
    pub query: Entity<InputState>,
    pub(super) title: Entity<InputState>,
    pub(super) artist: String,
    pub(super) picker: Entity<ThemePicker>,
    theme_id: Option<String>,
    text: Entity<TextareaState>,
    tracks: Vec<Track>,
    track_scroll: ScrollHandle,
    fields_scroll: ScrollHandle,
    lyrics_scroll: ScrollHandle,
    pub(super) show_help: bool,
    selected: usize,
    pending: usize,
    searched: bool,
    show_sources: bool,
    save_failed: bool,
    failed: Vec<Provider>,
    loading: Option<Provider>,
    selection: u64,
    load_failed: Option<Provider>,
    request: u64,
    limit: usize,
    auto: bool,
    arrange: bool,
    _subscriptions: Vec<Subscription>,
}

impl Editor {
    pub(super) fn source(&self, cx: &App) -> (Vec<Slide>, bool) {
        (
            split(&self.text.read(cx).value(), self.limit, self.auto),
            self.auto && self.arrange,
        )
    }

    /// The chosen layout while this workspace has it, otherwise the one last used here.
    pub(super) fn theme(&self, content: &Content) -> String {
        self.theme_id
            .as_ref()
            .filter(|id| crate::collections::tree_actions::theme_is_known(content, id))
            .or(content.last_used_theme.as_ref())
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn set_query(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<SearchView>,
    ) {
        self.query
            .update(cx, |field, cx| field.set_value(value, window, cx));
        self.reset_query();
    }

    fn reset_query(&mut self) {
        self.request += 1;
        self.pending = 0;
        self.searched = false;
        self.failed.clear();
        self.loading = None;
        self.load_failed = None;
        self.tracks.clear();
        self.selected = 0;
        self.track_scroll = ScrollHandle::new();
    }

    pub(super) fn cancel_loading(&mut self) {
        self.show_sources = false;
        self.show_help = false;
        self.selection += 1;
        self.loading = None;
    }
    pub fn new(runtime: &Runtime, window: &mut Window, cx: &mut Context<SearchView>) -> Self {
        let query = input_state(runtime.search.read(cx).query.clone(), window, cx);
        let prompt = Runtime::translator(cx).t("search.track");
        query.update(cx, |field, cx| field.set_placeholder(prompt, window, cx));
        let title = input_state("", window, cx);
        let text = growing_textarea_state("", 11, usize::MAX, window, cx);
        let subscriptions = vec![
            cx.subscribe_in(
                &query,
                window,
                |view, query, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter {
                        secondary: false, ..
                    } => {
                        view.online_key("enter", false, window, cx);
                    }
                    InputEvent::Change => {
                        if let Some(editor) = &mut view.lyrics {
                            editor.reset_query();
                            cx.notify();
                        }
                        let value = query.read(cx).value().to_string();
                        if let Some((input, _)) = &view.input {
                            input
                                .update(cx, |field, cx| field.set_value(value.clone(), window, cx));
                        }
                        view.change_query(&value, cx);
                    }
                    _ => {}
                },
            ),
            cx.subscribe(&text, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&title, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        let saved = runtime.output.read(cx).settings["generalSettings"].clone();
        let preset = saved[SIZE_SETTING]
            .as_str()
            .and_then(crate::resolution::parse)
            .filter(|(w, h)| (1..=16384).contains(w) && (1..=16384).contains(h))
            .unwrap_or(crate::resolution::COMMON[0]);
        let listed = crate::resolution::COMMON.contains(&preset)
            || crate::resolution::configured(runtime, cx)
                .iter()
                .any(|(size, _)| *size == preset);
        Self {
            preset,
            custom: (!listed).then(|| Dimensions::new(preset, window, cx)),
            query,
            picker: cx.new(|cx| ThemePicker::new(runtime.clone(), "quick-theme", cx)),
            theme_id: saved[THEME_SETTING].as_str().map(str::to_owned),
            title,
            artist: String::new(),
            text,
            tracks: Vec::new(),
            track_scroll: ScrollHandle::new(),
            fields_scroll: ScrollHandle::new(),
            lyrics_scroll: ScrollHandle::new(),
            show_help: false,
            selected: 0,
            pending: 0,
            searched: false,
            show_sources: false,
            save_failed: false,
            failed: vec![],
            loading: None,
            selection: 0,
            load_failed: None,
            request: 0,
            limit: saved[LINES_SETTING]
                .as_u64()
                .filter(|n| (1..=8).contains(n))
                .unwrap_or(4) as usize,
            auto: true,
            arrange: true,
            _subscriptions: subscriptions,
        }
    }

    fn online(&self, runtime: &Runtime, t: Translator, cx: &mut Context<SearchView>) -> AnyElement {
        let sources = enabled_sources(runtime, cx);
        let gear = IconButton::new("track-sources", "settings", t.t("search.sources"))
            .selected(self.show_sources)
            .on_click(cx.listener(|view, _, _, cx| {
                if let Some(editor) = &mut view.lyrics {
                    editor.show_sources = !editor.show_sources;
                    cx.notify();
                }
            }));
        let theme = *cx.theme();
        let m = theme.metrics;
        let owner = cx.weak_entity();
        let mut gear = Popover::new("source-settings", gear)
            .anchor(gpui::Anchor::TopRight)
            .on_dismiss(move |_, _, cx| {
                owner
                    .update(cx, |view, cx| {
                        if let Some(editor) = &mut view.lyrics {
                            editor.show_sources = false;
                            cx.notify();
                        }
                    })
                    .ok();
            });
        if self.show_sources {
            let panel = div()
                .flex()
                .flex_col()
                .w(m.control_height * 8.)
                .bg(theme.colors.popover_bg)
                .rounded(m.radius_md)
                .border_1()
                .border_color(theme.colors.border)
                .shadow(theme.shadow_soft())
                .p(m.space_sm)
                .text_size(m.font_sm)
                .text_color(theme.colors.text)
                .child(
                    div()
                        .pb(m.space_sm)
                        .border_b_1()
                        .border_color(theme.colors.border)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(t.t("search.sources")),
                )
                .children(Provider::ALL.into_iter().map(|provider| {
                    let weak = cx.weak_entity();
                    div()
                        .flex()
                        .h(m.control_height)
                        .items_center()
                        .justify_between()
                        .child(provider.name())
                        .child(
                            CheckboxField::new(
                                provider.source_setting(),
                                provider.name(),
                                sources.contains(&provider),
                            )
                            .bare()
                            .on_change(move |enabled, _, cx| {
                                weak.update(cx, |view, cx| {
                                    view.set_source_enabled(provider, enabled, cx)
                                })
                                .ok();
                            }),
                        )
                }));
            gear = gear.content(panel);
        }
        let mut list = div()
            .id("track-results")
            .track_scroll(&self.track_scroll)
            .pr(m.scrollbar_width())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if sources.is_empty() {
            list = list.child(EmptyState::new(t.t("search.enableSource")));
        } else if self.tracks.is_empty()
            && self.request > 0
            && self.pending == 0
            && !self.query.read(cx).value().trim().is_empty()
            && self.searched
        {
            list = list.child(EmptyState::new(t.t("search.empty.noResults")));
        }
        for (i, track) in self.tracks.iter().enumerate() {
            list = list.child(
                list_row(("track", i), self.selected == i, cx)
                    .child(div().flex_1().truncate().child(track.track_name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(cx.theme().colors.text_muted)
                            .child(track.artist_name.clone()),
                    )
                    .child(
                        div()
                            .w(m.control_height * 4.)
                            .truncate()
                            .child(track.provider.name()),
                    )
                    .on_click(
                        cx.listener(move |view, _, window, cx| view.load_track(i, window, cx)),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(m.space_sm)
            .child(
                div()
                    .flex()
                    .gap(m.space_sm)
                    .child(div().flex_1().child(
                        TextInput::new("track-query", &self.query).label(t.t("search.track")),
                    ))
                    .child(
                        ActionButton::new("track-search", t.t("common.search"))
                            .disabled(
                                sources.is_empty()
                                    || self.pending > 0
                                    || self.query.read(cx).value().trim().is_empty(),
                            )
                            .on_click(cx.listener(|view, _, _, cx| view.lookup(cx))),
                    )
                    .child(gear),
            )
            .children(self.save_failed.then(|| {
                div()
                    .text_color(cx.theme().colors.warning)
                    .child(t.t("search.sourcesSaveFailed"))
            }))
            .child(
                div()
                    .flex()
                    .text_color(cx.theme().colors.text_muted)
                    .child(div().flex_1().child(t.t("search.song")))
                    .child(div().flex_1().child(t.t("search.artist")))
                    .child(div().w(m.control_height * 4.).child(t.t("search.source"))),
            )
            .child(scroll_panel(
                list,
                Scrollbar::vertical("track-scroll", &self.track_scroll),
            ))
            .child(shortcuts(
                t,
                if self.tracks.is_empty() {
                    "common.search"
                } else {
                    "common.open"
                },
                cx,
            ))
            .children((self.pending > 0 || self.loading.is_some()).then(|| t.t("search.busy")))
            .children((!self.failed.is_empty()).then(|| {
                div().text_color(cx.theme().colors.warning).child(
                    t.format(
                        "search.failed",
                        &[(
                            "sources",
                            &self
                                .failed
                                .iter()
                                .map(|p| p.name())
                                .collect::<Vec<_>>()
                                .join(", "),
                        )],
                    ),
                )
            }))
            .children(self.load_failed.map(|p| {
                div()
                    .text_color(cx.theme().colors.warning)
                    .child(t.format("search.readFailed", &[("source", p.name())]))
            }))
            .into_any_element()
    }

    fn lyrics_field(&self, t: Translator, cx: &mut Context<SearchView>) -> gpui::Div {
        let theme = *cx.theme();
        let m = theme.metrics;
        let owner = cx.weak_entity();
        let button = IconButton::new("lyrics-help", "info-circle", t.t("search.lyricsHelp"))
            .inline()
            .selected(self.show_help)
            .on_click(cx.listener(|v, _, _, cx| {
                if let Some(editor) = &mut v.lyrics {
                    editor.show_help = !editor.show_help;
                    cx.notify();
                }
            }));
        let mut info = Popover::new("lyrics-help-popup", button).on_dismiss(move |_, _, cx| {
            owner
                .update(cx, |v, cx| {
                    if let Some(editor) = &mut v.lyrics {
                        editor.show_help = false;
                        cx.notify();
                    }
                })
                .ok();
        });
        if self.show_help {
            info = info.content(
                div()
                    .w(m.control_height * 10.)
                    .p(m.space_sm)
                    .rounded(m.radius_md)
                    .border_1()
                    .border_color(theme.colors.border)
                    .bg(theme.colors.popover_bg)
                    .text_size(m.font_sm)
                    .whitespace_normal()
                    .child(t.t("search.lyricsHelp")),
            );
        }
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(m.space_2xs)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(m.space_xs)
                    .child(t.t("search.lyrics"))
                    .child(info),
            )
            .child(
                div()
                    .relative()
                    .h(m.row_height * 12.)
                    .child(
                        div()
                            .id("lyrics-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.lyrics_scroll)
                            .pr(m.scrollbar_width())
                            .child(
                                Textarea::new("song-text", &self.text)
                                    .label(t.t("search.lyrics"))
                                    .grow(),
                            ),
                    )
                    .child(Scrollbar::vertical("lyrics-bar", &self.lyrics_scroll)),
            )
    }

    pub(super) fn size(&self, cx: &App) -> Option<crate::resolution::Size> {
        match &self.custom {
            Some(custom) => custom.value(cx),
            None => Some(self.preset),
        }
    }

    fn size_field(
        &self,
        runtime: &Runtime,
        t: Translator,
        cx: &mut Context<SearchView>,
    ) -> gpui::Div {
        let m = cx.theme().metrics;
        let owner = cx.weak_entity();
        let current = if self.custom.is_some() {
            crate::resolution::CUSTOM
        } else {
            self.preset
        };
        let size = crate::resolution::select("review-size", Some(current), runtime, cx)
            .value_label(self.size(cx).map(crate::resolution::label))
            .scrollbar(8)
            .on_change(move |size, window, cx| {
                owner
                    .update(cx, |view, cx| {
                        if let Some(editor) = &mut view.lyrics {
                            if size == crate::resolution::CUSTOM {
                                editor.custom.get_or_insert_with(|| {
                                    Dimensions::new(editor.preset, window, cx)
                                });
                            } else {
                                editor.preset = size;
                                editor.custom = None;
                            }
                            cx.notify();
                        }
                    })
                    .ok();
            });
        div()
            .flex()
            .flex_col()
            .gap(m.space_sm)
            .child(Field::new(t.t("theme.size"), size))
            .children(self.custom.as_ref().map(|custom| {
                div().flex().gap(m.space_sm).children(
                    ["capture.width", "capture.height"]
                        .into_iter()
                        .zip(&custom.fields)
                        .map(|(key, input)| {
                            div().flex_1().min_w_0().child(Field::new(
                                t.t(key),
                                NumberInput::new(key, input)
                                    .label(t.t(key))
                                    .range(1., 16384.)
                                    .step(1.)
                                    .stepper(),
                            ))
                        }),
                )
            }))
    }

    pub fn render_tab(
        &self,
        view: &SearchView,
        t: Translator,
        width: gpui::Pixels,
        cx: &mut Context<SearchView>,
    ) -> AnyElement {
        if view.tab == 1 {
            return self.online(&view.runtime, t, cx);
        }
        let theme = *cx.theme();
        let m = theme.metrics;
        let title = self.title.read(cx).value().trim().to_owned();
        let slides = split(&self.text.read(cx).value(), self.limit, self.auto);

        let runtime = &view.runtime;
        let content = runtime.content.read(cx);
        let assignment = self.theme(content);
        let layout = orbit_host::authoring::slide_theme(
            &content.workspace,
            &json!({"presentationThemeId":assignment}),
        );
        let valid = layout.is_some();
        let weak = cx.weak_entity();
        self.picker.update(cx, |picker, _| {
            picker.sync(&assignment, false, move |id, _, cx| {
                weak.update(cx, |view, cx| {
                    if let Some(editor) = &mut view.lyrics {
                        editor.theme_id = Some(id);
                        cx.notify();
                    }
                })
                .ok();
            })
        });
        let fields_width = m.control_height * 12.;
        let size = self.size(cx);
        let list = if size.is_none() {
            EmptyState::new(t.t("resolution.invalid")).into_any_element()
        } else if slides.is_empty() {
            EmptyState::new(t.t("search.preview.empty")).into_any_element()
        } else if view.quick_slides {
            if let (Some(layout), Some((w, h))) = (layout, size) {
                let pages = slides
                    .iter()
                    .enumerate()
                    .map(|(i, (text, group))| {
                        let mut slide = json!({
                            "id":format!("slide-{}",i+1),
                            "content":text,
                            "width":w,
                            "height":h,
                            "presentationThemeId":assignment,
                        });
                        if let Some(id) = group {
                            slide["groupId"] = json!(id);
                        }
                        slide
                    })
                    .collect::<Vec<_>>();
                let item = Item {
                    id: "quick-lyrics".into(),
                    title: title.clone(),
                    arrangements: vec![],
                    value: crate::collections::model::ItemValue::new(json!({"slides":pages})),
                };
                view.grid(
                    item,
                    Some(layout),
                    width - fields_width - m.space_sm * 2. - m.space_md,
                    cx,
                )
            } else {
                EmptyState::new(t.t("theme.assignment.choose")).into_any_element()
            }
        } else {
            let settings = runtime
                .output
                .read(cx)
                .snapshot
                .as_ref()
                .map(|s| &s["groupSettings"]);
            let mut list = div()
                .id("quick-preview")
                .track_scroll(&view.text_scroll)
                .pr(m.scrollbar_width())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll();
            for (i, (text, group)) in slides.iter().enumerate() {
                list = list.child(
                    div()
                        .py(m.space_sm)
                        .border_b_1()
                        .border_color(theme.colors.border)
                        .child(
                            div()
                                .text_size(m.font_xs)
                                .text_color(theme.colors.text_muted)
                                .child(match group {
                                    Some(id) => format!(
                                        "{} · {}",
                                        i + 1,
                                        settings
                                            .and_then(|groups| groups[id]["name"].as_str())
                                            .unwrap_or(id)
                                    ),
                                    None => (i + 1).to_string(),
                                }),
                        )
                        .child(div().whitespace_normal().child(text.clone())),
                );
            }
            scroll_panel(
                list,
                Scrollbar::vertical("quick-text-scroll", &view.text_scroll),
            )
        };
        let weak = cx.weak_entity();
        let groups = SegmentedControl::new(
            "auto-group",
            t.t("search.groups"),
            vec![
                SegmentedOption::text(true, t.t("search.groups")),
                SegmentedOption::text(false, t.t("search.ungrouped")),
            ],
            self.auto,
        )
        .on_change(move |auto, _, cx| {
            weak.update(cx, |view, cx| {
                if let Some(e) = &mut view.lyrics {
                    e.auto = auto;
                    cx.notify();
                }
            })
            .ok();
        });
        let weak = cx.weak_entity();
        let limit = SegmentedControl::new(
            "max-lines",
            t.t("search.lines"),
            (1..=8)
                .map(|n| SegmentedOption::text(n, n.to_string()))
                .collect(),
            self.limit,
        )
        .on_change(move |limit, _, cx| {
            weak.update(cx, |view, cx| {
                if let Some(e) = &mut view.lyrics {
                    e.limit = limit;
                    cx.notify();
                }
            })
            .ok();
        });
        let arrange = self.auto && self.arrange;
        let weak = cx.weak_entity();
        let arrange_toggle =
            CheckboxField::new("quick-arrange", t.t("search.autoArrange"), arrange)
                .disabled(!self.auto)
                .on_change(move |enabled, _, cx| {
                    weak.update(cx, |view, cx| {
                        if let Some(editor) = &mut view.lyrics {
                            editor.arrange = enabled;
                            cx.notify();
                        }
                    })
                    .ok();
                });
        let next = ActionButton::new("quick-next", t.t("common.next"))
            .variant(ButtonVariant::Primary)
            .disabled(title.is_empty() || slides.is_empty() || size.is_none() || !valid)
            .on_click(cx.listener(|view, _, window, cx| view.next_song(window, cx)));
        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap(m.space_md)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(fields_width)
                    .flex_none()
                    .relative()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .pr(m.scrollbar_width())
                            .min_w_0()
                            .gap(m.space_sm)
                            .id("song-fields")
                            .track_scroll(&self.fields_scroll)
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(Field::new(
                                t.t("newPresentation.name"),
                                TextInput::new("song-title", &self.title),
                            ))
                            .child(self.lyrics_field(t, cx))
                            .child(self.size_field(runtime, t, cx))
                            .child(Field::new(t.t("theme.theme"), self.picker.clone()))
                            .child(Field::new(t.t("search.lines"), limit))
                            .child(groups)
                            .child(arrange_toggle),
                    )
                    .child(Scrollbar::vertical(
                        "song-fields-scroll",
                        &self.fields_scroll,
                    )),
            )
            .child(div().flex().flex_col().flex_1().min_w_0().child(list));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(m.space_sm)
            .child(body)
            .child(
                view.song_footer(cx)
                    .child(div().flex_1())
                    .child(view.preview_controls(t, cx))
                    .child(next),
            )
            .into_any_element()
    }
}

impl SearchView {
    pub(super) fn online_key(
        &mut self,
        key: &str,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editor) = self.lyrics.as_mut() else {
            return false;
        };
        if editor.show_sources && key == "escape" {
            editor.show_sources = false;
            cx.notify();
            return true;
        }
        match key {
            "up" | "down" if !editor.tracks.is_empty() => {
                editor.selected = if key == "up" {
                    editor.selected.saturating_sub(1)
                } else {
                    (editor.selected + 1).min(editor.tracks.len() - 1)
                };
                editor.track_scroll.scroll_to_item(editor.selected);
                cx.notify();
            }
            "enter" if !held => {
                editor.show_sources = false;
                if editor.tracks.is_empty() {
                    self.lookup(cx);
                } else {
                    let index = editor.selected;
                    self.load_track(index, window, cx);
                }
            }
            "enter" => {}
            _ => return false,
        }
        true
    }

    pub(super) fn remember_options(&self, cx: &mut Context<Self>) {
        let Some(editor) = &self.lyrics else {
            return;
        };
        let mut options = json!({(LINES_SETTING):editor.limit});
        if let Some(size) = editor.size(cx) {
            options[SIZE_SETTING] = json!(crate::resolution::key(size));
        }
        if let Some(theme) = &editor.theme_id {
            options[THEME_SETTING] = json!(theme);
        }
        let saved = &self.runtime.output.read(cx).settings["generalSettings"];
        if options
            .as_object()
            .into_iter()
            .flatten()
            .all(|(key, value)| saved.get(key) == Some(value))
        {
            return;
        }
        let payload = json!({"generalSettings":options});
        let task = crate::settings::persist::save(&self.runtime, cx, payload);
        let runtime = self.runtime.clone();
        cx.spawn(async move |_, cx| {
            if let Err(error) = task.await {
                cx.update(|cx| crate::cues::actions::error(&runtime, cx, error));
            }
        })
        .detach();
    }

    fn set_source_enabled(&mut self, provider: Provider, enabled: bool, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.lyrics else {
            return;
        };
        editor.reset_query();
        editor.save_failed = false;
        let payload = json!({"generalSettings":{(provider.source_setting()):enabled}});
        let task = crate::settings::persist::save(&self.runtime, cx, payload);
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let failed = task.await.is_err();
            weak.update(cx, |view, cx| {
                if let Some(editor) = &mut view.lyrics {
                    editor.save_failed |= failed;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn lookup(&mut self, cx: &mut Context<Self>) {
        let sources = enabled_sources(&self.runtime, cx);
        if sources.is_empty() {
            return;
        }
        let Some(editor) = &mut self.lyrics else {
            return;
        };
        let query = editor.query.read(cx).value().trim().to_owned();
        if query.is_empty() || editor.pending > 0 {
            return;
        }
        editor.request += 1;
        let request = editor.request;
        editor.searched = true;
        editor.pending = sources.len();
        editor.tracks.clear();
        editor.failed.clear();
        editor.loading = None;
        editor.load_failed = None;
        cx.notify();
        for provider in sources {
            let query = query.clone();
            cx.spawn(async move |weak, cx| {
                let result = cx
                    .background_spawn(async move { provider.search(&query) })
                    .await;
                weak.update(cx, |view, cx| {
                    let Some(editor) = view.lyrics.as_mut().filter(|e| e.request == request) else {
                        return;
                    };
                    editor.pending -= 1;
                    match result {
                        Ok(tracks) => editor.tracks.extend(tracks),
                        Err(_) => editor.failed.push(provider),
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn load_track(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.lyrics else {
            return;
        };
        let Some(track) = editor.tracks.get(index).cloned() else {
            return;
        };
        if editor.loading.is_some() || !enabled_sources(&self.runtime, cx).contains(&track.provider)
        {
            return;
        }
        let request = editor.request;
        let selection = editor.selection;
        let provider = track.provider;
        editor.selected = index;
        editor.loading = Some(provider);
        editor.load_failed = None;
        cx.notify();
        cx.spawn_in(window, async move |weak, cx| {
            let title = track.track_name.clone();
            let artist = track.artist_name.clone();
            let result = cx.background_spawn(async move { track.lyrics() }).await;
            weak.update_in(cx, |view, window, cx| {
                let Some(editor) = view
                    .lyrics
                    .as_mut()
                    .filter(|e| e.request == request && e.selection == selection)
                else {
                    return;
                };
                editor.loading = None;
                cx.notify();
                if view.tab != 1 || !view.runtime.search.read(cx).open {
                    return;
                }
                match result {
                    Ok(text) => {
                        editor
                            .title
                            .update(cx, |field, cx| field.set_value(title, window, cx));
                        editor
                            .text
                            .update(cx, |field, cx| field.set_value(text, window, cx));
                        editor.artist = artist;
                        view.tab = 2;
                        view.focus.focus(window, cx);
                        view.review = None;
                    }
                    Err(_) => editor.load_failed = Some(provider),
                }
            })
            .ok();
        })
        .detach();
    }
}
