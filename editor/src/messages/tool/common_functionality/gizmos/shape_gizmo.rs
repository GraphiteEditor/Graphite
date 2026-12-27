//! What each kind of shape supplies to have handles on the canvas, for the `GizmoManager` to do everything else with.

use super::shape_gizmos::arc::ArcGizmo;
use super::shape_gizmos::circle::CircleGizmo;
use super::shape_gizmos::grid::GridGizmo;
use super::shape_gizmos::heart::HeartGizmo;
use super::shape_gizmos::line_ends::LineEndsGizmo;
use super::shape_gizmos::rectangle::RectangleGizmo;
use super::shape_gizmos::spiral::SpiralGizmo;
use super::shape_gizmos::tips::TipsGizmo;
use crate::consts::{NUMBER_OF_POINTS_DIAL_INNER_RADIUS, NUMBER_OF_POINTS_DIAL_SPOKE_EXTENSION, NUMBER_OF_POINTS_DIAL_SPOKE_LENGTH};
use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::InputConnector;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::graph_modification_utils::ProtoNodeParameters;
use crate::messages::tool::common_functionality::snap_session::{SnapSession, SnapView};
use glam::{DAffine2, DVec2};
use graph_craft::ProtoNodeIdentifier;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeInput};
use graphene_std::ParameterRef;
use graphene_std::vector::generator_nodes::{arc, arrow, circle, grid, heart, line, rectangle, regular_polygon, spiral, star};
use std::f64::consts::TAU;
use std::fmt::Debug;

/// How near the pointer has to be to a handle to take hold of it, in viewport pixels.
pub const HANDLE_REACH: f64 = 6.;

/// Tells a handle apart from the others of its shape, whatever the shape's parameters are changed to.
pub type HandleId = usize;

/// Reads a shape from the node that generates it, unless it's one that another node sets the parameters of or that has no size.
type ReadShape = fn(&ShapeSource) -> Option<Box<dyn ShapeGizmo>>;

/// The nodes that generate the shapes with gizmos.
pub static SHAPES: [(ProtoNodeIdentifier, ReadShape); 10] = [
	(star::IDENTIFIER, |source| Some(Box::new(TipsGizmo::of_star(source)?))),
	(regular_polygon::IDENTIFIER, |source| Some(Box::new(TipsGizmo::of_polygon(source)?))),
	(heart::IDENTIFIER, |source| Some(Box::new(HeartGizmo::read(source)?))),
	(arc::IDENTIFIER, |source| Some(Box::new(ArcGizmo::read(source)?))),
	(circle::IDENTIFIER, |source| Some(Box::new(CircleGizmo::read(source)?))),
	(grid::IDENTIFIER, |source| Some(Box::new(GridGizmo::read(source)?))),
	(spiral::IDENTIFIER, |source| Some(Box::new(SpiralGizmo::read(source)?))),
	(rectangle::IDENTIFIER, |source| Some(Box::new(RectangleGizmo::read(source)?))),
	(line::IDENTIFIER, |source| Some(Box::new(LineEndsGizmo::of_line(source)?))),
	(arrow::IDENTIFIER, |source| Some(Box::new(LineEndsGizmo::of_arrow(source)?))),
];

/// What a shape is read from, which is either as the document has it now or as a render had it.
pub struct ShapeSource<'a> {
	pub parameters: ProtoNodeParameters<'a>,
	/// The bounds of what the layer draws, in its own space.
	pub bounds: Option<[DVec2; 2]>,
}

/// A shape with handles that change its parameters, as they were when it was read.
pub trait ShapeGizmo: CloneShapeGizmo + Debug + Send + Sync {
	/// The handles, of which the shape may be too small in the viewport to have room for some. Of those equally near the pointer, the first is taken hold of.
	fn handles(&self, to_viewport: DAffine2, pointer: DVec2) -> Vec<GizmoHandle>;

	/// Changes the shape's parameters from what they were as the drag began, and returns the handle that's then held, which is another if they've traded places.
	fn drag(&mut self, drag: &GizmoDrag, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) -> HandleId;

	/// Draws what the held handle is measured against, given the drag if there's one under way.
	fn draw_guides(&self, _handle: HandleId, _drag: Option<&GizmoDrag>, _to_viewport: DAffine2, _overlay_context: &mut OverlayContext) {}

	/// Names the parameter that the handle changes, and gives its value and unit.
	fn label(&self, _handle: HandleId) -> Option<(&'static str, f64, &'static str)> {
		None
	}

	/// Whether another handle makes way for the one that's hovered, or its guides.
	fn hides_beside(&self, _hovered: HandleId, _other: HandleId) -> bool {
		false
	}

	/// Whether the handles are the ends of a line, which move rather than change a parameter.
	fn is_line(&self) -> bool {
		false
	}
}

pub trait CloneShapeGizmo {
	fn boxed_clone(&self) -> Box<dyn ShapeGizmo>;
}

impl<T: ShapeGizmo + Clone + 'static> CloneShapeGizmo for T {
	fn boxed_clone(&self) -> Box<dyn ShapeGizmo> {
		Box::new(self.clone())
	}
}

impl Clone for Box<dyn ShapeGizmo> {
	fn clone(&self) -> Self {
		(**self).boxed_clone()
	}
}

/// A handle of a shape in the viewport.
#[derive(Clone, Debug)]
pub struct GizmoHandle {
	pub id: HandleId,
	pub position: DVec2,
	pub cursor: MouseCursorIcon,
	/// Whether the shape is large enough in the viewport for the handle to be shown and taken hold of, rather than only stay while it's dragged.
	pub has_room: bool,
	kind: HandleKind,
}

#[derive(Clone, Debug)]
enum HandleKind {
	Point,
	/// Spokes around the position in the given directions, with room for the origin and pivot between them.
	Dial {
		spokes: Vec<DVec2>,
		/// Whether it's drawn while it isn't held.
		shown: bool,
	},
}

impl GizmoHandle {
	pub fn new(id: HandleId, position: DVec2, cursor: MouseCursorIcon) -> Self {
		Self {
			id,
			position,
			cursor,
			has_room: true,
			kind: HandleKind::Point,
		}
	}

	/// A dial that's turned by dragging left and right on screen, however the shape is turned.
	pub fn dial(id: HandleId, center: DVec2, spokes: Vec<DVec2>, shown: bool) -> Self {
		Self {
			id,
			position: center,
			cursor: MouseCursorIcon::Resize { degrees: 0 },
			has_room: true,
			kind: HandleKind::Dial { spokes, shown },
		}
	}

	/// How far the pointer is from the handle, if it's within reach. A dial can reach the other handles of a small shape, which come first.
	pub fn reached_from(&self, pointer: DVec2) -> Option<f64> {
		let distance = self.position.distance(pointer);
		match self.kind {
			HandleKind::Point => (distance <= HANDLE_REACH).then_some(distance),
			HandleKind::Dial { .. } => (NUMBER_OF_POINTS_DIAL_INNER_RADIUS..NUMBER_OF_POINTS_DIAL_SPOKE_LENGTH).contains(&distance).then_some(f64::INFINITY),
		}
	}

	pub fn draw(&self, held: bool, overlay_context: &mut OverlayContext) {
		match &self.kind {
			HandleKind::Point => overlay_context.manipulator_handle(self.position, held, None),
			HandleKind::Dial { spokes, shown } => {
				let length = NUMBER_OF_POINTS_DIAL_SPOKE_LENGTH * if held { NUMBER_OF_POINTS_DIAL_SPOKE_EXTENSION } else { 1. };
				for &spoke in spokes.iter().filter(|_| held || *shown) {
					overlay_context.line(self.position + spoke * NUMBER_OF_POINTS_DIAL_INNER_RADIUS, self.position + spoke * length, None, None);
				}
			}
		}
	}
}

/// Whether positions can be brought back through the transform, which they can't from a shape squashed flat.
pub fn is_invertible(transform: DAffine2) -> bool {
	transform.matrix2.determinant().recip().is_finite()
}

/// A drag of a shape's handle, measured from where it began.
#[derive(Clone, Debug)]
pub struct GizmoDrag {
	pub layer: LayerNodeIdentifier,
	pub node: NodeId,
	/// The handle that was taken hold of.
	pub handle: HandleId,
	/// Where that handle was, in the layer's own space.
	pub handle_start: DVec2,
	/// Where that handle was, in document space.
	pub handle_start_in_document: DVec2,
	/// Where the pointer was, in document space.
	pub start: DVec2,
	/// From the layer's own space to document space, as the drag began.
	pub to_document: DAffine2,
	/// How far the pointer has gone around the layer's origin, in radians in the layer's own space, counting whole turns.
	pub turned: f64,
	/// The pointer's direction from the layer's origin that the turn is measured from, in the layer's own space.
	turned_from: DVec2,
	/// The identity of the value that the parameter is snapped to, if it is.
	pub snapped_to: Option<u64>,
}

impl GizmoDrag {
	/// Takes hold of a handle that's at a position in the viewport.
	pub fn new(layer: LayerNodeIdentifier, node: NodeId, handle: HandleId, position: DVec2, view: SnapView) -> Self {
		let metadata = view.document.metadata();
		let to_document = metadata.transform_to_document_as_rendered(layer);
		let handle_start = metadata.document_to_viewport_placing(layer).inverse().transform_point2(position);
		let start = metadata.document_to_viewport.inverse().transform_point2(view.input.mouse.position);

		// Only a line, which doesn't go by its own space, can be dragged while squashed flat
		let in_layer = |position: DVec2| {
			if is_invertible(to_document) {
				to_document.inverse().transform_point2(position)
			} else {
				DVec2::ZERO
			}
		};
		Self {
			layer,
			node,
			handle,
			handle_start: in_layer(handle_start),
			handle_start_in_document: handle_start,
			start,
			to_document,
			turned: 0.,
			turned_from: in_layer(start),
			snapped_to: None,
		}
	}

	/// From the layer's own space, as it was when the drag began, to the viewport as it is now.
	pub fn to_viewport(&self, view: SnapView) -> DAffine2 {
		view.document.metadata().document_to_viewport * self.to_document
	}

	/// Follows the pointer around the layer's origin, however many times it goes.
	pub fn follow_turn(&mut self, view: SnapView) {
		let to_viewport = self.to_viewport(view);
		if !is_invertible(to_viewport) {
			return;
		}
		let pointer = to_viewport.inverse().transform_point2(view.input.mouse.position);

		// Taken hold of at the origin, the handle has no direction until the pointer leaves there
		if to_viewport.transform_vector2(self.turned_from).length() < 1. {
			self.turned_from = pointer;
		}
		if let Some(turn) = self.turned_from.try_angle_to(pointer).filter(|turn| turn.is_finite()) {
			self.turned = turn + ((self.turned - turn) / TAU).round() * TAU;
		}
	}

	/// How far the pointer has gone, in the viewport.
	pub fn travel_in_viewport(&self, view: SnapView) -> DVec2 {
		view.input.mouse.position - view.document.metadata().document_to_viewport.transform_point2(self.start)
	}

	/// How far the pointer has gone, in the layer's own space.
	pub fn travel(&self, view: SnapView) -> DVec2 {
		let to_viewport = self.to_viewport(view);
		if !is_invertible(to_viewport) {
			return DVec2::ZERO;
		}
		to_viewport.inverse().transform_vector2(self.travel_in_viewport(view))
	}

	/// Sets a parameter of the shape's node.
	pub fn set(&self, parameter: impl Into<ParameterRef>, value: TaggedValue, responses: &mut VecDeque<Message>) {
		responses.add(NodeGraphMessage::SetInput {
			input_connector: InputConnector::node(self.node, parameter),
			input: NodeInput::value(value, false),
		});
	}
}
