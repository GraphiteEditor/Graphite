use crate::annotation::{Annotating, RegistryAnnotation};
use crate::expansion::{Expanding, RegistryExpansion};
use crate::inputs::input_description;
use crate::nodes::node_description;
use crate::padding::{PadInputs, RegistryInputPadding};
use crate::types::type_handle;
use core_types::registry::NodeMetadata;
use core_types::{NodeIOTypes, ProtoNodeIdentifier};
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeId as DocumentNodeId, NodeNetwork};
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{ImplementationDescription, ScopeInjection};
use graphene_compiler::ids::{Link, NetworkId, NetworkLocation, NodeId, ValueRole};
use graphene_compiler::sink::{GraphSink, SinkError};

/// The registry's rules that bring graph changes in line with the nodes it implements, applied as sink middleware.
pub struct ImportRules {
	pub padding: RegistryInputPadding,
	pub expansion: RegistryExpansion,
	pub annotation: RegistryAnnotation,
}

impl ImportRules {
	pub fn new<'a>(
		signatures: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeIOTypes)> + Clone,
		metadata: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeMetadata)> + Clone,
	) -> Self {
		Self {
			padding: RegistryInputPadding::new(signatures.clone(), metadata.clone()),
			expansion: RegistryExpansion::new(signatures, metadata.clone()),
			annotation: RegistryAnnotation::new(metadata),
		}
	}

	/// Runs `edit` on `sink` wrapped in every rule, in the order padding, expansion, annotation.
	pub fn apply<Output>(&self, sink: &mut (impl GraphSink + ?Sized), edit: impl FnOnce(&mut dyn GraphSink) -> Output) -> Output {
		let mut annotating = Annotating::new(sink, &self.annotation);
		let mut expanding = Expanding::new(&mut annotating, &self.expansion);
		edit(&mut PadInputs::new(&mut expanding, &self.padding))
	}
}

pub fn import_document(sink: &mut (impl GraphSink + ?Sized), rules: &ImportRules, document: &NodeNetwork) -> Result<(), SinkError> {
	rules.apply(sink, |sink| Importer::new(sink).import(document))
}

pub fn import_environment(sink: &mut (impl GraphSink + ?Sized), rules: &ImportRules, environment: &NodeNetwork, document_node: &[DocumentNodeId], document: Link) -> Result<(), SinkError> {
	rules.apply(sink, |sink| {
		Importer {
			sink,
			path: Vec::new(),
			linked_node: Some(LinkedNode { path: document_node, link: document }),
		}
		.import(environment)
	})
}

struct LinkedNode<'a> {
	path: &'a [DocumentNodeId],
	link: Link,
}

pub(crate) struct Importer<'a, Sink: ?Sized> {
	pub(crate) sink: &'a mut Sink,
	path: Vec<DocumentNodeId>,
	linked_node: Option<LinkedNode<'a>>,
}

impl<'a, Sink: GraphSink + ?Sized> Importer<'a, Sink> {
	pub(crate) fn new(sink: &'a mut Sink) -> Self {
		Self {
			sink,
			path: Vec::new(),
			linked_node: None,
		}
	}

	pub(crate) fn import(mut self, document: &NodeNetwork) -> Result<(), SinkError> {
		for &id in document.definitions.keys() {
			self.sink.add_network(NetworkId(id.0))?;
		}

		let linked_node = self.linked_node.take();
		for (&id, definition) in &document.definitions {
			self.add_network_contents(NetworkLocation::Definition(NetworkId(id.0)), definition)?;
		}
		self.linked_node = linked_node;

		self.add_network_contents(NetworkLocation::Root, document)
	}

	pub(crate) fn add_network_contents(&mut self, location: NetworkLocation, network: &NodeNetwork) -> Result<(), SinkError> {
		for (&id, node) in &network.nodes {
			self.path.push(id);
			let implementation = self.implementation(location, NodeId(id.0), node);
			self.path.pop();

			self.sink.add_node(location, NodeId(id.0), node_description(node, implementation?))?;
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
		if let Some(linked_node) = &self.linked_node
			&& linked_node.path == self.path
		{
			return Ok(ImplementationDescription::Linked {
				link: linked_node.link,
				transparent: true,
			});
		}

		Ok(match &node.implementation {
			DocumentNodeImplementation::ProtoNode(identifier) => ImplementationDescription::ProtoNode(identifier.as_str().to_string()),
			DocumentNodeImplementation::Definition(network) => ImplementationDescription::Network(NetworkId(network.0)),
			DocumentNodeImplementation::Network(inline) => ImplementationDescription::Network(self.lift_inline_network(location, id, inline)?),
		})
	}

	fn lift_inline_network(&mut self, location: NetworkLocation, id: NodeId, network: &NodeNetwork) -> Result<NetworkId, SinkError> {
		let lifted = lifted_network(location, id);
		self.sink.add_network(lifted)?;
		self.add_network_contents(NetworkLocation::Definition(lifted), network)?;
		Ok(lifted)
	}
}

/// The ID an inline network held by the node `id` at `location` is lifted to, the same at every import.
#[must_use]
pub fn lifted_network(location: NetworkLocation, id: NodeId) -> NetworkId {
	NetworkId(ContentHash::of(&("Inline network", location, id)).0[0])
}
