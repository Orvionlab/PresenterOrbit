//! Where a drop lands and whether it changes anything: the pure part of `collection-drag-drop-utils.ts`.

use super::model::{
    is_after_folder_as_root_drop, last_visible_descendant_id, parent_id, root_ancestor_id,
    DropMode, Library, Playlist,
};
use gpui::{div, prelude::*, AnyElement, App, Pixels};
use orbit_ui::theme::ActiveTheme;

/// How long a drag rests on a collapsed folder before the folder opens.
pub(crate) const FOLDER_OPEN_DELAY: std::time::Duration = std::time::Duration::from_millis(700);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeKind {
    Library,
    Playlist,
}

/// The drop mode for a pointer `offset` below the top of a row of `height`: the top 30 % is before, a folder's
/// middle 40 % is inside, and the bottom 35 % of the last row of a folder's subtree escapes to the root.
pub fn tree_drop_mode(
    offset: f32,
    height: f32,
    kind: TreeKind,
    is_folder: bool,
    after_folder_as_root: bool,
) -> DropMode {
    let mut mode = if offset < height * 0.3 {
        DropMode::Before
    } else {
        DropMode::After
    };
    if kind == TreeKind::Playlist && is_folder && offset >= height * 0.3 && offset <= height * 0.7 {
        mode = DropMode::Inside;
    }
    if kind == TreeKind::Playlist
        && mode == DropMode::After
        && offset >= height * 0.65
        && after_folder_as_root
    {
        mode = DropMode::AfterRoot;
    }
    mode
}

/// What a tree shows for a drop: a line at the depth the rows land on, and a frame around the folder they land in.
#[derive(Clone, Copy)]
pub(crate) struct TreeDropMarker {
    line_row: usize,
    line_depth: usize,
    below: bool,
    folder: Option<usize>,
}

/// `depths` holds the depth of each visible row, `target` is the row the drop refers to.
pub(crate) fn tree_drop_marker(depths: &[usize], target: usize, mode: DropMode) -> TreeDropMarker {
    let enclosing = |depth: usize| (0..=target).rev().find(|row| depths[*row] == depth);
    let line_depth = match mode {
        DropMode::Before | DropMode::After => depths[target],
        DropMode::Inside => depths[target] + 1,
        DropMode::AfterRoot => 0,
    };
    let line_row = match mode {
        DropMode::Before | DropMode::Inside => target,
        // The rows land below everything inside an open folder.
        DropMode::After | DropMode::AfterRoot => {
            let first = enclosing(line_depth).unwrap_or(target);
            let children = depths[first + 1..]
                .iter()
                .take_while(|depth| **depth > line_depth)
                .count();
            first + children
        }
    };
    TreeDropMarker {
        line_row,
        line_depth,
        below: mode != DropMode::Before,
        folder: line_depth.checked_sub(1).and_then(enclosing),
    }
}

/// The frame around a row that takes the dragged items in.
pub(crate) fn tree_drop_frame(cx: &App) -> AnyElement {
    div()
        .debug_selector(|| "tree-drop-folder".into())
        .absolute()
        .inset_0()
        .border_2()
        .border_color(cx.theme().colors.accent)
        .into_any_element()
}

impl TreeDropMarker {
    /// The marks over one row. `base` is where a line at the root starts, `step` the indentation of one level.
    pub(crate) fn render(
        self,
        row: usize,
        base: Pixels,
        step: Pixels,
        cx: &App,
    ) -> impl Iterator<Item = AnyElement> {
        let theme = *cx.theme();
        let frame = (self.folder == Some(row)).then(|| tree_drop_frame(cx));
        let line = (self.line_row == row).then(|| {
            div()
                .debug_selector(|| "tree-drop-line".into())
                .absolute()
                .left(base + step * self.line_depth as f32)
                .right_0()
                .h(theme.metrics.space_2xs)
                .bg(theme.colors.accent)
                .map(|line| {
                    if self.below {
                        line.bottom_0()
                    } else {
                        line.top_0()
                    }
                })
                .into_any_element()
        });
        frame.into_iter().chain(line)
    }
}

/// Whether the target row is the last row of a nested subtree, so the root can be reached from its bottom edge.
pub fn after_folder_as_root(playlists: &[Playlist], target: &str) -> bool {
    is_after_folder_as_root_drop(playlists, target)
}

/// `isAdjacentNoopDrop`; a missing row has index -1, as in TypeScript.
fn adjacent_noop(dragged: Option<usize>, target: Option<usize>, mode: DropMode) -> bool {
    let index = |position: Option<usize>| position.map_or(-1, |position| position as i64);
    let (dragged, target) = (index(dragged), index(target));
    (mode == DropMode::Before && dragged + 1 == target)
        || (mode == DropMode::After && dragged - 1 == target)
}

pub fn is_noop_library_drop(
    libraries: &[Library],
    dragged: &str,
    target: &str,
    mode: DropMode,
) -> bool {
    if dragged.is_empty() || dragged == target {
        return true;
    }
    adjacent_noop(
        libraries.iter().position(|library| library.id == dragged),
        libraries.iter().position(|library| library.id == target),
        mode,
    )
}

pub fn is_noop_playlist_drop(
    playlists: &[Playlist],
    dragged: &str,
    target: &str,
    mode: DropMode,
) -> bool {
    if dragged.is_empty() || dragged == target {
        return true;
    }
    let Some(dragged_playlist) = playlists.iter().find(|playlist| playlist.id == dragged) else {
        return true;
    };
    let target_playlist = playlists.iter().find(|playlist| playlist.id == target);
    match mode {
        DropMode::Inside => dragged_playlist.parent_id == target,
        DropMode::AfterRoot => {
            let root = root_ancestor_id(playlists, target);
            dragged_playlist.parent_id.is_empty()
                && last_visible_descendant_id(playlists, &root) == dragged
        }
        _ => {
            let Some(target_playlist) = target_playlist else {
                return false;
            };
            if dragged_playlist.parent_id != target_playlist.parent_id {
                return false;
            }
            let siblings: Vec<&Playlist> = playlists
                .iter()
                .filter(|playlist| {
                    parent_id(playlists, playlist) == target_playlist.parent_id.as_str()
                })
                .collect();
            adjacent_noop(
                siblings.iter().position(|playlist| playlist.id == dragged),
                siblings.iter().position(|playlist| playlist.id == target),
                mode,
            )
        }
    }
}

/// A reorder that leaves the order as it is, so the insertion line stays hidden.
pub fn is_entry_noop_drop(sources: &[usize], drop_index: usize) -> bool {
    let mut sorted: Vec<usize> = sources.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    !sorted.is_empty()
        && sorted.windows(2).all(|pair| pair[1] == pair[0] + 1)
        && drop_index == sorted[0]
}
