use super::*;
use crate::theme_picker::ThemePicker;
use orbit_host::lyrics::{Provider, Track};
use orbit_ui::controls::{
    growing_textarea_state, CheckboxField, Field, IconButton, Popover, Textarea, TextareaState,
};

fn source_setting(provider: Provider) -> &'static str {
    match provider {
        Provider::Genius => "lyricsSearchGenius",
        Provider::Guitar => "lyricsSearchUltimateGuitar",
        Provider::Letras => "lyricsSearchLetras",
        Provider::Lrclib => "lyricsSearchLrclib",
    }
}

fn enabled_sources(runtime: &Runtime, cx: &App) -> Vec<Provider> {
    let output = runtime.output.read(cx);
    let settings = output.settings_drafts.shown(&output.settings);
    let general = &settings["generalSettings"];
    Provider::ALL
        .into_iter()
        .filter(|&p| {
            general
                .get(source_setting(p))
                .is_none_or(|value| value == true)
        })
        .collect()
}

pub(super) type Slide = (String, Option<String>);

fn heading(line: &str) -> Option<String> {
    let label = line
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .or_else(|| line.strip_suffix(':'))?;
    let label = label
        .split(':')
        .next()?
        .trim()
        .to_lowercase()
        .replace([' ', '-'], "");
    let base = label.trim_end_matches(|c: char| c.is_ascii_digit());
    let suffix = &label[base.len()..];
    let group = match base {
        "verse" | "vers" | "couplet" => "verse",
        "chorus" | "refrein" => "chorus",
        "prechorus" | "prerefrein" => "prechorus",
        "bridge" | "brug" => "bridge",
        "intro" => "intro",
        "outro" | "ending" | "slot" => "ending",
        "tag" => "tag",
        _ => return None,
    };
    Some(if suffix.is_empty() {
        group.to_owned()
    } else {
        format!("{group}-{suffix}")
    })
}

// A blank line splits a slide. After a heading, the group continues until the next heading.
fn split(text: &str, limit: usize, auto: bool) -> Vec<Slide> {
    let mut paragraphs = Vec::new();
    let mut lines = Vec::new();
    let mut header = None;
    for line in text.lines().map(str::trim).chain([""]) {
        let next = heading(line);
        if !line.is_empty() && next.is_none() {
            lines.push(line);
            continue;
        }
        if !lines.is_empty() {
            paragraphs.push((header.take(), std::mem::take(&mut lines)));
        }
        if next.is_some() {
            header = next;
        }
    }
    let mut counts = std::collections::HashMap::new();
    for (_, lines) in &paragraphs {
        *counts.entry(lines).or_insert(0usize) += 1;
    }
    let mut verse = 0;
    let mut explicit = false;
    let mut slides = Vec::new();
    for (label, lines) in &paragraphs {
        explicit |= label.is_some();
        let mut group = if !auto {
            None
        } else if let Some(id) = label {
            Some(id.clone())
        } else if explicit {
            None
        } else if counts[lines] > 1 {
            Some("chorus".to_owned())
        } else {
            Some("verse".to_owned())
        };
        if let Some(id) = &mut group {
            if id == "verse" {
                verse += 1;
                *id = format!("verse-{verse}");
            } else if let Some(n) = id
                .strip_prefix("verse-")
                .and_then(|n| n.parse::<usize>().ok())
            {
                verse = verse.max(n.min(paragraphs.len()));
            }
        }
        for chunk in lines.chunks(limit) {
            slides.push((chunk.join("\n"), group.take()));
        }
    }
    slides
}

// The creation API numbers sections from one, in order of first appearance.
// Compare entire sections so two choruses sharing just their first slide stay distinct.
pub(super) fn arrangement(slides: &[Slide]) -> (Vec<Slide>, Vec<usize>) {
    use std::collections::{HashMap, HashSet};
    let mut master = Vec::new();
    let mut order = Vec::new();
    let mut sections = HashMap::new();
    let mut used = HashSet::new();
    let reserved: HashSet<_> = slides.iter().filter_map(|(_, id)| id.as_deref()).collect();
    for section in slides.chunk_by(|_, next| next.1.is_none()) {
        if let Some(&number) = sections.get(section) {
            order.push(number);
            continue;
        }
        let number = sections.len() + 1;
        sections.insert(section, number);
        order.push(number);
        let start = master.len();
        master.extend_from_slice(section);
        if let Some(id) = &section[0].1 {
            if used.insert(id.clone()) {
                continue;
            }
            // Orbit groups all slides with one ID together, even across intervening groups.
            let family = id.split_once('-').map_or(id.as_str(), |(base, _)| base);
            let mut suffix = 1;
            loop {
                let candidate = format!("{family}-{suffix}");
                if !reserved.contains(candidate.as_str()) && used.insert(candidate.clone()) {
                    master[start].1 = Some(candidate);
                    break;
                }
                suffix += 1;
            }
        }
    }
    (master, order)
}

pub(super) struct Editor {
    pub query: Entity<InputState>,
    pub(super) title: Entity<InputState>,
    pub(super) artist: String,
    pub(super) picker: Entity<ThemePicker>,
    pub(super) theme_id: Option<String>,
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
        let query = input_state("", window, cx);
        let prompt = Runtime::translator(cx).t("search.track");
        query.update(cx, |field, cx| field.set_placeholder(prompt, window, cx));
        let title = input_state("", window, cx);
        let text = growing_textarea_state("", 11, usize::MAX, window, cx);
        let subscriptions =
            vec![
                cx.subscribe_in(&query, window, |view, _, event: &InputEvent, window, cx| {
                    match event {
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
                        }
                        _ => {}
                    }
                }),
                cx.subscribe(&text, |_, _, _: &InputEvent, cx| cx.notify()),
                cx.subscribe(&title, |_, _, _: &InputEvent, cx| cx.notify()),
            ];
        Self {
            query,
            picker: cx.new(|cx| ThemePicker::new(runtime.clone(), "quick-theme", cx)),
            theme_id: None,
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
            limit: 4,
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
                                source_setting(provider),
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
            .pr(m.space_lg)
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
                            .pr(m.space_lg)
                            .child(
                                Textarea::new("song-text", &self.text)
                                    .label(t.t("search.lyrics"))
                                    .grow(),
                            ),
                    )
                    .child(Scrollbar::vertical("lyrics-bar", &self.lyrics_scroll)),
            )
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
        let assignment = self
            .theme_id
            .as_ref()
            .or(content.last_used_theme.as_ref())
            .cloned()
            .unwrap_or_default();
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
        let list = if slides.is_empty() {
            EmptyState::new(t.t("search.preview.empty")).into_any_element()
        } else if view.quick_slides {
            if let Some(layout) = layout {
                let (w, h) = crate::resolution::COMMON[0];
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
                    value: Arc::new(json!({"slides":pages})),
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
                .pr(m.space_lg)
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
            .disabled(title.is_empty() || slides.is_empty() || !valid)
            .on_click(cx.listener(|view, _, window, cx| view.next_song(window, cx)));
        div()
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
                            .pr(m.space_lg)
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
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(m.space_sm)
                    .child(list)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(view.preview_controls(t, cx))
                            .child(next),
                    ),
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

    fn set_source_enabled(&mut self, provider: Provider, enabled: bool, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.lyrics else {
            return;
        };
        editor.reset_query();
        editor.save_failed = false;
        let payload = json!({"generalSettings":{(source_setting(provider)):enabled}});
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
