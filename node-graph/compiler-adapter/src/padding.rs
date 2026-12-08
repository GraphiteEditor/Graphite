use crate::inputs::input_description;
use core_types::registry::{FieldMetadata, NodeMetadata, RegistryValueSource};
use core_types::{NodeIOTypes, ProtoNodeIdentifier, Type};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNodeMetadata, NodeInput};
use graphene_compiler::description::{ImplementationDescription, InputDescription, NodeDescription, ScopeInjection, TypeDescription};
use graphene_compiler::ids::{NetworkId, NetworkLocation, NodeId, ValueRole};
use graphene_compiler::sink::{GraphSink, SinkError};
use rustc_hash::FxHashMap;

/// Provides the inputs nodes currently declare, so nodes saved with fewer or more inputs can be brought in line.
pub trait InputPadding {
	/// How many inputs nodes implemented by `identifier` declare, or `None` to leave their inputs as they are.
	fn declared_input_count(&self, identifier: &str) -> Option<usize>;
	/// The input at `index` that nodes implemented by `identifier` start out with.
	fn declared_input(&self, identifier: &str, index: usize) -> Option<InputDescription>;
}

/// Forwards every change to `sink`, padding the inputs of added nodes with the declared ones they lack and dropping the ones beyond them.
pub struct PadInputs<'a, Sink: ?Sized, Padding: ?Sized> {
	sink: &'a mut Sink,
	padding: &'a Padding,
}

impl<'a, Sink: GraphSink + ?Sized, Padding: InputPadding + ?Sized> PadInputs<'a, Sink, Padding> {
	pub fn new(sink: &'a mut Sink, padding: &'a Padding) -> Self {
		Self { sink, padding }
	}

	fn padded(&self, mut description: NodeDescription) -> NodeDescription {
		let ImplementationDescription::ProtoNode(identifier) = &description.implementation else {
			return description;
		};
		let Some(declared) = self.padding.declared_input_count(identifier) else { return description };

		let missing: Vec<InputDescription> = (description.inputs.len()..declared).filter_map(|index| self.padding.declared_input(identifier, index)).collect();
		description.inputs.extend(missing);
		description.inputs.truncate(declared);
		description
	}
}

impl<Sink: GraphSink + ?Sized, Padding: InputPadding + ?Sized> GraphSink for PadInputs<'_, Sink, Padding> {
	fn add_network(&mut self, network: NetworkId) -> Result<(), SinkError> {
		self.sink.add_network(network)
	}

	fn remove_network(&mut self, network: NetworkId) -> Result<(), SinkError> {
		self.sink.remove_network(network)
	}

	fn set_paths_collapsed(&mut self, network: NetworkId, collapsed: bool) -> Result<(), SinkError> {
		self.sink.set_paths_collapsed(network, collapsed)
	}

	fn add_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		let description = self.padded(description);
		self.sink.add_node(network, node, description)
	}

	fn replace_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		let description = self.padded(description);
		self.sink.replace_node(network, node, description)
	}

	fn remove_node(&mut self, network: NetworkLocation, node: NodeId) -> Result<(), SinkError> {
		self.sink.remove_node(network, node)
	}

	fn set_input(&mut self, network: NetworkLocation, node: NodeId, index: u32, input: InputDescription) -> Result<(), SinkError> {
		self.sink.set_input(network, node, index, input)
	}

	fn set_inputs(&mut self, network: NetworkLocation, node: NodeId, inputs: Vec<InputDescription>) -> Result<(), SinkError> {
		self.sink.set_inputs(network, node, inputs)
	}

	fn set_export(&mut self, network: NetworkLocation, index: u32, export: Option<InputDescription>) -> Result<(), SinkError> {
		self.sink.set_export(network, index, export)
	}

	fn set_scope_injection(&mut self, network: NetworkLocation, key: String, injection: Option<ScopeInjection>) -> Result<(), SinkError> {
		self.sink.set_scope_injection(network, key, injection)
	}

	fn set_visibility(&mut self, network: NetworkLocation, node: NodeId, visible: bool) -> Result<(), SinkError> {
		self.sink.set_visibility(network, node, visible)
	}

	fn set_call_argument(&mut self, network: NetworkLocation, node: NodeId, call_argument: TypeDescription) -> Result<(), SinkError> {
		self.sink.set_call_argument(network, node, call_argument)
	}
}

/// Declares the inputs of each registered node: each field's scope, reflection, or default value.
pub struct RegistryInputPadding {
	declared_inputs: FxHashMap<String, Vec<NodeInput>>,
}

impl RegistryInputPadding {
	pub fn new<'a>(signatures: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeIOTypes)>, metadata: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeMetadata)>) -> Self {
		let mut first_signatures: FxHashMap<&str, &NodeIOTypes> = FxHashMap::default();
		for (identifier, types) in signatures {
			first_signatures.entry(identifier.as_str()).or_insert(types);
		}

		let declared_inputs = metadata
			.into_iter()
			.filter_map(|(identifier, metadata)| {
				let signature = first_signatures.get(identifier.as_str())?;
				let inputs = metadata.fields.iter().enumerate().map(|(index, field)| declared_input(field, signature.inputs.get(index))).collect();
				Some((identifier.as_str().to_string(), inputs))
			})
			.collect();

		Self { declared_inputs }
	}
}

impl InputPadding for RegistryInputPadding {
	fn declared_input_count(&self, identifier: &str) -> Option<usize> {
		self.declared_inputs.get(identifier).map(Vec::len)
	}

	fn declared_input(&self, identifier: &str, index: usize) -> Option<InputDescription> {
		let input = self.declared_inputs.get(identifier)?.get(index)?;
		Some(input_description(input, ValueRole::Parameter))
	}
}

fn declared_input(field: &FieldMetadata, signature_input: Option<&Type>) -> NodeInput {
	let default = match &field.value_source {
		RegistryValueSource::Scope(key) => return NodeInput::scope(*key),
		RegistryValueSource::SourceId => return NodeInput::Reflection(DocumentNodeMetadata::SourceId),
		RegistryValueSource::NodePath => return NodeInput::Reflection(DocumentNodeMetadata::DocumentNodePath),
		RegistryValueSource::Default(default) => Some(*default),
		RegistryValueSource::None => None,
	};

	let Some(ty) = field.default_type.as_ref().or(signature_input) else {
		return NodeInput::value(TaggedValue::None, false);
	};
	let ty = ty.clone().normalize_rank();

	let element_default = || match &ty {
		Type::Item(element) => TaggedValue::from_type(element),
		_ => None,
	};
	let value = default
		.and_then(|default| TaggedValue::from_primitive_string(default, &ty))
		.or_else(element_default)
		.or_else(|| TaggedValue::from_type(&ty))
		.unwrap_or(TaggedValue::None);
	NodeInput::value(value, false)
}
