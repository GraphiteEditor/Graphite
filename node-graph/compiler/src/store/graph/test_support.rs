use super::{Graph, HashContext};
use crate::content_hash::ContentHash;
use crate::ids::{HashTarget, NetworkLocation};

#[derive(Clone, Copy)]
pub(crate) enum RehashOrder {
	Forward,
	Backward,
}

impl Graph {
	pub(crate) fn rehash_everything(&mut self, order: RehashOrder, context: &HashContext) {
		let mut targets = Vec::new();
		for location in self.network_locations() {
			let network = self.network_mut(location).expect("every listed network exists");
			network.hash = None;

			for target in sorted_node_targets(location, network.nodes.keys().copied().collect()) {
				if let HashTarget::Node(_, id) = target
					&& let Some(node) = network.nodes.get_mut(&id)
				{
					node.cone_hash = None;
				}
				targets.push(target);
			}
			targets.push(HashTarget::Network(location));
		}

		if let RehashOrder::Backward = order {
			targets.reverse();
		}
		self.dirty = targets;
		self.refresh(context);
	}

	pub(crate) fn all_hashes(&self) -> Vec<(HashTarget, Option<ContentHash>)> {
		let mut hashes = Vec::new();
		for location in self.network_locations() {
			let network = self.network(location).expect("every listed network exists");

			for target in sorted_node_targets(location, network.nodes.keys().copied().collect()) {
				if let HashTarget::Node(_, id) = target {
					hashes.push((target, network.nodes[&id].cone_hash));
				}
			}
			hashes.push((HashTarget::Network(location), network.hash));
		}
		hashes
	}

	fn network_locations(&self) -> Vec<NetworkLocation> {
		let mut definitions: Vec<_> = self.definitions.keys().copied().collect();
		definitions.sort_unstable_by_key(|id| id.0);
		std::iter::once(NetworkLocation::Root).chain(definitions.into_iter().map(NetworkLocation::Definition)).collect()
	}
}

fn sorted_node_targets(location: NetworkLocation, mut node_ids: Vec<crate::ids::NodeId>) -> Vec<HashTarget> {
	node_ids.sort_unstable_by_key(|id| id.0);
	node_ids.into_iter().map(|id| HashTarget::Node(location, id)).collect()
}
