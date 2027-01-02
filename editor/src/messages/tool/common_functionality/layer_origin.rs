use crate::consts::{DOWEL_PIN_RADIUS, PIVOT_CROSSHAIR_LENGTH};
use crate::messages::portfolio::document::graph_operation::utility_types::ModifyInputsContext;
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::overlays::utility_types::{OverlayContext, RenderedLayers, is_flat};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::tool::common_functionality::graph_modification_utils::get_viewport_origin;
use crate::messages::tool::tool_messages::tool_prelude::DocumentMessageHandler;
use glam::{DAffine2, DMat2, DVec2};
use graph_craft::document::NodeId;
use std::collections::HashMap;

/// The frame of each selected layer as a transform of them begins, in document space, which has its origin as the translation.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerFrames(HashMap<LayerNodeIdentifier, DAffine2>);

impl LayerFrames {
	pub fn of_selected(document: &DocumentMessageHandler) -> Self {
		let layers = document.network_interface.shallowest_unique_layers(&[]);
		Self(layers.map(|layer| (layer, origin_frame_in_document(document, layer))).collect())
	}

	/// The layer's origin in document space.
	pub fn origin(&self, layer: LayerNodeIdentifier) -> Option<DVec2> {
		self.0.get(&layer).map(|frame| frame.translation)
	}

	/// Carries out a transformation about the layer's own origin in the viewport, and either along the layer's own axes or those of the viewport.
	pub fn transform_about_origin(&self, layer: LayerNodeIdentifier, transformation: DAffine2, along_own_axes: bool, document: &DocumentMessageHandler) -> Option<DAffine2> {
		let frame = document.metadata().document_to_viewport * *self.0.get(&layer)?;

		let axes = if along_own_axes { own_axes(frame.matrix2) } else { DMat2::IDENTITY };

		let placement = DAffine2::from_mat2_translation(axes, frame.translation);
		Some(placement * transformation * placement.inverse())
	}
}

/// The directions in the viewport of the axes of a layer's own space, or those of the viewport for a layer squashed flat, which has none of its own to go along.
pub fn own_axes(to_viewport: DMat2) -> DMat2 {
	if is_flat(DAffine2::from_mat2(to_viewport)) {
		return DMat2::IDENTITY;
	}
	DMat2::from_cols(to_viewport.x_axis.normalize(), to_viewport.y_axis.normalize())
}

/// The layer's own space in the viewport, with the layer's origin as its translation.
pub fn origin_frame(document: &DocumentMessageHandler, layer: LayerNodeIdentifier) -> DAffine2 {
	let network_interface = &document.network_interface;
	let own_transform = document.metadata().transform_to_viewport_with_first_transform_node_if_group(layer, network_interface);
	DAffine2::from_mat2_translation(own_transform.matrix2, get_viewport_origin(layer, network_interface))
}

/// The [`origin_frame`] in document space, whichever view has rendered.
pub fn origin_frame_in_document(document: &DocumentMessageHandler, layer: LayerNodeIdentifier) -> DAffine2 {
	document.metadata().document_to_viewport_placing(layer).inverse() * origin_frame(document, layer)
}

/// A layer's origin, for overlays that have to be where it is in each render they're drawn over.
#[derive(Clone, Copy, Debug)]
pub struct FollowedOrigin {
	layer: LayerNodeIdentifier,
	transform_node: Option<NodeId>,
	/// The [`origin_frame`] when the overlays were made, along with a layer it moves with and that layer's transform to the viewport, for a render without what's needed.
	frame: DAffine2,
	followed: LayerNodeIdentifier,
	followed_to_viewport: DAffine2,
}

impl FollowedOrigin {
	pub fn of(document: &DocumentMessageHandler, layer: LayerNodeIdentifier) -> Self {
		let transform = DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::transform::IDENTIFIER);
		let followed = document.metadata().layer_to_follow(layer);
		Self {
			layer,
			transform_node: ModifyInputsContext::locate_node_in_layer_chain(&transform, layer, &document.network_interface),
			frame: origin_frame(document, layer),
			followed,
			followed_to_viewport: document.metadata().transform_to_viewport(followed),
		}
	}

	/// The layer's own space in the viewport as that render has it, with the layer's origin as the translation.
	pub fn in_render(&self, rendered: &RenderedLayers) -> DAffine2 {
		let frame = self.transform_node.and_then(|transform_node| rendered.origin_frame(self.layer, transform_node));
		frame.unwrap_or_else(|| rendered.movement(self.followed, self.followed_to_viewport) * self.frame)
	}
}

/// The selected layers with their origins marked by pins, which are those that are visible and unlocked, besides artboards and one with the pivot at its origin instead.
fn marked_layers(document: &DocumentMessageHandler, pivoted: Option<LayerNodeIdentifier>) -> Vec<LayerNodeIdentifier> {
	if !document.overlays_visibility_settings.layer_origin() {
		return Vec::new();
	}

	let network_interface = &document.network_interface;
	let selected_nodes = network_interface.selected_nodes();
	let layers = selected_nodes.selected_visible_and_unlocked_layers(network_interface);
	layers
		.filter(|&layer| layer != LayerNodeIdentifier::ROOT_PARENT && Some(layer) != pivoted && !network_interface.is_artboard(&layer.to_node(), &[]))
		.collect()
}

/// The selected layer with the pin at its origin under the pointer, which the selection can be dragged by.
pub fn origin_at(document: &DocumentMessageHandler, pivoted: Option<LayerNodeIdentifier>, pointer: DVec2) -> Option<LayerNodeIdentifier> {
	const REACH: f64 = DOWEL_PIN_RADIUS + 1.;
	let distances = marked_layers(document, pivoted)
		.into_iter()
		.map(|layer| (layer, get_viewport_origin(layer, &document.network_interface).distance(pointer)));
	let within_reach = distances.filter(|&(_, distance)| distance <= REACH);
	within_reach.min_by(|(_, a), (_, b)| a.total_cmp(b)).map(|(layer, _)| layer)
}

/// The selected layers with the pins at their origins covering any of a pivot at the position in the viewport.
pub fn overlapping_pivot(document: &DocumentMessageHandler, pivoted: Option<LayerNodeIdentifier>, pivot: DVec2) -> Vec<LayerNodeIdentifier> {
	const REACH: f64 = DOWEL_PIN_RADIUS + PIVOT_CROSSHAIR_LENGTH / 2.;
	let overlaps = |layer: &LayerNodeIdentifier| get_viewport_origin(*layer, &document.network_interface).distance(pivot) <= REACH;
	marked_layers(document, pivoted).into_iter().filter(overlaps).collect()
}

/// Draws a dowel pin at the origin of each selected layer that's to be `shown`, turned as the layer is.
pub fn draw_for_selected_layers(overlay_context: &mut OverlayContext, document: &DocumentMessageHandler, pivoted: Option<LayerNodeIdentifier>, shown: impl Fn(LayerNodeIdentifier) -> bool) {
	draw_pins(overlay_context, document, marked_layers(document, pivoted).into_iter().filter(|&layer| shown(layer)));
}

fn draw_pins(overlay_context: &mut OverlayContext, document: &DocumentMessageHandler, layers: impl Iterator<Item = LayerNodeIdentifier>) {
	for layer in layers {
		let origin = FollowedOrigin::of(document, layer);
		overlay_context.with_rendered_layers(move |overlay_context, rendered| {
			let frame = origin.in_render(rendered);
			let angle = frame.transform_vector2(DVec2::X).to_angle();
			overlay_context.dowel_pin(frame.translation, angle);
		});
	}
}
