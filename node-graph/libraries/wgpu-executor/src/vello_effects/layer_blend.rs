//! The GPU pass blending a layer by a mode Vello's layers lack, onto what lies beneath it, matching the CPU's `blend_layer_pixel` and SVG's layers built from native compositing.

use super::{Parameters, PassRecorder, WORKING_FORMAT};
use core_types::blending::BlendMode;
use vello_gpu::kurbo::Affine;

impl PassRecorder<'_> {
	/// Blends onto the scene's `backdrop` each layer's image in `results` whose mode reads what lies beneath (see [`BlendMode::reads_backdrop`]), and the `content` one if it reads it at its fill,
	/// leaving what it then draws normally. The `fill` moves only the content toward its mode's neutral color (see [`BlendMode::fill_moves_layer_toward_neutral`]). Without a backdrop, nothing lies beneath.
	pub(super) fn blend_onto_backdrop(&mut self, backdrop: Option<(&wgpu::Texture, Affine)>, fill: f32, content: Option<usize>, results: &mut [(wgpu::Texture, BlendMode)]) {
		for (index, (image, blend_mode)) in results.iter_mut().enumerate() {
			let holds_content = Some(index) == content;
			if !holds_content && !blend_mode.reads_backdrop() {
				continue;
			}
			let strength = if holds_content && blend_mode.fill_moves_layer_toward_neutral() { fill } else { 1. };

			match backdrop {
				Some((backdrop, placement)) => {
					let placed = Parameters::placed_in_backdrop(placement);
					let [x, y, ..] = placed.values;
					let parameters = Parameters {
						values: [x, y, *blend_mode as u32 as f32, strength],
						..placed
					};
					let blended = self.run("blend_onto_backdrop", WORKING_FORMAT, self.size, backdrop, Some(image), None, parameters);
					self.replace(image, blended);
				}
				// Over nothing, the layer shows as it is, faded by a fill it would otherwise move toward neutral
				None if strength < 1. => {
					let faded = self.scale(image, strength);
					self.replace(image, faded);
				}
				None => {}
			}

			*blend_mode = BlendMode::Normal;
		}
	}
}
