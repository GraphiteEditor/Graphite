//! An index of bounds, for finding the few at a place without looking through them all.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use vector_types::kurbo::{BezPath, ParamCurveExtrema, PathSeg, Point, Rect};

/// Bounds listed by the cells of a grid they reach into, with about as many cells as there are bounds, or fewer if those are large.
#[derive(Clone, Debug)]
pub struct BoundsGrid {
	bounds: Vec<Rect>,
	extent: Rect,
	columns: usize,
	rows: usize,
	/// The indices of the bounds reaching into each cell, row by row.
	cells: Vec<Vec<u32>>,
}

impl Default for BoundsGrid {
	fn default() -> Self {
		Self::new(Vec::new())
	}
}

impl BoundsGrid {
	pub fn new(bounds: Vec<Rect>) -> Self {
		/// How many cells one can be listed in on average, past which they mostly reach into each other and finer cells would only list them more often.
		const MOST_LISTED: u64 = 8;

		let extent = bounds.iter().copied().reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
		let side = (bounds.len() as f64).sqrt().ceil().max(1.) as usize;
		let mut grid = Self {
			bounds,
			extent,
			columns: side,
			rows: side,
			cells: Vec::new(),
		};
		loop {
			let (mut listed, mut across, mut down) = (0_u64, 0_u64, 0_u64);
			for &bounds in &grid.bounds {
				let [columns, rows] = grid.columns_and_rows_in(bounds).map(|cells| cells.count() as u64);
				(listed, across, down) = (listed + columns * rows, across + columns, down + rows);
			}
			if listed <= MOST_LISTED * grid.bounds.len() as u64 {
				break;
			}

			// Those along a strip, like a line of text, reach into many rows but still few columns
			let halved = if across > down { &mut grid.columns } else { &mut grid.rows };
			*halved = halved.div_ceil(2);
		}

		grid.cells = vec![Vec::new(); grid.columns * grid.rows];
		for index in 0..grid.bounds.len() {
			for cell in grid.cells_in(grid.bounds[index]) {
				grid.cells[cell].push(index as u32);
			}
		}
		grid
	}

	pub fn get(&self, index: usize) -> Rect {
		self.bounds[index]
	}

	/// The indices of the bounds that the area reaches into, in order.
	pub fn reached_by(&self, area: Rect) -> Vec<usize> {
		let listed = self.cells_in(area).flat_map(|cell| &self.cells[cell]).map(|&index| index as usize);
		let mut reached: Vec<usize> = listed.filter(|&index| self.is_reached(index, area)).collect();
		reached.sort_unstable();
		reached.dedup();
		reached
	}

	/// The indices of the bounds that any of the areas reaches into, in order.
	pub fn reached_by_any(&self, areas: impl IntoIterator<Item = Rect>) -> Vec<usize> {
		// The bounds in each cell looked at that nothing has reached yet, so those found once aren't gone through again
		let mut unreached: HashMap<usize, Vec<u32>> = HashMap::new();
		let mut reached = Vec::new();
		for area in areas {
			for cell in self.cells_in(area) {
				let unreached = unreached.entry(cell).or_insert_with(|| self.cells[cell].clone());
				unreached.retain(|&index| {
					let is_reached = self.is_reached(index as usize, area);
					reached.extend(is_reached.then_some(index as usize));
					!is_reached
				});
			}
		}
		reached.sort_unstable();
		reached.dedup();
		reached
	}

	fn is_reached(&self, index: usize, area: Rect) -> bool {
		self.bounds[index].overlaps(area)
	}

	/// The indices of the bounds around the point, in order.
	pub fn around(&self, point: Point) -> Vec<usize> {
		self.reached_by(Rect::from_points(point, point))
	}

	/// The cells that the area reaches into, with those at the edge standing in for anything past it.
	fn cells_in(&self, area: Rect) -> impl Iterator<Item = usize> + use<> {
		let columns = self.columns;
		let [across, down] = self.columns_and_rows_in(area);
		down.flat_map(move |row| across.clone().map(move |column| row * columns + column))
	}

	fn columns_and_rows_in(&self, area: Rect) -> [RangeInclusive<usize>; 2] {
		let (width, height) = (self.extent.width() / self.columns as f64, self.extent.height() / self.rows as f64);
		let place = |offset: f64, size: f64, count: usize| if size > 0. { ((offset / size).max(0.) as usize).min(count - 1) } else { 0 };
		[
			place(area.x0 - self.extent.x0, width, self.columns)..=place(area.x1 - self.extent.x0, width, self.columns),
			place(area.y0 - self.extent.y0, height, self.rows)..=place(area.y1 - self.extent.y0, height, self.rows),
		]
	}
}

/// A path's segments with an index of their bounds, for finding the few at a place along a long one.
#[derive(Clone, Debug)]
pub struct SegmentGrid {
	segments: Vec<PathSeg>,
	bounds: BoundsGrid,
}

impl SegmentGrid {
	pub fn new(path: &BezPath) -> Self {
		let segments: Vec<PathSeg> = path.segments().collect();
		let bounds = BoundsGrid::new(segments.iter().map(ParamCurveExtrema::bounding_box).collect());
		Self { segments, bounds }
	}

	pub fn segments(&self) -> &[PathSeg] {
		&self.segments
	}

	/// The segments with bounds that the area reaches into, in order.
	pub fn reached_by(&self, area: Rect) -> impl Iterator<Item = PathSeg> + '_ {
		self.bounds.reached_by(area).into_iter().map(|index| self.segments[index])
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn everything_an_area_reaches_into_is_found() {
		// Boxes of many sizes, some of them flat, then ones over nearly everything as long slanted lines have, both together, and a strip
		let place = |index: usize| ((index * 37 % 101) as f64, (index * 53 % 97) as f64);
		let small = (0..200).map(|index| {
			let (x, y) = place(index);
			Rect::new(x, y, x + (index % 7) as f64 * 5., y + (index % 5) as f64 * 9.)
		});
		let large = (0..200).map(|index| {
			let (x, y) = place(index);
			Rect::new(x * 0.1, y * 0.1, 120. - y * 0.1, 125. - x * 0.1)
		});
		let strip = (0..200).map(|index| Rect::new(index as f64 * 0.6, 20. + (index % 3) as f64, index as f64 * 0.6 + 1., 60.));
		let sets: [Vec<Rect>; 4] = [small.clone().collect(), large.clone().collect(), small.chain(large).collect(), strip.collect()];

		let areas = (0..60).map(|index| {
			let (x, y) = ((index * 29 % 130) as f64 - 10., (index * 31 % 120) as f64 - 10.);
			Rect::new(x, y, x + (index % 4) as f64 * 8., y + (index % 3) as f64 * 11.)
		});
		let areas: Vec<Rect> = areas.collect();
		let reaches = |other: &Rect, area: &Rect| other.x0 <= area.x1 && other.x1 >= area.x0 && other.y0 <= area.y1 && other.y1 >= area.y0;
		for boxes in sets {
			let grid = BoundsGrid::new(boxes.clone());
			for area in &areas {
				let reached: Vec<usize> = (0..boxes.len()).filter(|&other| reaches(&boxes[other], area)).collect();
				assert_eq!(grid.reached_by(*area), reached, "{area:?}");
			}
			for areas in areas.chunks(7) {
				let reached: Vec<usize> = (0..boxes.len()).filter(|&other| areas.iter().any(|area| reaches(&boxes[other], area))).collect();
				assert_eq!(grid.reached_by_any(areas.iter().copied()), reached, "{areas:?}");
			}
			assert!(grid.cells.iter().map(Vec::len).sum::<usize>() <= 8 * boxes.len());
		}
		assert!(BoundsGrid::new(Vec::new()).around(Point::ZERO).is_empty());
	}

	#[test]
	fn bounds_of_nothing_are_reached_by_nothing() {
		let nowhere = Rect::new(f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
		let somewhere = Rect::new(0., 0., 10., 10.);
		let grid = BoundsGrid::new(vec![nowhere, somewhere, nowhere, somewhere, nowhere]);
		assert_eq!(grid.around(Point::new(5., 5.)), [1, 3]);
		assert!(BoundsGrid::new(vec![nowhere; 5]).around(Point::ZERO).is_empty());
	}
}
