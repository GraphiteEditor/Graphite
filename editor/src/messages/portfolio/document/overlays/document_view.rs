use crate::messages::prelude::*;
use glam::{DAffine2, DVec2};
use graphene_std::renderer::Quad;

/// How the document is seen in the viewport, for drawing lines that run all the way across the view.
pub struct DocumentView {
	pub document_to_viewport: DAffine2,
	/// The viewport's corners in document space.
	pub corners: Quad,
	/// The viewport's size in viewport pixels.
	pub size: DVec2,
}

impl DocumentView {
	pub fn new(document_to_viewport: DAffine2, size: DVec2) -> Self {
		let corners = document_to_viewport.inverse() * Quad::from_box([DVec2::ZERO, size]);
		Self { document_to_viewport, corners, size }
	}

	/// The document as its current pan, tilt, and zoom show it, which may be ahead of what was last rendered.
	pub fn of(document: &DocumentMessageHandler, viewport: &ViewportMessageHandler) -> Self {
		let document_to_viewport = document
			.navigation_handler
			.calculate_offset_transform(viewport.center_in_viewport_space().into(), &document.document_ptz);
		Self::new(document_to_viewport, viewport.size().into())
	}

	/// Whether a point in viewport space lies within the viewport.
	pub fn contains(&self, point: DVec2) -> bool {
		point.cmpge(DVec2::ZERO).all() && point.cmplt(self.size).all()
	}

	/// The ends, in viewport space, of the line through `through` running along the unit `direction`, both in document space, far enough apart to span the whole view.
	pub fn line_across_view(&self, through: DVec2, direction: DVec2) -> [DVec2; 2] {
		let along = self.corners.0.map(|corner| (corner - through).dot(direction));
		let start = along.into_iter().fold(f64::INFINITY, f64::min);
		let end = along.into_iter().fold(f64::NEG_INFINITY, f64::max);
		[start, end].map(|along| self.document_to_viewport.transform_point2(through + direction * along))
	}
}
