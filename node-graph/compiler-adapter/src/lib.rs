#![warn(clippy::pedantic)]
#![expect(clippy::missing_errors_doc, reason = "public API docs are written once the crate is complete")]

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
pub use import::{import_document, import_environment, lifted_network};
pub use inputs::{value_injection, value_input};
pub use nullification::{context_features, reflected_source_id};
pub use overlay::{LayerWriter, Overlay, network_location};
pub use preprocessing::add_registry_rules;
pub use registry::registry_description;
pub use types::{RuntimeTypes, type_handle};
