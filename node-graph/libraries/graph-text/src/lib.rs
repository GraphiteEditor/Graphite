//! Graph text, which defines a subgraph node in a Rust-like syntax that is parsed at runtime.
//!
//! Built-in graphs are written in `core_types::graph!` invocations, which register their text at startup.

mod layout;
mod resolve;
mod syntax;

use core_types::ProtoNodeIdentifier;
use core_types::registry::{GRAPH_SOURCES, GraphMetadata, GraphSource, NODE_METADATA, NodeMetadata};
use resolve::{Context, ResolveError};
use std::collections::HashMap;
use std::fmt;
use std::sync::LazyLock;
pub use syntax::SYNTAX_VERSION;

/// Every registered graph that resolves, in registration order. Resolved on first access, which must happen after
/// startup registration of the nodes and graphs completes. Each graph that fails is left out and its error logged.
pub static GRAPHS: LazyLock<Vec<GraphMetadata>> = LazyLock::new(|| {
	let sources = GRAPH_SOURCES.lock().map(|sources| sources.clone()).unwrap_or_default();
	let Ok(proto_nodes) = NODE_METADATA.lock() else {
		log::error!("The node metadata is poisoned, so no graph resolves");
		return Vec::new();
	};

	let (graphs, errors) = resolve_sources(&sources, &proto_nodes);
	for error in errors {
		log::error!("{error}");
	}
	graphs
});

/// The position of a registered graph's import, by the graph's identifier and the import's name.
pub fn import_index(graph: &str, import: &str) -> Option<usize> {
	GRAPHS.iter().find(|metadata| metadata.identifier == graph)?.imports.iter().position(|field| field.identifier == import)
}

/// An error in graph text, with the place it's written.
#[derive(Debug)]
pub struct GraphTextError {
	pub message: String,
	pub file: &'static str,
	pub line: u32,
	pub column: u32,
	/// The graph text from the error onward, which locates it within the text.
	pub excerpt: String,
}

impl fmt::Display for GraphTextError {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(formatter, "{}:{}:{}: {} (at `{}`)", self.file, self.line, self.column, self.message, self.excerpt)
	}
}

impl GraphTextError {
	fn new(source: &GraphSource, error: syn::Error) -> Vec<Self> {
		error
			.into_iter()
			.map(|error| {
				let start = error.span().start();
				let excerpt = source
					.text
					.lines()
					.nth(start.line.saturating_sub(1))
					.map(|line| line.chars().skip(start.column).take(40).collect::<String>())
					.unwrap_or_default();

				Self {
					message: error.to_string(),
					file: source.file,
					line: source.line,
					column: source.column,
					excerpt: excerpt.trim().to_string(),
				}
			})
			.collect()
	}
}

/// Parses and resolves graph sources. A graph using another one resolves once that one has, whatever the order.
pub fn resolve_sources(sources: &[GraphSource], proto_nodes: &HashMap<ProtoNodeIdentifier, NodeMetadata>) -> (Vec<GraphMetadata>, Vec<GraphTextError>) {
	let mut errors = Vec::new();

	let mut pending = Vec::new();
	for source in sources {
		match syn::parse_str::<syntax::Source>(source.text) {
			Ok(parsed) => pending.push((source, parsed, None)),
			Err(error) => errors.extend(GraphTextError::new(source, error)),
		}
	}

	let mut graphs = Vec::new();
	loop {
		let pending_count = pending.len();

		let mut still_pending = Vec::new();
		for (source, parsed, _) in pending {
			let context = Context { proto_nodes, graphs: &graphs };
			match resolve::resolve(&parsed, source.module_path, &context) {
				Ok(graph) => graphs.push(graph),
				Err(ResolveError::Invalid(error)) => errors.extend(GraphTextError::new(source, error)),
				Err(ResolveError::Unresolved(error)) => still_pending.push((source, parsed, Some(error))),
			}
		}
		pending = still_pending;

		if pending.is_empty() || pending.len() == pending_count {
			break;
		}
	}

	for (source, _, error) in pending {
		if let Some(error) = error {
			errors.extend(GraphTextError::new(source, error));
		}
	}

	(graphs, errors)
}

#[cfg(test)]
mod tests;
