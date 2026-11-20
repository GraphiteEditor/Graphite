//! The envelope warp on the CPU, drawing the triangles of its tessellated patch in the order the GPU's mesh pass does.

use crate::effect_kernels::Plane;
use crate::resample_kernels::{pixel_area_within, sample_bilinear_within};
use glam::DVec2;
use graphic_types::envelope::EnvelopeMesh;
use graphic_types::resampling::{EffectFrame, EnvelopeFragment, EnvelopeTessellation};
use raster_types::parallel_rows::fill_rows;

/// A triangle of the tessellation, as its corners in the texels and their parameters (s, t), wound clockwise on screen.
struct Triangle {
	corners: [DVec2; 3],
	parameters: [DVec2; 3],
	/// Twice its area.
	area: f64,
	/// Whether the patch turns its sheet over here, as where it folds over itself.
	reversed: bool,
	/// The part of the warp it draws.
	fragment: EnvelopeFragment,
}

impl Triangle {
	/// The triangle drawing a `fragment` with these corners, wound clockwise on screen, or `None` if it covers no area.
	/// It's reversed where its winding disagrees with the square's `orientation` (the sign of its placement's determinant), which is 0 for the fringe.
	fn new(mut corners: [(DVec2, DVec2); 3], orientation: f64, fragment: EnvelopeFragment) -> Option<Self> {
		let area = |corners: &[(DVec2, DVec2); 3]| (corners[1].1 - corners[0].1).perp_dot(corners[2].1 - corners[0].1);
		let reversed = area(&corners) * orientation < 0.;
		if area(&corners) < 0. {
			corners.swap(1, 2);
		}
		let area = area(&corners);
		(area > 0. && area.is_finite()).then(|| Self {
			corners: corners.map(|(_, texel)| texel),
			parameters: corners.map(|(parameters, _)| parameters),
			area,
			reversed,
			fragment,
		})
	}

	/// The parameters (s, t) interpolated at a `point` in the texels, if the triangle covers it.
	/// A point on an edge belongs to the triangle only along its top or left edges, so the triangles sharing it cover it once.
	fn interpolated(&self, point: DVec2) -> Option<DVec2> {
		let mut weights = [0.; 3];
		for edge in 0..3 {
			let (start, end) = (self.corners[(edge + 1) % 3], self.corners[(edge + 2) % 3]);

			// Measured from the same end of the edge for both triangles sharing it, so roundoff can't leave a point on it outside both
			let side = match (start.x, start.y) < (end.x, end.y) {
				true => (end - start).perp_dot(point - start),
				false => -(start - end).perp_dot(point - end),
			};

			// On screen, clockwise winding puts the top edge heading right and the left edges heading up
			let top_or_left = (start.y == end.y && end.x > start.x) || end.y < start.y;
			if side < 0. || (side == 0. && !top_or_left) {
				return None;
			}
			weights[edge] = side / self.area;
		}
		Some(self.parameters[0] * weights[0] + self.parameters[1] * weights[1] + self.parameters[2] * weights[2])
	}
}

/// An envelope warp of the `mesh` (as fractions of its square) prepared for planes of one size, matching the GPU's mesh pass, so several planes warp through it with the work shared.
/// The fringe past the square's sides and corners is drawn first, then each triangle of the tessellation paints over those before it the content within the square that its texels' polished sources read,
/// leaving clear all that the bent square doesn't cover. For PSD interop, where it folds, the sheet turned over shows on top, like a flap of paper folded toward the viewer, so its triangles are drawn after the rest.
pub struct EnvelopeRasterizer {
	square: EffectFrame,
	tessellation: Option<EnvelopeTessellation>,
	triangles: Vec<Option<Triangle>>,
	/// The triangles each row of pixel centers may cross, in the order they're drawn.
	crossing: Vec<Vec<u32>>,
	width: usize,
}

impl EnvelopeRasterizer {
	/// The warp of the `mesh` within the `square` (see [`graphic_types::resampling::warp_frame`]) for planes `width` by `height`. O(triangles and the rows they cross).
	pub fn new(mesh: &EnvelopeMesh, square: &EffectFrame, width: usize, height: usize) -> Self {
		let tessellation = EnvelopeTessellation::new(mesh, square, DVec2::new(width as f64, height as f64));
		let mut triangles = Vec::new();
		let mut crossing: Vec<Vec<u32>> = vec![Vec::new(); height];

		if let Some(tessellation) = &tessellation {
			// The fringe's quads along the left, right, top, and bottom sides, then past the corners where both sides meet, each split into two triangles as the GPU draws them
			let [columns, rows] = tessellation.cells;
			let quad = |[first, second, third, fourth]: [(DVec2, DVec2); 4], fragment| [Triangle::new([first, second, third], 0., fragment), Triangle::new([first, third, fourth], 0., fragment)];
			for side in (0..4).filter(|&side| tessellation.sides[side]) {
				let segments = if side < 2 { rows } else { columns };
				for along in 0..segments {
					let corners = [(along, false), (along + 1, false), (along + 1, true), (along, true)].map(|(along, outer)| tessellation.fringe_vertex(side, along, outer));
					triangles.extend(quad(corners, EnvelopeFragment::PastSide(side)));
				}
			}
			for corner in (0..4).filter(|&corner| tessellation.sides[corner % 2] && tessellation.sides[2 + corner / 2]) {
				let corners = [[false, false], [true, false], [true, true], [false, true]].map(|outer| tessellation.corner_vertex(corner, outer));
				triangles.extend(quad(corners, EnvelopeFragment::PastCorner(corner)));
			}

			// Each cell's two triangles, cell by cell across each row of cells and row by row down, as the GPU draws them
			let vertices: Vec<(DVec2, DVec2)> = (0..=rows)
				.flat_map(|row| (0..=columns).map(move |column| (column, row)))
				.map(|index| tessellation.vertex(index.into()))
				.collect();
			let corner = |column: u32, row: u32| vertices[(row * (columns + 1) + column) as usize];
			let orientation = tessellation.source.matrix2.determinant().signum();
			triangles.reserve(2 * (columns * rows) as usize);
			for row in 0..rows {
				for column in 0..columns {
					let [top_left, top_right, bottom_left, bottom_right] = [corner(column, row), corner(column + 1, row), corner(column, row + 1), corner(column + 1, row + 1)];
					triangles.extend([
						Triangle::new([top_left, top_right, bottom_right], orientation, EnvelopeFragment::Within),
						Triangle::new([top_left, bottom_right, bottom_left], orientation, EnvelopeFragment::Within),
					]);
				}
			}

			// Those turned over are drawn after the rest
			let drawn = [false, true]
				.into_iter()
				.flat_map(|reversed| (triangles.iter().enumerate()).filter_map(move |(index, triangle)| Some((index, triangle.as_ref().filter(|triangle| triangle.reversed == reversed)?))));
			for (index, triangle) in drawn {
				let (top, bottom) = triangle
					.corners
					.iter()
					.fold((f64::INFINITY, f64::NEG_INFINITY), |(top, bottom), corner| (top.min(corner.y), bottom.max(corner.y)));
				let first = (top - 0.5).ceil().max(0.);
				let last = (bottom - 0.5).floor().min(height as f64 - 1.);
				if first <= last {
					(first as usize..=last as usize).for_each(|y| crossing[y].push(index as u32));
				}
			}
		}

		Self {
			square: *square,
			tessellation,
			triangles,
			crossing,
			width,
		}
	}

	/// The `plane` (of the size the warp was prepared for) carried through the warp. O(width × height).
	pub fn warped(&self, plane: &Plane<[f32; 4]>) -> Plane<[f32; 4]> {
		if plane.width != self.width || plane.height != self.crossing.len() {
			log::error!(
				"An envelope warp prepared for {} by {} pixels was given a plane {} by {}",
				self.width,
				self.crossing.len(),
				plane.width,
				plane.height
			);
			return plane.clone();
		}

		let mut result = Plane::<[f32; 4]>::new(plane.width, plane.height);
		let Some(tessellation) = &self.tessellation else { return result };
		let area_within = pixel_area_within(&self.square);

		// The triangles paint over each other from clear
		fill_rows(&mut result.data, plane.width, |y, row| {
			let center_y = y as f64 + 0.5;
			for triangle in self.crossing[y].iter().filter_map(|&index| self.triangles[index as usize].as_ref()) {
				let (left, right) = triangle
					.corners
					.iter()
					.fold((f64::INFINITY, f64::NEG_INFINITY), |(left, right), corner| (left.min(corner.x), right.max(corner.x)));
				let first = (left - 0.5).ceil().max(0.);
				let last = (right - 0.5).floor().min(plane.width as f64 - 1.);
				if first > last {
					continue;
				}

				for (x, pixel) in row.iter_mut().enumerate().take(last as usize + 1).skip(first as usize) {
					let target = DVec2::new(x as f64 + 0.5, center_y);
					let Some(seed) = triangle.interpolated(target) else { continue };
					let parameters = match triangle.fragment {
						EnvelopeFragment::Within => tessellation.polished(seed, target),
						_ => seed,
					};

					// The content within the square there, faded by how much of the pixel the warped square covers, painted over what earlier triangles left
					let shade = tessellation.shade(triangle.fragment, parameters, target);
					let coverage = shade.coverage as f32;
					if coverage <= 0. {
						continue;
					}
					let color = sample_bilinear_within(plane, tessellation.source.transform_point2(shade.read), &area_within);
					let painted = color.map(|channel| channel * coverage);
					*pixel = std::array::from_fn(|channel| painted[channel] + pixel[channel] * (1. - painted[3]));
				}
			}
		});
		result
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use glam::{DAffine2, UVec2};
	use graphic_types::envelope::{Envelope, EnvelopeStyle};
	use graphic_types::resampling::{envelope_half_fade, warp_frame};

	/// The plane carried through the envelope warp of the `mesh` (as fractions of the `square`).
	fn envelope_warped(plane: &Plane<[f32; 4]>, mesh: &EnvelopeMesh, square: &EffectFrame) -> Plane<[f32; 4]> {
		EnvelopeRasterizer::new(mesh, square, plane.width, plane.height).warped(plane)
	}

	/// A plane 60 by 40 of colors ramping across and down, with the warp's square its middle 40 by 20 pixels.
	fn ramps() -> (Plane<[f32; 4]>, EffectFrame) {
		let mut plane = Plane::<[f32; 4]>::new(60, 40);
		plane.data = (0..60 * 40).map(|index| [(index % 60) as f32 / 60., (index / 60) as f32 / 40., 0.5, 1.]).collect();
		let square = warp_frame(DAffine2::from_translation(DVec2::new(30., 20.)) * DAffine2::from_scale(DVec2::new(40., 20.)), DAffine2::IDENTITY).unwrap();
		(plane, square)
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
	fn an_envelope_without_bend_leaves_every_pixel_within_its_square_as_it_is_and_clears_the_rest() {
		let (plane, square) = ramps();
		let warped = envelope_warped(&plane, &envelope(EnvelopeStyle::Twist, 0.).mesh(square.size), &square);

		// The square's sides run along the pixels' edges, so each pixel lies wholly within or past it
		for (index, (warped, original)) in warped.data.iter().zip(&plane.data).enumerate() {
			let within = (10..50).contains(&(index % 60)) && (10..30).contains(&(index / 60));
			let expected = if within { *original } else { [0.; 4] };
			let difference = warped.iter().zip(expected).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
			assert!(difference < 1e-4, "pixel {index} became {warped:?} rather than {expected:?}");
		}
	}

	#[test]
	fn each_pixel_shows_the_content_where_the_patch_carries_it_from() {
		let (plane, square) = ramps();
		let mesh = envelope(EnvelopeStyle::Flag, 0.3).mesh(square.size);
		let warped = envelope_warped(&plane, &mesh, &square);

		// The ramps read back where each point of the square lands
		for uv in [DVec2::new(0.2, 0.3), DVec2::new(0.5, 0.5), DVec2::new(0.85, 0.6)] {
			let landed = square.to_pixels.transform_point2(mesh.point(uv));
			let pixel = landed.floor();
			let color = warped.data[pixel.y as usize * 60 + pixel.x as usize];

			// The pixel's center reads from near the point, which the ramps show to within a pixel
			let source = square.to_pixels.transform_point2(uv);
			assert!((color[0] * 60. - source.x as f32).abs() < 1.5, "{uv} reads across from {}, not {}", color[0] * 60., source.x);
			assert!((color[1] * 40. - source.y as f32).abs() < 1.5, "{uv} reads down from {}, not {}", color[1] * 40., source.y);
		}
	}

	#[test]
	fn what_lies_outside_the_square_and_what_the_bend_leaves_of_it_clear() {
		// A flag only raises and lowers the square's content, lowering its top edge on the left and raising it on the right
		let (plane, square) = ramps();
		let mesh = envelope(EnvelopeStyle::Flag, 0.2).mesh(square.size);
		let warped = envelope_warped(&plane, &mesh, &square);

		// Beside the square, and above it where the flag lowers its top edge, all is clear
		for (x, y) in [(55, 20), (3, 35), (20, 3)] {
			assert_eq!(warped.data[y * 60 + x], [0.; 4], "({x}, {y}) isn't clear");
		}

		// Where it lowers the top edge, what it leaves of the square is clear, and where it raises it, the square's top row shows above the square
		assert!(warped.data[10 * 60 + 20][3] < 1e-3, "the square's top left shows {:?}", warped.data[10 * 60 + 20]);
		let raised = warped.data[8 * 60 + 40];
		assert!((raised[1] * 40. - 10.5).abs() < 1.5 && raised[3] > 0.99, "above the square's top right shows {raised:?}");
	}

	/// Whether the patch of the `mesh` turns over anywhere within its unit square, so parts of it overlap, by the sign of its Jacobian across a dense grid.
	fn folds(mesh: &EnvelopeMesh) -> bool {
		(0..65 * 65).any(|index| {
			let [_, along_u, along_v] = mesh.point_and_tangents(DVec2::new((index % 65) as f64, (index / 65) as f64) / 64.);
			along_u.perp_dot(along_v) <= 1e-9
		})
	}

	/// How many points of the unit square the patch of `mesh` (in pixels) carries onto `point`, found by splitting the square until its parts are small, then polishing each part's middle onto it.
	/// A part whose polish settles outside it, or nowhere, splits further, as beside a fold's crease, and the points found from several parts count once.
	fn preimages(mesh: &EnvelopeMesh, point: DVec2) -> usize {
		let mut found: Vec<DVec2> = Vec::new();
		let mut parts = vec![(DVec2::ZERO, DVec2::ONE)];
		while let Some((start, end)) = parts.pop() {
			let [min, max] = mesh.over(start, end).hull_bounds();
			if point.cmplt(min).any() || point.cmpgt(max).any() {
				continue;
			}
			let middle = (start + end) / 2.;
			let split = [
				(start, middle),
				(DVec2::new(middle.x, start.y), DVec2::new(end.x, middle.y)),
				(DVec2::new(start.x, middle.y), DVec2::new(middle.x, end.y)),
				(middle, end),
			];
			let size = (end - start).max_element();
			if size > 1. / 64. {
				parts.extend(split);
				continue;
			}

			let mut uv = middle;
			for _ in 0..16 {
				let [landed, along_u, along_v] = mesh.point_and_tangents(uv);
				let (residual, determinant) = (landed - point, along_u.perp_dot(along_v));
				if determinant.abs() < 1e-12 {
					break;
				}
				uv -= DVec2::new(residual.perp_dot(along_v), along_u.perp_dot(residual)) / determinant;
			}

			let settled = (mesh.point(uv) - point).length() < 1e-6;
			if settled && uv.cmpge(DVec2::ZERO).all() && uv.cmple(DVec2::ONE).all() && found.iter().all(|other| other.distance(uv) > 1e-7) {
				found.push(uv);
			}
			let within_part = uv.cmpge(start - 1e-9).all() && uv.cmple(end + 1e-9).all();
			if !(settled && within_part) && size > 1. / 4096. {
				parts.extend(split);
			}
		}
		found.len()
	}

	/// How many layers of content show at each of 8 by 8 samples across `pixel` (its corner) after the envelope warp of the `mesh` (as fractions of the `square`):
	/// one for each point of the square the patch carries onto it.
	fn supersampled_layers(mesh: &EnvelopeMesh, square: &EffectFrame, pixel: DVec2) -> [usize; 64] {
		let in_pixels = mesh.transformed(square.to_pixels);
		std::array::from_fn(|index| preimages(&in_pixels, pixel + (DVec2::new((index % 8) as f64, (index / 8) as f64) + 0.5) / 8.))
	}

	/// How much of the pixel with its corner at `pixel` the `square` itself covers, fading across its sides as a side the warp keeps in place does.
	fn square_coverage(square: &EffectFrame, pixel: DVec2) -> f32 {
		let (local, half, half_fade) = (square.pixels_to_local().transform_point2(pixel + 0.5), square.size / 2., envelope_half_fade(square));
		(0.5 + (half - local.abs()) / (2. * half_fade)).clamp(DVec2::ZERO, DVec2::ONE).element_product() as f32
	}

	#[test]
	fn sides_a_bend_keeps_in_place_match_the_content_at_any_squeeze_and_offset() {
		use EnvelopeStyle::*;

		// Content of one color reaching past a square 39 by 19 at quarter-pixel offsets and scaled between pixels (its corners on the reference's samples), and past squares slanted and turned off the grid,
		// which fisheyes, waves, and twists bend across their range while keeping all four sides in place
		let bends = (-25..=25)
			.map(|step| step as f64 * 0.04)
			.chain([0.58, 0.59, 0.6, 0.61, 0.66, 0.67, 0.68, 0.75, 0.76, 0.77, -0.59, -0.6, -0.76]);
		let placements = [
			DAffine2::from_cols_array(&[39., 0., 0., 19., 30., 20.]),
			DAffine2::from_cols_array(&[39., 0., 0., 19., 30.25, 20.5]),
			DAffine2::from_cols_array(&[39., 0., 0., 19., 30.5, 20.25]),
			DAffine2::from_cols_array(&[39., 0., 0., 19., 30.75, 20.75]),
			DAffine2::from_cols_array(&[42.5, 0., 0., 20.75, 30.25, 20.375]),
			DAffine2::from_cols_array(&[24., 0., 16., 14., 30.3, 20.6]),
			DAffine2::from_translation(DVec2::new(30.4, 20.15)) * DAffine2::from_angle(0.5) * DAffine2::from_scale(DVec2::new(30., 14.)),
		];
		for (style, bend, placement) in [Fisheye, Wave, Twist]
			.into_iter()
			.flat_map(|style| bends.clone().flat_map(move |bend| placements.map(|placement| (style, bend, placement))))
		{
			let square = warp_frame(placement, DAffine2::IDENTITY).unwrap();
			let mesh = envelope(style, bend).mesh(square.size);
			let folding = folds(&mesh);
			let offset = placement.translation;

			// The 3 by 3 pixels around each corner of an upright square, where its coverage is its area, with the layers a supersampled reference counts across them.
			// A slanted square's edge fades by its coverage along its axes instead, as the square's own edge does, which the check of every pixel below holds it to.
			let upright = placement.matrix2.x_axis.y == 0. && placement.matrix2.y_axis.x == 0.;
			let corners = [DVec2::splat(-0.5), DVec2::new(0.5, -0.5), DVec2::new(-0.5, 0.5), DVec2::splat(0.5)].map(|corner| placement.transform_point2(corner));
			let around_corners: Vec<(DVec2, [usize; 64])> = corners
				.into_iter()
				.filter(|_| upright)
				.flat_map(|corner| (0..9).map(move |index| (corner - 1.5).floor() + DVec2::new((index % 3) as f64, (index / 3) as f64)))
				.map(|pixel| (pixel, supersampled_layers(&mesh, &square, pixel)))
				.collect();

			for alpha in [1., 0.5] {
				let plane = Plane {
					data: vec![[alpha; 4]; 60 * 40],
					..Plane::<[f32; 4]>::new(60, 40)
				};
				let warped = envelope_warped(&plane, &mesh, &square);

				// Where the patch doesn't fold, it shows the content within the square, clear past it, and the content faded by the square's coverage across its sides.
				// Where it folds, the layers of opaque content cover at least that much.
				for (index, pixel) in warped.data.iter().enumerate() {
					let expected = alpha * square_coverage(&square, DVec2::new((index % 60) as f64, (index / 60) as f64));
					let error = pixel.iter().map(|channel| (channel - expected).abs()).fold(0., f32::max);
					let (x, y) = (index % 60, index / 60);
					if !folding {
						assert!(
							error < 1e-4,
							"{style:?} at {bend} placed at {offset}, alpha {alpha}, shows {pixel:?} rather than {expected} at ({x}, {y})"
						);
					} else if alpha == 1. {
						assert!(pixel[3] > expected - 1e-4, "{style:?} at {bend} placed at {offset} shows {pixel:?}, short of {expected} at ({x}, {y})");
					}
				}

				// Around each corner, it matches the reference
				for (pixel, layers) in &around_corners {
					let reference = layers.iter().map(|&layers| 1. - (1. - alpha).powi(layers as i32)).sum::<f32>() / 64.;
					let shown = warped.data[pixel.y as usize * 60 + pixel.x as usize][3];
					assert!(
						(shown - reference).abs() < 1e-3,
						"{style:?} at {bend} placed at {offset}, alpha {alpha}, shows {shown} at {pixel} rather than {reference}"
					);
				}
			}
		}
	}

	#[test]
	fn strongly_bent_styles_keep_opaque_content_opaque_within_their_patch_at_any_scale() {
		use EnvelopeStyle::*;

		// Opaque content past squares 120 by 90 at non-integer scales, which fish (whose sides curve back near each other) and other styles bend far, both ways and turned, and fish within smaller squares
		let styles = [Fish, Arch, Bulge, Flag, Wave, Fisheye, Squeeze, Twist];
		let cases = |styles: Vec<EnvelopeStyle>, square: DVec2| {
			styles.into_iter().flat_map(move |style| {
				[-1., -0.6, 0.6, 1.].into_iter().flat_map(move |bend| {
					[false, true]
						.into_iter()
						.flat_map(move |vertical| [0.91, 1.09, 1.37].map(move |scale| (style, bend, vertical, square * scale)))
				})
			})
		};
		for (style, bend, vertical, size) in cases(styles.to_vec(), DVec2::new(120., 90.)).chain(cases(vec![Fish], DVec2::new(60., 40.))) {
			let (width, height) = ((size.x * 3.) as usize, (size.y * 3.) as usize);
			let plane = Plane {
				data: vec![[1.; 4]; width * height],
				..Plane::<[f32; 4]>::new(width, height)
			};
			let center = DVec2::new(width as f64, height as f64) / 2. + DVec2::new(0.3, 0.2);
			let square = warp_frame(DAffine2::from_translation(center) * DAffine2::from_scale(size), DAffine2::IDENTITY).unwrap();
			let mesh = Envelope { vertical, ..envelope(style, bend) }.mesh(square.size);
			let warped = envelope_warped(&plane, &mesh, &square);

			// Each pixel the patch carries a point of the square onto, which lies at least a pixel within the patch and two from the curves its sides bend into, is opaque
			let in_pixels = mesh.transformed(square.to_pixels);
			let sides: Vec<DVec2> = (0..=400)
				.flat_map(|index| {
					let t = index as f64 / 400.;
					[DVec2::new(0., t), DVec2::new(1., t), DVec2::new(t, 0.), DVec2::new(t, 1.)]
				})
				.map(|uv| in_pixels.point(uv))
				.collect();
			for index in 0..101 * 101 {
				let uv = DVec2::new((index % 101) as f64, (index / 101) as f64) / 100.;
				let pixel = in_pixels.point(uv).floor();
				let within_plane = pixel.cmpge(DVec2::ZERO).all() && pixel.x < width as f64 && pixel.y < height as f64;
				if !within_plane || sides.iter().any(|side| side.distance(pixel + 0.5) < 2.) {
					continue;
				}

				let alpha = warped.data[pixel.y as usize * width + pixel.x as usize][3];
				let within_patch = || {
					[DVec2::ZERO, DVec2::X, -DVec2::X, DVec2::Y, -DVec2::Y]
						.iter()
						.all(|&offset| preimages(&in_pixels, pixel + 0.5 + offset) > 0)
				};
				assert!(
					alpha > 0.99 || !within_patch(),
					"{style:?} at {bend}, vertical {vertical}, within a square {size}, shows {alpha} at {pixel} from {uv}"
				);
			}
		}
	}

	#[test]
	fn sides_curving_sharply_toward_a_pixel_fade_it() {
		// Opaque content past a square 10 by 200 that a flag waves far, so its top side's crest curves tightly past the pixel (28, 87), a third of a pixel within it
		let plane = Plane {
			data: vec![[1.; 4]; 80 * 500],
			..Plane::<[f32; 4]>::new(80, 500)
		};
		let square = warp_frame(DAffine2::from_cols_array(&[10., 0., 0., 200., 25.625, 300.75]), DAffine2::IDENTITY).unwrap();
		let warped = envelope_warped(&plane, &envelope(EnvelopeStyle::Flag, 1.).mesh(square.size), &square);

		// It fades by the third of a pixel, as two thirds past the pixel's middle, though the curve's tangent where the pixel's source lies passes two pixels away
		let alpha = warped.data[87 * 80 + 28][3];
		assert!((alpha - 0.83).abs() < 0.02, "the pixel shows alpha {alpha}");
	}

	#[test]
	fn fisheyes_squeezing_the_content_nearly_flat_against_a_side_keep_it_seamless() {
		// Opaque content past a square with its top side three quarters of the way down a row of pixels, against which fisheyes squeeze the content nearly flat
		for bend in [0.59, 0.6] {
			let plane = Plane {
				data: vec![[1.; 4]; 60 * 40],
				..Plane::<[f32; 4]>::new(60, 40)
			};
			let square = warp_frame(DAffine2::from_cols_array(&[39., 0., 0., 19., 30.5, 20.25]), DAffine2::IDENTITY).unwrap();
			let warped = envelope_warped(&plane, &envelope(EnvelopeStyle::Fisheye, bend).mesh(square.size), &square);
			for (index, pixel) in warped.data.iter().enumerate() {
				let expected = square_coverage(&square, DVec2::new((index % 60) as f64, (index / 60) as f64));
				assert!(
					(pixel[3] - expected).abs() < 1e-4,
					"bent {bend}, ({}, {}) shows {pixel:?} rather than {expected}",
					index % 60,
					index / 60
				);
			}
		}
	}

	#[test]
	fn slanted_squares_keep_the_content_as_it_is_past_corners_they_keep_in_place() {
		// Opaque content past a square slanted to corners an eighth of a turn sharp, off the pixel grid, within which a fisheye keeps the sides in place
		let plane = Plane {
			data: vec![[1.; 4]; 120 * 80],
			..Plane::<[f32; 4]>::new(120, 80)
		};
		let square = warp_frame(DAffine2::from_cols_array(&[40., 0., 40., 40., 61., 40.75]), DAffine2::IDENTITY).unwrap();
		let warped = envelope_warped(&plane, &envelope(EnvelopeStyle::Fisheye, 0.4).mesh(square.size), &square);
		for (index, pixel) in warped.data.iter().enumerate() {
			let expected = square_coverage(&square, DVec2::new((index % 120) as f64, (index / 120) as f64));
			assert!((pixel[3] - expected).abs() < 1e-4, "({}, {}) shows {pixel:?} rather than {expected}", index % 120, index / 120);
		}
	}

	#[test]
	fn folds_returning_over_a_side_change_smoothly_as_the_side_moves() {
		// Clear rows down through the one a square's top side runs through the middle of, and opaque rows below, which a fisheye folds out over the clear rows and back
		let alpha_at = |down: f64| {
			let mut plane = Plane::<[f32; 4]>::new(60, 40);
			plane.data[11 * 60..].fill([1.; 4]);
			let square = warp_frame(DAffine2::from_cols_array(&[39., 0., 0., 19., 30.5, down]), DAffine2::IDENTITY).unwrap();
			envelope_warped(&plane, &envelope(EnvelopeStyle::Fisheye, 1.).mesh(square.size), &square).data[10 * 60 + 30][3]
		};

		// Moving the side a fiftieth of a pixel across the pixel's center moves its fade only as far
		let (above, below) = (alpha_at(19.99), alpha_at(20.01));
		assert!((above - below).abs() < 0.03, "the pixel's alpha jumps from {above} to {below}");
	}

	#[test]
	fn folds_out_past_a_side_clear_what_lies_outside_the_square_beneath_them() {
		// Opaque rows down to just above a square's top side, and clear rows below, which a fisheye folds out over the rows above
		let mut plane = Plane::<[f32; 4]>::new(60, 40);
		plane.data[..10 * 60].fill([1.; 4]);
		let square = warp_frame(DAffine2::from_cols_array(&[39., 0., 0., 19., 30.5, 20.]), DAffine2::IDENTITY).unwrap();
		let warped = envelope_warped(&plane, &envelope(EnvelopeStyle::Fisheye, 1.).mesh(square.size), &square);

		// The fold carries only the square's clear content, and the rows above clear
		for (index, pixel) in warped.data.iter().enumerate() {
			assert!(pixel[3] < 1e-4, "({}, {}) shows {pixel:?}", index % 60, index / 60);
		}
	}

	#[test]
	fn content_well_outside_the_bent_square_clears() {
		// Opaque content 80 by 60 pixels, within which a flag bends a square 30 by 20 at its middle
		let plane = Plane {
			data: vec![[1.; 4]; 80 * 60],
			..Plane::<[f32; 4]>::new(80, 60)
		};
		let square = warp_frame(DAffine2::from_cols_array(&[30., 0., 0., 20., 40., 30.]), DAffine2::IDENTITY).unwrap();
		let mesh = envelope(EnvelopeStyle::Flag, 0.4).mesh(square.size);
		let warped = envelope_warped(&plane, &mesh, &square);

		// The pixels within two and a half of where the patch carries the square, past which its edge's fade and its fringe's miters reach nothing
		let in_pixels = mesh.transformed(square.to_pixels);
		let mut near = vec![false; 80 * 60];
		for index in 0..201 * 201 {
			let point = in_pixels.point(DVec2::new((index % 201) as f64, (index / 201) as f64) / 200.);
			for (x, y) in (-3..=3).flat_map(|y| (-3..=3).map(move |x| (x, y))) {
				let pixel = (point - 0.5).round() + DVec2::new(x as f64, y as f64);
				if (pixel + 0.5).distance(point) <= 2.5 && pixel.cmpge(DVec2::ZERO).all() && pixel.x < 80. && pixel.y < 60. {
					near[pixel.y as usize * 80 + pixel.x as usize] = true;
				}
			}
		}

		// All else is clear, though the content was opaque there
		let far: Vec<usize> = (0..80 * 60).filter(|&index| !near[index]).collect();
		assert!(far.len() > 2000, "only {} pixels lie far from the patch", far.len());
		for index in far {
			assert_eq!(warped.data[index], [0.; 4], "({}, {}) shows {:?}", index % 80, index / 80, warped.data[index]);
		}
	}

	#[test]
	fn nothing_wholly_outside_a_slanted_or_turned_square_is_carried_through_it() {
		// Clear content but for an opaque pixel just above the top side of a slanted square, which an upper arc raises past where the pixel lies,
		// or just above the top corner of a square turned an eighth, which an arc bends far around
		let cases = [
			(UVec2::new(80, 40), UVec2::new(30, 9), EnvelopeStyle::ArcUpper, 0.5, [40., 0., 40., 4., 50., 12.]),
			(UVec2::new(80, 60), UVec2::new(40, 9), EnvelopeStyle::Arc, 0.8, [20., 20., -20., 20., 40.5, 30.01]),
		];
		for (size, opaque, style, bend, transform) in cases {
			let mut plane = Plane::<[f32; 4]>::new(size.x as usize, size.y as usize);
			plane.data[(opaque.y * size.x + opaque.x) as usize] = [1.; 4];
			let square = warp_frame(DAffine2::from_cols_array(&transform), DAffine2::IDENTITY).unwrap();
			let warped = envelope_warped(&plane, &envelope(style, bend).mesh(square.size), &square);

			// The patch carries none of the pixel anywhere, and the pixel clears where it lies
			for (index, pixel) in warped.data.iter().enumerate() {
				assert!(pixel[3] < 1e-3, "{style:?} shows {pixel:?} at ({}, {})", index % plane.width, index / plane.width);
			}
		}
	}

	#[test]
	fn squares_far_smaller_than_a_pixel_paint_nothing_past_the_content() {
		// Opaque content 25 pixels across at a hundredth of a pixel per unit, twisted within a square one unit across at its middle, which its reach keeps within the content
		let mut plane = Plane::<[f32; 4]>::new(64, 64);
		for y in 0..25 {
			plane.data[y * 64..y * 64 + 25].fill([1.; 4]);
		}
		let square = warp_frame(DAffine2::from_translation(DVec2::splat(1275.)), DAffine2::from_scale(DVec2::splat(0.01))).unwrap();
		let warped = envelope_warped(&plane, &envelope(EnvelopeStyle::Twist, 0.8).mesh(square.size), &square);

		for (index, pixel) in warped.data.iter().enumerate() {
			let (x, y) = (index % 64, index / 64);
			assert!((x < 25 && y < 25) || pixel[3] < 1e-3, "({x}, {y}) past the content shows {pixel:?}");
		}
	}

	#[test]
	fn folds_show_the_sheet_turned_over_on_top() {
		// Columns that double back across the middle, so it's covered by the left and right of the content and by the sheet between them turned over
		let (plane, square) = ramps();
		let mesh = EnvelopeMesh(std::array::from_fn(|row| [0., 1.5, -0.5, 1.].map(|x| DVec2::new(x, row as f64 / 3.))));
		let warped = envelope_warped(&plane, &mesh, &square);

		// For PSD interop, the middle shows the turned sheet, which reads near the content's middle rather than a quarter in from either side
		let red = warped.data[20 * 60 + 30][0];
		assert!((red - 0.49).abs() < 0.03, "the middle shows red {red}");
		assert!(warped.data[20 * 60 + 30][3] > 0.999);
	}

	#[test]
	fn mirrored_squares_fold_as_the_mirror_of_upright_ones() {
		// The fold above in the square and content mirrored left to right, where the turned sheet winds the other way on screen
		let (plane, square) = ramps();
		let mesh = EnvelopeMesh(std::array::from_fn(|row| [0., 1.5, -0.5, 1.].map(|x| DVec2::new(x, row as f64 / 3.))));
		let mirror = |index: usize| index - index % 60 + 59 - index % 60;
		let mirrored_plane = Plane {
			data: (0..60 * 40).map(|index| plane.data[mirror(index)]).collect(),
			..plane.clone()
		};
		let mirrored_square = square.placed(DAffine2::from_translation(DVec2::new(60., 0.)) * DAffine2::from_scale(DVec2::new(-1., 1.)));

		let upright = envelope_warped(&plane, &mesh, &square);
		let mirrored = envelope_warped(&mirrored_plane, &mesh, &mirrored_square);
		for (index, color) in upright.data.iter().enumerate() {
			let difference = color.iter().zip(mirrored.data[mirror(index)]).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
			assert!(difference < 1e-3, "pixel {index} shows {color:?} upright but {:?} mirrored", mirrored.data[mirror(index)]);
		}
	}

	#[test]
	fn every_style_at_its_extremes_paints_colors_within_range() {
		use EnvelopeStyle::*;
		let (plane, square) = ramps();

		for style in [Arc, ArcLower, ArcUpper, Arch, Bulge, ShellLower, ShellUpper, Flag, Wave, Fish, Rise, Fisheye, Inflate, Squeeze, Twist] {
			for (bend, horizontal_distortion, vertical_distortion) in [(1., 0., 0.), (-1., 0., 0.), (1., 1., 1.), (-1., -1., 1.), (1., -1., -1.), (0., 1., -1.)] {
				for vertical in [false, true] {
					let envelope = Envelope {
						style,
						bend,
						horizontal_distortion,
						vertical_distortion,
						vertical,
					};
					let warped = envelope_warped(&plane, &envelope.mesh(square.size), &square);

					// Premultiplied, each color lies within its alpha, which lies within 0 to 1
					let within = |pixel: &[f32; 4]| pixel.iter().all(|channel| channel.is_finite() && (0.0..=pixel[3] + 1e-4).contains(channel)) && pixel[3] <= 1. + 1e-4;
					assert!(warped.data.iter().all(within), "{envelope:?} paints colors out of range");
				}
			}
		}
	}
}
