//! Records the envelope warp's pass, with its shaders in `vello_envelope.wgsl`.

use super::resample::frame_taps;
use super::{EffectPasses, PARAMETER_TAPS, Parameters, PassRecorder};
use graphic_types::resampling::{EffectFrame, EnvelopeTessellation};

/// The first tap holding the tessellation, after the square and how its edge fades.
const TESSELLATION_TAPS: usize = 5;

/// The tap array holding the warp's square where the frame warps read it, with how far its edge fades each way and how far a texel reaches along its sides in `taps[4]`, then its tessellation
/// where the envelope shaders read it: the patch's control points two to a tap, how far its edge fades across its sides in the texels and which sides it reaches, and where its parameters read the content.
fn envelope_taps(square: &EffectFrame, tessellation: &EnvelopeTessellation) -> [[f32; 4]; PARAMETER_TAPS] {
	let mut taps = frame_taps(square);
	let (half_fade, extent) = (tessellation.half_fade.as_vec2(), square.pixel_extent().as_vec2());
	taps[4] = [half_fade.x, half_fade.y, extent.x, extent.y];

	for (tap, [first, second]) in taps[TESSELLATION_TAPS..].iter_mut().zip(tessellation.patch.0.as_flattened().as_chunks::<2>().0) {
		*tap = [first.x, first.y, second.x, second.y].map(|value| value as f32);
	}

	let sides = (0..4).filter(|&side| tessellation.sides[side]).map(|side| 1 << side).sum::<u32>();
	let [a, b, c, d, e, f] = tessellation.source.to_cols_array().map(|value| value as f32);
	taps[TESSELLATION_TAPS + 8] = [tessellation.fringe.x as f32, tessellation.fringe.y as f32, sides as f32, 0.];
	taps[TESSELLATION_TAPS + 9] = [a, b, c, d];
	taps[TESSELLATION_TAPS + 10] = [e, f, tessellation.cells[0] as f32, tessellation.cells[1] as f32];
	taps
}

impl PassRecorder<'_> {
	/// `texture` with the content within its `square` carried through the warp's `tessellation` (made for this recorder's size), and all else cleared, matching the CPU's `EnvelopeRasterizer`.
	pub(super) fn envelope_warp(&mut self, texture: wgpu::Texture, square: &EffectFrame, tessellation: &EnvelopeTessellation) -> wgpu::Texture {
		let parameters = Parameters {
			values: [tessellation.source.matrix2.determinant().signum() as f32, 0., 0., 0.],
			taps: envelope_taps(square, tessellation),
			..Default::default()
		};

		// Six corners for each quad of the fringe along the sides and past the corners, and for each cell's two triangles
		let [columns, rows] = tessellation.cells;
		let vertices = 12 * (columns + rows) + 24 + 6 * columns * rows;

		let format = texture.format();
		let warped = self.textures.acquire(self.device, self.size, format);
		let view = |texture: &wgpu::Texture| texture.create_view(&wgpu::TextureViewDescriptor::default());
		let reading = self.passes.bind_group(self.device, self.size, &view(&texture), None, None, parameters);
		let mesh = (self.passes).pipeline_with(self.device, "envelope_vertex", "envelope_warp", format, Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING));

		// The triangles painting over each other from clear, the second time over drawing those where the patch turns over on top of the rest
		EffectPasses::draw(&mut self.encoder, "envelope_warp", &view(&warped), &reading, &[(&mesh, vertices, 2)]);

		self.textures.release(texture);
		warped
	}
}
