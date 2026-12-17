use super::*;
use graph_craft::runtime_delta::RuntimeDelta;

impl NodeNetworkInterface {
	/// Mirrors a delta into the interface without recording it.
	///
	/// A delta reaching here came from somewhere else, so recording it would offer a change this peer
	/// never made back to whoever sent it. Writing through the store and then dropping what the store
	/// recorded keeps the two parallel trees written by one place, which is the property the store
	/// exists for, without the echo.
	pub(crate) fn apply(&mut self, delta: &EditorDelta) {
		let recorded = self.deltas.seal();
		self.mirror(delta);
		self.deltas.truncate(recorded);
	}

	fn mirror(&mut self, delta: &EditorDelta) {
		match delta {
			// The metadata arrives separately, so a node lands with default metadata that the paired
			// snapshot then fills in
			EditorDelta::Graph(RuntimeDelta::AddNode { network, node_id, node }) | EditorDelta::Graph(RuntimeDelta::ReplaceNode { network, node_id, node }) => {
				let template = NodeTemplate::from_parts((**node).clone(), DocumentNodePersistentMetadata::default());
				self.insert_node_entry_at(*network, *node_id, template);
			}

			EditorDelta::Graph(RuntimeDelta::RemoveNode { network, node_id }) => {
				self.remove_node_entry_at(*network, *node_id);
			}

			// The metadata of the entry and its nodes arrives separately, so each node lands with default metadata that its snapshot then fills in
			EditorDelta::Graph(RuntimeDelta::AddNetwork { id, network }) => {
				let mut metadata = NodeNetworkMetadata::default();
				for node_id in network.nodes.keys() {
					metadata.persistent_metadata.node_metadata.insert(*node_id, DocumentNodeMetadata::default());
				}
				self.insert_definition(*id, (**network).clone(), metadata);
			}

			EditorDelta::Graph(RuntimeDelta::RemoveNetwork { id }) => {
				self.remove_definition(*id);
			}

			EditorDelta::Graph(RuntimeDelta::SetInput { network, node_id, input_index, input }) => {
				self.set_input_slot_at(&InputConnector::node_at_index(*node_id, *input_index), *network, input.clone());
			}

			EditorDelta::Graph(RuntimeDelta::SetInputs { network, node_id, inputs }) => {
				let Some(mut node) = self.node_mut_at(*network, *node_id) else { return };

				// The slots are what changed; a table entry's metadata follows in the paired delta. Resizing keeps the
				// two arrays the same length in the meantime, which the rest of the interface assumes.
				let mut input_metadata = node.input_metadata().to_vec();
				input_metadata.resize(inputs.len(), InputMetadata::default());
				node.replace_inputs(inputs.clone(), input_metadata);
			}

			EditorDelta::Graph(RuntimeDelta::SetExport { network, export_index, input }) => {
				let location = network;
				let number_of_exports = self.document_network().located_network(*location).map_or(0, |network| network.exports.len());
				match input {
					None => {
						self.remove_export_slot_at(*location, *export_index);
					}
					// A peer can name a slot past the end of this network's exports, which is an insert here
					// rather than a write to a slot that does not exist yet.
					Some(input) if *export_index >= number_of_exports => {
						self.insert_export_slot_at(*location, *export_index, input.clone(), String::new(), String::new());
					}
					Some(input) => {
						self.set_input_slot_at(&InputConnector::Export(*export_index), *location, input.clone());
					}
				}
			}

			EditorDelta::Graph(RuntimeDelta::SetVisibility { network, node_id, visible }) => {
				if let Some(mut node) = self.node_mut_at(*network, *node_id) {
					node.set_visible(*visible);
				}
			}

			EditorDelta::Graph(RuntimeDelta::SetCallArgument { network, node_id, call_argument }) => {
				if let Some(mut node) = self.node_mut_at(*network, *node_id) {
					node.set_call_argument(call_argument.clone());
				}
			}

			EditorDelta::NodeMetadataSnapshot { network, node_id, metadata } => {
				if let Some(mut node) = self.node_mut_at(*network, *node_id) {
					node.replace_metadata((**metadata).clone());
				}
			}

			EditorDelta::NodeMetadata { network, node_id, change } => {
				let Some(mut node) = self.node_mut_at(*network, *node_id) else { return };
				match change {
					NodeMetadataChange::NodeType(node_type) | NodeMetadataChange::Position(node_type) => node.set_node_type(node_type.clone()),
					NodeMetadataChange::DisplayName(display_name) => node.set_display_name(display_name.clone()),
					NodeMetadataChange::Locked(locked) => node.set_locked(*locked),
					NodeMetadataChange::Pinned(pinned) => node.set_pinned(*pinned),
				};
			}

			EditorDelta::NetworkMetadata { network, change } => {
				let Some(mut network) = self.network_mut_at(*network) else { return };
				match change {
					NetworkMetadataChange::Reference(reference) => network.set_reference(reference.clone()),
					NetworkMetadataChange::PinnedOrder(order) => network.set_pinned_order(order.clone()),
					NetworkMetadataChange::ImportMetadata(import_metadata) => network.set_import_metadata(import_metadata.clone()),
					NetworkMetadataChange::ExportNames(export_names) => network.set_export_names(export_names.clone()),
					NetworkMetadataChange::ExportDescriptions(export_descriptions) => network.set_export_descriptions(export_descriptions.clone()),
				};
			}
			EditorDelta::AddVariable { id, entry } => self.add_variable(*id, entry.clone()),
			EditorDelta::Variable { id, change } => {
				let Some(mut variable) = self.variable_mut(*id) else { return };
				match change {
					VariableChange::Value(value) => variable.set_value(*value.clone()),
					VariableChange::Name(name) => variable.set_name(name.clone()),
					VariableChange::Position(position) => variable.set_position(position.clone()),
				}
			}
			EditorDelta::RemoveVariable { id } => self.remove_variable(*id),
			EditorDelta::AddPalette { id, entry } => self.add_variable_palette(*id, entry.clone()),
			EditorDelta::VariablePalette { id, change } => {
				let Some(mut palette) = self.variable_palette_mut(*id) else { return };
				match change {
					VariablePaletteChange::Name(name) => palette.set_name(name.clone()),
					VariablePaletteChange::Description(description) => palette.set_description(description.clone()),
					VariablePaletteChange::Columns(columns) => palette.set_columns(columns.clone()),
					VariablePaletteChange::Position(position) => palette.set_position(position.clone()),
				}
			}
			EditorDelta::RemovePalette { id } => self.remove_variable_palette(*id),
		}
	}
}
