#![warn(clippy::pedantic)]
#![expect(clippy::missing_errors_doc, reason = "public API docs are written once the crate is complete")]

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
pub use runtime::{ApplyError, DocumentHandle, Environment, GraphRuntime, HostValues, LocatedError, UpdateError};
