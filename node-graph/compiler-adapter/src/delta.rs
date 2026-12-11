use crate::import::{ImportRules, Importer, lifted_network};
use crate::inputs::input_description;
use crate::nodes::{input_role, node_description, node_description_with_inputs};
use crate::overlay::{LayerWriter, Overlay, Overlaying, located_network};
use crate::types::type_handle;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeNetwork};
use graph_craft::runtime_delta::RuntimeDelta;
use graphene_compiler::description::ImplementationDescription;
use graphene_compiler::ids::{NetworkId, NetworkLocation, NodeId, ValueRole};
use graphene_compiler::sink::{GraphSink, SinkError};
use rustc_hash::{FxHashMap, FxHashSet};

/// A document imported into a sink with an overlay and kept in step with the runtime deltas written to it since.
///
/// Holds the document's network for what a delta leaves out and the sink can't be asked for, such as the inline networks a removed node held.
pub struct ImportedDocument {
	network: NodeNetwork,
	overlay: Overlay,
	/// The nodes the sink holds wrapped with a writer, which are those the overlay names once it is fully written.
	wrapped: FxHashMap<(NetworkLocation, NodeId), LayerWriter>,
}

impl ImportedDocument {
	pub fn import(sink: &mut (impl GraphSink + ?Sized), rules: &ImportRules, network: NodeNetwork, overlay: Overlay) -> Result<Self, SinkError> {
		let mut wrapped = FxHashMap::default();
		rules.apply(sink, |sink| {
			let mut overlaying = Overlaying {
				sink,
				overlay: &overlay,
				wrapped: &mut wrapped,
			};
			Importer::new(&mut overlaying).import(&network)
		})?;

		Ok(Self { network, overlay, wrapped })
	}

	/// Replaces the overlay, restating only the nodes and exports whose overlay changed.
	pub fn set_overlay(&mut self, sink: &mut (impl GraphSink + ?Sized), rules: &ImportRules, overlay: Overlay) -> Result<(), SinkError> {
		let previous = std::mem::replace(&mut self.overlay, overlay);
		let overlay = &self.overlay;

		let changed_nodes: FxHashSet<(NetworkLocation, NodeId)> = self
			.wrapped
			.keys()
			.chain(overlay.writers.keys())
			.copied()
			.filter(|key| self.wrapped.get(key) != overlay.writers.get(key))
			.collect();
		let changed_previews: FxHashSet<NetworkLocation> = previous
			.previews
			.keys()
			.chain(overlay.previews.keys())
			.copied()
			.filter(|location| previous.previews.get(location) != overlay.previews.get(location))
			.collect();

		let document = &self.network;
		rules.apply(sink, |sink| {
			let mut overlaying = Overlaying {
				sink,
				overlay,
				wrapped: &mut self.wrapped,
			};

			// A node the overlay names but the document no longer holds was unwrapped when it was removed
			for (location, id) in changed_nodes {
				let Some(node) = located_network(document, location).and_then(|network| network.nodes.get(&graph_craft::document::NodeId(id.0))) else {
					continue;
				};
				overlaying.replace_node(location, id, node_description(node, existing_implementation(location, id, node)))?;
			}

			for location in changed_previews {
				let Some(export) = located_network(document, location).and_then(|network| network.exports.first()) else {
					continue;
				};
				overlaying.set_export(location, 0, Some(input_description(export, ValueRole::Parameter)))?;
			}
			Ok(())
		})
	}

	/// The document's network with every delta applied so far.
	#[must_use]
	pub fn network(&self) -> &NodeNetwork {
		&self.network
	}

	#[must_use]
	pub fn into_network(self) -> NodeNetwork {
		self.network
	}

	/// Writes the change `delta` makes into `sink`, leaving it as a fresh import of the changed document would.
	/// After an error the sink no longer matches the document, which then has to be imported again.
	pub fn apply(&mut self, sink: &mut (impl GraphSink + ?Sized), rules: &ImportRules, delta: &RuntimeDelta) -> Result<(), SinkError> {
		let result = rules.apply(sink, |sink| {
			let mut overlaying = Overlaying {
				sink,
				overlay: &self.overlay,
				wrapped: &mut self.wrapped,
			};
			DeltaWriter {
				importer: Importer::new(&mut overlaying),
				document: &self.network,
			}
			.write(delta)
		});

		delta.apply_to(&mut self.network);
		result
	}
}

/// Writes one delta into a sink, reading the document as it was before the delta.
struct DeltaWriter<'a, 'sink> {
	importer: Importer<'sink, dyn GraphSink + 'sink>,
	document: &'a NodeNetwork,
}

impl<'a> DeltaWriter<'a, '_> {
	fn write(&mut self, delta: &RuntimeDelta) -> Result<(), SinkError> {
		match delta {
			RuntimeDelta::AddNetwork { id, network } => {
				let id = NetworkId(id.0);
				self.importer.sink.add_network(id)?;
				self.importer.add_network_contents(NetworkLocation::Definition(id), network)
			}
			RuntimeDelta::RemoveNetwork { id } => {
				let location = location(Some(*id));
				let removed = self.document.definitions.get(id).ok_or(SinkError::NetworkMissing(location))?;

				self.importer.sink.remove_network(NetworkId(id.0))?;
				self.remove_inline_networks(location, removed)
			}
			RuntimeDelta::AddNode { network, node_id, node } => {
				let (location, id) = (location(*network), NodeId(node_id.0));
				let implementation = self.importer.implementation(location, id, node)?;
				self.importer.sink.add_node(location, id, node_description(node, implementation))
			}
			RuntimeDelta::ReplaceNode { network, node_id, node } => self.replace_node(location(*network), *node_id, node),
			RuntimeDelta::RemoveNode { network, node_id } => {
				let (location, id) = (location(*network), NodeId(node_id.0));
				let removed = self.node(location, *node_id)?;

				self.importer.sink.remove_node(location, id)?;
				match &removed.implementation {
					DocumentNodeImplementation::Network(inline) => self.remove_lifted_network(location, id, inline),
					_ => Ok(()),
				}
			}
			RuntimeDelta::SetInput { network, node_id, input_index, input } => {
				let (location, id) = (location(*network), NodeId(node_id.0));
				let node = self.node(location, *node_id)?;
				let description = input_description(input, input_role(node, *input_index));

				match self.importer.sink.set_input(location, id, index(*input_index), description) {
					// An import drops the inputs beyond those the node declares, so a write to one of them has nothing to change
					Err(SinkError::InputMissing { .. }) if *input_index < node.inputs.len() => Ok(()),
					result => result,
				}
			}
			RuntimeDelta::SetInputs { network, node_id, inputs } => {
				let (location, id) = (location(*network), NodeId(node_id.0));
				let node = self.node(location, *node_id)?;

				// Restating the whole node pads or truncates the new inputs to those it declares, as an import does
				let description = node_description_with_inputs(node, inputs, existing_implementation(location, id, node));
				self.importer.sink.replace_node(location, id, description)
			}
			RuntimeDelta::SetExport { network, export_index, input } => {
				let location = location(*network);
				let export_count = self.network(location)?.exports.len();

				match input {
					// A write past the last export adds one, as it does to the document
					Some(input) => self
						.importer
						.sink
						.set_export(location, index((*export_index).min(export_count)), Some(input_description(input, ValueRole::Parameter))),
					None if *export_index < export_count => self.importer.sink.set_export(location, index(*export_index), None),
					None => Ok(()),
				}
			}
			RuntimeDelta::SetVisibility { network, node_id, visible } => self.importer.sink.set_visibility(location(*network), NodeId(node_id.0), *visible),
			RuntimeDelta::SetCallArgument { network, node_id, call_argument } => self.importer.sink.set_call_argument(location(*network), NodeId(node_id.0), type_handle(call_argument)),
		}
	}

	fn replace_node(&mut self, location: NetworkLocation, node_id: graph_craft::document::NodeId, node: &DocumentNode) -> Result<(), SinkError> {
		let id = NodeId(node_id.0);
		let previous_inline = match &self.node(location, node_id)?.implementation {
			DocumentNodeImplementation::Network(inline) => Some(inline),
			_ => None,
		};

		// The lifted network keeps its ID, so the node goes on implementing it while its contents are swapped for the new ones
		if let DocumentNodeImplementation::Network(inline) = &node.implementation
			&& let Some(previous_inline) = previous_inline
		{
			let lifted = lifted_network(location, id);
			self.clear_network(NetworkLocation::Definition(lifted), previous_inline)?;
			self.importer.add_network_contents(NetworkLocation::Definition(lifted), inline)?;
			return self.importer.sink.replace_node(location, id, node_description(node, ImplementationDescription::Network(lifted)));
		}

		let implementation = self.importer.implementation(location, id, node)?;
		self.importer.sink.replace_node(location, id, node_description(node, implementation))?;
		match previous_inline {
			Some(inline) => self.remove_lifted_network(location, id, inline),
			None => Ok(()),
		}
	}

	/// Empties the network at `location`, whose contents are those of `network`.
	fn clear_network(&mut self, location: NetworkLocation, network: &NodeNetwork) -> Result<(), SinkError> {
		for &node_id in network.nodes.keys() {
			self.importer.sink.remove_node(location, NodeId(node_id.0))?;
		}
		self.remove_inline_networks(location, network)?;

		for export_index in (0..network.exports.len()).rev() {
			self.importer.sink.set_export(location, index(export_index), None)?;
		}
		for key in network.scope_injections.keys() {
			self.importer.sink.set_scope_injection(location, key.clone(), None)?;
		}
		Ok(())
	}

	/// Removes the network lifted from `inline`, held by the node `id` at `location`, once nothing implements it.
	fn remove_lifted_network(&mut self, location: NetworkLocation, id: NodeId, inline: &NodeNetwork) -> Result<(), SinkError> {
		let lifted = lifted_network(location, id);
		self.importer.sink.remove_network(lifted)?;
		self.remove_inline_networks(NetworkLocation::Definition(lifted), inline)
	}

	/// Removes the networks lifted from the inline networks held by the nodes of `network`, which is no longer at `location`.
	fn remove_inline_networks(&mut self, location: NetworkLocation, network: &NodeNetwork) -> Result<(), SinkError> {
		for (&node_id, node) in &network.nodes {
			if let DocumentNodeImplementation::Network(inline) = &node.implementation {
				self.remove_lifted_network(location, NodeId(node_id.0), inline)?;
			}
		}
		Ok(())
	}

	/// The network at `location` in the document, which deltas only name by the root or a definitions table entry.
	fn network(&self, location: NetworkLocation) -> Result<&'a NodeNetwork, SinkError> {
		let document: &'a NodeNetwork = self.document;
		let network = match location {
			NetworkLocation::Root => Some(document),
			NetworkLocation::Definition(id) => document.definitions.get(&graph_craft::document::NetworkId(id.0)),
		};
		network.ok_or(SinkError::NetworkMissing(location))
	}

	fn node(&self, location: NetworkLocation, node_id: graph_craft::document::NodeId) -> Result<&'a DocumentNode, SinkError> {
		let missing = SinkError::NodeMissing {
			network: location,
			node: NodeId(node_id.0),
		};
		self.network(location)?.nodes.get(&node_id).ok_or(missing)
	}
}

/// What a node already in the sink is implemented by, without lifting its inline network again.
fn existing_implementation(location: NetworkLocation, id: NodeId, node: &DocumentNode) -> ImplementationDescription {
	match &node.implementation {
		DocumentNodeImplementation::ProtoNode(identifier) => ImplementationDescription::ProtoNode(identifier.as_str().to_string()),
		DocumentNodeImplementation::Definition(network) => ImplementationDescription::Network(NetworkId(network.0)),
		DocumentNodeImplementation::Network(_) => ImplementationDescription::Network(lifted_network(location, id)),
	}
}

fn location(network: graph_craft::document::NetworkLocation) -> NetworkLocation {
	network.map_or(NetworkLocation::Root, |id| NetworkLocation::Definition(NetworkId(id.0)))
}

fn index(index: usize) -> u32 {
	u32::try_from(index).expect("input and export indices fit in 32 bits")
}
