//! Documents views: the library and Decisions (center view), the document
//! reader (the library's full view and the workspace's docked
//! `DocumentPane`), the version diff, and their small widgets. State lives
//! in `documents_state`; reads and writes go through `backend::documents`.

pub mod decisions;
pub mod diff;
mod figures;
mod filters;
pub mod html_preview;
pub mod library;
pub(crate) mod links;
pub mod model;
pub mod pane;
pub mod refs;
mod review;
mod selection;
pub(crate) mod thumbnail;
pub mod widgets;
mod wording;

pub(crate) use selection::settled as selection_settled;
