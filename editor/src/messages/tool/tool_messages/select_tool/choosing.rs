//! Which layers a click of the Select tool selects, by how deep in their groups it's to reach.

use crate::consts::DRILL_THROUGH_THRESHOLD;
use crate::messages::portfolio::document::utility_types::document_metadata::{DocumentMetadata, LayerNodeIdentifier};
use crate::messages::portfolio::document::utility_types::network_interface::NodeNetworkInterface;
use crate::messages::tool::tool_messages::tool_prelude::*;

/// The last click on a layer, which another one in the same spot goes on from.
pub(super) struct LastClick {
	pub document_id: DocumentId,
	/// In document space.
	pub position: DVec2,
	/// Whether it went down to the layer beneath the one selected.
	pub drilled_through: bool,
}

impl LastClick {
	/// The layer that clicking for the deepest one in the same spot again goes down to from the selected one, then back to the topmost.
	pub fn layer_beneath_selected(&self, context: &ToolActionMessageContext) -> Option<LayerNodeIdentifier> {
		let ToolActionMessageContext {
			document,
			document_id,
			input,
			viewport,
			..
		} = context;
		let clicked_at = document.metadata().document_to_viewport.transform_point2(self.position);
		if self.document_id != *document_id || clicked_at.distance(input.mouse.position) > DRILL_THROUGH_THRESHOLD {
			return None;
		}

		let selected = document.network_interface.selected_nodes();
		let mut selected = selected.selected_visible_and_unlocked_layers(&document.network_interface);
		let (Some(layer), None) = (selected.next(), selected.next()) else { return None };

		let stacked: Vec<_> = document.click_list_no_parents(input, viewport).collect();
		let index = stacked.iter().position(|&other| other == layer)?;
		(stacked.len() > 1).then(|| stacked[(index + 1) % stacked.len()])
	}
}

/// Selects the layers, each of which is to be there only once for the Data panel to tell when one alone is selected.
pub(super) fn select_layers(layers: &[LayerNodeIdentifier], responses: &mut VecDeque<Message>) {
	let nodes = layers.iter().filter(|&&layer| layer != LayerNodeIdentifier::ROOT_PARENT).map(|layer| layer.to_node()).collect();
	responses.add(NodeGraphMessage::SelectedNodesSet { nodes });
}

pub(super) fn not_artboard(document: &DocumentMessageHandler) -> impl Fn(&LayerNodeIdentifier) -> bool + '_ {
	|&layer| layer != LayerNodeIdentifier::ROOT_PARENT && !document.network_interface.is_artboard(&layer.to_node(), &[])
}

/// Selects the least nested layer around the clicked one that's beside what's selected, or with `remove`, takes it out. What's then selected goes in `layers`.
pub(super) fn choose_shallowest(
	clicked: LayerNodeIdentifier,
	layers: &mut Vec<LayerNodeIdentifier>,
	remove: bool,
	keeps_others: bool,
	document: &DocumentMessageHandler,
	responses: &mut VecDeque<Message>,
) {
	let metadata = document.metadata();
	let selected_layers: Vec<_> = document.network_interface.selected_nodes().selected_layers(metadata).collect();

	let Some(new_selected) = shallowest_beside_selected(clicked, document) else {
		if keeps_others && remove && selected_layers.len() == 1 {
			responses.add(DocumentMessage::DeselectAllLayers);
			layers.clear();
		}
		return;
	};

	if !keeps_others && !remove {
		responses.add(DocumentMessage::DeselectAllLayers);
		layers.clear();
	}

	if !layers.contains(&new_selected) {
		layers.push(new_selected);
	}
	layers.retain(|&layer| !layer.is_child_of(metadata, &new_selected));
	if remove {
		layers.retain(|&layer| layer != clicked && (layer != new_selected || !selected_layers.contains(&new_selected)));
	}

	select_layers(layers, responses);
}

/// The least nested layer around the clicked one that's beside what's selected, or none if it's inside something selected.
pub(super) fn shallowest_beside_selected(clicked_layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> Option<LayerNodeIdentifier> {
	let metadata = document.metadata();
	let selected_layers = document.network_interface.selected_nodes().selected_layers(document.metadata()).collect::<Vec<_>>();
	let final_selection: Option<LayerNodeIdentifier> = (!selected_layers.is_empty() && selected_layers != vec![LayerNodeIdentifier::ROOT_PARENT]).then_some(()).and_then(|_| {
		let mut relevant_layers = document.network_interface.selected_nodes().selected_layers(document.metadata()).collect::<Vec<_>>();
		if !relevant_layers.contains(&clicked_layer) {
			relevant_layers.push(clicked_layer);
		}
		clicked_layer
			.ancestors(metadata)
			.filter(not_artboard(document))
			.find(|&ancestor| relevant_layers.iter().all(|layer| *layer == ancestor || ancestor.is_ancestor_of(metadata, layer)))
			.and_then(|least_common_ancestor| {
				let common_siblings: Vec<_> = least_common_ancestor.children(metadata).collect();
				(clicked_layer == least_common_ancestor)
					.then_some(least_common_ancestor)
					.or_else(|| common_siblings.iter().find(|&&child| clicked_layer == child || child.is_ancestor_of(metadata, &clicked_layer)).copied())
			})
	});

	if final_selection.is_some_and(|layer| selected_layers.iter().any(|selected| layer.is_child_of(metadata, selected))) {
		return None;
	}

	let new_selected = final_selection.unwrap_or_else(|| clicked_layer.ancestors(document.metadata()).filter(not_artboard(document)).last().unwrap_or(clicked_layer));
	Some(new_selected)
}

/// Selects the clicked layer however nested it is, or with `remove`, takes it out. What's then selected goes in `layers`.
pub(super) fn choose_deepest(clicked: LayerNodeIdentifier, layers: &mut Vec<LayerNodeIdentifier>, remove: bool, responses: &mut VecDeque<Message>) {
	if remove {
		layers.retain(|&layer| layer != clicked);
	} else if !layers.contains(&clicked) {
		layers.push(clicked);
	}
	select_layers(layers, responses);
}

/// Called when you double click on the layer of the shallowest layer.
/// If possible, the direct sibling of an old selected layer is the new selected layer.
/// Otherwise, the first non-parent ancestor is selected.
pub(super) fn edit_layer_shallowest_manipulation(document: &DocumentMessageHandler, layer: LayerNodeIdentifier, responses: &mut VecDeque<Message>) {
	let Some(new_selected) = layer.ancestors(document.metadata()).filter(not_artboard(document)).find(|ancestor| {
		ancestor
			.parent(document.metadata())
			.is_some_and(|parent| document.network_interface.selected_nodes().selected_layers_contains(parent, document.metadata()))
	}) else {
		edit_layer_deepest_manipulation(layer, true, &document.network_interface, responses);
		return;
	};

	if new_selected == LayerNodeIdentifier::ROOT_PARENT {
		log::error!("new_selected cannot be ROOT_PARENT");
		return;
	}

	responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![new_selected.to_node()] });
}

/// Edits the layer with the Text tool if it's text, as Enter does, or as it's `double_clicked` in deep select mode.
pub(super) fn edit_layer_deepest_manipulation(layer: LayerNodeIdentifier, double_clicked: bool, network_interface: &NodeNetworkInterface, responses: &mut VecDeque<Message>) {
	if network_interface.document_metadata().is_text_layer(layer) {
		responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Text });
		responses.add(TextToolMessage::EditSelected { double_clicked });
	}
}

pub(super) fn filter_nested_selection(metadata: &DocumentMetadata, new_selected: &HashSet<LayerNodeIdentifier>) -> HashSet<LayerNodeIdentifier> {
	// First collect childless layers
	let mut filtered_selection: HashSet<_> = new_selected.iter().copied().filter(|layer| !layer.has_children(metadata)).collect();

	// Then process parents with all children selected
	for &layer in new_selected {
		// Skip if the layer is not a parent
		if !layer.has_children(metadata) {
			continue;
		}

		// If any ancestor is already present in the filtered selection, don't include its child
		if layer.ancestors(metadata).any(|ancestor| filtered_selection.contains(&ancestor)) {
			continue;
		}

		// Skip if any of the children are not selected
		if !layer.descendants(metadata).all(|descendant| new_selected.contains(&descendant)) {
			continue;
		}

		// Remove all descendants of the parent
		for child in layer.descendants(metadata) {
			filtered_selection.remove(&child);
		}
		// Add the parent
		filtered_selection.insert(layer);
	}

	filtered_selection
}
