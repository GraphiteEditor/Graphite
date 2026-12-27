//! Which layers' shapes show their handles.

use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::prelude::DocumentMessageHandler;
use glam::DVec2;

/// Whether the layer's path has been edited, after which the shape's parameters no longer say where everything in it is.
pub fn is_path_edited(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> bool {
	let path_edits = document.network_interface.layer_path_node(layer).and_then(|(_, modification)| modification);
	path_edits.is_some_and(|edits| !edits.is_empty())
}

/// Whether the pointer has come to the layer, which its gizmos stay hidden until.
pub fn pointer_is_near(layer: LayerNodeIdentifier, document: &DocumentMessageHandler, pointer: DVec2) -> bool {
	const SHOWN_WITHIN: f64 = 24.;
	let Some([min, max]) = document.metadata().bounding_box_viewport(layer) else { return false };
	pointer.cmpge(min - SHOWN_WITHIN).all() && pointer.cmple(max + SHOWN_WITHIN).all()
}
