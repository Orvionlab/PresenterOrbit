use super::*;
use crate::collections::drag::{tree_drop_frame, tree_drop_marker};
use crate::collections::selection::{
    adjacent_row, dismiss_on_click_outside, vertical_direction, Modifiers, RowSelection,
};
use gpui::{App, Div, Stateful};
use orbit_ui::controls::{
    list_row_without_hover as list_row, ContextMenu, InputEvent, MenuItem, Scrollbar,
};

pub(super) struct LibraryRename {
    pub(super) id: String,
    pub(super) input: Entity<InputState>,
    _subscription: Subscription,
}

#[derive(Clone)]
pub(super) struct LibraryDrag {
    pub ids: Vec<String>,
    pub audio: bool,
    pub title: String,
}
#[derive(Clone)]
pub(crate) struct AssetDrag {
    pub(super) ids: Arc<[String]>,
    pub(super) audio: bool,
    pub(crate) id: String,
    pub(super) title: String,
    pub(crate) workspace: String,
    /// The library the drag started in.
    pub(super) library: String,
    pub(crate) slide_media: std::sync::Arc<[String]>,
    pub(crate) video_settings: Option<Value>,
}
pub(super) struct DragLabel(pub String);
impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        div()
            .px(theme.metrics.space_sm)
            .py(theme.metrics.space_2xs)
            .bg(theme.colors.popover_bg)
            .text_color(theme.colors.text)
            .text_size(theme.metrics.font_sm)
            .child(self.0.clone())
    }
}
fn visible(libraries: &[Value], audio: bool) -> Vec<(Value, usize)> {
    fn branch(
        libraries: &[Value],
        parent: &str,
        depth: usize,
        audio: bool,
        seen: &mut std::collections::HashSet<String>,
        rows: &mut Vec<(Value, usize)>,
    ) {
        for library in libraries.iter().filter(|library| {
            text(library, "id") != "workspace"
                && text(library, "parentId") == parent
                && (library["mediaType"].is_null()
                    || library["mediaType"] == if audio { "audio" } else { "graphics" })
        }) {
            let id = text(library, "id");
            if !seen.insert(id.to_string()) {
                continue;
            }
            rows.push((library.clone(), depth));
            if library["collapsed"] != true {
                branch(libraries, id, depth + 1, audio, seen, rows);
            }
        }
    }
    let mut rows = vec![];
    branch(libraries, "", 0, audio, &mut Default::default(), &mut rows);
    rows
}
impl MediaBin {
    fn open_media_library(&mut self, id: &str, audio: bool, cx: &mut Context<Self>) {
        self.audio = audio;
        self.library_menu_id = None;
        if audio && self.audio_library != id {
            self.audio_item_selection = Default::default();
        }
        if audio {
            self.audio_library = id.to_owned();
        } else {
            self.library = id.to_owned();
        }
        let order = library_order(&self.libraries, audio);
        self.library_selection_mut(audio)
            .select(&order, id, Default::default());
        self.selected.clear();
        self.rebuild();
        cx.notify();
    }

    fn library_selection(&self, audio: bool) -> &RowSelection {
        if audio {
            &self.audio_library_selection
        } else {
            &self.graphics_library_selection
        }
    }

    fn library_selection_mut(&mut self, audio: bool) -> &mut RowSelection {
        if audio {
            &mut self.audio_library_selection
        } else {
            &mut self.graphics_library_selection
        }
    }

    pub(super) fn select_all_libraries(&mut self, window: &Window, cx: &App) -> bool {
        let audio = if self.audio_library_focus.contains_focused(window, cx) {
            true
        } else if self.graphics_library_focus.contains_focused(window, cx) {
            false
        } else {
            return false;
        };
        let ids = library_order(&self.libraries, audio);
        self.library_selection_mut(audio).select_all(ids);
        true
    }

    pub(super) fn library_key(
        &mut self,
        audio: bool,
        event: &gpui::KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let focus = if audio {
            &self.audio_library_focus
        } else {
            &self.graphics_library_focus
        };
        if self.library_rename.is_some() || !focus.is_focused(window) {
            return;
        }
        let direction = vertical_direction(event);
        let activate = matches!(event.keystroke.key.as_str(), "enter" | "space");
        if direction.is_none() && !activate {
            return;
        }
        let mut order = library_order(&self.libraries, audio);
        if !audio {
            if self.needs_orbit_content_row() {
                order.push(orbit_host::motion_background::LIBRARY_ID.into());
            }
            order.push(crate::media::video_inputs::VIDEO_INPUT_LIBRARY.into());
        }
        let current = self
            .library_selection(audio)
            .anchor()
            .and_then(|id| order.iter().position(|row| row == id))
            .or_else(|| order.iter().position(|id| id == self.library_for(audio)));
        let next = match direction {
            Some(direction) => adjacent_row(current, order.len(), direction),
            None => current,
        };
        cx.stop_propagation();
        let Some(next) = next else { return };
        let id = &order[next];
        let folder = self
            .libraries
            .iter()
            .any(|library| library["id"] == *id && library["type"] == "folder");
        if activate {
            if folder {
                self.toggle_folder(id, audio, cx);
            }
            return;
        }
        if folder {
            self.library_selection_mut(audio)
                .select(&order, id, Default::default());
        } else {
            self.open_media_library(id, audio, cx);
        }
        let scroll = if audio {
            &self.audio_library_scroll
        } else {
            &self.graphics_library_scroll
        };
        scroll.scroll_to_item(next);
        cx.notify();
    }

    /// A drop on the open playlist: a reorder, or media from the playlist the drag started in.
    pub(super) fn drop_assets(&mut self, drag: &AssetDrag, cx: &mut Context<Self>) {
        let target = self.library_for(drag.audio).clone();
        if drag.library == target {
            self.graphics_finish(cx);
            return;
        }
        let place = self
            .graphics_drop
            .take()
            .filter(|(_, _, library)| *library == target)
            .map(|(item, after, _)| (item, after));
        self.add_dragged_assets(drag, &target, place, cx);
    }

    /// An empty playlist has no gaps to mark, so its whole area shows that it takes the drag in.
    pub(super) fn empty_drop_frame(&self, audio: bool, cx: &App) -> Option<gpui::AnyElement> {
        let rows = if audio { &self.audio_rows } else { &self.rows };
        self.graphics_press
            .as_ref()
            .filter(|press| press.active && press.audio == audio && rows.is_empty())
            .map(|_| tree_drop_frame(cx))
    }

    /// Moves the media next to the item in `place`, or else to the end. Smart playlists and Orbit Content keep theirs.
    fn add_dragged_assets(
        &mut self,
        drag: &AssetDrag,
        target: &str,
        place: Option<(String, bool)>,
        cx: &mut Context<Self>,
    ) {
        self.graphics_cancel(cx);
        if self.workspace.is_empty() || drag.workspace != self.workspace || drag.library == target {
            return;
        }
        let backgrounds: std::collections::HashMap<_, _> = self
            .backgrounds
            .iter()
            .map(|item| (text(item, "id"), item))
            .collect();
        let audio = drag.audio;
        let key = orbit_host::media_order_key(audio);
        let source_is = |kind: &str| {
            self.libraries
                .iter()
                .any(|library| library["id"] == drag.library && library["type"] == kind)
        };
        let moves =
            drag.library != orbit_host::motion_background::LIBRARY_ID && source_is("playlist");
        let smart = source_is("smart");
        let mut media = self.media.clone();
        let mut files = Vec::new();
        let mut copies = Vec::new();
        let mut order = Vec::new();
        for id in drag.ids.iter() {
            if let Some(item) = backgrounds.get(id.as_str()) {
                // Generated backgrounds belong to one playlist, unlike shared media files.
                let mut copy = (*item).clone();
                let id = if moves {
                    id.clone()
                } else {
                    format!("background-{}", uuid::Uuid::new_v4())
                };
                copy["id"] = json!(id);
                copy["libraryId"] = json!(target);
                copies.push(copy);
                order.push(id);
            } else if let Some(item) = self.media.iter().find(|item| smart && item["id"] == *id) {
                // Saving copies the file from the linked folder into the workspace, as an import does.
                let mut copy = item.clone();
                let id = uuid::Uuid::new_v4().to_string();
                copy["id"] = json!(id);
                copy["libraryId"] = json!(target);
                media.push(copy);
                order.push(id);
            } else {
                order.push(id.clone());
                match media.iter_mut().find(|item| item["id"] == *id) {
                    Some(item) if moves && item["libraryId"] == drag.library => {
                        item["libraryId"] = json!(target);
                    }
                    Some(item) if item["libraryId"] == target => {}
                    _ => files.push(id.as_str()),
                }
            }
        }
        let mut libraries = self.libraries.clone();
        if !files.is_empty() {
            if let Err(error) =
                orbit_host::add_media_assets_to_library(&mut libraries, &self.media, target, &files)
            {
                self.runtime.status.update(cx, |status, cx| {
                    status.message = error;
                    cx.notify();
                });
                return;
            }
        }
        if let Some(source) = libraries
            .iter_mut()
            .find(|library| moves && library["id"] == drag.library)
        {
            let mut left: Vec<String> = match source[key].as_array() {
                Some(order) => order
                    .iter()
                    .filter_map(|id| id.as_str().map(str::to_owned))
                    .collect(),
                None => model::selection(&self.media, &self.libraries, audio, &drag.library)
                    .into_iter()
                    .map(|item| text(item, "id").to_owned())
                    .collect(),
            };
            left.retain(|id| !drag.ids.contains(id));
            source[key] = json!(left);
        }
        let Some(library) = libraries
            .iter_mut()
            .find(|item| item["id"] == target && item["type"] == "playlist")
        else {
            return;
        };
        let mut ids: Vec<_> = model::selection(&self.media, &self.libraries, audio, target)
            .into_iter()
            .map(|item| text(item, "id").to_owned())
            .collect();
        if !audio {
            ids.extend(
                self.backgrounds
                    .iter()
                    .filter(|item| item["libraryId"] == target)
                    .map(|item| text(item, "id").to_owned()),
            );
        }
        if let Some(previous) = library[key].as_array() {
            model::sort_by_order(&mut ids, previous, String::as_str);
        }
        if place.is_none() {
            order.retain(|id| !ids.contains(id));
        }
        let gap = place
            .and_then(|(item, after)| {
                let index = ids.iter().position(|id| *id == item)?;
                Some(index + usize::from(after))
            })
            .unwrap_or(ids.len());
        let at = ids[..gap].iter().filter(|id| !order.contains(id)).count();
        ids.retain(|id| !order.contains(id));
        ids.splice(at..at, order);
        library[key] = json!(ids);
        if moves && audio {
            let live = &self.runtime.output.read(cx).live["selectedAudio"];
            // The output refuses a playlist without its track, so a playing track that moves away plays on by itself.
            if live["playlistId"] == drag.library
                && drag.ids.iter().any(|id| live["id"] == id.as_str())
            {
                self.runtime.output.update(cx, |output, cx| {
                    output.edit_live(|live| {
                        if let Some(selected) = live["selectedAudio"].as_object_mut() {
                            selected.remove("playlistId");
                        }
                    });
                    cx.notify();
                });
            }
        }
        let target = target.to_owned();
        self.save_media_edit(Some(media), Some(libraries), cx, move |this, cx| {
            if !copies.is_empty() {
                this.backgrounds
                    .retain(|item| !copies.iter().any(|copy| copy["id"] == item["id"]));
                this.backgrounds.extend(copies);
                this.runtime.output.update(cx, |output, cx| {
                    output.edit_live(|live| live["backgrounds"] = json!(this.backgrounds));
                    cx.notify();
                });
            }
            this.open_media_library(&target, audio, cx);
        });
    }

    pub(super) fn file_unassigned(&mut self, cx: &mut Context<Self>) {
        if self.workspace.is_empty() {
            return;
        }
        let unassigned = self
            .media
            .iter()
            .any(|item| text(item, "libraryId").is_empty())
            || self
                .backgrounds
                .iter()
                .any(|item| text(item, "libraryId").is_empty());
        if !unassigned {
            return;
        }
        let mut libraries = self.libraries.clone();
        if !libraries
            .iter()
            .any(|library| library["id"] == "default-graphics")
        {
            libraries.push(json!({"id":"default-graphics","title":"Default","type":"playlist","mediaType":"graphics","parentId":"","collapsed":false,"itemFiles":[]}));
        }
        let mut media = self.media.clone();
        for item in &mut media {
            if text(item, "libraryId").is_empty() {
                item["libraryId"] = json!(if item["type"] == "audio" {
                    "default-audio"
                } else {
                    "default-graphics"
                });
            }
        }
        if media
            .iter()
            .any(|item| item["libraryId"] == "default-audio")
            && !libraries
                .iter()
                .any(|library| library["id"] == "default-audio")
        {
            libraries.push(json!({"id":"default-audio","title":"Default","type":"playlist","mediaType":"audio","parentId":"","collapsed":false,"itemFiles":[]}));
        }
        let patch = json!({"media":media,"mediaLibraries":libraries});
        let runtime = self.runtime.clone();
        let result =
            crate::automation::save::save_content(&runtime, patch, cx, |this, result, cx| {
                if result.is_ok() {
                    let mut backgrounds = this.backgrounds.clone();
                    for background in &mut backgrounds {
                        if text(background, "libraryId").is_empty() {
                            background["libraryId"] = json!("default-graphics");
                        }
                    }
                    if backgrounds != this.backgrounds {
                        this.backgrounds = backgrounds.clone();
                        this.runtime.output.update(cx, |output, cx| {
                            output.edit_live(|live| live["backgrounds"] = json!(backgrounds));
                            cx.notify();
                        });
                    }
                }
                if let Err(error) = result {
                    this.runtime.status.update(cx, |status, cx| {
                        status.message = error;
                        cx.notify();
                    });
                }
            });
        if let Err(error) = result {
            self.runtime.status.update(cx, |status, cx| {
                status.message = error;
                cx.notify();
            });
        }
    }
    fn move_library(
        &mut self,
        sources: &[String],
        target: &str,
        placement: &str,
        audio: bool,
        cx: &mut Context<Self>,
    ) {
        match orbit_host::plan_media_library_move(
            &self.libraries,
            sources,
            target,
            placement,
            if audio { "audio" } else { "graphics" },
        ) {
            Ok(libraries) if audio => self.stage_media_edit(None, Some(libraries), cx),
            Ok(libraries) => self.mutate("saveMediaLibraries", vec![json!(libraries)], cx),
            Err(error) => self.runtime.status.update(cx, |status, cx| {
                status.message = error;
                cx.notify();
            }),
        }
    }
    /// Marks where a drag over one row lands.
    fn drag_over_library<T>(
        &mut self,
        over: &str,
        own: bool,
        audio: bool,
        event: &gpui::DragMoveEvent<T>,
        cx: &mut Context<Self>,
    ) {
        if !event.bounds.contains(&event.event.position) {
            return;
        }
        let Some(library) = self.libraries.iter().find(|item| item["id"] == over) else {
            return;
        };
        let folder = library["type"] == "folder";
        let collapsed = library["collapsed"] == true;
        cx.stop_propagation();
        cx.notify();
        if own {
            self.library_drop = None;
            return;
        }
        let height = f32::from(event.bounds.size.height);
        let offset = f32::from(event.event.position.y - event.bounds.origin.y);
        let ratio = if height > 0. { offset / height } else { 0. };
        let mode = if folder && ratio > 0.28 && ratio < 0.72 {
            DropMode::Inside
        } else if ratio < 0.5 {
            DropMode::Before
        } else {
            DropMode::After
        };
        self.library_drop = Some((over.to_owned(), mode));
        if collapsed && mode == DropMode::Inside {
            self.open_library_after_delay(over, audio, cx);
        }
    }
    /// Marks the playlist that takes dragged media in. Resting on a playlist or a closed folder opens it.
    fn drag_assets_over_library(
        &mut self,
        over: &str,
        event: &gpui::DragMoveEvent<AssetDrag>,
        cx: &mut Context<Self>,
    ) {
        let drag = event.drag(cx);
        let (audio, own) = (drag.audio, drag.library == over);
        if !event.bounds.contains(&event.event.position) || drag.workspace != self.workspace {
            return;
        }
        let open = self.library_for(audio) == over;
        let opens = self.libraries.iter().any(|library| {
            library["id"] == over
                && match library["type"].as_str() {
                    Some("folder") => library["collapsed"] == true,
                    Some("playlist") => !(own && open),
                    _ => false,
                }
        });
        if opens {
            self.library_drop = Some((over.to_owned(), DropMode::Inside));
            if !open {
                self.open_library_after_delay(over, audio, cx);
            }
            cx.notify();
        }
    }
    /// Marks the end of the root for a drag over a tree. A drag elsewhere clears only the mark of this tree.
    fn drag_over_libraries<T>(
        &mut self,
        dragged: &[String],
        audio: bool,
        event: &gpui::DragMoveEvent<T>,
        cx: &mut Context<Self>,
    ) {
        let rows = visible(&self.libraries, audio);
        if event.bounds.contains(&event.event.position) {
            self.library_drop = rows
                .into_iter()
                .rfind(|(_, depth)| *depth == 0)
                .map(|(library, _)| text(&library, "id").to_string())
                .filter(|target| !dragged.contains(target))
                .map(|target| (target, DropMode::After));
            cx.notify();
        } else if self
            .library_drop
            .as_ref()
            .is_some_and(|(target, _)| rows.iter().any(|(row, _)| row["id"] == *target))
        {
            self.library_drop = None;
            cx.notify();
        }
    }
    /// Adds folders from disk as playlists at `place`, or else below the active library.
    /// Media of the other type get a playlist at the end of their own tree. The playlists show first and fill up.
    pub(super) fn import_folders(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        place: Option<(String, DropMode)>,
        audio: bool,
        cx: &mut Context<Self>,
    ) {
        let (target, placement) = place
            .or_else(|| {
                let active = self
                    .library_selection(audio)
                    .anchor()
                    .unwrap_or(self.library_for(audio));
                library_order(&self.libraries, audio)
                    .into_iter()
                    .find(|id| id == active)
                    .map(|id| (id, DropMode::After))
            })
            .map_or((String::new(), "root"), |(id, mode)| (id, mode.as_str()));
        let workspace = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    let (mut libraries, mut media) = (vec![], vec![]);
                    for path in paths.iter().filter(|path| path.is_dir()) {
                        let (playlists, items) = orbit_host::read_media_folder(path)?;
                        libraries.extend(playlists);
                        media.extend(items);
                    }
                    Ok::<_, String>((libraries, media))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.workspace != workspace {
                    return;
                }
                let kind = if audio { "audio" } else { "graphics" };
                let planned = read.and_then(|(added, items)| {
                    let ids: Vec<_> = added
                        .iter()
                        .filter(|library| library["mediaType"] == kind)
                        .map(|library| text(library, "id").to_owned())
                        .collect();
                    let libraries = [this.libraries.as_slice(), &added].concat();
                    let libraries = orbit_host::plan_media_library_move(
                        &libraries, &ids, &target, placement, kind,
                    )?;
                    Ok((libraries, items, ids))
                });
                match planned {
                    Ok((libraries, items, ids)) => {
                        this.save_media_edit(None, Some(libraries), cx, move |this, cx| {
                            this.refresh(cx);
                            if let Some(id) = ids.first() {
                                this.select_new_library(id, audio, cx);
                            }
                            let (sounds, graphics) =
                                items.into_iter().partition(|item| item["type"] == "audio");
                            this.import_media(false, graphics, None, cx);
                            this.import_media(true, sounds, None, cx);
                        });
                    }
                    Err(error) => this.runtime.status.update(cx, |status, cx| {
                        status.message = error;
                        cx.notify();
                    }),
                }
            });
        })
        .detach();
    }
    fn open_library_after_delay(&mut self, id: &str, audio: bool, cx: &mut Context<Self>) {
        if self
            .folder_open
            .as_ref()
            .is_some_and(|(pending, _)| pending == id)
        {
            return;
        }
        let id = id.to_owned();
        let pending = id.clone();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::collections::drag::FOLDER_OPEN_DELAY)
                .await;
            let _ = this.update(cx, |this, cx| {
                this.folder_open = None;
                let hovered = this
                    .library_drop
                    .as_ref()
                    .is_some_and(|(target, mode)| *target == id && *mode == DropMode::Inside);
                let Some(library) = this
                    .libraries
                    .iter()
                    .find(|library| library["id"] == id)
                    .filter(|_| hovered && cx.has_active_drag())
                else {
                    return;
                };
                if library["type"] == "folder" {
                    if library["collapsed"] == true {
                        this.toggle_folder(&id, audio, cx);
                    }
                    return;
                }
                this.open_media_library(&id, audio, cx);
                // The drag goes on in the opened playlist, where it picks a place.
                if let Some(press) = this.graphics_press.as_mut() {
                    press.library = id;
                    press.active = true;
                    this.suppress_click = true;
                }
            });
        });
        self.folder_open = Some((pending, task));
    }
    fn toggle_folder(&mut self, id: &str, audio: bool, cx: &mut Context<Self>) {
        let mut libraries = self.libraries.clone();
        if let Some(folder) = libraries.iter_mut().find(|library| library["id"] == id) {
            folder["collapsed"] = json!(folder["collapsed"] != true);
            if audio {
                self.stage_media_edit(None, Some(libraries), cx);
            } else {
                self.mutate("saveMediaLibraries", vec![json!(libraries)], cx);
            }
        }
    }
    /// The libraries with a new one below the active row, in the same folder.
    pub(super) fn libraries_with(&self, mut library: Value, audio: bool) -> Vec<Value> {
        let mut libraries = self.libraries.clone();
        let active = self
            .library_selection(audio)
            .anchor()
            .unwrap_or(self.library_for(audio));
        let position = library_order(&libraries, audio)
            .iter()
            .any(|id| id == active)
            .then(|| libraries.iter().position(|item| item["id"] == active))
            .flatten();
        if let Some(position) = position {
            library["parentId"] = json!(text(&libraries[position], "parentId"));
            libraries.insert(position + 1, library);
        } else {
            libraries.push(library);
        }
        libraries
    }

    /// Opens and selects a new library, so the next one goes below it.
    pub(super) fn select_new_library(&mut self, id: &str, audio: bool, cx: &mut Context<Self>) {
        self.refresh(cx);
        *self.library_for_mut(audio) = id.to_owned();
        let order = library_order(&self.libraries, audio);
        self.library_selection_mut(audio)
            .select(&order, id, Default::default());
        self.rebuild();
        cx.notify();
    }

    fn create_library(
        &mut self,
        kind: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edits_blocked() || self.workspace.is_empty() {
            return;
        }
        let titles: Vec<_> = self
            .libraries
            .iter()
            .map(|library| text(library, "title"))
            .collect();
        let title = crate::collections::model::unique_title(title, &titles);
        let id = format!("media-library-{}", uuid::Uuid::new_v4());
        let audio = self.audio;
        let library = json!({
            "id": id, "title": title, "type": kind,
            "mediaType": if audio { "audio" } else { "graphics" },
            "parentId": "", "collapsed": false, "itemFiles": []
        });
        let libraries = self.libraries_with(library, audio);
        let before = self.library_for(audio).clone();
        let handle = window.window_handle();
        self.save_media_edit(None, Some(libraries), cx, move |this, cx| {
            if this.audio != audio || this.library_for(audio) != &before {
                return;
            }
            this.select_new_library(&id, audio, cx);
            let owner = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| this.begin_library_rename(id, window, cx));
                });
            });
            cx.notify();
        });
    }

    pub(super) fn begin_library_rename(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(library) = self.libraries.iter().find(|item| item["id"] == id) else {
            return;
        };
        let audio = library["mediaType"] == "audio";
        let input = input_state(text(library, "title").to_string(), window, cx);
        let owner = id.clone();
        let subscription = cx.subscribe_in(
            &input,
            window,
            move |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. })
                    && this
                        .library_rename
                        .as_ref()
                        .is_some_and(|rename| rename.id == owner)
                {
                    let title = input.read(cx).value().trim().to_string();
                    this.library_rename = None;
                    if !title.is_empty() {
                        let mut libraries = this.libraries.clone();
                        if let Some(library) =
                            libraries.iter_mut().find(|library| library["id"] == owner)
                        {
                            library["title"] = json!(title);
                            if audio {
                                this.stage_media_edit(None, Some(libraries), cx);
                            } else {
                                this.mutate("saveMediaLibraries", vec![json!(libraries)], cx);
                            }
                        }
                    }
                    cx.notify();
                }
            },
        );
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        self.library_rename = Some(LibraryRename {
            id,
            input,
            _subscription: subscription,
        });
    }
    fn delete_libraries(&mut self, library: &str, audio: bool, cx: &mut Context<Self>) {
        if self.workspace.is_empty() {
            return;
        }
        let order = library_order(&self.libraries, audio);
        let ids = self.library_selection(audio).targets(library, &order);
        self.mutate(
            "mutateMediaLibrary",
            vec![json!({"type":"deleteMany","libraryIds":ids})],
            cx,
        );
    }
    pub(super) fn library_menu(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (position, create) = self.library_menu?;
        let t = *cx.global::<Translator>();
        let options = if create {
            let mut options = vec![
                ("playlist", "media.create.playlist"),
                ("folder", "media.create.folder"),
            ];
            if !self.audio {
                options.push(("smart-playlist", "media.create.smartPlaylist"));
            }
            options
        } else {
            let mut options = vec![
                ("duplicate", "common.duplicate"),
                ("rename", "common.rename"),
                ("delete", "common.delete"),
            ];
            let selected = self
                .library_menu_id
                .as_ref()
                .unwrap_or_else(|| self.context_library());
            if let Some(library) = self
                .libraries
                .iter()
                .find(|library| library["id"] == *selected && library["type"] == "smart")
            {
                options.insert(
                    0,
                    (
                        "link-smart",
                        if library["sourcePath"].is_null() {
                            "media.smart.link"
                        } else {
                            "media.smart.change"
                        },
                    ),
                );
            }
            options
        };
        let entries = options
            .into_iter()
            .map(|(action, key)| {
                let weak = cx.weak_entity();
                let library = self
                    .library_menu_id
                    .clone()
                    .unwrap_or_else(|| self.context_library().clone());
                let audio = self.audio;
                MenuItem::new(t.t(key))
                    .disabled(action != "delete" && self.edits_blocked())
                    .on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.library_menu = None;
                            if action == "rename" {
                                this.begin_library_rename(library.clone(), window, cx);
                            } else if action == "smart-playlist" {
                                this.smart_library(None, cx);
                            } else if action == "link-smart" {
                                this.smart_library(Some(library.clone()), cx);
                            } else if create {
                                this.create_library(action, &t.t(key), window, cx);
                            } else if action == "delete" {
                                this.delete_libraries(&library, audio, cx);
                            } else {
                                this.mutate(
                                    "mutateMediaLibrary",
                                    vec![json!({"type":action,"libraryId":library})],
                                    cx,
                                );
                            }
                            cx.notify();
                        });
                    })
                    .into()
            })
            .collect();
        let weak = cx.weak_entity();
        let mut menu =
            ContextMenu::new("media-library-menu", position, entries, move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.library_menu = None;
                    cx.notify();
                });
            });
        if create && self.audio {
            if let Some(bounds) = self.audio_create_bounds {
                menu = menu.attached_to(bounds);
            }
        }
        Some(menu.into_any_element())
    }
    /// The rows of one library tree: the graphics sidebar and the audio utility tab draw the same rows.
    pub(super) fn library_rows(
        &mut self,
        audio: bool,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let mut rows_out = vec![];
        let rows = visible(&self.libraries, audio);
        let order = library_order(&self.libraries, audio);
        self.library_selection_mut(audio)
            .retain(|id| rows.iter().any(|(library, _)| library["id"] == id));
        let marker = self.library_drop.as_ref().and_then(|(target, mode)| {
            let target = rows.iter().position(|(row, _)| row["id"] == *target)?;
            if *mode == DropMode::Inside && rows[target].0["type"] != "folder" {
                return None;
            }
            let depths: Vec<usize> = rows.iter().map(|(_, depth)| *depth).collect();
            Some(tree_drop_marker(&depths, target, *mode))
        });
        // A line starts at the icon of the level it lands on.
        let line_start = theme.metrics.space_xs * 2. + theme.metrics.space_lg;
        for (index, (library, depth)) in rows.into_iter().enumerate() {
            let id = text(&library, "id").to_string();
            let title = text(&library, "title").to_string();
            let selection = self.library_selection(audio);
            let selected = if !selection.is_empty() {
                selection.contains(&id)
            } else {
                self.library_for(audio) == &id
            };
            let drag = LibraryDrag {
                ids: selection.targets(&id, &order),
                audio,
                title: title.clone(),
            };
            let collapse = id.clone();
            let drop = id.clone();
            let over = id.clone();
            let add = id.clone();
            let menu_id = id.clone();
            let label_id = id.clone();
            let row_id = id.clone();
            let folder = library["type"] == "folder";
            let collapsed = library["collapsed"] == true;
            let receives = !folder
                && self
                    .library_drop
                    .as_ref()
                    .is_some_and(|(target, mode)| *target == id && *mode == DropMode::Inside);
            let over_assets = id.clone();
            let mut row = list_row(
                SharedString::from(format!("media-library-{id}")),
                selected,
                cx,
            )
            .relative()
            .debug_selector(move || format!("media-library-row-{row_id}"))
            .hover(|style| {
                style.bg(if selected {
                    theme.colors.selected
                } else {
                    theme.colors.panel_bg
                })
            })
            .pl(theme.metrics.space_xs + theme.metrics.space_lg * depth as f32);
            let disclosure = if folder {
                orbit_ui::controls::NativeButton::new(SharedString::from(format!("collapse-{id}")))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("media-folder-toggle-{id}")
                    })
                    .accessibility_label(t.t(if collapsed {
                        "media.folder.open"
                    } else {
                        "media.folder.close"
                    }))
                    .size(theme.metrics.space_lg)
                    .flex_none()
                    .focus_visible(|style| style.border_1().border_color(theme.colors.focus_ring))
                    .child(
                        orbit_ui::icon(if collapsed {
                            "chevron-right"
                        } else {
                            "chevron-down"
                        })
                        .text_color(theme.colors.text_muted),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_folder(&collapse, audio, cx);
                    }))
                    .into_any_element()
            } else {
                div()
                    .w(theme.metrics.space_lg)
                    .flex_none()
                    .into_any_element()
            };
            row = row.child(disclosure);
            let label = if let Some(rename) = self
                .library_rename
                .as_ref()
                .filter(|rename| rename.id == id)
            {
                TextInput::new("media-library-rename", &rename.input)
                    .inline_rename()
                    .into_any_element()
            } else {
                div().truncate().child(title).into_any_element()
            };
            row = row.children(
                marker
                    .map(|marker| marker.render(index, line_start, theme.metrics.space_lg, cx))
                    .into_iter()
                    .flatten(),
            );
            row = row
                .when(receives, |row| row.child(tree_drop_frame(cx)))
                .role(gpui::Role::Button)
                .aria_label(text(&library, "title").to_string())
                .aria_selected(selected)
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        this.audio = audio;
                        this.library_selection_mut(audio).context(&menu_id);
                        this.library_menu_id = Some(menu_id.clone());
                        this.menu_position = None;
                        this.library_menu = Some((event.position, false));
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .child(
                    orbit_ui::icon(if folder {
                        "folder"
                    } else if library["type"] == "smart" {
                        "bulb"
                    } else if audio {
                        "list"
                    } else {
                        "polaroid"
                    })
                    .text_color(theme.colors.text_muted),
                )
                .child(
                    div()
                        .debug_selector(move || format!("media-library-label-{label_id}"))
                        .flex_1()
                        .min_w_0()
                        .child(label),
                )
                .on_click(
                    cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                        if this
                            .library_rename
                            .as_ref()
                            .is_some_and(|rename| rename.id == id)
                        {
                            return;
                        }
                        let order = library_order(&this.libraries, audio);
                        let keys = event.modifiers();
                        let modifiers = Modifiers::from(keys);
                        if (modifiers.range || modifiers.toggle)
                            && this.library_selection(audio).is_empty()
                        {
                            let active = this.library_for(audio).clone();
                            this.library_selection_mut(audio).select(
                                &order,
                                &active,
                                Default::default(),
                            );
                        }
                        this.library_selection_mut(audio).select(&order, &id, keys);
                        cx.notify();
                        if modifiers.range || modifiers.toggle {
                            return;
                        }
                        if event.click_count() >= 2 {
                            this.audio = audio;
                            if !this.edits_blocked() {
                                this.begin_library_rename(id.clone(), window, cx);
                            }
                            return;
                        }
                        if folder {
                            this.toggle_folder(&id, audio, cx);
                            return;
                        }
                        this.open_media_library(&id, audio, cx);
                    }),
                )
                .on_drag(drag, |drag, _, _, cx| {
                    let label = if drag.ids.len() > 1 {
                        format!("{} ({})", drag.title, drag.ids.len())
                    } else {
                        drag.title.clone()
                    };
                    cx.new(|_| DragLabel(label))
                })
                .on_drag_move::<LibraryDrag>(cx.listener({
                    let over = over.clone();
                    move |this, event: &gpui::DragMoveEvent<LibraryDrag>, _, cx| {
                        let drag = event.drag(cx);
                        if drag.audio == audio {
                            let own = drag.ids.contains(&over);
                            this.drag_over_library(&over, own, audio, event, cx);
                        }
                    }
                }))
                .on_drag_move::<ExternalPaths>(cx.listener(
                    move |this, event: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
                        if may_hold_folder(event.drag(cx)) {
                            this.drag_over_library(&over, false, audio, event, cx);
                        }
                    },
                ))
                .on_drop::<LibraryDrag>(cx.listener(move |this, drag: &LibraryDrag, _, cx| {
                    cx.stop_propagation();
                    if drag.audio != audio || drag.ids.contains(&drop) {
                        return;
                    }
                    let Some((target, placement)) = this
                        .library_drop
                        .take()
                        .filter(|(target, _)| target == &drop)
                    else {
                        return;
                    };
                    cx.notify();
                    this.move_library(&drag.ids, &target, placement.as_str(), audio, cx);
                }))
                .on_drag_move::<AssetDrag>(cx.listener(
                    move |this, event: &gpui::DragMoveEvent<AssetDrag>, _, cx| {
                        if event.drag(cx).audio == audio {
                            this.drag_assets_over_library(&over_assets, event, cx);
                        }
                    },
                ))
                .on_drop::<AssetDrag>(cx.listener(move |this, drag: &AssetDrag, _, cx| {
                    this.library_drop = None;
                    cx.notify();
                    if drag.audio == audio && !folder {
                        this.add_dragged_assets(drag, &add, None, cx);
                    }
                }));
            rows_out.push(row.into_any_element());
        }
        rows_out
    }
    /// Escape, drag feedback, and the drop that moves a library to the root, shared by both library trees.
    pub(super) fn library_surface(
        &mut self,
        body: Stateful<Div>,
        audio: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        body.capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" {
                this.library_rename = None;
                this.library_menu = None;
                this.library_drop = None;
                cx.stop_propagation();
                cx.notify();
            }
        }))
        // Runs before the rows' listeners. Below the last row the libraries land at the end of the root.
        .on_drag_move::<LibraryDrag>(cx.listener(
            move |this, event: &gpui::DragMoveEvent<LibraryDrag>, _, cx| {
                let drag = event.drag(cx);
                if drag.audio == audio {
                    let dragged = drag.ids.clone();
                    this.drag_over_libraries(&dragged, audio, event, cx);
                }
            },
        ))
        .on_drag_move::<ExternalPaths>(cx.listener(
            move |this, event: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
                if may_hold_folder(event.drag(cx)) {
                    this.drag_over_libraries(&[], audio, event, cx);
                }
            },
        ))
        .on_drag_move::<AssetDrag>(cx.listener(
            move |this, event: &gpui::DragMoveEvent<AssetDrag>, _, cx| {
                if event.drag(cx).audio == audio && this.library_drop.take().is_some() {
                    cx.notify();
                }
            },
        ))
        .on_file_drop_exit(cx.listener(|this, _, _, cx| {
            this.library_drop = None;
            cx.notify();
        }))
        .on_drop::<ExternalPaths>(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
            this.drop_files(paths, audio, cx);
            cx.notify();
        }))
        .on_mouse_up_out(
            gpui::MouseButton::Left,
            dismiss_on_click_outside(cx, move |this, cx| {
                if this.library_selection_mut(audio).dismiss() {
                    cx.notify();
                }
            }),
        )
        .on_mouse_up_out(
            gpui::MouseButton::Left,
            cx.listener(|_, _, _, cx| {
                // Outside handlers run during capture, before a child row consumes the drop.
                let weak = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if this.library_drop.take().is_some() {
                            cx.notify();
                        }
                    });
                });
            }),
        )
        .on_drop::<LibraryDrag>(cx.listener(|this, drag: &LibraryDrag, _, cx| {
            let (target, placement) = match this.library_drop.take() {
                Some((target, mode)) => (target, mode.as_str()),
                None => (String::new(), "root"),
            };
            this.move_library(&drag.ids, &target, placement, drag.audio, cx)
        }))
        .into_any_element()
    }
    pub(super) fn sidebar(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let mut body = div()
            .id("media-libraries-scroll")
            .debug_selector(|| "media-libraries".to_string())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.graphics_library_scroll)
            .track_focus(&self.graphics_library_focus)
            .on_key_down(
                cx.listener(|this, event, window, cx| this.library_key(false, event, window, cx)),
            );
        let header = PanelHeader::new(t.t("media.graphics")).action(
            IconButton::new("create-false", "plus", t.t("media.action.createGraphics")).on_click(
                cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                    this.audio = false;
                    this.menu_position = None;
                    this.library_menu = Some((event.position(), true));
                    cx.notify();
                }),
            ),
        );
        for row in self.library_rows(false, cx) {
            body = body.child(row);
        }
        let content_id = orbit_host::motion_background::LIBRARY_ID;
        if self.needs_orbit_content_row() {
            body = body.child(
                list_row(
                    "media-library-orbit-content",
                    self.graphics_library_selection.is_empty() && self.library == content_id,
                    cx,
                )
                .debug_selector(|| "media-library-orbit-content".to_string())
                .pl(theme.metrics.space_xs * 2. + theme.metrics.space_lg)
                .cursor_pointer()
                .child(orbit_ui::icon("polaroid").text_color(theme.colors.text_muted))
                .child(t.t("media.orbitContent.title"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.audio = false;
                    *this.library_for_mut(false) = content_id.to_owned();
                    this.rebuild();
                    cx.notify();
                })),
            );
        }
        // Deliberately below the graphics libraries, unlike React: the maintainer asked for it here.
        let video_inputs_selected = self.graphics_library_selection.is_empty()
            && self.library == crate::media::video_inputs::VIDEO_INPUT_LIBRARY;
        body = body.child(
            list_row("media-library-video-inputs", video_inputs_selected, cx)
                .debug_selector(|| "media-library-video-inputs".into())
                .pl(theme.metrics.space_xs * 2. + theme.metrics.space_lg)
                .hover(|style| {
                    style.bg(if video_inputs_selected {
                        theme.colors.selected
                    } else {
                        theme.colors.panel_bg
                    })
                })
                .cursor_pointer()
                .child(orbit_ui::icon("video").text_color(theme.colors.text_muted))
                .child(t.t("videoInputs.title"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.audio = false;
                    *this.library_for_mut(false) =
                        crate::media::video_inputs::VIDEO_INPUT_LIBRARY.to_string();
                    this.rebuild();
                    cx.notify();
                })),
        );
        div()
            .flex()
            .flex_col()
            .flex_none()
            .min_h_0()
            .w(gpui::px(self.sidebar_width))
            .border_r_1()
            .border_color(theme.colors.border)
            .child(header)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(self.library_surface(body, false, cx))
                    .child(Scrollbar::vertical(
                        "media-libraries-scrollbar",
                        &self.graphics_library_scroll,
                    ))
                    .child(Scrollbar::scroll_on_drag(&self.graphics_library_scroll)),
            )
            .into_any_element()
    }

    fn needs_orbit_content_row(&self) -> bool {
        self.libraries
            .iter()
            .all(|library| library["id"] != orbit_host::motion_background::LIBRARY_ID)
    }
}

/// Dropped folders are placed in the tree. Whether a path is a folder is read only after the drop.
fn may_hold_folder(paths: &ExternalPaths) -> bool {
    paths.0.iter().any(|path| media_kind(path).is_none())
}

fn library_order(libraries: &[Value], audio: bool) -> Vec<String> {
    visible(libraries, audio)
        .into_iter()
        .filter_map(|(library, _)| library["id"].as_str().map(str::to_owned))
        .collect()
}
