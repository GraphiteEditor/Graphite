mod graph;
mod multimap;
mod network;
#[cfg(test)]
mod tests;
mod types;
mod value_log;
mod values;

use crate::content_hash::ContentHash;
use crate::description::{CompileMetadataDescription, ConstantDescription, ImplementationDescription, InputDescription, NodeDescription, ScopeInjection, TypeDescription, ValueDescription};
use crate::ids::{ContextNameId, Generation, HashTarget, IdentifierId, Link, NameId, NetworkId, NetworkLocation, NodeId, StoreId, TypeId, ValueCell, ValueSlot};
use crate::interner::Interner;
use crate::link::LinkedTargets;
use crate::sink::{GraphSink, SinkError};
use graph::{Graph, HashContext};
use network::{CompileMetadata, NodeAttributes};
use rustc_hash::FxHashMap;
use types::TypeInterner;

pub(crate) use network::{Implementation, Input, Network, Node, upstream_nodes};
pub(crate) use types::Type;
use values::Constant;

pub(crate) use values::Value;

pub struct Store {
	id: StoreId,
	graph: Graph,
	identifiers: Interner<Box<str>, IdentifierId>,
	context_names: Interner<Box<str>, ContextNameId>,
	types: TypeInterner,
}

impl Default for Store {
	fn default() -> Self {
		Self {
			id: StoreId::unique(),
			graph: Graph::default(),
			identifiers: Interner::default(),
			context_names: Interner::default(),
			types: TypeInterner::default(),
		}
	}
}

#[derive(Clone, Copy)]
pub struct Snapshot<'store> {
	store: &'store Store,
}

impl<'store> Snapshot<'store> {
	#[must_use]
	pub fn root_hash(&self) -> ContentHash {
		self.network_hash(NetworkLocation::Root).expect("a snapshot always refreshes the root network")
	}

	#[must_use]
	pub fn network_hash(&self, location: NetworkLocation) -> Option<ContentHash> {
		self.store.graph.network(location).ok()?.hash
	}

	#[must_use]
	pub fn generation(&self) -> Generation {
		self.store.graph.generation()
	}

	#[must_use]
	pub fn rehashed_since(&self, target: HashTarget, seen: Generation) -> bool {
		self.store.graph.rehashed_at(target).is_none_or(|rehashed_at| rehashed_at > seen)
	}

	#[must_use]
	pub fn values_changed_since(&self, seen: Generation) -> Option<impl Iterator<Item = ValueCell> + '_> {
		self.store.graph.value_log().since(seen)
	}

	#[must_use]
	pub fn free_scope_key_names(&self, location: NetworkLocation) -> Vec<String> {
		self.free_scope_keys(location).iter().map(|&key| self.identifier(key).to_string()).collect()
	}

	pub(crate) fn node_count(self) -> usize {
		self.store.graph.node_count()
	}

	pub(crate) fn store_id(self) -> StoreId {
		self.store.id
	}

	pub(crate) fn network(self, location: NetworkLocation) -> Option<&'store Network> {
		self.store.graph.network(location).ok()
	}

	pub(crate) fn node(self, location: NetworkLocation, id: NodeId) -> Option<&'store Node> {
		self.store.graph.node(location, id).ok()
	}

	pub(crate) fn scope_injection(self, location: NetworkLocation, key: IdentifierId) -> Option<NodeId> {
		self.network(location)?.scope_injections.get(&key).map(|&(node, _)| node)
	}

	pub(crate) fn free_scope_keys(self, location: NetworkLocation) -> &'store [IdentifierId] {
		self.network(location).map_or(&[], |network| network.free_scope_keys.as_slice())
	}

	pub(crate) fn find_identifier(self, name: &str) -> Option<IdentifierId> {
		self.store.identifiers.find(&Box::from(name))
	}

	pub(crate) fn injected_nodes_read_by(self, location: NetworkLocation, node: &Node) -> Vec<NodeId> {
		let Some(network) = self.network(location) else { return Vec::new() };
		self.store.graph.scope_bindings(network, node).into_iter().map(|(_, injected, _)| injected).collect()
	}

	pub(crate) fn value(self, slot: ValueSlot) -> Option<&'store Value> {
		self.store.graph.value(slot)
	}

	pub(crate) fn ty(self, id: TypeId) -> Type {
		self.store.types.get(id)
	}

	pub(crate) fn type_name(self, id: NameId) -> &'store str {
		self.store.types.name(id)
	}

	pub(crate) fn identifier(self, id: IdentifierId) -> &'store str {
		self.store.identifiers.get(id)
	}
}

impl Store {
	pub fn snapshot(&mut self, linked: &impl LinkedTargets) -> Snapshot<'_> {
		let linked_scope_keys = self.intern_linked_scope_keys(linked);
		self.graph.refresh(&HashContext {
			identifiers: &self.identifiers,
			context_names: &self.context_names,
			types: &self.types,
			linked,
			linked_scope_keys: &linked_scope_keys,
		});
		Snapshot { store: self }
	}

	pub(crate) fn intern_linked_scope_keys(&mut self, linked: &impl LinkedTargets) -> FxHashMap<Link, Vec<IdentifierId>> {
		let links: Vec<Link> = self.graph.links().collect();
		links
			.into_iter()
			.map(|link| {
				let mut keys: Vec<IdentifierId> = linked.free_scope_keys(link).iter().map(|key| self.intern_identifier(key.clone())).collect();
				keys.sort_unstable_by_key(|key| key.0);
				(link, keys)
			})
			.collect()
	}

	#[must_use]
	pub fn current_snapshot(&self) -> Option<Snapshot<'_>> {
		self.graph.is_refreshed().then_some(Snapshot { store: self })
	}

	pub fn links(&self) -> impl Iterator<Item = Link> + '_ {
		self.graph.links()
	}

	fn intern_identifier(&mut self, name: String) -> IdentifierId {
		self.identifiers.intern(name.into(), ContentHash::of)
	}

	fn intern_context_names(&mut self, names: Vec<String>) -> Box<[ContextNameId]> {
		names.into_iter().map(|name| self.context_names.intern(name.into(), ContentHash::of)).collect()
	}

	fn compile_metadata_from(&mut self, description: CompileMetadataDescription) -> CompileMetadata {
		CompileMetadata {
			reads: self.intern_context_names(description.reads),
			binds: self.intern_context_names(description.binds),
			forbidden_reads: self.intern_context_names(description.forbidden_reads),
			forwards_input: description.forwards_input,
			constant_inputs: description.constant_inputs,
		}
	}

	fn value_from(&mut self, description: ValueDescription) -> Value {
		Value {
			ty: self.types.intern(description.ty),
			hash: description.hash,
			payload: description.payload,
			constant: description.constant.map(|constant| match constant {
				ConstantDescription::Integer(integer) => Constant::Integer(integer),
				ConstantDescription::Text(text) => Constant::Text(text.into()),
			}),
		}
	}

	fn input_from(&mut self, description: InputDescription) -> Input {
		match description {
			InputDescription::Node { node, output } => Input::Node { node, output },
			InputDescription::Value(value) => {
				let value = self.value_from(value);
				Input::Value(self.graph.insert_value(value))
			}
			InputDescription::Import { index } => Input::Import { index },
			InputDescription::Scope(key) => Input::Scope(self.intern_identifier(key)),
			InputDescription::Reflection { reflection, ty } => Input::Reflection {
				reflection,
				ty: self.types.intern(ty),
			},
		}
	}

	fn node_from(&mut self, description: NodeDescription) -> Node {
		let implementation = match description.implementation {
			ImplementationDescription::ProtoNode(identifier) => Implementation::ProtoNode(self.intern_identifier(identifier)),
			ImplementationDescription::Network(id) => Implementation::Network(id),
			ImplementationDescription::Linked(link) => Implementation::Linked(link),
		};

		Node {
			implementation,
			inputs: description.inputs.into_iter().map(|input| self.input_from(input)).collect(),
			attributes: NodeAttributes {
				call_argument: self.types.intern(description.call_argument),
				visible: description.visible,
			},
			compile_metadata: self.compile_metadata_from(description.compile_metadata),
			cone_hash: None,
			rehashed_at: Generation::default(),
		}
	}

	fn check_implementation(&self, description: &NodeDescription) -> Result<(), SinkError> {
		if let ImplementationDescription::Network(id) = description.implementation
			&& !self.graph.contains_network(id)
		{
			return Err(SinkError::ImplementationMissing(id));
		}
		Ok(())
	}
}

impl GraphSink for Store {
	fn add_network(&mut self, id: NetworkId) -> Result<(), SinkError> {
		self.graph.add_network(id)
	}

	fn remove_network(&mut self, id: NetworkId) -> Result<(), SinkError> {
		self.graph.remove_network(id)
	}

	fn add_node(&mut self, location: NetworkLocation, id: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		self.check_implementation(&description)?;
		if self.graph.network(location)?.nodes.contains_key(&id) {
			return Err(SinkError::NodeExists { network: location, node: id });
		}

		let node = self.node_from(description);
		self.graph.insert_node(location, id, node)
	}

	fn replace_node(&mut self, location: NetworkLocation, id: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		self.check_implementation(&description)?;
		self.graph.node(location, id)?;

		let node = self.node_from(description);
		self.graph.insert_node(location, id, node)
	}

	fn remove_node(&mut self, location: NetworkLocation, id: NodeId) -> Result<(), SinkError> {
		self.graph.remove_node(location, id)
	}

	fn set_input(&mut self, location: NetworkLocation, id: NodeId, index: u32, description: InputDescription) -> Result<(), SinkError> {
		let position = index as usize;
		if position >= self.graph.node(location, id)?.inputs.len() {
			return Err(SinkError::InputMissing { network: location, node: id, index });
		}

		if let InputDescription::Value(value) = description {
			let value = self.value_from(value);
			return self.graph.set_value_input(location, id, index, value);
		}

		let input = self.input_from(description);
		self.graph.edit_inputs(location, id, |inputs| inputs[position] = input)
	}

	fn set_inputs(&mut self, location: NetworkLocation, id: NodeId, descriptions: Vec<InputDescription>) -> Result<(), SinkError> {
		self.graph.node(location, id)?;

		let replacement: Vec<Input> = descriptions.into_iter().map(|description| self.input_from(description)).collect();
		self.graph.edit_inputs(location, id, |inputs| *inputs = replacement)
	}

	fn set_export(&mut self, location: NetworkLocation, index: u32, description: Option<InputDescription>) -> Result<(), SinkError> {
		let position = index as usize;
		let export_count = self.graph.network(location)?.exports.len();

		match description {
			Some(description) if position < export_count => {
				let export = self.input_from(description);
				self.graph.edit_exports(location, |exports| exports[position] = export)
			}
			Some(description) if position == export_count => {
				let export = self.input_from(description);
				self.graph.edit_exports(location, |exports| exports.push(export))
			}
			None if position < export_count => self.graph.edit_exports(location, |exports| {
				exports.remove(position);
			}),
			_ => Err(SinkError::ExportMissing { network: location, index }),
		}
	}

	fn set_scope_injection(&mut self, location: NetworkLocation, key: String, injection: Option<ScopeInjection>) -> Result<(), SinkError> {
		self.graph.network(location)?;

		let key = self.intern_identifier(key);
		let injection = injection.map(|injection| (injection.node, self.types.intern(injection.ty)));
		self.graph.set_scope_injection(location, key, injection)
	}

	fn set_visibility(&mut self, location: NetworkLocation, id: NodeId, visible: bool) -> Result<(), SinkError> {
		self.graph.edit_attributes(location, id, |attributes| attributes.visible = visible)
	}

	fn set_call_argument(&mut self, location: NetworkLocation, id: NodeId, call_argument: TypeDescription) -> Result<(), SinkError> {
		self.graph.node(location, id)?;

		let call_argument = self.types.intern(call_argument);
		self.graph.edit_attributes(location, id, |attributes| attributes.call_argument = call_argument)
	}
}
