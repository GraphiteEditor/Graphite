use crate::types::type_description;
use core_types::registry::{DestructureMetadata, NodeMetadata};
use core_types::{Context, NodeIOTypes, ProtoNodeIdentifier, Type, concrete, generic};
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, ScopeInjection, TypeDescription};
use graphene_compiler::ids::{NetworkId, NetworkLocation, NodeId};
use graphene_compiler::sink::{GraphSink, SinkError};
use rustc_hash::FxHashMap;

/// Replaces nodes implemented by an identifier with a network, such as the node followed by a cache.
pub trait NodeExpansion {
	/// The network replacing nodes implemented by `identifier`, or `None` to keep them as they are.
	fn expansion(&self, identifier: &str) -> Option<Expansion>;
}

/// A network reading the replaced node's inputs as imports and providing its outputs as exports.
pub struct Expansion {
	pub nodes: Vec<(NodeId, NodeDescription)>,
	pub exports: Vec<InputDescription>,
}

/// Forwards every change to `sink`, implementing nodes through the networks `expander` replaces them with.
pub struct Expanding<'a, Sink: ?Sized, Expander: ?Sized> {
	sink: &'a mut Sink,
	expander: &'a Expander,
}

impl<'a, Sink: GraphSink + ?Sized, Expander: NodeExpansion + ?Sized> Expanding<'a, Sink, Expander> {
	pub fn new(sink: &'a mut Sink, expander: &'a Expander) -> Self {
		Self { sink, expander }
	}

	fn expanded(&mut self, description: NodeDescription) -> Result<NodeDescription, SinkError> {
		let ImplementationDescription::ProtoNode(identifier) = &description.implementation else {
			return Ok(description);
		};
		let Some(expansion) = self.expander.expansion(identifier) else { return Ok(description) };

		let network = expansion_network(identifier);
		self.add_expansion(network, expansion)?;
		Ok(NodeDescription {
			implementation: ImplementationDescription::Network(network),
			..description
		})
	}

	fn add_expansion(&mut self, network: NetworkId, expansion: Expansion) -> Result<(), SinkError> {
		match self.sink.add_network(network) {
			Err(SinkError::NetworkExists(_)) => return Ok(()),
			added => added?,
		}
		self.sink.set_paths_collapsed(network, true)?;

		let location = NetworkLocation::Definition(network);
		for (id, node) in expansion.nodes {
			self.sink.add_node(location, id, node)?;
		}
		for (index, export) in (0..).zip(expansion.exports) {
			self.sink.set_export(location, index, Some(export))?;
		}
		Ok(())
	}
}

fn expansion_network(identifier: &str) -> NetworkId {
	NetworkId(ContentHash::of(&("Expansion", identifier)).0[0])
}

impl<Sink: GraphSink + ?Sized, Expander: NodeExpansion + ?Sized> GraphSink for Expanding<'_, Sink, Expander> {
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
		let description = self.expanded(description)?;
		self.sink.add_node(network, node, description)
	}

	fn replace_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		let description = self.expanded(description)?;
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

struct CachedNode {
	input_count: u32,
	call_argument: Type,
	outputs: Option<DestructureMetadata>,
}

/// Forwards the input of passthrough nodes, follows nodes flagged `memoize` with a cache, and splits nodes returning several outputs into one export per field.
pub struct RegistryExpansion {
	cached_nodes: FxHashMap<String, CachedNode>,
}

impl RegistryExpansion {
	pub fn new<'a>(signatures: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeIOTypes)>, metadata: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeMetadata)>) -> Self {
		let mut call_arguments: FxHashMap<&str, Vec<&Type>> = FxHashMap::default();
		for (identifier, types) in signatures {
			let call_arguments = call_arguments.entry(identifier.as_str()).or_default();
			if !call_arguments.contains(&&types.call_argument) {
				call_arguments.push(&types.call_argument);
			}
		}

		let cached_nodes = metadata
			.into_iter()
			.filter(|(_, metadata)| metadata.flags.memoize || metadata.output_fields.is_some())
			.filter_map(|(identifier, metadata)| {
				let call_argument = match call_arguments.get(identifier.as_str())?.as_slice() {
					[only] => (*only).clone(),
					_ => generic!(D),
				};
				let cached = CachedNode {
					input_count: u32::try_from(metadata.fields.len()).ok()?,
					call_argument,
					outputs: metadata.output_fields.clone(),
				};
				Some((identifier.as_str().to_string(), cached))
			})
			.collect();

		Self { cached_nodes }
	}
}

impl NodeExpansion for RegistryExpansion {
	fn expansion(&self, identifier: &str) -> Option<Expansion> {
		if identifier == graphene_core::ops::passthrough::IDENTIFIER.as_str() {
			return Some(Expansion {
				nodes: Vec::new(),
				exports: vec![InputDescription::Import { index: 0 }],
			});
		}

		let cached = self.cached_nodes.get(identifier)?;
		let (wrapped, cache) = (NodeId(0), NodeId(1));
		let reads = |node: NodeId| InputDescription::Node { node, output: 0 };

		let mut nodes = vec![
			(
				wrapped,
				proto_node(identifier, (0..cached.input_count).map(|index| InputDescription::Import { index }).collect(), &cached.call_argument),
			),
			(cache, proto_node(graphene_core::memo::memoize::IDENTIFIER.as_str(), vec![reads(wrapped)], &concrete!(Context))),
		];

		let mut exports = Vec::new();
		if cached.outputs.as_ref().is_none_or(DestructureMetadata::hidden_primary_output) {
			exports.push(reads(cache));
		}
		for (index, field) in (2..).zip(cached.outputs.iter().flat_map(|outputs| &outputs.fields)) {
			let extractor = NodeId(index);
			nodes.push((extractor, proto_node(field.extractor.as_str(), vec![reads(cache)], &concrete!(Context))));
			exports.push(reads(extractor));
		}

		Some(Expansion { nodes, exports })
	}
}

fn proto_node(identifier: &str, inputs: Vec<InputDescription>, call_argument: &Type) -> NodeDescription {
	NodeDescription {
		implementation: ImplementationDescription::ProtoNode(identifier.to_string()),
		inputs,
		call_argument: type_description(call_argument),
		visible: true,
		compile_metadata: CompileMetadataDescription::default(),
	}
}
