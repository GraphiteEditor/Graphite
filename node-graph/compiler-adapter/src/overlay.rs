use crate::import::lifted_network;
use crate::inputs::input_description;
use crate::types::type_handle;
use core_types::list::NodeIdPath;
use core_types::{Context, concrete};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNodeImplementation, DocumentNodeMetadata, NodeId as DocumentNodeId, NodeInput, NodeNetwork};
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, ScopeInjection};
use graphene_compiler::ids::{NetworkId, NetworkLocation, NodeId, ValueRole};
use graphene_compiler::sink::{GraphSink, SinkError};
use graphene_compiler::types::TypeHandle;
use rustc_hash::FxHashMap;

/// Changes the runtime makes to a document it compiles that the document itself never holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overlay {
	/// The proto node writing the path of a layer onto its content, given that content and how many levels up from its own path the layer is.
	pub writer: String,
	/// The nodes whose content gets its layer's path written onto it, by where they are.
	pub writers: FxHashMap<(NetworkLocation, NodeId), LayerWriter>,
	/// The node each network at a location exports first in place of its own first export, for the previewed nodes.
	pub previews: FxHashMap<NetworkLocation, NodeInput>,
}

/// Where a writer goes around the node it wraps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerWriter {
	/// The input whose content the layer adds, which the writer goes before, or `None` to go after the node's first output.
	pub input: Option<u32>,
	/// How many entries to drop from the end of the wrapped node's path to reach the layer.
	pub levels_up: i64,
	/// How many outputs the wrapped node has, which the wrapper passes on.
	pub outputs: u32,
}

/// The node inside a wrapper network, which collapses paths so it keeps reporting at the path of the node it replaces.
const INNER: NodeId = NodeId(0);
const WRITER: NodeId = NodeId(1);

fn wrapper_network(location: NetworkLocation, node: NodeId) -> NetworkId {
	NetworkId(ContentHash::of(&("Layer path writer", location, node)).0[0])
}

/// Forwards every change to `sink`, wrapping the nodes the overlay names in a network with their writer and exporting the previewed nodes.
///
/// Remembers which nodes it wrapped, which is what the sink holds, so it unwraps a node the overlay no longer names when it is restated.
pub(crate) struct Overlaying<'a, Sink: ?Sized> {
	pub(crate) sink: &'a mut Sink,
	pub(crate) overlay: &'a Overlay,
	pub(crate) wrapped: &'a mut FxHashMap<(NetworkLocation, NodeId), LayerWriter>,
}

impl<Sink: GraphSink + ?Sized> Overlaying<'_, Sink> {
	/// Puts `description` at `node` as the overlay has it, adding the node if it's new.
	fn place(&mut self, location: NetworkLocation, node: NodeId, description: NodeDescription, new: bool) -> Result<(), SinkError> {
		let key = (location, node);
		let wrapper = wrapper_network(location, node);
		let previous = if new { None } else { self.wrapped.get(&key).copied() };

		let Some(&writer) = self.overlay.writers.get(&key) else {
			if new {
				return self.sink.add_node(location, node, description);
			}
			self.sink.replace_node(location, node, description)?;
			if previous.is_some() {
				self.wrapped.remove(&key);
				self.sink.remove_network(wrapper)?;
			}
			return Ok(());
		};

		let (inner, outer) = Self::split(wrapper, description, writer);
		if previous.is_none() {
			self.sink.add_network(wrapper)?;
			self.sink.set_paths_collapsed(wrapper, true)?;
		}
		self.fill_wrapper(wrapper, inner, writer, previous)?;
		self.wrapped.insert(key, writer);

		if new {
			self.sink.add_node(location, node, outer)
		} else {
			self.sink.replace_node(location, node, outer)
		}
	}

	/// The node going inside the wrapper, which reads the wrapper's imports, and the wrapper node taking the place of `description` outside it.
	fn split(wrapper: NetworkId, description: NodeDescription, writer: LayerWriter) -> (NodeDescription, NodeDescription) {
		let NodeDescription {
			implementation,
			inputs,
			call_argument,
			visible,
			compile_metadata,
		} = description;

		let inner_inputs = (0..)
			.zip(&inputs)
			.map(|(index, _)| match writer.input {
				Some(written) if written == index => InputDescription::Node { node: WRITER, output: 0 },
				_ => InputDescription::Import { index },
			})
			.collect();

		let inner = NodeDescription {
			implementation,
			inputs: inner_inputs,
			call_argument,
			visible: true,
			compile_metadata,
		};
		let outer = NodeDescription {
			implementation: ImplementationDescription::Network(wrapper),
			inputs,
			call_argument,
			visible,
			compile_metadata: CompileMetadataDescription::default(),
		};
		(inner, outer)
	}

	/// Puts the inner node and its writer into `wrapper`, which held the ones `previous` placed if it was there already.
	fn fill_wrapper(&mut self, wrapper: NetworkId, inner: NodeDescription, writer: LayerWriter, previous: Option<LayerWriter>) -> Result<(), SinkError> {
		let location = NetworkLocation::Definition(wrapper);
		let content = match writer.input {
			Some(index) => InputDescription::Import { index },
			None => InputDescription::Node { node: INNER, output: 0 },
		};
		let writer_node = NodeDescription {
			implementation: ImplementationDescription::ProtoNode(self.overlay.writer.clone()),
			inputs: vec![
				content,
				value(TaggedValue::Integer(writer.levels_up)),
				// The wrapper reports at the path of the node it wraps, which is on the way to the layer, so nothing is added beside it
				value(TaggedValue::NodeIdPath(NodeIdPath::default())),
				input_description(&NodeInput::Reflection(DocumentNodeMetadata::DocumentNodePath), ValueRole::Parameter),
			],
			call_argument: type_handle(&concrete!(Context)),
			visible: true,
			compile_metadata: CompileMetadataDescription::default(),
		};

		if previous.is_some() {
			self.sink.replace_node(location, INNER, inner)?;
			self.sink.replace_node(location, WRITER, writer_node)?;
		} else {
			self.sink.add_node(location, INNER, inner)?;
			self.sink.add_node(location, WRITER, writer_node)?;
		}

		let exports = (0..writer.outputs.max(1)).map(|output| match (output, writer.input) {
			(0, None) => InputDescription::Node { node: WRITER, output: 0 },
			_ => InputDescription::Node { node: INNER, output },
		});
		let previous_outputs = previous.map_or(0, |previous| previous.outputs.max(1));
		for (index, export) in (0..).zip(exports) {
			self.sink.set_export(location, index, Some(export))?;
		}
		for index in (writer.outputs.max(1)..previous_outputs).rev() {
			self.sink.set_export(location, index, None)?;
		}
		Ok(())
	}

	/// Removes the wrappers of the nodes that were wrapped at `location`, which is gone.
	fn forget_location(&mut self, location: NetworkLocation) -> Result<(), SinkError> {
		let gone: Vec<(NetworkLocation, NodeId)> = self.wrapped.keys().copied().filter(|&(wrapped_at, _)| wrapped_at == location).collect();
		for (location, node) in gone {
			self.wrapped.remove(&(location, node));
			self.sink.remove_network(wrapper_network(location, node))?;
		}
		Ok(())
	}

	fn previewed_export(&self, location: NetworkLocation, index: u32, export: Option<InputDescription>) -> Option<InputDescription> {
		match self.overlay.previews.get(&location) {
			Some(preview) if index == 0 && export.is_some() => Some(input_description(preview, ValueRole::Parameter)),
			_ => export,
		}
	}
}

impl<Sink: GraphSink + ?Sized> GraphSink for Overlaying<'_, Sink> {
	fn add_network(&mut self, network: NetworkId) -> Result<(), SinkError> {
		self.sink.add_network(network)
	}

	fn remove_network(&mut self, network: NetworkId) -> Result<(), SinkError> {
		self.sink.remove_network(network)?;
		self.forget_location(NetworkLocation::Definition(network))
	}

	fn set_paths_collapsed(&mut self, network: NetworkId, collapsed: bool) -> Result<(), SinkError> {
		self.sink.set_paths_collapsed(network, collapsed)
	}

	fn add_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		self.place(network, node, description, true)
	}

	fn replace_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		self.place(network, node, description, false)
	}

	fn remove_node(&mut self, network: NetworkLocation, node: NodeId) -> Result<(), SinkError> {
		self.sink.remove_node(network, node)?;
		if self.wrapped.remove(&(network, node)).is_some() {
			self.sink.remove_network(wrapper_network(network, node))?;
		}
		Ok(())
	}

	fn set_input(&mut self, network: NetworkLocation, node: NodeId, index: u32, input: InputDescription) -> Result<(), SinkError> {
		self.sink.set_input(network, node, index, input)
	}

	fn set_export(&mut self, network: NetworkLocation, index: u32, export: Option<InputDescription>) -> Result<(), SinkError> {
		let export = self.previewed_export(network, index, export);
		self.sink.set_export(network, index, export)
	}

	fn set_scope_injection(&mut self, network: NetworkLocation, key: String, injection: Option<ScopeInjection>) -> Result<(), SinkError> {
		self.sink.set_scope_injection(network, key, injection)
	}

	fn set_visibility(&mut self, network: NetworkLocation, node: NodeId, visible: bool) -> Result<(), SinkError> {
		self.sink.set_visibility(network, node, visible)
	}

	fn set_call_argument(&mut self, network: NetworkLocation, node: NodeId, call_argument: TypeHandle) -> Result<(), SinkError> {
		self.sink.set_call_argument(network, node, call_argument)?;
		if self.wrapped.contains_key(&(network, node)) {
			self.sink.set_call_argument(NetworkLocation::Definition(wrapper_network(network, node)), INNER, call_argument)?;
		}
		Ok(())
	}
}

/// The network of `document` at the compiler's `location`, including the inline networks it lifts to locations of their own.
/// Finding an inline network walks every network of the document, O(nodes).
pub(crate) fn located_network(document: &NodeNetwork, location: NetworkLocation) -> Option<&NodeNetwork> {
	let NetworkLocation::Definition(id) = location else { return Some(document) };
	if let Some(definition) = document.definitions.get(&graph_craft::document::NetworkId(id.0)) {
		return Some(definition);
	}

	let mut pending: Vec<(NetworkLocation, &NodeNetwork)> = vec![(NetworkLocation::Root, document)];
	pending.extend(document.definitions.iter().map(|(id, definition)| (NetworkLocation::Definition(NetworkId(id.0)), definition)));
	while let Some((holder, network)) = pending.pop() {
		for (&node_id, node) in &network.nodes {
			let DocumentNodeImplementation::Network(inline) = &node.implementation else { continue };
			let lifted = lifted_network(holder, NodeId(node_id.0));
			if lifted == id {
				return Some(inline);
			}
			pending.push((NetworkLocation::Definition(lifted), inline));
		}
	}
	None
}

/// The compiler's location of the network that the node at the end of `path` holds, the root for an empty path.
#[must_use]
pub fn network_location(document: &NodeNetwork, path: &[DocumentNodeId]) -> Option<NetworkLocation> {
	let mut location = NetworkLocation::Root;
	let mut network = document;

	for &node_id in path {
		(location, network) = match &network.nodes.get(&node_id)?.implementation {
			DocumentNodeImplementation::Definition(id) => (NetworkLocation::Definition(NetworkId(id.0)), document.definitions.get(id)?),
			DocumentNodeImplementation::Network(inline) => (NetworkLocation::Definition(lifted_network(location, NodeId(node_id.0))), inline),
			DocumentNodeImplementation::ProtoNode(_) => return None,
		};
	}
	Some(location)
}

fn value(value: TaggedValue) -> InputDescription {
	input_description(&NodeInput::value(value, false), ValueRole::Parameter)
}
