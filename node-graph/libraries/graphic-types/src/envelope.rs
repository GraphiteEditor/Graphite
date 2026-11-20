//! An envelope: a bicubic Bezier patch over a box, bent into one of the preset styles, which carries each point of the box's unit square to where it lands.
//! It's geometry alone, so warping the pixels of a graphic and warping vector geometry can share it.

use core_types::graphene_hash::CacheHash;
use dyn_any::DynAny;
use glam::{DAffine2, DVec2, Vec2Swizzles};

/// The preset shape an envelope bends its box into.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Dropdown)]
pub enum EnvelopeStyle {
	/// Bends the content into a band of concentric arcs, like a rainbow, its bottom edge spanning its width.
	#[default]
	Arc,
	/// Bulges the bottom edge down into an arc, keeping the top edge straight.
	ArcLower,
	/// Bulges the top edge up into an arc, keeping the bottom edge straight.
	ArcUpper,
	/// Bends the content up into an arch, its top and bottom edges following the same arc.
	Arch,
	/// Bulges the top edge up and the bottom edge down into arcs.
	Bulge,
	/// Bends the bottom edge down into an arc, fanning out from the straight top edge like a seashell.
	ShellLower,
	/// Bends the top edge up into an arc, fanning out from the straight bottom edge like a seashell.
	ShellUpper,
	/// Waves the content like a flag, its top and bottom edges rising and falling together.
	Flag,
	/// Waves the content's middle up and down between its straight edges.
	Wave,
	/// Swells the content's left side and pinches its right, like a fish.
	Fish,
	/// Lowers the content's left side along a smooth curve, so it rises toward its right.
	Rise,
	/// Magnifies the content's middle as if seen through a wide lens.
	Fisheye,
	/// Puffs the content's edges out, like a pillow.
	Inflate,
	/// Squeezes the content's sides in and stretches its top and bottom out.
	Squeeze,
	/// Twists the content's middle around, clockwise for a positive bend.
	Twist,
}

/// For PSD interop, a style's bend and distortions: what bends the box, from which the [`EnvelopeMesh`] follows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Envelope {
	pub style: EnvelopeStyle,
	/// How strongly the style bends the box, from -1 to 1, the other way when negative.
	pub bend: f64,
	/// How much taller the right side grows than the left (the left than the right when negative), as if turned away in perspective, from -1 to 1.
	pub horizontal_distortion: f64,
	/// How much wider the bottom grows than the top (the top than the bottom when negative), as if tipped away in perspective, from -1 to 1.
	pub vertical_distortion: f64,
	/// Whether the style is built mirrored across the diagonal, bending the left and right edges instead of the top and bottom.
	pub vertical: bool,
}

impl Envelope {
	/// For PSD interop, the control points that bend a box `size` across, as fractions of that size.
	/// The arcs are true circles in the box's own units, so the mesh depends on its aspect ratio. A box without area is left as it is.
	pub fn mesh(&self, size: DVec2) -> EnvelopeMesh {
		use EnvelopeStyle::*;
		if !(size.cmpgt(DVec2::ZERO).all() && size.is_finite()) {
			return EnvelopeMesh::identity();
		}

		let bend = self.bend.clamp(-1., 1.);
		let (horizontal, vertical) = (self.horizontal_distortion.clamp(-1., 1.), self.vertical_distortion.clamp(-1., 1.));

		// Some styles take their distortions in closed form
		match self.style {
			Inflate => return EnvelopeMesh(centered_mesh(DVec2::splat(bend), horizontal, vertical)),
			Squeeze if self.vertical => return EnvelopeMesh(centered_mesh(DVec2::new(bend, -bend), horizontal, vertical)),
			Squeeze => return EnvelopeMesh(centered_mesh(DVec2::new(-bend, bend), horizontal, vertical)),
			// Built vertically, a wave moves its columns' inner points across, each by its row's width
			Wave if self.vertical => {
				let mut mesh = centered_mesh(DVec2::ZERO, horizontal, vertical);
				for (row, wave) in [(1, 1.), (2, -1.)] {
					for column in [1, 2] {
						mesh[row][column].x += 4. / 3. * bend * wave * (1. + vertical * lattice_position(row));
					}
				}
				return EnvelopeMesh(mesh);
			}
			_ => {}
		}

		// A vertical envelope is the style built on the box with its axes swapped, then swapped back, except that a twist keeps its turn
		let preset = match self.vertical && self.style != Twist {
			true => transposed(preset_mesh(self.style, bend, size.yx())),
			false => preset_mesh(self.style, bend, size),
		};

		// The distortions taper the rows, then the columns, in the box's own axes
		let ruled = matches!(self.style, Arc | ArcLower | ArcUpper | Arch | Bulge | Flag | Wave | Fish | Rise);
		let rows_tapered = tapered_rows(preset, vertical, ruled && !self.vertical);
		EnvelopeMesh(transposed(tapered_rows(transposed(rows_tapered), horizontal, ruled && self.vertical)))
	}
}

/// A bicubic Bezier patch as its 4x4 control points, in rows down its v direction, each row across its u direction.
/// Past the unit square, the patch continues each side along its tangent there, so it covers the whole plane smoothly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvelopeMesh(pub [[DVec2; 4]; 4]);

impl EnvelopeMesh {
	/// The evenly spaced mesh leaving every point of the unit square where it is.
	pub fn identity() -> Self {
		Self(std::array::from_fn(|row| std::array::from_fn(|column| DVec2::new(column as f64, row as f64) / 3.)))
	}

	/// Where the patch carries the point `uv`.
	pub fn point(&self, uv: DVec2) -> DVec2 {
		self.point_and_tangents(uv)[0]
	}

	/// Where the patch carries the point `uv`, and how fast that moves along u and along v there. O(1).
	pub fn point_and_tangents(&self, uv: DVec2) -> [DVec2; 3] {
		let (across, across_slopes) = extended_bases(uv.x);
		let (down, down_slopes) = extended_bases(uv.y);

		let mut result = [DVec2::ZERO; 3];
		for (row, points) in self.0.iter().enumerate() {
			for (column, &point) in points.iter().enumerate() {
				result[0] += point * (down[row] * across[column]);
				result[1] += point * (down[row] * across_slopes[column]);
				result[2] += point * (down_slopes[row] * across[column]);
			}
		}
		result
	}

	/// The control points of the patch over the rectangle from `start` to `end` in (u, v), which restricts the patch to it when inside the unit square.
	/// The rectangle must lie within one of the nine regions the unit square's sides divide the plane into, past which the patch is a different polynomial.
	pub fn over(&self, start: DVec2, end: DVec2) -> Self {
		let (across, down) = (bezier_bases_over(start.x, end.x), bezier_bases_over(start.y, end.y));
		Self(std::array::from_fn(|row| {
			std::array::from_fn(|column| {
				let mut point = DVec2::ZERO;
				for (mesh_row, points) in self.0.iter().enumerate() {
					for (mesh_column, &mesh_point) in points.iter().enumerate() {
						point += mesh_point * (down[mesh_row][row] * across[mesh_column][column]);
					}
				}
				point
			})
		}))
	}

	/// The mesh with each control point carried through `transform`, which carries the patch along since Bezier patches keep their shape under affine maps.
	pub fn transformed(&self, transform: DAffine2) -> Self {
		Self(self.0.map(|row| row.map(|point| transform.transform_point2(point))))
	}

	/// The bounding box of the control points, which holds the whole patch over the unit square.
	pub fn hull_bounds(&self) -> [DVec2; 2] {
		let points = self.0.iter().flatten();
		[
			points.clone().fold(DVec2::INFINITY, |min, &point| min.min(point)),
			points.fold(DVec2::NEG_INFINITY, |max, &point| max.max(point)),
		]
	}

	/// The longest the patch's u and v tangents can be over the unit square, which bounds how far a step along each moves.
	pub fn tangent_bounds(&self) -> DVec2 {
		let mut longest = DVec2::ZERO;
		for row in 0..4 {
			for step in 0..3 {
				longest.x = longest.x.max((self.0[row][step + 1] - self.0[row][step]).length());
				longest.y = longest.y.max((self.0[step + 1][row] - self.0[step][row]).length());
			}
		}
		longest * 3.
	}
}

/// The four cubic Bernstein polynomials at `t` and their slopes, continuing past 0 and 1 along their tangents there.
fn extended_bases(t: f64) -> ([f64; 4], [f64; 4]) {
	if t < 0. {
		return ([1. - 3. * t, 3. * t, 0., 0.], [-3., 3., 0., 0.]);
	}
	if t > 1. {
		let past = t - 1.;
		return ([0., 0., -3. * past, 1. + 3. * past], [0., 0., -3., 3.]);
	}

	let rest = 1. - t;
	(
		[rest * rest * rest, 3. * t * rest * rest, 3. * t * t * rest, t * t * t],
		[-3. * rest * rest, 3. * rest * rest - 6. * t * rest, 6. * t * rest - 3. * t * t, 3. * t * t],
	)
}

/// Each of the four extended Bernstein polynomials (see [`extended_bases`]) over the interval from `start` to `end` as the coefficients of the Bernstein polynomials of that interval.
/// Within one of the intervals that 0 and 1 divide the line into, each is a cubic, which its values and slopes at the interval's ends determine.
fn bezier_bases_over(start: f64, end: f64) -> [[f64; 4]; 4] {
	let ((start_values, start_slopes), (end_values, end_slopes)) = (extended_bases(start), extended_bases(end));
	let third = (end - start) / 3.;
	std::array::from_fn(|basis| {
		[
			start_values[basis],
			start_values[basis] + third * start_slopes[basis],
			end_values[basis] - third * end_slopes[basis],
			end_values[basis],
		]
	})
}

/// The four control points, in the units of `width`, of a circular arc with its chord from (0, `y`) to (`width`, `y`), turning through `half_angle` (in radians) each side of its middle,
/// bulging up toward -y when `up`, and grown out from its center by `radius_offset`. Each end handle is 4/3 tan(half angle / 2) of the radius long, so the curve's middle lies on the circle.
fn arc_row(width: f64, y: f64, half_angle: f64, up: bool, radius_offset: f64) -> [DVec2; 4] {
	// Measured from the chord's ends, without the radius itself, which grows without bound as the arc flattens
	let away_from_center = if up { -1. } else { 1. };
	let (sin, cos) = half_angle.sin_cos();
	let handle = width / (3. * (half_angle / 2.).cos().powi(2)) + radius_offset * 4. / 3. * (half_angle / 2.).tan();

	let start = DVec2::new(0., y) + DVec2::new(-sin, away_from_center * cos) * radius_offset;
	let end = DVec2::new(width, y) + DVec2::new(sin, away_from_center * cos) * radius_offset;
	[
		start,
		start + DVec2::new(cos, away_from_center * sin) * handle,
		end - DVec2::new(cos, -away_from_center * sin) * handle,
		end,
	]
}

/// A row of control points in the units of a box `size` across, as fractions of that size.
fn normalized(row: [DVec2; 4], size: DVec2) -> [DVec2; 4] {
	row.map(|point| point / size)
}

/// The rows from `top` to `bottom`, each control point a straight line between them.
fn rows_between(top: [DVec2; 4], bottom: [DVec2; 4]) -> [[DVec2; 4]; 4] {
	std::array::from_fn(|row| std::array::from_fn(|column| top[column].lerp(bottom[column], row as f64 / 3.)))
}

/// The mesh mirrored top to bottom.
fn flipped_vertically(mesh: [[DVec2; 4]; 4]) -> [[DVec2; 4]; 4] {
	std::array::from_fn(|row| mesh[3 - row].map(|point| DVec2::new(point.x, 1. - point.y)))
}

/// For PSD interop, the concentric arcs of an Arc of `bend` on a box `size` across: about a center below for a positive bend, the bottom row's chord spanning the width and each row above a third of the height farther out.
fn arc_mesh(bend: f64, size: DVec2) -> [[DVec2; 4]; 4] {
	if bend < 0. {
		return flipped_vertically(arc_mesh(-bend, size));
	}
	let half_angle = bend * std::f64::consts::FRAC_PI_2;
	std::array::from_fn(|row| normalized(arc_row(size.x, size.y, half_angle, true, size.y * (3 - row) as f64 / 3.), size))
}

/// For PSD interop, the top or bottom edge bent into an arc through its ends by `bend`, bulging out of the box for a positive bend.
fn edge_arc(bend: f64, size: DVec2, top: bool) -> [DVec2; 4] {
	let half_angle = bend.abs() * std::f64::consts::FRAC_PI_2;
	let up = if top { bend > 0. } else { bend < 0. };
	normalized(arc_row(size.x, if top { 0. } else { size.y }, half_angle, up, 0.), size)
}

/// For PSD interop, the control points of a style's `bend` (from -1 to 1) on a box `size` across, as fractions of that size.
fn preset_mesh(style: EnvelopeStyle, bend: f64, size: DVec2) -> [[DVec2; 4]; 4] {
	let mut mesh = EnvelopeMesh::identity().0;
	let [identity_top, .., identity_bottom] = mesh;

	// Moves a control point by a fraction of the box
	let mut nudge = |row: usize, column: usize, by: DVec2| mesh[row][column] += by;

	match style {
		EnvelopeStyle::Arc => arc_mesh(bend, size),
		EnvelopeStyle::ArcLower => rows_between(identity_top, edge_arc(bend, size, false)),
		EnvelopeStyle::ArcUpper => rows_between(edge_arc(bend, size, true), identity_bottom),
		EnvelopeStyle::Arch => {
			let top = edge_arc(bend, size, true);
			std::array::from_fn(|row| top.map(|point| point + DVec2::new(0., row as f64 / 3.)))
		}
		EnvelopeStyle::Bulge => rows_between(edge_arc(bend, size, true), edge_arc(bend, size, false)),
		// A shell takes the outer arc and its side points from the arc bent the other way, keeping the rest
		EnvelopeStyle::ShellLower => {
			let arc = arc_mesh(-bend, size);
			mesh[3] = arc[3];
			mesh[2][0] = arc[2][0];
			mesh[2][3] = arc[2][3];
			mesh
		}
		EnvelopeStyle::ShellUpper => {
			let arc = arc_mesh(bend, size);
			mesh[0] = arc[0];
			mesh[1][0] = arc[1][0];
			mesh[1][3] = arc[1][3];
			mesh
		}
		EnvelopeStyle::Flag => {
			for row in 0..4 {
				nudge(row, 1, DVec2::new(0., 2. * bend));
				nudge(row, 2, DVec2::new(0., -2. * bend));
			}
			mesh
		}
		EnvelopeStyle::Wave => {
			for row in [1, 2] {
				nudge(row, 1, DVec2::new(0., 4. / 3. * bend));
				nudge(row, 2, DVec2::new(0., -4. / 3. * bend));
			}
			mesh
		}
		EnvelopeStyle::Fish => {
			for row in 0..4 {
				let shift = 2. * bend * (2. * row as f64 / 3. - 1.);
				nudge(row, 1, DVec2::new(0., shift));
				nudge(row, 2, DVec2::new(0., -shift));
			}
			mesh
		}
		EnvelopeStyle::Rise => {
			for row in 0..4 {
				nudge(row, 0, DVec2::new(0., 2. * bend));
				nudge(row, 1, DVec2::new(0., 2. * bend));
			}
			mesh
		}
		// The inner points move out from the middle
		EnvelopeStyle::Fisheye => {
			for (row, column) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
				let outward = DVec2::new(if column == 1 { -1. } else { 1. }, if row == 1 { -1. } else { 1. });
				nudge(row, column, outward * 2. * bend / 3.);
			}
			mesh
		}
		// The sides' middle points move out by a third of the bend (in for a squeeze's left and right)
		EnvelopeStyle::Inflate => centered_mesh(DVec2::splat(bend), 0., 0.),
		EnvelopeStyle::Squeeze => centered_mesh(DVec2::new(-bend, bend), 0., 0.),
		// Each inner point moves the bend's size of the box toward the next inner point around, clockwise for a positive bend
		EnvelopeStyle::Twist => {
			let amount = bend.abs();
			let moves = match bend >= 0. {
				true => [(1, 1, DVec2::X), (1, 2, DVec2::Y), (2, 2, -DVec2::X), (2, 1, -DVec2::Y)],
				false => [(1, 1, DVec2::Y), (2, 1, DVec2::X), (2, 2, -DVec2::Y), (1, 2, -DVec2::X)],
			};
			for (row, column, direction) in moves {
				nudge(row, column, direction * amount);
			}
			mesh
		}
	}
}

/// Where the control points of row or column `index` lie in the evenly spaced mesh, from -1 at the first to 1 at the last.
fn lattice_position(index: usize) -> f64 {
	2. * index as f64 / 3. - 1.
}

/// The mesh with its rows and columns swapped, and each point's coordinates too.
fn transposed(mesh: [[DVec2; 4]; 4]) -> [[DVec2; 4]; 4] {
	std::array::from_fn(|row| std::array::from_fn(|column| mesh[column][row].yx()))
}

/// For PSD interop, the mesh with each row scaled about the middle of its end points by `1 + distortion` times its [`lattice_position`], so the top shrinks and the bottom grows for a positive distortion.
/// A `ruled` style scales only its outer rows, each inner point moving as its column's end points do, in proportion to how near it lies to each.
fn tapered_rows(mesh: [[DVec2; 4]; 4], distortion: f64, ruled: bool) -> [[DVec2; 4]; 4] {
	let scaled = |row: usize| {
		let middle = (mesh[row][0] + mesh[row][3]) / 2.;
		mesh[row].map(|point| middle + (point - middle) * (1. + distortion * lattice_position(row)))
	};
	if !ruled {
		return std::array::from_fn(scaled);
	}

	let (top, bottom) = (scaled(0), scaled(3));
	std::array::from_fn(|row| {
		let toward_bottom = row as f64 / 3.;
		std::array::from_fn(|column| mesh[row][column] + (top[column] - mesh[0][column]) * (1. - toward_bottom) + (bottom[column] - mesh[3][column]) * toward_bottom)
	})
}

/// For PSD interop, the mesh of an inflate or squeeze with `bends` across and down, in closed form with its `horizontal` and `vertical` distortions (each from -1 to 1).
/// Each point lies out from the middle of the box by its column's share of its row's width and its row's share of its column's height, which the bends widen at the middle rows and columns.
fn centered_mesh(bends: DVec2, horizontal: f64, vertical: f64) -> [[DVec2; 4]; 4] {
	let side = |index: usize| if index < 2 { -1. } else { 1. };
	let middle = |index: usize| if index == 1 || index == 2 { 1. } else { 0. };

	std::array::from_fn(|row| {
		std::array::from_fn(|column| {
			let width = 1. + (1. + horizontal * side(column)) * (vertical * lattice_position(row) + 2. * bends.x / 3. * middle(row));
			let height = 1. + horizontal * lattice_position(column) + 2. * bends.y / 3. * middle(column) * (1. + vertical * side(row));
			DVec2::splat(0.5) + DVec2::new(lattice_position(column) * width, lattice_position(row) * height) / 2.
		})
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	fn every_style() -> impl Iterator<Item = EnvelopeStyle> {
		use EnvelopeStyle::*;
		[Arc, ArcLower, ArcUpper, Arch, Bulge, ShellLower, ShellUpper, Flag, Wave, Fish, Rise, Fisheye, Inflate, Squeeze, Twist].into_iter()
	}

	fn envelope(style: EnvelopeStyle, bend: f64) -> Envelope {
		Envelope {
			style,
			bend,
			horizontal_distortion: 0.,
			vertical_distortion: 0.,
			vertical: false,
		}
	}

	#[test]
	fn envelopes_without_bend_or_distortion_change_nothing() {
		for style in every_style() {
			for vertical in [false, true] {
				let mesh = Envelope { vertical, ..envelope(style, 0.) }.mesh(DVec2::new(300., 120.));
				for (row, points) in mesh.0.iter().enumerate() {
					for (column, point) in points.iter().enumerate() {
						let expected = DVec2::new(column as f64, row as f64) / 3.;
						assert!((*point - expected).length() < 1e-12, "{style:?} moves control point ({column}, {row}) to {point}");
					}
				}
			}
		}

		// Nor does a box without area, however far bent
		for size in [DVec2::new(0., 100.), DVec2::new(100., -5.), DVec2::new(f64::INFINITY, 100.)] {
			assert_eq!(envelope(EnvelopeStyle::Arc, 0.5).mesh(size), EnvelopeMesh::identity(), "{size}");
		}
	}

	#[test]
	fn arcs_bend_into_concentric_circles() {
		// For PSD interop, an Arc of 50% on a box 200 by 100 turns its rows through 45 degrees each side about a center below, the bottom row spanning the width
		let size = DVec2::new(200., 100.);
		let mesh = envelope(EnvelopeStyle::Arc, 0.5).mesh(size);
		let at = |u: f64, v: f64| mesh.point(DVec2::new(u, v)) * size;

		assert!((at(0., 1.) - DVec2::new(0., 100.)).length() < 1e-9);
		assert!((at(0., 0.) - DVec2::new(-100. * 0.5_f64.sqrt(), 100. - 100. * 0.5_f64.sqrt())).length() < 1e-9);
		let center = DVec2::new(100., 200.);
		let inner_radius = 100. * 2_f64.sqrt();
		assert!((at(0.5, 1.) - DVec2::new(100., 200. - inner_radius)).length() < 1e-9, "{}", at(0.5, 1.));
		assert!((at(0.5, 0.) - DVec2::new(100., 200. - inner_radius - 100.)).length() < 1e-9);

		// Between the ends and the middle, the cubics stray from their circles by under a thousandth of the radius
		for t in [0.1, 0.25, 0.4, 0.7] {
			let distance = (at(t, 1.) - center).length();
			assert!((distance - inner_radius).abs() < 1e-3 * inner_radius, "{t} lies {distance} from the center");
		}

		// Bent the other way, the arc mirrors top to bottom
		let flipped = envelope(EnvelopeStyle::Arc, -0.5).mesh(size);
		let mirrored = flipped.point(DVec2::new(0.3, 0.)) * size;
		assert!((mirrored - DVec2::new(at(0.3, 1.).x, 100. - at(0.3, 1.).y)).length() < 1e-9);
	}

	#[test]
	fn meshes_carry_points_where_psd_interop_measures_them() {
		use EnvelopeStyle::*;

		// For PSD interop, points measured on warped boxes: each case's style, bend, distortions, orientation, and size, then points (u, v) and where they land from the box's corner
		let cases = [
			(
				Arc,
				46.,
				-46.,
				63.,
				false,
				(137., 291.),
				[((0.125, 0.875), (-18.2693, 273.7009)), ((0.5, 0.5), (68.5, 142.5221)), ((0.875, 0.25), (147.3426, 129.4578))],
			),
			(
				ArcLower,
				-10.,
				40.,
				-17.,
				false,
				(137., 291.),
				[((0.125, 0.875), (21.154, 220.248)), ((0.5, 0.5), (68.5, 143.2627)), ((0.875, 0.25), (125.9035, 50.4845))],
			),
			(
				ArcUpper,
				72.,
				83.,
				-82.,
				false,
				(137., 291.),
				[((0.125, 0.875), (21.7839, 179.6745)), ((0.5, 0.5), (68.5, 105.941)), ((0.875, 0.25), (164.3882, -0.2931))],
			),
			(
				Arch,
				60.,
				-12.,
				21.,
				false,
				(137., 291.),
				[((0.125, 0.875), (4.7147, 246.6993)), ((0.5, 0.5), (68.5, 110.5975)), ((0.875, 0.25), (117.7196, 65.5829))],
			),
			(
				Bulge,
				-5.,
				92.,
				-7.,
				false,
				(137., 291.),
				[((0.125, 0.875), (17.4618, 178.7312)), ((0.5, 0.5), (68.5, 145.6884)), ((0.875, 0.25), (123.2537, 23.3591))],
			),
			(
				ShellLower,
				-11.,
				-32.,
				81.,
				false,
				(250., 250.),
				[((0.125, 0.875), (-47.7217, 235.6717)), ((0.5, 0.5), (124.4881, 122.5727)), ((0.875, 0.25), (193.4388, 77.0996))],
			),
			(
				ShellUpper,
				28.,
				22.,
				79.,
				false,
				(250., 250.),
				[((0.125, 0.875), (-15.6586, 205.5381)), ((0.5, 0.5), (125.4301, 129.278)), ((0.875, 0.25), (198.9814, 66.0233))],
			),
			(
				Flag,
				-34.,
				96.,
				-71.,
				false,
				(400., 120.),
				[((0.125, 0.875), (57.455, 58.6496)), ((0.5, 0.5), (200., 60.)), ((0.875, 0.25), (451.53, 38.6517))],
			),
			(
				Wave,
				-68.,
				64.,
				-81.,
				false,
				(400., 120.),
				[((0.125, 0.875), (86.045, 77.1135)), ((0.5, 0.5), (200., 73.056)), ((0.875, 0.25), (447.47, 34.9449))],
			),
			(
				Fish,
				-74.,
				37.,
				83.,
				false,
				(300., 200.),
				[((0.125, 0.875), (-8.0592, 48.0784)), ((0.5, 0.5), (150., 100.)), ((0.875, 0.25), (199.4978, 54.1741))],
			),
			(
				Rise,
				21.,
				-41.,
				3.,
				false,
				(400., 120.),
				[((0.125, 0.875), (45.3181, 167.7718)), ((0.5, 0.5), (200., 85.2)), ((0.875, 0.25), (348.6213, 41.6151))],
			),
			(
				Fisheye,
				-41.,
				9.,
				9.,
				false,
				(400., 120.),
				[((0.125, 0.875), (49.4018, 99.2699)), ((0.5, 0.5), (198.155, 59.4465)), ((0.875, 0.25), (327.1722, 30.8844))],
			),
			(
				Inflate,
				-44.,
				-1.,
				-25.,
				false,
				(137., 291.),
				[((0.125, 0.875), (31.8545, 247.6754)), ((0.5, 0.5), (68.5753, 149.5012)), ((0.875, 0.25), (117.8414, 82.486))],
			),
			(
				Squeeze,
				-100.,
				-23.,
				-76.,
				false,
				(300., 200.),
				[((0.125, 0.875), (86.4829, 184.5195)), ((0.5, 0.5), (141.375, 119.)), ((0.875, 0.25), (327.0879, 79.9531))],
			),
			(
				Twist,
				-50.,
				24.,
				26.,
				false,
				(300., 200.),
				[((0.125, 0.875), (32.6476, 161.1075)), ((0.5, 0.5), (150.2812, 95.3125)), ((0.875, 0.25), (227.5034, 37.7156))],
			),
			(
				Arc,
				-62.,
				57.,
				-4.,
				true,
				(400., 120.),
				[((0.125, 0.875), (51.7769, 143.6624)), ((0.5, 0.5), (281.6909, 62.3381)), ((0.875, 0.25), (414.7634, -239.3584))],
			),
			(
				ArcLower,
				-34.,
				27.,
				97.,
				true,
				(250., 250.),
				[((0.125, 0.875), (-13.9043, 199.8505)), ((0.5, 0.5), (103.2855, 125.2042)), ((0.875, 0.25), (130.5268, 48.473))],
			),
			(
				ArcUpper,
				9.,
				-83.,
				-59.,
				true,
				(200., 300.),
				[((0.125, 0.875), (88.0162, 332.7032)), ((0.5, 0.5), (90.2822, 149.9693)), ((0.875, 0.25), (170.7866, 121.653))],
			),
			(
				Arch,
				-85.,
				-53.,
				82.,
				true,
				(137., 291.),
				[((0.125, 0.875), (33.3319, 318.7345)), ((0.5, 0.5), (183.2029, 145.5)), ((0.875, 0.25), (165.5277, 91.453))],
			),
			(
				Bulge,
				1.,
				-29.,
				26.,
				true,
				(200., 300.),
				[((0.125, 0.875), (4.1491, 286.9706)), ((0.5, 0.5), (99.6583, 150.)), ((0.875, 0.25), (169.4088, 91.3111))],
			),
			(
				ShellLower,
				59.,
				77.,
				23.,
				true,
				(137., 291.),
				[((0.125, 0.875), (14.9208, 183.6004)), ((0.5, 0.5), (89.0674, 140.4151)), ((0.875, 0.25), (185.5401, -57.6605))],
			),
			(
				ShellUpper,
				-48.,
				-13.,
				69.,
				true,
				(400., 120.),
				[((0.125, 0.875), (-40.7272, 140.8086)), ((0.5, 0.5), (200.408, 64.7486)), ((0.875, 0.25), (305.3843, 32.0372))],
			),
			(
				Flag,
				12.,
				57.,
				-90.,
				true,
				(200., 300.),
				[((0.125, 0.875), (30.3873, 214.4063)), ((0.5, 0.5), (100., 150.)), ((0.875, 0.25), (253.6712, 42.9375))],
			),
			(
				Wave,
				47.,
				80.,
				36.,
				true,
				(200., 300.),
				[((0.125, 0.875), (9.8851, 195.)), ((0.5, 0.5), (91.54, 150.)), ((0.875, 0.25), (159.0405, 30.))],
			),
			(
				Fish,
				-65.,
				80.,
				86.,
				true,
				(137., 291.),
				[((0.125, 0.875), (22.3632, 189.15)), ((0.5, 0.5), (99.1332, 145.5)), ((0.875, 0.25), (41.0932, 29.1))],
			),
			(
				Rise,
				26.,
				-84.,
				45.,
				true,
				(400., 120.),
				[((0.125, 0.875), (-108.2769, 133.35)), ((0.5, 0.5), (304., 60.)), ((0.875, 0.25), (484.505, 48.9))],
			),
			(
				Fisheye,
				-59.,
				85.,
				44.,
				true,
				(300., 200.),
				[((0.125, 0.875), (36.7591, 121.2068)), ((0.5, 0.5), (131.1938, 93.51)), ((0.875, 0.25), (197.0264, 24.3454))],
			),
			(
				Inflate,
				-25.,
				-87.,
				-38.,
				true,
				(200., 300.),
				[((0.125, 0.875), (73.5647, 332.1892)), ((0.5, 0.5), (105.4375, 153.5625)), ((0.875, 0.25), (175.6768, 129.9873))],
			),
			(
				Squeeze,
				92.,
				-36.,
				24.,
				true,
				(200., 300.),
				[((0.125, 0.875), (-14.3164, 264.5742)), ((0.5, 0.5), (91.72, 141.72)), ((0.875, 0.25), (185.5469, 105.8156))],
			),
			(
				Twist,
				-69.,
				35.,
				4.,
				true,
				(300., 200.),
				[((0.125, 0.875), (50.1306, 154.89)), ((0.5, 0.5), (143.9841, 94.9544)), ((0.875, 0.25), (232.9504, 32.6515))],
			),
		];
		for (style, bend, horizontal_distortion, vertical_distortion, vertical, (width, height), points) in cases {
			let envelope = Envelope {
				style,
				bend: bend / 100.,
				horizontal_distortion: horizontal_distortion / 100.,
				vertical_distortion: vertical_distortion / 100.,
				vertical,
			};
			let size = DVec2::new(width, height);
			let mesh = envelope.mesh(size);
			for ((u, v), (x, y)) in points {
				let landed = mesh.point(DVec2::new(u, v)) * size;
				assert!(landed.distance(DVec2::new(x, y)) < 1e-3, "{envelope:?} carries ({u}, {v}) to {landed}, not ({x}, {y})");
			}
		}
	}

	#[test]
	fn vertical_envelopes_bend_the_sides() {
		// Built vertically, an Arch bends its columns across, leaving the top and bottom edges' heights alone at the corners
		let mesh = Envelope {
			vertical: true,
			..envelope(EnvelopeStyle::Arch, 0.4)
		}
		.mesh(DVec2::new(100., 300.));
		assert!(mesh.point(DVec2::new(0., 0.5)).x < -0.05, "the left edge bulges left");
		assert!((mesh.point(DVec2::new(0., 0.)) - DVec2::ZERO).length() < 1e-9);
	}

	#[test]
	fn patches_continue_each_side_along_its_tangent() {
		let mesh = envelope(EnvelopeStyle::Flag, 0.6).mesh(DVec2::new(200., 100.));

		// Past the right side, each point moves on in a straight line, at the speed it moved there
		let [edge, across, _] = mesh.point_and_tangents(DVec2::new(1., 0.3));
		for past in [0.1, 0.5, 2.] {
			let point = mesh.point(DVec2::new(1. + past, 0.3));
			assert!((point - (edge + across * past)).length() < 1e-12);
		}

		// The tangents agree at the side, from either way
		let inside = mesh.point_and_tangents(DVec2::new(1. - 1e-9, 0.3));
		let outside = mesh.point_and_tangents(DVec2::new(1. + 1e-9, 0.3));
		for (inside, outside) in inside.iter().zip(outside) {
			assert!((*inside - outside).length() < 1e-6);
		}
	}

	#[test]
	fn meshes_over_part_of_the_plane_trace_the_same_patch() {
		let mesh = envelope(EnvelopeStyle::Twist, 0.7).mesh(DVec2::new(150., 100.));

		// Within the unit square, past its side, and past its corner
		for (start, end) in [
			(DVec2::new(0.2, 0.1), DVec2::new(0.6, 0.9)),
			(DVec2::new(1., 0.3), DVec2::new(1.8, 0.5)),
			(DVec2::new(-0.7, -0.4), DVec2::new(0., -0.1)),
		] {
			let part = mesh.over(start, end);
			for st in [DVec2::new(0.3, 0.7), DVec2::new(0., 1.), DVec2::new(0.9, 0.2)] {
				let expected = mesh.point(start + (end - start) * st);
				assert!((part.point(st) - expected).length() < 1e-12, "over {start} to {end} at {st}");
			}
		}

		// A part reaching the unit square's side continues past it as the whole patch does
		let part = mesh.over(DVec2::new(0.5, 0.), DVec2::new(1., 1.));
		assert!((part.point(DVec2::new(1.4, 0.5)) - mesh.point(DVec2::new(1.2, 0.5))).length() < 1e-12);
	}

	#[test]
	fn the_control_points_hold_the_patch() {
		for style in every_style() {
			let mesh = envelope(style, -0.8).mesh(DVec2::new(240., 90.));
			let [min, max] = mesh.hull_bounds();
			for index in 0..=100 {
				let point = mesh.point(DVec2::new((index % 11) as f64 / 10., (index / 11) as f64 / 9.).min(DVec2::ONE));
				assert!(point.cmpge(min - 1e-12).all() && point.cmple(max + 1e-12).all(), "{style:?} reaches {point} past {min} to {max}");
			}
		}
	}
}
