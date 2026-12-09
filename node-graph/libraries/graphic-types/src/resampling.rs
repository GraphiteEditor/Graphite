//! Effects that resample the content from elsewhere than nearby, like blurs along lines and arcs, measured in the effect space:
//! document lengths from the content's origin, along the document's axes.

use core_types::graphene_hash::CacheHash;
use dyn_any::DynAny;
use glam::{DAffine2, DMat2, DVec2};

/// How a radial blur smears the content about its center.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Radio)]
pub enum RadialBlurMethod {
	/// Smears along circles around the center, as if the content were spinning.
	#[default]
	Spin,
	/// Smears along lines through the center, as if the content were rushing closer.
	Zoom,
}

/// For PSD interop, the motion blur angle and distance matching PSD's whole-degree `angle` and `distance`, with the line rounded to whole pixels as PSD rounds it.
pub fn motion_blur_from_psd(angle: i32, distance: f64) -> (f64, f64) {
	let angle = (angle as f64).to_radians();
	let end = DVec2::new((distance * angle.cos() + 0.5).trunc(), (distance * angle.sin() + 0.5).trunc());
	(end.y.atan2(end.x).to_degrees(), end.length())
}

/// For PSD interop, the degrees a spin blur's arcs span for each unit of its amount.
pub const SPIN_DEGREES_PER_AMOUNT: f64 = 1.;

/// For PSD interop, the share of each point's distance from the center that a zoom blur's lines span (half toward the center and half away), for each unit of its amount.
pub const ZOOM_FRACTION_PER_AMOUNT: f64 = 0.005;

/// How many samples a radial blur averages for each pixel along its arcs or lines, enough to follow PSD's integral of them to within a level.
pub const RADIAL_SAMPLES_PER_PIXEL: f64 = 2.;

/// The most samples a radial blur averages at one pixel, enough for all but the longest arcs.
pub const MAX_RADIAL_SAMPLES: u32 = 512;

/// The largest amount a radial blur takes: a spin around the whole circle, or a zoom from a tenth of each point's distance from the center to almost twice it.
pub const MAX_RADIAL_BLUR_AMOUNT: f64 = 360.;

/// Whether a transform collapses the plane onto a line or a point, leaving nothing to act within.
pub fn collapses(transform: &DAffine2) -> bool {
	!transform.matrix2.determinant().is_normal()
}

/// The least and most a linear map stretches a length, its singular values.
pub fn stretches(linear_map: DMat2) -> (f64, f64) {
	let sum_of_squares = linear_map.x_axis.length_squared() + linear_map.y_axis.length_squared();
	let determinant = linear_map.determinant();
	let spread = (sum_of_squares * sum_of_squares - 4. * determinant * determinant).max(0.).sqrt();
	let most = ((sum_of_squares + spread) / 2.).sqrt();

	// The least is the area scale over the most, since subtracting nearly equal values could round it to zero
	let least = if most > 0. { determinant.abs() / most } else { 0. };
	(least, most)
}

/// A radial blur's arcs or lines, in its effect space, which later transforms carry along with the content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadialBlur {
	pub method: RadialBlurMethod,
	/// Places the unit circle in the effect space, measured from its origin (the content's), with the blur's center as its translation. A spin's arcs follow circles about that center in the circle's space.
	/// Its size changes nothing, so its linear part is scaled to an area of 1, and a zoom keeps only the center, since lines through a point stay so in any linear space.
	pub transform: DAffine2,
	/// The angle a spin's arcs span, in radians, or the share of each point's distance from the center that a zoom's lines span, each centered on the point.
	pub extent: f64,
	/// The inverse of the transform's linear part, carrying offsets from the center into the circle's space.
	to_circle: DMat2,
	/// The most the transform's linear part stretches a length, which bounds how much longer an arc is in the effect space than in the circle's.
	stretch: f64,
}

impl RadialBlur {
	/// The blur of `amount` (up to [`MAX_RADIAL_BLUR_AMOUNT`]) about the circle its `transform` places in the effect space, or a round one about its center where it collapses.
	pub fn new(method: RadialBlurMethod, amount: f64, transform: DAffine2) -> Self {
		let amount = amount.clamp(0., MAX_RADIAL_BLUR_AMOUNT);
		let extent = match method {
			RadialBlurMethod::Spin => (amount * SPIN_DEGREES_PER_AMOUNT).to_radians(),
			RadialBlurMethod::Zoom => amount * ZOOM_FRACTION_PER_AMOUNT,
		};

		let unit_area = transform.matrix2 * transform.matrix2.determinant().abs().sqrt().recip();
		let linear = match method {
			RadialBlurMethod::Spin if !collapses(&transform) && unit_area.is_finite() => unit_area,
			_ => DMat2::IDENTITY,
		};

		Self {
			method,
			transform: DAffine2::from_mat2_translation(linear, transform.translation),
			extent,
			to_circle: linear.inverse(),
			stretch: stretches(linear).1,
		}
	}

	/// The point the blur spins around or zooms toward, in the effect space.
	pub fn center(&self) -> DVec2 {
		self.transform.translation
	}

	/// The most the circle's space stretches a length into the effect space, which a spin's arcs are at most that much longer in.
	pub fn longest_stretch(&self) -> f64 {
		self.stretch
	}

	/// How far past the content the blur can paint, given the `corners` of the content's bounds in the effect space and how far what's `painted` reaches past them.
	/// A spin's arcs carry each point along a chord of its ellipse, and a zoom's lines carry it outward.
	pub fn reach_around(&self, corners: [DVec2; 4], painted: f64) -> f64 {
		// The farthest anything painted lies from the center in the circle's space, where the arcs are round
		let (shortest, longest) = stretches(self.transform.matrix2);
		let to_circle = |corner: DVec2| (self.to_circle * (corner - self.center())).length();
		let farthest = corners.map(to_circle).into_iter().fold(0., f64::max) + painted / shortest;

		let reach = match self.method {
			RadialBlurMethod::Spin => 2. * farthest * (self.extent.min(std::f64::consts::TAU) / 4.).sin(),
			RadialBlurMethod::Zoom => farthest * (self.extent / 2.) / (1. - self.extent / 2.),
		};
		reach * longest
	}

	/// How many samples the `point` (in the effect space) averages, spread along its arc or line by [`RADIAL_SAMPLES_PER_PIXEL`], given how many pixels each unit of the effect space spans.
	pub fn sample_count(&self, point: DVec2, pixels_per_length: f64) -> u32 {
		let length = (self.to_circle * (point - self.center())).length() * self.stretch * self.extent * pixels_per_length * RADIAL_SAMPLES_PER_PIXEL;
		if !length.is_finite() {
			return 1;
		}
		((length.ceil() + 1.) as u32).clamp(1, MAX_RADIAL_SAMPLES)
	}

	/// Sample `index` of the `count` the `point` averages, each in the middle of an equal share of its arc or line.
	pub fn sample(&self, point: DVec2, index: u32, count: u32) -> DVec2 {
		self.point_along(point, (index as f64 + 0.5) / count.max(1) as f64 - 0.5)
	}

	/// The point a share `along` the arc or line through the `point`, which centers on it, from -0.5 at one end to 0.5 at the other.
	pub fn point_along(&self, point: DVec2, along: f64) -> DVec2 {
		let offset = self.to_circle * (point - self.center());

		let moved = match self.method {
			RadialBlurMethod::Spin => DVec2::from_angle(self.extent * along).rotate(offset),
			RadialBlurMethod::Zoom => offset * (1. - self.extent * along),
		};
		self.center() + self.transform.matrix2 * moved
	}
}

/// The most samples a motion blur's box averages along its line at each pixel, past which its samples spread out evenly to cover it.
pub const MAX_MOTION_BLUR_SAMPLES: f64 = 1024.;

/// For PSD interop, a motion blur shears the image so its line runs along whichever axis it's closer to (the major axis), averages a box along that axis, and shears back.
/// Each shear interpolates across the minor axis with the Keys cubic, measured from the content's origin, which for an image is the corner PSD measures from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionBlurShear {
	/// Whether the line is closer to vertical, so the shears move columns of pixels across rows rather than rows across columns.
	pub vertical: bool,
	/// How far the line moves across the minor axis for each pixel along the major axis.
	pub slope: f64,
	/// How many pixels the line spans along the major axis.
	pub length: f64,
	/// The fraction of a pixel the shears move the column (or row) at the start of the major axis back by, so they're measured from the anchor.
	pub phase: f64,
	/// Which way along the major axis the box leans at odd lengths: 1 toward its far end, or -1 toward its near end.
	pub lean: f64,
}

impl MotionBlurShear {
	/// The shears of a line `distance` long (ignoring its sign) at `angle` (in degrees counterclockwise from the right), both in the effect space, given the map from its lengths into pixels, measured from `anchor` (in pixels).
	pub fn new(angle: f64, distance: f64, lengths_to_pixels: DMat2, anchor: DVec2) -> Option<Self> {
		let angle = angle.to_radians();
		let line = DVec2::new(angle.cos(), -angle.sin()) * distance.abs();
		let end = lengths_to_pixels * line;

		// For PSD interop, a diagonal runs along the effect space's x axis, and in the pixels, along whichever axis that one lies nearer, so opposite and turned lines agree
		let own_axis_vertical = nearer_y_axis(line).unwrap_or(false);
		let own_axis = if own_axis_vertical { DVec2::Y } else { DVec2::X };
		let vertical = nearer_y_axis(end).or_else(|| nearer_y_axis(lengths_to_pixels * own_axis)).unwrap_or(false);
		let (major, minor, anchor) = if vertical { (end.y, end.x, anchor.y) } else { (end.x, end.y, anchor.x) };
		if !(major.abs() >= 0.01 && major.is_finite() && minor.is_finite() && anchor.is_finite()) {
			return None;
		}

		// A line shorter than a pixel slants in only as it lengthens, as PSD's whole-pixel line stays straight along an axis until it reaches across
		let slope = minor / major * major.abs().min(1.);

		// The box leans toward the end of the line farther along the effect space's axis nearest it, so it leans alike however the pixels lie in that space
		let along_own_axis = if own_axis_vertical { line.y } else { line.x };
		let lean = if (major > 0.) == (along_own_axis > 0.) { 1. } else { -1. };

		Some(Self {
			vertical,
			slope,
			length: major.abs(),
			phase: (slope * anchor).rem_euclid(1.),
			lean,
		})
	}

	/// How far the shear moves the column (or row) centered at `center` along the major axis, as whole pixels and the fraction left over.
	pub fn shift(&self, center: f64) -> (i64, f64) {
		let shift = self.slope * center - self.phase;
		let whole = shift.floor();
		(whole as i64, shift - whole)
	}

	/// The span of the box along the major axis around each pixel: one pixel longer than the line, and for PSD interop, half a pixel toward the end of the axis it leans to at odd lengths.
	pub fn box_span(&self) -> [f64; 2] {
		let center = self.lean * (0.5 - (0.5 - (self.length / 2.).fract()).abs());
		let half = (self.length + 1.) / 2.;
		[center - half, center + half]
	}

	/// How many pixels apart the box's samples are, so it takes no more than [`MAX_MOTION_BLUR_SAMPLES`].
	pub fn stride(&self) -> f64 {
		((self.length + 2.) / MAX_MOTION_BLUR_SAMPLES).ceil().max(1.)
	}
}

/// Whether `vector` lies nearer the y axis than the x axis, or `None` along a diagonal, to within rounding.
fn nearer_y_axis(vector: DVec2) -> Option<bool> {
	let (x, y) = (vector.x.abs(), vector.y.abs());
	((x - y).abs() > x.max(y) * 1e-9).then_some(y > x)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn motion_blurs_run_along_the_axis_nearest_their_line_and_lean_alike_either_way() {
		// A line 10 long at 30 degrees runs along x, rising 0.577 across y for each pixel, and the opposite angle shears the same way
		let shear = MotionBlurShear::new(30., 10., DMat2::IDENTITY, DVec2::ZERO).unwrap();
		assert!(!shear.vertical && (shear.slope + 30_f64.to_radians().tan()).abs() < 1e-9);
		assert!((MotionBlurShear::new(210., 10., DMat2::IDENTITY, DVec2::ZERO).unwrap().slope - shear.slope).abs() < 1e-12);

		// Steeper than a diagonal, it runs along y, and a negative distance smears like a positive one
		let steep = MotionBlurShear::new(80., -10., DMat2::IDENTITY, DVec2::ZERO).unwrap();
		assert!(steep.vertical);

		// The box spans a pixel more than the line, centered at even lengths and leaning half a pixel at odd ones
		let even = MotionBlurShear::new(0., 4., DMat2::IDENTITY, DVec2::ZERO).unwrap();
		assert_eq!(even.box_span(), [-2.5, 2.5]);
		let odd = MotionBlurShear::new(0., 3., DMat2::IDENTITY, DVec2::ZERO).unwrap();
		assert_eq!(odd.box_span(), [-1.5, 2.5]);

		// No line changes nothing
		assert!(MotionBlurShear::new(0., 0., DMat2::IDENTITY, DVec2::ZERO).is_none());
	}

	#[test]
	fn radial_blurs_reach_farther_from_content_lying_farther_from_their_center() {
		let square = |center: DVec2| [DVec2::new(-1., -1.), DVec2::new(1., -1.), DVec2::new(-1., 1.), DVec2::new(1., 1.)].map(|corner| center + corner);
		let spin = RadialBlur::new(RadialBlurMethod::Spin, 90., DAffine2::IDENTITY);
		let near = spin.reach_around(square(DVec2::new(10., 0.)), 0.);
		let far = spin.reach_around(square(DVec2::new(100., 0.)), 0.);
		assert!(far > 9. * near && near > 0., "{near} then {far}");

		// A quarter turn carries a point 100 away along a chord of length 100√2 at most, half of it each way
		let reach = spin.reach_around([DVec2::new(100., 0.); 4], 0.);
		assert!((reach - 2. * 100. * (std::f64::consts::FRAC_PI_8).sin()).abs() < 1e-9, "{reach}");

		// A zoom of 10 spans a twentieth of each distance, half of it outward
		let zoom = RadialBlur::new(RadialBlurMethod::Zoom, 10., DAffine2::IDENTITY);
		assert!((zoom.reach_around([DVec2::new(100., 0.); 4], 0.) - 100. * 0.025 / 0.975).abs() < 1e-9);
	}
}
