//! The state runtime: slice entities, persistence lanes, and the persistence flow.

pub mod lane;
pub mod revisions;
pub mod runtime;
pub(crate) mod selection;

pub mod slices;

pub mod text_files;
pub mod view_state;
pub mod workspace;
