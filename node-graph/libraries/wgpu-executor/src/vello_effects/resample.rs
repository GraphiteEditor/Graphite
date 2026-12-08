//! Records the passes that resample an item's content from elsewhere than nearby. Their shaders are in `vello_resample.wgsl`.

use super::{PARAMETER_TAPS, Parameters, PassRecorder};
use glam::DAffine2;
use graphic_types::resampling::{RadialBlur, RadialBlurMethod};
use raster_kernels::resample_kernels::MotionBlurShear;

impl PassRecorder<'_> {
	/// `texture` smeared along the motion blur's line by its two shears around a box, in linear light if `linear`, matching the CPU's `motion_blurred`.
	pub(super) fn motion_blur(&mut self, texture: wgpu::Texture, shear: &MotionBlurShear, linear: bool) -> wgpu::Texture {
		let [start, end] = shear.box_span();
		let mut taps = [[0.; 4]; PARAMETER_TAPS];
		taps[0] = [start as f32, end as f32, shear.stride() as f32, 0.];
		let parameters = Parameters {
			values: [shear.slope as f32, shear.phase as f32, if shear.vertical { 1. } else { 0. }, 0.],
			taps,
			..Default::default()
		};

		self.in_light(texture, linear, |recorder, mut texture| {
			for entry_point in ["motion_shear", "motion_box", "motion_unshear"] {
				let next = recorder.run(entry_point, texture.format(), recorder.size, &texture, None, None, parameters);
				recorder.replace(&mut texture, next);
			}
			texture
		})
	}

	/// `texture` blurred along the radial blur's arcs or lines, in the effect space that `effect_to_pixels` places on the texture's pixels, in linear light if `linear`, matching the CPU's `radial_blurred`.
	pub(super) fn radial_blur(&mut self, texture: wgpu::Texture, blur: &RadialBlur, effect_to_pixels: DAffine2, linear: bool) -> wgpu::Texture {
		// The shader measures offsets from the center, placed here in double precision, since positions can lie far from the effect space's origin
		let center_to_pixels = effect_to_pixels * DAffine2::from_translation(blur.center);
		let to_center = center_to_pixels.inverse().to_cols_array().map(|value| value as f32);
		let from_center = center_to_pixels.to_cols_array().map(|value| value as f32);

		let mut taps = [[0.; 4]; PARAMETER_TAPS];
		taps[0] = [to_center[0], to_center[1], to_center[2], to_center[3]];
		taps[1] = [to_center[4], to_center[5], from_center[0], from_center[1]];
		taps[2] = [from_center[2], from_center[3], from_center[4], from_center[5]];
		let pixels_per_length = effect_to_pixels.matrix2.determinant().abs().sqrt();
		let parameters = Parameters {
			values: [blur.extent as f32, if blur.method == RadialBlurMethod::Zoom { 1. } else { 0. }, pixels_per_length as f32, 0.],
			taps,
			..Default::default()
		};

		self.in_light(texture, linear, |recorder, mut texture| {
			let blurred = recorder.run("radial_blur", texture.format(), recorder.size, &texture, None, None, parameters);
			recorder.replace(&mut texture, blurred);
			texture
		})
	}
}
