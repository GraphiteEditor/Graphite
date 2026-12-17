//! The graph compiler: turns document graphs into typed IR that an executor builds and runs.
//!
//! Documents are written into a [`Store`] through [`sink::GraphSink`], which hashes every network by content.
//! [`compile::compile`] lowers a [`Snapshot`] into IR, selects node implementations, inserts type conversions and analyzes context use.
//! A [`compile::CompileCache`] keeps the work for unchanged content, so a compile after an edit only touches what the edit reached.
//!
//! The pipeline from editor to output is: `graphene-compiler-adapter` imports `graph-craft` networks into a store,
//! this crate compiles them, and `graphene-compiler-executor` builds and evaluates the result.
//!
//! Coordinate changes to this crate with `@TrueDoctor` before opening a PR.
//! The compiler runs on every graph edit, so benchmark changes as described in `node-graph/compiler/README.md`.

#![warn(clippy::pedantic)]

pub mod compile;
pub mod ids;
mod interner;
pub mod ir;
pub mod link;
mod store;

pub use graphene_compiler_interface::{content_hash, delta, description, preprocessor, registry, sink, types};
pub use store::{Snapshot, Store};
