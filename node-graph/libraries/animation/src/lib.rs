//! Animation Curves

use dyn_any::DynAny;

use glam::{DVec2, FloatExt};
use graphene_hash::CacheHash;
use kurbo::{CubicBez, ParamCurve, Point};
use serde::Deserialize;

/// Keyframes closer together in time than this, in seconds, are at the same time, allowing for floating-point error.
pub const SAME_TIME_TOLERANCE: f64 = 1e-6;

/// Times closer than this fraction of their magnitude (or of one second, nearer zero) differ only by floating-point error.
const FLOATING_POINT_ERROR_TOLERANCE: f64 = 4. * f64::EPSILON;

// Every keyframe defines a left handle point for any bezier easings to the left,
// and info defining the behavior to the right hand side of the keyframe
#[derive(Debug, Clone, Copy, PartialEq, CacheHash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Keyframe {
	/// If None, defaults to knot in the case of a bezier keyframe to the left.
	pub left_handle: Option<DVec2>,
	pub knot: DVec2,
	pub interp_behavior: InterpolationBehavior,
	#[cfg_attr(feature = "serde", serde(default))]
	pub handle_mode: HandleMode,
}
impl Keyframe {
	pub fn new_linear(knot: DVec2, left_handle: Option<DVec2>) -> Self {
		Self {
			left_handle,
			knot,
			interp_behavior: InterpolationBehavior::Linear,
			handle_mode: HandleMode::Sharp,
		}
	}
	pub fn new_hold(knot: DVec2, left_handle: Option<DVec2>) -> Self {
		Self {
			left_handle,
			knot,
			interp_behavior: InterpolationBehavior::Hold,
			handle_mode: HandleMode::Sharp,
		}
	}
	pub fn new_bezier(knot: DVec2, left_handle: Option<DVec2>, right_handle: DVec2) -> Self {
		Self {
			left_handle,
			knot,
			interp_behavior: InterpolationBehavior::Bezier { right_handle },
			handle_mode: HandleMode::Sharp,
		}
	}
	/// A bezier keyframe whose handles are placed by [`AnimationCurve::update_automatic_handles`] once it's part of a curve.
	pub fn new_automatic(knot: DVec2) -> Self {
		Self {
			left_handle: None,
			knot,
			interp_behavior: InterpolationBehavior::Bezier { right_handle: knot },
			handle_mode: HandleMode::Auto,
		}
	}

	/// The handle that shapes the bezier segment to the right of this keyframe, if that segment is a bezier.
	pub fn right_handle(&self) -> Option<DVec2> {
		match self.interp_behavior {
			InterpolationBehavior::Bezier { right_handle } => Some(right_handle),
			_ => None,
		}
	}

	/// Moves the keyframe and its handles together by the given offset in time and value.
	pub fn translate(&mut self, offset: DVec2) {
		self.knot += offset;
		if let Some(left_handle) = &mut self.left_handle {
			*left_handle += offset;
		}
		if let InterpolationBehavior::Bezier { right_handle } = &mut self.interp_behavior {
			*right_handle += offset;
		}
	}
}

#[derive(Debug, Clone, Copy, PartialEq, CacheHash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum InterpolationBehavior {
	Bezier {
		right_handle: DVec2,
	},
	/// The keyframe's value holds until the next keyframe.
	Hold,
	Linear,
}

/// How a keyframe's handles are placed, as the Path tool's anchors have smooth or sharp handles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, CacheHash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum HandleMode {
	/// [`AnimationCurve::update_automatic_handles`] places the handles to ease smoothly through the neighboring keyframes without overshooting them.
	Auto,
	/// The handles are placed by the user, facing opposite ways in line with each other.
	Smooth,
	/// The handles are placed by the user and move independently.
	#[default]
	Sharp,
}

#[derive(Default, Debug, Clone, PartialEq, DynAny, CacheHash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AnimationCurve {
	#[serde(deserialize_with = "deserialize_keyframes")]
	keyframes: Vec<Keyframe>, // not public to maintain sorted order
	/// The sRGB color the curve is drawn in when editing it, if one was chosen rather than given automatically.
	#[cfg_attr(feature = "serde", serde(default))]
	pub color: Option<[u8; 3]>,
}

impl AnimationCurve {
	pub const fn new() -> Self {
		Self { keyframes: Vec::new(), color: None }
	}

	pub fn evaluate(&self, time: f64) -> f64 {
		if self.keyframes.is_empty() || !time.is_finite() {
			return 0.0;
		}

		// Within floating-point error of a keyframe's time, as where a hold keyframe begins, the curve takes its value
		let tolerance = time.abs().max(1.) * FLOATING_POINT_ERROR_TOLERANCE;
		let index = match self.search_time_within(time, tolerance) {
			Ok(index) => return self.keyframes[index].knot.y,
			Err(0) => return self.keyframes[0].knot.y,
			Err(index) if index == self.keyframes.len() => return self.keyframes[index - 1].knot.y,
			Err(index) => index,
		};

		let segment_start = &self.keyframes[index - 1];
		let segment_end = &self.keyframes[index];
		let start = segment_start.knot;
		let end = segment_end.knot;

		match segment_start.interp_behavior {
			InterpolationBehavior::Bezier { right_handle } => {
				let left_handle = segment_end.left_handle.unwrap_or(end);
				let curve = segment_bezier(start, right_handle, left_handle, end);

				// Find the value of t where curve.x == time to find the value
				let t = kurbo::common::solve_itp(|t| curve.eval(t).x - time, 0.0, 1.0, 1e-7, 1, 0.2, start.x - time, end.x - time);

				curve.eval(t).y
			}
			InterpolationBehavior::Hold => start.y,
			InterpolationBehavior::Linear => start.y.lerp(end.y, (time - start.x) / (end.x - start.x)),
		}
	}

	pub fn keyframes(&self) -> &[Keyframe] {
		&self.keyframes
	}

	/// Pushes a new keyframe, taking the place and exact time of any already at the same time (within [`SAME_TIME_TOLERANCE`]).
	/// Returns the index of the keyframe, or `None` if its time isn't finite, in which case it's left out.
	pub fn insert_keyframe(&mut self, mut keyframe: Keyframe) -> Option<usize> {
		if !keyframe.knot.x.is_finite() {
			log::error!("A keyframe can't be inserted at the non-finite time {}", keyframe.knot.x);
			return None;
		}

		let index = match self.search_time(keyframe.knot.x) {
			Ok(index) => {
				let time = self.keyframes[index].knot.x;
				keyframe.translate(DVec2::new(time - keyframe.knot.x, 0.));
				keyframe.knot.x = time;

				self.keyframes[index] = keyframe;
				index
			}
			Err(index) => {
				self.keyframes.insert(index, keyframe);
				index
			}
		};
		Some(index)
	}

	/// Pushes a keyframe taking the place only of one at exactly its time, to update or put back a keyframe without replacing neighbors closer than [`SAME_TIME_TOLERANCE`].
	/// Returns the index of the keyframe, or `None` if its time isn't finite, in which case it's left out.
	pub fn insert_keyframe_at_exact_time(&mut self, keyframe: Keyframe) -> Option<usize> {
		let time = keyframe.knot.x;
		if !time.is_finite() {
			log::error!("A keyframe can't be inserted at the non-finite time {time}");
			return None;
		}

		let index = self.keyframes.partition_point(|existing| existing.knot.x < time);
		match self.keyframes.get_mut(index) {
			Some(existing) if existing.knot.x == time => *existing = keyframe,
			_ => self.keyframes.insert(index, keyframe),
		}
		Some(index)
	}

	pub fn remove_keyframe(&mut self, idx: usize) -> Option<Keyframe> {
		if idx >= self.keyframes.len() {
			return None;
		}
		Some(self.keyframes.remove(idx))
	}

	/// The index of the keyframe at the given time (within [`SAME_TIME_TOLERANCE`]), if there is one.
	pub fn keyframe_index_at(&self, time: f64) -> Option<usize> {
		self.search_time(time).ok()
	}

	/// The index of the keyframe at the given time (within [`SAME_TIME_TOLERANCE`]) as `Ok`, or else the index where one would be inserted as `Err`.
	fn search_time(&self, time: f64) -> Result<usize, usize> {
		self.search_time_within(time, SAME_TIME_TOLERANCE)
	}

	/// The index of the keyframe nearest the given time, if it's within the tolerance, as `Ok`, or else the index where one would be inserted as `Err`.
	fn search_time_within(&self, time: f64, tolerance: f64) -> Result<usize, usize> {
		let index = self.keyframes.partition_point(|keyframe| keyframe.knot.x < time);
		let with_distance = |index: usize| self.keyframes.get(index).map(|keyframe| (index, (keyframe.knot.x - time).abs()));

		[index.checked_sub(1), Some(index)]
			.into_iter()
			.flatten()
			.filter_map(with_distance)
			.filter(|&(_, distance)| distance < tolerance)
			.min_by(|(_, a), (_, b)| a.total_cmp(b))
			.map(|(index, _)| index)
			.ok_or(index)
	}

	/// Places the handles of keyframes with [`HandleMode::Auto`] to ease smoothly through their neighbors without overshooting them.
	pub fn update_automatic_handles(&mut self) {
		for index in 0..self.keyframes.len() {
			if self.keyframes[index].handle_mode != HandleMode::Auto {
				continue;
			}

			let knot = self.keyframes[index].knot;
			let previous = index.checked_sub(1).map(|previous_index| self.keyframes[previous_index].knot);
			let next = self.keyframes.get(index + 1).map(|keyframe| keyframe.knot);

			let slope = match (previous, next) {
				(Some(previous), Some(next)) if (knot.y - previous.y) * (next.y - knot.y) > 0. => {
					let slope = (next.y - previous.y) / (next.x - previous.x);
					let left_limit = 3. * (knot.y - previous.y).abs() / (knot.x - previous.x);
					let right_limit = 3. * (next.y - knot.y).abs() / (next.x - knot.x);
					slope.signum() * slope.abs().min(left_limit).min(right_limit)
				}
				_ => 0.,
			};

			let keyframe = &mut self.keyframes[index];
			keyframe.left_handle = previous.map(|previous| {
				let reach = (knot.x - previous.x) / 3.;
				DVec2::new(knot.x - reach, knot.y - slope * reach)
			});
			if let InterpolationBehavior::Bezier { right_handle } = &mut keyframe.interp_behavior {
				let reach = next.map_or(0., |next| (next.x - knot.x) / 3.);
				*right_handle = DVec2::new(knot.x + reach, knot.y + slope * reach);
			}
		}
	}
}

/// The bezier a segment between two keyframes is evaluated along, with its handles kept from folding the curve back in time.
/// Each handle stays on its own side of the segment, and if together they reach past each other, both are shortened by the same factor along their angles.
pub fn segment_bezier(start: DVec2, right_handle: DVec2, left_handle: DVec2, end: DVec2) -> CubicBez {
	let mut right_offset = DVec2::new((right_handle.x - start.x).max(0.), right_handle.y - start.y);
	let mut left_offset = DVec2::new((left_handle.x - end.x).min(0.), left_handle.y - end.y);

	let reach = right_offset.x - left_offset.x;
	let length = end.x - start.x;
	if reach > length {
		let factor = length / reach;
		right_offset *= factor;
		left_offset *= factor;
	}

	let point = |position: DVec2| Point::new(position.x, position.y);
	CubicBez::new(point(start), point(start + right_offset), point(end + left_offset), point(end))
}

/// A pair of animation curves, one for each component of a two-dimensional vector value.
#[derive(Default, Debug, Clone, PartialEq, DynAny, CacheHash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AnimationCurveVec2 {
	pub x: AnimationCurve,
	pub y: AnimationCurve,
}

impl AnimationCurveVec2 {
	pub fn evaluate(&self, time: f64) -> DVec2 {
		DVec2::new(self.x.evaluate(time), self.y.evaluate(time))
	}
}

/// An animation curve for an integer value, which steps between whole numbers by rounding the curve's value.
#[derive(Default, Debug, Clone, PartialEq, DynAny, CacheHash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct IntegerAnimationCurve {
	pub curve: AnimationCurve,
}

impl IntegerAnimationCurve {
	pub fn evaluate(&self, time: f64) -> i64 {
		self.curve.evaluate(time).round() as i64
	}
}

/// An animation of a value without in-between states, like a boolean or a choice, which holds each keyframe's value until the next keyframe.
pub trait HeldValue<T> {
	fn value_at(&self, time: f64) -> T;
}

/// Deserialize a list of keyframes, ensuring they meet all evaluate preconditions.
fn deserialize_keyframes<'de, D>(deserializer: D) -> Result<Vec<Keyframe>, D::Error>
where
	D: serde::Deserializer<'de>,
{
	let mut keyframes = <Vec<Keyframe>>::deserialize(deserializer)?;

	// Sorted by time, keeping distinct times however close, and only the last of any keyframes at exactly the same time
	keyframes.retain(|keyframe| keyframe.knot.x.is_finite());
	for keyframe in &mut keyframes {
		// Negative zero becomes zero, so the total order sorts the two as the same time
		if keyframe.knot.x == 0. {
			keyframe.knot.x = 0.;
		}
	}
	keyframes.sort_by(|a, b| a.knot.x.total_cmp(&b.knot.x));
	keyframes.dedup_by(|later, earlier| {
		let same_time = later.knot.x == earlier.knot.x;
		if same_time {
			*earlier = *later;
		}
		same_time
	});

	Ok(keyframes)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	pub fn out_of_bounds() {
		let empty_curve = AnimationCurve::new();
		assert_eq!(empty_curve.evaluate(10.0), 0.0);

		let mut single_kf = AnimationCurve::new();
		single_kf.insert_keyframe(Keyframe {
			left_handle: None,
			knot: DVec2::new(1.0, 10.0),
			interp_behavior: InterpolationBehavior::Hold,
			handle_mode: HandleMode::Sharp,
		});
		assert_eq!(single_kf.evaluate(0.0), 10.0);
		assert_eq!(single_kf.evaluate(2.0), 10.0);
	}

	#[test]
	pub fn bezier_segment() {
		let mut anim_curve = AnimationCurve::new();
		anim_curve.insert_keyframe(Keyframe {
			left_handle: None,
			knot: DVec2::new(0.0, 0.0),
			interp_behavior: InterpolationBehavior::Bezier { right_handle: DVec2::new(0.5, 0.0) },
			handle_mode: HandleMode::Sharp,
		});
		anim_curve.insert_keyframe(Keyframe {
			left_handle: Some(DVec2::new(0.5, 1.0)),
			knot: DVec2::new(1.0, 1.0),
			interp_behavior: InterpolationBehavior::Hold,
			handle_mode: HandleMode::Sharp,
		});

		assert_eq!(anim_curve.evaluate(0.5), 0.5);
		assert!((anim_curve.evaluate(0.25) - 0.104).abs() < 0.01);
		assert!((anim_curve.evaluate(0.75) - 0.896).abs() < 0.01);
	}

	#[test]
	pub fn simple_segments() {
		let mut anim_curve = AnimationCurve::new();
		anim_curve.insert_keyframe(Keyframe {
			left_handle: None,
			knot: DVec2::new(0.0, 0.0),
			interp_behavior: InterpolationBehavior::Linear,
			handle_mode: HandleMode::Sharp,
		});
		anim_curve.insert_keyframe(Keyframe {
			left_handle: None,
			knot: DVec2::new(1.0, 1.0),
			interp_behavior: InterpolationBehavior::Hold,
			handle_mode: HandleMode::Sharp,
		});
		anim_curve.insert_keyframe(Keyframe {
			left_handle: None,
			knot: DVec2::new(2.0, 0.0),
			interp_behavior: InterpolationBehavior::Hold,
			handle_mode: HandleMode::Sharp,
		});
		anim_curve.insert_keyframe(Keyframe {
			left_handle: None,
			knot: DVec2::new(3.0, 1.0),
			interp_behavior: InterpolationBehavior::Hold,
			handle_mode: HandleMode::Sharp,
		});

		assert_eq!(anim_curve.evaluate(0.5), 0.5);
		assert_eq!(anim_curve.evaluate(0.25), 0.25);
		assert_eq!(anim_curve.evaluate(0.75), 0.75);

		assert_eq!(anim_curve.evaluate(2.5), 0.0);
	}

	#[test]
	pub fn hold_segment() {
		let mut anim_curve = AnimationCurve::new();
		anim_curve.insert_keyframe(Keyframe {
			left_handle: None,
			knot: DVec2::new(0.0, 0.0),
			interp_behavior: InterpolationBehavior::Hold,
			handle_mode: HandleMode::Sharp,
		});
		anim_curve.insert_keyframe(Keyframe {
			left_handle: None,
			knot: DVec2::new(1.0, 5.0),
			interp_behavior: InterpolationBehavior::Hold,
			handle_mode: HandleMode::Sharp,
		});
		anim_curve.insert_keyframe(Keyframe {
			left_handle: None,
			knot: DVec2::new(2.0, -3.0),
			interp_behavior: InterpolationBehavior::Hold,
			handle_mode: HandleMode::Sharp,
		});

		assert_eq!(anim_curve.evaluate(-1.0), 0.0);
		assert_eq!(anim_curve.evaluate(0.0), 0.0);
		assert_eq!(anim_curve.evaluate(0.5), 0.0);
		assert_eq!(anim_curve.evaluate(1.0), 5.0);
		assert_eq!(anim_curve.evaluate(2.0), -3.0);
	}

	#[test]
	pub fn automatic_handles() {
		let mut anim_curve = AnimationCurve::new();
		for knot in [DVec2::new(0., 0.), DVec2::new(1., 1.), DVec2::new(3., 2.), DVec2::new(4., 0.)] {
			anim_curve.insert_keyframe(Keyframe::new_automatic(knot));
		}
		anim_curve.update_automatic_handles();
		let keyframes = anim_curve.keyframes();

		// The ends and the peak are extremes, so their handles lie flat, reaching a third of the way to each neighbor
		assert_eq!(keyframes[0].right_handle(), Some(DVec2::new(1. / 3., 0.)));
		assert_eq!(keyframes[2].left_handle, Some(DVec2::new(3. - 2. / 3., 2.)));
		assert_eq!(keyframes[2].right_handle(), Some(DVec2::new(3. + 1. / 3., 2.)));
		assert_eq!(keyframes[3].left_handle, Some(DVec2::new(4. - 1. / 3., 0.)));

		// A keyframe on the way up slopes along the line between its neighbors
		let left_handle = keyframes[1].left_handle.unwrap();
		let right_handle = keyframes[1].right_handle().unwrap();
		assert!((right_handle - left_handle).normalize().abs_diff_eq(DVec2::new(3., 2.).normalize(), 1e-9));

		// The curve never passes beyond the values at its keyframes
		for i in 0..=400 {
			let value = anim_curve.evaluate(i as f64 / 100.);
			assert!((-1e-9..=2. + 1e-9).contains(&value), "Overshot to {value} at time {}", i as f64 / 100.);
		}
	}

	#[test]
	pub fn mirrored_segments_with_handles_reaching_past_each_other_evaluate_as_mirror_images() {
		// A peak whose handles slope down toward flat ends, each segment's pair of handles together reaching farther than it's long
		let mut anim_curve = AnimationCurve::new();
		anim_curve.insert_keyframe(Keyframe::new_bezier(DVec2::new(0., 0.), None, DVec2::new(12., 0.)));
		anim_curve.insert_keyframe(Keyframe::new_bezier(DVec2::new(13., 10.), Some(DVec2::new(9., 5.)), DVec2::new(17., 5.)));
		anim_curve.insert_keyframe(Keyframe::new_bezier(DVec2::new(26., 0.), Some(DVec2::new(14., 0.)), DVec2::new(26., 0.)));

		for i in 1..130 {
			let offset = i as f64 / 10.;
			let (before, after) = (anim_curve.evaluate(13. - offset), anim_curve.evaluate(13. + offset));
			assert!((before - after).abs() < 1e-6, "{before} before the peak differs from {after} after it, {offset} away");
		}

		// The curve reaches the peak along its handle there, which rises by 5 over 4
		let slope = (10. - anim_curve.evaluate(12.999)) / 0.001;
		assert!((slope - 5. / 4.).abs() < 0.01, "Reached the peak at a slope of {slope}");
	}

	#[test]
	pub fn a_keyframe_moved_onto_another_replaces_it_despite_floating_point_error() {
		let mut anim_curve = AnimationCurve::new();
		anim_curve.insert_keyframe(Keyframe::new_linear(DVec2::new(5. / 30., 1.), None));

		// Moving frame 2 by 3 frames lands a hair after frame 5
		let moved_time = 2. / 30. + 3. / 30.;
		assert_ne!(moved_time, 5. / 30.);
		anim_curve.insert_keyframe(Keyframe::new_linear(DVec2::new(moved_time, 2.), None));

		assert_eq!(anim_curve.keyframes().len(), 1);
		assert_eq!(anim_curve.keyframes()[0].knot.y, 2.);
		assert_eq!(anim_curve.keyframe_index_at(5. / 30.), Some(0));
	}

	#[test]
	pub fn a_replacing_keyframe_keeps_the_replaced_time_so_keyframes_stay_apart() {
		let mut anim_curve = AnimationCurve::new();
		anim_curve.insert_keyframe(Keyframe::new_linear(DVec2::new(0., 1.), None));
		anim_curve.insert_keyframe(Keyframe::new_linear(DVec2::new(1.5e-6, 2.), None));

		// Within the tolerance of both, it replaces the first without moving it closer to the second
		anim_curve.insert_keyframe(Keyframe::new_linear(DVec2::new(0.75e-6, 3.), None));
		let times = anim_curve.keyframes().iter().map(|keyframe| keyframe.knot.x).collect::<Vec<_>>();
		assert_eq!(times, vec![0., 1.5e-6]);

		// Inserting them again, as loading a saved curve does, keeps them all
		let mut reloaded = AnimationCurve::new();
		for &keyframe in anim_curve.keyframes() {
			reloaded.insert_keyframe(keyframe);
		}
		assert_eq!(reloaded, anim_curve);
	}

	#[test]
	pub fn a_hold_keyframe_applies_from_its_time_despite_floating_point_error() {
		let mut anim_curve = AnimationCurve::new();
		anim_curve.insert_keyframe(Keyframe::new_hold(DVec2::new(0., 0.), None));

		// Moving frame 2 by 3 frames lands a hair after frame 5
		anim_curve.insert_keyframe(Keyframe::new_hold(DVec2::new(2. / 30. + 3. / 30., 1.), None));

		assert_eq!(anim_curve.evaluate(5. / 30.), 1.);
	}

	#[test]
	pub fn a_short_linear_segment_interpolates_all_along_it() {
		let mut anim_curve = AnimationCurve::new();
		anim_curve.insert_keyframe(Keyframe::new_linear(DVec2::new(0., 0.), None));
		anim_curve.insert_keyframe(Keyframe::new_linear(DVec2::new(1.5e-6, 10.), None));

		assert!((anim_curve.evaluate(0.75e-6) - 5.).abs() < 1e-9);
	}

	#[test]
	pub fn loading_keeps_keyframes_closer_together_than_editing_tolerates() {
		let keyframes = [Keyframe::new_linear(DVec2::new(0.5e-6, 2.), None), Keyframe::new_linear(DVec2::new(0., 1.), None)];
		let loaded: AnimationCurve = serde_json::from_value(serde_json::json!({ "keyframes": keyframes })).unwrap();

		let times = loaded.keyframes().iter().map(|keyframe| keyframe.knot.x).collect::<Vec<_>>();
		assert_eq!(times, vec![0., 0.5e-6]);
		assert_eq!(loaded.keyframe_index_at(0.5e-6), Some(1));
	}

	#[test]
	pub fn a_keyframe_updated_or_put_back_at_its_exact_time_keeps_a_neighbor_closer_than_editing_tolerates() {
		let keyframes = [Keyframe::new_linear(DVec2::new(0., 1.), None), Keyframe::new_linear(DVec2::new(0.5e-6, 2.), None)];
		let mut curve: AnimationCurve = serde_json::from_value(serde_json::json!({ "keyframes": keyframes })).unwrap();
		let knots = |curve: &AnimationCurve| curve.keyframes().iter().map(|keyframe| keyframe.knot).collect::<Vec<_>>();

		assert_eq!(curve.insert_keyframe_at_exact_time(Keyframe::new_linear(DVec2::new(0., 3.), None)), Some(0));
		assert_eq!(knots(&curve), vec![DVec2::new(0., 3.), DVec2::new(0.5e-6, 2.)]);

		let lifted = curve.remove_keyframe(0).unwrap();
		assert_eq!(curve.insert_keyframe_at_exact_time(lifted), Some(0));
		assert_eq!(knots(&curve), vec![DVec2::new(0., 3.), DVec2::new(0.5e-6, 2.)]);
	}

	#[test]
	pub fn negative_zero_loads_as_the_same_time_as_zero_keeping_the_last_keyframe_there() {
		let keyframes = [Keyframe::new_linear(DVec2::new(0., 1.), None), Keyframe::new_linear(DVec2::new(-0., 2.), None)];
		let loaded: AnimationCurve = serde_json::from_value(serde_json::json!({ "keyframes": keyframes })).unwrap();

		assert_eq!(loaded.keyframes().len(), 1);
		assert_eq!(loaded.keyframes()[0].knot.y, 2.);
	}

	#[test]
	pub fn a_short_linear_segment_far_along_in_time_interpolates_all_along_it() {
		let mut anim_curve = AnimationCurve::new();
		anim_curve.insert_keyframe(Keyframe::new_linear(DVec2::new(1e8, 0.), None));
		anim_curve.insert_keyframe(Keyframe::new_linear(DVec2::new(1e8 + 1e-4, 10.), None));

		assert!((anim_curve.evaluate(1e8 + 0.5e-4) - 5.).abs() < 0.01);
	}

	#[test]
	pub fn a_keyframe_at_a_time_that_is_not_finite_is_left_out() {
		let mut anim_curve = AnimationCurve::new();
		assert_eq!(anim_curve.insert_keyframe(Keyframe::new_linear(DVec2::new(f64::INFINITY, 1.), None)), None);
		assert!(anim_curve.keyframes().is_empty());
	}
}
