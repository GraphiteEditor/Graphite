use crate::inputs::input_description;
use crate::metadata::compile_metadata_description;
use crate::types::type_description;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeNetwork};
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{ImplementationDescription, NodeDescription};
use graphene_compiler::ids::{NetworkId, NetworkLocation, NodeId};
use graphene_compiler::sink::{GraphSink, SinkError};

pub(crate) fn add_network_contents(sink: &mut impl GraphSink, location: NetworkLocation, network: &NodeNetwork) -> Result<(), SinkError> {
	for (&id, node) in &network.nodes {
		let id = NodeId(id.0);
		let implementation = implementation(sink, location, id, &node.implementation)?;
		sink.add_node(location, id, node_description(node, implementation))?;
	}

	for (index, export) in network.exports.iter().enumerate() {
		sink.set_export(location, index, Some(input_description(export)))?;
	}
	Ok(())
}

pub(crate) fn implementation(sink: &mut impl GraphSink, location: NetworkLocation, id: NodeId, implementation: &DocumentNodeImplementation) -> Result<ImplementationDescription, SinkError> {
	Ok(match implementation {
		DocumentNodeImplementation::ProtoNode(identifier) => ImplementationDescription::ProtoNode(identifier.as_str().to_string()),
		DocumentNodeImplementation::Definition(network) => ImplementationDescription::Network(NetworkId(network.0)),
		DocumentNodeImplementation::Network(inline) => ImplementationDescription::Network(lift_inline_network(sink, location, id, inline)?),
	})
}

pub(crate) fn node_description(node: &DocumentNode, implementation: ImplementationDescription) -> NodeDescription {
	NodeDescription {
		implementation,
		inputs: node.inputs.iter().map(input_description).collect(),
		call_argument: type_description(&node.call_argument),
		visible: node.visible,
		compile_metadata: compile_metadata_description(node.compile_metadata.as_ref()),
	}
}

fn lift_inline_network(sink: &mut impl GraphSink, location: NetworkLocation, id: NodeId, network: &NodeNetwork) -> Result<NetworkId, SinkError> {
	let lifted = NetworkId(ContentHash::of(&("Inline network", location, id)).0[0]);
	sink.add_network(lifted)?;
	add_network_contents(sink, NetworkLocation::Definition(lifted), network)?;
	Ok(lifted)
}
