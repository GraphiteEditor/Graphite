//! Records the passes that resample an item's content from elsewhere than nearby. Their shaders are in `vello_resample.wgsl`.

use super::{PARAMETER_TAPS, Parameters, PassRecorder};
use glam::DAffine2;
use graphic_types::resampling::{EffectFrame, FrameWarp, RadialBlur, RadialBlurMethod};
use raster_kernels::resample_kernels::MotionBlurShear;

/// The tap array holding the frame's maps between the texture and its local space, and half its size, where the resampling shaders read them.
fn frame_taps(frame: &EffectFrame) -> [[f32; 4]; PARAMETER_TAPS] {
	let to_local = frame.pixels_to_local().to_cols_array().map(|value| value as f32);
	let to_pixels = frame.local_to_pixels().to_cols_array().map(|value| value as f32);
	let half = (frame.size / 2.).as_vec2();

	let mut taps = [[0.; 4]; PARAMETER_TAPS];
	taps[0] = [to_local[0], to_local[1], to_local[2], to_local[3]];
	taps[1] = [to_local[4], to_local[5], to_pixels[0], to_pixels[1]];
	taps[2] = [to_pixels[2], to_pixels[3], to_pixels[4], to_pixels[5]];
	taps[3] = [half.x, half.y, 0., 0.];
	taps
}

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
		// The shader measures offsets from the center in the circle's space, placed here in double precision, since positions can lie far from the effect space's origin
		let circle_to_pixels = effect_to_pixels * blur.transform;
		let to_circle = circle_to_pixels.inverse().to_cols_array().map(|value| value as f32);
		let from_circle = circle_to_pixels.to_cols_array().map(|value| value as f32);

		let mut taps = [[0.; 4]; PARAMETER_TAPS];
		taps[0] = [to_circle[0], to_circle[1], to_circle[2], to_circle[3]];
		taps[1] = [to_circle[4], to_circle[5], from_circle[0], from_circle[1]];
		taps[2] = [from_circle[2], from_circle[3], from_circle[4], from_circle[5]];

		// An arc in the circle's space spans at most this many pixels for each of its units, as the CPU's `RadialBlur::sample_count` measures it
		let pixels_per_length = effect_to_pixels.matrix2.determinant().abs().sqrt() * blur.longest_stretch();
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

	/// `texture` warped relative to the `frame`, matching the CPU's `frame_warped`.
	pub(super) fn frame_warp(&mut self, texture: wgpu::Texture, warp: &FrameWarp, frame: &EffectFrame) -> wgpu::Texture {
		let [kind, setting, extra] = warp.shader_parameters();
		let mut taps = frame_taps(frame);
		let (half_pixel, pixel_extent) = (frame.half_pixel().as_vec2(), frame.pixel_extent().as_vec2());
		taps[4] = [half_pixel.x, half_pixel.y, pixel_extent.x, pixel_extent.y];
		let parameters = Parameters {
			values: [kind, setting, extra, 0.],
			taps,
			..Default::default()
		};

		let warped = self.run("frame_warp", texture.format(), self.size, &texture, None, None, parameters);
		self.textures.release(texture);
		warped
	}
}
