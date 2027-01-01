//! How the main window was left per workspace: open tabs, scroll positions, and list views.

use std::collections::BTreeMap;

use gpui::{point, px, ScrollHandle};
use serde::{Deserialize, Serialize};

pub type NamedScroll = (&'static str, ScrollHandle);

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewState {
    pub transport_tab: String,
    pub utility_tab: String,
    pub media_visible: bool,
    /// Vertical offsets by list name.
    pub scroll: BTreeMap<String, f32>,
    pub slides: SlidesView,
    pub media: MediaView,
    pub props: PropsView,
    pub macro_collection: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct SlidesView {
    pub mode: String,
    pub size: f32,
    /// The first visible row and the distance scrolled into it.
    pub row: usize,
    pub offset: f32,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaView {
    pub library: String,
    pub audio_library: String,
    pub soundboard: Option<SoundboardView>,
    pub grid: bool,
    pub size: f32,
    pub sidebar_collapsed: bool,
    pub audio_collapsed: bool,
    pub motion: Option<MotionDraft>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundboardView {
    pub catalog: orbit_host::soundboard::Catalog,
    pub destination: Option<String>,
    pub query: Option<String>,
}

/// The motion background that was last open in the editor, saved or not.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct MotionDraft {
    pub id: Option<String>,
    pub title: String,
    /// Parsed when the editor opens, so an invalid design does not make the other views unreadable.
    pub design: serde_json::Value,
    pub live: bool,
    pub preset: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct PropsView {
    pub collection: String,
    pub grid: bool,
    pub size: f32,
}

pub fn offsets(lists: &[NamedScroll]) -> BTreeMap<String, f32> {
    lists
        .iter()
        .map(|(name, handle)| (name.to_string(), f32::from(handle.offset().y)))
        .collect()
}

/// Layout clamps an offset that no longer fits the list.
pub fn restore_offsets(lists: &[NamedScroll], saved: &BTreeMap<String, f32>) {
    for (name, handle) in lists {
        if let Some(y) = saved.get(*name) {
            handle.set_offset(point(px(0.), px(*y)));
        }
    }
}
