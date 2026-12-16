//! The types at the compiler's boundary: graph descriptions, deltas, sinks, types and registry descriptions.
//!
//! `graphene-compiler` re-exports all of them.
//!
//! Coordinate changes to this crate with `@TrueDoctor` before opening a PR.
//! The compiler runs on every graph edit, so benchmark changes as described in `node-graph/compiler/README.md`.

#![warn(clippy::pedantic)]

pub mod content_hash;
pub mod delta;
pub mod description;
pub mod ids;
pub mod preprocessor;
pub mod registry;
pub mod sink;
pub mod types;
