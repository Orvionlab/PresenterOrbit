//! The library tree and the playlist tree: selection, inline rename, context menus, collapse, and drag and drop
//! with insertion lines. Ports of `CollectionBrowserTop.tsx`, `CollectionLibraryTreeItem.tsx`, and the tree parts of
//! `CollectionMenuLayer.tsx`. The view only forwards events to the controllers in `tree_actions.rs`.

use gpui::{
    div, prelude::*, px, AnyElement, App, ClickEvent, Context, DragMoveEvent, Entity, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, Render, ScrollHandle, SharedString, Subscription,
    Window,
};
use orbit_ui::controls::{
    list_row, ActionButton, ButtonVariant, ContextMenu, Dialog, IconButton, InputEvent, InputState,
    MenuEntry, MenuItem, PanelHeader, Scrollbar, TextInput,
};
use orbit_ui::{icon, ActiveTheme, Translator};

use super::drag::{
    after_folder_as_root, is_noop_library_drop, is_noop_playlist_drop, tree_drop_marker,
    tree_drop_mode, TreeDropMarker, TreeKind, FOLDER_OPEN_DELAY,
};
use super::model::{parent_id, DropMode, Library, Playlist};
use super::selection::{
    adjacent_row, dismiss_on_click_outside, is_library_selected, is_playlist_selected,
    select_library, select_playlist, selected_library_ids, selected_playlist_ids,
    vertical_direction, Modifiers,
};
use super::tree_actions::{
    self, delete_libraries_message, deleted_item_ids, handle_library_menu_action,
    handle_playlist_menu_action, DetachExt, LibraryMenuOutcome,
};
use crate::state::runtime::Runtime;
use crate::state::slices::{CreateMenu, CreateMenuKind, TreeMenu};
use crate::state::view_state::NamedScroll;

/// The payload of a drag in either tree.
#[derive(Clone)]
pub struct TreeDrag {
    kind: TreeKind,
    /// The dragged rows in display order.
    ids: Vec<String>,
    title: SharedString,
}

struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px(theme.metrics.space_sm)
            .py(theme.metrics.space_2xs)
            .border_1()
            .border_color(theme.colors.accent)
            .bg(theme.colors.popover_bg)
            .text_color(theme.colors.text)
            .text_size(theme.metrics.font_sm)
            .child(self.0.clone())
    }
}

#[derive(Clone, PartialEq)]
struct Indicator {
    kind: TreeKind,
    target: String,
    mode: DropMode,
}

struct Rename {
    key: String,
    input: Entity<InputState>,
    _subscription: Subscription,
}

pub struct TreesView {
    runtime: Runtime,
    library_focus: FocusHandle,
    playlist_focus: FocusHandle,
    library_scroll: ScrollHandle,
    playlist_scroll: ScrollHandle,
    rename: Option<Rename>,
    confirm_delete: Option<Vec<String>>,
    indicator: Option<Indicator>,
    folder_open: Option<(String, gpui::Task<()>)>,
    _subscriptions: Vec<Subscription>,
}

/// The rows of the playlist tree in display order: each playlist with its index and depth, children after their
/// parent unless the parent is collapsed.
pub fn playlist_rows(playlists: &[Playlist]) -> Vec<(usize, usize)> {
    fn visit(
        playlists: &[Playlist],
        parent: &str,
        depth: usize,
        visited: &mut Vec<String>,
        rows: &mut Vec<(usize, usize)>,
    ) {
        for (index, playlist) in playlists.iter().enumerate() {
            if parent_id(playlists, playlist) != parent || visited.contains(&playlist.id) {
                continue;
            }
            rows.push((index, depth));
            if !playlist.collapsed {
                visited.push(playlist.id.clone());
                visit(playlists, &playlist.id, depth + 1, visited, rows);
                visited.pop();
            }
        }
    }
    let mut rows = Vec::new();
    visit(playlists, "", 0, &mut Vec::new(), &mut rows);
    rows
}

/// The indentation of one folder level in the playlist tree.
const PLAYLIST_INDENT: gpui::Pixels = px(18.);

impl TreesView {
    pub(crate) fn select_all(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        let kind = if self.library_focus.contains_focused(window, cx) {
            TreeKind::Library
        } else if self.playlist_focus.contains_focused(window, cx) {
            TreeKind::Playlist
        } else {
            return false;
        };
        self.runtime.edit_ui(cx, |content, ui| match kind {
            TreeKind::Library => {
                if content.library(&ui.selected_library_id).is_none()
                    || !ui.selected_playlist_id.is_empty()
                {
                    if let Some(first) = content.libraries.first() {
                        select_library(content, ui, &first.id, Some(0), Modifiers::default());
                    }
                }
                ui.selected_library_ids =
                    content.libraries.iter().map(|row| row.id.clone()).collect();
            }
            TreeKind::Playlist => {
                let rows = playlist_rows(&content.playlists);
                if !rows
                    .iter()
                    .any(|(index, _)| content.playlists[*index].id == ui.selected_playlist_id)
                {
                    if let Some(&(index, _)) = rows.first() {
                        select_playlist(
                            content,
                            ui,
                            &content.playlists[index].id,
                            Some(index),
                            Modifiers::default(),
                        );
                    }
                }
                ui.selected_playlist_ids = rows
                    .into_iter()
                    .map(|(index, _)| content.playlists[index].id.clone())
                    .collect();
            }
        });
        true
    }

    pub fn new(runtime: Runtime, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&runtime.content, |_, _, cx| cx.notify()),
            cx.observe(&runtime.ui, |_, _, cx| cx.notify()),
        ];
        Self {
            runtime,
            library_focus: cx.focus_handle().tab_stop(true),
            playlist_focus: cx.focus_handle().tab_stop(true),
            library_scroll: ScrollHandle::new(),
            playlist_scroll: ScrollHandle::new(),
            rename: None,
            confirm_delete: None,
            indicator: None,
            folder_open: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn scroll_lists(&self) -> Vec<NamedScroll> {
        vec![
            ("libraries", self.library_scroll.clone()),
            ("playlists", self.playlist_scroll.clone()),
        ]
    }

    fn dismiss_selection(&self, kind: TreeKind, cx: &mut Context<Self>) {
        let ui = self.runtime.ui.read(cx);
        let ids = match kind {
            TreeKind::Library => &ui.selected_library_ids,
            TreeKind::Playlist => &ui.selected_playlist_ids,
        };
        if ids.is_empty() {
            return;
        }
        self.runtime.edit_ui(cx, |_, ui| match kind {
            TreeKind::Library => {
                ui.selected_library_ids.clear();
                ui.library_anchor = None;
            }
            TreeKind::Playlist => {
                ui.selected_playlist_ids.clear();
                ui.playlist_anchor = None;
            }
        });
    }

    fn navigate(
        &mut self,
        kind: TreeKind,
        event: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (focus, scroll) = match kind {
            TreeKind::Library => (&self.library_focus, &self.library_scroll),
            TreeKind::Playlist => (&self.playlist_focus, &self.playlist_scroll),
        };
        let Some(direction) = vertical_direction(event) else {
            return;
        };
        if self.rename.is_some() || !focus.is_focused(window) {
            return;
        }
        cx.stop_propagation();
        let (content, ui) = (self.runtime.content.read(cx), self.runtime.ui.read(cx));
        let (selected, rows): (_, Vec<_>) = match kind {
            TreeKind::Library => (
                &ui.selected_library_id,
                content
                    .libraries
                    .iter()
                    .map(|library| &library.id)
                    .collect(),
            ),
            TreeKind::Playlist => (
                &ui.selected_playlist_id,
                playlist_rows(&content.playlists)
                    .into_iter()
                    .map(|(index, _)| &content.playlists[index].id)
                    .collect(),
            ),
        };
        let current = rows.iter().position(|id| *id == selected);
        let Some(next) = adjacent_row(current, rows.len(), direction) else {
            return;
        };
        let id = rows[next].clone();
        self.runtime.edit_ui(cx, |content, ui| match kind {
            TreeKind::Library => select_library(content, ui, &id, Some(next), Modifiers::default()),
            TreeKind::Playlist => select_playlist(content, ui, &id, None, Modifiers::default()),
        });
        scroll.scroll_to_item(next);
    }

    /// Keeps the inline rename input in step with `rename_library_id` and `rename_playlist_id`.
    fn sync_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = {
            let (content, ui) = (self.runtime.content.read(cx), self.runtime.ui.read(cx));
            if !ui.rename_library_id.is_empty() {
                content
                    .library(&ui.rename_library_id)
                    .map(|library| (format!("library:{}", library.id), library.title.clone()))
            } else if !ui.rename_playlist_id.is_empty() {
                content
                    .playlist(&ui.rename_playlist_id)
                    .map(|playlist| (format!("playlist:{}", playlist.id), playlist.title.clone()))
            } else {
                None
            }
        };
        match wanted {
            None => self.rename = None,
            Some((key, _)) if self.rename.as_ref().is_some_and(|rename| rename.key == key) => {}
            Some((key, title)) => {
                let content = self.runtime.content.read(cx);
                if let Some(id) = key.strip_prefix("library:") {
                    if let Some(index) = content.libraries.iter().position(|l| l.id == id) {
                        self.library_scroll.scroll_to_item(index);
                    }
                } else if let Some(id) = key.strip_prefix("playlist:") {
                    if let Some(row) = playlist_rows(&content.playlists)
                        .iter()
                        .position(|(i, _)| content.playlists[*i].id == id)
                    {
                        self.playlist_scroll.scroll_to_item(row);
                    }
                }
                let input = orbit_ui::controls::input_state(title, window, cx);
                let owner = key.clone();
                let subscription = cx.subscribe_in(
                    &input,
                    window,
                    move |this, input, event: &InputEvent, _, cx| {
                        let commit = match event {
                            InputEvent::PressEnter { .. } => true,
                            // Leaving the field commits too, unless Enter or Escape already ended the rename.
                            InputEvent::Blur => this
                                .rename
                                .as_ref()
                                .is_some_and(|rename| rename.key == owner),
                            _ => false,
                        };
                        if commit {
                            let value = input.read(cx).value().to_string();
                            this.commit_rename(&owner, &value, cx);
                        }
                    },
                );
                input.update(cx, |state, cx| {
                    state.focus(window, cx);
                    state.select_all(window, cx);
                });
                self.rename = Some(Rename {
                    key,
                    input,
                    _subscription: subscription,
                });
            }
        }
    }

    fn commit_rename(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        self.rename = None;
        let Some((kind, id)) = key.split_once(':') else {
            return;
        };
        let runtime = self.runtime.clone();
        if kind == "library" {
            tree_actions::commit_library_title(&runtime, cx, id, value).detach_task();
        } else {
            tree_actions::commit_playlist_title(&runtime, cx, id, value).detach_task();
        }
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        self.rename = None;
        self.runtime.ui.update(cx, |ui, cx| {
            ui.rename_library_id.clear();
            ui.rename_playlist_id.clear();
            cx.notify();
        });
    }

    fn rename_field(&self, key: &str, id: &'static str) -> Option<AnyElement> {
        let rename = self.rename.as_ref().filter(|rename| rename.key == key)?;
        Some(
            div()
                .flex_1()
                .min_w_0()
                .child(TextInput::new(id, &rename.input).inline_rename())
                .into_any_element(),
        )
    }

    fn open_menu_at(&mut self, kind: TreeKind, id: &str, event: &MouseDownEvent, cx: &mut App) {
        let position = (f32::from(event.position.x), f32::from(event.position.y));
        let id = id.to_string();
        self.runtime.edit_ui(cx, |content, ui| match kind {
            TreeKind::Library => {
                let current = selected_library_ids(content, ui);
                let clicked_selected = current.contains(&id);
                let ids = if clicked_selected {
                    current.clone()
                } else {
                    vec![id.clone()]
                };
                ui.selected_library_ids = if clicked_selected {
                    current
                } else if ui.selected_playlist_id.is_empty() && !ui.selected_library_id.is_empty() {
                    vec![ui.selected_library_id.clone()]
                } else {
                    Vec::new()
                };
                ui.library_anchor = content
                    .libraries
                    .iter()
                    .position(|library| library.id == id);
                ui.close_menus();
                ui.library_menu = Some(TreeMenu { id, ids, position });
            }
            TreeKind::Playlist => {
                let current = selected_playlist_ids(content, ui);
                let clicked_selected = current.contains(&id);
                let ids = if clicked_selected {
                    current.clone()
                } else {
                    vec![id.clone()]
                };
                ui.selected_library_ids =
                    if ui.selected_playlist_id.is_empty() && !ui.selected_library_id.is_empty() {
                        vec![ui.selected_library_id.clone()]
                    } else {
                        Vec::new()
                    };
                ui.selected_playlist_ids = if clicked_selected {
                    current
                } else if !ui.selected_playlist_id.is_empty() {
                    vec![ui.selected_playlist_id.clone()]
                } else {
                    Vec::new()
                };
                ui.close_menus();
                ui.playlist_menu = Some(TreeMenu { id, ids, position });
            }
        });
    }

    fn on_drag_over(
        &mut self,
        kind: TreeKind,
        id: &str,
        event: &DragMoveEvent<TreeDrag>,
        cx: &mut Context<Self>,
    ) {
        let drag = event.drag(cx).clone();
        if drag.kind != kind || !event.bounds.contains(&event.event.position) {
            return;
        }
        if drag.ids.iter().any(|dragged| dragged == id) {
            self.indicator = None;
            cx.notify();
            return;
        }
        let offset = f32::from(event.event.position.y - event.bounds.origin.y);
        let height = f32::from(event.bounds.size.height);
        let content = self.runtime.content.read(cx);
        let (is_folder, collapsed, nested_last) = match kind {
            TreeKind::Library => (false, false, false),
            TreeKind::Playlist => (
                content
                    .playlist(id)
                    .is_some_and(|playlist| playlist.is_folder()),
                content
                    .playlist(id)
                    .is_some_and(|playlist| playlist.collapsed),
                after_folder_as_root(&content.playlists, id),
            ),
        };
        let mode = tree_drop_mode(offset, height, kind, is_folder, nested_last);
        let noop = drag.ids.iter().all(|dragged| match kind {
            TreeKind::Library => is_noop_library_drop(&content.libraries, dragged, id, mode),
            TreeKind::Playlist => is_noop_playlist_drop(&content.playlists, dragged, id, mode),
        });
        self.indicator = (!noop).then(|| Indicator {
            kind,
            target: id.to_string(),
            mode,
        });
        if collapsed && mode == DropMode::Inside {
            self.open_folder_after_delay(id, cx);
        }
        cx.notify();
    }

    fn open_folder_after_delay(&mut self, id: &str, cx: &mut Context<Self>) {
        if self
            .folder_open
            .as_ref()
            .is_some_and(|(pending, _)| pending == id)
        {
            return;
        }
        let folder = id.to_string();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FOLDER_OPEN_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.folder_open = None;
                let hovered = this.indicator.as_ref().is_some_and(|indicator| {
                    indicator.target == folder && indicator.mode == DropMode::Inside
                });
                let runtime = this.runtime.clone();
                let collapsed = runtime
                    .content
                    .read(cx)
                    .playlist(&folder)
                    .is_some_and(|playlist| playlist.collapsed);
                if hovered && collapsed && cx.has_active_drag() {
                    tree_actions::toggle_playlist_collapsed(&runtime, cx, &folder).detach_task();
                }
            });
        });
        self.folder_open = Some((id.to_string(), task));
    }

    fn drop_on(&mut self, kind: TreeKind, id: &str, drag: &TreeDrag, cx: &mut Context<Self>) {
        let indicator = self.indicator.take();
        cx.notify();
        let Some(indicator) = indicator.filter(|i| i.kind == kind && i.target == id) else {
            return;
        };
        if drag.kind != kind {
            return;
        }
        let runtime = self.runtime.clone();
        match kind {
            TreeKind::Library => {
                for dragged in &drag.ids {
                    tree_actions::reorder_libraries(
                        &runtime,
                        cx,
                        dragged,
                        id,
                        indicator.mode == DropMode::After,
                    )
                    .detach_task();
                }
            }
            TreeKind::Playlist => {
                tree_actions::reorder_playlists(&runtime, cx, &drag.ids, id, indicator.mode)
                    .detach_task();
            }
        }
    }

    /// Below the last playlist row the playlists land at the end of the root.
    fn on_drag_over_root(&mut self, event: &DragMoveEvent<TreeDrag>, cx: &mut Context<Self>) {
        let drag = event.drag(cx).clone();
        if drag.kind != TreeKind::Playlist || !event.bounds.contains(&event.event.position) {
            return;
        }
        let playlists = &self.runtime.content.read(cx).playlists;
        let last_root = playlist_rows(playlists)
            .into_iter()
            .rfind(|(_, depth)| *depth == 0)
            .map(|(index, _)| playlists[index].id.clone())
            .filter(|target| {
                !drag.ids.contains(target)
                    && !drag.ids.iter().all(|dragged| {
                        is_noop_playlist_drop(playlists, dragged, target, DropMode::After)
                    })
            });
        self.indicator = last_root.map(|target| Indicator {
            kind: TreeKind::Playlist,
            target,
            mode: DropMode::After,
        });
        cx.notify();
    }

    fn drop_on_root(&mut self, drag: &TreeDrag, cx: &mut Context<Self>) {
        let indicator = self.indicator.take();
        cx.notify();
        if drag.kind != TreeKind::Playlist {
            return;
        }
        let runtime = self.runtime.clone();
        match indicator {
            Some(Indicator { target, mode, .. }) => {
                tree_actions::reorder_playlists(&runtime, cx, &drag.ids, &target, mode)
                    .detach_task();
            }
            None => tree_actions::move_playlists_to_root(&runtime, cx, &drag.ids).detach(),
        }
    }

    fn drop_marker<'a>(
        &self,
        kind: TreeKind,
        rows: impl Iterator<Item = (&'a str, usize)>,
    ) -> Option<TreeDropMarker> {
        let indicator = self.indicator.as_ref().filter(|i| i.kind == kind)?;
        let (ids, depths): (Vec<_>, Vec<_>) = rows.unzip();
        let target = ids.iter().position(|id| *id == indicator.target)?;
        Some(tree_drop_marker(&depths, target, indicator.mode))
    }

    fn library_row(
        &self,
        index: usize,
        library: &Library,
        marks: impl Iterator<Item = AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (content, ui) = (self.runtime.content.read(cx), self.runtime.ui.read(cx));
        let selected =
            is_library_selected(content, ui, &library.id, ui.selected_playlist_id.is_empty());
        let context_target = ui
            .library_menu
            .as_ref()
            .is_some_and(|menu| menu.ids.contains(&library.id) || menu.id == library.id);
        let theme = *cx.theme();
        let id = library.id.clone();
        let title: SharedString = library.title.clone().into();
        let renaming = self.rename_field(&format!("library:{id}"), "library-rename");
        let drag = TreeDrag {
            kind: TreeKind::Library,
            ids: vec![id.clone()],
            title: title.clone(),
        };
        let (selector_id, click_id, rename_id, menu_id, hover_id, drop_id) = (
            id.clone(),
            id.clone(),
            id.clone(),
            id.clone(),
            id.clone(),
            id,
        );
        list_row(("library", index), selected, cx)
            .relative()
            .debug_selector(move || format!("library-{selector_id}"))
            .when(context_target && !selected, |row| {
                row.border_1().border_color(theme.colors.accent)
            })
            .child(div().flex_none().w(theme.metrics.space_lg))
            .child(icon("library").text_color(theme.colors.text))
            .child(match renaming {
                Some(field) => field,
                None => div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(title)
                    .into_any_element(),
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if this.rename.is_some() {
                    return;
                }
                if event.click_count() >= 2 {
                    this.runtime.ui.update(cx, |ui, cx| {
                        ui.rename_library_id = rename_id.clone();
                        cx.notify();
                    });
                    return;
                }
                let modifiers: Modifiers = event.modifiers().into();
                this.runtime.edit_ui(cx, |content, ui| {
                    select_library(content, ui, &click_id, Some(index), modifiers)
                });
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_menu_at(TreeKind::Library, &menu_id, event, cx);
                }),
            )
            .on_drag(drag, |drag, _, _, cx| {
                cx.new(|_| DragPreview(drag.title.clone()))
            })
            .on_drag_move::<TreeDrag>(cx.listener(
                move |this, event: &DragMoveEvent<TreeDrag>, _, cx| {
                    this.on_drag_over(TreeKind::Library, &hover_id, event, cx)
                },
            ))
            .on_drop::<TreeDrag>(cx.listener(move |this, drag: &TreeDrag, _, cx| {
                this.drop_on(TreeKind::Library, &drop_id, drag, cx)
            }))
            .children(marks)
            .into_any_element()
    }

    fn playlist_row(
        &self,
        (index, depth): (usize, usize),
        has_children: bool,
        playlist: &Playlist,
        selection: &[String],
        marks: impl Iterator<Item = AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.global::<Translator>();
        let (content, ui) = (self.runtime.content.read(cx), self.runtime.ui.read(cx));
        let selected = is_playlist_selected(content, ui, &playlist.id);
        let active = ui.selected_playlist_id == playlist.id && !selected;
        let context_target = ui
            .playlist_menu
            .as_ref()
            .is_some_and(|menu| menu.ids.contains(&playlist.id) || menu.id == playlist.id);
        let theme = *cx.theme();
        let id = playlist.id.clone();
        let title: SharedString = playlist.title.clone().into();
        let renaming = self.rename_field(&format!("playlist:{id}"), "playlist-rename");
        let drag = TreeDrag {
            kind: TreeKind::Playlist,
            title: if selected && selection.len() > 1 {
                format!("{title} ({})", selection.len()).into()
            } else {
                title.clone()
            },
            ids: if selected && !selection.is_empty() {
                selection.to_vec()
            } else {
                vec![id.clone()]
            },
        };
        let collapse = (playlist.is_folder() && has_children).then(|| {
            let toggle_id = id.clone();
            div()
                .id(("playlist-collapse", index))
                .debug_selector({
                    let id = id.clone();
                    move || format!("playlist-collapse-{id}")
                })
                .flex_none()
                .w(theme.metrics.space_lg)
                .cursor_pointer()
                .tooltip(orbit_ui::controls::tooltip_text(if playlist.collapsed {
                    t.t("media.folder.open")
                } else {
                    t.t("media.folder.close")
                }))
                .child(
                    icon(if playlist.collapsed {
                        "chevron-right"
                    } else {
                        "chevron-down"
                    })
                    .text_color(theme.colors.text),
                )
                // The chevron toggles; it must not also select the row.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let runtime = this.runtime.clone();
                    tree_actions::toggle_playlist_collapsed(&runtime, cx, &toggle_id).detach_task();
                    cx.stop_propagation();
                }))
        });
        let (selector_id, click_id, rename_id, menu_id, hover_id, drop_id) = (
            id.clone(),
            id.clone(),
            id.clone(),
            id.clone(),
            id.clone(),
            id,
        );
        list_row(("playlist", index), selected, cx)
            .relative()
            .pl(theme.metrics.space_sm + PLAYLIST_INDENT * depth as f32)
            .debug_selector(move || format!("playlist-{selector_id}"))
            .when(active, |row| {
                row.border_2().border_color(theme.colors.accent)
            })
            .when(context_target && !selected && !active, |row| {
                row.border_1().border_color(theme.colors.accent)
            })
            .child(match collapse {
                Some(collapse) => collapse.into_any_element(),
                None => div()
                    .flex_none()
                    .w(theme.metrics.space_lg)
                    .into_any_element(),
            })
            .child(
                icon(if playlist.is_folder() {
                    "folder"
                } else {
                    "list"
                })
                .text_color(theme.colors.text),
            )
            .child(match renaming {
                Some(field) => field,
                None => div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(title)
                    .into_any_element(),
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if this.rename.is_some() {
                    return;
                }
                if event.click_count() >= 2 {
                    this.runtime.ui.update(cx, |ui, cx| {
                        ui.rename_playlist_id = rename_id.clone();
                        cx.notify();
                    });
                    return;
                }
                let modifiers: Modifiers = event.modifiers().into();
                this.runtime.edit_ui(cx, |content, ui| {
                    select_playlist(content, ui, &click_id, Some(index), modifiers)
                });
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_menu_at(TreeKind::Playlist, &menu_id, event, cx);
                }),
            )
            .on_drag(drag, |drag, _, _, cx| {
                cx.new(|_| DragPreview(drag.title.clone()))
            })
            .on_drag_move::<TreeDrag>(cx.listener(
                move |this, event: &DragMoveEvent<TreeDrag>, _, cx| {
                    this.on_drag_over(TreeKind::Playlist, &hover_id, event, cx)
                },
            ))
            .on_drop::<TreeDrag>(cx.listener(move |this, drag: &TreeDrag, _, cx| {
                this.drop_on(TreeKind::Playlist, &drop_id, drag, cx)
            }))
            .children(marks)
            .into_any_element()
    }

    fn library_menu(&self, menu: &TreeMenu, t: Translator, cx: &mut Context<Self>) -> AnyElement {
        let multi = menu.ids.len() > 1;
        let (runtime, id) = (self.runtime.clone(), menu.id.clone());
        let mut entries = Vec::new();
        let view = cx.weak_entity();
        let action = |label: String, action: &'static str| -> MenuEntry {
            let (runtime, id, view) = (runtime.clone(), id.clone(), view.clone());
            MenuItem::new(label)
                .on_click(move |_, _, cx| {
                    if let LibraryMenuOutcome::ConfirmDelete(ids) =
                        handle_library_menu_action(&runtime, cx, action, &id)
                    {
                        view.update(cx, |this, cx| {
                            this.confirm_delete = Some(ids);
                            cx.notify();
                        })
                        .ok();
                    }
                })
                .into()
        };
        if !multi {
            entries.push(action(t.t("common.rename"), "rename"));
        }
        entries.push(action(t.t("common.delete"), "delete"));
        let position = gpui::point(px(menu.position.0), px(menu.position.1));
        let close = self.runtime.clone();
        ContextMenu::new("library-menu", position, entries, move |_, _, cx| {
            // The menu item's own action runs after this and still reads the menu, so it closes afterwards.
            let close = close.clone();
            cx.defer(move |cx| {
                close.ui.update(cx, |ui, cx| {
                    ui.library_menu = None;
                    cx.notify();
                });
            });
        })
        .width(px(180.))
        .into_any_element()
    }

    fn playlist_menu(&self, menu: &TreeMenu, t: Translator) -> AnyElement {
        let multi = menu.ids.len() > 1;
        let (runtime, id) = (self.runtime.clone(), menu.id.clone());
        let mut entries = Vec::new();
        let action = |label: String, action: &'static str| -> MenuEntry {
            let (runtime, id) = (runtime.clone(), id.clone());
            MenuItem::new(label)
                .on_click(move |_, _, cx| handle_playlist_menu_action(&runtime, cx, action, &id))
                .into()
        };
        if !multi {
            entries.push(action(t.t("common.rename"), "rename"));
            entries.push(MenuEntry::Separator);
        }
        entries.push(action(t.t("common.duplicate"), "duplicate"));
        entries.push(action(t.t("common.delete"), "delete"));
        let position = gpui::point(px(menu.position.0), px(menu.position.1));
        let close = self.runtime.clone();
        ContextMenu::new("playlist-menu", position, entries, move |_, _, cx| {
            // The menu item's own action runs after this and still reads the menu, so it closes afterwards.
            let close = close.clone();
            cx.defer(move |cx| {
                close.ui.update(cx, |ui, cx| {
                    ui.playlist_menu = None;
                    cx.notify();
                });
            });
        })
        .width(px(236.))
        .into_any_element()
    }

    fn create_menu(&self, menu: &CreateMenu, t: Translator) -> AnyElement {
        let runtime = self.runtime.clone();
        let item = |label: String, run: fn(&Runtime, &mut App)| -> MenuEntry {
            let runtime = runtime.clone();
            MenuItem::new(label)
                .on_click(move |_, _, cx| run(&runtime, cx))
                .into()
        };
        let entries = match menu.kind {
            CreateMenuKind::LibraryTree => vec![
                item(t.t("appMenu.newLibrary"), |runtime, cx| {
                    tree_actions::create_library(runtime, cx).detach()
                }),
                item(
                    t.t("collections.menu.newPresentation"),
                    super::documents::open_new_presentation,
                ),
            ],
            _ => vec![
                item(t.t("collections.menu.newPlaylist"), |runtime, cx| {
                    let title = tree_actions::translator(cx).t("collections.default.newPlaylist");
                    tree_actions::create_playlist(runtime, cx, title, None).detach()
                }),
                item(t.t("collections.menu.newPlaylistFolder"), |runtime, cx| {
                    let title = tree_actions::translator(cx).t("collections.default.newFolder");
                    tree_actions::create_playlist(runtime, cx, title, Some("folder")).detach()
                }),
            ],
        };
        let position = gpui::point(px(menu.position.0), px(menu.position.1));
        let close = self.runtime.clone();
        ContextMenu::new("tree-create-menu", position, entries, move |_, _, cx| {
            // The menu item's own action runs after this and still reads the menu, so it closes afterwards.
            let close = close.clone();
            cx.defer(move |cx| {
                close.ui.update(cx, |ui, cx| {
                    ui.create_menu = None;
                    cx.notify();
                });
            });
        })
        .width(px(224.))
        .into_any_element()
    }

    fn confirm_dialog(&self, ids: &[String], t: Translator, cx: &mut Context<Self>) -> AnyElement {
        let content = self.runtime.content.read(cx);
        let items = deleted_item_ids(content, ids).len();
        let message = delete_libraries_message(t, ids.len(), items);
        let (view, runtime, deleted) = (cx.weak_entity(), self.runtime.clone(), ids.to_vec());
        let close = {
            let view = view.clone();
            move |_: (), _: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    this.confirm_delete = None;
                    cx.notify();
                })
                .ok();
            }
        };
        Dialog::new(
            "confirm-delete-libraries",
            t.t("app.name"),
            t.t("common.cancel"),
            close.clone(),
        )
        .width(px(420.))
        .children(
            message
                .split('\n')
                .filter(|line| !line.trim().is_empty())
                .map(|line| div().child(line.trim().to_string()).into_any_element()),
        )
        .footer(
            ActionButton::new("confirm-delete-cancel", t.t("common.cancel"))
                .variant(ButtonVariant::Secondary)
                .on_click({
                    let close = close.clone();
                    move |_, window, cx| close((), window, cx)
                }),
        )
        .footer(
            ActionButton::new("confirm-delete-ok", t.t("common.delete"))
                .variant(ButtonVariant::Danger)
                .on_click(move |_, window, cx| {
                    close((), window, cx);
                    tree_actions::delete_libraries(&runtime, cx, deleted.clone()).detach();
                }),
        )
        .into_any_element()
    }
}

impl Render for TreesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_rename(window, cx);
        let t = *cx.global::<Translator>();
        let theme = *cx.theme();
        let (libraries, playlists) = {
            let content = self.runtime.content.read(cx);
            (content.libraries.clone(), content.playlists.clone())
        };
        let (library_menu, playlist_menu, create_menu) = {
            let ui = self.runtime.ui.read(cx);
            (
                ui.library_menu.clone(),
                ui.playlist_menu.clone(),
                ui.create_menu.clone().filter(|menu| {
                    matches!(
                        menu.kind,
                        CreateMenuKind::LibraryTree | CreateMenuKind::PlaylistTree
                    )
                }),
            )
        };
        let dismiss_library = dismiss_on_click_outside(cx, |this, cx| {
            this.dismiss_selection(TreeKind::Library, cx);
        });
        let dismiss_playlist = dismiss_on_click_outside(cx, |this, cx| {
            this.dismiss_selection(TreeKind::Playlist, cx);
        });
        // A line starts at the icon of the level it lands on.
        let line_start = theme.metrics.space_sm + theme.metrics.space_lg + theme.metrics.space_xs;
        let library_marker = self.drop_marker(
            TreeKind::Library,
            libraries.iter().map(|library| (library.id.as_str(), 0)),
        );
        let library_rows: Vec<AnyElement> = libraries
            .iter()
            .enumerate()
            .map(|(index, library)| {
                let marks = library_marker
                    .map(|marker| marker.render(index, line_start, px(0.), cx))
                    .into_iter()
                    .flatten();
                self.library_row(index, library, marks, cx)
            })
            .collect();
        let rows = playlist_rows(&playlists);
        let playlist_marker = self.drop_marker(
            TreeKind::Playlist,
            rows.iter()
                .map(|(index, depth)| (playlists[*index].id.as_str(), *depth)),
        );
        let selection: Vec<String> = {
            let selected = &self.runtime.ui.read(cx).selected_playlist_ids;
            rows.iter()
                .map(|(index, _)| &playlists[*index].id)
                .filter(|id| selected.contains(id))
                .cloned()
                .collect()
        };
        let playlist_elements: Vec<AnyElement> = rows
            .iter()
            .enumerate()
            .map(|(position, row)| {
                let playlist = &playlists[row.0];
                let has_children = playlists
                    .iter()
                    .any(|child| parent_id(&playlists, child) == playlist.id);
                let marks = playlist_marker
                    .map(|marker| marker.render(position, line_start, PLAYLIST_INDENT, cx))
                    .into_iter()
                    .flatten();
                self.playlist_row(*row, has_children, playlist, &selection, marks, cx)
            })
            .collect();
        let section =
            |header: PanelHeader, body: AnyElement, id: &'static str, scroll: &ScrollHandle| {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(header)
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .child(body)
                            .child(Scrollbar::vertical(id, scroll))
                            .child(Scrollbar::scroll_on_drag(scroll)),
                    )
            };
        let add_button =
            |id: &'static str, label: String, kind: CreateMenuKind, cx: &mut Context<Self>| {
                IconButton::new(id, "plus", label).on_click(cx.listener(
                    move |this, _: &ClickEvent, window, cx| {
                        let position = window.mouse_position();
                        this.runtime.ui.update(cx, |ui, cx| {
                            ui.close_menus();
                            ui.create_menu = Some(CreateMenu {
                                kind,
                                position: (f32::from(position.x), f32::from(position.y)),
                            });
                            cx.notify();
                        });
                    },
                ))
            };
        let library_header = PanelHeader::new(t.t("collections.menu.library")).action(add_button(
            "library-add",
            t.t("newPresentation.addMenu"),
            CreateMenuKind::LibraryTree,
            cx,
        ));
        let playlist_header =
            PanelHeader::new(t.t("collections.menu.playlist")).action(add_button(
                "playlist-add",
                t.t("collections.action.createPlaylist"),
                CreateMenuKind::PlaylistTree,
                cx,
            ));
        let library_menu = library_menu.map(|menu| self.library_menu(&menu, t, cx));
        let playlist_menu = playlist_menu.map(|menu| self.playlist_menu(&menu, t));
        let create_menu = create_menu.map(|menu| self.create_menu(&menu, t));
        let confirm = self
            .confirm_delete
            .clone()
            .map(|ids| self.confirm_dialog(&ids, t, cx));
        let root_drop = cx.listener(|this, drag: &TreeDrag, _, cx| this.drop_on_root(drag, cx));
        div()
            .id("collection-trees")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.rename.is_some() {
                    this.cancel_rename(cx);
                    cx.stop_propagation();
                }
            }))
            // The container's drag listener runs before the rows': it clears the line, a row under the pointer
            // draws it again.
            .on_drag_move::<TreeDrag>(cx.listener(|this, _, _, cx| {
                if this.indicator.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.indicator.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.indicator.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(
                section(
                    library_header,
                    div()
                        .id("library-tree")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.library_scroll)
                        .track_focus(&self.library_focus)
                        .on_key_down(cx.listener(|this, event, window, cx| {
                            this.navigate(TreeKind::Library, event, window, cx)
                        }))
                        .children(library_rows)
                        .into_any_element(),
                    "library-tree-scrollbar",
                    &self.library_scroll,
                )
                .id("library-tree-section")
                .on_mouse_up_out(MouseButton::Left, dismiss_library),
            )
            .child(
                section(
                    playlist_header,
                    div()
                        .id("playlist-tree")
                        .debug_selector(|| "playlist-tree".to_string())
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.playlist_scroll)
                        .track_focus(&self.playlist_focus)
                        .on_key_down(cx.listener(|this, event, window, cx| {
                            this.navigate(TreeKind::Playlist, event, window, cx)
                        }))
                        .on_drag_move::<TreeDrag>(
                            cx.listener(|this, event, _, cx| this.on_drag_over_root(event, cx)),
                        )
                        .on_drop::<TreeDrag>(root_drop)
                        .children(playlist_elements)
                        .into_any_element(),
                    "playlist-tree-scrollbar",
                    &self.playlist_scroll,
                )
                .id("playlist-tree-section")
                .on_mouse_up_out(MouseButton::Left, dismiss_playlist),
            )
            .children(library_menu)
            .children(playlist_menu)
            .children(create_menu)
            .children(confirm)
            .text_color(theme.colors.text)
    }
}
