#![warn(clippy::pedantic)]
#![expect(clippy::missing_panics_doc, reason = "public API docs are written once the crate is complete")]

pub mod compile;
pub mod ids;
mod interner;
pub mod ir;
pub mod link;
mod store;

pub use graphene_compiler_interface::{content_hash, delta, description, preprocessor, registry, sink, types};
pub use store::{Snapshot, Store};
