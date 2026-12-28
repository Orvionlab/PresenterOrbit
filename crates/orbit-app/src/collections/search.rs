//! Library search through the native index: the runtime of `native-library-search-runtime.ts`, the helpers of
//! `collection-search-utils.ts` and `library-search-controller.ts`, and the search popover.
//!
//! The index lives in the host. The runtime sends it the presentations whenever they are replaced, and asks it
//! for the ordinals that match a query. An answer counts only while its index generation, request, and query are
//! still the current ones.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    div, prelude::*, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, KeyDownEvent,
    Render, SharedString, Subscription, Window,
};
use orbit_ui::controls::{
    input_state, list_row, range_state, ActionButton, ButtonVariant, EmptyState, InputEvent,
    InputState, RangeInput, Scrollbar, SliderState, TextInput,
};
use orbit_ui::{ActiveTheme, Translator};
use serde_json::{json, Value};

use super::document_actions::{add_entries, link_placeholder, AddMode};
use super::model::EntryKind;
use super::model::{natural_cmp, Item};
use super::selection::{select_document_item, Modifiers};
use crate::state::runtime::Runtime;
use crate::state::slices::{Anchor, Content, Selected, Source, Ui};

mod lyrics;
mod review;
use crate::output::preview::{Frames, Preview, Source as PreviewSource};
use gpui::{uniform_list, ScrollHandle, ScrollStrategy, UniformListScrollHandle};
use orbit_ui::controls::{SegmentedControl, SegmentedOption};
use std::sync::Arc;

/// What the native index answered for one query against one version of the presentations.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeResult {
    items_generation: u64,
    query: String,
    ordinals: Vec<usize>,
}

/// The search slice: the popover's own state and the bookkeeping of the native runtime.
#[derive(Default)]
pub struct Search {
    pub open: bool,
    placeholder: Option<(String, String)>,
    pub query: String,
    pub selected_item_id: String,
    pub selected_item_ids: Vec<String>,
    pub anchor: Option<usize>,
    result: Option<NativeResult>,
    session: String,
    generation: u64,
    indexed_generation: u64,
    indexed_items: Option<u64>,
    requested_key: String,
    token: u64,
}

impl Search {
    pub fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        Self {
            session: format!("gpui-{}-{nanos}", std::process::id()),
            ..Self::default()
        }
    }
}

/// `getSearchTerms`.
pub fn search_terms(query: &str) -> Vec<String> {
    query
        .trim()
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// An empty query browses the complete library, independently of index readiness.
pub fn search_results(content: &Content, search: &Search) -> Vec<Item> {
    let mut found: Vec<Item> = if search_terms(&search.query).is_empty() {
        content.items.iter().cloned().collect()
    } else if let Some(result) = search.result.as_ref().filter(|result| {
        result.query == search.query && result.items_generation == content.items_generation
    }) {
        let items: Vec<_> = content.items.iter().collect();
        result
            .ordinals
            .iter()
            .filter_map(|&i| items.get(i).copied().cloned())
            .collect()
    } else {
        return Vec::new();
    };
    found.sort_by(|a, b| natural_cmp(&a.title, &b.title));
    found
}

/// `getSelectedSearchItemIds`.
pub fn selected_result_ids(search: &Search, results: &[Item]) -> Vec<String> {
    let kept: Vec<String> = search
        .selected_item_ids
        .iter()
        .filter(|id| results.iter().any(|item| &item.id == *id))
        .cloned()
        .collect();
    if !kept.is_empty() {
        return kept;
    }
    if results
        .iter()
        .any(|item| item.id == search.selected_item_id)
    {
        return vec![search.selected_item_id.clone()];
    }
    Vec::new()
}

/// `getSelectedSearchItem`: the focused result, else the first.
pub fn focused_result<'a>(search: &Search, results: &'a [Item]) -> Option<&'a Item> {
    results
        .iter()
        .find(|item| item.id == search.selected_item_id)
        .or_else(|| results.first())
}

/// `selectSearchResult`.
pub fn select_result(
    search: &mut Search,
    results: &[Item],
    id: &str,
    index: usize,
    modifiers: Modifiers,
) {
    let ids: Vec<String> = results.iter().map(|item| item.id.clone()).collect();
    let selected = selected_result_ids(search, results);
    let anchor = search
        .anchor
        .unwrap_or(index)
        .min(ids.len().saturating_sub(1));
    search.selected_item_id = id.to_string();
    if modifiers.range {
        let (start, end) = (
            anchor.min(index),
            anchor.max(index).min(ids.len().saturating_sub(1)),
        );
        search.selected_item_ids = ids[start..=end].to_vec();
        search.anchor = Some(anchor);
    } else if modifiers.toggle {
        let next: Vec<String> = if selected.iter().any(|selected| selected == id) {
            selected
                .into_iter()
                .filter(|selected| selected != id)
                .collect()
        } else {
            selected.into_iter().chain([id.to_string()]).collect()
        };
        search.selected_item_ids = if next.is_empty() {
            vec![id.to_string()]
        } else {
            next
        };
        search.anchor = Some(index);
    } else {
        search.selected_item_ids = vec![id.to_string()];
        search.anchor = Some(index);
    }
}

/// `moveSearchSelection`.
pub fn move_selection(search: &mut Search, results: &[Item], direction: i32, extend: bool) {
    if results.is_empty() {
        return;
    }
    let ids: Vec<&str> = results.iter().map(|item| item.id.as_str()).collect();
    let current = ids.iter().position(|id| *id == search.selected_item_id);
    let next = match current {
        Some(index) => {
            (index as i64 + i64::from(direction)).clamp(0, ids.len() as i64 - 1) as usize
        }
        None if direction < 0 => ids.len() - 1,
        None => 0,
    };
    search.selected_item_id = ids[next].to_string();
    if !extend {
        search.selected_item_ids = vec![ids[next].to_string()];
        search.anchor = Some(next);
        return;
    }
    let anchor = search.anchor.unwrap_or(next).min(ids.len() - 1);
    let (start, end) = (anchor.min(next), anchor.max(next));
    search.selected_item_ids = ids[start..=end].iter().map(|id| id.to_string()).collect();
    search.anchor = Some(anchor);
}

fn change_query(search: &mut Search, query: &str) {
    if search.query != query {
        search.requested_key.clear();
        search.query = query.to_owned();
        search.selected_item_id.clear();
        search.selected_item_ids.clear();
        search.anchor = None;
    }
}

// ---- The native runtime ----

/// Reacts to a replaced library or a changed query: re-indexes, and asks for the current query.
pub fn sync(runtime: &Runtime, cx: &mut App) {
    let generation_of_items = runtime.content.read(cx).items_generation;
    let needs_index = runtime.search.read(cx).indexed_items != Some(generation_of_items);
    if needs_index {
        let items = runtime.content.read(cx).items.clone();
        let (session, replacement) = runtime.search.update(cx, |search, _| {
            search.generation += 1;
            search.indexed_generation = 0;
            search.indexed_items = Some(generation_of_items);
            search.requested_key.clear();
            search.token += 1;
            search.result = None;
            (search.session.clone(), search.generation)
        });
        let runtime = runtime.clone();
        cx.spawn(async move |cx| {
            let host = runtime.host.clone();
            let answer = cx
                .background_spawn(async move {
                    let entries = items
                        .iter()
                        .map(|item| {
                            orbit_host::library_item_search_text(&item.value).map(Value::from)
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    host.invoke(
                        "replaceLibrarySearchIndex",
                        vec![json!(session), json!(replacement), Value::Array(entries)],
                    )
                })
                .await;
            cx.update(|cx| match answer {
                Ok(answer) => {
                    let accepted = answer["ok"] == true
                        && answer["stale"] != true
                        && answer["generation"] == replacement;
                    let current = runtime.search.read(cx).generation == replacement;
                    if accepted && current {
                        runtime
                            .search
                            .update(cx, |search, _| search.indexed_generation = replacement);
                        request_current_query(&runtime, cx);
                    }
                }
                Err(error) => eprintln!("Native library search index failed: {error}"),
            });
        })
        .detach();
        return;
    }
    request_current_query(runtime, cx);
}

fn request_current_query(runtime: &Runtime, cx: &mut App) {
    let search = runtime.search.read(cx);
    if search.indexed_generation != search.generation {
        return;
    }
    if search.open && !search.query.trim().is_empty() {
        let query = search.query.clone();
        request_query(runtime, &query, cx);
    }
}

fn request_query(runtime: &Runtime, query: &str, cx: &mut App) {
    let generation = runtime.search.read(cx).generation;
    let key = format!("{generation}\0{query}");
    if runtime.search.read(cx).requested_key == key {
        return;
    }
    let (session, token) = runtime.search.update(cx, |search, _| {
        search.requested_key = key;
        search.token += 1;
        (search.session.clone(), search.token)
    });
    let (runtime, query) = (runtime.clone(), query.to_string());
    cx.spawn(async move |cx| {
        let host = runtime.host.clone();
        let asked = query.clone();
        let answer = cx
            .background_spawn(async move {
                host.invoke(
                    "searchLibraryIndex",
                    vec![json!(session), json!(generation), json!(asked)],
                )
            })
            .await;
        cx.update(|cx| match answer {
            Ok(answer) => accept_answer(&runtime, generation, token, &query, &answer, cx),
            Err(error) => eprintln!("Native library search query failed: {error}"),
        });
    })
    .detach();
}

/// An answer is the current one only while nothing it was asked about has changed.
fn accept_answer(
    runtime: &Runtime,
    generation: u64,
    token: u64,
    query: &str,
    answer: &Value,
    cx: &mut App,
) {
    let items_generation = runtime.content.read(cx).items_generation;
    runtime.search.update(cx, |search, cx| {
        if apply_answer(search, items_generation, generation, token, query, answer) {
            cx.notify();
        }
    });
}

/// Stores `answer` as the result when it answers the current index, request, and query. Returns whether it did.
pub fn apply_answer(
    search: &mut Search,
    items_generation: u64,
    generation: u64,
    token: u64,
    query: &str,
    answer: &Value,
) -> bool {
    let valid =
        answer["ok"] == true && answer["stale"] != true && answer["generation"] == generation;
    if !(valid && search.generation == generation && search.token == token && search.query == query)
    {
        return false;
    }
    search.result = Some(NativeResult {
        items_generation,
        query: query.to_string(),
        ordinals: answer["ordinals"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|n| n.as_u64().map(|n| n as usize))
                    .collect()
            })
            .unwrap_or_default(),
    });
    true
}

// ---- Actions ----

/// `openSearchResult`: closes the popover and selects the document, in the playlist when one is selected.
pub fn open_result(runtime: &Runtime, cx: &mut App, item_id: &str) {
    if item_id.is_empty() {
        return;
    }
    runtime.search.update(cx, |search, cx| {
        search.open = false;
        cx.notify();
    });
    let id = item_id.to_string();
    runtime.edit_ui(cx, |content, ui: &mut Ui| {
        if let Some(library) = content.libraries.iter().find(|l| l.item_ids.contains(&id)) {
            ui.selected_library_id = library.id.clone();
        }
        ui.selected_documents = vec![Selected {
            item_id: id.clone(),
            index: None,
        }];
        ui.selected_document_source = Some(Source::Library);
        ui.selected_document_playlist_id.clear();
        ui.document_anchor = Some(Anchor {
            source: Source::Library,
            playlist_id: String::new(),
            index: 0,
        });
        ui.selected_library_ids.clear();
        ui.playlist_anchor = None;
        ui.document_menu = None;
        let keep_playlist = !ui.selected_playlist_id.is_empty();
        select_document_item(ui, &id, keep_playlist);
    });
}

/// Whether the results can be added to the selected playlist.
fn playlist_target<'a>(content: &Content, ui: &'a Ui, search: &'a Search) -> Option<&'a str> {
    let id = search
        .placeholder
        .as_ref()
        .map_or(ui.selected_playlist_id.as_str(), |(playlist, _)| playlist);
    let playlist = content
        .playlist(id)
        .filter(|playlist| !playlist.is_folder())?;
    if let Some((_, entry_id)) = &search.placeholder {
        playlist
            .entries
            .iter()
            .any(|entry| entry.id == *entry_id && entry.kind == EntryKind::Placeholder)
            .then_some(id)
    } else {
        Some(id)
    }
}

fn add_selection_to_playlist(runtime: &Runtime, cx: &mut App, item: &str) {
    let content = runtime.content.read(cx);
    let search = runtime.search.read(cx);
    let Some(playlist) = playlist_target(content, runtime.ui.read(cx), search).map(str::to_string)
    else {
        return;
    };
    if let Some((_, entry)) = &search.placeholder {
        if !content.items.contains(item) {
            return;
        }
        let entry = entry.clone();
        link_placeholder(runtime, cx, &playlist, &entry, item).detach();
        runtime.search.update(cx, |search, cx| {
            search.open = false;
            cx.notify();
        });
    } else {
        let mut ids = selected_result_ids(search, &search_results(content, search));
        if ids.is_empty() && content.items.contains(item) {
            ids.push(item.to_owned());
        }
        if !ids.is_empty() {
            add_entries(runtime, cx, &playlist, ids, AddMode::SelectedArrangement).detach();
            runtime.search.update(cx, |search, cx| {
                search.open = false;
                cx.notify();
            });
        }
    }
}

fn scroll_panel(list: impl IntoElement, bar: impl IntoElement) -> AnyElement {
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(list)
        .child(bar)
        .into_any_element()
}

fn shortcuts(t: Translator, action: &str, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .justify_between()
        .flex_none()
        .text_size(theme.metrics.font_xs)
        .text_color(theme.colors.text_muted)
        .child(div().child(format!("{} {}", t.t("search.enter"), t.t(action))))
}

// ---- The popover ----

pub struct SearchView {
    tab: usize,
    lyrics: Option<lyrics::Editor>,
    review: Option<review::Review>,
    arr_ui: review::ImportUi,
    slides: bool,
    quick_slides: bool,
    zoom: Entity<SliderState>,
    frames: Frames,
    previews: std::collections::HashMap<usize, Entity<Preview>>,
    scroll: UniformListScrollHandle,
    grid_scroll: UniformListScrollHandle,
    text_scroll: ScrollHandle,
    cached: Option<(u64, String, Arc<Vec<Item>>)>,
    runtime: Runtime,
    input: Option<(Entity<InputState>, Subscription)>,
    focus_attempts: u32,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl SearchView {
    pub fn new(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        let zoom = range_state(1., 4., 1., 2., cx);
        let subscriptions = vec![
            cx.observe(&zoom, |_, _, cx| cx.notify()),
            cx.observe(&runtime.search, |_, _, cx| cx.notify()),
            cx.observe(&runtime.content, |_, _, cx| cx.notify()),
            cx.observe(&runtime.ui, |_, _, cx| cx.notify()),
        ];
        Self {
            runtime,
            input: None,
            tab: 0,
            lyrics: None,
            review: None,
            arr_ui: Default::default(),
            slides: false,
            quick_slides: true,
            zoom,
            frames: Frames::default(),
            previews: Default::default(),
            scroll: UniformListScrollHandle::new(),
            grid_scroll: UniformListScrollHandle::new(),
            text_scroll: ScrollHandle::new(),
            cached: None,
            focus_attempts: 6,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn sync_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.runtime.search.read(cx).open;
        if !open {
            if self.input.is_some() {
                self.remember_options(cx);
            }
            if let Some(editor) = self.lyrics.as_mut().filter(|_| self.input.is_some()) {
                editor.cancel_loading();
            }
            self.arr_ui.quick_edit = None;
            self.input = None;
            self.tab = 0;
            self.previews.clear();
            self.cached = None;
            self.scroll = UniformListScrollHandle::new();
            return;
        }
        if self.input.is_some() {
            return;
        }
        let query = self.runtime.search.read(cx).query.clone();
        let state = input_state(query, window, cx);
        let prompt = Runtime::translator(cx).t("search.placeholder.library");
        state.update(cx, |field, cx| field.set_placeholder(prompt, window, cx));
        let subscription =
            cx.subscribe_in(&state, window, |this, state, event: &InputEvent, _, cx| {
                match event {
                    InputEvent::Change => {
                        let value = state.read(cx).value().to_string();
                        this.change_query(&value, cx);
                    }
                    // The input consumes Enter itself, so the popover hears it here and not as a key press.
                    InputEvent::PressEnter { secondary, .. } if !secondary => this.press_enter(cx),
                    _ => {}
                }
            });
        self.input = Some((state, subscription));
        self.focus_attempts = 0;
    }

    /// The deferred popover may take another frame to receive keyboard focus.
    fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui::Focusable;
        let Some(state) = (match self.tab {
            0 => self.input.as_ref().map(|(state, _)| state),
            1 => self.lyrics.as_ref().map(|e| &e.query),
            _ => None,
        }) else {
            return;
        };
        if self.focus_attempts >= 6 || state.read(cx).focus_handle(cx).is_focused(window) {
            self.focus_attempts = 6;
            return;
        }
        self.focus_attempts += 1;
        state.clone().update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn change_query(&mut self, value: &str, cx: &mut Context<Self>) {
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        let runtime = self.runtime.clone();
        runtime.search.update(cx, |search, cx| {
            change_query(search, value);
            cx.notify();
        });
    }

    fn press_enter(&mut self, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let results = self.results(cx);
        let focused = focused_result(runtime.search.read(cx), &results).map(|item| item.id.clone());
        let Some(id) = focused else { return };
        if runtime.search.read(cx).placeholder.is_some() {
            add_selection_to_playlist(&runtime, cx, &id);
        } else {
            open_result(&runtime, cx, &id);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab >= 2
            && self
                .lyrics
                .as_ref()
                .is_some_and(|e| e.picker.read(cx).is_open())
        {
            return;
        }
        if self.arr_ui.quick_edit.is_some() {
            return;
        }
        let key = event.keystroke.key.as_str();
        if key == "escape"
            && self.tab == 2
            && self
                .lyrics
                .as_mut()
                .is_some_and(|editor| std::mem::take(&mut editor.show_help))
        {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let modifiers = event.keystroke.modifiers;
        if key == "enter" && (modifiers.control || modifiers.platform) {
            cx.stop_propagation();
            return;
        }
        if self.tab == 3
            && key == "a"
            && (modifiers.control || modifiers.platform)
            && self.focus.is_focused(window)
            && self.select_all_review(cx)
        {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if self.tab >= 3 {
            if key == "escape" {
                if !self.dismiss_review_overlay(cx) {
                    self.back_to_song(window, cx);
                }
                cx.stop_propagation();
            }
            return;
        }
        if self.tab == 1 && self.online_key(key, event.is_held, window, cx) {
            cx.stop_propagation();
            return;
        }
        if key == "enter" && (self.tab == 0 || (self.tab == 2 && self.focus.is_focused(window))) {
            if !event.is_held {
                if self.tab == 0 {
                    self.press_enter(cx);
                } else {
                    self.next_song(window, cx);
                }
            }
            cx.stop_propagation();
            return;
        }
        if event.keystroke.key != "escape"
            && (self.tab != 0 || !matches!(event.keystroke.key.as_str(), "up" | "down"))
        {
            return;
        }
        let runtime = self.runtime.clone();
        match event.keystroke.key.as_str() {
            "escape" => {
                runtime.search.update(cx, |search, cx| {
                    search.open = false;
                    cx.notify();
                });
                cx.stop_propagation();
            }
            key @ ("up" | "down") => {
                let results = self.results(cx);
                let direction = if key == "down" { 1 } else { -1 };
                let extend = event.keystroke.modifiers.shift
                    && runtime.search.read(cx).placeholder.is_none();
                runtime.search.update(cx, |search, cx| {
                    move_selection(search, &results, direction, extend);
                    if let Some(index) = results
                        .iter()
                        .position(|item| item.id == search.selected_item_id)
                    {
                        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
                    }
                    cx.notify();
                });
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn results(&mut self, cx: &App) -> Arc<Vec<Item>> {
        let content = self.runtime.content.read(cx);
        let search = self.runtime.search.read(cx);
        if !search.query.trim().is_empty()
            && !search.result.as_ref().is_some_and(|r| {
                r.query == search.query && r.items_generation == content.items_generation
            })
        {
            return Arc::default();
        }
        if let Some((generation, query, items)) = &self.cached {
            if *generation == content.items_generation && *query == search.query {
                return items.clone();
            }
        }
        let items = Arc::new(search_results(content, search));
        self.cached = Some((
            content.items_generation,
            search.query.clone(),
            items.clone(),
        ));
        items
    }

    fn song_footer(&self, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let m = theme.metrics;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(m.space_sm)
            .border_t_1()
            .border_color(theme.colors.border)
            .pt(m.space_sm)
    }

    fn preview_controls(&self, t: Translator, cx: &mut Context<Self>) -> gpui::Div {
        let active = if self.tab == 2 {
            self.quick_slides
        } else {
            self.slides
        };
        let m = cx.theme().metrics;
        let weak = cx.weak_entity();
        let mode = SegmentedControl::new(
            "search-view",
            t.t("search.results"),
            vec![
                SegmentedOption::icon(false, "letter-t", t.t("search.text")),
                SegmentedOption::icon(true, "layout-grid", t.t("search.slides")),
            ],
            active,
        )
        .on_change(move |slides, _, cx| {
            weak.update(cx, |this, cx| {
                if this.tab == 2 {
                    this.quick_slides = slides;
                } else {
                    this.slides = slides;
                }
                cx.notify();
            })
            .ok();
        });

        div()
            .flex()
            .gap(m.control_gap)
            .items_center()
            .child(mode)
            .children(active.then(|| {
                div()
                    .w(m.control_height * 3.)
                    .child(RangeInput::new(&self.zoom).label(t.t("cue.reflowPreviewSize")))
            }))
    }

    fn grid(
        &self,
        item: Item,
        layout: Option<Value>,
        width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = cx.theme().metrics;

        let len = item.value["slides"].as_array().map_or(0, Vec::len);
        let columns = 5 - self.zoom.read(cx).value().end() as usize;
        let gap = if self.tab == 3 {
            m.panel_padding
        } else {
            m.space_sm
        };
        let edge = if self.tab == 3 {
            m.space_snug
        } else {
            gpui::Pixels::ZERO
        };
        let width = width - m.scrollbar_width() - m.space_xs - edge * 2.;
        let tile_width = (width - gap * (columns - 1) as f32) / columns as f32;
        let slide = &item.value["slides"][0];
        let theme = layout
            .as_ref()
            .or_else(|| slide.get("presentationThemeSnapshot"));
        let (slide_width, slide_height) = orbit_host::authoring::slide_size(slide, theme);
        let ratio = (slide_height / slide_width) as f32;
        let row_height = tile_width * ratio + m.row_height + gap;
        let list = uniform_list(
            SharedString::from(format!("search-slides-{}-{columns}", item.id)),
            len.div_ceil(columns),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                // GPUI measures row zero separately before requesting the visible rows.
                if range != (0..1) {
                    this.previews
                        .retain(|i, _| *i < columns || range.contains(&(*i / columns)));
                }
                range
                    .map(|r| {
                        let mut row = div()
                            .flex()
                            .w(width + edge * 2.)
                            .px(edge)
                            .gap(gap)
                            .h(row_height)
                            .pt(edge)
                            .pb(gap - edge);
                        for i in r * columns..(r + 1) * columns {
                            let tile = if i < len {
                                this.slide(&item, i, layout.as_ref(), cx)
                            } else {
                                div()
                            };
                            let tile = tile.flex_none().w(tile_width);
                            if this.tab == 3 && i < len {
                                row = row.child(this.review_tile(
                                    tile,
                                    i,
                                    &item.value["slides"][i],
                                    cx,
                                ));
                            } else {
                                row = row.child(tile);
                            }
                        }
                        row
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.grid_scroll)
        .flex_1()
        .min_h_0();
        scroll_panel(
            list,
            Scrollbar::vertical("search-grid-scroll", &self.grid_scroll),
        )
    }

    fn slide(
        &mut self,
        item: &Item,
        index: usize,
        layout: Option<&Value>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let m = cx.theme().metrics;
        let theme = *cx.theme();
        let mut row = div().relative().h_full().bg(theme.colors.preview_matte_bg);
        let mut label = String::new();
        let mut id = String::new();
        let mut color = orbit_ui::theme::CUE_UNGROUPED;
        if let Some(snapshot) = self.runtime.output.read(cx).snapshot.clone() {
            if let Some(slides) = item.value["slides"].as_array() {
                id = crate::cues::model::effective_group(slides, index);
                let group = &snapshot["groupSettings"][&id];
                let (name, strip) = crate::cues::model::group_style(&id, group, slides, cx);
                color = strip;
                if (index == 0 || orbit_host::authoring::slide_group_id(&slides[index]).is_some())
                    && !id.is_empty()
                    && id != orbit_host::authoring::NO_GROUP
                {
                    label.push_str(name);
                }
            }
            let revision = self.runtime.content.read(cx).items_generation;
            let (source_item, source_index, key) = if let Some(layout) = layout {
                use std::hash::{DefaultHasher, Hash, Hasher};
                // Attach only the visible page's layout, as creation does for each saved slide.
                let mut slide = item.value["slides"][index].clone();
                slide["presentationThemeSnapshot"] = layout.clone();
                let mut hash = DefaultHasher::new();
                slide.hash(&mut hash);
                item.title.hash(&mut hash);
                let mut page = item.clone();
                page.value = crate::collections::model::ItemValue::new(
                    json!({"id":item.id,"title":item.title,"slides":[slide]}),
                );
                (page, 0, format!("quick-slide:{:x}", hash.finish()))
            } else {
                (
                    item.clone(),
                    index,
                    format!("search:{}:{index}:{revision}", item.id),
                )
            };
            let source = PreviewSource::Cue {
                key,
                snapshot,
                item: source_item,
                index: source_index,
                edited_text: None,
                playlist_id: String::new(),
                transparent: false,
            };
            let preview = self.previews.entry(index).or_insert_with(|| {
                cx.new(|cx| {
                    Preview::search_thumbnail(self.runtime.host.clone(), self.frames.clone(), cx)
                })
            });
            preview.update(cx, |view, cx| {
                view.set_source(
                    Some(source),
                    Some(crate::output::view::screen_size(
                        &item.value["slides"][index],
                    )),
                    revision,
                    cx,
                )
            });
            row = row.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .bottom(m.row_height)
                    .child(preview.clone()),
            );
        }
        let slide = &item.value["slides"][index];
        row.child(
            div()
                .absolute()
                .top(m.space_sm)
                .left(m.space_sm)
                .flex()
                .items_center()
                .gap(m.space_2xs)
                .when_some(slide["shortcut"].as_str(), |row, key| {
                    row.child(crate::cues::shortcut_badge(key, cx))
                })
                .children(crate::cues::timer_badge(slide, cx)),
        )
        .border_1()
        .border_color(color)
        .child(
            crate::cues::cue_footer(
                &item.value["slides"][index],
                index,
                &id,
                label,
                color,
                false,
                cx,
            )
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .text_color(theme.colors.accent_text),
        )
    }

    fn source_detail(content: &Content, item: &Item, t: Translator) -> String {
        let mut titles: Vec<String> = Vec::new();
        for library in content
            .libraries
            .iter()
            .filter(|l| l.item_ids.contains(&item.id))
        {
            if !library.title.is_empty() && !titles.contains(&library.title) {
                titles.push(library.title.clone());
            }
        }
        match titles.len() {
            0 => t.t("search.source.library"),
            1 | 2 => titles.join(", "),
            more => format!("{} +{}", titles[..2].join(", "), more - 2),
        }
    }

    fn slide_detail(item: &Item, t: Translator) -> String {
        let count = item.value["slides"].as_array().map_or(0, Vec::len);
        if count == 1 {
            t.t("search.slideCount.one")
        } else {
            t.format("search.slideCount.many", &[("count", &count.to_string())])
        }
    }

    /// `getLibraryItemPreviewText`.
    fn preview_text(item: &Item) -> String {
        let slides = item.value["slides"]
            .as_array()
            .map(|slides| {
                slides
                    .iter()
                    .map(|slide| slide["content"].as_str().unwrap_or("").trim().to_string())
                    .filter(|text| !text.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n")
            })
            .unwrap_or_default();
        if slides.is_empty() {
            item.value["operatorNotes"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_string()
        } else {
            slides
        }
    }
}

impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_input(window, cx);
        self.focus_input(window, cx);
        let Some((input, _)) = &self.input else {
            return div().into_any_element();
        };
        let input = input.clone();
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let linking = self.runtime.search.read(cx).placeholder.is_some();
        if linking {
            self.tab = 0;
        }
        let weak = cx.weak_entity();
        let tabs = SegmentedControl::new(
            "search-tabs",
            t.t("common.search"),
            vec![
                SegmentedOption::text(0, t.t("search.source.library")),
                SegmentedOption::text(1, t.t("search.online")),
                SegmentedOption::text(2, t.t("search.quick")),
            ],
            self.tab,
        )
        .on_change(move |tab, window, cx| {
            weak.update(cx, |this, cx| {
                if let Some(editor) = this.lyrics.as_mut().filter(|_| this.tab == 1 && tab != 1) {
                    editor.cancel_loading();
                }
                this.tab = tab;
                this.focus_attempts = 0;
                if tab != 0 && this.lyrics.is_none() {
                    this.lyrics = Some(lyrics::Editor::new(&this.runtime, window, cx));
                }
                if tab == 2 {
                    this.focus.focus(window, cx);
                }
                cx.notify();
            })
            .ok();
        });
        let weak = cx.weak_entity();
        let m = theme.metrics;
        let viewport = window.viewport_size();
        let results = if self.tab == 0 {
            self.results(cx)
        } else {
            Arc::default()
        };
        let selection = &self.runtime.search.read(cx).selected_item_id;
        let focused = results.iter().find(|item| &item.id == selection).cloned();
        let compact = self.tab == 0 && focused.is_none();
        let units = if compact {
            14.
        } else if self.tab == 1 {
            22.
        } else {
            32.
        };
        let width = (m.control_height * units).min(viewport.width - m.space_lg * 2.);
        let height = (m.control_height
            * match self.tab {
                2..=4 => 21.,
                _ => 17.,
            })
        .min(viewport.height - m.control_height * 3.);
        // Keep search below dialogs and their menus, with a transparent outside-click target.
        let panel = move |body: AnyElement| {
            let outside = div().absolute().inset_0().occlude().capture_any_mouse_down(
                move |_, window, cx| {
                    if window.has_active_prompt() {
                        return;
                    }
                    let _ = weak.update(cx, |this, cx| {
                        if this.tab >= 3 && this.dismiss_review_overlay(cx) {
                            this.focus.focus(window, cx);
                            return;
                        }
                        if this.review.as_ref().is_some_and(|r| r.saving()) {
                            return;
                        }
                        this.runtime.search.update(cx, |search, cx| {
                            search.open = false;
                            cx.notify();
                        });
                    });
                },
            );
            gpui::deferred(
                gpui::anchored().position(gpui::Point::default()).child(
                    div()
                        .relative()
                        .w(viewport.width)
                        .h(viewport.height)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(outside)
                        .child(div().occlude().key_context("PopoverContent").child(body)),
                ),
            )
            .into_any_element()
        };
        let body = div()
            .bg(theme.colors.popover_bg)
            .border_1()
            .border_color(theme.colors.border)
            .rounded(m.radius_md)
            .shadow(theme.shadow_soft())
            .p(m.space_sm)
            .w(width)
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .id("search-body")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.key_down(event, window, cx)
            }))
            .flex()
            .flex_col()
            .gap(theme.metrics.space_sm)
            .h(height)
            .children((!linking && self.tab < 3).then_some(tabs));
        if self.tab >= 3 {
            return div()
                .child(panel(
                    body.child(self.review_page(width, t, cx))
                        .into_any_element(),
                ))
                .children(self.order_dialog(t, cx))
                .children(self.tool_element(t, cx))
                .into_any_element();
        }
        if let Some(editor) = self.lyrics.as_ref().filter(|_| self.tab != 0) {
            return panel(
                body.child(editor.render_tab(self, t, width, cx))
                    .into_any_element(),
            );
        }
        let (content, ui, search) = (
            self.runtime.content.read(cx),
            self.runtime.ui.read(cx),
            self.runtime.search.read(cx),
        );
        let selected_ids = selected_result_ids(search, &results);

        let in_playlist = playlist_target(content, ui, search).is_some();
        let can_add = in_playlist && !selected_ids.is_empty();
        let count = selected_ids.len();
        let list = if results.is_empty() {
            EmptyState::new(t.t("search.empty.noResults")).into_any_element()
        } else {
            uniform_list(
                "search-results",
                results.len(),
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|index| {
                            let item = &results[index];
                            let selected = selected_ids.contains(&item.id);
                            let id = item.id.clone();
                            let detail =
                                Self::source_detail(this.runtime.content.read(cx), item, t);
                            let items = results.clone();
                            list_row(("search-result", index), selected, cx)
                                .debug_selector(move || format!("search-result-{index}"))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(item.title.clone()),
                                )
                                .child(
                                    div()
                                        .max_w(theme.metrics.control_height * 4.)
                                        .truncate()
                                        .text_color(theme.colors.text_muted)
                                        .text_size(theme.metrics.font_xs)
                                        .child(detail),
                                )
                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                    let modifiers = if linking {
                                        Modifiers::default()
                                    } else {
                                        event.modifiers().into()
                                    };
                                    this.runtime.search.update(cx, |search, cx| {
                                        select_result(search, &items, &id, index, modifiers);
                                        cx.notify();
                                    });
                                }))
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .into_any_element()
        };
        let preview = focused.as_ref().map(|item| {
            let (open_id, add_id) = (item.id.clone(), item.id.clone());
            let text = if self.slides {
                String::new()
            } else {
                Self::preview_text(item)
            };
            let detail = format!(
                "{} · {}",
                Self::slide_detail(item, t),
                Self::source_detail(self.runtime.content.read(cx), item, t)
            );
            let mode = self.preview_controls(t, cx);
            let contents = if self.slides {
                self.grid(
                    item.clone(),
                    None,
                    width - m.control_height * 11. - m.space_sm * 5.,
                    cx,
                )
            } else {
                let text_panel = div()
                    .id(SharedString::from(format!(
                        "search-preview-text-{}",
                        item.id
                    )))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pr(m.scrollbar_width())
                    .track_scroll(&self.text_scroll)
                    .whitespace_normal()
                    .child(if text.is_empty() {
                        t.t("search.preview.empty")
                    } else {
                        text
                    });
                scroll_panel(
                    text_panel,
                    Scrollbar::vertical("search-text-scroll", &self.text_scroll),
                )
            };
            let add_label = if linking {
                t.t("placeholderLink.link")
            } else if !can_add {
                if count > 1 {
                    t.t("search.selectedInPlaylist")
                } else {
                    t.t("search.inPlaylist")
                }
            } else if count > 1 {
                t.format("search.addManyToPlaylist", &[("count", &count.to_string())])
            } else {
                t.t("search.addToPlaylist")
            };
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(theme.metrics.space_sm)
                .p(theme.metrics.space_sm)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(item.title.clone()),
                        )
                        .child(
                            div()
                                .text_color(theme.colors.text_muted)
                                .text_size(theme.metrics.font_xs)
                                .child(detail),
                        ),
                )
                .child(contents)
                .child(
                    div()
                        .flex()
                        .gap(theme.metrics.control_gap)
                        .items_center()
                        .child(mode)
                        .child(div().flex_1())
                        .children((!linking).then(|| {
                            ActionButton::new("search-open", t.t("common.open"))
                                .variant(ButtonVariant::Secondary)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    open_result(&this.runtime.clone(), cx, &open_id)
                                }))
                        }))
                        .children((linking || in_playlist).then(|| {
                            ActionButton::new("search-add", add_label)
                                .variant(if linking {
                                    ButtonVariant::Primary
                                } else {
                                    ButtonVariant::Secondary
                                })
                                .disabled(!can_add)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    add_selection_to_playlist(&this.runtime.clone(), cx, &add_id)
                                }))
                        })),
                )
                .into_any_element()
        });
        panel(
            body.child(
                TextInput::new("search-input", &input)
                    .label(SharedString::from(t.t("search.placeholder.library"))),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(theme.metrics.space_sm)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .when(compact, |el| el.flex_1().min_w_0())
                            .when(!compact, |el| {
                                el.w(m.control_height * 11.)
                                    .flex_none()
                                    .border_r_1()
                                    .border_color(theme.colors.border)
                            })
                            .child(scroll_panel(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_h_0()
                                    .pr(m.scrollbar_width())
                                    .child(list),
                                Scrollbar::vertical("search-results-scroll", &self.scroll),
                            )),
                    )
                    .children(preview),
            )
            .child(shortcuts(
                t,
                if linking {
                    "placeholderLink.link"
                } else {
                    "common.open"
                },
                cx,
            ))
            .into_any_element(),
        )
    }
}

/// `search` command: opens the popover.
pub fn open_search(runtime: &Runtime, cx: &mut App) {
    open(runtime, cx, None);
}

pub fn open_placeholder_search(runtime: &Runtime, cx: &mut App, playlist: String, entry: String) {
    open(runtime, cx, Some((playlist, entry)));
}

fn open(runtime: &Runtime, cx: &mut App, placeholder: Option<(String, String)>) {
    runtime.search.update(cx, |search, cx| {
        if !search.open {
            search.query.clear();
            search.requested_key.clear();
            search.selected_item_ids.clear();
            search.selected_item_id.clear();
            search.anchor = None;
        }
        search.placeholder = placeholder;
        search.open = true;
        cx.notify();
    });
}
