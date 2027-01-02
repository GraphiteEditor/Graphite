//! A lasso with straight sides, begun by dragging the first one and carried on by clicking to place each further corner while its key stays held.

use crate::consts::DOUBLE_CLICK_ALLOWED_TRAVEL;
use crate::messages::tool::tool_messages::tool_prelude::*;

/// The shortest drag in the viewport that can be the first side.
const MIN_SIDE_LENGTH: f64 = 12.;

/// How far to either side of the line between its ends the drag can stray, as a fraction of that line's length and at least in viewport pixels.
const STRAY_FRACTION: f64 = 0.05;
const MIN_STRAY: f64 = 3.;

/// The corners placed so far, in document space so they stay put as the view moves.
#[derive(Clone, Debug)]
pub struct PolygonalLasso {
	corners: Vec<DVec2>,
	/// The drag that was taken as the first side.
	drawn: Vec<DVec2>,
}

impl PolygonalLasso {
	/// Takes a drag through the viewport points as the first side, if it's roughly a straight line from one end to the other.
	pub fn from_drag(drawn: &[DVec2], document_to_viewport: DAffine2) -> Option<Self> {
		let (&start, &end) = (drawn.first()?, drawn.last()?);
		let length = start.distance(end);
		if length < MIN_SIDE_LENGTH {
			return None;
		}

		let direction = (end - start) / length;
		let stray = MIN_STRAY.max(length * STRAY_FRACTION);
		let on_side = |point: &DVec2| {
			let along = (point - start).dot(direction);
			(point - start).perp_dot(direction).abs() <= stray && (-stray..=length + stray).contains(&along)
		};
		if !drawn.iter().all(on_side) {
			return None;
		}

		let to_document = document_to_viewport.inverse();
		Some(Self {
			corners: [start, end].map(|corner| to_document.transform_point2(corner)).to_vec(),
			drawn: drawn.iter().map(|&point| to_document.transform_point2(point)).collect(),
		})
	}

	/// Adds a corner at the viewport position, unless it's a double-click's second press on the last one.
	pub fn place(&mut self, position: DVec2, document_to_viewport: DAffine2) {
		let is_repeat = |&corner: &DVec2| document_to_viewport.transform_point2(corner).distance(position) <= DOUBLE_CLICK_ALLOWED_TRAVEL;
		if !self.corners.last().is_some_and(is_repeat) {
			self.corners.push(document_to_viewport.inverse().transform_point2(position));
		}
	}

	/// Whether there are enough corners to go around an area.
	pub fn encloses(&self) -> bool {
		self.corners.len() > 2
	}

	/// The outline in the viewport as it would be with a corner placed at the pointer.
	pub fn preview(&self, pointer: DVec2, document_to_viewport: DAffine2) -> Vec<DVec2> {
		self.corners.iter().map(|&corner| document_to_viewport.transform_point2(corner)).chain([pointer]).collect()
	}

	/// The finished outline in the viewport, which is the drag as it was drawn if no corner was placed since.
	pub fn outline(&self, document_to_viewport: DAffine2) -> Vec<DVec2> {
		let outline = if self.encloses() { &self.corners } else { &self.drawn };
		outline.iter().map(|&point| document_to_viewport.transform_point2(point)).collect()
	}
}

/// How to begin a polygonal lasso while one is dragged, or to go on with it once it's underway.
pub fn polygonal_lasso_hint(underway: bool) -> HintGroup {
	let (motion, label) = if underway {
		(MouseMotion::Lmb, "Place Polygonal Selection Point")
	} else {
		(MouseMotion::LmbDrag, "(Straight Line Gesture) Polygonal Lasso")
	};
	HintGroup(vec![HintInfo::keys_and_mouse([Key::Control], motion, label)])
}

#[cfg(test)]
mod test_polygonal_lasso {
	use super::*;

	fn begins(drawn: &[(f64, f64)]) -> bool {
		let drawn: Vec<DVec2> = drawn.iter().map(|&(x, y)| DVec2::new(x, y)).collect();
		PolygonalLasso::from_drag(&drawn, DAffine2::IDENTITY).is_some()
	}

	#[test]
	fn only_a_roughly_straight_drag_is_a_first_side() {
		assert!(begins(&[(0., 0.), (100., 40.)]));
		assert!(begins(&[(0., 0.), (50., 4.), (120., -5.), (200., 3.)]), "a hand's wobble is allowed");

		assert!(!begins(&[]));
		assert!(!begins(&[(0., 0.), (5., 0.)]), "it's too short to tell");
		assert!(!begins(&[(0., 0.), (50., 30.), (100., 0.)]), "it's an arc");
		assert!(!begins(&[(0., 0.), (200., 2.), (100., 0.)]), "it doubles back");
		assert!(!begins(&[(0., 0.), (100., 0.), (100., 100.), (0., 100.), (0., 0.)]), "it goes around an area");
	}

	#[test]
	fn corners_stay_put_in_the_document() {
		let zoomed = DAffine2::from_scale_angle_translation(DVec2::splat(2.), 0., DVec2::new(10., 0.));
		let drawn = [DVec2::ZERO, DVec2::new(50., 1.), DVec2::new(100., 0.)];
		let mut lasso = PolygonalLasso::from_drag(&drawn, zoomed).unwrap();
		assert_eq!(lasso.outline(zoomed), drawn, "it's only the drag until a third corner is placed");

		lasso.place(DVec2::new(50., 80.), zoomed);
		lasso.place(DVec2::new(51., 78.), zoomed);
		assert_eq!(lasso.outline(zoomed), [DVec2::ZERO, DVec2::new(100., 0.), DVec2::new(50., 80.)]);
		assert_eq!(lasso.outline(DAffine2::IDENTITY), [DVec2::new(-5., 0.), DVec2::new(45., 0.), DVec2::new(20., 40.)]);
	}
}
