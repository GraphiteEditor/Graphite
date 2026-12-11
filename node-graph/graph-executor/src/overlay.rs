use graph_craft::document::{NodeId, NodeInput, NodeNetwork};
use graphene_compiler::ids::NodeId as CompilerNodeId;
use graphene_compiler_adapter::{LayerWriter, Overlay, network_location};
use graphene_std::NodeParameter;
use graphene_std::graphic::{extend, write_layer_path};
use interpreted_executor::layer_paths::{LayerPathTypes, WriterPlacement, write_layer_paths, writer_placement};
use rustc_hash::FxHashMap;

/// What the editor shows of a document beyond the document itself, which compiling the document applies.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocumentOverlay {
	/// The path of every layer, whose content gets the layer's path written onto it.
	pub layers: Vec<Vec<NodeId>>,
	/// The node each network at a path previews in place of its first export.
	pub previews: Vec<(Vec<NodeId>, NodeInput)>,
}

impl DocumentOverlay {
	/// Changes `network` into what compiling it with this overlay compiles, for executors that compile whole networks.
	pub fn prepare(&self, network: &mut NodeNetwork) {
		for (network_path, preview) in &self.previews {
			let Some(export) = network.nested_network_mut(network_path).and_then(|nested| nested.exports.first_mut()) else {
				continue;
			};
			*export = preview.clone();
		}

		write_layer_paths(network, &self.layers);
	}

	/// The compiler's overlay of `network`, which wraps the node each layer path writer goes around. O(layers * depth)
	#[must_use]
	pub fn compiler_overlay(&self, network: &NodeNetwork) -> Overlay {
		let mut types = LayerPathTypes::default();
		let mut writers = FxHashMap::default();

		for layer_path in &self.layers {
			let Some((&layer, parent_path)) = layer_path.split_last() else { continue };
			let Some(placement) = writer_placement(layer_path, network, &mut types) else { continue };

			let (holder_path, node, writer) = match placement {
				WriterPlacement::Output => {
					let outputs = output_count(network, parent_path, layer);
					(parent_path.to_vec(), layer, LayerWriter { input: None, levels_up: 0, outputs })
				}
				// The wrapped Extend node is the layer itself, or one level below it in the layer's own network
				WriterPlacement::Added { network_path, extend } => {
					let inside_layer = network_path.len() == layer_path.len();
					let levels_up = i64::from(inside_layer);
					let input = u32::try_from(extend::NewInput::INDEX).ok();
					(network_path, extend, LayerWriter { input, levels_up, outputs: 1 })
				}
			};

			let Some(location) = network_location(network, &holder_path) else { continue };
			writers.insert((location, CompilerNodeId(node.0)), writer);
		}

		let previews = self.previews.iter().filter_map(|(path, preview)| Some((network_location(network, path)?, preview.clone()))).collect();
		Overlay {
			writer: write_layer_path::IDENTIFIER.as_str().to_string(),
			writers,
			previews,
		}
	}
}

/// How many outputs the node `node` in the network at `network_path` has.
fn output_count(network: &NodeNetwork, network_path: &[NodeId], node: NodeId) -> u32 {
	let implementation = network.nested_network(network_path).and_then(|holder| holder.nodes.get(&node)).map(|node| &node.implementation);
	let exports = implementation
		.and_then(|implementation| network.implementation_network(implementation))
		.map_or(1, |implemented| implemented.exports.len());
	u32::try_from(exports).unwrap_or(1)
}
