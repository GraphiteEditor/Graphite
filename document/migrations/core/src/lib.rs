//! Authoring surface for `.gsd` document migrations.
//!
//! Two tiers: a [`FormatMigration`] steps a document's serialized payloads from one format version
//! to the next, and a [`NodeMigration`] (feature `typed`) steps one proto-node declaration to its
//! successor on the typed `Registry`. The `migration-runner` crate applies both. Design rationale
//! lives in `node-graph/rfcs/document-format-migrations.md`.

#[cfg(feature = "typed")]
mod compiler;
#[cfg(feature = "typed")]
mod connector;
#[cfg(feature = "typed")]
mod declaration;
mod error;
mod format;
#[cfg(feature = "typed")]
mod migration;
mod payload;
mod registry;
#[cfg(feature = "typed")]
mod value;
#[cfg(feature = "typed")]
mod view;

#[cfg(feature = "typed")]
pub use compiler::{Compiler, MigrationHost, ValueType};
#[cfg(feature = "typed")]
pub use connector::{InputConnector, NewNode, OutputConnector};
#[cfg(feature = "typed")]
pub use declaration::{Declaration, DeclarationKind, DeclarationResolver};
#[cfg(feature = "typed")]
pub use document_graph_storage::{Implementation, NodeInput, Position, attr};
pub use error::MigrationError;
pub use format::{DocumentPayloads, FormatMigration, HistoryPolicy, Upgrade};
#[cfg(feature = "typed")]
pub use migration::{NodeMigration, Rename};
pub use migration_macros::format_migration;
#[cfg(feature = "typed")]
pub use migration_macros::{migration, rename};
pub use payload::{Payload, PayloadCodec};
pub use registry::{register_format_migration, registered_format_migrations};
#[cfg(feature = "typed")]
pub use registry::{register_migration, registered_migrations};
#[cfg(feature = "typed")]
pub use value::{encode, literal, literal_of};
#[cfg(feature = "typed")]
pub use view::{AddedNode, AnchorContext, AttributeWrite, Attributes, CHAIN_WIDTH, Downstream, Edits, FEEDER_ROW_HEIGHT, Graph, Inputs, InputsEdit, Node, Region, Target, Upstream, View, implements};

// For the registration `#[migration]`, `rename!`, and `format_migration!` generate
#[doc(hidden)]
pub use ctor;
