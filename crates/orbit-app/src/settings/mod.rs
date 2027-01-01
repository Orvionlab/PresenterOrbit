//! The Settings window content of Phase 14: the panel navigation of `SettingsDialog.tsx` and one module per
//! panel. Every edit sends the same semantic host call as the React panel. Settings are written only here, in
//! the UI process; program output follows through the scene (`output::scene`) and never reads them.

use gpui::Global;

use crate::state::runtime::Runtime;

mod appearance;
mod audience_looks;
mod backup;
pub(crate) use audience_looks::complete as complete_audience_look;
mod audio;
mod audio_inputs;
pub(crate) use audio_inputs::new_capture_input as new_audio_input;
mod audio_inputs_view;
pub mod audio_logic;
pub mod audio_routing;
mod capture;
mod clear_groups;
mod collaboration;
mod composition;
pub(crate) mod drafts;
mod general;
mod groups;
pub(crate) use groups::{create_group, DEFAULT_COLOR as DEFAULT_GROUP_COLOR};
mod input_tab;
pub(crate) use input_tab::{audio_source_entries, audio_source_label, AudioSource};
mod inputs;
pub(crate) mod integrations;
mod mcp;
mod media_settings;
mod membership;
mod network_link;
mod patterns;
pub mod persist;
mod pro_presenter_import;
pub(crate) use pro_presenter_import::ImportReport;
mod remote;
pub(crate) mod routing_matrix;
pub(crate) mod rows;
mod screen_options;
mod search;
mod services;
mod shortcuts;
mod slide_labels;
pub mod sync;
mod timecode;
mod triggers;
mod ui;
pub(crate) use ui::path_for_display;
pub(crate) mod video;
pub(crate) mod video_extra;
mod video_layout;
mod video_preview;
pub(crate) mod video_targets;
mod view;

pub(crate) use slide_labels::{add_label, save_slide_labels, slide_labels, SlideLabel};
pub use view::SettingsView;

/// The state runtime of the main window, which the auxiliary windows share so that a saved setting reaches the
/// scene and every other window without a second source of truth.
#[derive(Clone)]
pub struct SharedRuntime(pub Runtime);

impl Global for SharedRuntime {}

/// `settingsPanels` of `SettingsDialog.tsx`, in its order: the ids a window request may name.
pub const PANELS: [(&str, &str, &str); 19] = [
    ("general", "settings", "settings.nav.general"),
    ("appearance", "settings", "settings.nav.appearance"),
    ("import", "folder", "settings.nav.import"),
    ("backup", "folder", "settings.nav.backup"),
    ("sync", "folder", "settings.nav.sync"),
    ("collaboration", "arrows-exchange", "collab.title"),
    ("groups", "arrows-exchange", "settings.nav.groups"),
    ("slideLabels", "clipboard-text", "settings.nav.slideLabels"),
    ("keys", "arrows-move-vertical", "settings.nav.keys"),
    ("video", "video", "settings.nav.video"),
    (
        "capture",
        "building-broadcast-tower",
        "settings.nav.capture",
    ),
    ("audio", "music", "settings.nav.audio"),
    ("inputs", "music", "settings.nav.inputs"),
    ("timecode", "timeline", "automation.timecode.title"),
    ("media", "video", "settings.nav.media"),
    ("remote", "settings", "settings.nav.remote"),
    (
        "integrations",
        "arrows-exchange",
        "settings.nav.integrations",
    ),
    ("mcp", "settings", "settings.remote.mcp.title"),
    ("updates", "settings", "settings.nav.updates"),
];

pub(crate) const PRIVACY_URL: &str = "https://orvionlab.com/legal/presenter-orbit/privacy/";
const TERMS_URL: &str = "https://orvionlab.com/legal/presenter-orbit/terms/";

/// Requests for specific Video sections.
pub const PATTERNS_PANEL: &str = "video/patterns";
pub const LOOKS_PANEL: &str = "video/looks";
pub const CLEAR_GROUPS_PANEL: &str = "groups/clear";
pub const TRIGGERS_PANEL: &str = "remote/triggers";
pub const VIDEO_INPUTS_PANEL: &str = "inputs/video";
pub const CHECK_UPDATES_PANEL: &str = "updates/check";

/// `getInitialPanel`: an unknown or missing panel opens General.
pub fn initial_panel(requested: &str) -> &'static str {
    PANELS
        .iter()
        .find(|(id, _, _)| *id == requested)
        .map_or(PANELS[0].0, |(id, _, _)| *id)
}
