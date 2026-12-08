use crate::metadata::{compile_metadata_description, registry_compile_metadata};
use core_types::registry::NodeMetadata;
use core_types::{NodeCompileMetadata, ProtoNodeIdentifier};
use graphene_compiler::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, ScopeInjection, TypeDescription};
use graphene_compiler::ids::{NetworkId, NetworkLocation, NodeId};
use graphene_compiler::sink::{GraphSink, SinkError};
use rustc_hash::FxHashMap;

/// Provides the compile metadata of nodes whose descriptions carry none of their own.
pub trait NodeAnnotation {
	/// The compile metadata of nodes implemented by `identifier`, or `None` to leave their descriptions as they are.
	fn compile_metadata(&self, identifier: &str) -> Option<CompileMetadataDescription>;
}

/// Forwards every change to `sink`, filling in the compile metadata `annotator` provides for nodes without their own.
pub struct Annotating<'a, Sink: ?Sized, Annotator: ?Sized> {
	sink: &'a mut Sink,
	annotator: &'a Annotator,
}

impl<'a, Sink: GraphSink + ?Sized, Annotator: NodeAnnotation + ?Sized> Annotating<'a, Sink, Annotator> {
	pub fn new(sink: &'a mut Sink, annotator: &'a Annotator) -> Self {
		Self { sink, annotator }
	}

	fn annotated(&self, description: NodeDescription) -> NodeDescription {
		let ImplementationDescription::ProtoNode(identifier) = &description.implementation else {
			return description;
		};
		if description.compile_metadata != CompileMetadataDescription::default() {
			return description;
		}
		let Some(compile_metadata) = self.annotator.compile_metadata(identifier) else {
			return description;
		};

		NodeDescription { compile_metadata, ..description }
	}
}

impl<Sink: GraphSink + ?Sized, Annotator: NodeAnnotation + ?Sized> GraphSink for Annotating<'_, Sink, Annotator> {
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
		let description = self.annotated(description);
		self.sink.add_node(network, node, description)
	}

	fn replace_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		let description = self.annotated(description);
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

/// Annotates nodes with the context features, constant inputs and flags their registry metadata declares.
pub struct RegistryAnnotation {
	compile_metadata: FxHashMap<String, NodeCompileMetadata>,
}

impl RegistryAnnotation {
	pub fn new<'a>(metadata: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeMetadata)>) -> Self {
		let compile_metadata = metadata
			.into_iter()
			.map(|(identifier, metadata)| (identifier.as_str().to_string(), registry_compile_metadata(metadata)))
			.collect();

		Self { compile_metadata }
	}
}

impl NodeAnnotation for RegistryAnnotation {
	fn compile_metadata(&self, identifier: &str) -> Option<CompileMetadataDescription> {
		self.compile_metadata.get(identifier).map(|metadata| compile_metadata_description(Some(metadata)))
	}
}
