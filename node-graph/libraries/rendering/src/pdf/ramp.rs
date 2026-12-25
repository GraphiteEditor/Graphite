//! Lays out the color ramps of gradients in the form PDF viewers draw them.

use crate::backend::GradientPaint;
use crate::renderer::transform_is_invertible;
use core_types::math::quad::Quad;
use glam::DAffine2;
use graphic_types::vector_types::gradient_standard::GradientShape;
use vector_types::gradient::GradientSpread;

/// The most stops a radial gradient's repetitions are written out with, beyond which the GPU renders an image of it.
const MAX_REPEATED_STOPS: usize = 4096;

/// The straight-alpha sRGB colors of a ramp by their ascending positions, which a PDF interpolates between.
type RampStops = Vec<(f64, [f32; 4])>;

/// A gradient's stops, spanning a range of its positions, with offsets from 0 to 1 within that range.
#[derive(Debug, PartialEq)]
pub(super) struct Ramp {
	pub stops: RampStops,
	pub start: f64,
	pub end: f64,
}

impl Ramp {
	/// The ramp of a linear or radial gradient that `placement` places in the space of the `covered` area, or `None` if it repeats too often to write out.
	pub fn new(gradient: &GradientPaint, placement: DAffine2, covered: Quad) -> Option<Self> {
		let stops: RampStops = (gradient.samples.iter()).map(|(position, color, _)| (*position, color.to_gamma_srgb_channels())).collect();
		let radial = gradient.shape == GradientShape::Radial;

		// Krilla repeats a linear gradient itself, but only extends a radial one's end colors.
		// Some viewers skip an outer color that spans no length, so a hard edge at an end is moved inside the range.
		let repeats = matches!(gradient.spread, GradientSpread::Repeat | GradientSpread::Reflect);
		let written_out = if repeats { radial } else { ends_on_hard_edge(&stops) };
		if !written_out || !transform_is_invertible(placement) {
			return Some(Self { stops, start: 0., end: 1. });
		}

		// The positions the covered area reaches, along the gradient line or out from its center
		let corners = (placement.inverse() * covered).0;
		let positions = corners.map(|corner| if radial { corner.length() } else { corner.x });
		let (nearest, farthest) = positions.iter().fold((0_f64, 1_f64), |(nearest, farthest), position| (nearest.min(*position), farthest.max(*position)));

		let end = farthest.ceil();
		// A circle can't shrink past zero radius
		let start = if radial { 0. } else { nearest.floor() };
		let positioned = if repeats { repeated_stops(&stops, gradient.spread, end)? } else { stops };

		// Each end takes the color just inside the range
		let range = end - start;
		let mut stops = vec![(0., sample_stops(&positioned, start, false))];
		stops.extend(
			(positioned.iter())
				.filter(|(position, _)| *position > start && *position < end)
				.map(|&(position, color)| ((position - start) / range, color)),
		);
		stops.push((1., sample_stops(&positioned, end, true)));
		Some(Self { stops, start, end })
	}
}

/// The stops of the repetitions from 0 up to `end`, or `None` if they're too many to write out.
fn repeated_stops(stops: &RampStops, spread: GradientSpread, end: f64) -> Option<RampStops> {
	// Each repetition spans its whole length, from the color at its start to the one at its end
	let (first_color, last_color) = (stops.first()?.1, stops.last()?.1);
	let span: RampStops = std::iter::once((0., first_color)).chain(stops.iter().copied()).chain(std::iter::once((1., last_color))).collect();
	if end * span.len() as f64 > MAX_REPEATED_STOPS as f64 {
		return None;
	}

	let mut repeated = Vec::with_capacity(end as usize * span.len());
	for repetition in 0..end as usize {
		let base = repetition as f64;
		match spread == GradientSpread::Reflect && repetition % 2 == 1 {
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

	const BLACK: [f32; 4] = [0., 0., 0., 1.];
	const WHITE: [f32; 4] = [1., 1., 1., 1.];

	fn ramp(shape: GradientShape, spread: GradientSpread, samples: Vec<(f64, Color, Option<f64>)>, covered: [DVec2; 2]) -> Option<Ramp> {
		let gradient = GradientPaint {
			shape,
			samples,
			spread,
			transform: DAffine2::IDENTITY,
		};
		Ramp::new(&gradient, DAffine2::IDENTITY, Quad::from_box(covered))
	}

	#[test]
	fn repeating_radial_gradients_are_written_out_across_the_shape() {
		let samples = || vec![(0., Color::BLACK, None), (1., Color::WHITE, None)];
		let covered = [DVec2::ZERO, DVec2::new(1.5, 0.5)];

		// The farthest corner lies between 1 and 2 radii out, so two repetitions cover it
		let repeated = ramp(GradientShape::Radial, GradientSpread::Repeat, samples(), covered).unwrap();
		assert_eq!((repeated.start, repeated.end), (0., 2.));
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

		assert_eq!((ramp.start, ramp.end), (0., 4.));
		assert_eq!(ramp.stops, [(0., WHITE), (0.25, WHITE), (0.25, [0.; 4]), (1., [0.; 4])]);

		// Also where the outer color's stop is doubled
		assert!(ends_on_hard_edge(&vec![(0., WHITE), (1., WHITE), (1., BLACK), (1., BLACK)]));
		assert!(ends_on_hard_edge(&vec![(0., BLACK), (0., BLACK), (0., WHITE), (1., WHITE)]));
		assert!(!ends_on_hard_edge(&vec![(0., WHITE), (0.5, WHITE), (0.5, BLACK), (1., BLACK), (1., BLACK)]));
	}
}
