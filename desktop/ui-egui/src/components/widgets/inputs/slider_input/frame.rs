use super::markers::{Marker, MarkerShape, Span, dashed_run, marker_shape, neighbor_bound};
use super::state::State;
use super::style::SliderStyle;
use egui::{Pos2, Rect, Vec2, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{MarkerOverlap, SliderInput as Props};

pub(super) struct Frame<'a> {
	pub(super) props: &'a Props,
	pub(super) style: &'a SliderStyle,
	pub(super) markers: &'a [Marker],
	pub(super) rect: Rect,
	pub(super) strip: Rect,
	pub(super) lane: Rect,
	pub(super) strips: Vec<Span>,
	pub(super) dashes: Vec<Span>,
	pub(super) midpoints: Vec<f64>,
	pub(super) time: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Hit {
	Marker(usize),
	Midpoint(usize),
	Strip(usize),
	Dash(usize),
	Lane,
	Track,
}

impl Frame<'_> {
	pub(super) fn pointer_position(&self, pointer: Pos2, clamp: bool) -> f64 {
		let ratio = f64::from((pointer.x - self.lane.min.x) / self.lane.width());
		if clamp { ratio.clamp(0., 1.) } else { ratio }
	}

	fn x(&self, position: f64) -> f32 {
		self.lane.min.x + position as f32 * self.lane.width()
	}

	pub(super) fn marker_box(&self, index: usize) -> Rect {
		let x = self.x(self.markers[index].position);
		let half_width = self.style.marker_half_width;
		Rect::from_min_max(pos2(x - half_width, self.lane.min.y), pos2(x + half_width, self.lane.max.y))
	}

	pub(super) fn marker_hit_box(&self, index: usize) -> Option<Rect> {
		let shape = marker_shape(self.markers, index);
		if shape == MarkerShape::Hidden || !(0. ..=1.).contains(&self.markers[index].position) {
			return None;
		}
		let drawn = self.marker_box(index);
		let padded = drawn.with_min_y(drawn.min.y - self.style.marker_size);
		Some(match shape {
			MarkerShape::Left => padded.with_max_x(drawn.center().x),
			MarkerShape::Right => padded.with_min_x(drawn.center().x),
			_ => padded,
		})
	}

	pub(super) fn over_marker_shape(&self, index: usize, pointer: Pos2) -> bool {
		let drawn = self.marker_box(index);
		let local = pointer - drawn.min;
		drawn.contains(pointer) && local.y >= (local.x - self.style.marker_half_width).abs()
	}

	pub(super) fn midpoint_box(&self, midpoint: f64) -> Rect {
		let size = self.style.midpoint_size;
		Rect::from_min_size(pos2(self.x(midpoint) - size / 2., self.rect.min.y + self.style.midpoint_track_height - size), Vec2::splat(size))
	}

	pub(super) fn span_rect(&self, span: &Span) -> Rect {
		let style = self.style;
		Rect::from_min_size(
			pos2(self.x(span.left), self.lane.min.y + style.span_top),
			vec2(span.width as f32 * self.lane.width(), style.span_height),
		)
	}

	pub(super) fn hit_test(&self, pointer: Pos2, state: &State) -> Option<Hit> {
		if !self.rect.contains(pointer) {
			return None;
		}

		let highlighted = state.highlighted_run();
		let is_active = |index: usize| highlighted.is_some_and(|(first, last)| (first..=last).contains(&index));
		let marker_at = |only_active: bool| {
			(0..self.markers.len())
				.rev()
				.find(|&index| (!only_active || is_active(index)) && self.marker_hit_box(index).is_some_and(|hit_box| hit_box.contains(pointer)))
		};
		let midpoint_at = |only_active: bool| {
			(0..self.midpoints.len()).rev().find(|&index| {
				let midpoint = self.midpoints[index];
				(!only_active || state.is_midpoint_active(index)) && (0. ..=1.).contains(&midpoint) && self.midpoint_box(midpoint).contains(pointer)
			})
		};

		if !self.props.disabled
			&& let Some(index) = marker_at(true)
		{
			return Some(Hit::Marker(index));
		}
		if let Some(index) = midpoint_at(true) {
			return Some(Hit::Midpoint(index));
		}
		if let Some(index) = marker_at(false) {
			return Some(Hit::Marker(index));
		}
		if let Some(index) = self.strips.iter().rposition(|strip| self.span_rect(strip).contains(pointer)) {
			return Some(Hit::Strip(index));
		}
		if let Some(index) = self.dashes.iter().rposition(|dash| self.span_rect(dash).contains(pointer)) {
			return Some(Hit::Dash(index));
		}
		if !self.props.allow_insert && self.lane.contains(pointer) {
			return Some(Hit::Lane);
		}
		if let Some(index) = midpoint_at(false) {
			return Some(Hit::Midpoint(index));
		}
		self.strip.contains(pointer).then_some(Hit::Track)
	}

	pub(super) fn hit_run(&self, hit: Hit) -> Option<(usize, usize)> {
		match hit {
			Hit::Marker(index) if marker_shape(self.markers, index) == MarkerShape::Joined => Some((index, index + 1)),
			Hit::Marker(index) => Some((index, index)),
			Hit::Strip(strip) => Some((self.strips[strip].index, self.strips[strip].index + 1)),
			Hit::Dash(dash) => Some(dashed_run(self.markers, self.dashes[dash].index)),
			Hit::Midpoint(_) | Hit::Lane | Hit::Track => None,
		}
	}

	pub(super) fn hold_between_neighbors(&self, first: usize, last: usize, start: f64, spacing: f64, position: f64, wrap: bool) -> f64 {
		let props = self.props;
		let count = self.markers.len();
		let reorder = props.allow_reorder && props.allow_select;

		let held = if !reorder && !props.allow_wrap && self.markers.iter().any(|marker| marker.overlap_next != MarkerOverlap::Never) {
			self.hold_with_overlaps(first, last, position)
		} else if !reorder && !props.allow_wrap {
			// The markers may have become fewer since the drag began
			let lower = neighbor_bound(self.markers.iter().take(first).rev()).unwrap_or(0.);
			let upper = neighbor_bound(self.markers.iter().skip(last + 1)).unwrap_or(1.) - spacing;
			position.min(upper).max(lower)
		} else if !reorder && last - first + 1 < count {
			let lower_neighbor = self.markers[(first + count - 1) % count].position;
			let upper_neighbor = self.markers[(last + 1) % count].position;
			let lower = lower_neighbor + (start - lower_neighbor).floor();
			let upper = upper_neighbor + (start + spacing - upper_neighbor).ceil() - spacing;
			position.min(upper).max(lower)
		} else {
			position
		};

		if !props.allow_wrap {
			return held;
		}
		if wrap { held - held.floor() } else { held.min(1. - spacing).max(0.) }
	}

	/// Holds the run of markers within the track and within the bounds its members have from the markers outside it, as the editor's `overlap_bounds` gives them.
	fn hold_with_overlaps(&self, first: usize, last: usize, position: f64) -> f64 {
		let overlap = |index: Option<usize>| index.and_then(|index| self.markers.get(index)).map_or(MarkerOverlap::Never, |marker| marker.overlap_next);
		let outside_run = |index: &usize| *index < self.markers.len() && !(first..=last).contains(index);
		let bounds_beyond = |near: Option<usize>, far: Option<usize>| {
			let overlaps = [overlap(near), overlap(far)];
			overlaps.contains(&MarkerOverlap::NextOnly) && !overlaps.contains(&MarkerOverlap::Freely)
		};

		// The markers may have become fewer since the drag began
		let Some(last) = self.markers.len().checked_sub(1).map(|end| last.min(end)).filter(|last| *last >= first) else {
			return position;
		};

		let (mut lower, mut upper) = (0_f64, 1_f64);
		for index in first..=last {
			let offset = self.markers[index].position - self.markers[first].position;
			lower = lower.max(-offset);
			upper = upper.min(1. - offset);

			// A neighbor bounds the marker unless they overlap, and past a neighbor overlapping only its next, so does the marker beyond it
			let (previous, before_previous) = (index.checked_sub(1), index.checked_sub(2));
			let previous_bound = previous.filter(|_| overlap(previous) == MarkerOverlap::Never);
			let before_previous_bound = before_previous.filter(|_| bounds_beyond(previous, before_previous));
			let next_bound = (overlap(Some(index)) == MarkerOverlap::Never).then_some(index + 1);
			let after_next_bound = bounds_beyond(Some(index), Some(index + 1)).then_some(index + 2);

			for bound in [previous_bound, before_previous_bound].into_iter().flatten().filter(outside_run) {
				lower = lower.max(self.markers[bound].position - offset);
			}
			for bound in [next_bound, after_next_bound].into_iter().flatten().filter(outside_run) {
				upper = upper.min(self.markers[bound].position - offset);
			}
		}

		position.min(upper).max(lower)
	}

	pub(super) fn nearest_marker_index(&self, position: f64) -> Option<usize> {
		let distance = |marker: &Marker| (marker.position - position).abs();
		self.markers
			.iter()
			.enumerate()
			.filter(|(_, marker)| (0. ..=1.).contains(&marker.position))
			.min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
			.map(|(index, _)| index)
	}
}

#[cfg(test)]
mod tests {
	use super::super::height;
	use super::super::markers::diamond_positions;
	use super::super::style::layout_style;
	use super::super::tests::marker;
	use super::*;
	use graphene_std::vector::style::GradientInterpolation;

	#[test]
	fn held_between_neighbors_across_the_ends() {
		let props = Props {
			allow_wrap: true,
			..Default::default()
		};
		let markers = [marker(0.25), marker(0.5), marker(0.75)];
		let frame = Frame {
			props: &props,
			style: &layout_style(&props),
			markers: &markers,
			rect: Rect::NOTHING,
			strip: Rect::NOTHING,
			lane: Rect::NOTHING,
			strips: Vec::new(),
			dashes: Vec::new(),
			midpoints: Vec::new(),
			time: 0.,
		};
		assert_eq!(frame.hold_between_neighbors(0, 0, 0.25, 0., -0.125, true), 0.875);
		assert_eq!(frame.hold_between_neighbors(0, 0, 0.25, 0., -0.5, true), 0.75);
		assert_eq!(frame.hold_between_neighbors(0, 0, 0.25, 0., 0.625, true), 0.5);
	}

	#[test]
	fn split_handles_pass_each_other_as_far_as_their_overlaps_allow() {
		let held = |overlap_next: [MarkerOverlap; 3], positions: [f64; 4], (first, last): (usize, usize), position: f64| {
			let props = Props::default();
			let mut markers = positions.map(marker);
			for (marker, overlap_next) in markers.iter_mut().zip(overlap_next) {
				marker.overlap_next = overlap_next;
			}
			let frame = Frame {
				props: &props,
				style: &layout_style(&props),
				markers: &markers,
				rect: Rect::NOTHING,
				strip: Rect::NOTHING,
				lane: Rect::NOTHING,
				strips: Vec::new(),
				dashes: Vec::new(),
				midpoints: Vec::new(),
				time: 0.,
			};
			frame.hold_between_neighbors(first, last, positions[first], positions[last] - positions[first], position, false)
		};
		use MarkerOverlap::{Freely, Never, NextOnly};

		let apart = [0.125, 0.25, 0.75, 0.875];
		assert_eq!(held([Never, Never, Never], apart, (1, 1), 0.8125), 0.75, "neighbors that never overlap");
		assert_eq!(held([Never, Freely, Never], apart, (1, 1), 1.), 1., "a black half past both white halves");
		assert_eq!(held([Never, Freely, Never], apart, (1, 1), 0.), 0.125, "but not past its own other half");
		assert_eq!(held([Never, Freely, Never], apart, (0, 1), 1.), 0.875, "a whole handle, up to its far half reaching the end");
		assert_eq!(held([Never, NextOnly, Never], apart, (1, 1), 1.), 0.875, "past the next marker, but not the one beyond");

		let crossed = [0.625, 0.75, 0.25, 0.375];
		assert_eq!(held([Never, Freely, Never], crossed, (0, 1), 0.5), 0.5, "handles already crossed don't jump back");
	}

	#[test]
	fn a_marker_that_is_gone_while_dragged_is_held_after_those_left() {
		let props = Props::default();
		let markers = [marker(0.25)];
		let frame = Frame {
			props: &props,
			style: &layout_style(&props),
			markers: &markers,
			rect: Rect::NOTHING,
			strip: Rect::NOTHING,
			lane: Rect::NOTHING,
			strips: Vec::new(),
			dashes: Vec::new(),
			midpoints: Vec::new(),
			time: 0.,
		};
		assert_eq!(frame.hold_between_neighbors(2, 2, 0.75, 0., 0.5, false), 0.5);
		assert_eq!(frame.hold_between_neighbors(2, 2, 0.75, 0., 0.125, false), 0.25);
	}

	#[test]
	fn midpoint_diamonds_take_the_pointer_within_the_widget() {
		let props = Props {
			show_midpoints: true,
			..Default::default()
		};
		egui::Context::default()
			.run_ui(egui::RawInput::default(), |ui| assert_eq!(height(ui, &props, 24.), 32.))
			.textures_delta
			.clear();

		let markers = [marker(0.), marker(1.)];
		let rect = Rect::from_min_size(Pos2::ZERO, vec2(112., 32.));
		let frame = Frame {
			props: &props,
			style: &layout_style(&props),
			markers: &markers,
			rect,
			strip: Rect::from_min_max(pos2(0., 8.), pos2(112., 24.)),
			lane: Rect::from_min_max(pos2(6., 20.), pos2(106., 32.)),
			strips: Vec::new(),
			dashes: Vec::new(),
			midpoints: diamond_positions(&markers, true, false, GradientInterpolation::Linear),
			time: 0.,
		};
		let diamond = frame.midpoint_box(0.5);
		assert!(rect.contains_rect(diamond));
		assert_eq!(frame.hit_test(diamond.center(), &State::default()), Some(Hit::Midpoint(0)));
	}
}
