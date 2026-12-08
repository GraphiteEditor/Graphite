//! The definitions the filter effects share across renderers. For now, the random fields that grain is drawn from, fixed to the cells of the effect space.

use glam::{DAffine2, DMat2, DVec2, IVec2, UVec2};

/// The random fields a seed gives, each hashed apart so the fields of one seed are unrelated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RandomField {
	/// Speckle's offset for each color, or for Gaussian noise its first uniform value.
	NoiseOffsets,
	/// Gaussian noise's second uniform value for each color, its angle.
	NoiseAngles,
	/// Dissolve's two thresholds, for the opacity and for the coverage.
	Dissolve,
	/// The grain a glow's noise and jitter share.
	GlowGrain,
}

impl RandomField {
	/// The value hashed with each cell for this field of the `seed`.
	pub fn seed(self, seed: i64) -> u32 {
		// Each seed spreads across four fields, and all four are taken
		let offset = match self {
			Self::NoiseOffsets => 0,
			Self::NoiseAngles => 1,
			Self::Dissolve => 2,
			Self::GlowGrain => 3,
		};
		(seed as u32).wrapping_mul(4).wrapping_add(offset)
	}
}

/// The most samples a pixel takes of a random field along each of its axes, which it takes when it spans that many cells or more.
pub const MAX_FIELD_SAMPLES_PER_AXIS: u32 = 4;

/// Where each pixel of a render reads a random field of one value per cell, the unit squares of the effect space, which fixes it to the content.
/// A pixel no larger than a cell reads the one under its center. A larger one averages samples spread across it, as a downsample of the field at full size would.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldSampling {
	/// The cell at the render's origin, kept apart from the rest of the way to it so 32-bit math on a GPU stays precise far from the effect space's origin.
	pub origin_cell: IVec2,
	/// The rest of the way from the origin's cell to the origin.
	pub origin_fraction: DVec2,
	/// A step of one pixel along each axis, in cells.
	pub pixel_axes: DMat2,
	/// How many samples are taken along each of a pixel's axes.
	pub counts: UVec2,
	/// How far apart the outermost samples are along each axis, in pixels, so each lands near the middle of a cell of its own.
	pub spreads: DVec2,
	/// For pixels spanning more cells than they sample, how much less an average of them all would deviate from the field's mean than the samples' average does.
	pub deviation_scale: f64,
}

impl FieldSampling {
	/// The sampling of a render with its pixels placed in the effect space by `pixels_to_effect`.
	pub fn new(pixels_to_effect: DAffine2) -> Self {
		let origin = pixels_to_effect.translation;
		let origin_cell = origin.floor();
		let pixel_axes = pixels_to_effect.matrix2;

		// A pixel spanning a cell give or take rounding takes one sample
		let spans = DVec2::new(pixel_axes.x_axis.length(), pixel_axes.y_axis.length());
		let counts = spans.map(|span| (span - 1e-3).ceil().clamp(1., MAX_FIELD_SAMPLES_PER_AXIS as f64));
		let spread = |span: f64, count: f64| if count > 1. { (span - 1.) / span * count / (count - 1.) } else { 0. };

		Self {
			origin_cell: origin_cell.as_ivec2(),
			origin_fraction: origin - origin_cell,
			pixel_axes,
			counts: counts.as_uvec2(),
			spreads: DVec2::new(spread(spans.x, counts.x), spread(spans.y, counts.y)),
			deviation_scale: (counts / spans).min(DVec2::ONE).element_product().sqrt(),
		}
	}

	/// The cell under the point `offset` pixels from the middle of the pixel at `pixel` (its column and row).
	fn cell_at(&self, pixel: [usize; 2], offset: DVec2) -> IVec2 {
		let position = DVec2::new(pixel[0] as f64, pixel[1] as f64) + 0.5 + offset;
		self.origin_cell.wrapping_add((self.origin_fraction + self.pixel_axes * position).floor().as_ivec2())
	}

	/// The cell under the middle of the pixel at `pixel`.
	pub fn center_cell(&self, pixel: [usize; 2]) -> IVec2 {
		self.cell_at(pixel, DVec2::ZERO)
	}

	/// The cells the pixel at `pixel` samples, row by row.
	pub fn sample_cells(&self, pixel: [usize; 2]) -> impl Iterator<Item = IVec2> + '_ {
		let place = |index: u32, count: u32, spread: f64| ((index as f64 + 0.5) / count as f64 - 0.5) * spread;
		(0..self.counts.y)
			.flat_map(move |row| (0..self.counts.x).map(move |column| self.cell_at(pixel, DVec2::new(place(column, self.counts.x, self.spreads.x), place(row, self.counts.y, self.spreads.y)))))
	}
}

/// PCG3D from Jarzynski and Olano's "Hash Functions for GPU Rendering", which spreads every input bit across the result.
pub fn pcg3d(input: [u32; 3]) -> [u32; 3] {
	let mix = |[x, y, z]: [u32; 3]| {
		let x = x.wrapping_add(y.wrapping_mul(z));
		let y = y.wrapping_add(z.wrapping_mul(x));
		let z = z.wrapping_add(x.wrapping_mul(y));
		[x, y, z]
	};

	let v = mix(input.map(|value| value.wrapping_mul(1_664_525).wrapping_add(1_013_904_223)));
	mix(v.map(|value| value ^ (value >> 16)))
}

/// Values strictly between 0 and 1 from the top 23 bits of a hash, which an f32 holds exactly with the half added.
pub fn unit_interval(hash: u32) -> f32 {
	((hash >> 9) as f32 + 0.5) / (1_u32 << 23) as f32
}

/// The three random values one field of the `seed` holds at a cell of the effect space.
pub fn field_values(cell: IVec2, seed: u32) -> [f32; 3] {
	pcg3d([cell.x as u32, cell.y as u32, seed]).map(unit_interval)
}
