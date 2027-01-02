//! A handle on the rim of a circle, which changes its radius, as one in the middle of an arc does.

use crate::consts::GIZMO_HIDE_THRESHOLD;
use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::gizmos::shape_gizmo::{GizmoDrag, GizmoHandle, HandleId, ShapeGizmo, ShapeSource};
use crate::messages::tool::common_functionality::shapes::shape_utility::{circle_radius, extract_arc_parameters, extract_circle_radius, extract_polygon_parameters, extract_star_parameters};
use crate::messages::tool::common_functionality::snap_session::{Kind, SnapSession, SnapView, ValueCandidate};
use glam::{DAffine2, DVec2};
use graph_craft::document::value::TaggedValue;
use graphene_std::vector::generator_nodes::circle;
use std::f64::consts::FRAC_1_SQRT_2;

/// How many of the round shapes nearest the dragged one offer their radius to snap to.
const MAX_EQUAL_RADII: usize = 32;

/// Down and to the right, between the sides that the transform cage touches.
const SPOKE: DVec2 = DVec2::splat(FRAC_1_SQRT_2);

#[derive(Clone, Debug)]
pub struct CircleGizmo {
	radius: f64,
	equal_radii: EqualRadii,
}

impl CircleGizmo {
	pub fn read(source: &ShapeSource) -> Option<Self> {
		Some(Self {
			radius: circle_radius(&source.parameters)?,
			equal_radii: EqualRadii::default(),
		})
	}
}

impl ShapeGizmo for CircleGizmo {
	fn handles(&self, to_viewport: DAffine2, _pointer: DVec2) -> Vec<GizmoHandle> {
		radius_handle(0, SPOKE, self.radius, to_viewport).into_iter().collect()
	}

	fn drag(&mut self, drag: &GizmoDrag, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) -> HandleId {
		let radius = dragged_radius(self.radius, SPOKE, &mut self.equal_radii, drag, view, snap_session);
		drag.set(circle::RadiusInput, TaggedValue::Number(radius), responses);
		drag.handle
	}

	fn label(&self, _handle: HandleId) -> Option<(&'static str, f64, &'static str)> {
		Some(("Radius", self.radius, " px"))
	}
}

/// The handle on the rim out along the spoke, which is a unit vector in the layer's space, unless the shape is too small in the viewport.
pub fn radius_handle(id: HandleId, spoke: DVec2, radius: f64, to_viewport: DAffine2) -> Option<GizmoHandle> {
	let position = to_viewport.transform_point2(spoke * radius.abs());
	let has_room = position.distance(to_viewport.translation) >= GIZMO_HIDE_THRESHOLD;
	has_room.then(|| GizmoHandle::new(id, position, MouseCursorIcon::resize_along(to_viewport.transform_vector2(spoke))))
}

/// The radii of the other round shapes, gathered once a drag begins.
#[derive(Clone, Debug, Default)]
pub struct EqualRadii(Option<Vec<ValueCandidate>>);

/// The radius that the pointer asks for by dragging the rim along the spoke, snapped to those of other shapes.
pub fn dragged_radius(initial: f64, spoke: DVec2, equal_radii: &mut EqualRadii, drag: &GizmoDrag, view: SnapView, snap_session: &mut SnapSession) -> f64 {
	let document = view.document;
	let equal_radii = equal_radii.0.get_or_insert_with(|| equal_radius_candidates(document, drag.layer, spoke));

	// Dragged in past the center, the radius changes sign
	let free = initial.abs() + drag.travel(view).dot(spoke);
	let sign = free.signum() * initial.signum();

	let on_screen_per_unit = drag.to_viewport(view).transform_vector2(spoke).length();
	let position_of = |radius: f64| drag.to_document.transform_point2(spoke * radius);

	snap_session.snap_value(view, position_of, free.abs(), on_screen_per_unit, equal_radii) * sign
}

/// The sizes of the radii of the visible circles, arcs, polygons, and stars nearest a dragged one, in its units.
/// Each is measured in document space along the dragged handle's spoke, since a stretched shape reaches a different distance in each direction.
/// O(n) in the document's layers.
fn equal_radius_candidates(document: &DocumentMessageHandler, dragged: LayerNodeIdentifier, spoke: DVec2) -> Vec<ValueCandidate> {
	let metadata = document.metadata();

	// The spoke's direction in document space, and how far the handle moves along it per unit of radius
	let dragged_to_document = metadata.transform_to_document_as_rendered(dragged);
	let document_spoke = dragged_to_document.transform_vector2(spoke);
	let Some(direction) = document_spoke.try_normalize() else { return Vec::new() };
	let dragged_scale = document_spoke.length();
	let dragged_center = dragged_to_document.transform_point2(DVec2::ZERO);

	// A star offers its outer radius
	let radius_of = |layer: LayerNodeIdentifier| {
		extract_circle_radius(layer, document)
			.or_else(|| extract_arc_parameters(Some(layer), document).map(|(radius, ..)| radius))
			.or_else(|| extract_polygon_parameters(Some(layer), document).map(|(_, radius)| radius))
			.or_else(|| extract_star_parameters(Some(layer), document).map(|(_, radius1, radius2)| radius1.abs().max(radius2.abs())))
	};

	let mut nearest: Vec<(f64, ValueCandidate)> = metadata
		.all_layers()
		.filter(|&layer| layer != dragged && document.network_interface.is_layer_visible(layer))
		.filter_map(|layer| {
			// The rim lies a radius out in the layer's own space, where the direction has its own length
			let to_document = metadata.transform_to_document_as_rendered(layer);
			if to_document.matrix2.determinant() == 0. {
				return None;
			}
			let rim_along_direction = radius_of(layer)?.abs() / to_document.matrix2.inverse().mul_vec2(direction).length();
			let value = rim_along_direction / dragged_scale;
			let distance = to_document.transform_point2(DVec2::ZERO).distance(dragged_center);
			let candidate = ValueCandidate {
				value,
				kind: Kind::EqualRadius,
				identity: layer.to_node().0,
			};
			(value.is_finite() && value != 0.).then_some((distance, candidate))
		})
		.collect();

	if nearest.len() > MAX_EQUAL_RADII {
		nearest.select_nth_unstable_by(MAX_EQUAL_RADII, |a, b| a.0.total_cmp(&b.0));
		nearest.truncate(MAX_EQUAL_RADII);
	}
	nearest.into_iter().map(|(_, candidate)| candidate).collect()
}
