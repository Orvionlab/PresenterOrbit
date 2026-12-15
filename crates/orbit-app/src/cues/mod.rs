pub(crate) mod actions;
mod controls;
pub(crate) mod flow;
pub(crate) mod model;
mod view;

pub use actions::take_editor_slide;
pub use controls::layer_rail;
pub(crate) use view::{
    cue_footer, edit_slides, parse_hex_color, quick_edit, selection_frame, shortcut_badge,
    slide_menus, timer_badge, ArrangementBar, ArrangementSurface, Manager, ManagerSurface,
    SlideShortcut,
};
pub use view::{CueView, EditSlide, Forms, ImportPlaceholder, SlideMenuRequest};
