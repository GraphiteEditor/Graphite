mod graph;
mod interner;
mod multimap;
mod network;
#[cfg(test)]
mod tests;
mod types;
mod values;

use crate::content_hash::ContentHash;
use crate::description::{ImplementationDescription, InputDescription, NodeDescription, ScopeInjection, TypeDescription};
use crate::ids::{IdentifierId, NetworkId, NetworkLocation, NodeId};
use crate::sink::{GraphSink, SinkError};
use graph::{Graph, InternedHashes};
use interner::Interner;
use network::{Implementation, Input, Node, NodeAttributes};
use types::TypeInterner;
use values::Value;

#[derive(Default)]
pub struct Store {
	graph: Graph,
	identifiers: Interner<Box<str>, IdentifierId>,
	types: TypeInterner,
}

pub struct Snapshot<'store> {
	store: &'store Store,
}

impl Store {
	pub fn snapshot(&mut self) -> Snapshot<'_> {
		self.graph.refresh(&InternedHashes {
			identifiers: &self.identifiers,
			types: &self.types,
		});
		Snapshot { store: self }
	}

	fn intern_identifier(&mut self, name: String) -> IdentifierId {
		let content_hash = ContentHash::of(&name);
		self.identifiers.intern(name.into(), content_hash)
	}

	fn input_from(&mut self, description: InputDescription) -> Input {
		match description {
			InputDescription::Node { node, output } => Input::Node { node, output },
			InputDescription::Value(value) => Input::Value(self.graph.insert_value(Value {
				ty: self.types.intern(value.ty),
				hash: value.hash,
				payload: value.payload,
			})),
			InputDescription::Import { index } => Input::Import { index },
			InputDescription::Scope(key) => Input::Scope(self.intern_identifier(key)),
			InputDescription::Reflection(reflection) => Input::Reflection(reflection),
		}
	}

	fn node_from(&mut self, description: NodeDescription) -> Node {
		let implementation = match description.implementation {
			ImplementationDescription::ProtoNode(identifier) => Implementation::ProtoNode(self.intern_identifier(identifier)),
			ImplementationDescription::Network(id) => Implementation::Network(id),
		};

		Node {
			implementation,
			inputs: description.inputs.into_iter().map(|input| self.input_from(input)).collect(),
			attributes: NodeAttributes {
				call_argument: self.types.intern(description.call_argument),
				visible: description.visible,
			},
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
		if index >= self.graph.node(location, id)?.inputs.len() {
			return Err(SinkError::InputMissing { network: location, node: id, index });
		}

		let input = self.input_from(description);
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
