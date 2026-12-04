#![warn(clippy::pedantic)]
// TODO: Write the public API docs, including the `# Errors` and `# Panics` sections, once the crate is complete
#![expect(clippy::missing_errors_doc, clippy::missing_panics_doc, reason = "public API docs are written once the crate is complete")]

pub mod compile;
pub mod content_hash;
pub mod delta;
pub mod description;
pub mod ids;
mod interner;
pub mod ir;
pub mod link;
pub mod sink;
mod store;

pub use store::{Changes, Snapshot, Store};
