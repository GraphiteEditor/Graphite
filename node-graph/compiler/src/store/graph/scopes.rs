use super::Graph;
use crate::ids::{HashTarget, IdentifierId, NetworkLocation, NodeId, TypeId};
use crate::store::network::{Implementation, Network, Node, scope_keys};
use rustc_hash::FxHashSet;

#[derive(Default)]
struct ChildrenFirst {
	stale: FxHashSet<NetworkLocation>,
	entered: FxHashSet<NetworkLocation>,
	finished: FxHashSet<NetworkLocation>,
	order: Vec<NetworkLocation>,
	cyclic: bool,
}

impl Graph {
	pub(crate) fn scope_bindings(&self, network: &Network, node: &Node) -> Vec<(IdentifierId, NodeId, TypeId)> {
		if network.scope_injections.is_empty() {
			return Vec::new();
		}

		let mut bindings: Vec<_> = self
			.scope_keys_read_by(node)
			.filter_map(|key| network.scope_injections.get(&key).map(|&(injected, ty)| (key, injected, ty)))
			.collect();
		bindings.sort_unstable_by_key(|&(key, ..)| key.0);
		bindings.dedup();
		bindings
	}

	pub(crate) fn injected_nodes_read_by<'a>(&'a self, network: &'a Network, node: &'a Node) -> impl Iterator<Item = NodeId> + 'a {
		let has_injections = !network.scope_injections.is_empty();
		has_injections
			.then(|| self.scope_keys_read_by(node).filter_map(|key| network.scope_injections.get(&key).map(|&(injected, _)| injected)))
			.into_iter()
			.flatten()
	}

	pub(super) fn readers_of_injected(&self, location: NetworkLocation, node: NodeId) -> Vec<HashTarget> {
		let Ok(network) = self.network(location) else { return Vec::new() };
		let keys: Vec<IdentifierId> = network.scope_injections.iter().filter(|&(_, &(injected, _))| injected == node).map(|(&key, _)| key).collect();
		if keys.is_empty() {
			return Vec::new();
		}
		self.readers_of(location, network, &keys)
	}

	pub(super) fn readers_of_key(&self, location: NetworkLocation, key: IdentifierId) -> Vec<HashTarget> {
		let Ok(network) = self.network(location) else { return Vec::new() };
		self.readers_of(location, network, &[key])
	}

	pub(super) fn refresh_free_scope_keys(&mut self) {
		let stale = self.networks_with_stale_hashes();
		if stale.is_empty() {
			return;
		}

		let mut traversal = ChildrenFirst {
			stale: stale.iter().copied().collect(),
			..ChildrenFirst::default()
		};
		for &location in &stale {
			self.order_children_first(location, &mut traversal);
		}

		for &location in &traversal.order {
			if let Ok(network) = self.network_mut(location) {
				network.free_scope_keys.clear();
			}
		}
		loop {
			let mut changed = false;
			for &location in &traversal.order {
				changed |= self.recompute_free_scope_keys(location);
			}
			if !traversal.cyclic || !changed {
				break;
			}
		}
	}

	fn scope_keys_read_by<'a>(&'a self, node: &'a Node) -> impl Iterator<Item = IdentifierId> + 'a {
		let inherited = match node.implementation {
			Implementation::Network(definition) => self.network(NetworkLocation::Definition(definition)).map_or(&[][..], |network| network.free_scope_keys.as_slice()),
			Implementation::Linked(link) => self.linked_free_scope_keys(link),
			Implementation::ProtoNode(_) => &[],
		};
		scope_keys(&node.inputs).chain(inherited.iter().copied())
	}

	fn readers_of(&self, location: NetworkLocation, network: &Network, keys: &[IdentifierId]) -> Vec<HashTarget> {
		network
			.nodes
			.iter()
			.filter(|(_, node)| self.scope_keys_read_by(node).any(|key| keys.contains(&key)))
			.map(|(&id, _)| HashTarget::Node(location, id))
			.collect()
	}

	fn networks_with_stale_hashes(&self) -> Vec<NetworkLocation> {
		let mut definitions: Vec<_> = self.definitions.iter().filter(|(_, network)| network.hash.is_none()).map(|(&id, _)| id).collect();
		definitions.sort_unstable_by_key(|id| id.0);

		let root = self.root.hash.is_none().then_some(NetworkLocation::Root);
		root.into_iter().chain(definitions.into_iter().map(NetworkLocation::Definition)).collect()
	}

	fn order_children_first(&self, location: NetworkLocation, traversal: &mut ChildrenFirst) {
		if !traversal.entered.insert(location) {
			traversal.cyclic |= !traversal.finished.contains(&location);
			return;
		}

		if let Ok(network) = self.network(location) {
			for node in network.nodes.values() {
				if let Implementation::Network(definition) = node.implementation
					&& traversal.stale.contains(&NetworkLocation::Definition(definition))
				{
					self.order_children_first(NetworkLocation::Definition(definition), traversal);
				}
			}
		}

		traversal.finished.insert(location);
		traversal.order.push(location);
	}

	fn recompute_free_scope_keys(&mut self, location: NetworkLocation) -> bool {
		let Ok(network) = self.network(location) else { return false };
		let mut keys: Vec<IdentifierId> = network
			.nodes
			.values()
			.flat_map(|node| self.scope_keys_read_by(node))
			.filter(|key| !network.scope_injections.contains_key(key))
			.collect();
		keys.sort_unstable_by_key(|key| key.0);
		keys.dedup();

		let Ok(network) = self.network_mut(location) else { return false };
		let changed = network.free_scope_keys != keys;
		network.free_scope_keys = keys;
		changed
	}
}
