//! A handle inside each side of a grid, which adds or takes away rows or columns there.

use crate::consts::GIZMO_INSET;
use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::gizmos::shape_gizmo::{GizmoDrag, GizmoHandle, HandleId, ShapeGizmo, ShapeSource};
use crate::messages::tool::common_functionality::shapes::shape_utility::grid_parameters;
use crate::messages::tool::common_functionality::snap_session::{SnapSession, SnapView};
use glam::{DAffine2, DVec2};
use graph_craft::document::value::TaggedValue;
use graphene_std::vector::generator_nodes::grid;
use graphene_std::vector::misc::GridType;

/// A side of the grid, which has its place among these as its handle's ID.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
	Top,
	Right,
	Bottom,
	Left,
}

impl Side {
	const ALL: [Self; 4] = [Self::Top, Self::Right, Self::Bottom, Self::Left];

	fn opposite(self) -> Self {
		match self {
			Self::Top => Self::Bottom,
			Self::Right => Self::Left,
			Self::Bottom => Self::Top,
			Self::Left => Self::Right,
		}
	}

	/// The direction out from the grid in its own space.
	fn outward(self) -> DVec2 {
		match self {
			Self::Top => DVec2::NEG_Y,
			Self::Right => DVec2::X,
			Self::Bottom => DVec2::Y,
			Self::Left => DVec2::NEG_X,
		}
	}

	/// Whether dragging the side changes the rows rather than the columns.
	fn is_row(self) -> bool {
		matches!(self, Self::Top | Self::Bottom)
	}

	/// Whether the layer's origin is on this side, so it moves with it.
	fn has_origin(self) -> bool {
		matches!(self, Self::Top | Self::Left)
	}
}

#[derive(Clone, Copy, Debug)]
pub struct GridGizmo {
	grid_type: GridType,
	spacing: DVec2,
	columns: u32,
	rows: u32,
	angles: DVec2,
	/// How far a drag has moved the layer so far, in its own space.
	moved: DVec2,
}

impl GridGizmo {
	pub fn read(source: &ShapeSource) -> Option<Self> {
		let (grid_type, spacing, columns, rows, angles) = grid_parameters(&source.parameters)?;
		Some(Self {
			grid_type,
			spacing,
			columns,
			rows,
			angles,
			moved: DVec2::ZERO,
		})
	}

	fn count(&self, side: Side) -> u32 {
		if side.is_row() { self.rows } else { self.columns }
	}

	/// How far apart the rows or columns are that dragging the side changes the number of.
	fn spacing_across(&self, side: Side) -> f64 {
		if side.is_row() {
			self.spacing.y
		} else if self.grid_type == GridType::Rectangular {
			self.spacing.x
		} else {
			self.spacing.y / (self.angles.x.to_radians().tan() + self.angles.y.to_radians().tan())
		}
	}

	/// The ends of the side in the viewport, which are in from the corners unless it's only a point wide.
	fn ends(&self, side: Side, to_viewport: DAffine2) -> [DVec2; 2] {
		let &Self {
			grid_type,
			spacing,
			columns,
			rows,
			angles,
			..
		} = self;
		let (start, end) = match (grid_type, side) {
			(GridType::Rectangular, _) => self.rectangular_ends(side),
			(_, Side::Top) => calculate_isometric_top_line_points(grid_type, columns, rows, spacing, angles),
			(_, Side::Right) => calculate_isometric_right_line_points(grid_type, columns, rows, spacing, angles),
			(_, Side::Bottom) => calculate_isometric_bottom_line_points(grid_type, columns, rows, spacing, angles),
			(_, Side::Left) => calculate_isometric_left_line_points(columns, rows, spacing, angles),
		};
		[start, end].map(|point| to_viewport.transform_point2(point))
	}

	fn rectangular_ends(&self, side: Side) -> (DVec2, DVec2) {
		let size = DVec2::new(self.columns.saturating_sub(1) as f64, self.rows.saturating_sub(1) as f64) * self.spacing;
		let (start, end) = match side {
			Side::Top => (DVec2::ZERO, size.with_y(0.)),
			Side::Right => (size.with_y(0.), size),
			Side::Bottom => (size.with_x(0.), size),
			Side::Left => (DVec2::ZERO, size.with_x(0.)),
		};

		let along = if side.is_row() { DVec2::X } else { DVec2::Y };
		let inset = match self.count(if side.is_row() { Side::Left } else { Side::Top }) {
			_ if self.columns == 1 || self.rows == 1 => 0.,
			2 => 0.25,
			_ => 0.5,
		};
		let inset = along * self.spacing * inset;
		(start + inset, end - inset)
	}

	/// The side's handle, in from the middle of it, or out from it if the opposite side is too near.
	fn handle(&self, side: Side, to_viewport: DAffine2) -> GizmoHandle {
		let middle_of = |side: Side| {
			let [start, end] = self.ends(side, to_viewport);
			start.midpoint(end)
		};
		let middle = middle_of(side);
		let direction = to_viewport.transform_vector2(side.outward());
		let inset = direction.normalize_or_zero() * GIZMO_INSET;
		let has_room = middle.distance(middle_of(side.opposite())) >= 4. * GIZMO_INSET;
		let position = if has_room { middle - inset } else { middle + inset };
		GizmoHandle::new(side as HandleId, position, MouseCursorIcon::resize_along(direction))
	}
}

impl ShapeGizmo for GridGizmo {
	fn handles(&self, to_viewport: DAffine2, _pointer: DVec2) -> Vec<GizmoHandle> {
		Side::ALL.map(|side| self.handle(side, to_viewport)).into()
	}

	fn drag(&mut self, drag: &GizmoDrag, view: SnapView, _snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) -> HandleId {
		let Some(&taken) = Side::ALL.get(drag.handle) else { return drag.handle };
		let to_viewport = drag.to_viewport(view);

		// How many rows or columns out from the side the pointer has gone, where rounding error doesn't count as going in
		const ROUNDING: f64 = 1e-9;
		let step = to_viewport.transform_vector2(taken.outward() * self.spacing_across(taken));
		let steps = drag.travel_in_viewport(view).dot(step) / step.length_squared() + ROUNDING;
		if !steps.is_finite() {
			return drag.handle;
		}

		// Dragged past the opposite side, it's that one which goes on from the single row or column left there
		let initial_count = self.count(taken).max(1) as f64;
		let steps_to_opposite = -(initial_count - 1.);
		let passes_opposite = steps.floor() < steps_to_opposite;
		let (side, count) = if passes_opposite {
			(taken.opposite(), 1. + (steps_to_opposite - steps).floor())
		} else {
			(taken, initial_count + steps.floor())
		};

		// The layer's origin goes with the side it's on, and is left at the opposite side by one dragged past that
		let steps_moved = match (taken.has_origin(), passes_opposite) {
			(true, false) => count - initial_count,
			(true, true) => steps_to_opposite,
			(false, false) => 0.,
			(false, true) => -(count - 1.),
		};
		let moved = taken.outward() * self.spacing_across(taken) * steps_moved;

		let count = TaggedValue::Integer(count as i64);
		if side.is_row() {
			drag.set(grid::RowsInput, count, responses);
		} else {
			drag.set(grid::ColumnsInput, count, responses);
		}
		if moved != self.moved {
			let offset = drag.to_document.transform_vector2(moved - self.moved);
			responses.extend(view.document.translations(&[drag.layer], offset, false));
			self.moved = moved;
		}

		side as HandleId
	}

	fn draw_guides(&self, handle: HandleId, _drag: Option<&GizmoDrag>, to_viewport: DAffine2, overlay_context: &mut OverlayContext) {
		if let Some(&side) = Side::ALL.get(handle) {
			let [start, end] = self.ends(side, to_viewport);
			overlay_context.line(start, end, None, Some(2.));
		}
	}

	fn label(&self, handle: HandleId) -> Option<(&'static str, f64, &'static str)> {
		let &side = Side::ALL.get(handle)?;
		let name = if side.is_row() { "Rows" } else { "Columns" };
		Some((name, self.count(side) as f64, ""))
	}
}

fn calculate_isometric_point(column: u32, row: u32, angles: DVec2, spacing: DVec2) -> DVec2 {
	let tan_a = angles.x.to_radians().tan();
	let tan_b = angles.y.to_radians().tan();

	let spacing = DVec2::new(spacing.y / (tan_a + tan_b), spacing.y);

	let a_angles_eaten = column.div_ceil(2) as f64;
	let b_angles_eaten = (column / 2) as f64;

	let offset_y_fraction = b_angles_eaten * tan_b - a_angles_eaten * tan_a;

	DVec2::new(spacing.x * column as f64, spacing.y * row as f64 + offset_y_fraction * spacing.x)
}

/// Runs along the tops of the odd columns, which are higher except on Symmetric −1.
fn calculate_isometric_top_line_points(grid_type: GridType, columns: u32, rows: u32, spacing: DVec2, angles: DVec2) -> (DVec2, DVec2) {
	let half_row = DVec2::new(0., calculate_isometric_offset(spacing, angles).y);
	let even_columns_on_top = grid_type == GridType::IsometricSymmetricMinusOne;
	let last_column_odd = columns.is_multiple_of(2);

	let top_left = calculate_isometric_point(0, 0, angles, spacing) - if even_columns_on_top { DVec2::ZERO } else { half_row };
	let top_right = calculate_isometric_point(columns.saturating_sub(1), 0, angles, spacing)
		+ match (even_columns_on_top, last_column_odd) {
			(false, false) => -half_row,
			(true, true) => half_row,
			_ => DVec2::ZERO,
		};

	let offset = if columns == 1 || rows == 1 { DVec2::ZERO } else { DVec2::new(spacing.x * 0.5, 0.) };

	(top_left + offset, top_right - offset)
}

/// Runs along the bottoms of the even columns, which are lower except on Symmetric +1.
fn calculate_isometric_bottom_line_points(grid_type: GridType, columns: u32, rows: u32, spacing: DVec2, angles: DVec2) -> (DVec2, DVec2) {
	let half_row = DVec2::new(0., calculate_isometric_offset(spacing, angles).y);
	let odd_columns_on_bottom = grid_type == GridType::IsometricSymmetricPlusOne;
	let last_column_odd = columns.is_multiple_of(2);

	let bottom_left = calculate_isometric_point(0, rows.saturating_sub(1), angles, spacing) + if odd_columns_on_bottom { half_row } else { DVec2::ZERO };
	let bottom_right = match (odd_columns_on_bottom, last_column_odd) {
		(true, true) => calculate_isometric_point(columns.saturating_sub(1), rows, angles, spacing),
		(false, false) => calculate_isometric_point(columns.saturating_sub(1), rows.saturating_sub(1), angles, spacing),
		_ => calculate_isometric_point(columns.saturating_sub(1), rows.saturating_sub(1), angles, spacing) + half_row,
	};

	let offset = if columns == 1 || rows == 1 { DVec2::ZERO } else { DVec2::new(spacing.x * 0.5, 0.) };

	(bottom_left + offset, bottom_right - offset)
}

fn calculate_isometric_offset(spacing: DVec2, angles: DVec2) -> DVec2 {
	let first_point = calculate_isometric_point(0, 0, angles, spacing);
	let second_point = calculate_isometric_point(1, 0, angles, spacing);

	DVec2::new(first_point.x - second_point.x, first_point.y - second_point.y)
}

fn calculate_isometric_right_line_points(grid_type: GridType, columns: u32, rows: u32, spacing: DVec2, angles: DVec2) -> (DVec2, DVec2) {
	// A last odd column has one more point on Symmetric +1 and one fewer on Symmetric −1
	let (top_row, bottom_row) = match grid_type {
		GridType::IsometricSymmetricPlusOne if columns.is_multiple_of(2) => (0, rows),
		GridType::IsometricSymmetricMinusOne if columns.is_multiple_of(2) => (1, rows.saturating_sub(1).max(1)),
		_ => (0, rows.saturating_sub(1)),
	};

	let top_right = calculate_isometric_point(columns.saturating_sub(1), top_row, angles, spacing);
	let bottom_right = calculate_isometric_point(columns.saturating_sub(1), bottom_row, angles, spacing);

	let offset = if columns == 1 || rows == 1 { DVec2::ZERO } else { DVec2::new(0., -spacing.y * 0.5) };

	(top_right - offset, bottom_right + offset)
}

fn calculate_isometric_left_line_points(columns: u32, rows: u32, spacing: DVec2, angles: DVec2) -> (DVec2, DVec2) {
	let top_left = calculate_isometric_point(0, 0, angles, spacing);
	let bottom_left = calculate_isometric_point(0, rows.saturating_sub(1), angles, spacing);

	let offset = if columns == 1 || rows == 1 { DVec2::ZERO } else { DVec2::new(0., -spacing.y * 0.5) };

	(top_left - offset, bottom_left + offset)
}
