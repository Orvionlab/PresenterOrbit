//! Shared canvas, object inspector and editing history for slides, themes, props, masks and stage layouts.
//! Document adapters own loading and persistence; the interaction surface stays the same.

mod builds;
pub(crate) mod catalog;
mod collaboration;
mod content_document;
mod document;
mod document_inspector;
mod documents_ui;
pub(crate) mod editing;
mod geometry;
mod guides;
mod inspector;
pub(crate) use inspector::slide_shortcut_key;
mod nodes;
mod notes;
mod object_fields;
mod presets;
mod prop_inspector;
mod raster;
mod rich_panel;
mod saves;
mod scrollbars;
mod sidebar;
mod stage_tools;
mod surface;
mod toolbar;
mod view;
pub use content_document::DocumentKind;
pub(crate) use geometry::slide_size;
pub use view::{CanvasEvent, SlideCanvas};
