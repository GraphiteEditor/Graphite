//! Handles on the ends of an arc, which change how far it sweeps, and one between them for its radius.

use super::circle::{EqualRadii, dragged_radius, radius_handle};
use crate::consts::GIZMO_HIDE_THRESHOLD;
use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::portfolio::document::overlays::utility_functions::text_width;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::gizmos::shape_gizmo::{GizmoDrag, GizmoHandle, HandleId, ShapeGizmo, ShapeSource};
use crate::messages::tool::common_functionality::shapes::shape_utility::{arc_parameters, calculate_arc_text_transform, format_rounded, pointer_travel_per_radian};
use crate::messages::tool::common_functionality::snap_session::{Kind, SnapSession, SnapView, ValueCandidate};
use glam::{DAffine2, DVec2};
use graph_craft::document::value::TaggedValue;
use graphene_std::vector::generator_nodes::arc;

/// The end comes first, so where the ends meet it's the one taken hold of.
const END: HandleId = 0;
const START: HandleId = 1;
const RADIUS: HandleId = 2;

#[derive(Clone, Debug)]
pub struct ArcGizmo {
	radius: f64,
	/// The start and sweep angles, in degrees.
	start_angle: f64,
	sweep_angle: f64,
	equal_radii: EqualRadii,
}

impl ArcGizmo {
	pub fn read(source: &ShapeSource) -> Option<Self> {
		let (radius, start_angle, sweep_angle, _) = arc_parameters(&source.parameters)?;
		Some(Self {
			radius,
			start_angle,
			sweep_angle,
			equal_radii: EqualRadii::default(),
		})
	}

	fn point_at(&self, degrees: f64) -> DVec2 {
		self.radius * DVec2::from_angle(degrees.to_radians())
	}

	/// Where the end or the start is, in the layer's own space.
	fn end_point(&self, handle: HandleId) -> DVec2 {
		self.point_at(self.start_angle + if handle == END { self.sweep_angle } else { 0. })
	}

	/// From the center toward the middle of the arc.
	fn spoke(&self) -> DVec2 {
		DVec2::from_angle((self.start_angle + self.sweep_angle / 2.).to_radians()) * self.radius.signum()
	}

	/// Sweeps the arc between the end being dragged and the other, which stays put. They trade places each time one is dragged past the other.
	fn drag_end(&self, drag: &GizmoDrag, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) -> HandleId {
		let turned = drag.turned.to_degrees();
		let end_angle = self.start_angle + self.sweep_angle;

		// Past a full turn the arc shrinks from its other side until there's none of it left, then grows again
		let (dragged_sweep, fixed_angle, passed_angle) = if drag.handle == END {
			(self.sweep_angle + turned, self.start_angle, self.start_angle + 360.)
		} else {
			(self.sweep_angle - turned, end_angle, end_angle - 360.)
		};
		let unfolded = dragged_sweep.rem_euclid(720.);
		let passed = unfolded > 360.;
		let held = if (drag.handle == END) != passed { END } else { START };
		let (free_sweep, fixed_angle) = if passed { (720. - unfolded, passed_angle) } else { (unfolded, fixed_angle) };

		// The sweep follows the pointer's angle in the arc's own space, which a stretched arc spaces unevenly on screen
		let to_viewport = drag.to_viewport(view);
		let on_screen_per_degree = pointer_travel_per_radian(to_viewport, view.input.mouse.position).to_radians();

		let position_of = |sweep: f64| drag.to_document.transform_point2(self.point_at(if held == END { fixed_angle + sweep } else { fixed_angle - sweep }));
		let sweep = snap_session.snap_value(view, position_of, free_sweep, on_screen_per_degree, &snap_angles());

		// A start that moves is kept within half a turn of zero
		let start = if held == END { fixed_angle } else { fixed_angle - sweep };
		let is_within = start == self.start_angle || start.abs() <= 180.;
		let start = if is_within { start } else { (start + 180.).rem_euclid(360.) - 180. };

		drag.set(arc::StartAngleInput, TaggedValue::Number(start), responses);
		drag.set(arc::SweepAngleInput, TaggedValue::Number(sweep), responses);
		held
	}
}

impl ShapeGizmo for ArcGizmo {
	fn handles(&self, to_viewport: DAffine2, _pointer: DVec2) -> Vec<GizmoHandle> {
		let ends = [END, START].map(|id| GizmoHandle::new(id, to_viewport.transform_point2(self.end_point(id)), MouseCursorIcon::Default));
		let ends = ends.into_iter().filter(|handle| handle.position.distance(to_viewport.translation) >= GIZMO_HIDE_THRESHOLD);
		ends.chain(radius_handle(RADIUS, self.spoke(), self.radius, to_viewport)).collect()
	}

	fn drag(&mut self, drag: &GizmoDrag, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) -> HandleId {
		if drag.handle == RADIUS {
			let spoke = self.spoke();
			let radius = dragged_radius(self.radius, spoke, &mut self.equal_radii, drag, view, snap_session);
			drag.set(arc::RadiusInput, TaggedValue::Number(radius), responses);
			RADIUS
		} else {
			self.drag_end(drag, view, snap_session, responses)
		}
	}

	/// Where both are under the pointer, a press takes hold of the end.
	fn hides_beside(&self, hovered: HandleId, other: HandleId) -> bool {
		hovered != RADIUS && other == RADIUS
	}

	/// Measures how far the end has been turned, or the whole sweep once that's snapped.
	fn draw_guides(&self, handle: HandleId, drag: Option<&GizmoDrag>, to_viewport: DAffine2, overlay_context: &mut OverlayContext) {
		let Some(drag) = drag.filter(|_| handle != RADIUS) else { return };
		let center = to_viewport.translation;

		overlay_context.dashed_line(to_viewport.transform_point2(drag.handle_start), center, None, None, Some(5.), Some(5.), Some(0.5));

		let measured_from = if drag.snapped_to.is_some() {
			for end in [START, END] {
				overlay_context.line(to_viewport.transform_point2(self.end_point(end)), center, None, Some(2.));
			}
			self.end_point(if handle == END { START } else { END })
		} else {
			drag.handle_start
		};

		// Once it's snapped, that's from one end of the arc to the other
		let direction = match (drag.snapped_to, handle) {
			(None, _) => drag.turned,
			(_, END) => 1.,
			_ => -1.,
		};
		draw_angle(measured_from, self.end_point(handle), direction, to_viewport, overlay_context);
	}

	fn label(&self, handle: HandleId) -> Option<(&'static str, f64, &'static str)> {
		(handle == RADIUS).then_some(("Radius", self.radius, " px"))
	}
}

/// The angle about the center from one point in the layer's space to another, in degrees as it's seen in the viewport, and its size as the layer has it for a label.
/// A half turn goes the way that `direction` has the sign of.
fn angle_between(from: DVec2, to: DVec2, direction: f64, to_viewport: DAffine2) -> Option<(f64, String)> {
	// Rounded so that noise can't choose the side of a half turn or the sign of zero
	let turn = (from.try_angle_to(to)?.to_degrees() * 1e6).round() / 1e6;
	let turn = if turn.abs() == 180. { turn.copysign(direction) } else { turn };

	let angle = to_viewport.transform_vector2(from).try_angle_to(to_viewport.transform_vector2(to))?;
	let seen_turn = angle.to_degrees().abs().copysign(turn * to_viewport.matrix2.determinant());
	Some((seen_turn, format!("{}°", format_rounded(-turn, 2))))
}

/// Marks the angle about the center from one point in the layer's space to another.
fn draw_angle(from: DVec2, to: DVec2, direction: f64, to_viewport: DAffine2, overlay_context: &mut OverlayContext) {
	const FONT_SIZE: f64 = 12.;

	let center = to_viewport.translation;
	let to_in_viewport = to_viewport.transform_point2(to);
	let (from_vector, to_vector) = (to_viewport.transform_vector2(from), to_viewport.transform_vector2(to));
	let Some((degrees, text)) = angle_between(from, to, direction, to_viewport) else { return };

	let from_angle = from_vector.to_angle();
	let text_transform = calculate_arc_text_transform(degrees, from_angle, center, text_width(&text, FONT_SIZE) / 2.);
	overlay_context.arc_sweep_angle(from_angle, degrees, to_in_viewport, to_vector.length(), center, &text, text_transform);
}

/// The multiples of 45° from 0° to 360°, of which 90° and 270° are right angles.
fn snap_angles() -> [ValueCandidate; 9] {
	[0, 1, 2, 3, 4, 5, 6, 7, 8].map(|step: u64| {
		let degrees = step * 45;
		ValueCandidate {
			value: degrees as f64,
			kind: if degrees == 90 || degrees == 270 { Kind::RightAngle } else { Kind::AngleStep },
			identity: degrees,
		}
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn an_angle_is_neither_a_negative_zero_nor_on_the_wrong_side_of_a_half_turn() {
		let from = 120. * DVec2::from_angle(0.35);
		for mirror in [1., -1.] {
			let to_viewport = DAffine2::from_scale_angle_translation(DVec2::new(mirror, 1.), 0.2, DVec2::new(450.3, 380.2));
			for noise in [2e-14, -2e-14] {
				let turned = |radians: f64| 120. * DVec2::from_angle(0.35 + radians + noise);
				let (_, label) = angle_between(from, turned(0.), 1., to_viewport).unwrap();
				assert_eq!(label, "0°");

				for direction in [1., -1.] {
					let (degrees, label) = angle_between(from, turned(std::f64::consts::PI), direction, to_viewport).unwrap();
					assert_eq!((degrees.signum(), label), (direction * mirror, format!("{}°", -180. * direction)));
				}
			}
		}
	}
}
