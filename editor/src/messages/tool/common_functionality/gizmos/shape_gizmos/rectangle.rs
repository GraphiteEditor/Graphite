//! A dot inside each corner of a rectangle, which rounds the corners by being dragged in from them.

use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::gizmos::shape_gizmo::{GizmoDrag, GizmoHandle, HandleId, ShapeGizmo, ShapeSource};
use crate::messages::tool::common_functionality::snap_session::{SnapSession, SnapView};
use crate::messages::tool::tool_messages::tool_prelude::Key;
use glam::{DAffine2, DVec2};
use graph_craft::document::value::TaggedValue;
use graphene_std::vector::algorithms::shapes::fitted_corner_radii;
use graphene_std::vector::generator_nodes::rectangle;
use graphene_std::vector::misc::BoxCorners;

/// How far in from both sides of a sharp corner its dot is, in viewport pixels. A press goes to it before the transform cage's corner, which is still free on the outside.
const OFFSET: f64 = 10.;
/// The least distance from the rectangle's middle to its sides that has room for the dots.
const MIN_HALF_SIZE: f64 = 24.;

/// The corners clockwise from the top left, as the Rectangle node orders their radii.
const CORNERS: [DVec2; 4] = [DVec2::new(-1., -1.), DVec2::new(1., -1.), DVec2::new(1., 1.), DVec2::new(-1., 1.)];

/// The rounding of a rectangle's corners, which have a dot each with the corner's index as its ID.
#[derive(Clone, Copy, Debug)]
pub struct RectangleGizmo {
	/// As they're drawn, which is smaller than they're set to where those don't fit.
	radii: [f64; 4],
	individual: bool,
	/// Which way each axis is mirrored by a negative size.
	mirror: DVec2,
	half_size: DVec2,
}

impl RectangleGizmo {
	pub fn read(source: &ShapeSource) -> Option<Self> {
		let parameters = &source.parameters;
		let Some(TaggedValue::BoxCorners(radii)) = parameters.value(rectangle::CornersInput) else {
			return None;
		};
		let [min, max] = source.bounds?;
		let radii = BoxCorners::from(radii.clone()).to_corner_values();
		let mirrored = |value: Option<&TaggedValue>| if matches!(value, Some(&TaggedValue::Number(size)) if size < 0.) { -1. } else { 1. };

		Some(Self {
			radii: fitted_corner_radii(max - min, radii),
			individual: matches!(parameters.value(rectangle::IndividualCornerRadiiInput), Some(TaggedValue::Bool(true))),
			mirror: DVec2::new(mirrored(parameters.value(rectangle::WidthInput)), mirrored(parameters.value(rectangle::HeightInput))),
			half_size: (max - min) / 2.,
		})
	}

	fn is_uniform(&self) -> bool {
		self.radii.iter().all(|&radius| radius == self.radii[0])
	}

	fn outward(&self, corner: HandleId) -> DVec2 {
		CORNERS[corner] * self.mirror
	}

	/// The largest radius that all the corners can have at once, how far from the sides a dot is without any, and how much farther it goes per unit of radius,
	/// which has it reach the largest radius's center. That's all in the layer's space, and there's none if the rectangle is too small in the viewport.
	fn scale(&self, to_viewport: DAffine2) -> Option<(f64, f64, f64)> {
		let across = [DVec2::X, DVec2::Y].map(|axis| to_viewport.transform_vector2(axis).length());
		let shorter = self.half_size.min_element();
		if !(self.half_size.x * across[0] >= MIN_HALF_SIZE && self.half_size.y * across[1] >= MIN_HALF_SIZE) {
			return None;
		}
		let offset = OFFSET / across[0].min(across[1]);
		(offset < shorter).then(|| (shorter, offset, 1. - offset / shorter))
	}
}

impl ShapeGizmo for RectangleGizmo {
	fn handles(&self, to_viewport: DAffine2, _pointer: DVec2) -> Vec<GizmoHandle> {
		let Some((_, offset, rate)) = self.scale(to_viewport) else { return Vec::new() };
		let dot = |corner: HandleId| {
			let outward = self.outward(corner);
			let inset = offset + self.radii[corner] * rate;
			let position = to_viewport.transform_point2(outward * (self.half_size - inset));
			GizmoHandle::new(corner, position, MouseCursorIcon::resize_along(to_viewport.transform_vector2(outward)))
		};
		(0..CORNERS.len()).map(dot).collect()
	}

	/// Rounds every corner alike, or only the one dragged if they already differ or Alt is held.
	fn drag(&mut self, drag: &GizmoDrag, view: SnapView, _snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) -> HandleId {
		let corner = drag.handle;
		let to_viewport = drag.to_viewport(view);
		let Some((largest, _, rate)) = self.scale(to_viewport).filter(|_| to_viewport.matrix2.determinant() != 0.) else {
			return corner;
		};

		let inward = drag.travel(view).dot(-self.outward(corner)) / 2.;
		let radius = (self.radii[corner] + inward / rate).clamp(0., largest.max(self.radii[corner]));

		let only_this = !self.is_uniform() || view.input.keyboard.key(Key::Alt);
		let radii = if only_this {
			let mut radii = self.radii;
			radii[corner] = radius;
			radii.to_vec()
		} else {
			vec![radius]
		};
		drag.set(rectangle::CornersInput, TaggedValue::BoxCorners(radii), responses);
		drag.set(rectangle::IndividualCornerRadiiInput, TaggedValue::Bool(only_this || self.individual), responses);
		corner
	}

	fn label(&self, corner: HandleId) -> Option<(&'static str, f64, &'static str)> {
		Some(("Corner Radius", self.radii[corner], " px"))
	}
}
