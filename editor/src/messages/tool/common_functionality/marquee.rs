//! The box or lasso drawn around things to select them, for each tool to find what's in it.

use super::polygonal_lasso::PolygonalLasso;
use super::shape_editor::SelectionShapeType;
use crate::consts::{COLOR_OVERLAY_BLUE_05, DRAG_DIRECTION_MODE_DETERMINATION_THRESHOLD, SELECTION_TOLERANCE};
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::preferences::SelectionMode;
use crate::messages::prelude::*;
use glam::{DAffine2, DVec2};
use graphene_std::renderer::Quad;

/// A box or lasso being drawn, kept in document space so it stays on the artwork as the canvas moves.
#[derive(Clone, Debug)]
pub struct Marquee {
	pub shape: SelectionShapeType,
	/// Where the pointer was pressed.
	start: DVec2,
	/// Where the pointer is now.
	pointer: DVec2,
	/// Everywhere the pointer went as a lasso was dragged.
	samples: Vec<DVec2>,
	/// Set while further corners of the lasso are placed by clicks.
	polygonal: Option<PolygonalLasso>,
	/// Whether it takes in what it only touches or just what it encloses, by the way it was first dragged, once it has gone far enough to tell.
	directional_mode: Option<SelectionMode>,
}

impl Marquee {
	/// Begins one at the pointer's position in the viewport.
	pub fn begin(shape: SelectionShapeType, pointer: DVec2, document_to_viewport: DAffine2) -> Self {
		let start = document_to_viewport.inverse().transform_point2(pointer);
		Self {
			shape,
			start,
			pointer: start,
			samples: vec![start],
			polygonal: None,
			directional_mode: None,
		}
	}

	pub fn follow_pointer(&mut self, input: &InputPreprocessorMessageHandler, document_to_viewport: DAffine2) {
		let viewport_to_document = document_to_viewport.inverse();
		self.pointer = viewport_to_document.transform_point2(input.mouse.position);

		let [start, pointer] = self.ends(document_to_viewport);
		if self.directional_mode.is_none() && start.distance(pointer) > DRAG_DIRECTION_MODE_DETERMINATION_THRESHOLD {
			self.directional_mode = Some(if pointer.x < start.x { SelectionMode::Touched } else { SelectionMode::Enclosed });
		}

		if self.shape == SelectionShapeType::Lasso && self.polygonal.is_none() {
			self.samples
				.extend(input.take_pointer_path().into_iter().map(|passed| viewport_to_document.transform_point2(passed.position)));
		}
	}

	/// Whether further corners of the lasso are being placed by clicks.
	pub fn is_polygonal(&self) -> bool {
		self.polygonal.is_some()
	}

	/// Takes a lasso drawn as a straight line for the first side of one to place more corners of, and answers whether it was.
	pub fn begin_placing_corners(&mut self, document_to_viewport: DAffine2) -> bool {
		if self.shape == SelectionShapeType::Lasso {
			self.polygonal = PolygonalLasso::from_drag(&self.dragged_polygon(document_to_viewport), document_to_viewport);
		}
		self.is_polygonal()
	}

	/// Places another corner at the pointer's position in the viewport.
	pub fn place_corner(&mut self, pointer: DVec2, document_to_viewport: DAffine2) {
		if let Some(lasso) = &mut self.polygonal {
			lasso.place(pointer, document_to_viewport);
		}
	}

	/// Where the box began and where the pointer is, in the viewport.
	pub fn ends(&self, document_to_viewport: DAffine2) -> [DVec2; 2] {
		[self.start, self.pointer].map(|end| document_to_viewport.transform_point2(end))
	}

	/// Everywhere the pointer went as a lasso was dragged, in the viewport.
	pub fn samples(&self, document_to_viewport: DAffine2) -> Vec<DVec2> {
		self.samples.iter().map(|&sample| document_to_viewport.transform_point2(sample)).collect()
	}

	/// The outline of the lasso in the viewport as it's drawn, with the next corner at the pointer while they're placed by clicks.
	pub fn drawn_polygon(&self, document_to_viewport: DAffine2) -> Vec<DVec2> {
		match &self.polygonal {
			Some(lasso) => lasso.preview(document_to_viewport.transform_point2(self.pointer), document_to_viewport),
			None => self.dragged_polygon(document_to_viewport),
		}
	}

	/// The outline of the lasso in the viewport once it's finished, which leaves out a corner that has yet to be placed.
	pub fn finished_polygon(&self, document_to_viewport: DAffine2) -> Vec<DVec2> {
		match &self.polygonal {
			Some(lasso) => lasso.outline(document_to_viewport),
			None => self.dragged_polygon(document_to_viewport),
		}
	}

	fn dragged_polygon(&self, document_to_viewport: DAffine2) -> Vec<DVec2> {
		let mut polygon = Vec::new();
		for sample in self.samples(document_to_viewport) {
			extend_lasso(&mut polygon, sample);
		}
		polygon
	}

	/// Whether it takes in what it only touches or just what it encloses, given the preference for that.
	pub fn mode(&self, preferred: SelectionMode) -> SelectionMode {
		match preferred {
			SelectionMode::Directional => self.directional_mode.unwrap_or(SelectionMode::Touched),
			mode => mode,
		}
	}

	/// Draws it with dashes if it only takes in what it encloses.
	pub fn draw(&self, mode: SelectionMode, document_to_viewport: DAffine2, overlay_context: &mut OverlayContext) {
		let fill_color = Some(COLOR_OVERLAY_BLUE_05);
		let quad = Quad::from_box(self.ends(document_to_viewport));
		let polygon = || self.drawn_polygon(document_to_viewport);

		match (self.shape, mode) {
			(SelectionShapeType::Box, SelectionMode::Enclosed) => overlay_context.dashed_quad(quad, None, fill_color, Some(4.), Some(4.), Some(0.5)),
			(SelectionShapeType::Lasso, SelectionMode::Enclosed) => overlay_context.dashed_polygon(&polygon(), None, fill_color, Some(4.), Some(4.), Some(0.5)),
			(SelectionShapeType::Box, _) => overlay_context.quad(quad, None, fill_color),
			(SelectionShapeType::Lasso, _) => overlay_context.polygon(&polygon(), None, fill_color),
		}
	}
}

/// Adds a point in the viewport to the outline of a lasso, in place of the last one if that was barely moved to.
pub fn extend_lasso(lasso_polygon: &mut Vec<DVec2>, point: DVec2) {
	if lasso_polygon.last() == Some(&point) {
		return;
	}

	if lasso_polygon.len() < 2 {
		lasso_polygon.push(point);
	} else {
		let last_points = lasso_polygon.last_chunk::<2>().unwrap();
		let distance = last_points[0].distance_squared(last_points[1]);

		if distance < SELECTION_TOLERANCE.powi(2) {
			if last_points[0] == point {
				return;
			}
			lasso_polygon.pop();
		}
		lasso_polygon.push(point);
	}
}
