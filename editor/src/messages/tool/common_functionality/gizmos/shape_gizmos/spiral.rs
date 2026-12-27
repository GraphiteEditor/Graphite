//! Handles on the ends of a spiral, which wind more or fewer turns onto it.

use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::gizmos::shape_gizmo::{GizmoDrag, GizmoHandle, HandleId, ShapeGizmo, ShapeSource};
use crate::messages::tool::common_functionality::shapes::shape_utility::{pointer_travel_per_radian, spiral_parameters};
use crate::messages::tool::common_functionality::snap_session::{Kind, SnapSession, SnapView, ValueCandidate};
use glam::{DAffine2, DVec2};
use graph_craft::document::value::TaggedValue;
use graphene_std::vector::algorithms::shapes::SpiralCurve;
use graphene_std::vector::generator_nodes::spiral;
use graphene_std::vector::misc::SpiralType;
use std::f64::consts::TAU;

/// The end comes first, so where the ends meet it's the one taken hold of.
const END: HandleId = 0;
const START: HandleId = 1;

#[derive(Clone, Copy, Debug)]
pub struct SpiralGizmo {
	curve: SpiralCurve,
	turns: f64,
	outer_radius: f64,
	/// In degrees, as stored in the node.
	start_angle: f64,
}

impl SpiralGizmo {
	pub fn read(source: &ShapeSource) -> Option<Self> {
		let (spiral_type, start_angle, inner_radius, outer_radius, turns, _) = spiral_parameters(&source.parameters)?;
		Some(Self {
			curve: SpiralCurve::new(spiral_type, inner_radius, outer_radius, turns, start_angle.to_radians()),
			turns,
			outer_radius,
			start_angle,
		})
	}

	/// How much the outer radius grows as the spiral gains a number of turns, keeping its growth and tightness the same.
	fn outer_radius_change(&self, turns_gained: f64) -> f64 {
		let growth_factor = self.curve.growth_factor;
		match self.curve.spiral_type {
			SpiralType::Archimedean => turns_gained * growth_factor * TAU,
			SpiralType::Logarithmic => self.outer_radius * ((growth_factor * TAU * turns_gained).exp() - 1.),
		}
	}

	/// The start angle in degrees, the turns, and the inner radius that dragging the start writes for a number of turns.
	/// The start moves along the spiral as turns come off or are added, leaving the rest of the spiral where it was.
	fn start_dragged_to(&self, turns: f64) -> (f64, f64, f64) {
		let curve = self.curve;
		let mut turns = turns.max(0.5);

		// An Archimedean spiral gains turns at its start only until its radius there shrinks to the center
		if curve.spiral_type == SpiralType::Archimedean && curve.growth_factor > 0. {
			turns = turns.min(self.turns + curve.inner_radius / (curve.growth_factor * TAU));
		}

		let turns_taken_off = self.turns - turns;
		let inner_radius = curve.radius(turns_taken_off * TAU).max(0.);
		(self.start_angle + turns_taken_off * 360., turns, inner_radius)
	}

	/// The number of turns that the pointer asks for, snapped to whole and half turns as judged by how far the pointer travels around the center on screen.
	fn dragged_turns(&self, drag: &GizmoDrag, view: SnapView, snap_session: &mut SnapSession) -> f64 {
		// The spiral winds the opposite way from how the turn is measured, and dragging the start takes turns away rather than adding them
		let turns_gained = -drag.turned / TAU;
		let free_turns = self.turns + if drag.handle == START { -turns_gained } else { turns_gained };
		if !free_turns.is_finite() {
			return free_turns;
		}

		// The turns follow the pointer's angle in the spiral's own space, which a stretched spiral spaces unevenly on screen
		let to_viewport = drag.to_viewport(view);
		let on_screen_per_turn = TAU * pointer_travel_per_radian(to_viewport, view.input.mouse.position);

		let position_of = |turns: f64| {
			let turns_from_start = if drag.handle == START { self.turns - self.start_dragged_to(turns).1 } else { turns };
			drag.to_document.transform_point2(self.curve.point(turns_from_start * TAU))
		};

		// The whole and half turns around the asked-for number, counted in half turns
		let nearest_half_turns = (free_turns * 2.).round() as i64;
		let candidates: Vec<ValueCandidate> = (nearest_half_turns.saturating_sub(2).max(1)..=nearest_half_turns.saturating_add(2))
			.map(|half_turns| ValueCandidate {
				value: half_turns as f64 / 2.,
				kind: if half_turns % 2 == 0 { Kind::WholeValue } else { Kind::AngleStep },
				identity: half_turns as u64,
			})
			.collect();

		snap_session.snap_value(view, position_of, free_turns, on_screen_per_turn, &candidates)
	}
}

impl ShapeGizmo for SpiralGizmo {
	fn handles(&self, to_viewport: DAffine2, _pointer: DVec2) -> Vec<GizmoHandle> {
		let ends = [(END, self.turns * TAU), (START, 0.)];
		let handle = |(id, angle): (HandleId, f64)| GizmoHandle::new(id, to_viewport.transform_point2(self.curve.point(angle)), MouseCursorIcon::Default);
		ends.map(handle).into()
	}

	fn drag(&mut self, drag: &GizmoDrag, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) -> HandleId {
		let turns = self.dragged_turns(drag, view, snap_session);

		if drag.handle == START {
			let (start_angle, turns, inner_radius) = self.start_dragged_to(turns);
			if !inner_radius.is_finite() {
				return drag.handle;
			}
			drag.set(spiral::StartAngleInput, TaggedValue::Number(start_angle), responses);
			drag.set(spiral::TurnsInput, TaggedValue::Number(turns), responses);
			drag.set(spiral::InnerRadiusInput, TaggedValue::Number(inner_radius), responses);
		} else {
			// The outer radius grows by the turns actually gained, so the spiral keeps its growth and tightness
			let turns = turns.max(0.5);
			let outer_radius = self.outer_radius + self.outer_radius_change(turns - self.turns);
			if !outer_radius.is_finite() {
				return drag.handle;
			}
			drag.set(spiral::TurnsInput, TaggedValue::Number(turns), responses);
			drag.set(spiral::OuterRadiusInput, TaggedValue::Number(outer_radius.max(0.1)), responses);
		}

		drag.handle
	}

	fn label(&self, _handle: HandleId) -> Option<(&'static str, f64, &'static str)> {
		Some(("Turns", self.turns, ""))
	}
}
