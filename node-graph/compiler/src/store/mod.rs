mod graph;
mod multimap;
mod network;
#[cfg(test)]
mod tests;
mod types;
mod values;

use crate::content_hash::ContentHash;
use crate::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, ScopeInjection, TypeDescription, ValueDescription};
use crate::ids::{ContextNameId, IdentifierId, Link, NetworkId, NetworkLocation, NodeId, ValueCell};
use crate::interner::Interner;
use crate::link::LinkedHashes;
use crate::sink::{GraphSink, SinkError};
use graph::{Graph, HashInputs};
use network::{CompileMetadata, Implementation, Input, Node, NodeAttributes};
use types::TypeInterner;
use values::Value;

#[derive(Default)]
pub struct Store {
	graph: Graph,
	identifiers: Interner<Box<str>, IdentifierId>,
	context_names: Interner<Box<str>, ContextNameId>,
	types: TypeInterner,
}

pub struct Snapshot<'store> {
	store: &'store Store,
}

impl Snapshot<'_> {
	#[must_use]
	pub fn root_hash(&self) -> ContentHash {
		self.network_hash(NetworkLocation::Root).expect("a snapshot always refreshes the root network")
	}

	#[must_use]
	pub fn network_hash(&self, location: NetworkLocation) -> Option<ContentHash> {
		self.store.graph.network(location).ok()?.hash
	}

	pub fn changed_values(&self) -> impl Iterator<Item = ValueCell> + '_ {
		self.store.graph.changed_values().iter().copied()
	}
}

impl Store {
	pub fn snapshot(&mut self, linked: &impl LinkedHashes) -> Snapshot<'_> {
		self.graph.refresh(&HashInputs {
			identifiers: &self.identifiers,
			context_names: &self.context_names,
			types: &self.types,
			linked,
		});
		Snapshot { store: self }
	}

	#[must_use]
	pub fn current_snapshot(&self) -> Option<Snapshot<'_>> {
		self.graph.is_refreshed().then_some(Snapshot { store: self })
	}

	pub fn links(&self) -> impl Iterator<Item = Link> + '_ {
		self.graph.links()
	}

	pub fn link_target_changed(&mut self, link: Link) {
		self.graph.link_target_changed(link);
	}

	pub fn take_changed_values(&mut self) -> impl Iterator<Item = ValueCell> + use<> {
		self.graph.take_changed_values().into_iter()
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
			InputDescription::Reflection(reflection) => Input::Reflection(reflection),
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

	fn set_input(&mut self, location: NetworkLocation, id: NodeId, index: usize, description: InputDescription) -> Result<(), SinkError> {
		let node = self.graph.node(location, id)?;
		let Some(&current) = node.inputs.get(index) else {
			return Err(SinkError::InputMissing { network: location, node: id, index });
		};
		let is_parameter = !node.compile_metadata.requires_constant_input(index);

		let input = match description {
			InputDescription::Value(value) => {
				let value = self.value_from(value);
				let current_type = match current {
					Input::Value(slot) => self.graph.value(slot).map(|current| current.ty),
					_ => None,
				};
				if is_parameter && current_type == Some(value.ty) {
					return self.graph.replace_parameter_value(location, id, index, value);
				}
				Input::Value(self.graph.insert_value(value))
			}
			description => self.input_from(description),
		};
		self.graph.edit_inputs(location, id, |inputs| inputs[index] = input)
	}

	fn set_inputs(&mut self, location: NetworkLocation, id: NodeId, descriptions: Vec<InputDescription>) -> Result<(), SinkError> {
		self.graph.node(location, id)?;

		let replacement: Vec<Input> = descriptions.into_iter().map(|description| self.input_from(description)).collect();
		self.graph.edit_inputs(location, id, |inputs| *inputs = replacement)
	}

	fn set_export(&mut self, location: NetworkLocation, index: usize, description: Option<InputDescription>) -> Result<(), SinkError> {
		let export_count = self.graph.network(location)?.exports.len();

		match description {
			Some(description) if index < export_count => {
				let export = self.input_from(description);
				self.graph.edit_exports(location, |exports| exports[index] = export)
			}
			Some(description) if index == export_count => {
				let export = self.input_from(description);
				self.graph.edit_exports(location, |exports| exports.push(export))
			}
			None if index < export_count => self.graph.edit_exports(location, |exports| {
				exports.remove(index);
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
