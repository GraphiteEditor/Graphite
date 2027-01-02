//! Handles on the vertices of a star or polygon, which change its radii, and a dial in the middle for how many there are.

use crate::consts::{COLOR_OVERLAY_RED, GIZMO_HIDE_THRESHOLD};
use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::gizmos::shape_gizmo::{GizmoDrag, GizmoHandle, HandleId, ShapeGizmo, ShapeSource};
use crate::messages::tool::common_functionality::shapes::shape_utility::{polygon_parameters, star_parameters};
use crate::messages::tool::common_functionality::snap_session::{Kind, SnapSession, SnapView, ValueCandidate};
use glam::{DAffine2, DVec2};
use graph_craft::document::value::TaggedValue;
use graphene_std::vector::algorithms::shapes::polyline_bezpath;
use graphene_std::vector::generator_nodes::{regular_polygon, star};
use graphene_std::vector::misc::dvec2_to_point;
use kurbo::Shape;
use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_4, PI, SQRT_2, TAU};

/// The dial that changes how many sides there are, where the vertices' handles have the IDs from zero.
const DIAL: HandleId = HandleId::MAX;

/// The least distance from a shape's center to its tips, in viewport pixels, that has room for the dial apart from their handles.
const MIN_RADIUS_FOR_DIAL: f64 = 2. * GIZMO_HIDE_THRESHOLD;
/// How far the dial is dragged in the viewport for each side.
const DIAL_TRAVEL_PER_SIDE: f64 = 25.;

/// The one radius of a polygon, or the two that a star's vertices alternate between.
#[derive(Clone, Copy, Debug)]
enum Radii {
	Polygon(f64),
	Star([f64; 2]),
}

#[derive(Clone, Copy, Debug)]
pub struct TipsGizmo {
	sides: u32,
	radii: Radii,
}

impl TipsGizmo {
	pub fn of_star(source: &ShapeSource) -> Option<Self> {
		let (sides, radius1, radius2) = star_parameters(&source.parameters)?;
		let radii = Radii::Star([radius1, radius2]);
		Some(Self { sides, radii })
	}

	pub fn of_polygon(source: &ShapeSource) -> Option<Self> {
		let (sides, radius) = polygon_parameters(&source.parameters)?;
		let radii = Radii::Polygon(radius);
		Some(Self { sides, radii })
	}

	fn vertex_count(&self) -> usize {
		match self.radii {
			Radii::Polygon(_) => self.sides as usize,
			Radii::Star(_) => 2 * self.sides as usize,
		}
	}

	fn radius(&self, vertex: i64) -> f64 {
		match self.radii {
			Radii::Polygon(radius) => radius,
			Radii::Star(radii) => radii[vertex.rem_euclid(2) as usize],
		}
	}

	/// The direction from the center to a vertex with a positive radius, clockwise from the top in the layer's own space.
	fn spoke(&self, vertex: i64) -> DVec2 {
		let angle = vertex as f64 * TAU / self.vertex_count() as f64;
		DVec2::new(angle.sin(), -angle.cos())
	}

	fn vertex(&self, vertex: i64) -> DVec2 {
		self.spoke(vertex) * self.radius(vertex)
	}

	/// The dial with a spoke toward each tip, which only shows once the pointer is inside the shape.
	fn dial(&self, to_viewport: DAffine2, pointer: DVec2) -> Option<GizmoHandle> {
		let center = to_viewport.translation;
		if to_viewport.transform_point2(self.vertex(0)).distance(center) <= MIN_RADIUS_FOR_DIAL {
			return None;
		}

		// The spokes point the same ways whichever of a star's radii is the larger
		let largest = match self.radii {
			Radii::Polygon(radius) => radius,
			Radii::Star([first, second]) => first.abs().max(second.abs()).copysign(first),
		};
		let tips = (0..self.sides).map(|i| {
			let angle = i as f64 * TAU / self.sides as f64;
			to_viewport.transform_vector2(DVec2::new(angle.sin(), -angle.cos()) * largest)
		});
		let spokes = tips.filter(|tip| tip.length() >= MIN_RADIUS_FOR_DIAL).map(|tip| tip.normalize()).collect();

		let outline = polyline_bezpath((0..self.vertex_count() as i64).map(|i| to_viewport.transform_point2(self.vertex(i))), true);
		let inside = outline.winding(dvec2_to_point(pointer)) != 0;
		Some(GizmoHandle::dial(DIAL, center, spokes, inside))
	}

	/// The radii that a vertex of a star snaps to when its radius is on the same side of the center as the other one's.
	/// The first two give the star right-angled tips, and the rest line the tips up with other vertices. O(n) in the sides.
	fn snap_radii(&self, vertex: i64, radius: f64) -> Vec<f64> {
		let Radii::Star(_) = self.radii else { return Vec::new() };
		let other_radius = self.radius(vertex + 1);
		if other_radius.signum() != radius.signum() {
			return Vec::new();
		}

		let sides = self.sides as f64;
		let angle = (FRAC_PI_4 * 3. - PI / sides).sin();
		let mut snap_radii = vec![other_radius / angle * FRAC_1_SQRT_2, other_radius * angle * SQRT_2];

		for i in 1..self.sides {
			let i = i as f64;
			let denominator = 2. * ((PI * (i - 1.)) / sides).cos() * ((PI * i) / sides).sin();
			let factor = ((2. * PI * i) / sides).sin() / denominator;
			if factor < 0. {
				break;
			}

			if other_radius.abs() * factor > 1e-6 {
				snap_radii.push(other_radius * factor);
			}
			snap_radii.push(other_radius / factor);
		}

		snap_radii
	}

	/// Shows what a star's vertex is snapped to, by the index of its radius among the [`Self::snap_radii`].
	fn draw_snap_guides(&self, vertex: i64, snapped_to: i64, to_viewport: DAffine2, overlay_context: &mut OverlayContext) {
		let mut line = |start: DVec2, end: DVec2| overlay_context.line(to_viewport.transform_point2(start), to_viewport.transform_point2(end), Some(COLOR_OVERLAY_RED), Some(3.));

		// The tip made into a right angle, either the outer one beside the dragged vertex or that vertex itself
		if snapped_to < 2 {
			let tip = if snapped_to == 0 { vertex - 1 } else { vertex };
			let [corner, before, after] = [tip, tip - 1, tip + 1].map(|index| self.vertex(index));
			line(before, corner);
			line(corner, after);

			let mark_size = before.distance(corner) * 0.2;
			let directions = [before - corner, after - corner, -corner].map(|direction| direction.try_normalize());
			if let [Some(toward_before), Some(toward_after), Some(inward)] = directions {
				let mark_corner = corner + inward * SQRT_2 * mark_size;
				line(corner + toward_before * mark_size, mark_corner);
				line(mark_corner, corner + toward_after * mark_size);
			}
			return;
		}

		// The vertices in line with the dragged one, on both sides alike
		let (from, target) = if snapped_to % 2 != 0 {
			(vertex, vertex + snapped_to - 1)
		} else {
			(vertex - 1, vertex + snapped_to - 1)
		};
		for index in [target, 2 * from - target] {
			line(self.vertex(from), self.vertex(index));
		}
	}

	fn drag_dial(&self, drag: &GizmoDrag, view: SnapView, responses: &mut VecDeque<Message>) {
		let travel = drag.travel_in_viewport(view);
		let sides_added = (travel.length() / DIAL_TRAVEL_PER_SIDE).round() * travel.x.signum();
		let sides = TaggedValue::Integer((self.sides as i64 + sides_added as i64).max(3));
		match self.radii {
			Radii::Polygon(_) => drag.set(regular_polygon::SidesInput, sides, responses),
			Radii::Star(_) => drag.set(star::SidesInput, sides, responses),
		}
	}

	fn drag_vertex(&self, drag: &GizmoDrag, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) {
		let vertex = drag.handle as i64;
		let spoke = self.spoke(vertex);
		let free_radius = self.radius(vertex) + drag.travel(view).dot(spoke);

		let candidates: Vec<ValueCandidate> = self
			.snap_radii(vertex, free_radius)
			.into_iter()
			.enumerate()
			.filter(|(_, value)| value.is_finite())
			.map(|(index, value)| ValueCandidate {
				value,
				kind: if index < 2 { Kind::RightAngle } else { Kind::Through },
				identity: index as u64,
			})
			.collect();

		// Judged by how far the handle moves along its spoke on screen
		let on_screen_per_unit = drag.to_viewport(view).transform_vector2(spoke).length();
		let position_of = |radius: f64| drag.to_document.transform_point2(spoke * radius);
		let radius = TaggedValue::Number(snap_session.snap_value(view, position_of, free_radius, on_screen_per_unit, &candidates));

		match self.radii {
			Radii::Polygon(_) => drag.set(regular_polygon::RadiusInput, radius, responses),
			Radii::Star(_) if vertex % 2 == 0 => drag.set(star::Radius1Input, radius, responses),
			Radii::Star(_) => drag.set(star::Radius2Input, radius, responses),
		}
	}
}

impl ShapeGizmo for TipsGizmo {
	fn handles(&self, to_viewport: DAffine2, pointer: DVec2) -> Vec<GizmoHandle> {
		let vertices = (0..self.vertex_count()).map(|id| GizmoHandle::new(id, to_viewport.transform_point2(self.vertex(id as i64)), MouseCursorIcon::Default));
		let vertices = vertices.map(|mut handle| {
			handle.has_room = handle.position.distance(to_viewport.translation) >= GIZMO_HIDE_THRESHOLD;
			handle
		});
		vertices.chain(self.dial(to_viewport, pointer)).collect()
	}

	fn drag(&mut self, drag: &GizmoDrag, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) -> HandleId {
		if drag.handle == DIAL {
			self.drag_dial(drag, view, responses);
		} else {
			self.drag_vertex(drag, view, snap_session, responses);
		}
		drag.handle
	}

	/// Draws the ray that a vertex moves along, with ticks across it at the radii that it snaps to, or else what it's snapped to.
	fn draw_guides(&self, handle: HandleId, drag: Option<&GizmoDrag>, to_viewport: DAffine2, overlay_context: &mut OverlayContext) {
		if handle == DIAL {
			return;
		}
		let vertex = handle as i64;
		if let Some(snapped_to) = drag.and_then(|drag| drag.snapped_to) {
			self.draw_snap_guides(vertex, snapped_to as i64, to_viewport, overlay_context);
			return;
		}

		let Some(direction) = to_viewport.transform_vector2(self.vertex(vertex)).try_normalize() else {
			return;
		};
		let center = to_viewport.translation;
		let viewport_diagonal = overlay_context.viewport.size().into_dvec2().length();
		overlay_context.line(center, center + direction * viewport_diagonal, None, None);

		let across = direction.perp() * 5.;
		for radius in self.snap_radii(vertex, self.radius(vertex)).into_iter().filter(|radius| radius.is_finite()) {
			let tick = to_viewport.transform_point2(self.spoke(vertex) * radius);
			overlay_context.line(tick - across, tick + across, None, Some(2.));
		}
	}

	fn label(&self, handle: HandleId) -> Option<(&'static str, f64, &'static str)> {
		if handle == DIAL {
			return Some(("Sides", self.sides as f64, ""));
		}
		let name = match self.radii {
			Radii::Polygon(_) => "Radius",
			Radii::Star(_) if handle.is_multiple_of(2) => "Radius 1",
			Radii::Star(_) => "Radius 2",
		};
		Some((name, self.radius(handle as i64), " px"))
	}

	fn hides_beside(&self, _hovered: HandleId, _other: HandleId) -> bool {
		true
	}
}
