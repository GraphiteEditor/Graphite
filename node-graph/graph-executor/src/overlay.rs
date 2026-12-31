use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::{NodeId, NodeInput, NodeNetwork};
use graphene_compiler::ids::{NetworkLocation, NodeId as CompilerNodeId};
use graphene_compiler_adapter::{LayerWriter, Overlay, network_location};
use graphene_std::NodeParameter;
use graphene_std::graphic::{extend, write_layer_path};
use interpreted_executor::layer_paths::{LayerPathTypes, WriterPlacement, write_layer_paths, writer_placement};
use rustc_hash::FxHashMap;
use std::borrow::Cow;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocumentOverlay {
	pub layers: Vec<Vec<NodeId>>,
	pub previews: Vec<(Vec<NodeId>, NodeInput)>,
	/// Inputs that nodes of the document network are evaluated with in place of their own.
	pub replaced_inputs: Vec<(NodeId, usize, NodeInput)>,
	pub resources: ResourceTable,
}

impl DocumentOverlay {
	pub fn prepare(&self, network: &mut NodeNetwork) {
		self.apply_previews(network);
		for (node_id, index, replacement) in &self.replaced_inputs {
			if let Some(input) = network.nodes.get_mut(node_id).and_then(|node| node.inputs.get_mut(*index)) {
				*input = replacement.clone();
			}
		}
		write_layer_paths(network, &self.layers);
	}

	pub fn apply_previews(&self, network: &mut NodeNetwork) {
		for (network_path, preview) in &self.previews {
			let Some(export) = network.nested_network_mut(network_path).and_then(|nested| nested.exports.first_mut()) else {
				continue;
			};
			*export = preview.clone();
		}
	}

	#[must_use]
	pub fn compiler_overlay(&self, network: &NodeNetwork) -> Overlay {
		let mut types = LayerPathTypes::default();
		let mut writers = FxHashMap::default();
		let previewed = if self.previews.is_empty() {
			Cow::Borrowed(network)
		} else {
			let mut previewed = network.clone();
			self.apply_previews(&mut previewed);
			Cow::Owned(previewed)
		};

		for layer_path in &self.layers {
			let Some((&layer, parent_path)) = layer_path.split_last() else { continue };
			let Some(placement) = writer_placement(layer_path, &previewed, &mut types) else { continue };

			let (holder_path, node, writer) = match placement {
				WriterPlacement::Output => {
					let outputs = output_count(network, parent_path, layer);
					(parent_path.to_vec(), layer, LayerWriter { input: None, levels_up: 0, outputs })
				}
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
		let replaced_inputs = self
			.replaced_inputs
			.iter()
			.filter_map(|(node, index, input)| Some(((NetworkLocation::Root, CompilerNodeId(node.0), u32::try_from(*index).ok()?), input.clone())))
			.collect();
		Overlay {
			writer: write_layer_path::IDENTIFIER.as_str().to_string(),
			writers,
			previews,
			replaced_inputs,
			resources: self.resources.clone(),
		}
	}
}

fn output_count(network: &NodeNetwork, network_path: &[NodeId], node: NodeId) -> u32 {
	let implementation = network.nested_network(network_path).and_then(|holder| holder.nodes.get(&node)).map(|node| &node.implementation);
	let exports = implementation
		.and_then(|implementation| network.implementation_network(implementation))
		.map_or(1, |implemented| implemented.exports.len());
	u32::try_from(exports).unwrap_or(1)
}
