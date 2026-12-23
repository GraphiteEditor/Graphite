//! Builds compiled graphs into node instances and evaluates them.
//!
//! [`GraphRuntime`] is the entry point: it holds open documents, recompiles them after edits and keeps built nodes whose content didn't change.
//!
//! Coordinate changes to this crate with `@TrueDoctor` before opening a PR.
//! The compiler runs on every graph edit, so benchmark changes as described in `node-graph/compiler/README.md`.

#![warn(clippy::pedantic)]

mod built_node_pool;
mod environment;
mod errors;
mod executor;
mod registry;
mod runtime;

pub use built_node_pool::{BuildKey, BuiltNodePool};
pub use environment::add_render_environment;
pub use errors::{BuildError, ExecutionError};
pub use executor::Executor;
pub use registry::{RuntimeRegistry, registry_preprocessor};
pub use runtime::{ApplyError, DocumentHandle, GraphRuntime, HostValues, LocatedError, UpdateError, Wrapping};
