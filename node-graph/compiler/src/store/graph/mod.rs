use super::multimap::MultiMap;
use super::network::{Implementation, Injection, Input, Network, Node, NodeAttributes, connect, disconnect, role_in, value_slots};
use super::value_log::ValueLog;
use super::values::{Value, ValueArena};
use crate::content_hash::ContentHash;
use crate::ids::{Generation, HashTarget, IdentifierId, Link, NetworkId, NetworkLocation, NodeId, ValueCell, ValueRole, ValueSlot};
use crate::link::LinkedNetwork;
use crate::sink::SinkError;
use rustc_hash::FxHashMap;

mod refresh;
#[cfg(test)]
mod test_support;

pub(crate) use refresh::HashContext;
#[cfg(test)]
pub(crate) use test_support::RehashOrder;

#[derive(Default)]
pub(crate) struct Graph {
	root: Network,
	definitions: FxHashMap<NetworkId, Network>,
	implementers: MultiMap<NetworkId, (NetworkLocation, NodeId)>,
	linkers: MultiMap<Link, (NetworkLocation, NodeId)>,
	observed_targets: FxHashMap<Link, Option<LinkedNetwork>>,
	values: ValueArena,
	dirty: Vec<HashTarget>,
	generation: Generation,
	injections_changed_at: Generation,
	value_log: ValueLog,
}

impl Graph {
	pub(crate) fn network(&self, location: NetworkLocation) -> Result<&Network, SinkError> {
		match location {
			NetworkLocation::Root => Ok(&self.root),
			NetworkLocation::Definition(id) => self.definitions.get(&id).ok_or(SinkError::NetworkMissing(location)),
		}
	}

	pub(crate) fn node(&self, location: NetworkLocation, id: NodeId) -> Result<&Node, SinkError> {
		self.network(location)?.nodes.get(&id).ok_or(SinkError::NodeMissing { network: location, node: id })
	}

	pub(crate) fn node_count(&self) -> usize {
		self.root.nodes.len() + self.definitions.values().map(|network| network.nodes.len()).sum::<usize>()
	}

	pub(crate) fn input_role(&self, node: &Node, index: u32) -> ValueRole {
		let constant_imports = match node.implementation {
			Implementation::Network(network) => self.definitions.get(&network).map_or(0, |definition| definition.constant_imports),
			Implementation::ProtoNode(_) | Implementation::Linked { .. } => 0,
		};
		role_in(node.compile_metadata.constant_inputs | constant_imports, index)
	}

	pub(crate) fn contains_network(&self, id: NetworkId) -> bool {
		self.definitions.contains_key(&id)
	}

	pub(crate) fn value(&self, slot: ValueSlot) -> Option<&Value> {
		self.values.get(slot)
	}

	pub(crate) fn insert_value(&mut self, value: Value) -> ValueSlot {
		self.values.insert(value)
	}

	pub(crate) fn generation(&self) -> Generation {
		self.generation
	}

	pub(crate) fn injections_changed_at(&self) -> Generation {
		self.injections_changed_at
	}

	pub(crate) fn rehashed_at(&self, target: HashTarget) -> Option<Generation> {
		match target {
			HashTarget::Node(location, id) => self.node(location, id).ok().map(|node| node.rehashed_at),
			HashTarget::Network(location) => self.network(location).ok().map(|network| network.rehashed_at),
		}
	}

	pub(crate) fn value_log(&self) -> &ValueLog {
		&self.value_log
	}

	pub(crate) fn is_refreshed(&self) -> bool {
		self.dirty.is_empty() && self.root.hash.is_some()
	}

	pub(crate) fn links(&self) -> impl Iterator<Item = Link> + '_ {
		self.linkers.keys().copied()
	}

	fn observe_link_targets(&mut self, context: &HashContext) {
		let linkers = &self.linkers;
		self.observed_targets.retain(|link, _| linkers.contains_key(link));

		let changed_links: Vec<(Link, Option<LinkedNetwork>)> = self
			.linkers
			.keys()
			.map(|&link| (link, context.linked.linked_network(link)))
			.filter(|(link, target)| self.observed_targets.get(link) != Some(target))
			.collect();

		for (link, target) in changed_links {
			self.observed_targets.insert(link, target);
			let linking_nodes = self.linkers.get(&link).iter().map(|&(location, node)| HashTarget::Node(location, node)).collect();
			self.propagate(linking_nodes);
		}
	}

	pub(crate) fn add_network(&mut self, id: NetworkId) -> Result<(), SinkError> {
		if self.definitions.contains_key(&id) {
			return Err(SinkError::NetworkExists(id));
		}

		self.definitions.insert(id, Network::default());
		self.dirty.push(HashTarget::Network(NetworkLocation::Definition(id)));
		Ok(())
	}

	pub(crate) fn set_paths_collapsed(&mut self, id: NetworkId, collapsed: bool) -> Result<(), SinkError> {
		let location = NetworkLocation::Definition(id);
		let network = self.network_mut(location)?;
		if network.collapses_paths != collapsed {
			network.collapses_paths = collapsed;
			self.dirty.push(HashTarget::Network(location));
		}
		Ok(())
	}

	pub(crate) fn remove_network(&mut self, id: NetworkId) -> Result<(), SinkError> {
		if self.implementers.contains_key(&id) {
			return Err(SinkError::NetworkInUse(id));
		}

		let removed = self.definitions.remove(&id).ok_or(SinkError::NetworkMissing(NetworkLocation::Definition(id)))?;

		for (&node_id, node) in &removed.nodes {
			self.unregister_implementation(NetworkLocation::Definition(id), node_id, node.implementation);
			self.release_values(value_slots(&node.inputs));
		}
		self.release_values(value_slots(&removed.exports));
		self.release_values(removed.injected_values());
		Ok(())
	}

	pub(crate) fn insert_node(&mut self, location: NetworkLocation, id: NodeId, node: Node) -> Result<(), SinkError> {
		let previous_inputs = match self.network(location)?.nodes.get(&id) {
			Some(previous) => previous.inputs.clone(),
			None => Vec::new(),
		};
		self.record_changed_values(&previous_inputs, &node.inputs, input_cell(location, id));

		let implementation = node.implementation;
		let network = self.network_mut(location)?;
		connect(&mut network.consumers, id, &node.inputs);

		if let Some(previous) = network.nodes.insert(id, node) {
			disconnect(&mut network.consumers, id, &previous.inputs);

			self.unregister_implementation(location, id, previous.implementation);
			self.release_values(value_slots(&previous.inputs));
		}

		self.register_implementation(location, id, implementation);
		self.node_changed(location, id);
		Ok(())
	}

	pub(crate) fn remove_node(&mut self, location: NetworkLocation, id: NodeId) -> Result<(), SinkError> {
		let network = self.network_mut(location)?;
		let removed = network.nodes.remove(&id).ok_or(SinkError::NodeMissing { network: location, node: id })?;
		disconnect(&mut network.consumers, id, &removed.inputs);
		if network.injects(id) {
			self.injections_changed_at = self.generation.next();
		}

		self.unregister_implementation(location, id, removed.implementation);
		self.release_values(value_slots(&removed.inputs));
		self.node_changed(location, id);
		Ok(())
	}

	pub(crate) fn edit_inputs(&mut self, location: NetworkLocation, id: NodeId, edit: impl FnOnce(&mut Vec<Input>)) -> Result<(), SinkError> {
		let Network { nodes, consumers, .. } = self.network_mut(location)?;
		let node = nodes.get_mut(&id).ok_or(SinkError::NodeMissing { network: location, node: id })?;

		let previous = node.inputs.clone();
		edit(&mut node.inputs);
		disconnect(consumers, id, &previous);
		connect(consumers, id, &node.inputs);
		let current = node.inputs.clone();

		self.record_changed_values(&previous, &current, input_cell(location, id));
		self.release_values(dropped_value_slots(&previous, &current));
		self.node_changed(location, id);
		Ok(())
	}

	pub(crate) fn set_value_input(&mut self, location: NetworkLocation, id: NodeId, index: u32, value: Value) -> Result<(), SinkError> {
		let position = index as usize;
		let node = self.node(location, id)?;
		let Some(&current) = node.inputs.get(position) else {
			return Err(SinkError::InputMissing { network: location, node: id, index });
		};

		let is_parameter = self.input_role(node, index) == ValueRole::Parameter;
		let current_value = match current {
			Input::Value(slot) => self.values.get(slot).map(|current_value| (slot, current_value.ty, current_value.hash)),
			_ => None,
		};

		match current_value {
			Some((_, ty, hash)) if is_parameter && ty == value.ty && hash == value.hash => Ok(()),
			Some((slot, ty, _)) if is_parameter && ty == value.ty => {
				self.values.replace(slot, value);
				self.record_changed_value(ValueCell::Input { network: location, node: id, index });
				Ok(())
			}
			_ => {
				let input = Input::Value(self.values.insert(value));
				self.edit_inputs(location, id, |inputs| inputs[position] = input)
			}
		}
	}

	pub(crate) fn edit_attributes(&mut self, location: NetworkLocation, id: NodeId, edit: impl FnOnce(&mut NodeAttributes)) -> Result<(), SinkError> {
		let node = self.network_mut(location)?.nodes.get_mut(&id).ok_or(SinkError::NodeMissing { network: location, node: id })?;
		edit(&mut node.attributes);

		self.node_changed(location, id);
		Ok(())
	}

	pub(crate) fn edit_exports(&mut self, location: NetworkLocation, edit: impl FnOnce(&mut Vec<Input>)) -> Result<(), SinkError> {
		let exports = &mut self.network_mut(location)?.exports;

		let previous = exports.clone();
		edit(exports);
		let current = exports.clone();

		self.record_changed_values(&previous, &current, |index| ValueCell::Export { network: location, index });
		self.release_values(dropped_value_slots(&previous, &current));
		self.propagate(vec![HashTarget::Network(location)]);
		Ok(())
	}

	pub(crate) fn set_scope_injection(&mut self, location: NetworkLocation, key: IdentifierId, injection: Option<Injection>) -> Result<(), SinkError> {
		let scope_injections = &mut self.network_mut(location)?.scope_injections;
		let previous = match injection {
			Some(injection) => scope_injections.insert(key, injection),
			None => scope_injections.remove(&key),
		};
		if let Some(Injection::Value(slot)) = previous {
			self.values.remove(slot);
		}
		self.injections_changed_at = self.generation.next();

		self.propagate(vec![HashTarget::Network(location)]);
		Ok(())
	}

	fn network_mut(&mut self, location: NetworkLocation) -> Result<&mut Network, SinkError> {
		match location {
			NetworkLocation::Root => Ok(&mut self.root),
			NetworkLocation::Definition(id) => self.definitions.get_mut(&id).ok_or(SinkError::NetworkMissing(location)),
		}
	}

	fn record_changed_values(&mut self, previous: &[Input], current: &[Input], cell: impl Fn(u32) -> ValueCell) {
		for (index, &after) in (0..).zip(current) {
			let Input::Value(after) = after else { continue };

			let unchanged = matches!(previous.get(index as usize), Some(&Input::Value(before)) if self.value_hash(before) == self.value_hash(after));
			if !unchanged {
				self.record_changed_value(cell(index));
			}
		}
	}

	fn record_changed_value(&mut self, cell: ValueCell) {
		self.value_log.record(self.generation.next(), cell);
	}

	fn value_hash(&self, slot: ValueSlot) -> Option<ContentHash> {
		self.values.get(slot).map(|value| value.hash)
	}

	fn release_values(&mut self, slots: impl IntoIterator<Item = ValueSlot>) {
		for slot in slots {
			self.values.remove(slot);
		}
	}

	fn register_implementation(&mut self, location: NetworkLocation, id: NodeId, implementation: Implementation) {
		match implementation {
			Implementation::Network(network) => self.implementers.insert(network, (location, id)),
			Implementation::Linked { link, .. } => self.linkers.insert(link, (location, id)),
			Implementation::ProtoNode(_) => {}
		}
	}

	fn unregister_implementation(&mut self, location: NetworkLocation, id: NodeId, implementation: Implementation) {
		match implementation {
			Implementation::Network(network) => self.implementers.remove(&network, &(location, id)),
			Implementation::Linked { link, .. } => self.linkers.remove(&link, &(location, id)),
			Implementation::ProtoNode(_) => {}
		}
	}

	fn node_changed(&mut self, location: NetworkLocation, id: NodeId) {
		self.dirty.push(HashTarget::Node(location, id));

		let mut pending = vec![HashTarget::Network(location)];
		if let Ok(network) = self.network_mut(location) {
			if let Some(node) = network.nodes.get_mut(&id) {
				node.cone_hash = None;
			}
			pending.extend(network.consumers.get(&id).iter().map(|&consumer| HashTarget::Node(location, consumer)));
		}
		self.propagate(pending);
	}

	fn propagate(&mut self, mut pending: Vec<HashTarget>) {
		while let Some(dirty) = pending.pop() {
			match dirty {
				HashTarget::Node(location, id) => {
					let Ok(network) = self.network_mut(location) else { continue };
					let Some(node) = network.nodes.get_mut(&id) else { continue };
					if node.cone_hash.take().is_none() {
						continue;
					}

					pending.extend(network.consumers.get(&id).iter().map(|&consumer| HashTarget::Node(location, consumer)));
					pending.push(HashTarget::Network(location));
					self.dirty.push(dirty);
				}
				HashTarget::Network(location) => {
					let Ok(network) = self.network_mut(location) else { continue };
					if network.hash.take().is_none() {
						continue;
					}
					self.dirty.push(dirty);

					if let NetworkLocation::Definition(id) = location {
						pending.extend(self.implementers.get(&id).iter().map(|&(location, node)| HashTarget::Node(location, node)));
					}
				}
			}
		}
	}
}

fn input_cell(network: NetworkLocation, node: NodeId) -> impl Fn(u32) -> ValueCell {
	move |index| ValueCell::Input { network, node, index }
}

fn dropped_value_slots(previous: &[Input], current: &[Input]) -> Vec<ValueSlot> {
	value_slots(previous).filter(|&slot| !value_slots(current).any(|kept| kept == slot)).collect()
}
