use graphene_std::vector::style::GradientInterpolation;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{MarkerOverlap, SliderMarker};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum MarkerShape {
	Whole,
	Joined,
	Left,
	Right,
	Hidden,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(super) struct Marker {
	pub(super) position: f64,
	pub(super) midpoint: f64,
	#[serde(rename = "handleColorCSS")]
	pub(super) handle_color_css: String,
	#[serde(rename = "pairedWithNext")]
	pub(super) paired_with_next: bool,
	#[serde(rename = "dashedToNext")]
	pub(super) dashed_to_next: bool,
	#[serde(rename = "betweenNeighbors")]
	pub(super) between_neighbors: bool,
	#[serde(rename = "overlapNext")]
	pub(super) overlap_next: MarkerOverlap,
}

pub(super) fn read_markers(markers: &[SliderMarker]) -> Vec<Marker> {
	markers.iter().filter_map(|marker| serde_json::to_value(marker).and_then(serde_json::from_value).ok()).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Span {
	pub(super) index: usize,
	pub(super) left: f64,
	pub(super) width: f64,
}

pub(super) fn marker_shape(markers: &[Marker], index: usize) -> MarkerShape {
	let marker = &markers[index];
	let previous = index.checked_sub(1).and_then(|previous| markers.get(previous));
	let next = markers.get(index + 1);
	if marker.paired_with_next
		&& let Some(next) = next
	{
		return if next.position == marker.position { MarkerShape::Joined } else { MarkerShape::Left };
	}
	if let Some(previous) = previous
		&& previous.paired_with_next
	{
		return if previous.position == marker.position { MarkerShape::Hidden } else { MarkerShape::Right };
	}
	MarkerShape::Whole
}

pub(super) fn marker_spans(markers: &[Marker], allow_wrap: bool, linked: impl Fn(&Marker) -> bool) -> Vec<Span> {
	let mut spans = Vec::new();

	for (index, marker) in markers.iter().enumerate() {
		let Some(next) = markers.get(index + 1) else { continue };
		if !linked(marker) || next.position == marker.position {
			continue;
		}

		if next.position > marker.position {
			spans.push(Span {
				index,
				left: marker.position,
				width: next.position - marker.position,
			});
		} else if allow_wrap {
			spans.push(Span {
				index,
				left: marker.position,
				width: 1. - marker.position,
			});
			spans.push(Span {
				index,
				left: 0.,
				width: next.position,
			});
		} else {
			spans.push(Span {
				index,
				left: next.position,
				width: marker.position - next.position,
			});
		}
	}

	spans
}

/// The spans of the dashed links between markers, leaving out a link whose markers have overlapped past each other.
pub(super) fn dashed_spans(markers: &[Marker], allow_wrap: bool) -> Vec<Span> {
	let mut spans = marker_spans(markers, allow_wrap, |marker| marker.dashed_to_next);
	spans.retain(|span| {
		let (marker, next) = (&markers[span.index], &markers[span.index + 1]);
		marker.overlap_next == MarkerOverlap::Never || next.position >= marker.position
	});
	spans
}

pub(super) fn dashed_run(markers: &[Marker], index: usize) -> (usize, usize) {
	let first = if index > 0 && markers[index - 1].paired_with_next { index - 1 } else { index };
	let last = if markers.get(index + 1).is_some_and(|marker| marker.paired_with_next) && markers.get(index + 2).is_some() {
		index + 2
	} else {
		index + 1
	};
	(first, last)
}

pub(super) fn neighbor_bound<'a>(mut markers: impl Iterator<Item = &'a Marker>) -> Option<f64> {
	markers.find(|marker| !marker.between_neighbors).map(|marker| marker.position)
}

pub(super) fn diamond_positions(markers: &[Marker], show_midpoints: bool, track_cyclic: bool, track_interpolation: GradientInterpolation) -> Vec<f64> {
	if !show_midpoints || track_interpolation == GradientInterpolation::Stepped || markers.len() < 2 {
		return Vec::new();
	}
	let mut positions: Vec<f64> = markers.windows(2).map(|pair| pair[0].position + pair[0].midpoint * (pair[1].position - pair[0].position)).collect();

	if track_cyclic {
		let (first, last) = (&markers[0], &markers[markers.len() - 1]);
		let wrap_length = first.position + 1. - last.position;
		if wrap_length > 1e-9 {
			positions.push((last.position + last.midpoint * wrap_length) % 1.);
		}
	}

	positions
}

pub(super) fn midpoint_position(markers: &[Marker], index: usize, wrapped: bool, absolute: f64) -> Option<f64> {
	let left = markers.get(index)?.position;
	let right = if wrapped { markers.first()?.position + 1. } else { markers.get(index + 1)?.position };
	let range = right - left;
	if range <= 0. {
		return None;
	}

	let mut dead_zone_split = f64::NEG_INFINITY;
	if wrapped {
		let first = markers[0].position;
		if left >= 1. {
			dead_zone_split = f64::INFINITY;
		} else if first > 0. {
			dead_zone_split = (first + left) / 2.;
		}
	}
	let local = if absolute < dead_zone_split { absolute + 1. - left } else { absolute - left };
	Some(local / range)
}

#[cfg(test)]
mod tests {
	use super::super::tests::marker;
	use super::*;

	#[test]
	fn strip_across_the_ends() {
		let markers = [
			Marker {
				paired_with_next: true,
				..marker(0.75)
			},
			marker(0.25),
		];
		let paired = |marker: &Marker| marker.paired_with_next;
		assert_eq!(
			marker_spans(&markers, true, paired),
			[Span { index: 0, left: 0.75, width: 0.25 }, Span { index: 0, left: 0., width: 0.25 }]
		);
		assert_eq!(marker_spans(&markers, false, paired), [Span { index: 0, left: 0.25, width: 0.5 }]);
	}

	#[test]
	fn wrapped_diamond() {
		let markers = [marker(0.25), marker(0.75)];
		assert_eq!(diamond_positions(&markers, true, true, GradientInterpolation::Linear), [0.5, 0.]);
		assert!(diamond_positions(&markers, true, true, GradientInterpolation::Stepped).is_empty());
	}

	#[test]
	fn midpoint_across_the_ends() {
		fn assert_midpoint(positions: &[f64], index: usize, wrapped: bool, absolute: f64, expected: f64) {
			let markers: Vec<_> = positions.iter().copied().map(marker).collect();
			let position = midpoint_position(&markers, index, wrapped, absolute).unwrap();
			assert!((position - expected).abs() < 1e-9, "{position} != {expected}");
		}
		assert_midpoint(&[0.2, 0.8], 0, false, 0.5, 0.5);
		assert_midpoint(&[0.2, 0.8], 1, true, 0.9, 0.25);
		assert_midpoint(&[0.2, 0.8], 1, true, 0.1, 0.75);
		assert_midpoint(&[0., 0.8], 1, true, 0.1, -3.5);
		assert_eq!(midpoint_position(&[marker(0.5), marker(0.5)], 0, false, 0.5), None);
	}
}
