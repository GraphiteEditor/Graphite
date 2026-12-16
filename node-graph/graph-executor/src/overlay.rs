use graph_craft::document::{NodeId, NodeInput, NodeNetwork};
use interpreted_executor::layer_paths::write_layer_paths;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocumentOverlay {
	pub layers: Vec<Vec<NodeId>>,
	pub previews: Vec<(Vec<NodeId>, NodeInput)>,
}

impl DocumentOverlay {
	pub fn prepare(&self, network: &mut NodeNetwork) {
		self.apply_previews(network);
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
}
