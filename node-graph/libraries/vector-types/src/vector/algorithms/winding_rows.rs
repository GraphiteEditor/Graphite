//! An index of a closed outline's segments by height, for telling whether points are inside without going through all of them.

use super::intersection::control_box;
use kurbo::{BezPath, ParamCurve, ParamCurveExtrema, PathSeg, Point, Rect, Shape};

/// The segments listed by the rows they reach into, with about as many rows as the square root of how many segments there are, or fewer if those are tall.
#[derive(Clone, Debug)]
pub struct WindingRows {
	/// Those in each row, as a path of their own.
	rows: Vec<BezPath>,
	top: f64,
	height: f64,
}

impl WindingRows {
	pub fn new(segments: impl IntoIterator<Item = PathSeg>) -> Self {
		/// How many rows a segment can be listed in on average, past which listing them takes more memory than it spares time.
		const MOST_LISTED: usize = 8;

		let segments: Vec<(PathSeg, [f64; 2])> = segments
			.into_iter()
			.map(|segment| {
				let bounds = ParamCurveExtrema::bounding_box(&segment);
				(segment, [bounds.y0, bounds.y1])
			})
			.collect();
		let (top, bottom) = segments
			.iter()
			.fold((f64::INFINITY, f64::NEG_INFINITY), |(top, bottom), (_, [low, high])| (top.min(*low), bottom.max(*high)));
		let with_rows = |count: usize| Self {
			rows: vec![BezPath::new(); count],
			top,
			height: (bottom - top) / count as f64,
		};
		let mut rows = with_rows((segments.len() as f64).sqrt().ceil().max(1.) as usize);
		let listed_in = |rows: &Self| -> usize { segments.iter().map(|(_, [low, high])| rows.row_of(*high) + 1 - rows.row_of(*low)).sum() };
		while rows.rows.len() > 1 && listed_in(&rows) > MOST_LISTED * segments.len() {
			rows = with_rows(rows.rows.len() / 2);
		}

		for (segment, [low, high]) in segments {
			for row in rows.row_of(low)..=rows.row_of(high) {
				rows.rows[row].move_to(segment.start());
				rows.rows[row].push(segment.as_path_el());
			}
		}
		rows
	}

	/// The outline's winding number around the point, as going through all of its segments gives it.
	pub fn winding(&self, point: Point) -> i32 {
		// Only the segments level with the point wind around it
		self.rows[self.row_of(point.y)].winding(point)
	}

	/// The segments that may reach into the area, going by the boxes around their control points, with some given more than once.
	pub fn near(&self, area: Rect) -> impl Iterator<Item = PathSeg> + '_ {
		let rows = self.rows.get(self.row_of(area.y0)..=self.row_of(area.y1)).into_iter().flatten();
		rows.flat_map(BezPath::segments).filter(move |&segment| control_box(segment).overlaps(area))
	}

	/// The row at that height, with those at either end standing in for anything past them.
	fn row_of(&self, y: f64) -> usize {
		if self.height > 0. {
			(((y - self.top) / self.height).max(0.) as usize).min(self.rows.len() - 1)
		} else {
			0
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use kurbo::Circle;

	#[test]
	fn points_are_wound_around_as_going_through_every_segment_gives() {
		let mut scribble = BezPath::new();
		scribble.move_to((0., 0.));
		for index in 0..300 {
			let place = |step: usize| Point::new(((index * 37 + step * 53) % 101) as f64, ((index * 71 + step * 29) % 97) as f64);
			if index % 2 == 0 {
				scribble.line_to(place(0));
			} else {
				scribble.curve_to(place(1), place(2), place(3));
			}
		}
		scribble.close_path();

		let mut holes = kurbo::Rect::new(0., 0., 100., 97.).to_path(0.);
		for index in 0..40 {
			let circle = Circle::new(((index % 8) as f64 * 12. + 8., (index / 8) as f64 * 18. + 10.), 5.);
			holes.extend(circle.to_path(1e-3).reverse_subpaths());
		}

		let flat = BezPath::from_svg("M0,5 L10,5 L20,5 Z").unwrap();
		for path in [scribble, holes, flat, BezPath::new()] {
			let rows = WindingRows::new(path.segments());

			// Whole numbers put many of the points level with anchors, or right on them
			let points = (0..900).map(|index| Point::new((index * 43 % 107) as f64 - 3., (index * 59 % 103) as f64 - 3.));
			let between = (0..900).map(|index| Point::new((index * 43 % 1009) as f64 * 0.1, (index * 59 % 997) as f64 * 0.1));
			for point in points.chain(between) {
				assert_eq!(rows.winding(point), path.winding(point), "{point}");

				let area = Rect::from_points(point, point + kurbo::Vec2::new(point.y % 11., point.x % 7.));
				let near: Vec<PathSeg> = rows.near(area).collect();
				let reaching = path.segments().filter(|segment| ParamCurveExtrema::bounding_box(segment).overlaps(area));
				assert!(reaching.into_iter().all(|segment| near.contains(&segment)), "{area}");
			}

			assert_eq!(rows.near(Rect::new(0., 90., 50., 10.)).count(), 0);
			assert_eq!(rows.near(Rect::new(0., 90., 50., f64::NAN)).count(), 0);
		}
	}

	#[test]
	fn segments_reaching_into_most_rows_are_not_listed_in_all_of_them() {
		let mut zigzag = BezPath::new();
		zigzag.move_to((0., 0.));
		for index in 1..=10_000 {
			zigzag.line_to((index as f64, (index % 2) as f64 * 1_000.));
		}
		zigzag.close_path();

		let rows = WindingRows::new(zigzag.segments());
		let listed: usize = rows.rows.iter().map(|row| row.segments().count()).sum();
		assert!(listed <= 80_000, "{listed}");
		for index in 0..50 {
			let point = Point::new(index as f64 * 199.7, (index * 37 % 100) as f64 * 10.);
			assert_eq!(rows.winding(point), zigzag.winding(point), "{point}");
		}
	}
}
