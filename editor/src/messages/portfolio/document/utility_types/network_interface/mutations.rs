use std::collections::hash_map::Entry;

use super::*;
use graphene_std::graphic::variadic_extend;

// Public mutable methods
impl NodeNetworkInterface {
	/// Copy the navigation metadata (pan/zoom) from `other_interface` onto each network it also has.
	pub fn copy_all_navigation_metadata(&mut self, other_interface: &NodeNetworkInterface) {
		self.for_each_network_view_state_mut(|path, view| {
			if let Some(other_network_metadata) = other_interface.nested_metadata(path) {
				*view.navigation = other_network_metadata.persistent_metadata.navigation_metadata.clone();
			}
		});
	}

	/// Copy all transient view and selection state from `other_interface` onto `self` at every nesting level:
	/// navigation metadata (pan/zoom), selection undo/redo history, and the document-to-viewport camera. Lets
	/// an interface rebuilt from storage keep the user's current view rather than reset it.
	pub fn copy_all_transient_view_state(&mut self, other_interface: &NodeNetworkInterface) {
		self.for_each_network_view_state_mut(|path, view| {
			if let Some(other_network_metadata) = other_interface.nested_metadata(path) {
				let other_persistent = &other_network_metadata.persistent_metadata;
				*view.navigation = other_persistent.navigation_metadata.clone();

				*view.previewing = match other_persistent.previewing.previewed() {
					Some(previewed) if !view.nodes.contains_key(&previewed.node_id) => Previewing::No,
					_ => other_persistent.previewing,
				};

				*view.selection.undo = other_persistent.selection_undo_history.clone();
				*view.selection.redo = other_persistent.selection_redo_history.clone();
			}
		});

		self.document_metadata.document_to_viewport = other_interface.document_metadata.document_to_viewport;
	}

	pub fn set_transform(&mut self, transform: DAffine2, network_path: &[NodeId]) {
		let Some(mut network) = self.network_view_mut(network_path) else {
			log::error!("Could not get nested network in set_transform");
			return;
		};
		network.set_navigation_transform(transform);

		self.invalidate_import_export(network_path);
	}

	// This should be run whenever the pan ends, a zoom occurs, or the network is opened
	pub fn set_node_graph_width(&mut self, node_graph_width: f64, network_path: &[NodeId]) {
		let Some(mut network) = self.network_view_mut(network_path) else {
			log::error!("Could not get nested network in set_node_graph_width");
			return;
		};
		network.set_navigation_width(node_graph_width);

		self.invalidate_import_export(network_path);
	}

	pub fn vector_modify(&mut self, node_id: &NodeId, modification_types: &[VectorModificationType]) {
		let mut modified = false;
		self.edit_input_value(&InputConnector::node_at_index(*node_id, 1), &[], |value| {
			let TaggedValue::VectorModification(modification) = value else {
				log::error!("Path node {node_id} does not have a modification input");
				return false;
			};
			modification_types.iter().for_each(|modification_type| modification.modify(modification_type));
			modified = true;
			true
		});

		if modified {
			self.transaction_modified();
		}
	}

	/// Inserts a new export at insert index. If the insert index is -1 it is inserted at the end. The output_name is used by the encapsulating node.
	pub fn add_export(&mut self, default_value: TaggedValue, insert_index: isize, output_name: &str, network_path: &[NodeId]) {
		if self.rejects_write(network_path, "add_export") {
			return;
		}
		let inserted_index = if insert_index == -1 { self.number_of_exports(network_path) } else { insert_index as usize };
		if !self.insert_export_slot(network_path, inserted_index, NodeInput::value(default_value, true), output_name.to_string(), String::new()) {
			return;
		}
		self.clear_encapsulating_reference(network_path);

		self.transaction_modified();

		// Update the export ports and outward wires for the current network
		self.invalidate_import_export(network_path);
		self.unload_outward_wires(network_path);

		let mut affects_document_structure = false;
		for (encapsulating_path, parent_id) in self.encapsulating_nodes(network_path) {
			// Set the parent node to be a non layer if it is no longer eligible to be a layer
			if !self.is_eligible_to_be_layer(&parent_id, &encapsulating_path) && self.is_layer(&parent_id, &encapsulating_path) {
				self.set_to_node_or_layer(&parent_id, &encapsulating_path, false);
			}

			// Update the outward wires for all nodes in the encapsulating network
			if let Some(encapsulating_transient) = self.network_transient_mut(&encapsulating_path) {
				encapsulating_transient.outward_wires.unload();
			}

			// An export inserted as the first or second output of a node in the document network may have affected the document metadata structure
			affects_document_structure |= encapsulating_path.is_empty() && inserted_index <= 1;
		}
		if affects_document_structure {
			self.load_structure();
		}
	}

	/// Inserts a new input at insert index. If the insert index is -1 it is inserted at the end. The input_name is used by the encapsulating node.
	pub fn add_import(&mut self, default_value: TaggedValue, exposed: bool, insert_index: isize, input_name: &str, input_description: &str, network_path: &[NodeId]) {
		if self.rejects_write(network_path, "add_import") {
			return;
		}
		let encapsulating_nodes = self.encapsulating_nodes(network_path);
		let Some((first_path, first_node_id)) = encapsulating_nodes.first() else {
			log::error!("Cannot add import for document network");
			return;
		};

		let inserted_index = if insert_index == -1 {
			self.number_of_inputs(first_node_id, first_path)
		} else {
			insert_index as usize
		};
		if !self.insert_import_slot(network_path, inserted_index, NodeInput::value(default_value, exposed), (input_name, input_description).into()) {
			return;
		}
		self.clear_encapsulating_reference(network_path);

		self.transaction_modified();

		let mut affects_document_structure = false;
		for (encapsulating_network_path, node_id) in &encapsulating_nodes {
			// Set the node to be a non layer if it is no longer eligible to be a layer
			if !self.is_eligible_to_be_layer(node_id, encapsulating_network_path) && self.is_layer(node_id, encapsulating_network_path) {
				self.set_to_node_or_layer(node_id, encapsulating_network_path, false);
			}

			// Update the metadata for the encapsulating node
			self.unload_outward_wires(encapsulating_network_path);
			affects_document_structure |= encapsulating_network_path.is_empty() && inserted_index <= 1;
		}
		if affects_document_structure {
			self.load_structure();
		}

		// Unload the metadata for the nested network
		self.unload_outward_wires(network_path);
		self.invalidate_import_export(network_path);
	}

	/// Disconnects every wire fed by the given import within the network. Returns false without mutating if the import's wires cannot be resolved.
	pub(crate) fn disconnect_import_wires(&mut self, import_index: usize, network_path: &[NodeId]) -> bool {
		self.disconnect_output_wires(&OutputConnector::Import(import_index), network_path)
	}

	/// Disconnects every wire fed by the given output within the network. Returns false without mutating if the output's wires cannot be resolved.
	pub(crate) fn disconnect_output_wires(&mut self, output_connector: &OutputConnector, network_path: &[NodeId]) -> bool {
		let Some(downstream_connections) = self.with_outward_wires(network_path, |outward_wires| outward_wires.get(output_connector).cloned()) else {
			log::error!("Could not get outward wires in disconnect_output_wires");
			return false;
		};
		let Some(downstream_connections) = downstream_connections else {
			log::error!("Could not get downstream connections for {output_connector:?} in disconnect_output_wires");
			return false;
		};
		for downstream_connection in downstream_connections {
			self.disconnect_input(&downstream_connection, network_path);
		}

		true
	}

	/// Refreshes the metadata invalidated when the encapsulating node's signature changes, demoting it from a layer if it is no longer eligible.
	fn finish_signature_edit(&mut self, parent_id: NodeId, encapsulating_network_path: &[NodeId], network_path: &[NodeId]) {
		// Update the metadata for the encapsulating node
		self.unload_outward_wires(encapsulating_network_path);
		if !self.is_eligible_to_be_layer(&parent_id, encapsulating_network_path) && self.is_layer(&parent_id, encapsulating_network_path) {
			self.set_to_node_or_layer(&parent_id, encapsulating_network_path, false);
		}
		if encapsulating_network_path.is_empty() {
			self.load_structure();
		}

		// Unload the metadata for the nested network
		self.unload_outward_wires(network_path);
		self.invalidate_import_export(network_path);
	}

	// First disconnects the export, then removes it
	pub fn remove_export(&mut self, export_index: usize, network_path: &[NodeId]) {
		if self.rejects_write(network_path, "remove_export") {
			return;
		}
		let encapsulating_nodes = self.encapsulating_nodes(network_path);
		if encapsulating_nodes.is_empty() {
			log::error!("Cannot remove export for document network");
			return;
		}

		// Disconnect the removed export, and handle connections to each node which had its output removed
		self.disconnect_input(&InputConnector::Export(export_index), network_path);
		for (encapsulating_network_path, parent_id) in &encapsulating_nodes {
			let number_of_outputs = self.number_of_outputs(parent_id, encapsulating_network_path);
			for shifted_export in export_index..number_of_outputs {
				let Some(encapsulating_outward_wires) = self.outward_wires(encapsulating_network_path) else {
					log::error!("Could not get outward wires in remove_export");
					return;
				};
				let Some(downstream_connections_for_shifted_export) = encapsulating_outward_wires.get(&OutputConnector::node(*parent_id, shifted_export)).cloned() else {
					log::error!("Could not get downstream connections for shifted export in remove_export");
					return;
				};
				for downstream_connection in downstream_connections_for_shifted_export {
					self.disconnect_input(&downstream_connection, encapsulating_network_path);
					if shifted_export != export_index {
						self.create_wire(&OutputConnector::node(*parent_id, shifted_export - 1), &downstream_connection, encapsulating_network_path);
					}
				}
			}
			self.remove_orphaned_dots(encapsulating_network_path);
		}
		self.remove_orphaned_dots(network_path);

		if self.remove_export_slot(network_path, export_index).is_none() {
			return;
		}
		self.clear_encapsulating_reference(network_path);

		self.transaction_modified();

		for (encapsulating_network_path, parent_id) in &encapsulating_nodes {
			self.finish_signature_edit(*parent_id, encapsulating_network_path, network_path);
		}
	}

	// First disconnects the import, then removes it
	pub fn remove_import(&mut self, import_index: usize, network_path: &[NodeId]) {
		if self.rejects_write(network_path, "remove_import") {
			return;
		}
		let encapsulating_nodes = self.encapsulating_nodes(network_path);
		let Some((first_path, first_parent_id)) = encapsulating_nodes.first() else {
			log::error!("Cannot remove import for document network");
			return;
		};

		let number_of_inputs = self.number_of_inputs(first_parent_id, first_path);
		let Some(outward_wires) = self.outward_wires(network_path) else {
			log::error!("Could not get outward wires in remove_import");
			return;
		};
		let mut new_import_mapping = Vec::new();
		for i in (import_index + 1)..number_of_inputs {
			let Some(outward_wires_for_import) = outward_wires.get(&OutputConnector::Import(i)).cloned() else {
				log::error!("Could not get outward wires for import in remove_import");
				return;
			};
			for upstream_input_wire in outward_wires_for_import {
				new_import_mapping.push((OutputConnector::Import(i - 1), upstream_input_wire));
			}
		}

		// Disconnect all upstream connections, aborting before any mutation if the import's wires cannot be resolved
		if !self.disconnect_import_wires(import_index, network_path) {
			return;
		}
		// Shift inputs connected to imports at a higher index down one
		for (output_connector, input_wire) in new_import_mapping {
			self.create_wire(&output_connector, &input_wire, network_path);
		}
		// Each subgraph node's input for the import goes too, along with the wire feeding it
		for (encapsulating_network_path, parent_id) in &encapsulating_nodes {
			self.disconnect_input(&InputConnector::node_at_index(*parent_id, import_index), encapsulating_network_path);
			self.remove_orphaned_dots(encapsulating_network_path);
		}
		self.remove_orphaned_dots(network_path);

		if self.remove_import_slot(network_path, import_index).is_none() {
			return;
		}
		self.clear_encapsulating_reference(network_path);

		self.transaction_modified();

		for (encapsulating_network_path, parent_id) in &encapsulating_nodes {
			self.finish_signature_edit(*parent_id, encapsulating_network_path, network_path);
		}
	}

	/// The end index is before the export is removed, so moving to the end is the length of the current exports
	pub fn reorder_export(&mut self, start_index: usize, mut end_index: usize, network_path: &[NodeId]) {
		if self.rejects_write(network_path, "reorder_export") {
			return;
		}
		let encapsulating_nodes = self.encapsulating_nodes(network_path);
		if encapsulating_nodes.is_empty() {
			log::error!("Could not reorder export for document network");
			return;
		}

		if end_index > start_index {
			end_index -= 1;
		}
		if end_index == start_index || !self.move_export_slot(network_path, start_index, end_index) {
			return;
		}
		self.clear_encapsulating_reference(network_path);

		self.transaction_modified();

		// An export is an output of each encapsulating node, so its wires live in the encapsulating networks
		for (encapsulating_network_path, parent_id) in &encapsulating_nodes {
			self.unload_outward_wires(encapsulating_network_path);

			let last_output_index = self.number_of_outputs(parent_id, encapsulating_network_path) - 1;
			self.reindex_downstream_wires(encapsulating_network_path, |index| OutputConnector::node(*parent_id, index), last_output_index, start_index, end_index);
		}

		self.unload_outward_wires(network_path);
		self.invalidate_import_export(network_path);
	}

	/// The end index is before the import is removed, so moving to the end is the length of the current imports
	pub fn reorder_import(&mut self, start_index: usize, mut end_index: usize, network_path: &[NodeId]) {
		if self.rejects_write(network_path, "reorder_import") {
			return;
		}
		let encapsulating_nodes = self.encapsulating_nodes(network_path);
		if encapsulating_nodes.is_empty() {
			log::error!("Could not reorder import for document network");
			return;
		}

		if end_index > start_index {
			end_index -= 1;
		}
		if end_index == start_index || !self.move_import_slot(network_path, start_index, end_index) {
			return;
		}
		self.clear_encapsulating_reference(network_path);

		self.transaction_modified();

		// An import is an input of each encapsulating node, so moving it moves those nodes' ports
		for (encapsulating_network_path, _) in &encapsulating_nodes {
			self.unload_outward_wires(encapsulating_network_path);
		}

		// The wires an import feeds live in the network the import belongs to
		let last_import_index = self.number_of_imports(network_path) - 1;
		self.reindex_downstream_wires(network_path, OutputConnector::Import, last_import_index, start_index, end_index);

		self.unload_outward_wires(network_path);
		self.invalidate_import_export(network_path);
	}

	/// Rewires every downstream connection so it follows the slot it was pointing at, after the slot at
	/// `start_index` moved to `end_index` within `0..=last_index`. `output_connector` names one slot's
	/// output within `network_path`, which is the network holding the wires.
	fn reindex_downstream_wires(&mut self, network_path: &[NodeId], output_connector: impl Fn(usize) -> OutputConnector, last_index: usize, start_index: usize, end_index: usize) {
		let Some(moved_connections) = self.downstream_connections(&output_connector(start_index), network_path) else {
			return;
		};

		// Slots above the one that moved close the gap it left behind
		for shifted_index in (start_index + 1)..=last_index {
			let Some(connections) = self.downstream_connections(&output_connector(shifted_index), network_path) else {
				return;
			};
			self.rewire_downstream(connections, &output_connector(shifted_index - 1), network_path);
		}

		// Slots at or above the destination open a gap for it
		for shifted_index in (end_index..last_index).rev() {
			let Some(connections) = self.downstream_connections(&output_connector(shifted_index), network_path) else {
				return;
			};
			self.rewire_downstream(connections, &output_connector(shifted_index + 1), network_path);
		}

		// Last, so neither shift above can land on the moved slot's own connections
		self.rewire_downstream(moved_connections, &output_connector(end_index), network_path);
	}

	/// The inputs fed by `output_connector`, or `None` if the network's outward wires do not name it.
	fn downstream_connections(&mut self, output_connector: &OutputConnector, network_path: &[NodeId]) -> Option<Vec<InputConnector>> {
		let connections = self.outward_wires(network_path).and_then(|outward_wires| outward_wires.get(output_connector)).cloned();
		if connections.is_none() {
			log::error!("Could not get outward wires for {output_connector:?} in network {network_path:?}");
		}
		connections
	}

	/// Moves each given downstream connection onto `output_connector`.
	pub(super) fn rewire_downstream(&mut self, downstream_connections: Vec<InputConnector>, output_connector: &OutputConnector, network_path: &[NodeId]) {
		for downstream_connection in downstream_connections {
			self.disconnect_input(&downstream_connection, network_path);
			self.create_wire(output_connector, &downstream_connection, network_path);
		}
	}

	/// Gives the node its own copy of the network it shares with other nodes, returning whether it had one to copy.
	pub fn make_unique(&mut self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		let forked = self.fork_definition(NodeLocator::new(*node_id, network_path)).is_some();
		if forked {
			self.transaction_modified();
		}
		forked
	}

	/// Replaces the implementation and corresponding metadata.
	pub fn replace_implementation(&mut self, node_id: &NodeId, network_path: &[NodeId], new_template: &mut NodeTemplate) {
		let (new_implementation, new_network_metadata) = std::mem::take(&mut new_template.implementation).into_parts();
		let old_output_count = self.number_of_outputs(node_id, network_path);

		self.replace_node_implementation(NodeLocator::new(*node_id, network_path), new_implementation, new_network_metadata);

		let new_output_count = self.number_of_outputs(node_id, network_path);
		self.update_outward_wires_for_outputs(network_path, node_id, old_output_count, new_output_count);
	}

	/// Replaces the inputs and corresponding metadata.
	pub fn replace_inputs(&mut self, node_id: &NodeId, network_path: &[NodeId], new_template: &mut NodeTemplate) -> Option<Vec<NodeInput>> {
		let new_inputs = std::mem::take(&mut new_template.inputs);
		let new_input_metadata = std::mem::take(&mut new_template.input_metadata);

		let chain_input_index = if self.is_layer(node_id, network_path) { LAYER_SECONDARY_INPUT_INDEX } else { PRIMARY_INPUT_INDEX };
		let disconnected_chain_node = self
			.document_node(node_id, network_path)
			.and_then(|node| node.inputs.get(chain_input_index))
			.filter(|old_input| new_inputs.get(chain_input_index) != Some(*old_input))
			.and_then(|old_input| match old_input {
				NodeInput::Node {
					node_id: upstream_node_id,
					output_index: PRIMARY_OUTPUT_INDEX,
					..
				} => Some(*upstream_node_id),
				_ => None,
			})
			.filter(|upstream_node_id| self.is_chain(upstream_node_id, network_path));
		if let Some(upstream_node_id) = disconnected_chain_node {
			self.unchain_upstream(&upstream_node_id, network_path);
		}

		// The nodes losing or gaining this node as a reader stay where they are drawn
		let rewired_upstream_positions: Vec<(NodeId, IVec2)> = self
			.document_node(node_id, network_path)
			.map(|node| {
				(0..node.inputs.len().max(new_inputs.len()))
					.filter(|index| node.inputs.get(*index) != new_inputs.get(*index))
					.flat_map(|index| [node.inputs.get(index), new_inputs.get(index)])
					.flatten()
					.filter_map(NodeInput::as_node)
					.collect::<HashSet<_>>()
			})
			.unwrap_or_default()
			.into_iter()
			.filter_map(|upstream_node_id| Some((upstream_node_id, self.position(&upstream_node_id, network_path)?)))
			.collect();

		let Some(mut node) = self.node_interface_mut(NodeLocator::new(*node_id, network_path)) else {
			log::error!("Could not get node {node_id} in replace_inputs");
			return None;
		};
		let old_inputs = node.replace_inputs(new_inputs.clone(), new_input_metadata);

		self.update_outward_wires_for_inputs(network_path, node_id, &old_inputs, &new_inputs);

		for (upstream_node_id, position) in &rewired_upstream_positions {
			self.pin_relative_node_without_readers(upstream_node_id, *position, network_path);
		}
		let still_relative: Vec<(NodeId, IVec2)> = rewired_upstream_positions.into_iter().filter(|(node_id, _)| self.is_relative(node_id, network_path)).collect();
		self.place_all_at(&still_relative, network_path);

		Some(old_inputs)
	}

	/// Used when opening an old document to give the interface of the subgraph a node names one metadata entry per input.
	pub fn validate_input_metadata(&mut self, node_id: &NodeId, node: &DocumentNode, network_path: &[NodeId]) {
		let number_of_inputs = node.inputs.len();
		let definition = self.reference(node_id, network_path).as_ref().and_then(resolve_document_node_type);

		let Some(mut node_entry) = self.node_mut_unforked(NodeLocator::new(*node_id, network_path)) else {
			return;
		};
		node_entry.pad_input_metadata(number_of_inputs, |input_index| {
			definition.and_then(|definition| definition.node_template.input_metadata.get(input_index).cloned())
		});
	}

	// When opening an old document to ensure the output names match the number of exports
	pub fn validate_output_names(&mut self, node_id: &NodeId, node: &DocumentNode, network_path: &[NodeId]) {
		let Some(network) = self.document_network().implementation_network(&node.implementation) else {
			return;
		};
		let number_of_exports = network.exports.len();

		let Some(mut node) = self.node_mut_unforked(NodeLocator::new(*node_id, network_path)) else {
			log::error!("Could not get node {node_id} in validate_output_names");
			return;
		};
		node.resize_output_names(number_of_exports);
	}

	/// Used when opening a `.graphite` document to update the descriptions in the interface of the subgraph a node names: "TODO" input descriptions take
	/// the definition's text (or become empty where the node no longer matches it), and a subgraph saved without any output descriptions takes the definition's.
	pub fn validate_descriptions(&mut self, node_id: &NodeId, node: &DocumentNode, network_path: &[NodeId]) {
		let definition_template = self
			.reference(node_id, network_path)
			.as_ref()
			.and_then(resolve_document_node_type)
			.map(|definition| &definition.node_template);

		let definition_input_metadata = definition_template
			.map(|template| &template.input_metadata)
			.filter(|input_metadata| input_metadata.len() == node.inputs.len());
		let input_descriptions: Vec<(usize, String)> = (0..node.inputs.len())
			.filter(|&index| {
				let stored_metadata = self.persistent_input_metadata(node_id, index, network_path);
				stored_metadata.is_some_and(|metadata| metadata.input_description.trim().eq_ignore_ascii_case("TODO"))
			})
			.map(|index| {
				let description = definition_input_metadata.and_then(|input_metadata| input_metadata.get(index));
				(index, description.map(|metadata| metadata.persistent_metadata.input_description.clone()).unwrap_or_default())
			})
			.collect();

		// An emptied description keeps its slot, so only a node saved before it had output descriptions stores none at all
		let has_output_descriptions = |output_descriptions: &[String]| output_descriptions.iter().any(|description| !description.is_empty());
		let stores_output_descriptions = self
			.view(network_path)
			.ok()
			.and_then(|view| view.output_descriptions(node_id).ok())
			.is_some_and(|output_descriptions| !output_descriptions.is_empty());
		let output_descriptions = definition_template
			.filter(|template| has_output_descriptions(&template.output_descriptions) && !stores_output_descriptions)
			.filter(|template| template.output_names.len() == self.number_of_outputs(node_id, network_path))
			.map(|template| template.output_descriptions.clone());

		let Some(mut node_entry) = self.node_mut_unforked(NodeLocator::new(*node_id, network_path)) else {
			return;
		};
		for (index, description) in input_descriptions {
			node_entry.set_input_description(index, description);
		}
		if let Some(output_descriptions) = output_descriptions {
			node_entry.set_output_descriptions(output_descriptions);
		}
	}

	/// Keep metadata in sync with the new implementation if this is used by anything other than the upgrade scripts.
	/// Only works with network nodes. Proto nodes use their ID as the reference.
	pub fn set_reference(&mut self, node_id: &NodeId, network_path: &[NodeId], reference_name: Option<String>) {
		let nested_path = [network_path, &[*node_id]].concat();
		let Some(mut network) = self.network_mut(&nested_path) else {
			log::error!("Could not get the network of node {node_id} in set_reference");
			return;
		};
		network.set_reference(reference_name);
	}

	/// Keep metadata in sync with the new implementation if this is used by anything other than the upgrade scripts
	pub fn set_call_argument(&mut self, node_id: &NodeId, network_path: &[NodeId], call_argument: Type) {
		let Some(mut node) = self.node_mut(NodeLocator::new(*node_id, network_path)) else {
			log::error!("Could not get node {node_id} in set_call_argument");
			return;
		};
		node.set_call_argument(call_argument);
	}

	/// Lightweight version of `set_input` for bulk import operations.
	/// Directly sets the input without `is_acyclic` checks, `load_structure`, position conversions,
	/// or per-node cache invalidation. Call `load_structure` once after all import wiring is complete.
	pub fn set_input_for_import(&mut self, input_connector: &InputConnector, new_input: NodeInput, network_path: &[NodeId]) {
		if matches!(input_connector, InputConnector::Export(_)) && matches!(new_input, NodeInput::Import { .. }) {
			log::error!("Cannot connect a network to an export, see https://github.com/GraphiteEditor/Graphite/issues/1762");
			return;
		}

		let Some(old_input) = self.set_input_slot(input_connector, network_path, new_input.clone()) else {
			return;
		};

		self.transaction_modified();
		self.update_outward_wires(network_path, input_connector, &old_input, &new_input);
	}

	pub fn set_input(&mut self, input_connector: &InputConnector, new_input: NodeInput, network_path: &[NodeId]) {
		if matches!(input_connector, InputConnector::Export(_)) && matches!(new_input, NodeInput::Import { .. }) {
			// TODO: Add support for flattening NodeInput::Import exports in flatten_with_fns https://github.com/GraphiteEditor/Graphite/issues/1762
			log::error!("Cannot connect a network to an export, see https://github.com/GraphiteEditor/Graphite/issues/1762");
			return;
		}
		let Some(previous_input) = self.input_from_connector(input_connector, network_path).cloned() else {
			log::error!("Could not get previous input in set_input");
			return;
		};

		// Only a node connection can close a loop, and the check has to run before any side effect does
		if matches!(new_input, NodeInput::Node { .. }) && self.would_create_cycle(input_connector, &new_input, network_path) {
			return;
		}

		// Rewiring one node connection to another runs the disconnect side effects first
		if matches!(previous_input, NodeInput::Node { .. }) && matches!(new_input, NodeInput::Node { .. }) {
			self.disconnect_input(input_connector, network_path);
			self.set_input(input_connector, new_input, network_path);
			return;
		}

		// A chain positions its nodes relative to the layer they feed, so either end of the rewire
		// leaving that layer breaks the chain it belonged to
		for chain_input in [&previous_input, &new_input] {
			if let NodeInput::Node { node_id: chain_node_id, .. } = chain_input
				&& self.is_chain(chain_node_id, network_path)
			{
				self.unchain_upstream(chain_node_id, network_path);
			}
		}

		// The nodes gaining or losing this reader stay where they are drawn, even if it was or becomes the reader they are placed from
		let drawn_before: Vec<(NodeId, IVec2)> = [&previous_input, &new_input]
			.into_iter()
			.filter_map(NodeInput::as_node)
			.filter(|node_id| self.is_relative(node_id, network_path))
			.filter_map(|node_id| Some((node_id, self.position(&node_id, network_path)?)))
			.collect();
		let hidden = [&previous_input, &new_input]
			.into_iter()
			.filter_map(NodeInput::as_node)
			.filter(|node_id| !self.is_drawn(node_id, network_path));
		let drawn_behind_hidden = self.positions(hidden.flat_map(|hidden| self.drawn_sources(hidden, network_path)), network_path);

		if let NodeInput::Node { node_id: upstream_node_id, .. } = &previous_input {
			self.pin_relative_node_losing_its_readers(upstream_node_id, input_connector, network_path);
		}

		let Some(old_input) = self.set_input_slot(input_connector, network_path, new_input.clone()) else {
			return;
		};
		if old_input == new_input {
			return;
		}

		// Read after the write so a node the write disconnected reports where it comes to rest.
		// `position` can crash on a cyclic graph (#3227), which the check above has ruled out.
		let disconnected_upstream = match &previous_input {
			NodeInput::Node { node_id, .. } => self.position(node_id, network_path).map(|position| (*node_id, position)),
			_ => None,
		};

		self.transaction_modified();

		// A dot that lost a wire, whether the one feeding it or one it feeds, is left for `remove_orphaned_dots` to judge once the operation is done
		let dot_losing_its_feed = input_connector
			.node_id()
			.filter(|node_id| matches!(old_input, NodeInput::Node { .. } | NodeInput::Import { .. }) && self.is_wire_part(node_id, network_path))
			.map(|dot| (dot, DotSide::Incoming));
		let dot_losing_a_consumer = old_input
			.as_node()
			.filter(|upstream_id| self.is_wire_part(upstream_id, network_path))
			.map(|dot| (dot, DotSide::Outgoing));
		for lost_wire in dot_losing_its_feed.into_iter().chain(dot_losing_a_consumer) {
			self.dots_that_lost_a_wire.entry(network_path.to_vec()).or_default().insert(lost_wire);
		}

		// A node that no longer satisfies the layer shape is shown as a node instead
		let layer_node_path = match input_connector {
			InputConnector::Node { node_id, .. } => Some((node_id, network_path)),
			InputConnector::Export(_) => network_path.split_last(),
		};
		if let Some((layer_id, layer_path)) = layer_node_path
			&& !self.is_eligible_to_be_layer(layer_id, layer_path)
			&& self.is_layer(layer_id, layer_path)
		{
			self.set_to_node_or_layer(layer_id, layer_path, false);
		}

		// A no-op unless one of the two inputs is a wire
		self.update_outward_wires(network_path, input_connector, &old_input, &new_input);

		let still_relative: Vec<(NodeId, IVec2)> = drawn_before.into_iter().filter(|(node_id, _)| self.is_relative(node_id, network_path)).collect();
		self.place_all_at(&still_relative, network_path);
		self.place_all_at(&drawn_behind_hidden, network_path);

		match (&old_input, &new_input) {
			(NodeInput::Value { exposed: old_exposed, .. }, NodeInput::Value { exposed: new_exposed, .. }) => match input_connector {
				// Exposing or hiding a value input changes the node's port count
				InputConnector::Node { node_id, .. } if old_exposed != new_exposed => {
					// A nested network draws its interior ports from the encapsulating node's inputs
					if matches!(self.implementation(node_id, network_path), Some(DocumentNodeImplementation::Definition(_))) {
						let nested_path = [network_path, &[*node_id]].concat();
						self.invalidate_import_export(&nested_path);
					}
				}
				InputConnector::Node { .. } => {}
				InputConnector::Export(_) => self.invalidate_import_export(network_path),
			},

			(_, NodeInput::Node { node_id: upstream_node_id, .. }) => {
				self.reload_structure_if_affected(input_connector, network_path);

				if !self.reposition_connected_upstream(upstream_node_id, input_connector, network_path) {
					return;
				}

				// Altering an export may move the connectors, so the ports have to be refreshed
				if matches!(input_connector, InputConnector::Export(_)) {
					self.unload_import_export_ports(network_path);
				}
				self.try_set_upstream_to_chain(input_connector, network_path);
			}

			// A node was disconnected
			(NodeInput::Node { .. }, NodeInput::Value { .. } | NodeInput::Scope { .. } | NodeInput::Import { .. }) => {
				if let Some((old_upstream_node_id, previous_position)) = disconnected_upstream
					&& !self.reposition_disconnected_upstream(&old_upstream_node_id, previous_position, network_path)
				{
					return;
				}

				self.reload_structure_if_affected(input_connector, network_path);
			}

			_ => {}
		}
	}

	/// Whether writing `new_input` at `input_connector` would leave the network cyclic.
	///
	/// Asked of the network as it stands, with the proposed input substituted only while the question is
	/// answered, so nothing is written. An input that is not there reports `true`, so the caller abandons
	/// a write that would fail anyway.
	///
	/// Writing an export can never close a cycle, since nothing takes an export as its input.
	fn would_create_cycle(&self, input_connector: &InputConnector, new_input: &NodeInput, network_path: &[NodeId]) -> bool {
		let InputConnector::Node { node_id, input_index } = input_connector else { return false };

		let Some(network) = self.nested_network(network_path) else {
			log::error!("Could not get nested network in would_create_cycle");
			return true;
		};
		if self.input_from_connector(input_connector, network_path).is_none() {
			log::error!("Could not get input in would_create_cycle");
			return true;
		}

		!network.is_acyclic_with(Some((*node_id, *input_index, new_input)))
	}

	/// Rebuilds the layer tree when a change to the document network could have moved a layer within it:
	/// its first export, or the first or second input of a node that reaches that export.
	fn reload_structure_if_affected(&mut self, input_connector: &InputConnector, network_path: &[NodeId]) {
		if !network_path.is_empty() {
			return;
		}

		let affects_structure = match input_connector {
			InputConnector::Export(export_index) => *export_index == 0,
			InputConnector::Node { node_id, input_index } => *input_index <= 1 && self.connected_to_output(node_id, network_path),
		};
		if affects_structure {
			self.load_structure();
		}
	}

	/// Ensure network metadata, positions, and other metadata is kept in sync
	pub fn disconnect_input(&mut self, input_connector: &InputConnector, network_path: &[NodeId]) {
		let Some(current_input) = self.input_from_connector(input_connector, network_path).cloned() else {
			log::error!("Could not get current input in disconnect_input");
			return;
		};
		// Only disconnect inputs that are actual wire connections (Node or Import)
		if !matches!(current_input, NodeInput::Node { .. } | NodeInput::Import { .. }) {
			return;
		}

		if let NodeInput::Node {
			node_id: upstream_node_id,
			output_index,
			..
		} = &current_input
		{
			if self.is_chain(upstream_node_id, network_path) {
				self.unchain_upstream(upstream_node_id, network_path);
			}
			// If the node upstream from the disconnected input has an outward wire to the bottom of a layer, set it back to stack positioning
			if self.is_layer(upstream_node_id, network_path) {
				let Some(outward_wires) = self
					.outward_wires(network_path)
					.and_then(|outward_wires| outward_wires.get(&OutputConnector::node(*upstream_node_id, *output_index)))
				else {
					log::error!("Could not get outward wires in disconnect_input");
					return;
				};
				let mut other_outward_wires = outward_wires.iter().filter(|outward_wire| *outward_wire != input_connector);
				if let Some(other_outward_wire) = other_outward_wires.next().cloned()
					&& other_outward_wires.next().is_none()
					&& let InputConnector::Node {
						node_id: downstream_node_id,
						input_index,
					} = other_outward_wire
					&& self.is_layer(&downstream_node_id, network_path)
					&& input_index == 0
				{
					self.set_stack_position_calculated_offset(upstream_node_id, &downstream_node_id, network_path);
				}
			}
		}

		let tagged_value = self.tagged_value_from_input(input_connector, network_path);

		let value_input = NodeInput::value(tagged_value, true);

		self.set_input(input_connector, value_input, network_path);
	}

	/// Wires the output into the input, as [`Self::create_wires`] does.
	pub fn create_wire(&mut self, output_connector: &OutputConnector, input_connector: &InputConnector, network_path: &[NodeId]) {
		self.create_wires(output_connector, &[*input_connector], network_path);
	}

	/// Wires the output into each input. Wires from an import into exports run through one new redirect dot that fans out to them,
	/// since a network needs at least one node in it to pass an import out (https://github.com/GraphiteEditor/Graphite/issues/1762).
	pub fn create_wires(&mut self, output_connector: &OutputConnector, input_connectors: &[InputConnector], network_path: &[NodeId]) {
		let (exports_fed_by_import, direct_inputs): (Vec<_>, Vec<_>) = input_connectors
			.iter()
			.copied()
			.partition(|input_connector| matches!((output_connector, input_connector), (OutputConnector::Import(_), InputConnector::Export(_))));

		let input = match output_connector {
			OutputConnector::Node { node_id, output_index } => NodeInput::node(*node_id, *output_index),
			OutputConnector::Import(import_index) => NodeInput::Import {
				import_type: graph_craft::generic!(T),
				import_index: *import_index,
			},
		};
		for input_connector in &direct_inputs {
			self.set_input(input_connector, input.clone(), network_path);
		}

		if !exports_fed_by_import.is_empty() {
			self.create_wires_through_dot(output_connector, &exports_fed_by_import, network_path);
		}
	}

	/// Wires the output into the inputs through one new redirect dot placed midway between them, which fans out to the inputs.
	fn create_wires_through_dot(&mut self, output_connector: &OutputConnector, input_connectors: &[InputConnector], network_path: &[NodeId]) {
		let output_center = self.output_position(output_connector, network_path);
		let input_centers = input_connectors
			.iter()
			.map(|input_connector| self.input_position(input_connector, network_path))
			.collect::<Option<Vec<_>>>();
		let center = match output_center.zip(input_centers) {
			Some((output_center, input_centers)) => {
				let inputs_center = input_centers.iter().sum::<DVec2>() / input_centers.len() as f64;
				((output_center + inputs_center) / 2. / GRID_SIZE as f64).round().as_ivec2()
			}
			None => {
				log::error!("Could not get the connector positions to place the dot between in create_wires_through_dot");
				IVec2::ZERO
			}
		};

		self.insert_dot(NodeId::new(), center, output_connector, input_connectors, network_path);
	}

	pub fn append_wire(&mut self, output_connector: &OutputConnector, input_connector: &InputConnector, network_path: &[NodeId]) {
		let wires = self.input_wires(input_connector, network_path);
		if wires.iter().any(|wire| self.upstream_output_connector(wire, network_path) == Some(*output_connector)) {
			return;
		}
		let last = wires.last().copied();
		let Some((last, source)) = last.and_then(|last| Some((last, self.input_from_connector(&last, network_path)?.clone()))) else {
			self.create_wire(output_connector, input_connector, network_path);
			return;
		};
		if let OutputConnector::Node { node_id, output_index } = output_connector
			&& self.would_create_cycle(&last, &NodeInput::node(*node_id, *output_index), network_path)
		{
			return;
		}
		let Some(definition) = resolve_proto_node_type(variadic_extend::IDENTIFIER) else {
			log::error!("Could not resolve the Variadic Extend node to append a wire");
			return;
		};

		let node_id = NodeId::new();
		self.insert_node(node_id, definition.default_node_template(), network_path);
		self.set_input_for_import(&InputConnector::node(node_id, variadic_extend::BaseInput), source, network_path);
		self.set_input_for_import(&last, NodeInput::node(node_id, 0), network_path);
		self.create_wire(output_connector, &InputConnector::node(node_id, variadic_extend::NewInput), network_path);
	}

	pub fn remove_wire(&mut self, input_connector: &InputConnector, item: usize, network_path: &[NodeId]) {
		let Some(wire) = self.input_wires(input_connector, network_path).get(item).copied() else { return };
		self.disconnect_input(&wire, network_path);
		self.remove_orphaned_dots(network_path);
	}

	// TODO: Eventually remove this document upgrade code
	// TODO: This un-ships variadic inputs from user documents saved on dev between the feature landing (2026-12-19) and being disabled (2026-12-21)
	/// Leaves only the last wire into each input fed by several, as if each wire had replaced the one before it.
	pub fn drop_all_but_last_wires(&mut self) {
		let variadic_extends = self
			.document_network()
			.recursive_nodes()
			.filter(|(_, node, _)| matches!(&node.implementation, DocumentNodeImplementation::ProtoNode(identifier) if *identifier == variadic_extend::IDENTIFIER))
			.map(|(node_id, _, network_path)| (*node_id, network_path))
			.collect::<Vec<_>>();

		// Removing the hidden node left with one wire passes that wire on to the input it fed
		for (node_id, network_path) in variadic_extends {
			self.disconnect_input(&InputConnector::node(node_id, variadic_extend::BaseInput), &network_path);
			self.remove_orphaned_dots(&network_path);
		}
	}

	/// Splits the wire feeding the input with a new redirect dot centered on a grid point.
	pub fn insert_dot_on_wire(&mut self, dot: NodeId, input_connector: &InputConnector, center: IVec2, network_path: &[NodeId]) {
		let Some(upstream_output) = self.upstream_output_connector(input_connector, network_path) else {
			return;
		};

		self.insert_dot(dot, center, &upstream_output, &[*input_connector], network_path);
	}

	/// Runs every wire leaving the output that a redirect dot can bend through a new dot centered on a grid point, so they fan out from the dot instead.
	pub fn insert_dot_on_output(&mut self, dot: NodeId, output_connector: &OutputConnector, center: IVec2, network_path: &[NodeId]) {
		let fed_inputs = self.inputs_fed_through_bendable_wires(output_connector, network_path);
		if !fed_inputs.is_empty() {
			self.insert_dot(dot, center, output_connector, &fed_inputs, network_path);
		}
	}

	/// Inserts a new redirect dot centered on a grid point, fed by the output and feeding the inputs.
	fn insert_dot(&mut self, dot: NodeId, center: IVec2, output_connector: &OutputConnector, fed_inputs: &[InputConnector], network_path: &[NodeId]) {
		let Some(passthrough_definition) = resolve_proto_node_type(graphene_std::ops::passthrough::IDENTIFIER) else {
			log::error!("Could not resolve the Passthrough node to insert a redirect dot");
			return;
		};

		// The dot's center sits a grid row below its position
		let mut dot_template = passthrough_definition.default_node_template();
		dot_template.node_type_metadata = NodeTypePersistentMetadata::node(center - IVec2::Y);
		self.insert_node(dot, dot_template, network_path);

		let upstream_node = output_connector.node_id();
		let upstream_position = upstream_node.and_then(|upstream_node| self.position(&upstream_node, network_path));

		self.create_wire(output_connector, &InputConnector::primary_input(dot), network_path);
		for fed_input in fed_inputs {
			self.create_wire(&OutputConnector::primary_output(dot), fed_input, network_path);
		}

		if let (Some(upstream_node), Some(upstream_position)) = (upstream_node, upstream_position) {
			self.keep_drawn_at(&upstream_node, upstream_position, network_path);
		}
	}

	/// Used to insert a group of nodes into the network
	pub fn insert_node_group(&mut self, nodes: Vec<(NodeId, NodeTemplate)>, new_ids: HashMap<NodeId, NodeId>, network_path: &[NodeId]) {
		for (old_node_id, mut node_template) in nodes {
			node_template = self.map_ids(node_template, &old_node_id, &new_ids, network_path);
			let node_id = *new_ids.get(&old_node_id).unwrap();
			self.insert_node_entry(NodeLocator::new(node_id, network_path), node_template);

			self.transaction_modified();
		}
		self.unload_outward_wires(network_path);

		let inserted = new_ids.values().filter(|node_id| self.is_variadic_extend(node_id, network_path));
		let unjudged = inserted.flat_map(|node_id| [(*node_id, DotSide::Incoming), (*node_id, DotSide::Outgoing)]).collect::<Vec<_>>();
		if !unjudged.is_empty() {
			self.dots_that_lost_a_wire.entry(network_path.to_vec()).or_default().extend(unjudged);
			self.remove_orphaned_dots(network_path);
		}
	}

	/// Used to insert a node template with no node/network inputs into the network and returns the a NodeTemplate with information from the previous node, if it existed.
	pub fn insert_node(&mut self, node_id: NodeId, node_template: NodeTemplate, network_path: &[NodeId]) -> Option<NodeTemplate> {
		let has_node_or_network_input = node_template
			.inputs
			.iter()
			.all(|input| !(matches!(input, NodeInput::Node { .. }) || matches!(input, NodeInput::Import { .. })));
		assert!(has_node_or_network_input, "Cannot insert node with node or network inputs. Use insert_node_group instead");

		let previous_entry = self.insert_node_entry(NodeLocator::new(node_id, network_path), node_template);

		// A node inserted over another changes what its ID is fed by, which is simplest to relearn from scratch
		if previous_entry.is_some() {
			self.unload_outward_wires(network_path);
		} else {
			let output_count = self.number_of_outputs(&node_id, network_path);
			self.update_outward_wires_for_outputs(network_path, &node_id, 0, output_count);
		}

		self.transaction_modified();

		previous_entry
	}

	/// Removes each redirect dot an edit left with nothing feeding it or nothing taking its output, since a dot is only a bend in a wire.
	/// Operations that can take a wire away end with this, since their steps (like disconnecting an input to reconnect it) can leave a dot briefly unwired.
	pub fn remove_orphaned_dots(&mut self, network_path: &[NodeId]) {
		let mut undeletable = HashSet::new();

		// Removing one dot takes the wire it shared with the next along a run of dots, which is then judged in turn
		while let Some(lost_wires) = self.dots_that_lost_a_wire.remove(network_path) {
			let orphans = lost_wires
				.into_iter()
				.filter(|(dot, side)| !undeletable.contains(dot) && self.is_orphaned_dot(dot, *side, network_path))
				.map(|(dot, _)| dot)
				.collect::<HashSet<_>>();
			if orphans.is_empty() {
				return;
			}

			for orphan in &orphans {
				self.bypass(orphan, network_path);
			}
			self.delete_nodes_leaving_dots(orphans.iter().copied().collect(), false, network_path);

			// A dot that failed to be deleted isn't judged again, so this always comes to an end
			undeletable.extend(
				orphans
					.into_iter()
					.filter(|dot| self.nested_network(network_path).is_some_and(|network| network.nodes.contains_key(dot))),
			);
		}
	}

	fn bypass(&mut self, node_id: &NodeId, network_path: &[NodeId]) {
		let wired = |input: &&NodeInput| OutputConnector::from_input(input).is_some();
		let Some(kept) = self.document_node(node_id, network_path).and_then(|node| node.inputs.iter().find(wired).cloned()) else {
			return;
		};
		for reader in self.downstream_connections(&OutputConnector::primary_output(*node_id), network_path).unwrap_or_default() {
			self.set_input_for_import(&reader, kept.clone(), network_path);
			self.reload_structure_if_affected(&reader, network_path);
		}
	}

	/// Whether the node is a redirect dot left with no wire on the given side.
	pub(super) fn is_orphaned_dot(&self, node_id: &NodeId, side: DotSide, network_path: &[NodeId]) -> bool {
		// A dot deleted by the operation that took its wire, or in a network since deleted, has nothing left to judge
		let exists = self.document_network().nested_network(network_path).is_some_and(|network| network.nodes.contains_key(node_id));
		if !exists || !self.is_wire_part(node_id, network_path) {
			return false;
		}

		match side {
			DotSide::Incoming => (0..self.number_of_inputs(node_id, network_path)).any(|index| self.upstream_output_connector(&InputConnector::node_at_index(*node_id, index), network_path).is_none()),
			DotSide::Outgoing => {
				let previewed = self.previewing(network_path).previews(*node_id);
				let consumed = self
					.with_outward_wires(network_path, |outward_wires| {
						outward_wires.get(&OutputConnector::primary_output(*node_id)).is_some_and(|inputs| !inputs.is_empty())
					})
					.unwrap_or_default();
				!previewed && !consumed
			}
		}
	}

	/// Deletes the nodes and any sole dependents in the horizontal chain if the node to delete is a layer node,
	/// along with any redirect dots left without a wire once they're gone.
	pub fn delete_nodes(&mut self, nodes_to_delete: Vec<NodeId>, delete_children: bool, network_path: &[NodeId]) {
		self.delete_nodes_leaving_dots(nodes_to_delete, delete_children, network_path);
		self.remove_orphaned_dots(network_path);
	}

	/// Deletes the nodes like [`Self::delete_nodes`], but leaves any dots this orphans for the caller to remove.
	fn delete_nodes_leaving_dots(&mut self, nodes_to_delete: Vec<NodeId>, delete_children: bool, network_path: &[NodeId]) {
		if self.outward_wires(network_path).is_none() {
			log::error!("Could not get outward wires in delete_nodes_leaving_dots");
			return;
		}

		// Layer membership is fixed during the expansion phase, so gather it once for the sole-dependent closure
		let layer_nodes = if delete_children {
			self.nested_network(network_path)
				.map(|network| network.nodes.keys().copied().collect::<Vec<_>>())
				.unwrap_or_default()
				.into_iter()
				.filter(|candidate| self.is_layer(candidate, network_path))
				.collect::<HashSet<_>>()
		} else {
			HashSet::new()
		};

		let mut delete_nodes = HashSet::new();
		for node_id in &nodes_to_delete {
			delete_nodes.insert(*node_id);

			if !delete_children {
				continue;
			};

			// Perform an upstream traversal to try delete children for secondary inputs
			let mut upstream_nodes = (1..self.number_of_inputs(node_id, network_path))
				.filter_map(|input_index| {
					self.upstream_output_connector(&InputConnector::node_at_index(*node_id, input_index), network_path)
						.and_then(|oc| oc.node_id())
				})
				.collect::<Vec<_>>();
			while let Some(upstream_node) = upstream_nodes.pop() {
				// Add the upstream nodes to the traversal
				for input_connector in (0..self.number_of_inputs(&upstream_node, network_path)).map(|input_index| InputConnector::node_at_index(upstream_node, input_index)) {
					if let Some(upstream_node) = self.upstream_output_connector(&input_connector, network_path).and_then(|oc| oc.node_id()) {
						upstream_nodes.push(upstream_node);
					}
				}

				// A path terminates when absorbed by another node marked for deletion, except through a layer's bottom input, which is stack flow to walk through.
				// Reaching the primary input of the node being deleted means this is the stack continuation rather than a child, so it must survive.
				let can_delete = self.is_sole_dependent(upstream_node, network_path, |downstream_node, input_index| {
					if downstream_node == *node_id && input_index == 0 {
						SoleDependentStep::Escape
					} else if delete_nodes.contains(&downstream_node) && !(input_index == 0 && layer_nodes.contains(&downstream_node)) {
						SoleDependentStep::Terminate
					} else {
						SoleDependentStep::Continue
					}
				});

				if can_delete {
					delete_nodes.insert(upstream_node);
				}
			}
		}

		for delete_node_id in &delete_nodes {
			let upstream_chain_nodes = self
				.upstream_flow_back_from_nodes(vec![*delete_node_id], network_path, FlowType::PrimaryFlow)
				.skip(1)
				.take_while(|upstream_node| self.is_chain(upstream_node, network_path))
				.collect::<Vec<_>>();

			if !self.remove_references_from_network(delete_node_id, network_path) {
				log::error!("could not remove references from network");
				continue;
			}

			// Disconnect every input by position, since hidden inputs make the displayed count undershoot the index of a later exposed wire
			for input_index in 0..self.number_of_inputs(delete_node_id, network_path) {
				self.disconnect_input(&InputConnector::node_at_index(*delete_node_id, input_index), network_path);
			}

			self.remove_node_entry(NodeLocator::new(*delete_node_id, network_path));

			self.transaction_modified();
			for previous_chain_node in upstream_chain_nodes {
				self.set_chain_position(&previous_chain_node, network_path);
			}
		}

		// Prune this network's pinned display order down to the nodes that still exist
		let surviving_nodes = self.nested_network(network_path).map(|network| network.nodes.keys().copied().collect::<HashSet<_>>());

		// Read from the network rather than from the removal, which reports a template that a node missing its metadata cannot form
		let removed_nodes: HashSet<NodeId> = surviving_nodes.as_ref().map_or_else(HashSet::new, |surviving| delete_nodes.difference(surviving).copied().collect());

		if let Some(surviving_nodes) = surviving_nodes
			&& let Some(mut network) = self.network_mut(network_path)
		{
			network.retain_pinned(|node_id| surviving_nodes.contains(node_id));
		}

		// Their outputs leave the outward wire cache with them
		if let Some(transient) = self.network_transient_mut(network_path)
			&& let Some(outward_wires) = transient.outward_wires.get_loaded_mut()
		{
			outward_wires.retain(|output, _| output.node_id().is_none_or(|node_id| !removed_nodes.contains(&node_id)));
		}

		let Some(selected_nodes) = self.selected_nodes_mut(network_path) else {
			log::error!("Could not get selected nodes in NodeGraphMessage::DeleteNodes");
			return;
		};
		selected_nodes.retain_selected_nodes(|node_id| !delete_nodes.contains(node_id));
	}

	/// Removes all references to the node with the given id from the network, and reconnects the input to the node below.
	pub fn remove_references_from_network(&mut self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		if self.previewing(network_path).previews(*node_id) {
			self.set_previewing(Previewing::No, network_path);
		}

		// The wire the downstream inputs reconnect to, which is the first exposed input of the node being removed
		let reconnect_to_input = self.document_node(node_id, network_path).and_then(|node| {
			node.inputs
				.iter()
				.find(|input| input.is_exposed())
				.filter(|input| matches!(input, NodeInput::Node { .. } | NodeInput::Import { .. }))
				.cloned()
		});
		let number_of_outputs = self.number_of_outputs(node_id, network_path);
		let Some(all_outward_wires) = self.outward_wires(network_path) else {
			log::error!("Could not get outward wires in remove_references_from_network");
			return false;
		};
		let mut downstream_inputs_to_disconnect = Vec::new();
		for output_index in 0..number_of_outputs {
			if let Some(outward_wires) = all_outward_wires.get(&OutputConnector::node(*node_id, output_index)) {
				downstream_inputs_to_disconnect.extend(outward_wires.clone());
			}
		}

		// A layer stacked below the removed layer, or a node chained behind the removed chain node, closes up into its place, while anything else stays where it is drawn
		let closing_up = reconnect_to_input.as_ref().and_then(NodeInput::as_node).filter(|reconnected| {
			if downstream_inputs_to_disconnect.is_empty() {
				return false;
			}
			let stacked_below = self.is_layer(node_id, network_path) && self.is_stack(reconnected, network_path);
			let chained_behind = self.is_chain(node_id, network_path) && self.is_chain(reconnected, network_path);
			stacked_below || chained_behind
		});
		let removed_place = closing_up.and_then(|reconnected| Some((reconnected, self.position(node_id, network_path)?)));

		let mut exports_fed_by_import = Vec::new();

		for downstream_input in &downstream_inputs_to_disconnect {
			self.disconnect_input(downstream_input, network_path);
			if let Some(reconnect_input) = &reconnect_to_input {
				self.disconnect_input(&InputConnector::primary_input(*node_id), network_path);

				// An import can't feed an export directly, so the exports it takes over share one new redirect dot, wired below
				match (reconnect_input, downstream_input) {
					(NodeInput::Import { .. }, InputConnector::Export(_)) => exports_fed_by_import.push(*downstream_input),
					_ => self.set_input(downstream_input, reconnect_input.clone(), network_path),
				}
			}
		}
		if let Some(NodeInput::Import { import_index, .. }) = reconnect_to_input
			&& !exports_fed_by_import.is_empty()
		{
			self.create_wires(&OutputConnector::Import(import_index), &exports_fed_by_import, network_path);
		}

		if let Some((reconnected, removed_position)) = removed_place {
			self.place_at(&reconnected, removed_position, network_path);
		}

		true
	}

	pub fn set_display_name(&mut self, node_id: &NodeId, display_name: String, network_path: &[NodeId]) {
		let Some(mut node) = self.node_mut(NodeLocator::new(*node_id, network_path)) else {
			log::error!("Could not get node {node_id} in set_display_name");
			return;
		};

		if !node.set_display_name(display_name) {
			return;
		}

		self.transaction_modified();
		self.invalidate_node_appearance(node_id, network_path);
	}

	pub fn set_import_export_name(&mut self, name: String, index: NetworkConnectorKey, network_path: &[NodeId]) {
		let Some((encapsulating_node_id, encapsulating_network_path)) = network_path.split_last() else {
			log::error!("Could not get encapsulating network in set_import_export_name");
			return;
		};

		let Some(mut node) = self.node_interface_mut(NodeLocator::new(*encapsulating_node_id, encapsulating_network_path)) else {
			log::error!("Could not get encapsulating node in set_import_export_name");
			return;
		};

		let name_changed = match index {
			NetworkConnectorKey::Import(import_index) => node.set_input_name(import_index, name),
			NetworkConnectorKey::Export(export_index) => node.set_output_name(export_index, name),
		};

		if name_changed {
			self.transaction_modified();
		}
	}

	pub fn set_import_export_description(&mut self, description: String, index: NetworkConnectorKey, network_path: &[NodeId]) {
		let Some((encapsulating_node_id, encapsulating_network_path)) = network_path.split_last() else {
			log::error!("Could not get encapsulating network in set_import_export_description");
			return;
		};

		let Some(mut node) = self.node_interface_mut(NodeLocator::new(*encapsulating_node_id, encapsulating_network_path)) else {
			log::error!("Could not get encapsulating node in set_import_export_description");
			return;
		};

		let description_changed = match index {
			NetworkConnectorKey::Import(import_index) => node.set_input_description(import_index, description),
			NetworkConnectorKey::Export(export_index) => node.set_output_description(export_index, description),
		};

		if description_changed {
			self.transaction_modified();
		}
	}

	pub fn set_pinned(&mut self, node_id: &NodeId, network_path: &[NodeId], pinned: bool) {
		let Some(mut node) = self.node_mut(NodeLocator::new(*node_id, network_path)) else {
			log::error!("Could not get node {node_id} in set_pinned");
			return;
		};
		node.set_pinned(pinned);

		if let Some(mut network) = self.network_mut(network_path) {
			network.record_pinned(*node_id, pinned);
		}

		self.transaction_modified();
	}

	/// Reorders a pinned node within its network's Inspector display order so it ends up at `insert_index` among the
	/// pinned nodes (0 being the topmost). Rebuilds the order from the list as currently shown, which also drops stale entries.
	pub fn reorder_pinned_node(&mut self, node_id: NodeId, insert_index: usize, network_path: &[NodeId]) {
		let shown = self.ordered_pinned_nodes(network_path);

		let Some(from) = shown.iter().position(|id| *id == node_id) else { return };
		let to = (if insert_index > from { insert_index - 1 } else { insert_index }).min(shown.len().saturating_sub(1));
		if to == from {
			return;
		}

		let mut new_order = shown;
		let moved = new_order.remove(from);
		new_order.insert(to, moved);

		let Some(mut network) = self.network_mut(network_path) else {
			log::error!("Could not get network_metadata in reorder_pinned_node");
			return;
		};
		network.set_pinned_order(new_order);

		self.transaction_modified();
	}

	pub fn set_visibility(&mut self, node_id: &NodeId, network_path: &[NodeId], is_visible: bool) {
		let Some(mut node) = self.node_mut(NodeLocator::new(*node_id, network_path)) else {
			log::error!("Could not get node {node_id} in set_visibility");
			return;
		};

		if node.set_visible(is_visible) {
			self.transaction_modified();
		}
	}

	pub fn set_locked(&mut self, node_id: &NodeId, network_path: &[NodeId], locked: bool) {
		let Some(mut node) = self.node_mut(NodeLocator::new(*node_id, network_path)) else {
			log::error!("Could not get node {node_id} in set_locked");
			return;
		};

		if !node.set_locked(locked) {
			return;
		}

		self.transaction_modified();
		self.invalidate_node_appearance(node_id, network_path);
	}

	pub fn set_to_node_or_layer(&mut self, node_id: &NodeId, network_path: &[NodeId], is_layer: bool) {
		let child_id = { self.upstream_flow_back_from_nodes(vec![*node_id], network_path, FlowType::HorizontalFlow).nth(1) };
		let upstream_sibling_id = { self.upstream_flow_back_from_nodes(vec![*node_id], network_path, FlowType::PrimaryFlow).nth(1) };
		match (self.is_layer(node_id, network_path), is_layer) {
			(true, false) => {
				if let Some(child_id) = child_id {
					self.unchain_upstream(&child_id, network_path);
				}
				if let Some(upstream_sibling_id) = upstream_sibling_id {
					let Some(upstream_sibling_position) = self.position(&upstream_sibling_id, network_path) else {
						log::error!("Could not get upstream sibling position in set_to_node_or_layer");
						return;
					};
					self.place_at(&upstream_sibling_id, upstream_sibling_position, network_path);
				}
			}
			(false, true) => {
				// If a node is set to a layer
				if let Some(upstream_sibling_id) = upstream_sibling_id {
					// If the upstream sibling layer has a single output, then set it to stack position
					if self.is_layer(&upstream_sibling_id, network_path)
						&& self
							.outward_wires(network_path)
							.and_then(|outward_wires| outward_wires.get(&OutputConnector::primary_output(upstream_sibling_id)))
							.is_some_and(|outward_wires| outward_wires.len() == 1)
					{
						self.set_stack_position_calculated_offset(&upstream_sibling_id, node_id, network_path);
					} else {
						self.unchain_upstream(&upstream_sibling_id, network_path);
					}
				}
			}
			_ => return,
		};

		let Some(position) = self.position(node_id, network_path) else {
			log::error!("Could not get position in set_to_node_or_layer");
			return;
		};

		let single_downstream_layer_position = self
			.outward_wires(network_path)
			.and_then(|outward_wires| {
				outward_wires
					.get(&OutputConnector::primary_output(*node_id))
					.and_then(|outward_wires| (outward_wires.len() == 1).then(|| outward_wires[0]))
					.and_then(|downstream_connector| if downstream_connector.input_index() == 0 { downstream_connector.node_id() } else { None })
			})
			.filter(|downstream_node_id| self.is_layer(downstream_node_id, network_path))
			.and_then(|downstream_layer| self.position(&downstream_layer, network_path));

		let absolute = match is_layer {
			true => NodeTypePersistentMetadata::layer(position),
			false => NodeTypePersistentMetadata::node(position),
		};
		let Some(mut node) = self.node_mut(NodeLocator::new(*node_id, network_path)) else {
			log::error!("Could not get node_metadata for node {node_id}");
			return;
		};
		node.set_node_type(absolute);
		self.place_at(node_id, position, network_path);

		// Try build the chain
		if is_layer {
			self.try_set_upstream_to_chain(&InputConnector::layer_secondary_input(*node_id), network_path);
		} else {
			self.try_set_node_to_chain(node_id, network_path);
		}

		// Set the position to stack if necessary
		if let Some(downstream_position) = is_layer.then_some(single_downstream_layer_position).flatten() {
			let offset = (position.y - downstream_position.y - STACK_VERTICAL_GAP).max(0) as u32;
			let Some(mut node) = self.node_mut(NodeLocator::new(*node_id, network_path)) else {
				log::error!("Could not get node_metadata for node {node_id}");
				return;
			};
			node.set_stack_position(offset);
		}

		let Some(transient) = self.node_transient_mut(node_id, network_path) else {
			log::error!("Could not get node_metadata for node {node_id}");
			return;
		};
		transient.layer_width.unload();

		self.transaction_modified();
		self.invalidate_import_export(network_path);
		self.load_structure();
	}

	/// Renders `toggle_id` in place of the network's export, or stops doing so if it already is.
	pub fn toggle_preview(&mut self, toggle_id: NodeId, network_path: &[NodeId]) {
		let primary_output = RootNode { node_id: toggle_id, output_index: 0 };
		let previewing = if self.previewing(network_path).previews(toggle_id) || self.root_node(network_path) == Some(primary_output) {
			Previewing::No
		} else if self.number_of_outputs(&toggle_id, network_path) > 0 {
			Previewing::Yes { previewed: primary_output }
		} else {
			return;
		};
		self.set_previewing(previewing, network_path);
	}

	fn set_previewing(&mut self, previewing: Previewing, network_path: &[NodeId]) {
		if let Some(mut network) = self.network_view_mut(network_path) {
			network.set_previewing(previewing);
		}
	}

	pub fn add_variable(&mut self, id: VariableId, variable: VariableEntry) {
		match self.variables.variables.entry(id) {
			Entry::Occupied(_) => {
				warn!("Attempt to add variable that already exists {id:?}");
				return;
			}
			Entry::Vacant(entry) => entry.insert(variable.clone()),
		};
		self.deltas.push(EditorDelta::AddVariable { id, entry: variable });
		self.transaction_modified();
	}

	pub fn remove_variable(&mut self, id: VariableId) {
		let Some(value) = self.variables.remove_variable(id) else {
			warn!("Attempt to delete non-existant variable {id:?}");
			return;
		};
		debug_assert!(value != TaggedValue::Variable(id), "no recursive variable definitions");
		let inputs: Vec<_> = self.inputs_referencing_variable(id).collect();
		for (location, input_connector) in inputs {
			self.set_input_slot_at(&input_connector, location, NodeInput::value(value.clone(), false));
		}
		self.deltas.push(EditorDelta::RemoveVariable { id });
		self.transaction_modified();
	}

	pub fn add_variable_palette(&mut self, id: PaletteId, palette: PaletteEntry) {
		match self.variables.palettes.entry(id) {
			Entry::Occupied(_) => {
				warn!("Attempt to add variable palette that already exists {id:?}");
				return;
			}
			Entry::Vacant(entry) => entry.insert(palette.clone()),
		};
		self.deltas.push(EditorDelta::AddPalette { id, entry: palette });
		self.transaction_modified();
	}

	pub fn remove_variable_palette(&mut self, id: PaletteId) {
		if self.variables.palettes.remove(&id).is_none() {
			warn!("Attempt to delete non-existant variable palette {id:?}");
			return;
		}
		let dead_variables: Vec<_> = self.variables.variables.iter().filter(|(_, entry)| entry.palette == Some(id)).map(|(&id, _)| id).collect();
		for variable in dead_variables {
			self.remove_variable(variable);
		}
		self.deltas.push(EditorDelta::RemovePalette { id });
		self.transaction_modified();
	}

	// TODO: Eventually remove this document upgrade code
	/// Converts previews written by versions that previewed by rewiring the export, putting the export back.
	pub fn migrate_rewired_previews(&mut self) {
		for (network_path, root_node_to_restore) in self.legacy_rewired_previews() {
			let previewing = self.root_node(&network_path).map_or(Previewing::No, |previewed| Previewing::Yes { previewed });

			match root_node_to_restore {
				Some(root_node) => self.create_wire(&root_node.to_connector(), &InputConnector::Export(0), &network_path),
				None => self.disconnect_input(&InputConnector::Export(0), &network_path),
			}
			self.set_previewing(previewing, &network_path);
		}
	}
}
