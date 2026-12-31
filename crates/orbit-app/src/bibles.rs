//! The Bible workspace: pick a passage, see its slides, then take them live or store them as a presentation.

use crate::{
    collections::model::Item,
    output::preview::{Preview, Source},
    services::{call, choices, entries, text},
    state::runtime::{Kind, Runtime},
    state::slices::{Selected, Source as DocumentSource},
};
use gpui::{
    div, prelude::*, relative, uniform_list, AnyElement, AnyWindowHandle, Bounds, ClickEvent,
    Context, Entity, FocusHandle, Pixels, Role, ScrollHandle, SharedString, Subscription,
    UniformListScrollHandle, Window,
};
use orbit_ui::{
    controls::{
        filter_state, input_state, list_row, tooltip_text, ActionButton, ButtonVariant,
        CheckboxField, ContextMenu, Dialog, EmptyState, FilterInput, IconButton, InputEvent,
        InputState, MenuEntry, MenuItem, NativeButton, PanelHeader, Root, Scrollbar, Select,
        SelectOption, TextInput,
    },
    follow_theme, ActiveTheme, FrameSize,
};
use serde_json::{json, Value};
use std::{cell::Cell, collections::HashMap, rc::Rc};

/// `MAX_PARALLEL_TRANSLATIONS` of the host.
const MAX_TRANSLATIONS: usize = 8;
const GRID_COLUMNS: usize = 5;
/// The entry of the translation menu that opens the window with the installed Bibles.
const MANAGE: &str = "";
const REFERENCE_MODES: [&str; 4] = ["verse", "passageEach", "passageLast", "none"];

/// The windows next to the workspace.
#[derive(Clone, Copy)]
enum Pane {
    Installed,
    Public,
}

/// The requests that replace an earlier one of the same kind.
#[derive(Clone, Copy)]
enum Lane {
    Catalog,
    Books,
    Passage,
}

/// `(chapter, verse)` of both ends, in reading order.
#[derive(Clone, PartialEq)]
struct Passage {
    book: String,
    start: (u32, u32),
    end: (u32, u32),
}

impl Passage {
    /// The passage from the first chosen verse to `verse`, in either direction.
    fn extended(&self, verse: (u32, u32)) -> Self {
        Self {
            book: self.book.clone(),
            start: self.start.min(verse),
            end: self.start.max(verse),
        }
    }

    fn contains(&self, book: &str, verse: (u32, u32)) -> bool {
        self.book == book && (self.start..=self.end).contains(&verse)
    }
}

/// The slides of the chosen passage, not stored in the workspace.
struct Slides {
    item: Item,
    /// The passage index of the first verse on each slide.
    starts: Vec<u64>,
}

#[derive(Clone)]
struct TranslationDrag {
    id: String,
    label: String,
}

impl Render for TranslationDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px(theme.metrics.space_sm)
            .py(theme.metrics.space_2xs)
            .bg(theme.colors.popover_bg)
            .text_color(theme.colors.text)
            .text_size(theme.metrics.font_sm)
            .child(self.label.clone())
    }
}

/// What the view shows of the shared state; other changes do not redraw it.
#[derive(Default, PartialEq)]
struct Shown {
    live: Option<usize>,
    ready: bool,
    presentation: String,
}

pub struct Bibles {
    runtime: Runtime,
    focus: FocusHandle,
    query: Entity<InputState>,
    catalog: Vec<Value>,
    catalog_loaded: bool,
    books: Vec<Value>,
    /// The primary translation first, then the parallel ones.
    translations: Vec<String>,
    book: String,
    chapter: u32,
    passage: Option<Passage>,
    verses_per_slide: usize,
    verse_numbers: bool,
    show_translation: bool,
    reference_mode: &'static str,
    theme: String,
    /// The theme text object of each translation; empty is automatic.
    text_layers: Vec<String>,
    reference_layer: String,
    slides: Option<Slides>,
    selected: usize,
    live_mode: bool,
    results: Option<(String, Value)>,
    status: String,
    busy: bool,
    /// The window of each `Pane`, also after it closed.
    windows: [Option<AnyWindowHandle>; 2],
    /// The free Bibles with their lowercase filter text.
    public: Rc<Vec<(Value, String)>>,
    public_scroll: UniformListScrollHandle,
    installing: String,
    adding: bool,
    add_bounds: Rc<Cell<Bounds<Pixels>>>,
    grid_width: Rc<Cell<Pixels>>,
    previews: HashMap<usize, Entity<Preview>>,
    versions: [u64; 3],
    workspace: (String, u64),
    shown: Shown,
    scrolls: [ScrollHandle; 4],
    grid_scroll: UniformListScrollHandle,
}

impl Bibles {
    pub fn new(runtime: Runtime, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = input_state("", window, cx);
        let placeholder = Runtime::translator(cx).t("bible.goTo");
        query.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx)
        });
        cx.subscribe_in(&query, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit(window, cx);
            }
        })
        .detach();
        cx.observe(&runtime.output, |this, _, cx| this.follow(cx))
            .detach();
        cx.observe(&runtime.ui, |this, _, cx| this.follow(cx))
            .detach();
        cx.observe(&runtime.content, |this, _, cx| this.workspace_changed(cx))
            .detach();
        let mut this = Self {
            runtime,
            focus: cx.focus_handle(),
            query,
            catalog: Vec::new(),
            catalog_loaded: false,
            books: Vec::new(),
            translations: Vec::new(),
            book: String::new(),
            chapter: 1,
            passage: None,
            verses_per_slide: 1,
            verse_numbers: true,
            show_translation: true,
            reference_mode: "verse",
            theme: String::new(),
            text_layers: Vec::new(),
            reference_layer: String::new(),
            slides: None,
            selected: 0,
            live_mode: false,
            results: None,
            status: String::new(),
            busy: false,
            windows: [None; 2],
            public: Rc::default(),
            public_scroll: UniformListScrollHandle::new(),
            installing: String::new(),
            adding: false,
            add_bounds: Rc::default(),
            grid_width: Rc::default(),
            previews: HashMap::new(),
            versions: [0; 3],
            workspace: Default::default(),
            shown: Shown::default(),
            scrolls: Default::default(),
            grid_scroll: UniformListScrollHandle::new(),
        };
        this.workspace_changed(cx);
        this.follow(cx);
        this.manage("listBibles", vec![], cx);
        this
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let shown = Shown {
            live: self.live_index(cx),
            ready: self.runtime.output.read(cx).snapshot.is_some(),
            presentation: self.runtime.ui.read(cx).selected_library_item_id.clone(),
        };
        if shown != self.shown {
            if let Some(index) = shown.live.filter(|_| shown.live != self.shown.live) {
                self.selected = index;
                self.reveal(index, cx);
            }
            self.shown = shown;
            cx.notify();
        }
    }

    fn workspace_changed(&mut self, cx: &mut Context<Self>) {
        let content = self.runtime.content.read(cx);
        let workspace = (
            content.workspace_path.clone(),
            content.workspace.version("themes"),
        );
        if workspace == self.workspace {
            return;
        }
        if workspace.0 != self.workspace.0 {
            self.theme.clear();
            self.slides = None;
        }
        self.workspace = workspace;
        if self.layout(cx).is_none() {
            let content = self.runtime.content.read(cx);
            let assignment = crate::theme_picker::default_message_assignment(
                &content.workspace,
                &content.themes,
            );
            self.theme = roomiest_layout(&content.workspace["themes"], &assignment);
            self.reset_layers();
        }
        self.generate(false, cx);
        cx.notify();
    }

    /// The slide of this passage that is on air.
    fn live_index(&self, cx: &gpui::App) -> Option<usize> {
        let item = &self.slides.as_ref()?.item;
        let live = &self.runtime.output.read(cx).live;
        if live["liveItemId"] != item.id.as_str() {
            return None;
        }
        item.value["slides"]
            .as_array()?
            .iter()
            .position(|slide| slide["id"] == live["liveSlideId"])
    }

    /// The chosen theme layout.
    fn layout<'a>(&self, cx: &'a gpui::App) -> Option<&'a Value> {
        let (theme, slide) = self.theme.split_once("::")?;
        self.runtime.content.read(cx).workspace["themes"]
            .as_array()?
            .iter()
            .find(|entry| entry["id"] == theme)?["slides"]
            .as_array()?
            .iter()
            .find(|entry| entry["id"] == slide)
    }

    fn reset_layers(&mut self) {
        self.text_layers = vec![String::new(); self.translations.len()];
        self.reference_layer.clear();
    }

    /// Runs a host call and hands its answer to `done`, unless a newer call on the same lane replaced it.
    fn request(
        &mut self,
        lane: Lane,
        method: &'static str,
        args: Vec<Value>,
        write: bool,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static,
    ) {
        let lane = lane as usize;
        self.versions[lane] += 1;
        let version = self.versions[lane];
        self.status.clear();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = call(&runtime, cx, method, args, write).await;
            let _ = this.update(cx, |this, cx| {
                if this.versions[lane] != version {
                    return;
                }
                if lane == Lane::Catalog as usize {
                    this.busy = false;
                    this.installing.clear();
                }
                match result {
                    Ok(value) => done(this, value, cx),
                    Err(error) => this.status = error,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Changes the installed translations, then lists them again.
    fn manage(&mut self, method: &'static str, args: Vec<Value>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.request(Lane::Catalog, method, args, false, cx, |this, value, cx| {
            if value.is_array() {
                this.accept_catalog(entries(&value), cx);
            } else {
                this.manage("listBibles", vec![], cx);
            }
        });
    }

    /// Opens the window of `pane`, or brings it forward.
    fn open_pane(&mut self, pane: Pane, window: &Window, cx: &mut Context<Self>) {
        if matches!(pane, Pane::Public) {
            self.load_public(cx);
        }
        let display = window.display(cx).map(|display| display.id());
        let owner = cx.entity();
        cx.defer(move |cx| {
            let open = owner.read(cx).windows[pane as usize];
            let shown =
                open.is_some_and(|open| open.update(cx, |_, w, _| w.activate_window()).is_ok());
            if shown {
                return;
            }
            let unit = cx.theme().metrics.control_height;
            let (title, size) = match pane {
                Pane::Installed => ("bible.manage", gpui::size(unit * 20., unit * 12.)),
                Pane::Public => ("bible.addPublic", gpui::size(unit * 28., unit * 18.)),
            };
            let title = Runtime::translator(cx).t(title);
            let options = gpui::WindowOptions {
                is_resizable: true,
                window_min_size: Some(gpui::size(unit * 16., unit * 8.)),
                ..crate::imports::files::window_options(title, display, size, cx)
            };
            let bibles = owner.clone();
            let opening = cx.open_window(options, move |window, cx| {
                let view = cx.new(|cx| BibleWindow::new(pane, bibles, window, cx));
                cx.new(|cx| Root::new(view, window, cx))
            });
            cx.spawn(async move |cx| {
                let opened = opening.await;
                owner.update(cx, |this, cx| match opened {
                    Ok(opened) => {
                        if let Some(previous) = this.windows[pane as usize].replace(opened.into()) {
                            let _ = previous.update(cx, |_, window, _| window.remove_window());
                        }
                    }
                    Err(error) => {
                        this.status = error.to_string();
                        cx.notify();
                    }
                });
            })
            .detach();
        });
    }

    fn load_public(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.public.is_empty() {
            return;
        }
        self.busy = true;
        self.request(
            Lane::Catalog,
            "listPublicBibles",
            vec![],
            false,
            cx,
            |this, value, _| {
                let list = entries(&value)
                    .into_iter()
                    .map(|entry| {
                        let search = ["language", "nativeLanguage", "title", "license"]
                            .map(|key| orbit_host::search_text(&text(&entry, key)))
                            .join(" ");
                        (entry, search)
                    })
                    .collect();
                this.public = Rc::new(list);
            },
        );
    }

    fn accept_catalog(&mut self, catalog: Vec<Value>, cx: &mut Context<Self>) {
        self.catalog = catalog;
        self.catalog_loaded = true;
        let mut chosen = self.translations.clone();
        chosen.retain(|id| self.catalog.iter().any(|entry| entry["id"] == id.as_str()));
        if chosen.is_empty() {
            chosen.extend(self.catalog.first().map(|entry| text(entry, "id")));
        }
        if chosen != self.translations {
            self.choose_translations(chosen, cx);
        }
    }

    fn choose_translations(&mut self, translations: Vec<String>, cx: &mut Context<Self>) {
        let primary = translations.first().cloned();
        let changed = primary.as_ref() != self.translations.first();
        self.translations = translations;
        self.reset_layers();
        self.results = None;
        if changed || primary.is_none() {
            self.versions[Lane::Passage as usize] += 1;
        }
        let Some(primary) = primary else {
            // Answers still under way belong to the translation that was just cleared.
            self.versions[Lane::Books as usize] += 1;
            self.books.clear();
            self.slides = None;
            self.passage = None;
            return;
        };
        if !changed {
            self.generate(false, cx);
            return;
        }
        self.request(
            Lane::Books,
            "getBibleBooks",
            vec![json!(primary)],
            false,
            cx,
            |this, books, cx| {
                this.books = entries(&books);
                if this.book_entry().is_none() {
                    this.book = this
                        .books
                        .first()
                        .map(|book| text(book, "id"))
                        .unwrap_or_default();
                    this.chapter = 1;
                    this.passage = None;
                    this.slides = None;
                }
                this.generate(false, cx);
            },
        );
    }

    fn book_entry(&self) -> Option<&Value> {
        self.books
            .iter()
            .find(|book| book["id"] == self.book.as_str())
    }

    fn verses(&self, chapter: u32) -> Vec<u32> {
        self.book_entry()
            .and_then(|book| book["chapters"].as_array())
            .and_then(|chapters| chapters.iter().find(|entry| entry["number"] == chapter))
            .and_then(|chapter| chapter["verses"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|verse| u32::try_from(verse.as_u64()?).ok())
            .collect()
    }

    /// A query that ends in a chapter or verse is a reference; anything else searches the text.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().trim().to_string();
        let Some(primary) = self.translations.first().filter(|_| !query.is_empty()) else {
            return;
        };
        if !is_reference(&query) {
            self.search(query, 0, cx);
            return;
        }
        window.focus(&self.focus, cx);
        self.request(
            Lane::Passage,
            "resolveBibleReference",
            vec![json!(primary), json!(query)],
            false,
            cx,
            |this, value, cx| {
                let number = |key: &str| {
                    value[key]
                        .as_u64()
                        .and_then(|number| u32::try_from(number).ok())
                };
                this.book = text(&value, "bookId");
                let ends =
                    number("chapterStart")
                        .zip(number("chapterEnd"))
                        .and_then(|(start, end)| {
                            let first = number("verseStart")
                                .or_else(|| this.verses(start).first().copied())?;
                            let last =
                                number("verseEnd").or_else(|| this.verses(end).last().copied())?;
                            Some(((start, first), (end, last)))
                        });
                match ends {
                    Some((start, end)) => {
                        let book = this.book.clone();
                        this.choose(Passage { book, start, end }, cx);
                    }
                    None => this.status = "bible.invalidRange".into(),
                }
            },
        );
    }

    fn search(&mut self, query: String, offset: u64, cx: &mut Context<Self>) {
        let request =
            json!({"translationId": self.translations[0], "query": query, "offset": offset});
        self.request(
            Lane::Passage,
            "searchBible",
            vec![request],
            false,
            cx,
            |this, results, _| {
                this.results = Some((query, results));
                this.scrolls[3].set_offset(Default::default());
            },
        );
    }

    fn choose(&mut self, passage: Passage, cx: &mut Context<Self>) {
        self.book = passage.book.clone();
        self.chapter = passage.end.0;
        self.passage = Some(passage);
        self.results = None;
        if let Some(index) = self
            .books
            .iter()
            .position(|book| book["id"] == self.book.as_str())
        {
            // Each testament starts with a heading among the rows.
            let headings = 1 + self.books[..=index]
                .windows(2)
                .filter(|pair| pair[0]["testament"] != pair[1]["testament"])
                .count();
            self.scrolls[0].scroll_to_item(index + headings);
        }
        self.generate(true, cx);
    }

    /// The generation request of the chosen passage, once everything it needs is chosen.
    fn generation(&self) -> Option<Value> {
        let passage = self.passage.as_ref()?;
        if self.theme.is_empty() || self.translations.is_empty() {
            return None;
        }
        let optional = |id: &String| (!id.is_empty()).then(|| id.clone());
        Some(json!({
            "presentationThemeId": self.theme,
            "textLayerIds": self.text_layers.iter().map(optional).collect::<Vec<_>>(),
            "referenceLayerId": optional(&self.reference_layer),
            "passage": {
                "translationIds": self.translations, "bookId": passage.book,
                "chapterStart": passage.start.0, "chapterEnd": passage.end.0,
                "verseStart": passage.start.1, "verseEnd": passage.end.1,
            },
            "options": {
                "showVerseNumbers": self.verse_numbers,
                "versesPerSlide": (self.verses_per_slide > 0).then_some(self.verses_per_slide),
                "showTranslation": self.show_translation,
                "referenceMode": self.reference_mode,
            },
        }))
    }

    /// Builds the slides again. In live mode a new passage goes on air at its first slide, and changed settings
    /// replace the slide on air by the one with the same verse.
    fn generate(&mut self, new_passage: bool, cx: &mut Context<Self>) {
        let Some(request) = self.generation() else {
            return;
        };
        let path = self.runtime.content.read(cx).workspace_path.clone();
        self.request(
            Lane::Passage,
            "previewBiblePresentation",
            vec![json!(path), request],
            false,
            cx,
            move |this, mut value, cx| {
                let item = match Item::parse(&value["item"].take()) {
                    Ok(item) => item,
                    Err(error) => {
                        this.status = error;
                        return;
                    }
                };
                let starts = entries(&value["starts"])
                    .iter()
                    .filter_map(Value::as_u64)
                    .collect::<Vec<_>>();
                let previous = this.live_index(cx);
                let old = previous.unwrap_or(this.selected);
                let verse = this
                    .slides
                    .as_ref()
                    .filter(|_| !new_passage)
                    .and_then(|slides| slides.starts.get(old).copied())
                    .unwrap_or(0);
                this.selected = starts
                    .iter()
                    .rposition(|start| *start <= verse)
                    .unwrap_or(0);
                this.previews.clear();
                this.slides = Some(Slides { item, starts });
                this.reveal(this.selected, cx);
                if this.live_mode && (new_passage || previous.is_some()) {
                    this.take(this.selected, cx);
                }
            },
        );
    }

    fn take(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(slides) = &self.slides else {
            return;
        };
        crate::cues::actions::take_unsaved(&self.runtime, &slides.item, index, cx);
    }

    fn click_slide(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = index;
        if self.live_mode {
            self.take(index, cx);
        }
        cx.notify();
    }

    fn click_verse(&mut self, verse: u32, extend: bool, cx: &mut Context<Self>) {
        let point = (self.chapter, verse);
        let passage = self
            .passage
            .as_ref()
            .filter(|passage| extend && passage.book == self.book)
            .map_or_else(
                || Passage {
                    book: self.book.clone(),
                    start: point,
                    end: point,
                },
                |passage| passage.extended(point),
            );
        self.choose(passage, cx);
    }

    fn current_presentation(&self, cx: &gpui::App) -> Option<Item> {
        let content = self.runtime.content.read(cx);
        content
            .items
            .get(&self.runtime.ui.read(cx).selected_library_item_id)
            .cloned()
    }

    fn add_to_current(&mut self, cx: &mut Context<Self>) {
        let (Some(slides), Some(item)) = (&self.slides, self.current_presentation(cx)) else {
            return;
        };
        let after = item.value["slides"]
            .as_array()
            .and_then(|slides| slides.last())
            .map_or(Value::Null, |slide| slide["id"].clone());
        let operation = crate::cues::actions::paste_operation(
            &after,
            slides.item.value["slides"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default(),
        );
        let saved = self.runtime.save_checked(
            cx,
            Kind::Library,
            json!({"type":"mutateItem","itemId":item.id,"operation":operation}),
        );
        let added =
            Runtime::translator(cx).format("bible.addedTo", &[("presentation", &item.title)]);
        cx.spawn(async move |this, cx| {
            if saved.await {
                let _ = this.update(cx, |this, cx| {
                    this.runtime.status.update(cx, |status, cx| {
                        status.message = added;
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    fn create(&mut self, library: String, playlist: String, cx: &mut Context<Self>) {
        let Some(request) = self.generation() else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        let path = self.runtime.content.read(cx).workspace_path.clone();
        let destination = json!({"libraryId": library,
        "playlistId": (!playlist.is_empty()).then(|| playlist.clone()),
        "afterId": crate::collections::document_actions::active_entry_id(
            self.runtime.content.read(cx),
            self.runtime.ui.read(cx),
            &playlist,
        )});
        self.request(
            Lane::Catalog,
            "createBiblePresentation",
            vec![json!(path), request, destination],
            true,
            cx,
            move |this, answer, cx| {
                let id = text(&answer, "itemId");
                let index = this
                    .runtime
                    .content
                    .read(cx)
                    .playlist(&playlist)
                    .and_then(|list| {
                        list.entries
                            .iter()
                            .position(|entry| entry.id == text(&answer, "playlistEntryId"))
                    });
                // The shell returns to the presentation when the selection changes.
                this.runtime.ui.update(cx, |ui, cx| {
                    ui.selected_library_id = library.clone();
                    ui.selected_library_ids = vec![library];
                    ui.selected_library_item_id = id.clone();
                    ui.selected_playlist_id = playlist.clone();
                    ui.selected_playlist_ids = if playlist.is_empty() {
                        vec![]
                    } else {
                        vec![playlist.clone()]
                    };
                    ui.selected_documents = vec![Selected { item_id: id, index }];
                    ui.selected_document_source = Some(if index.is_some() {
                        DocumentSource::Playlist
                    } else {
                        DocumentSource::Library
                    });
                    ui.selected_document_playlist_id = playlist;
                    ui.library_anchor = None;
                    ui.playlist_anchor = None;
                    ui.document_anchor = None;
                    cx.notify();
                });
            },
        );
    }

    /// Moves a translation to the place of another one.
    fn move_translation(&mut self, id: &str, target: usize, cx: &mut Context<Self>) {
        let mut ids = self
            .catalog
            .iter()
            .map(|entry| text(entry, "id"))
            .collect::<Vec<_>>();
        let Some(source) = ids.iter().position(|entry| entry == id) else {
            return;
        };
        if source == target || target >= ids.len() {
            return;
        }
        let moved = ids.remove(source);
        ids.insert(target, moved);
        self.manage("reorderBibles", vec![json!(ids)], cx);
    }

    fn columns(&self, cx: &gpui::App) -> usize {
        let tile = cx.theme().metrics.font_md * 18.;
        ((self.grid_width.get() / tile) as usize).max(1)
    }

    fn reveal(&self, index: usize, cx: &gpui::App) {
        self.grid_scroll
            .scroll_to_item(index / self.columns(cx), gpui::ScrollStrategy::Nearest);
    }

    fn books_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let t = Runtime::translator(cx);
        let mut rows = div()
            .id("bible-books")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scrolls[0]);
        let mut testament = &Value::Null;
        for book in &self.books {
            if &book["testament"] != testament {
                testament = &book["testament"];
                rows = rows.child(PanelHeader::new(t.t(match testament.as_str() {
                    Some("old") => "bible.oldTestament",
                    Some("new") => "bible.newTestament",
                    _ => "bible.otherBooks",
                })));
            }
            let id = text(book, "id");
            let name = text(book, "name");
            let selected = id == self.book;
            rows = rows.child(
                NativeButton::new(SharedString::from(format!("bible-book-{id}")))
                    .accessibility_label(name.clone())
                    .w_full()
                    .h(theme.metrics.row_height)
                    .focus_visible(|style| style.bg(theme.colors.control_bg_hover))
                    .child(
                        list_row(
                            SharedString::from(format!("bible-book-row-{id}")),
                            selected,
                            cx,
                        )
                        .cursor_pointer()
                        .child(div().truncate().line_height(relative(1.25)).child(name)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.book != id {
                            this.book = id.clone();
                            this.chapter = 1;
                            for scroll in &this.scrolls[1..3] {
                                scroll.set_offset(Default::default());
                            }
                            cx.notify();
                        }
                    })),
            );
        }
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(theme.metrics.font_sm * 13.)
            .min_h_0()
            .border_r_1()
            .border_color(theme.colors.border)
            .child(rows)
            .child(Scrollbar::vertical("bible-books-scroll", &self.scrolls[0]))
    }

    fn number_cell(
        &self,
        id: String,
        number: u32,
        label: String,
        selected: bool,
        cx: &mut Context<Self>,
        click: impl Fn(&mut Self, &ClickEvent, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let theme = *cx.theme();
        NativeButton::new(SharedString::from(id))
            .accessibility_label(label)
            .selected(selected)
            .flex_none()
            .w(theme.metrics.control_height * 1.15)
            .h(theme.metrics.control_height_compact)
            .rounded(theme.metrics.radius_sm)
            .border_1()
            .border_color(theme.colors.control_border)
            .bg(if selected {
                theme.colors.selected
            } else {
                theme.colors.control_bg
            })
            .text_size(theme.metrics.font_sm)
            .text_color(if selected {
                theme.colors.accent_text
            } else {
                theme.colors.text
            })
            .cursor_pointer()
            .when(!selected, |cell| {
                cell.hover(|style| style.bg(theme.colors.control_bg_hover))
            })
            .focus_visible(|style| style.border_color(theme.colors.focus_ring))
            .child(number.to_string())
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                // The arrow keys step through the live slides again once the search field loses focus.
                window.focus(&this.focus, cx);
                click(this, event, cx);
            }))
    }

    fn numbers_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let t = Runtime::translator(cx);
        let chapters = self
            .book_entry()
            .map(|book| entries(&book["chapters"]))
            .unwrap_or_default();
        let grid = |id: &'static str, scroll: &ScrollHandle| {
            div()
                .id(id)
                .flex()
                .flex_wrap()
                .content_start()
                .gap(theme.metrics.space_xs)
                .p(theme.metrics.space_sm)
                .overflow_y_scroll()
                .track_scroll(scroll)
        };
        let book = self
            .book_entry()
            .map(|book| text(book, "name"))
            .unwrap_or_default();
        let chapter_cells = chapters
            .iter()
            .filter_map(|chapter| u32::try_from(chapter["number"].as_u64()?).ok())
            .map(|number| {
                self.number_cell(
                    format!("bible-chapter-{number}"),
                    number,
                    format!("{book} {number}"),
                    number == self.chapter,
                    cx,
                    move |this, _, cx| {
                        this.chapter = number;
                        this.scrolls[2].set_offset(Default::default());
                        cx.notify();
                    },
                )
                .into_any_element()
            })
            .collect::<Vec<_>>();
        let verse_cells = self
            .verses(self.chapter)
            .into_iter()
            .map(|number| {
                let selected = self
                    .passage
                    .as_ref()
                    .is_some_and(|passage| passage.contains(&self.book, (self.chapter, number)));
                self.number_cell(
                    format!("bible-verse-{number}"),
                    number,
                    format!("{book} {}:{number}", self.chapter),
                    selected,
                    cx,
                    move |this, event, cx| this.click_verse(number, event.modifiers().shift, cx),
                )
                .into_any_element()
            })
            .collect::<Vec<_>>();
        let columns = GRID_COLUMNS as f32;
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(theme.metrics.control_height * 1.15 * columns
                + theme.metrics.space_xs * (columns - 1.)
                + theme.metrics.space_lg * 2.)
            .min_h_0()
            .border_r_1()
            .border_color(theme.colors.border)
            .child(
                PanelHeader::new(t.t("bible.chapter")).action(
                    div()
                        .text_color(theme.colors.text_muted)
                        .child(book.clone()),
                ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .max_h(gpui::relative(0.45))
                    .child(grid("bible-chapters", &self.scrolls[1]).children(chapter_cells))
                    .child(Scrollbar::vertical(
                        "bible-chapters-scroll",
                        &self.scrolls[1],
                    )),
            )
            .child(PanelHeader::new(t.t("bible.verses")))
            .child(
                div()
                    .px(theme.metrics.space_sm)
                    .pt(theme.metrics.space_xs)
                    .text_size(theme.metrics.font_xs)
                    .text_color(theme.colors.text_muted)
                    .child(t.t("bible.rangeHint")),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        grid("bible-verses", &self.scrolls[2])
                            .max_h_full()
                            .children(verse_cells),
                    )
                    .child(Scrollbar::vertical("bible-verses-scroll", &self.scrolls[2])),
            )
    }

    fn search_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let t = Runtime::translator(cx);
        let translations = |skip: Option<&String>| {
            self.catalog
                .iter()
                .map(|entry| (text(entry, "id"), entry))
                .filter(|(id, _)| Some(id) != skip)
                .map(|(id, entry)| {
                    SelectOption::new(
                        id,
                        format!("{} — {}", text(entry, "abbreviation"), text(entry, "name")),
                    )
                })
                .collect::<Vec<_>>()
        };
        let primary = self.translations.first().cloned();
        let parallel = self
            .translations
            .iter()
            .skip(1)
            .cloned()
            .collect::<Vec<_>>();
        let parallel_label = if parallel.is_empty() {
            t.t("bible.parallel")
        } else {
            parallel
                .iter()
                .map(|id| self.abbreviation(id))
                .collect::<Vec<_>>()
                .join(" / ")
        };
        let (owner, other) = (cx.weak_entity(), cx.weak_entity());
        let mut primary_options = translations(None);
        primary_options
            .push(SelectOption::new(MANAGE.to_string(), t.t("bible.manage")).separator_before());
        let picker = || div().flex_none().w(theme.metrics.font_md * 10.);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme.metrics.control_gap)
            .px(theme.metrics.panel_gap)
            .py(theme.metrics.space_sm)
            .border_b_1()
            .border_color(theme.colors.border)
            .child(
                picker().child(
                    Select::new("bible-translation", primary_options, primary.clone())
                        .label(t.t("bible.primaryTranslation"))
                        .value_label(primary.as_deref().map(|id| self.abbreviation(id)))
                        .scrollbar(14)
                        .on_change(move |id: String, window, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                if id == MANAGE {
                                    this.open_pane(Pane::Installed, window, cx);
                                    return;
                                }
                                let mut chosen = this.translations.clone();
                                chosen.retain(|entry| entry != &id);
                                // The new primary translation takes the place of the old one.
                                if !this.translations.contains(&id) && !chosen.is_empty() {
                                    chosen.remove(0);
                                }
                                chosen.insert(0, id);
                                this.choose_translations(chosen, cx);
                            });
                        }),
                ),
            )
            .when(self.catalog.len() > 1, |bar| {
                bar.child(
                    picker().child(
                        Select::new("bible-parallel", translations(primary.as_ref()), None)
                            .label(t.t("bible.parallelTranslations"))
                            .multiple(parallel)
                            .value_label(Some(parallel_label))
                            .scrollbar(14)
                            .on_change(move |id: String, _, cx| {
                                let _ = other.update(cx, |this, cx| {
                                    let mut chosen = this.translations.clone();
                                    if chosen.contains(&id) {
                                        chosen.retain(|entry| entry != &id);
                                    } else if chosen.len() < MAX_TRANSLATIONS {
                                        chosen.push(id);
                                    } else {
                                        return;
                                    }
                                    this.choose_translations(chosen, cx);
                                });
                            }),
                    ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(TextInput::new("bible-query", &self.query).label(t.t("bible.goTo"))),
            )
    }

    fn abbreviation(&self, id: &str) -> String {
        self.catalog
            .iter()
            .find(|entry| entry["id"] == id)
            .map(|entry| text(entry, "abbreviation"))
            .unwrap_or_default()
    }

    fn title(&self) -> String {
        let Some(slides) = &self.slides else {
            return String::new();
        };
        let names = self
            .translations
            .iter()
            .map(|id| self.abbreviation(id))
            .collect::<Vec<_>>()
            .join(" / ");
        format!("{} ({names})", slides.item.title)
    }

    fn options_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = *cx.theme();
        let t = Runtime::translator(cx);
        let row = || {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(theme.metrics.panel_gap)
                .gap_y(theme.metrics.space_xs)
                .px(theme.metrics.panel_gap)
                .py(theme.metrics.space_snug)
                .border_b_1()
                .border_color(theme.colors.border)
        };
        let labeled = |label: String, control: AnyElement| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(theme.metrics.space_snug)
                .text_size(theme.metrics.font_sm)
                .child(label)
                .child(control)
        };
        let owner = cx.weak_entity();
        let set = move |change: fn(&mut Self, String)| {
            let owner = owner.clone();
            move |value: String, _: &mut Window, cx: &mut gpui::App| {
                let _ = owner.update(cx, |this, cx| {
                    change(this, value);
                    this.generate(false, cx);
                    cx.notify();
                });
            }
        };
        let check = |id: &'static str,
                     label: String,
                     value: bool,
                     change: fn(&mut Self, bool),
                     cx: &mut Context<Self>| {
            let owner = cx.weak_entity();
            CheckboxField::new(id, label, value)
                .compact()
                .on_change(move |on, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        change(this, on);
                        this.generate(false, cx);
                        cx.notify();
                    });
                })
        };
        let live_mode = self.live_mode;
        let live = div()
            .id("bible-live-tip")
            .flex_none()
            .tooltip(tooltip_text(t.t("bible.liveModeHint")))
            .child(
                ActionButton::new("bible-live", t.t("bible.liveMode"))
                    .compact()
                    .icon("circle")
                    .variant(if live_mode {
                        ButtonVariant::Live
                    } else {
                        ButtonVariant::Secondary
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.live_mode = !this.live_mode;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    })),
            );
        let per_slide = std::iter::once(SelectOption::new(
            "0".to_string(),
            t.t("bible.versesPerSlideAuto"),
        ))
        .chain((1..=6).map(|count| SelectOption::new(count.to_string(), count.to_string())))
        .collect();
        let modes = REFERENCE_MODES
            .iter()
            .map(|mode| {
                SelectOption::new(
                    (*mode).to_string(),
                    t.t(&format!("bible.referenceMode.{mode}")),
                )
            })
            .collect();
        let current = self.current_presentation(cx);
        let ready = self.slides.is_some() && !self.busy;
        let bounds = self.add_bounds.clone();
        let add = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .ml_auto()
            .child(
                gpui::canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .id("bible-add-tip")
                    .when_some(current.as_ref(), |button, item| {
                        button.tooltip(tooltip_text(item.title.clone()))
                    })
                    .child(
                        ActionButton::new("bible-add-current", t.t("bible.addToCurrent"))
                            .compact()
                            .variant(ButtonVariant::Secondary)
                            .disabled(!ready || current.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.add_to_current(cx))),
                    ),
            )
            .child(
                IconButton::new("bible-add-menu", "chevron-down", t.t("bible.addMenu"))
                    .variant(ButtonVariant::Primary)
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.adding = true;
                        cx.notify();
                    })),
            );
        let first = row()
            .when(self.slides.is_some(), |row| {
                row.child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.colors.text_strong)
                        .child(self.title()),
                )
            })
            .child(live)
            .child(labeled(
                t.t("bible.versesPerSlide"),
                Select::new(
                    "bible-per-slide",
                    per_slide,
                    self.verses_per_slide.to_string(),
                )
                .compact()
                .label(t.t("bible.versesPerSlide"))
                .on_change(set(|this, value| {
                    if let Ok(count) = value.parse() {
                        this.verses_per_slide = count;
                    }
                }))
                .into_any_element(),
            ))
            .child(check(
                "bible-numbers",
                t.t("bible.verseNumbers"),
                self.verse_numbers,
                |this, on| this.verse_numbers = on,
                cx,
            ))
            .child(labeled(
                t.t("bible.reference"),
                Select::new(
                    "bible-reference-mode",
                    modes,
                    self.reference_mode.to_string(),
                )
                .compact()
                .label(t.t("bible.referenceMode"))
                .on_change(set(|this, value| {
                    if let Some(mode) = REFERENCE_MODES.iter().find(|mode| **mode == value) {
                        this.reference_mode = mode;
                    }
                }))
                .into_any_element(),
            ))
            .child(check(
                "bible-show-translation",
                t.t("bible.translation"),
                self.show_translation,
                |this, on| this.show_translation = on,
                cx,
            ))
            .child(add);

        let picker =
            crate::theme_picker::ThemePicker::inline(&self.runtime, "bible-theme", window, cx);
        let theme_owner = cx.weak_entity();
        picker.update(cx, |picker, _| {
            picker.compact();
            picker.sync(&self.theme, false, move |assignment, _, cx| {
                let _ = theme_owner.update(cx, |this, cx| {
                    this.theme = assignment;
                    this.reset_layers();
                    this.generate(false, cx);
                    cx.notify();
                });
            });
        });
        let layers = self
            .layout(cx)
            .map(|layout| text_objects(&layout["layers"]))
            .unwrap_or_default();
        let layer_options = |automatic: String| {
            std::iter::once(SelectOption::new(String::new(), automatic))
                .chain(
                    layers
                        .iter()
                        .map(|(id, name)| SelectOption::new(id.clone(), name.clone())),
                )
                .collect::<Vec<_>>()
        };
        let mut second = row().child(labeled(
            t.t("bible.presentationTheme"),
            picker.into_any_element(),
        ));
        for (index, id) in self.translations.iter().enumerate() {
            let label = if self.translations.len() == 1 {
                t.t("bible.verseText")
            } else {
                self.abbreviation(id)
            };
            let owner = cx.weak_entity();
            second = second.child(labeled(
                label.clone(),
                Select::new(
                    SharedString::from(format!("bible-layer-{index}")),
                    layer_options(t.t("bible.textLayerAuto")),
                    self.text_layers.get(index).cloned(),
                )
                .compact()
                .label(label)
                .on_change(move |value: String, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        if let Some(layer) = this.text_layers.get_mut(index) {
                            *layer = value;
                        }
                        this.generate(false, cx);
                        cx.notify();
                    });
                })
                .into_any_element(),
            ));
        }
        second = second.child(labeled(
            t.t("bible.referenceText"),
            Select::new(
                "bible-reference-layer",
                layer_options(t.t("bible.referenceBand")),
                self.reference_layer.clone(),
            )
            .compact()
            .label(t.t("bible.referenceTextLayer"))
            .on_change(set(|this, value| this.reference_layer = value))
            .into_any_element(),
        ));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .child(first)
            .child(second)
    }

    fn add_menu(&self, cx: &mut Context<Self>) -> Option<ContextMenu> {
        if !self.adding {
            return None;
        }
        let t = Runtime::translator(cx);
        let content = self.runtime.content.read(cx);
        let selected = &self.runtime.ui.read(cx).selected_library_id;
        let library = content
            .library(selected)
            .or_else(|| content.libraries.first())
            .map(|library| library.id.clone());
        let entry = |label: String, library: String, playlist: String| -> MenuEntry {
            let owner = cx.weak_entity();
            MenuItem::new(label)
                .on_click(move |_, _, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.create(library.clone(), playlist.clone(), cx)
                    });
                })
                .into()
        };
        let libraries = content
            .libraries
            .iter()
            .map(|library| entry(library.title.clone(), library.id.clone(), String::new()))
            .collect::<Vec<_>>();
        let playlists = content
            .playlists
            .iter()
            .filter(|playlist| playlist.kind != "folder")
            .filter_map(|playlist| {
                Some(entry(
                    playlist.title.clone(),
                    library.clone()?,
                    playlist.id.clone(),
                ))
            })
            .collect::<Vec<_>>();
        let bounds = self.add_bounds.get();
        let close = cx.weak_entity();
        Some(
            ContextMenu::new(
                "bible-add",
                bounds.bottom_left(),
                vec![
                    MenuEntry::Header(t.t("bible.newPresentation").into()),
                    MenuEntry::Submenu {
                        label: t.t("bible.inLibrary").into(),
                        disabled: libraries.is_empty(),
                        entries: libraries,
                    },
                    MenuEntry::Submenu {
                        label: t.t("bible.inPlaylist").into(),
                        disabled: playlists.is_empty(),
                        entries: playlists,
                    },
                ],
                move |_, _, cx| {
                    let _ = close.update(cx, |this, cx| {
                        this.adding = false;
                        cx.notify();
                    });
                },
            )
            .attached_to(bounds),
        )
    }

    fn slide_grid(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let count = self.slides.as_ref().map_or(0, |slides| slides.starts.len());
        if count == 0 {
            return EmptyState::new(Runtime::translator(cx).t("bible.chooseVerse"))
                .into_any_element();
        }
        let columns = self.columns(cx);
        let gap = theme.metrics.panel_gap;
        let list = uniform_list(
            "bible-slides",
            count.div_ceil(columns),
            cx.processor(move |this, rows: std::ops::Range<usize>, _, cx| {
                let visible = rows.start * columns..rows.end * columns;
                // The list also asks for the first row alone, in every frame, to measure it.
                if rows != (0..1) {
                    this.previews
                        .retain(|index, _| *index < columns || visible.contains(index));
                }
                rows.map(|row| {
                    let mut line = div().flex().w_full().gap(gap).px(gap).pt(gap);
                    for index in row * columns..(row + 1) * columns {
                        line = line.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .children((index < count).then(|| this.tile(index, cx))),
                        );
                    }
                    line
                })
                .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .track_scroll(&self.grid_scroll);
        list.into_any_element()
    }

    fn tile(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let (Some(slides), snapshot) =
            (&self.slides, self.runtime.output.read(cx).snapshot.clone())
        else {
            return div().into_any_element();
        };
        let item = slides.item.clone();
        let slide = &item.value["slides"][index];
        let name = text(slide, "name");
        let size = FrameSize {
            width: slide["width"].as_f64().unwrap_or_default() as u32,
            height: slide["height"].as_f64().unwrap_or_default() as u32,
        };
        let ratio = size.width.max(1) as f32 / size.height.max(1) as f32;
        // The list measures its row height without the row width, so an aspect ratio would come out too low.
        let columns = self.columns(cx) as f32;
        let width = (self.grid_width.get() - theme.metrics.panel_gap * (columns + 1.)) / columns;
        let version = self.versions[Lane::Passage as usize];
        let preview = snapshot.map(|snapshot| {
            let (host, frames) = (self.runtime.host.clone(), self.runtime.frames.clone());
            let preview = self
                .previews
                .entry(index)
                .or_insert_with(|| cx.new(|cx| Preview::new(host, frames, cx)))
                .clone();
            preview.update(cx, |preview, cx| {
                preview.set_source(
                    Some(Source::Cue {
                        key: format!("bible:{}:{index}", item.id),
                        snapshot,
                        item: item.clone(),
                        index,
                        edited_text: None,
                        playlist_id: String::new(),
                        transparent: false,
                    }),
                    Some(size),
                    version,
                    cx,
                )
            });
            preview
        });
        let live = self.shown.live == Some(index);
        let selected = self.selected == index;
        let number = (index + 1).to_string();
        div()
            .id(("bible-slide", index))
            .debug_selector(move || format!("bible-slide-{index}"))
            .role(Role::Button)
            .aria_label(format!("{number} {name}"))
            .aria_selected(selected)
            .relative()
            .w_full()
            .rounded(theme.metrics.radius_xs)
            .bg(theme.colors.preview_matte_bg)
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(width / ratio)
                    .overflow_hidden()
                    .children(preview.map(|preview| div().absolute().size_full().child(preview))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.metrics.space_snug)
                    .h(theme.metrics.row_height)
                    .px(theme.metrics.space_snug)
                    .bg(theme.colors.surface_raised_bg)
                    .text_size(theme.metrics.font_sm)
                    .child(number)
                    .child(div().min_w_0().truncate().child(name)),
            )
            .when(selected, |tile| {
                tile.child(crate::cues::selection_frame(cx))
            })
            .when(live, |tile| {
                tile.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_2()
                        .border_color(theme.colors.live),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.click_slide(index, cx);
            }))
            .into_any_element()
    }

    fn results_list(&self, query: &str, results: &Value, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let t = Runtime::translator(cx);
        let verses = entries(&results["results"]);
        let number = |key: &str| results[key].as_u64().unwrap_or_default();
        let (offset, limit, total) = (number("offset"), number("limit"), number("total"));
        let page = |id: &'static str,
                    icon: &'static str,
                    label: String,
                    offset: Option<u64>,
                    cx: &mut Context<Self>| {
            let query = query.to_string();
            IconButton::new(id, icon, label)
                .disabled(offset.is_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(offset) = offset {
                        this.search(query.clone(), offset, cx);
                    }
                }))
        };
        let shown = t.format(
            "bible.searchPage",
            &[
                ("start", &(offset + 1).min(total).to_string()),
                ("end", &(offset + verses.len() as u64).to_string()),
                ("total", &total.to_string()),
            ],
        );
        let header = PanelHeader::new(t.t("bible.searchResults"))
            .action(div().text_color(theme.colors.text_muted).child(shown))
            .action(page(
                "bible-previous",
                "chevron-left",
                t.t("bible.previous"),
                (offset > 0).then(|| offset.saturating_sub(limit)),
                cx,
            ))
            .action(page(
                "bible-next",
                "chevron-right",
                t.t("bible.next"),
                (offset + limit < total).then_some(offset + limit),
                cx,
            ))
            .action(
                IconButton::new("bible-results-close", "x", t.t("common.close")).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.results = None;
                        cx.notify();
                    }),
                ),
            );
        if verses.is_empty() {
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(header)
                .child(EmptyState::new(t.t("bible.noSearchResults")))
                .into_any_element();
        }
        let mut list = div()
            .id("bible-results")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scrolls[3]);
        for (index, verse) in verses.into_iter().enumerate() {
            let point = (
                verse["chapter"].as_u64().unwrap_or_default() as u32,
                verse["verse"].as_u64().unwrap_or_default() as u32,
            );
            let reference = format!("{} {}:{}", text(&verse, "bookName"), point.0, point.1);
            let body = text(&verse, "text");
            let book = text(&verse, "bookId");
            list = list.child(
                NativeButton::new(("bible-result", index))
                    .accessibility_label(format!("{reference} {body}"))
                    .w_full()
                    .h_auto()
                    .justify_start()
                    .items_start()
                    .gap(theme.metrics.panel_gap)
                    .pl(theme.metrics.panel_gap)
                    .pr(theme.metrics.scrollbar_width() + theme.metrics.space_xs)
                    .py(theme.metrics.space_xs)
                    .text_size(theme.metrics.font_sm)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.colors.accent_soft))
                    .focus_visible(|style| style.bg(theme.colors.control_bg_hover))
                    .child(
                        div()
                            .flex_none()
                            .w(theme.metrics.font_sm * 12.)
                            .text_left()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(reference),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_left()
                            .line_height(relative(1.35))
                            .map(|verse| {
                                if is_right_to_left(&body) {
                                    // GPUI wraps a line from its left end, so each word flows on its own.
                                    verse
                                        .flex()
                                        .flex_row_reverse()
                                        .flex_wrap()
                                        .gap_x(theme.metrics.space_xs)
                                        .children(body.split(' ').map(|word| {
                                            // The marks keep punctuation on the right-to-left side of its word.
                                            format!("\u{200f}{word}\u{200f}")
                                        }))
                                } else {
                                    verse.child(body)
                                }
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus, cx);
                        let book = book.clone();
                        this.choose(
                            Passage {
                                book,
                                start: point,
                                end: point,
                            },
                            cx,
                        );
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(Scrollbar::vertical(
                        "bible-results-scroll",
                        &self.scrolls[3],
                    )),
            )
            .into_any_element()
    }

    fn install_actions(&self, cx: &mut Context<Self>) -> [ActionButton; 2] {
        let t = Runtime::translator(cx);
        [
            ActionButton::new("bible-import", t.t("bible.importPackage"))
                .variant(ButtonVariant::Secondary)
                .disabled(self.busy)
                .on_click(
                    cx.listener(|this, _, _, cx| this.manage("importBiblePackage", vec![], cx)),
                ),
            ActionButton::new("bible-add-public", t.t("bible.addPublic"))
                .disabled(self.busy)
                .on_click(
                    cx.listener(|this, _, window, cx| this.open_pane(Pane::Public, window, cx)),
                ),
        ]
    }

    /// The free Bibles of eBible.org, to install one by one.
    fn public_bibles(&self, filter: &Entity<InputState>, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let t = Runtime::translator(cx);
        let query = orbit_host::search_text(&filter.read(cx).value());
        let visible = self
            .public
            .iter()
            .enumerate()
            .filter(|(_, (_, search))| query.split_whitespace().all(|term| search.contains(term)))
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        let body = if self.public.is_empty() {
            div().when(self.busy, |body| {
                body.child(EmptyState::new(t.t("bible.publicLoading")))
            })
        } else if visible.is_empty() {
            div().child(EmptyState::new(t.t("bible.publicNone")))
        } else {
            div()
                .child(
                    uniform_list(
                        "bible-public-list",
                        visible.len(),
                        cx.processor(move |this, rows: std::ops::Range<usize>, _, cx| {
                            rows.map(|row| this.public_row(visible[row], cx))
                                .collect::<Vec<_>>()
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.public_scroll),
                )
                .child(Scrollbar::vertical(
                    "bible-public-scroll",
                    &self.public_scroll,
                ))
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(theme.metrics.space_sm)
            .p(theme.metrics.panel_padding)
            .child(FilterInput::new("bible-public-filter", filter).label(t.t("bible.publicFilter")))
            .child(body.relative().w_full().flex_1().min_h_0())
            .when(!self.status.is_empty(), |body| {
                body.child(self.status_line(cx))
            })
            .into_any_element()
    }

    fn public_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let t = Runtime::translator(cx);
        let entry = &self.public[index].0;
        let id = text(entry, "translationId");
        let (language, native) = (text(entry, "language"), text(entry, "nativeLanguage"));
        let language = if native == language {
            language
        } else {
            format!("{language} ({native})")
        };
        let column = |width: f32, value: String| {
            div()
                .flex_none()
                .w(theme.metrics.font_sm * width)
                .truncate()
                .text_color(theme.colors.text_muted)
                .child(value)
        };
        let installed = self.catalog.iter().any(|entry| entry["id"] == id.as_str());
        let installing = self.installing == id;
        let title = text(entry, "title");
        let request = entry.clone();
        div()
            .flex()
            .items_center()
            .gap(theme.metrics.space_sm)
            .w_full()
            .h(theme.metrics.control_height)
            .pr(theme.metrics.scrollbar_width() + theme.metrics.space_xs)
            .border_b_1()
            .border_color(theme.colors.border)
            .text_size(theme.metrics.font_sm)
            .child(
                div()
                    .flex_none()
                    .w(theme.metrics.font_sm * 16.)
                    .truncate()
                    .child(language),
            )
            .child(
                div()
                    .id(("bible-public-title", index))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .tooltip(tooltip_text(format!(
                        "{title} — {}",
                        text(entry, "copyright")
                    )))
                    .child(title.clone()),
            )
            .child(column(
                9.,
                t.t(&format!("bible.scope.{}", text(entry, "scope"))),
            ))
            .child(column(7.5, text(entry, "license")))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(theme.metrics.font_sm * 8.)
                    .child(
                        ActionButton::new(
                            ("bible-public-install", index),
                            t.t(if installed {
                                "bible.installed"
                            } else if installing {
                                "bible.installing"
                            } else {
                                "bible.install"
                            }),
                        )
                        .compact()
                        .variant(ButtonVariant::Secondary)
                        .disabled(self.busy || installed)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.manage("installPublicBible", vec![request.clone()], cx);
                            this.installing = id.clone();
                        })),
                    ),
            )
            .into_any_element()
    }

    fn manager(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let t = Runtime::translator(cx);
        let mut rows = div().flex().flex_col();
        if self.catalog.is_empty() {
            rows = rows.child(EmptyState::new(t.t("bible.catalogEmpty")));
        }
        for (index, entry) in self.catalog.iter().enumerate() {
            let id = text(entry, "id");
            let label = format!("{} — {}", text(entry, "abbreviation"), text(entry, "name"));
            let url = text(&entry["license"], "url");
            let removed = id.clone();
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("bible-manager-{id}")))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("bible-manager-{id}")
                    })
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme.metrics.space_sm)
                    .h(theme.metrics.control_height)
                    .border_t_1()
                    .border_color(theme.colors.border)
                    .text_size(theme.metrics.font_sm)
                    .cursor_grab()
                    .child(
                        orbit_ui::icons::icon("grip-vertical").text_color(theme.colors.text_muted),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                    .child(
                        div()
                            .text_color(theme.colors.text_muted)
                            .child(text(entry, "language")),
                    )
                    .child(
                        ActionButton::new(
                            SharedString::from(format!("bible-license-{id}")),
                            text(&entry["license"], "name"),
                        )
                        .compact()
                        .variant(ButtonVariant::Ghost)
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request(
                                Lane::Catalog,
                                "openExternalUrl",
                                vec![json!(url)],
                                false,
                                cx,
                                |_, _, _| {},
                            )
                        })),
                    )
                    .child(
                        IconButton::new(
                            SharedString::from(format!("bible-remove-{id}")),
                            "trash",
                            t.t("bible.remove"),
                        )
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.manage("removeBible", vec![json!(removed)], cx)
                        })),
                    )
                    .on_drag(
                        TranslationDrag {
                            id: id.clone(),
                            label,
                        },
                        |drag, _, _, cx| cx.new(|_| drag.clone()),
                    )
                    .drag_over::<TranslationDrag>(move |style, _, _, _| {
                        style.border_color(theme.colors.accent)
                    })
                    .on_drop(cx.listener(move |this, drag: &TranslationDrag, _, cx| {
                        this.move_translation(&drag.id, index, cx)
                    })),
            );
        }
        rows.when(!self.status.is_empty(), |rows| {
            rows.child(self.status_line(cx))
        })
        .into_any_element()
    }

    fn status_line(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = *cx.theme();
        div()
            .id("bible-status")
            .role(Role::Alert)
            .flex_none()
            .px(theme.metrics.panel_gap)
            .py(theme.metrics.space_snug)
            .text_size(theme.metrics.font_sm)
            .text_color(theme.colors.warning)
            .child(Runtime::translator(cx).t(&self.status))
    }
}

/// The installed Bibles or the free ones, in a window of its own.
struct BibleWindow {
    pane: Pane,
    bibles: Entity<Bibles>,
    filter: Entity<InputState>,
    focus: FocusHandle,
    _theme: [Subscription; 2],
}

impl BibleWindow {
    fn new(
        pane: Pane,
        bibles: Entity<Bibles>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = filter_state("", window, cx);
        let focus = cx.focus_handle();
        let placeholder = Runtime::translator(cx).t("bible.publicFilter");
        filter.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            if matches!(pane, Pane::Public) {
                input.focus(window, cx);
            }
        });
        if matches!(pane, Pane::Installed) {
            focus.focus(window, cx);
        }
        cx.subscribe(&filter, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.bibles
                    .read(cx)
                    .public_scroll
                    .scroll_to_item(0, gpui::ScrollStrategy::Top);
                cx.notify();
            }
        })
        .detach();
        cx.observe(&bibles, |_, _, cx| cx.notify()).detach();
        Self {
            pane,
            bibles,
            filter,
            focus,
            _theme: follow_theme(window, cx),
        }
    }
}

impl Render for BibleWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Runtime::translator(cx);
        let filter = &self.filter;
        let (id, title) = match self.pane {
            Pane::Installed => ("bible-manager", "bible.manage"),
            Pane::Public => ("bible-public", "bible.addPublic"),
        };
        let mut dialog = Dialog::new(id, t.t(title), t.t("common.close"), |_, window, _| {
            window.remove_window()
        })
        .standalone();
        dialog = self.bibles.update(cx, |bibles, cx| match self.pane {
            Pane::Installed => bibles
                .install_actions(cx)
                .into_iter()
                .fold(dialog.child(bibles.manager(cx)), Dialog::footer),
            Pane::Public => dialog.flush().child(bibles.public_bibles(filter, cx)),
        });
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(|event: &gpui::KeyDownEvent, window, _| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(dialog)
    }
}

/// Whether the text starts with a right-to-left letter.
fn is_right_to_left(text: &str) -> bool {
    text.chars()
        .find(|character| character.is_alphabetic())
        .is_some_and(|letter| {
            matches!(letter, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}')
        })
}

/// Whether the query ends in a chapter or verse number, such as "ps 23" and "1 cor 13:4-8".
fn is_reference(query: &str) -> bool {
    query
        .rsplit_once(char::is_whitespace)
        .is_some_and(|(_, range)| range.starts_with(|character: char| character.is_ascii_digit()))
}

/// The layout with the largest text object in the theme of `assignment`.
fn roomiest_layout(themes: &Value, assignment: &str) -> String {
    let area = |layout: &Value| {
        entries(&layout["layers"])
            .iter()
            .filter(|layer| text(layer, "type").eq_ignore_ascii_case("text"))
            .filter_map(|layer| {
                Some(layer["bounds"]["width"].as_f64()? * layer["bounds"]["height"].as_f64()?)
            })
            .fold(0., f64::max)
    };
    assignment
        .split_once("::")
        .and_then(|(id, _)| {
            let layouts =
                themes.as_array()?.iter().find(|theme| theme["id"] == id)?["slides"].as_array()?;
            // The first of equally large layouts.
            let layout = layouts
                .iter()
                .rev()
                .max_by(|left, right| area(left).total_cmp(&area(right)))?;
            Some(format!("{id}::{}", text(layout, "id")))
        })
        .unwrap_or_else(|| assignment.to_string())
}

/// The `(id, name)` of the text objects the host accepts for scripture.
fn text_objects(layers: &Value) -> Vec<(String, String)> {
    let objects = Value::Array(
        entries(layers)
            .into_iter()
            .filter(|layer| {
                text(layer, "type").eq_ignore_ascii_case("text")
                    || text(layer, "role").eq_ignore_ascii_case("slide-text")
                    || ["name", "title", "id"]
                        .iter()
                        .any(|key| text(layer, key).trim().eq_ignore_ascii_case("text"))
            })
            .collect(),
    );
    choices(&objects, "name")
}

impl Render for Bibles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let t = Runtime::translator(cx);
        let root = div()
            .debug_selector(|| "region-bibles".into())
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .bg(theme.colors.panel_bg)
            .text_color(theme.colors.text)
            .text_size(theme.metrics.font_md);
        if self.catalog.is_empty() {
            return root
                .when(self.catalog_loaded, |root| {
                    root.child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(theme.metrics.panel_gap)
                            .p(theme.metrics.panel_gap)
                            .child(t.t("bible.catalogEmpty"))
                            .child(
                                div()
                                    .flex()
                                    .gap(theme.metrics.control_gap)
                                    .children(self.install_actions(cx)),
                            ),
                    )
                })
                .when(!self.status.is_empty(), |root| {
                    root.child(self.status_line(cx))
                });
        }
        let body = match &self.results {
            Some((query, results)) => self.results_list(query, results, cx),
            None => self.slide_grid(cx),
        };
        let (width, owner) = (self.grid_width.clone(), cx.weak_entity());
        root.child(self.search_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.books_panel(cx))
                    .child(self.numbers_panel(cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(self.options_bar(window, cx))
                            .when(!self.status.is_empty(), |panel| {
                                panel.child(self.status_line(cx))
                            })
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .child(
                                        gpui::canvas(
                                            move |area, window, cx| {
                                                if width.replace(area.size.width) != area.size.width
                                                {
                                                    // The column count follows the width measured in this frame.
                                                    window.defer(cx, move |_, cx| {
                                                        let _ =
                                                            owner.update(cx, |_, cx| cx.notify());
                                                    });
                                                }
                                            },
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .size_full(),
                                    )
                                    .child(body)
                                    .when(self.results.is_none(), |panel| {
                                        panel.child(Scrollbar::vertical(
                                            "bible-slides-scroll",
                                            &self.grid_scroll,
                                        ))
                                    }),
                            ),
                    ),
            )
            .children(self.add_menu(cx))
    }
}
