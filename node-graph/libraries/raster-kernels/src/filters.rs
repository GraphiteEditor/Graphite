//! The kernels of the pixel filters, which read the pixels around each one of the content's premultiplied gamma-encoded image, as the effects' passes work with.
//! Their taps, each a shift in texels with its weights, are a lookup table so a kernel of any size runs in passes of up to [`MAX_TAPS_PER_PASS`].

use crate::{Lut1d, RasterKernel, Wgsl, gpu_params};
use core_types::Color;
use graphic_types::filters::FieldSampling;

/// The most taps one pass of a filter reads, the most entries a lookup table holds, beyond which further passes add to the sums of those before.
pub const MAX_TAPS_PER_PASS: usize = 4096;

/// The `taps` (each a shift in texels and two weights) as the lookup table a filter's pass reads, holding an unweighted one where there are none since a table can't be empty.
pub fn taps_table(taps: &[[f32; 4]]) -> Lut1d {
	match taps.is_empty() {
		true => Lut1d(vec![Color::TRANSPARENT]),
		false => Lut1d(taps.iter().map(|&[x, y, z, w]| Color::from_rgbaf32_unchecked(x, y, z, w)).collect()),
	}
}

/// A kernel's source preceded by the helpers the filters share for reading their taps and colors.
fn with_taps(kernel: &str) -> String {
	format!("{}\n{kernel}", include_str!("wgsl/filter_taps.wgsl"))
}

gpu_params! {
	/// Each texel's straight color as the filters read it, with an alpha of 1 where there is one: its own if the full-strength content (input 1) covers it at least `least_alpha`,
	/// otherwise that of the first such texel among the first `count` of the `taps`, or failing that (in the `last` pass) its own. A pass that will `accumulate` keeps what earlier ones found (input 2).
	#[derive(Clone)]
	pub struct VisibleColors {
		pub least_alpha: f32,
		pub count: u32,
		pub accumulate: bool,
		pub last: bool,
		pub taps: Lut1d,
	}
}

impl RasterKernel for VisibleColors {
	const INPUTS: usize = 3;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_taps(include_str!("wgsl/filter_visible_colors.wgsl")))
	}
}

gpu_params! {
	/// The content composited over an opaque gray of level `gray`, which a matted filter reads.
	#[derive(Clone)]
	pub struct MatteColors {
		pub gray: f32,
	}
}

impl RasterKernel for MatteColors {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/filter_matte_colors.wgsl"))
	}
}

gpu_params! {
	/// The weighted sum of the opaque colors (input 0) read the first `count` of the `taps` away, raised by the `offset` and clamped in the `last` pass,
	/// reading beyond the edges nothing or with `beyond` at or above 0 the gray of that level. A pass that will `accumulate` adds to the sums before it (input 1).
	#[derive(Clone)]
	pub struct ConvolveTaps {
		pub offset: f32,
		pub beyond: f32,
		pub count: u32,
		pub accumulate: bool,
		pub last: bool,
		pub taps: Lut1d,
	}
}

impl RasterKernel for ConvolveTaps {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_taps(include_str!("wgsl/filter_convolve_taps.wgsl")))
	}
}

gpu_params! {
	/// Every channel of the texels (input 0) read the first `count` of the `taps` away, each weighted by its z, with none beyond the edges, clamped in the `last` pass.
	/// A pass that will `accumulate` adds to the sums before it (input 1).
	#[derive(Clone)]
	pub struct SumTaps {
		pub count: u32,
		pub accumulate: bool,
		pub last: bool,
		pub taps: Lut1d,
	}
}

impl RasterKernel for SumTaps {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_taps(include_str!("wgsl/filter_sum_taps.wgsl")))
	}
}

gpu_params! {
	/// Filtered opaque colors (input 0) given the image's coverage (input 1): premultiplied by it, or with `gray` at or above 0, lifted off the gray of that level they were filtered over.
	#[derive(Clone)]
	pub struct Uncover {
		pub gray: f32,
	}
}

impl RasterKernel for Uncover {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/filter_uncover.wgsl"))
	}
}

gpu_params! {
	/// Each texel's share of the full-strength content's coverage (input 1) that the faded fill (input 0) left.
	#[derive(Clone)]
	pub struct FillShares {}
}

impl RasterKernel for FillShares {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/filter_fill_shares.wgsl"))
	}
}

gpu_params! {
	/// The fill's filtered colors (input 0) at the coverage of the full-strength content's filtered result (input 1) scaled by each texel's share of it (input 2),
	/// for a filter that sharpens the coverage, which a fill fades the result of rather than the input.
	#[derive(Clone)]
	pub struct FadedByShares {}
}

impl RasterKernel for FadedByShares {
	const INPUTS: usize = 3;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/filter_faded_by_shares.wgsl"))
	}
}

gpu_params! {
	/// For PSD interop, each channel of the colors matted over white darkened by the length of its Sobel gradient, read beyond the edges as white,
	/// from the first `count` of the `taps`, each its shift in texels with its weights across and down.
	#[derive(Clone)]
	pub struct FindEdges {
		pub count: u32,
		pub taps: Lut1d,
	}
}

impl RasterKernel for FindEdges {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_taps(include_str!("wgsl/filter_find_edges.wgsl")))
	}
}

/// A neighborhood kernel's source preceded by the helpers the neighborhood passes share.
fn with_neighborhood(kernel: &str) -> String {
	format!("{}\n{kernel}", include_str!("wgsl/filter_neighborhood.wgsl"))
}

gpu_params! {
	/// The colors and coverage a neighborhood `maximum` or minimum works on: the straight colors of covered texels for the maximum, or the colors matted over white for the minimum.
	#[derive(Clone)]
	pub struct NeighborhoodPrepare {
		pub maximum: bool,
	}
}

impl RasterKernel for NeighborhoodPrepare {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_neighborhood(include_str!("wgsl/filter_neighborhood_prepare.wgsl")))
	}
}

gpu_params! {
	/// The extremes over `distance` texels each way along x, or y if `vertical`, read one by one: the colors' `maximum` or minimum, and the opposite of the coverages.
	#[derive(Clone)]
	pub struct NeighborhoodExtreme {
		pub distance: i32,
		pub vertical: bool,
		pub maximum: bool,
	}
}

impl RasterKernel for NeighborhoodExtreme {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_neighborhood(include_str!("wgsl/filter_neighborhood_extreme.wgsl")))
	}
}

gpu_params! {
	/// The extremes widened by `distance` texels each way along x, or y if `vertical`, from the two windows that far to either side.
	#[derive(Clone)]
	pub struct NeighborhoodWiden {
		pub distance: i32,
		pub vertical: bool,
		pub maximum: bool,
	}
}

impl RasterKernel for NeighborhoodWiden {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_neighborhood(include_str!("wgsl/filter_neighborhood_widen.wgsl")))
	}
}

gpu_params! {
	/// The extremes (input 0) back as premultiplied colors, mixed toward those of the next whole radius (input 1) by the `fraction`.
	#[derive(Clone)]
	pub struct NeighborhoodFinish {
		pub fraction: f32,
		pub maximum: bool,
	}
}

impl RasterKernel for NeighborhoodFinish {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_neighborhood(include_str!("wgsl/filter_neighborhood_finish.wgsl")))
	}
}

/// An unsharp kernel's source preceded by the helpers of unsharp masking.
fn with_unsharp(kernel: &str) -> String {
	format!("{}\n{kernel}", include_str!("wgsl/filter_unsharp.wgsl"))
}

gpu_params! {
	/// The straight colors of the image (input 0) made opaque where the full-strength content (input 1) covers them at least `least_alpha`, and the rest left out.
	#[derive(Clone)]
	pub struct VisibleOnly {
		pub least_alpha: f32,
	}
}

impl RasterKernel for VisibleOnly {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/filter_visible_only.wgsl"))
	}
}

gpu_params! {
	/// For PSD interop, the share of its change Edges Only makes in each channel, by the length of its Sobel gradient read on the continued colors (input 0) and the image's coverage (input 1),
	/// from the first `count` of the `taps`, each its shift in texels with its weights across and down.
	#[derive(Clone)]
	pub struct EdgeGains {
		pub count: u32,
		pub taps: Lut1d,
	}
}

impl RasterKernel for EdgeGains {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(format!("{}\n{}", include_str!("wgsl/filter_unsharp.wgsl"), with_taps(include_str!("wgsl/filter_edge_gains.wgsl"))))
	}
}

gpu_params! {
	/// What unsharp masking compares the image (input 0) against for Edges Only: its straight colors moved toward their neighbors' visible average (input 1) by their edge gains (input 2),
	/// or for the `coverage`, its coverage moved toward its neighbors' average.
	#[derive(Clone)]
	pub struct EdgesOnlyAverage {
		pub coverage: bool,
	}
}

impl RasterKernel for EdgesOnlyAverage {
	const INPUTS: usize = 3;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_unsharp(include_str!("wgsl/filter_edges_only_average.wgsl")))
	}
}

gpu_params! {
	/// Sharpens the straight colors and coverage of the image (input 0) against the blur of its visible colors (input 1) and of its coverage (input 2) by the `amount` and `threshold` fractions,
	/// or for a `high_pass`, keeps the colors' difference from their blur around middle gray.
	#[derive(Clone)]
	pub struct UnsharpMask {
		pub amount: f32,
		pub threshold: f32,
		pub high_pass: bool,
	}
}

impl RasterKernel for UnsharpMask {
	const INPUTS: usize = 3;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_unsharp(include_str!("wgsl/filter_unsharp_mask.wgsl")))
	}
}

gpu_params! {
	/// Where each texel reads a random field of one value per cell of the effect space, as `FieldSampling` places them, which fixes the field to the content.
	#[derive(Clone)]
	pub struct RandomFieldSampling {
		pub origin_cell_x: i32,
		pub origin_cell_y: i32,
		pub origin_fraction_x: f32,
		pub origin_fraction_y: f32,
		pub axis_x_x: f32,
		pub axis_x_y: f32,
		pub axis_y_x: f32,
		pub axis_y_y: f32,
		pub count_x: u32,
		pub count_y: u32,
		pub spread_x: f32,
		pub spread_y: f32,
	}
}

impl RandomFieldSampling {
	pub fn new(sampling: &FieldSampling) -> Self {
		Self {
			origin_cell_x: sampling.origin_cell.x,
			origin_cell_y: sampling.origin_cell.y,
			origin_fraction_x: sampling.origin_fraction.x as f32,
			origin_fraction_y: sampling.origin_fraction.y as f32,
			axis_x_x: sampling.pixel_axes.x_axis.x as f32,
			axis_x_y: sampling.pixel_axes.x_axis.y as f32,
			axis_y_x: sampling.pixel_axes.y_axis.x as f32,
			axis_y_y: sampling.pixel_axes.y_axis.y as f32,
			count_x: sampling.counts.x,
			count_y: sampling.counts.y,
			spread_x: sampling.spreads.x as f32,
			spread_y: sampling.spreads.y as f32,
		}
	}
}

/// A random field kernel's source preceded by the helpers reading the fields.
fn with_random_field(kernel: &str) -> String {
	format!("{}\n{kernel}", include_str!("wgsl/filter_random_field.wgsl"))
}

gpu_params! {
	/// Each straight color offset by noise and clamped, keeping the coverage: noise averaged over each texel's samples (`gaussian` or uniform), the same for every color if `monochromatic`,
	/// scaled by the `amount` and held within the `extent` either way, drawn from the fields of the `offsets_seed` and for Gaussian noise the `angles_seed`.
	#[derive(Clone)]
	pub struct Speckle {
		pub amount: f32,
		pub extent: f32,
		pub gaussian: bool,
		pub monochromatic: bool,
		pub offsets_seed: u32,
		pub angles_seed: u32,
		pub sampling: RandomFieldSampling,
	}
}

impl RasterKernel for Speckle {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_random_field(include_str!("wgsl/filter_speckle.wgsl")))
	}
}

gpu_params! {
	/// The content shown fully opaque by the share of each texel's samples passing the `opacity` (deviating from it less by the `deviation_scale`) where its coverage passes a random threshold,
	/// and hidden elsewhere, drawn from the field of the `seed`.
	#[derive(Clone)]
	pub struct Dissolve {
		pub opacity: f32,
		pub deviation_scale: f32,
		pub seed: u32,
		pub sampling: RandomFieldSampling,
	}
}

impl RasterKernel for Dissolve {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_random_field(include_str!("wgsl/filter_dissolve.wgsl")))
	}
}
