mod interner;
mod network;
#[cfg(test)]
mod tests;
mod types;
mod values;

use crate::description::{ImplementationDescription, InputDescription, NodeDescription, TypeDescription};
use crate::ids::{IdentifierId, NetworkId, NetworkLocation, NodeId};
use crate::sink::{GraphSink, SinkError};
use interner::Interner;
use network::{Implementation, Input, Network, Node};
use rustc_hash::FxHashMap;
use types::TypeInterner;
use values::{Value, ValueArena};

#[derive(Default)]
pub struct Store {
	root: Network,
	definitions: FxHashMap<NetworkId, Network>,
	identifiers: Interner<Box<str>, IdentifierId>,
	types: TypeInterner,
	values: ValueArena,
}

impl Store {
	fn input_from(&mut self, description: InputDescription) -> Input {
		match description {
			InputDescription::Node { node, output } => Input::Node { node, output },
			InputDescription::Value(value) => Input::Value(self.values.insert(Value {
				ty: self.types.intern(value.ty),
				hash: value.hash,
				payload: value.payload,
			})),
			InputDescription::Import { index } => Input::Import { index },
			InputDescription::Scope(key) => Input::Scope(self.identifiers.intern(key.into())),
			InputDescription::Reflection(reflection) => Input::Reflection(reflection),
		}
	}

	fn node_from(&mut self, description: NodeDescription) -> Node {
		let implementation = match description.implementation {
			ImplementationDescription::ProtoNode(identifier) => Implementation::ProtoNode(self.identifiers.intern(identifier.into())),
			ImplementationDescription::Network(id) => Implementation::Network(id),
		};

		Node {
			implementation,
			inputs: description.inputs.into_iter().map(|input| self.input_from(input)).collect(),
			call_argument: self.types.intern(description.call_argument),
			visible: description.visible,
		}
	}

	fn release_values(&mut self, inputs: &[Input]) {
		for input in inputs {
			if let Input::Value(slot) = *input {
				self.values.remove(slot);
			}
		}
	}

	fn network(&self, location: NetworkLocation) -> Result<&Network, SinkError> {
		match location {
			NetworkLocation::Root => Ok(&self.root),
			NetworkLocation::Definition(id) => self.definitions.get(&id).ok_or(SinkError::NetworkMissing(location)),
		}
	}

	fn network_mut(&mut self, location: NetworkLocation) -> Result<&mut Network, SinkError> {
		match location {
			NetworkLocation::Root => Ok(&mut self.root),
			NetworkLocation::Definition(id) => self.definitions.get_mut(&id).ok_or(SinkError::NetworkMissing(location)),
		}
	}

	fn networks(&self) -> impl Iterator<Item = &Network> {
		std::iter::once(&self.root).chain(self.definitions.values())
	}

	fn existing_node(&self, location: NetworkLocation, id: NodeId) -> Result<&Node, SinkError> {
		self.network(location)?.nodes.get(&id).ok_or(SinkError::NodeMissing { network: location, node: id })
	}

	fn existing_node_mut(&mut self, location: NetworkLocation, id: NodeId) -> Result<&mut Node, SinkError> {
		self.network_mut(location)?.nodes.get_mut(&id).ok_or(SinkError::NodeMissing { network: location, node: id })
	}

	fn check_implementation(&self, description: &NodeDescription) -> Result<(), SinkError> {
		if let ImplementationDescription::Network(id) = description.implementation
			&& !self.definitions.contains_key(&id)
		{
			return Err(SinkError::ImplementationMissing(id));
		}
		Ok(())
	}
}

impl GraphSink for Store {
	fn add_network(&mut self, id: NetworkId) -> Result<(), SinkError> {
		if self.definitions.contains_key(&id) {
			return Err(SinkError::NetworkExists(id));
		}

		self.definitions.insert(id, Network::default());
		Ok(())
	}

	fn remove_network(&mut self, id: NetworkId) -> Result<(), SinkError> {
		if !self.definitions.contains_key(&id) {
			return Err(SinkError::NetworkMissing(NetworkLocation::Definition(id)));
		}

		let implementation = Implementation::Network(id);
		let still_implemented = self.networks().flat_map(|network| network.nodes.values()).any(|node| node.implementation == implementation);
		if still_implemented {
			return Err(SinkError::NetworkInUse(id));
		}

		if let Some(removed) = self.definitions.remove(&id) {
			for node in removed.nodes.values() {
				self.release_values(&node.inputs);
			}
			self.release_values(&removed.exports);
		}
		Ok(())
	}

	fn add_node(&mut self, location: NetworkLocation, id: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		self.check_implementation(&description)?;
		if self.network(location)?.nodes.contains_key(&id) {
			return Err(SinkError::NodeExists { network: location, node: id });
		}

		let node = self.node_from(description);
		self.network_mut(location)?.nodes.insert(id, node);
		Ok(())
	}

	fn replace_node(&mut self, location: NetworkLocation, id: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		self.check_implementation(&description)?;
		self.existing_node(location, id)?;

		let node = self.node_from(description);
		if let Some(previous) = self.network_mut(location)?.nodes.insert(id, node) {
			self.release_values(&previous.inputs);
		}
		Ok(())
	}

	fn remove_node(&mut self, location: NetworkLocation, id: NodeId) -> Result<(), SinkError> {
		let removed = self.network_mut(location)?.nodes.remove(&id).ok_or(SinkError::NodeMissing { network: location, node: id })?;
		self.release_values(&removed.inputs);
		Ok(())
	}

	fn set_input(&mut self, location: NetworkLocation, id: NodeId, index: usize, description: InputDescription) -> Result<(), SinkError> {
		if index >= self.existing_node(location, id)?.inputs.len() {
			return Err(SinkError::InputMissing { network: location, node: id, index });
		}

		let input = self.input_from(description);
		let previous = std::mem::replace(&mut self.existing_node_mut(location, id)?.inputs[index], input);
		self.release_values(&[previous]);
		Ok(())
	}

	fn set_inputs(&mut self, location: NetworkLocation, id: NodeId, descriptions: Vec<InputDescription>) -> Result<(), SinkError> {
		self.existing_node(location, id)?;

		let inputs = descriptions.into_iter().map(|description| self.input_from(description)).collect();
		let previous = std::mem::replace(&mut self.existing_node_mut(location, id)?.inputs, inputs);
		self.release_values(&previous);
		Ok(())
	}

	fn set_export(&mut self, location: NetworkLocation, index: usize, description: Option<InputDescription>) -> Result<(), SinkError> {
		let export_count = self.network(location)?.exports.len();

		match description {
			Some(description) if index <= export_count => {
				let export = self.input_from(description);
				let exports = &mut self.network_mut(location)?.exports;
				if index == export_count {
					exports.push(export);
				} else {
					let previous = std::mem::replace(&mut exports[index], export);
					self.release_values(&[previous]);
				}
			}
			None if index < export_count => {
				let removed = self.network_mut(location)?.exports.remove(index);
				self.release_values(&[removed]);
			}
			_ => return Err(SinkError::ExportMissing { network: location, index }),
		}
		Ok(())
	}

	fn set_visibility(&mut self, location: NetworkLocation, id: NodeId, visible: bool) -> Result<(), SinkError> {
		self.existing_node_mut(location, id)?.visible = visible;
		Ok(())
	}

	fn set_call_argument(&mut self, location: NetworkLocation, id: NodeId, call_argument: TypeDescription) -> Result<(), SinkError> {
		self.existing_node(location, id)?;

		let call_argument = self.types.intern(call_argument);
		self.existing_node_mut(location, id)?.call_argument = call_argument;
		Ok(())
	}
}
