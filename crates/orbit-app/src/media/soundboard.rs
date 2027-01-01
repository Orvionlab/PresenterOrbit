use super::*;
use crate::view::titlebar;
use gpui::{px, size, App, Bounds, WindowBounds, WindowOptions};
use orbit_host::soundboard::{self, Catalog, Clip, SearchError, Sound};
use orbit_ui::controls::{InputEvent, Root, SegmentedControl, SegmentedOption};
use std::sync::atomic::AtomicBool;

impl MediaBin {
    pub(crate) fn open_soundboard(bin: Entity<Self>, cx: &mut App) {
        if let Some(handle) = bin.read(cx).soundboard {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                return;
            }
        }
        let title = cx.global::<Translator>().t("soundboard.title");
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(660.), px(560.)),
                cx,
            ))),
            window_min_size: Some(size(px(480.), px(300.))),
            ..titlebar::options(px(crate::layout::MENU_BAR_HEIGHT), Some(title.into()))
        };
        let media = bin.clone();
        let opening = cx.open_window(options, move |window, cx| {
            let board = cx.new(|cx| Board::new(media, window, cx));
            cx.new(|cx| Root::new(board, window, cx))
        });
        cx.spawn(async move |cx| {
            let result = opening.await;
            cx.update(|cx| match result {
                Ok(handle) => bin.update(cx, |bin, _| bin.soundboard = Some(handle.into())),
                Err(error) => bin
                    .read(cx)
                    .runtime
                    .status
                    .clone()
                    .update(cx, |status, cx| {
                        status.message = error.to_string();
                        cx.notify();
                    }),
            });
        })
        .detach();
    }

    fn soundboard_versions(&self) -> (u64, u64) {
        (
            self.source.version("media"),
            self.source.version("mediaLibraries"),
        )
    }

    fn audio_destination(&self, id: &str) -> Option<&Value> {
        self.libraries
            .iter()
            .find(|l| !self.workspace.is_empty() && l["id"] == id && model::is_playlist(l, true))
    }

    fn destinations(&self) -> Vec<SelectOption<String>> {
        let folders: std::collections::HashMap<_, _> = self
            .libraries
            .iter()
            .filter(|l| l["type"] == "folder")
            .map(|l| (text(l, "id"), l))
            .collect();
        self.libraries
            .iter()
            .filter(|l| model::is_playlist(l, true))
            .map(|l| {
                let mut path = vec![text(l, "title")];
                let mut parent = text(l, "parentId");
                let mut seen = HashSet::new();
                while !parent.is_empty() && seen.insert(parent) {
                    let Some(folder) = folders.get(parent) else {
                        break;
                    };
                    path.push(text(folder, "title"));
                    parent = text(folder, "parentId");
                }
                path.reverse();
                SelectOption::new(text(l, "id").to_owned(), path.join(" / "))
            })
            .collect()
    }
}

struct Board {
    bin: Entity<MediaBin>,
    input: Entity<InputState>,
    query: Option<String>,
    catalog: Catalog,
    generation: u64,
    results: Vec<Sound>,
    result_ids: HashSet<String>,
    next_page: Option<u32>,
    restore_y: Option<gpui::Pixels>,
    loading: bool,
    message: String,
    playing: Option<(String, Arc<AtomicBool>)>,
    cached: Option<(String, Arc<Clip>)>,
    saving: Option<String>,
    save_error: Option<(String, String)>,
    workspace: String,
    media_versions: (u64, u64),
    destination: Option<String>,
    saved: HashSet<String>,
    _subscriptions: [Subscription; 5],
}

impl Drop for Board {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Board {
    fn new(bin: Entity<MediaBin>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = input_state("", window, cx);
        let submit =
            |this: &mut Self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.search(cx);
                }
            };
        let enter = cx.subscribe(&input, submit);
        let account = bin.read(cx).runtime.freesound.clone();
        let login = cx.observe(&account, |this, _, cx| {
            if this.catalog == Catalog::Freesound {
                this.reload(cx);
            }
        });
        let changed = cx.observe_in(&bin, window, |this, bin, window, cx| {
            let media = bin.read(cx);
            if this.workspace != media.workspace
                || media.soundboard_view.as_ref().is_some_and(|view| {
                    view.catalog != this.catalog
                        || view.destination != this.destination
                        || view.query != this.query
                })
            {
                this.restore_choices(window, cx);
            } else if this.media_versions != media.soundboard_versions() {
                this.sync_destination(cx);
                this.remember_choices(cx);
                cx.notify();
            }
        });
        let [theme, appearance] = orbit_ui::follow_theme(window, cx);
        let mut board = Self {
            bin,
            input,
            query: None,
            catalog: Catalog::LotsOfSounds,
            generation: 0,
            results: Vec::new(),
            result_ids: HashSet::new(),
            next_page: None,
            restore_y: None,
            loading: false,
            message: String::new(),
            playing: None,
            cached: None,
            saving: None,
            save_error: None,
            workspace: String::new(),
            media_versions: (0, 0),
            destination: None,
            saved: HashSet::new(),
            _subscriptions: [enter, login, changed, theme, appearance],
        };
        board.restore_choices(window, cx);
        board
    }

    fn restore_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bin = self.bin.read(cx);
        self.workspace.clone_from(&bin.workspace);
        if let Some(view) = &bin.soundboard_view {
            self.catalog = view.catalog;
            self.destination.clone_from(&view.destination);
            self.query.clone_from(&view.query);
        } else {
            self.catalog = Catalog::LotsOfSounds;
            self.destination = Some(bin.audio_library.clone());
            self.query = None;
        }
        let query = self.query.clone().unwrap_or_default();
        self.input
            .update(cx, |input, cx| input.set_value(query, window, cx));
        self.save_error = None;
        self.sync_destination(cx);
        self.remember_choices(cx);
        self.activate_catalog(cx);
    }

    fn remember_choices(&self, cx: &mut Context<Self>) {
        self.bin.update(cx, |bin, _| {
            if !self.workspace.is_empty() && bin.workspace == self.workspace {
                bin.soundboard_view = Some(SoundboardView {
                    catalog: self.catalog,
                    destination: self.destination.clone(),
                    query: self.query.clone(),
                });
            }
        });
    }

    fn activate_catalog(&mut self, cx: &mut Context<Self>) {
        if self.catalog == Catalog::Freesound {
            let runtime = self.bin.read(cx).runtime.clone();
            runtime
                .freesound
                .update(cx, |account, cx| account.restore(runtime.host, cx));
        }
        self.reload(cx);
    }

    fn sync_destination(&mut self, cx: &Context<Self>) {
        let bin = self.bin.read(cx);
        self.media_versions = bin.soundboard_versions();
        self.saved.clear();
        let Some(id) = &self.destination else { return };
        if bin.audio_destination(id).is_none() {
            self.destination = None;
            self.save_error = None;
            return;
        }
        for item in model::selection(&bin.media, &bin.libraries, true, id) {
            if let Some(id) = item["freesound"]["id"].as_u64() {
                self.saved.insert(format!("freesound-{id}"));
            } else if let Some(id) = item["lotsOfSoundsId"].as_str() {
                self.saved.insert(id.to_owned());
            }
        }
    }

    fn stop(&mut self) {
        if let Some((_, flag)) = self.playing.take() {
            flag.store(true, Ordering::Release);
        }
    }

    fn open_integrations(&self, cx: &mut Context<Self>) {
        let host = self.bin.read(cx).runtime.host.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    host.invoke("openSettingsWindow", vec![json!("integrations")])
                })
                .await;
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    this.message = error;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        if self.loading && self.results.is_empty() {
            return;
        }
        self.submit_query(cx);
        self.reload(cx);
    }

    fn submit_query(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        self.query = (!query.is_empty()).then_some(query);
        self.bin
            .read(cx)
            .soundboard_scroll
            .set_offset(Default::default());
        self.remember_choices(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = false;
        self.stop();
        self.generation += 1;
        self.results.clear();
        self.result_ids.clear();
        self.next_page = None;
        let y = self.bin.read(cx).soundboard_scroll.offset().y;
        self.restore_y = (y < px(0.) && self.catalog == Catalog::Freesound).then_some(y);
        self.cached = None;
        self.message.clear();
        self.load_page(1, cx);
    }

    fn load_page(&mut self, page: u32, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let generation = self.generation;
        let catalog = self.catalog;
        let account = self.bin.read(cx).runtime.freesound.clone();
        let session = account.read(cx).session();
        if catalog == Catalog::Freesound && session.is_none() {
            cx.notify();
            return;
        }
        self.loading = true;
        let query = self.query.clone().unwrap_or_default();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    soundboard::search(catalog, &query, page, session.as_ref())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                let t = cx.global::<Translator>();
                match result {
                    Ok(items) => {
                        let before = this.results.len();
                        this.results.extend(
                            items
                                .sounds
                                .into_iter()
                                .filter(|sound| this.result_ids.insert(sound.id().to_owned())),
                        );
                        this.next_page = items.next_page.filter(|_| this.results.len() > before);
                        if this.results.is_empty() {
                            this.message = t.t("search.empty.noResults");
                        }
                        if let Some(y) = this.restore_y {
                            this.bin
                                .read(cx)
                                .soundboard_scroll
                                .set_offset(gpui::point(px(0.), y));
                        }
                    }
                    Err(SearchError::SignedOut) => {
                        account.update(cx, |account, cx| account.disconnect(cx))
                    }
                    Err(SearchError::RateLimited) => this.message = t.t("soundboard.rateLimited"),
                    Err(SearchError::Refresh) => this.message = t.t("freesound.refreshFailed"),
                    Err(SearchError::Storage) => this.message = t.t("freesound.storage"),
                    Err(SearchError::Other(error)) => {
                        this.message = format!("{} · {error}", t.t("soundboard.failed"))
                    }
                }
                if this.next_page.is_none() || !this.message.is_empty() {
                    this.restore_y = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn check_scroll(&self, window: &mut Window, cx: &Context<Self>) {
        let Some(page) = self.next_page else { return };
        if self.loading {
            return;
        }
        let owner = cx.weak_entity();
        let generation = self.generation;
        window.on_next_frame(move |_, cx| {
            let _ = owner.update(cx, |this, cx| {
                if this.generation != generation || this.next_page != Some(page) || this.loading {
                    return;
                }
                let scroll = &this.bin.read(cx).soundboard_scroll;
                let end = -scroll.max_offset().y;
                // Layout clamps the saved offset until enough pages have arrived.
                let load = match this.restore_y {
                    Some(y) => y < end,
                    None => scroll.offset().y <= end + px(1.),
                };
                if load {
                    this.message.clear();
                    this.load_page(page, cx);
                } else {
                    this.restore_y = None;
                }
            });
        });
    }

    fn cached(&self, id: &str) -> Option<Arc<Clip>> {
        self.cached
            .as_ref()
            .filter(|(key, _)| key == id)
            .map(|(_, clip)| clip.clone())
    }

    fn play(&mut self, sound: Sound, cx: &mut Context<Self>) {
        let id = sound.id().to_owned();
        let same = self.playing.as_ref().is_some_and(|(key, _)| key == &id);
        self.stop();
        cx.notify();
        if same {
            return;
        }
        self.message.clear();
        let flag = Arc::new(AtomicBool::new(false));
        self.playing = Some((id.clone(), flag.clone()));
        let cached = self.cached(&id);
        let settings = crate::settings::audio_logic::get_audio_settings(
            &self.bin.read(cx).runtime.output.read(cx).settings,
        );
        cx.spawn(async move |this, cx| {
            let stopped = flag.clone();
            let result = cx
                .background_spawn(async move {
                    let clip = match cached {
                        Some(clip) => clip,
                        None => Arc::new(sound.load()?),
                    };
                    clip.play(&settings["main"], &stopped)?;
                    Ok::<_, String>(clip)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if flag.load(Ordering::Acquire) {
                    return;
                }
                this.playing = None;
                match result {
                    Ok(clip) => this.cached = Some((id, clip)),
                    Err(error) => {
                        this.message = format!(
                            "{} · {error}",
                            cx.global::<Translator>().t("soundboard.playFailed")
                        )
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, sound: Sound, cx: &mut Context<Self>) {
        let bin = self.bin.clone();
        let Some(library) = self.destination.clone() else {
            return;
        };
        let workspace = self.workspace.clone();
        let id = sound.id().to_owned();
        if self.saving.is_some() || self.saved.contains(&id) {
            return;
        }
        let cached = self.cached(sound.id());
        self.saving = Some(id.clone());
        self.save_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let target = library.clone();
            let loaded = cx
                .background_spawn(async move {
                    let clip = match cached {
                        Some(clip) => clip,
                        None => Arc::new(sound.load()?),
                    };
                    Ok::<_, String>((clip.media(&target)?, clip))
                })
                .await;
            let result = match loaded {
                Err(error) => Err(error),
                Ok((item, clip)) => {
                    let (saved, wait) = futures::channel::oneshot::channel();
                    bin.update(cx, |bin, cx| {
                        if bin.workspace != workspace || bin.audio_destination(&library).is_none() {
                            return;
                        }
                        let mut media = bin.media.clone();
                        media.push(item);
                        bin.save_media_edit(Some(media), None, cx, move |bin, cx| {
                            bin.refresh(cx);
                            let _ = saved.send(());
                        });
                    });
                    // Keep the temporary MP3 until the workspace has copied it.
                    let result = wait.await.map_err(|_| String::new());
                    drop(clip);
                    result
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                this.sync_destination(cx);
                if this.workspace == workspace && this.destination.as_ref() == Some(&library) {
                    if let Err(error) = result {
                        this.save_error = Some((id, error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.restore_y.is_some() {
            self.check_scroll(window, cx);
        }
        let initial_loading = self.loading && self.results.is_empty();
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let m = theme.metrics;
        let c = theme.colors;
        let destinations = self.bin.read(cx).destinations();
        let empty = destinations.is_empty();
        let picker_owner = cx.weak_entity();
        let destination = Select::new(
            "soundboard-destination",
            destinations,
            self.destination.clone(),
        )
        .label(t.t("soundboard.destination"))
        .value_label(self.destination.is_none().then(|| {
            t.t(if empty {
                "media.noPlaylist"
            } else {
                "soundboard.choose"
            })
        }))
        .compact()
        .scrollbar(7)
        .disabled(self.saving.is_some() || self.workspace.is_empty() || empty)
        .on_change(move |id, _, cx| {
            let _ = picker_owner.update(cx, |this, cx| {
                this.destination = Some(id);
                this.save_error = None;
                this.sync_destination(cx);
                this.remember_choices(cx);
                cx.notify();
            });
        });
        let freesound = self.catalog == Catalog::Freesound;
        let needs_login = freesound
            && self
                .bin
                .read(cx)
                .runtime
                .freesound
                .read(cx)
                .session()
                .is_none();
        let owner = cx.weak_entity();
        let sources = SegmentedControl::new(
            "sound-catalog",
            t.t("soundboard.catalog"),
            vec![
                SegmentedOption::text(Catalog::LotsOfSounds, t.t("soundboard.lots")),
                SegmentedOption::text(Catalog::Freesound, t.t("soundboard.freesound")),
            ],
            self.catalog,
        )
        .on_change(move |catalog, _, cx| {
            let _ = owner.update(cx, |this, cx| {
                if this.catalog != catalog {
                    this.catalog = catalog;
                    this.submit_query(cx);
                    this.activate_catalog(cx);
                }
            });
        });
        let rows = self
            .results
            .iter()
            .enumerate()
            .map(|(index, sound)| {
                let playing = self
                    .playing
                    .as_ref()
                    .is_some_and(|(key, _)| key == sound.id());
                let saving = self.saving.as_deref() == Some(sound.id());
                let saved = self.saved.contains(sound.id());
                let error = self.save_error.as_ref().filter(|(id, _)| id == sound.id());
                let play = sound.clone();
                let save = sound.clone();
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(m.space_sm)
                    .py(m.space_xs)
                    .border_b_1()
                    .border_color(c.border_soft)
                    .child(
                        ActionButton::new(
                            ("play", index),
                            t.t(if playing {
                                "media.playback.stop"
                            } else {
                                "transport.play"
                            }),
                        )
                        .variant(if playing {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Secondary
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.play(play.clone(), cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(sound.name.clone()))
                            .when_some(error, |column, (_, error)| {
                                let mut message = t.t("soundboard.saveFailed");
                                if !error.is_empty() {
                                    message.push_str(&format!(" · {error}"));
                                }
                                column.child(
                                    div()
                                        .text_size(m.font_sm)
                                        .text_color(c.warning)
                                        .child(message),
                                )
                            })
                            .when_some(sound.creator(), |column, creator| {
                                column.child(
                                    div()
                                        .truncate()
                                        .text_size(m.font_sm)
                                        .text_color(c.text_muted)
                                        .child(creator.to_owned()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_color(c.text_muted)
                            .child(format!("{:.1} s", sound.duration)),
                    )
                    .child(
                        ActionButton::new(
                            ("save", index),
                            t.t(if saving {
                                "soundboard.saving"
                            } else if saved {
                                "soundboard.saved"
                            } else {
                                "soundboard.save"
                            }),
                        )
                        .variant(ButtonVariant::Ghost)
                        .disabled(saved || self.saving.is_some() || self.destination.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| this.save(save.clone(), cx))),
                    )
            })
            .collect::<Vec<_>>();
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .p(m.panel_padding)
            .gap(m.space_sm)
            .bg(c.surface_bg)
            .text_color(c.text)
            .text_size(m.font_md)
            .child(sources)
            .when(needs_login, |body| {
                body.child(
                    ActionButton::new("freesound-integrations", t.t("freesound.open"))
                        .on_click(cx.listener(|this, _, _, cx| this.open_integrations(cx))),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(m.space_sm)
                    .child(
                        div().flex_1().min_w_0().child(
                            TextInput::new("sound-query", &self.input)
                                .label(t.t("soundboard.search"))
                                .disabled(needs_login),
                        ),
                    )
                    .child(
                        ActionButton::new("search", t.t("common.search"))
                            .disabled(initial_loading || needs_login)
                            .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                    )
                    .child(
                        ActionButton::new(
                            "featured",
                            t.t(if freesound {
                                "soundboard.popular"
                            } else {
                                "soundboard.featured"
                            }),
                        )
                        .disabled(initial_loading || needs_login)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            this.search(cx);
                        })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(m.space_sm)
                    .text_size(m.font_sm)
                    .text_color(c.text_muted)
                    .items_center()
                    .child(orbit_ui::icon("music").text_color(c.text_muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(t.t("soundboard.main")),
                    )
                    .child(orbit_ui::icon("folder").text_color(c.text_muted))
                    .child(t.t("soundboard.destination"))
                    .child(div().w(m.space_lg * 10.).flex_none().child(destination)),
            )
            .when(initial_loading || !self.message.is_empty(), |el| {
                el.child(div().child(if initial_loading {
                    t.t("soundboard.loading")
                } else {
                    self.message.clone()
                }))
            })
            .child(
                div()
                    .id("sound-results")
                    .flex_1()
                    .min_h_0()
                    // An empty layout during loading would clamp the restored offset to zero.
                    .when(!rows.is_empty(), |list| {
                        list.overflow_y_scroll()
                            .track_scroll(&self.bin.read(cx).soundboard_scroll)
                            .on_scroll(cx.listener(
                                |this, event: &gpui::ScrollEvent, window, cx| {
                                    this.restore_y = None;
                                    if event.delta.pixel_delta(window.line_height()).y < px(0.) {
                                        this.check_scroll(window, cx);
                                    }
                                },
                            ))
                            .children(rows)
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(m.font_sm)
                    .text_color(c.text_muted)
                    .child(t.t(if freesound {
                        "soundboard.freesoundSource"
                    } else {
                        "soundboard.source"
                    }))
                    .when(self.loading && !initial_loading, |footer| {
                        footer.child(t.t("soundboard.loading"))
                    }),
            );
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .when(titlebar::integrated(window), |root| {
                root.child(
                    titlebar::bar(window, &theme)
                        .bg(c.surface_raised_bg)
                        .border_color(c.border)
                        .child(
                            titlebar::drag_area(window)
                                .flex()
                                .items_center()
                                .px(m.space_sm)
                                .text_size(m.font_md)
                                .text_color(c.text_strong)
                                .child(t.t("soundboard.title")),
                        )
                        .child(titlebar::controls(window, &theme)),
                )
            })
            .child(body)
            .children(titlebar::resize_handles(window, &theme))
    }
}
