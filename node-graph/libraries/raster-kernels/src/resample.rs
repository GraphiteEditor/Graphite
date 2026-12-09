//! The kernels of the effects that resample the content from elsewhere than nearby, like blurs along lines and arcs,
//! on the content's premultiplied image, as the effects' passes work with it. Their shared helpers in `wgsl/resample.wgsl` read the input past its edges as transparency.

use crate::{RasterKernel, Wgsl, gpu_params};
use glam::DAffine2;
use graphic_types::resampling::{MotionBlurShear, RadialBlur, RadialBlurMethod};

/// A resampling kernel's source preceded by the helpers the resampling passes share.
fn with_resampling(kernel: &str) -> String {
	format!("{}\n{kernel}", include_str!("wgsl/resample.wgsl"))
}

gpu_params! {
	/// One of the three passes of a motion blur (see [`MotionBlurShear`]): the shear for `stage` 0, the box along the line for 1, and the shear back for 2.
	#[derive(Clone)]
	pub struct MotionBlurPass {
		pub stage: u32,
		pub vertical: bool,
		pub slope: f32,
		pub phase: f32,
		pub box_start: f32,
		pub box_end: f32,
		pub stride: f32,
	}
}

impl MotionBlurPass {
	/// The three passes of the motion blur the `shear` describes, in order.
	pub fn passes(shear: &MotionBlurShear) -> [Self; 3] {
		let [box_start, box_end] = shear.box_span();
		[0, 1, 2].map(|stage| Self {
			stage,
			vertical: shear.vertical,
			slope: shear.slope as f32,
			phase: shear.phase as f32,
			box_start: box_start as f32,
			box_end: box_end as f32,
			stride: shear.stride() as f32,
		})
	}
}

impl RasterKernel for MotionBlurPass {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_resampling(include_str!("wgsl/resample_motion.wgsl")))
	}
}

gpu_params! {
	/// A radial blur along arcs about its center, or along lines through it for a `zoom`, spanning its `extent`, sampled up to `texels_per_length` texels per unit of its circle's space.
	/// `to_circle` carries texel positions into the circle's space measured from its center, and `from_circle` carries them back, each as the columns of an affine map.
	#[derive(Clone)]
	pub struct RadialBlurPass {
		pub extent: f32,
		pub zoom: bool,
		pub texels_per_length: f32,
		pub to_circle: [f32; 6],
		pub from_circle: [f32; 6],
	}
}

impl RadialBlurPass {
	/// The pass of the radial `blur`, with `effect_to_pixels` placing its effect space on the texels.
	pub fn new(blur: &RadialBlur, effect_to_pixels: DAffine2) -> Self {
		// The maps are placed here in double precision, since positions can lie far from the effect space's origin
		let circle_to_pixels = effect_to_pixels * blur.transform;
		let pixels_per_length = effect_to_pixels.matrix2.determinant().abs().sqrt() * blur.longest_stretch();

		Self {
			extent: blur.extent as f32,
			zoom: blur.method == RadialBlurMethod::Zoom,
			texels_per_length: pixels_per_length as f32,
			to_circle: circle_to_pixels.inverse().to_cols_array().map(|value| value as f32),
			from_circle: circle_to_pixels.to_cols_array().map(|value| value as f32),
		}
	}
}

impl RasterKernel for RadialBlurPass {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_resampling(include_str!("wgsl/resample_radial.wgsl")))
	}
}
