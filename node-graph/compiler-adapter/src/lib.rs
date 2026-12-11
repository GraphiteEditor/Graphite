#![warn(clippy::pedantic)]
// TODO: Write the public API docs, including the `# Errors` sections, once the crate is complete
#![expect(clippy::missing_errors_doc, reason = "public API docs are written once the crate is complete")]

mod annotation;
mod delta;
mod expansion;
mod import;
mod inputs;
mod metadata;
mod nodes;
mod nullification;
mod overlay;
mod padding;
mod registry;
mod types;

pub use annotation::{Annotating, NodeAnnotation, RegistryAnnotation};
pub use delta::ImportedDocument;
pub use expansion::{Expanding, Expansion, NodeExpansion, RegistryExpansion};
pub use import::{ImportRules, import_document, import_environment, lifted_network};
pub use inputs::{value_injection, value_input};
pub use nullification::{context_features, reflected_source_id};
pub use overlay::{LayerWriter, Overlay, network_location};
pub use padding::{InputPadding, PadInputs, RegistryInputPadding};
pub use registry::registry_description;
pub use types::{RuntimeTypes, type_handle};
