//! Imports `graph-craft` document networks and the node registry into the compiler's terms.
//!
//! Coordinate changes to this crate with `@TrueDoctor` before opening a PR.
//! The compiler runs on every graph edit, so benchmark changes as described in `node-graph/compiler/README.md`.

#![warn(clippy::pedantic)]

mod delta;
mod import;
mod inputs;
mod metadata;
mod nodes;
mod nullification;
mod overlay;
mod preprocessing;
mod registry;
mod types;

pub use delta::ImportedDocument;
pub use import::{import_document, lifted_network};
pub use inputs::{value_injection, value_input};
pub use nullification::{context_features, reflected_source_id};
pub use overlay::{LayerWriter, Overlay, network_location};
pub use preprocessing::add_registry_rules;
pub use registry::registry_description;
pub use types::{RuntimeTypes, type_handle};
