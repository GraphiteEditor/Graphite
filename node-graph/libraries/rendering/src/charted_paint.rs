//! Paints read along a stroke's paths at each point's position on the stroke's [`PathChart`], which the GPU renders per pixel and this evaluates on the CPU as its reference.

use glam::DVec2;
use std::sync::Arc;
use vector_types::gradient::{GradientDirection, GradientSpread};
use vector_types::vector::PathChart;

/// A gradient's ramp read along a stroke's paths at each point's position on the stroke's chart.
#[derive(Clone, Debug)]
pub struct ChartedGradient {
	pub chart: Arc<PathChart>,
	/// The ramp's samples of `(position, color)` sorted by position, with gamma-encoded colors in straight alpha, which it interpolates linearly between.
	pub ramp: Vec<(f64, [f32; 4])>,
	/// How positions past the ramp's 0 to 1 range fold back onto it. Pad and Clear (whose transparent samples bracket the ramp) take the nearest end sample instead.
	pub spread: GradientSpread,
	/// Whether the ramp runs along the paths, or across the stroke from its left edge to its right.
	pub direction: GradientDirection,
}

impl ChartedGradient {
	/// The position along the ramp at chart coordinates `(u, v)`: `u` along the paths, or `v` across the stroke for a gradient across its contours.
	pub fn gradient_position(&self, u: f64, v: f64) -> f64 {
		match self.direction {
			GradientDirection::Along => u,
			GradientDirection::Across => v,
		}
	}

	/// The color at a point in the chart's stroke space, gamma-encoded in straight alpha, or `None` where the chart has no stroke to read.
	pub fn color_at(&self, point: DVec2) -> Option<[f32; 4]> {
		let (u, v) = self.chart.chart_at(point)?;
		Some(self.ramp_color(self.gradient_position(u, v)))
	}

	/// The ramp's color at `position`, folded onto the ramp by the spread. At samples sharing a position, the later one takes over there. O(log samples).
	pub fn ramp_color(&self, position: f64) -> [f32; 4] {
		let position = match self.spread {
			GradientSpread::Pad | GradientSpread::Clear => position,
			GradientSpread::Reflect => {
				let cycle = position.rem_euclid(2.);
				if cycle > 1. { 2. - cycle } else { cycle }
			}
			GradientSpread::Repeat => position.rem_euclid(1.),
		};

		let count = self.ramp.partition_point(|&(sample_position, _)| sample_position <= position);
		match (count.checked_sub(1).and_then(|index| self.ramp.get(index)), self.ramp.get(count)) {
			(Some(&(start, before)), Some(&(end, after))) => {
				let fraction = ((position - start) / (end - start)) as f32;
				std::array::from_fn(|channel| before[channel] + (after[channel] - before[channel]) * fraction)
			}
			(Some(&(_, color)), None) | (None, Some(&(_, color))) => color,
			(None, None) => [0., 0., 0., 1.],
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use vector_types::vector::style::Stroke;

	fn gradient(spread: GradientSpread, ramp: Vec<(f64, [f32; 4])>) -> ChartedGradient {
		let mut path = kurbo::BezPath::new();
		path.move_to((0., 0.));
		path.line_to((100., 0.));
		ChartedGradient {
			chart: Arc::new(PathChart::new(&path, &Stroke::new(10.), 0.01)),
			ramp,
			spread,
			direction: GradientDirection::Along,
		}
	}

	const BLACK: [f32; 4] = [0., 0., 0., 1.];
	const WHITE: [f32; 4] = [1., 1., 1., 1.];
	const CLEAR: [f32; 4] = [0.; 4];

	#[test]
	fn a_gradient_across_its_contours_reads_across_the_stroke_from_its_left_edge() {
		let across = ChartedGradient {
			direction: GradientDirection::Across,
			..gradient(GradientSpread::Pad, vec![(0., BLACK), (1., WHITE)])
		};

		// Heading right with y down, the left edge is the one above the path, at y = -5
		assert_eq!(across.color_at(DVec2::new(25., -2.5)), Some([0.25, 0.25, 0.25, 1.]));
		assert_eq!(across.color_at(DVec2::new(75., -2.5)), Some([0.25, 0.25, 0.25, 1.]));
		assert_eq!(across.color_at(DVec2::new(25., 2.5)), Some([0.75, 0.75, 0.75, 1.]));
	}

	#[test]
	fn the_ramp_is_read_along_the_path_and_spread_past_its_ends() {
		let pad = gradient(GradientSpread::Pad, vec![(0., BLACK), (1., WHITE)]);
		assert_eq!(pad.color_at(DVec2::new(25., 3.)), Some([0.25, 0.25, 0.25, 1.]));
		assert_eq!(pad.ramp_color(-0.5), BLACK);
		assert_eq!(pad.ramp_color(1.5), WHITE);

		let reflect = gradient(GradientSpread::Reflect, vec![(0., BLACK), (1., WHITE)]);
		assert_eq!(reflect.ramp_color(1.25), [0.75, 0.75, 0.75, 1.]);
		assert_eq!(reflect.ramp_color(-0.25), [0.25, 0.25, 0.25, 1.]);

		let repeat = gradient(GradientSpread::Repeat, vec![(0., BLACK), (1., WHITE)]);
		assert_eq!(repeat.ramp_color(1.25), [0.25, 0.25, 0.25, 1.]);
	}

	#[test]
	fn clears_guard_samples_clear_past_the_ends_and_coincident_samples_take_the_later() {
		let clear = gradient(GradientSpread::Clear, vec![(0., CLEAR), (0., BLACK), (1., WHITE), (1., CLEAR)]);
		assert_eq!(clear.ramp_color(-0.01), CLEAR);
		assert_eq!(clear.ramp_color(0.), BLACK);
		assert_eq!(clear.ramp_color(0.5), [0.5, 0.5, 0.5, 1.]);
		assert_eq!(clear.ramp_color(1.01), CLEAR);

		let stepped = gradient(GradientSpread::Pad, vec![(0., BLACK), (0.5, BLACK), (0.5, WHITE), (1., WHITE)]);
		assert_eq!(stepped.ramp_color(0.4999), BLACK);
		assert_eq!(stepped.ramp_color(0.5), WHITE);
	}
}
