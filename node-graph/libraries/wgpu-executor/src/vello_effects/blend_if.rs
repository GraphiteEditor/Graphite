//! Blend If's GPU passes, which fade the content by its own colors and every layer by the colors of what lies beneath, matching the CPU's and the SVG filters' weights.

use super::{COVERAGE_FORMAT, PARAMETER_TAPS, Parameters, PassRecorder, WORKING_FORMAT};
use core_types::blending::BlendMode;
use graphic_types::blend_if::ChannelRanges;
use vello_gpu::kurbo::Affine;

/// The ranges in the shader's first four taps, gray, red, green, and blue, each its falloff start, range start, range end, and falloff end from 0 to 1.
fn range_taps(ranges: &ChannelRanges) -> [[f32; 4]; PARAMETER_TAPS] {
	let mut taps = [[0.; 4]; PARAMETER_TAPS];
	for (tap, (_, range)) in taps.iter_mut().zip(ranges.channels()) {
		*tap = [range.falloff_start, range.range_start, range.range_end, range.falloff_end].map(|percent| (percent / 100.) as f32);
	}
	taps
}

impl PassRecorder<'_> {
	/// Fades the content's image (`filled`, or a copy of `full` if the fill fades nothing) by how strongly the `ranges` show the colors of `full`.
	/// Returns that weight times the `weight` so far, which the knockouts hide what's beneath behind.
	pub(super) fn blend_if_content(&mut self, ranges: &ChannelRanges, full: &wgpu::Texture, filled: &mut Option<wgpu::Texture>, weight: Option<wgpu::Texture>) -> wgpu::Texture {
		let parameters = Parameters {
			taps: range_taps(ranges),
			..Default::default()
		};
		let shown = self.run("blend_if_content_weight", COVERAGE_FORMAT, self.size, full, None, None, parameters);

		let faded = self.run("blend_if_fade", WORKING_FORMAT, self.size, filled.as_ref().unwrap_or(full), Some(&shown), None, Parameters::default());
		self.replace_or_fill(filled, faded);

		let Some(weight) = weight else { return shown };
		let combined = self.run("blend_if_fade", COVERAGE_FORMAT, self.size, &weight, Some(&shown), None, Parameters::default());
		self.textures.release(weight);
		self.textures.release(shown);
		combined
	}

	/// Fades each layer's image in `results` by how strongly the `underlying` ranges, which multiply, show what lies beneath each pixel in the scene's `backdrop`.
	/// The backdrop's placement maps the layers' pixels into it.
	pub(super) fn blend_if_underlying(&mut self, underlying: &[ChannelRanges], (backdrop, placement): (&wgpu::Texture, Affine), results: &mut [(wgpu::Texture, BlendMode)]) {
		let placed = Parameters::placed_in_backdrop(placement);
		let [x, y, ..] = placed.values;

		// Each range multiplies the weight before it, and the last eases it to full where nothing lies beneath
		let mut weight: Option<wgpu::Texture> = None;
		for (index, ranges) in underlying.iter().enumerate() {
			let flag = |set: bool| if set { 1. } else { 0. };
			let parameters = Parameters {
				values: [x, y, flag(weight.is_some()), flag(index + 1 == underlying.len())],
				taps: range_taps(ranges),
				..placed
			};
			let next = self.run("blend_if_underlying_weight", COVERAGE_FORMAT, self.size, backdrop, weight.as_ref(), None, parameters);
			self.replace_or_fill(&mut weight, next);
		}
		let Some(weight) = weight else { return };

		for (image, _) in results {
			let faded = self.run("blend_if_fade", WORKING_FORMAT, self.size, image, Some(&weight), None, Parameters::default());
			self.replace(image, faded);
		}
		self.textures.release(weight);
	}
}
