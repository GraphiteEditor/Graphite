use crate::inputs::input_description;
use crate::nodes::node_description;
use crate::types::type_handle;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeNetwork};
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{ImplementationDescription, PathReporting, ScopeInjection};
use graphene_compiler::ids::{NetworkId, NetworkLocation, NodeId, ValueRole};
use graphene_compiler::preprocessor::Preprocessor;
use graphene_compiler::sink::{GraphSink, SinkError};

/// Imports `document` and its network definitions into `sink`, rewritten by `preprocessor`.
///
/// # Errors
/// The [`SinkError`] of the first sink call that fails, such as [`SinkError::NetworkExists`] if a network ID in `document` is already defined in `sink`.
pub fn import_document(sink: &mut (impl GraphSink + ?Sized), preprocessor: &Preprocessor, document: &NodeNetwork) -> Result<(), SinkError> {
	preprocessor.apply(sink, |sink| Importer::new(sink).import(document))
}

pub(crate) struct Importer<'a, Sink: ?Sized> {
	pub(crate) sink: &'a mut Sink,
}

impl<'a, Sink: GraphSink + ?Sized> Importer<'a, Sink> {
	pub(crate) fn new(sink: &'a mut Sink) -> Self {
		Self { sink }
	}

	pub(crate) fn import(mut self, document: &NodeNetwork) -> Result<(), SinkError> {
		for &id in document.definitions.keys() {
			self.sink.add_network(NetworkId(id.0), PathReporting::Own)?;
		}

		for (&id, definition) in &document.definitions {
			self.add_network_contents(NetworkLocation::Definition(NetworkId(id.0)), definition)?;
		}

		self.add_network_contents(NetworkLocation::Root, document)
	}

	pub(crate) fn add_network_contents(&mut self, location: NetworkLocation, network: &NodeNetwork) -> Result<(), SinkError> {
		for (&id, node) in &network.nodes {
			let implementation = self.implementation(location, NodeId(id.0), node)?;
			self.sink.add_node(location, NodeId(id.0), node_description(node, implementation))?;
		}

		for (index, export) in (0..).zip(&network.exports) {
			self.sink.set_export(location, index, Some(input_description(export, ValueRole::Parameter)))?;
		}

		for (key, (node, ty)) in &network.scope_injections {
			let injection = ScopeInjection::Node {
				node: NodeId(node.0),
				ty: type_handle(ty),
			};
			self.sink.set_scope_injection(location, key.clone(), Some(injection))?;
		}
		Ok(())
	}

	pub(crate) fn implementation(&mut self, location: NetworkLocation, id: NodeId, node: &DocumentNode) -> Result<ImplementationDescription, SinkError> {
		Ok(match &node.implementation {
			DocumentNodeImplementation::ProtoNode(identifier) => ImplementationDescription::ProtoNode(identifier.as_str().to_string()),
			DocumentNodeImplementation::Definition(network) => ImplementationDescription::Network(NetworkId(network.0)),
			DocumentNodeImplementation::Network(inline) => ImplementationDescription::Network(self.lift_inline_network(location, id, inline)?),
		})
	}

	fn lift_inline_network(&mut self, location: NetworkLocation, id: NodeId, network: &NodeNetwork) -> Result<NetworkId, SinkError> {
		let lifted = lifted_network(location, id);
		self.sink.add_network(lifted, PathReporting::Own)?;
		self.add_network_contents(NetworkLocation::Definition(lifted), network)?;
		Ok(lifted)
	}
}

#[must_use]
pub fn lifted_network(location: NetworkLocation, id: NodeId) -> NetworkId {
	NetworkId(ContentHash::of(&("Inline network", location, id)).0[0])
}
