//! Lays out the color ramps of gradients in the form PDF viewers draw them.

use crate::backend::GradientPaint;
use crate::renderer::{StandardPaint, desheared_placement, standard_layers, transform_is_invertible};
use core_types::math::quad::Quad;
use glam::DAffine2;
use graphic_types::vector_types::gradient_standard::{Cone, GradientShape, GradientStandard};
use vector_types::gradient::GradientSpread;

/// The most stops a gradient's repetitions are written out with, beyond which the GPU renders an image of it.
const MAX_REPEATED_STOPS: usize = 4096;

const TRANSPARENT: [f32; 4] = [0.; 4];

/// The straight-alpha sRGB colors of a ramp by their ascending positions, which a PDF interpolates between.
type RampStops = Vec<(f64, [f32; 4])>;

/// The contours a ramp runs across, in gradient space.
#[derive(Debug, PartialEq)]
pub(super) enum Contours {
	/// Lines across the gradient line, from where it crosses `start` to where it crosses `end`.
	Lines { start: f64, end: f64 },
	/// Circles from the cone's start circle to its end circle.
	Circles(Cone),
}

/// A gradient in a form a PDF draws, its end colors extending past the contours at its ends.
#[derive(Debug, PartialEq)]
pub(super) struct Ramp {
	/// The colors by their offsets from 0 to 1 between the contours at its ends.
	pub stops: RampStops,
	pub contours: Contours,
	/// Whether krilla repeats it by the gradient's spread, which is otherwise written out in its stops.
	pub krilla_spreads: bool,
	/// Places gradient space in that of the covered area.
	pub placement: DAffine2,
}

impl Ramp {
	/// The ramp of a gradient painting the `covered` area, or `None` if PDF has no shading for its shape or it repeats too often to write out.
	pub fn new(gradient: &GradientPaint, covered: Quad) -> Option<Self> {
		let line_placement = desheared_placement(gradient.transform);
		if !transform_is_invertible(line_placement) {
			return None;
		}

		let stops: RampStops = (gradient.samples.iter()).map(|(position, color, _)| (*position, color.to_gamma_srgb_channels())).collect();

		let standard = match gradient.shape {
			GradientShape::Linear => return Some(Self::linear(stops, gradient.spread, line_placement, covered)),
			GradientShape::Radial => GradientStandard::Cone(Cone::between(0., 1.)),
			GradientShape::Standard(standard) => standard,
			GradientShape::Apollonian(apollonian) if gradient.shape.svg_draws_exactly() => apollonian.svg_stand_in,
			GradientShape::Apollonian(_) => return None,
		};
		match standard {
			GradientStandard::Cone(cone) => Self::circles(cone, stops, gradient.spread, gradient.transform, covered),
			_ => Self::lines(standard, stops, gradient.spread, line_placement, covered),
		}
	}

	/// The linear form, which krilla repeats itself.
	fn linear(stops: RampStops, spread: GradientSpread, placement: DAffine2, covered: Quad) -> Self {
		let krilla_spreads = repeats(spread);

		// Some viewers skip an outer color that spans no length, so a hard edge at an end is moved inside the range
		let (stops, start, end) = if krilla_spreads || !ends_on_hard_edge(&stops) {
			(stops, 0., 1.)
		} else {
			let (nearest, farthest) = extent((placement.inverse() * covered).0.map(|corner| corner.x));
			let (start, end) = (nearest.min(0.).floor(), farthest.max(1.).ceil());
			(stops_within(&stops, start, end), start, end)
		};

		Self {
			stops,
			contours: Contours::Lines { start, end },
			krilla_spreads,
			placement,
		}
	}

	/// The circles of a cone.
	fn circles(cone: Cone, stops: RampStops, spread: GradientSpread, placement: DAffine2, covered: Quad) -> Option<Self> {
		// Krilla only extends the end colors of circles, and a hard edge at an end is moved inside the range as in the linear form
		if !repeats(spread) && !ends_on_hard_edge(&stops) {
			return Some(Self {
				stops,
				contours: Contours::Circles(cone),
				krilla_spreads: false,
				placement,
			});
		}

		// The position where the circles shrink to a point, which they can't pass
		let growth = cone.end_radius - cone.start_radius;
		let apex = -cone.start_radius / growth;

		let (start, end) = if cone.is_nested() {
			// Circles within each other cover the area once the largest reaches its farthest corner
			let (nearest, farthest) = extent((placement.inverse() * covered).0.map(|corner| cone.t(corner).unwrap_or(0.)));
			if growth > 0. { (apex, farthest.max(1.).ceil()) } else { (nearest.min(0.).floor(), apex) }
		} else {
			// Other circles pass through the area at endless positions, so only their end colors can extend
			if repeats(spread) {
				return None;
			}
			(if growth > 0. { apex.max(-1.) } else { -1. }, if growth < 0. { apex.min(2.) } else { 2. })
		};

		let spread_stops = if repeats(spread) { repeated_stops(&stops, spread, start, end)? } else { stops };
		let center = |t: f64| cone.start_center + (cone.end_center - cone.start_center) * t;
		let radius = |t: f64| (cone.start_radius + growth * t).max(0.);
		Some(Self {
			stops: stops_within(&spread_stops, start, end),
			contours: Contours::Circles(Cone {
				start_center: center(start),
				start_radius: radius(start),
				end_center: center(end),
				end_radius: radius(end),
			}),
			krilla_spreads: false,
			placement,
		})
	}

	/// A curved gradient that only varies along the gradient line, as one ramp across the covered area, transparent where the gradient leaves it unpainted.
	fn lines(gradient: GradientStandard, stops: RampStops, spread: GradientSpread, placement: DAffine2, covered: Quad) -> Option<Self> {
		let (nearest, farthest) = extent((placement.inverse() * covered).0.map(|corner| corner.x));
		let (start, end) = (nearest - 1., farthest + 1.);

		let mut line = RampStops::new();
		let mut painted_to = start;
		for (paint, keep) in standard_layers(gradient) {
			let (from, to) = match keep {
				Some(keep) if keep.keeps_before => (start, keep.at.min(end)),
				Some(keep) => (keep.at.max(start), end),
				None => (start, end),
			};
			if from >= to {
				continue;
			}
			if painted_to < from {
				line.extend([(painted_to, TRANSPARENT), (from, TRANSPARENT)]);
			}
			painted_to = to;

			let ramp = match paint {
				StandardPaint::Ramp(ramp) => ramp,
				StandardPaint::Solid(ramp_end) => {
					let color = sample_stops(&stops, ramp_end.t(), false);
					line.extend([(from, color), (to, color)]);
					continue;
				}
				StandardPaint::Cone(_) => return None,
			};

			// A ramp falling along the gradient line is read from its last stop to its first
			let falling = ramp.width < 0.;
			let (from_t, to_t) = (ramp.t(from), ramp.t(to));
			let (first_t, last_t) = if falling { (to_t, from_t) } else { (from_t, to_t) };
			let spread_stops = if repeats(spread) && !ramp.is_step() {
				&repeated_stops(&stops, spread, first_t, last_t)?
			} else {
				&stops
			};

			let (anchor, anchor_t) = ramp.anchor();
			let within = (spread_stops.iter())
				.filter(|(t, _)| *t > first_t && *t < last_t)
				.map(|&(t, color)| ((anchor + (t - anchor_t) * ramp.width).clamp(from, to), color));
			line.push((from, sample_stops(spread_stops, from_t, falling)));
			if falling {
				line.extend(within.rev())
			} else {
				line.extend(within)
			}
			line.push((to, sample_stops(spread_stops, to_t, !falling)));
		}
		if painted_to < end {
			line.extend([(painted_to, TRANSPARENT), (end, TRANSPARENT)]);
		}

		Some(Self {
			stops: line.into_iter().map(|(x, color)| ((x - start) / (end - start), color)).collect(),
			contours: Contours::Lines { start, end },
			krilla_spreads: false,
			placement,
		})
	}
}

fn repeats(spread: GradientSpread) -> bool {
	matches!(spread, GradientSpread::Repeat | GradientSpread::Reflect)
}

/// The least and greatest of the values.
fn extent(values: [f64; 4]) -> (f64, f64) {
	values
		.iter()
		.fold((f64::INFINITY, f64::NEG_INFINITY), |(least, greatest), value| (least.min(*value), greatest.max(*value)))
}

/// The stops within `start..end` with their offsets in it, each end taking the color just inside it.
fn stops_within(stops: &RampStops, start: f64, end: f64) -> RampStops {
	let mut within = vec![(0., sample_stops(stops, start, false))];
	within.extend(
		(stops.iter())
			.filter(|(position, _)| *position > start && *position < end)
			.map(|&(position, color)| ((position - start) / (end - start), color)),
	);
	within.push((1., sample_stops(stops, end, true)));
	within
}

/// The stops of the repetitions covering `start..end`, or `None` if they're too many to write out.
fn repeated_stops(stops: &RampStops, spread: GradientSpread, start: f64, end: f64) -> Option<RampStops> {
	// Each repetition spans its whole length, from the color at its start to the one at its end
	let (first_color, last_color) = (stops.first()?.1, stops.last()?.1);
	let span: RampStops = std::iter::once((0., first_color)).chain(stops.iter().copied()).chain(std::iter::once((1., last_color))).collect();

	let (first, last) = (start.floor(), end.ceil());
	let stop_count = (last - first) * span.len() as f64;
	if !stop_count.is_finite() || stop_count > MAX_REPEATED_STOPS as f64 {
		return None;
	}

	let mut repeated = Vec::with_capacity(stop_count as usize);
	for repetition in first as i64..last as i64 {
		let base = repetition as f64;
		match spread == GradientSpread::Reflect && repetition.rem_euclid(2) == 1 {
			true => repeated.extend(span.iter().rev().map(|&(offset, color)| (base + 1. - offset, color))),
			false => repeated.extend(span.iter().map(|&(offset, color)| (base + offset, color))),
		}
	}
	repeated.dedup();
	Some(repeated)
}

/// Whether the stops begin or end with differing colors at the same position, a hard edge right at the end of the gradient's range.
fn ends_on_hard_edge(stops: &RampStops) -> bool {
	let hard_edge_at = |(end, end_color): &(f64, [f32; 4])| stops.iter().any(|(position, color)| position == end && color != end_color);
	stops.first().is_some_and(hard_edge_at) || stops.last().is_some_and(hard_edge_at)
}

/// The color at `position` along the stops, extending their end colors beyond them. At a hard edge, it's the color on the side `position` is approached from.
fn sample_stops(stops: &RampStops, position: f64, approached_from_below: bool) -> [f32; 4] {
	let after = stops.partition_point(|(stop_position, _)| if approached_from_below { *stop_position < position } else { *stop_position <= position });
	match (after.checked_sub(1).and_then(|before| stops.get(before)), stops.get(after)) {
		(Some(&(start, start_color)), Some(&(end, end_color))) if end > start => {
			let t = ((position - start) / (end - start)) as f32;
			std::array::from_fn(|channel| start_color[channel] + (end_color[channel] - start_color[channel]) * t)
		}
		(Some(&(_, color)), _) | (None, Some(&(_, color))) => color,
		(None, None) => [0.; 4],
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::Color;
	use glam::DVec2;
	use graphic_types::vector_types::gradient_standard::radius_curvature;
	use vector_types::gradient::GradientModel;

	const BLACK: [f32; 4] = [0., 0., 0., 1.];
	const WHITE: [f32; 4] = [1., 1., 1., 1.];

	fn ramp(shape: GradientShape, spread: GradientSpread, samples: Vec<(f64, Color, Option<f64>)>, covered: [DVec2; 2]) -> Option<Ramp> {
		let gradient = GradientPaint {
			shape,
			samples,
			spread,
			transform: DAffine2::IDENTITY,
		};
		Ramp::new(&gradient, Quad::from_box(covered))
	}

	/// The circles about the origin from radius 0 to `end_radius`.
	fn circles_to(end_radius: f64) -> Contours {
		Contours::Circles(Cone {
			start_center: 0.,
			start_radius: 0.,
			end_center: 0.,
			end_radius,
		})
	}

	/// The color a PDF draws the ramp with at `point` in gradient space.
	fn drawn_color(ramp: &Ramp, point: DVec2) -> [f32; 4] {
		let position = match ramp.contours {
			Contours::Lines { start, end } => Some((point.x - start) / (end - start)),
			Contours::Circles(cone) => cone.t(point),
		};
		position.map_or(TRANSPARENT, |position| sample_stops(&ramp.stops, position, false))
	}

	#[test]
	fn curved_gradients_are_drawn_where_their_contours_lie() {
		let (first, middle, last) = (Color::RED, Color::from_rgbaf32_unchecked(0., 1., 0., 0.5), Color::BLUE);
		let samples = vec![(0.1, first, None), (0.4, middle, None), (0.9, last, None)];
		let stops: RampStops = samples.iter().map(|(position, color, _)| (*position, color.to_gamma_srgb_channels())).collect();

		// The curvatures of the start and end, by what they draw, with whether their repetitions can be written out
		let settings = [
			("circles growing around an off-center point", [-1., radius_curvature(0.75)], true),
			("circles shrinking within the start circle", [radius_curvature(2.), radius_curvature(-0.5)], true),
			("crossing circles", [radius_curvature(0.6); 2], false),
			("separate circles", [radius_curvature(-0.3), radius_curvature(-0.2)], false),
			("a line before a circle", [0., radius_curvature(0.25)], true),
			("a line past a circle, cut off at its far side", [radius_curvature(0.8), 0.], true),
			("a line inside a circle, reversed", [radius_curvature(0.7), 0.], true),
			("the last color, cut off", [0., radius_curvature(1.2)], true),
			("nearly flat circles", [radius_curvature(0.3), radius_curvature(-2500.)], true),
		];
		for (name, [start, end], repeatable) in settings {
			let shape = GradientShape::new(start, end, GradientModel::Standard, DAffine2::IDENTITY);
			let GradientShape::Standard(standard) = shape else {
				panic!("{name} should be curved, not {shape:?}")
			};

			for spread in [GradientSpread::Pad, GradientSpread::Repeat, GradientSpread::Reflect] {
				let covered = [DVec2::splat(-2.), DVec2::splat(3.)];
				let Some(ramp) = ramp(shape, spread, samples.clone(), covered) else {
					assert!(repeats(spread) && !repeatable, "{name} should be drawn with {spread:?}");
					continue;
				};

				for (x, y) in (0..50).flat_map(|x| (0..50).map(move |y| (x, y))) {
					let point = DVec2::new(x as f64, y as f64) * 0.1 - 2. + DVec2::new(0.0123, 0.0457);
					let expected = standard.t(point).map_or(TRANSPARENT, |t| {
						let position = match spread {
							GradientSpread::Repeat if t.is_finite() => t.rem_euclid(1.),
							GradientSpread::Reflect if t.is_finite() => 1. - (t.rem_euclid(2.) - 1.).abs(),
							_ => t,
						};
						sample_stops(&stops, position, false)
					});
					let drawn = drawn_color(&ramp, point);
					let matches = drawn.iter().zip(expected).all(|(drawn, expected)| (drawn - expected).abs() < 1e-3);
					assert!(matches, "{name} with {spread:?} at {point}: {drawn:?} rather than {expected:?}");
				}
			}
		}
	}

	#[test]
	fn repeating_radial_gradients_are_written_out_across_the_shape() {
		let samples = || vec![(0., Color::BLACK, None), (1., Color::WHITE, None)];
		let covered = [DVec2::ZERO, DVec2::new(1.5, 0.5)];

		// The farthest corner lies between 1 and 2 radii out, so two repetitions cover it
		let repeated = ramp(GradientShape::Radial, GradientSpread::Repeat, samples(), covered).unwrap();
		assert_eq!(repeated.contours, circles_to(2.));
		assert_eq!(repeated.stops, [(0., BLACK), (0.5, WHITE), (0.5, BLACK), (1., WHITE)]);

		let reflected = ramp(GradientShape::Radial, GradientSpread::Reflect, samples(), covered).unwrap();
		assert_eq!(reflected.stops, [(0., BLACK), (0.5, WHITE), (1., BLACK)]);

		// Far more repetitions than a PDF should hold are left to an image
		assert_eq!(ramp(GradientShape::Radial, GradientSpread::Repeat, samples(), [DVec2::ZERO, DVec2::splat(1e5)]), None);
	}

	#[test]
	fn hard_edges_at_an_end_of_the_range_keep_their_outer_color() {
		let transparent = Color::from_rgbaf32_unchecked(0., 0., 0., 0.);
		let samples = vec![(0., Color::WHITE, None), (1., Color::WHITE, None), (1., transparent, None)];
		let ramp = ramp(GradientShape::Radial, GradientSpread::Clear, samples, [DVec2::ZERO, DVec2::new(3.5, 0.)]).unwrap();

		assert_eq!(ramp.contours, circles_to(4.));
		assert_eq!(ramp.stops, [(0., WHITE), (0.25, WHITE), (0.25, [0.; 4]), (1., [0.; 4])]);

		// Also where the outer color's stop is doubled
		assert!(ends_on_hard_edge(&vec![(0., WHITE), (1., WHITE), (1., BLACK), (1., BLACK)]));
		assert!(ends_on_hard_edge(&vec![(0., BLACK), (0., BLACK), (0., WHITE), (1., WHITE)]));
		assert!(!ends_on_hard_edge(&vec![(0., WHITE), (0.5, WHITE), (0.5, BLACK), (1., BLACK), (1., BLACK)]));
	}
}
