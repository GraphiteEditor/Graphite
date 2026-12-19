//! The rulers along the top and left of the viewport. Each measures whichever of the document's axes lies closest to running along it, so they swap axes as the view tilts.

use super::utility_types::misc::PTZ;
use glam::DVec2;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

/// How many divisions the numbered interval of a ruler is split into by its minor marks.
const MINOR_DIVISIONS: u32 = 5;

/// How far tilting may stretch apart a ruler's marks before each minor division stops being split in two by the smallest marks.
const STRETCH_BEFORE_COARSER_MARKS: f64 = 1.3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ruler {
	Top,
	Left,
}

/// The part of the rulers a press lands on.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RulerPart {
	Top,
	Left,
	/// The square where the rulers meet, which their zero coordinate is dragged out of.
	Corner,
}

/// One of the document's axes as a ruler measures it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeasuredAxis {
	/// The unit vector along the axis in document space, which is `DVec2::X` or `DVec2::Y`.
	pub axis: DVec2,
	/// 1 if the ruler's numbers count up along `on_screen`, or -1 if they count down.
	pub sign: f64,
	/// The unit direction the ruler's numbers advance along on screen, which lies within 45° of running along the ruler.
	pub on_screen: DVec2,
}

impl Ruler {
	/// The document axis this ruler measures in a view tilted and flipped as `ptz` is.
	///
	/// Exactly at a 45° tilt, which tilting with Shift held lands on, the top ruler measures the document's Y axis.
	pub fn measured_axis(self, ptz: &PTZ) -> MeasuredAxis {
		// A flipped view lies along the same lines as the unflipped view tilted the other way, but with document X running backwards
		let angle = if ptz.flip { -ptz.tilt() } else { ptz.tilt() };
		let x_sign = if ptz.flip { -1. } else { 1. };
		let quarter_turns = ((angle.rem_euclid(TAU) + FRAC_PI_4) / FRAC_PI_2).floor() as i64 % 4;

		let (sin, cos) = angle.sin_cos();
		let axis = |axis: DVec2, sign: f64, on_screen: DVec2| MeasuredAxis { axis, sign, on_screen };
		let positive_x = axis(DVec2::X, x_sign, DVec2::new(cos, sin));
		let positive_y = axis(DVec2::Y, 1., DVec2::new(-sin, cos));
		let negative_x = axis(DVec2::X, -x_sign, DVec2::new(-cos, -sin));
		let negative_y = axis(DVec2::Y, -1., DVec2::new(sin, -cos));

		let [top, left] = match quarter_turns {
			0 => [positive_x, positive_y],
			1 => [negative_y, positive_x],
			2 => [negative_x, negative_y],
			_ => [positive_y, negative_x],
		};
		match self {
			Self::Top => top,
			Self::Left => left,
		}
	}

	/// The unit direction the ruler runs along on screen.
	fn direction(self) -> DVec2 {
		match self {
			Self::Top => DVec2::X,
			Self::Left => DVec2::Y,
		}
	}

	/// How many of the smallest marks each minor division of the numbered interval is split into, which drops to one once tilting stretches the marks apart.
	pub fn micro_divisions(self, ptz: &PTZ) -> u32 {
		let along_ruler = self.measured_axis(ptz).on_screen.dot(self.direction()).abs();
		let stretch = 1. / along_ruler.max(1e-10);
		if stretch > STRETCH_BEFORE_COARSER_MARKS { 1 } else { 2 }
	}

	/// The distance in document units between neighboring marks of the ruler, when `interval` separates its numbered marks.
	pub fn mark_spacing(self, ptz: &PTZ, interval: f64) -> f64 {
		interval / (MINOR_DIVISIONS * self.micro_divisions(ptz)) as f64
	}
}

/// How many units apart the rulers number their major marks, at a zoom of `ruler_scale` viewport pixels per unit.
pub fn ruler_interval(ruler_scale: f64) -> f64 {
	let log = ruler_scale.log2();
	let interval = if log < 0. { 100. * 2_f64.powf(-log.ceil()) } else { 100. / 2_f64.powf(log.ceil()) };

	// When the interval becomes too small, force it to be a whole number, then to powers of 10.
	// The progression of intervals is:
	// ..., 100, 50, 25, 12.5, 6 (6.25), 4 (3.125), 2 (1.5625), 1, 0.1, 0.01, ...
	if interval < 1. {
		10_f64.powf(interval.log10().ceil())
	} else if interval < 12.5 {
		// Round to nearest even number
		2. * (interval / 2.).round()
	} else {
		interval
	}
}

/// One ruler as the frontend draws it.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FrontendRuler {
	/// The unit direction on screen that its numbers advance along.
	#[serde(rename = "measuredDirection")]
	pub measured_direction: (f64, f64),
	/// 1 if its numbers count up along that direction, or -1 if they count down.
	pub sign: f64,
	/// The unit direction on screen of the document axis it doesn't measure, which its marks run along.
	#[serde(rename = "crossDirection")]
	pub cross_direction: (f64, f64),
	/// How many of the smallest marks each of the five minor divisions of a numbered interval is split into.
	#[serde(rename = "microDivisions")]
	pub micro_divisions: u32,
	/// Whether the zero coordinate of the rulers is offset from the document's origin along the axis it measures.
	#[serde(rename = "originMoved")]
	pub origin_moved: bool,
	/// The guides whose position it measures, which it marks where they cross it.
	pub guides: Vec<FrontendRulerGuide>,
}

/// A guide as a ruler marks it.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FrontendRulerGuide {
	/// A point it passes through, in viewport pixels.
	pub point: (f64, f64),
	/// The color its line is drawn in just now, as CSS hex, which is brighter while it's hovered or dragged.
	pub color: String,
}

impl FrontendRuler {
	/// The ruler as it lies in a view tilted and flipped as `ptz` is, with the guides it marks.
	pub fn new(ruler: Ruler, ptz: &PTZ, origin_moved: bool, guides: Vec<FrontendRulerGuide>) -> Self {
		let measured = ruler.measured_axis(ptz);
		let other_ruler = match ruler {
			Ruler::Top => Ruler::Left,
			Ruler::Left => Ruler::Top,
		};

		Self {
			measured_direction: measured.on_screen.into(),
			sign: measured.sign,
			cross_direction: other_ruler.measured_axis(ptz).on_screen.into(),
			micro_divisions: ruler.micro_divisions(ptz),
			origin_moved,
			guides,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn ptz(tilt_degrees: f64, flip: bool) -> PTZ {
		let mut ptz = PTZ::default();
		ptz.set_tilt(tilt_degrees.to_radians());
		ptz.flip = flip;
		ptz
	}

	#[test]
	fn each_ruler_measures_the_document_axis_lying_closest_along_it() {
		let cases = [
			// Untilted, the top ruler measures X
			(0., false, [DVec2::X, DVec2::Y]),
			(30., false, [DVec2::X, DVec2::Y]),
			// From exactly 45°, which tilting with Shift held lands on, the top ruler measures Y
			(45., false, [DVec2::Y, DVec2::X]),
			(60., false, [DVec2::Y, DVec2::X]),
			(90., false, [DVec2::Y, DVec2::X]),
			(180., false, [DVec2::X, DVec2::Y]),
			(-90., false, [DVec2::Y, DVec2::X]),
			(270., false, [DVec2::Y, DVec2::X]),
			// Flipping mirrors the view, which leaves which axis is closest to running along each ruler as it was
			(0., true, [DVec2::X, DVec2::Y]),
			(60., true, [DVec2::Y, DVec2::X]),
		];
		for (tilt, flip, [top, left]) in cases {
			let ptz = ptz(tilt, flip);
			assert_eq!(Ruler::Top.measured_axis(&ptz).axis, top, "top ruler at {tilt}° (flipped: {flip})");
			assert_eq!(Ruler::Left.measured_axis(&ptz).axis, left, "left ruler at {tilt}° (flipped: {flip})");
		}
	}

	#[test]
	fn the_smallest_marks_are_left_out_once_tilting_stretches_the_marks_apart() {
		assert_eq!(Ruler::Top.mark_spacing(&ptz(0., false), 100.), 10.);
		assert_eq!(Ruler::Top.mark_spacing(&ptz(20., false), 100.), 10.);
		assert_eq!(Ruler::Top.mark_spacing(&ptz(40., false), 100.), 20.);
	}
}
