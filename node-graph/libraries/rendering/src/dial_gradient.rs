//! Vello GPU's form of the dialed gradients that [`vector_types::dial_gradient`] lays out.

pub use graphic_types::vector_types::dial_gradient::{AxisCircle, CrossingSelection, PencilParameters, SvgApproximation, Wrap};
pub use graphic_types::vector_types::gradient::{LINEAR_DIALS, RADIAL_DIALS};

pub trait PencilParametersExt {
	/// The same parameters for Vello GPU's pencil gradient paint.
	fn to_vello(&self) -> vello_gpu::PencilGeometry;
}

impl PencilParametersExt for PencilParameters {
	fn to_vello(&self) -> vello_gpu::PencilGeometry {
		let circle = |circle: &AxisCircle| [circle.a as f32, circle.b as f32, circle.c as f32];

		vello_gpu::PencilGeometry {
			start: circle(&self.start),
			end: circle(&self.end),
			selection: match self.selection {
				CrossingSelection::SameSideAs { radical_x } => vello_gpu::PencilSelection::SameSideAs { radical_x: radical_x as f32 },
				CrossingSelection::OnArc { quadratic } => vello_gpu::PencilSelection::OnArc {
					quadratic: quadratic.map(|coefficient| coefficient as f32),
				},
			},
			wrap: self.wrap.map(|wrap| vello_gpu::PencilWrap {
				reference_x: wrap.reference_x as f32,
				band_side: wrap.band_side as f32,
				t: wrap.t as f32,
			}),
			t_scale: self.t_scale as f32,
			t_offset: self.t_offset as f32,
		}
	}
}
