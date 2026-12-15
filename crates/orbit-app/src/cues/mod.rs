pub(crate) mod actions;
mod controls;
pub(crate) mod flow;
pub(crate) mod model;
mod view;

pub use actions::take_editor_slide;
pub use controls::layer_rail;
pub(crate) use view::{
    cue_footer, edit_slides, group_choices, label_choices, parse_hex_color, selection_frame,
    shortcut_badge, timer_badge, ArrangementBar, ArrangementSurface, Manager, ManagerSurface,
    SlideShortcut,
};
pub use view::{CueView, EditSlide, Forms, ImportPlaceholder, SlideMenuRequest};
