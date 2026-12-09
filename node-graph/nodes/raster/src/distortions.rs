//! The effects that resample the content from elsewhere than nearby, like blurs along lines and arcs.

use crate::effects::{ApplyEffect, apply_effect};
use crate::raster_kernel::raster_kernel_pipeline;
use core_types::list::Item;
use core_types::{Color, Ctx, Interrupt};
use glam::DAffine2;
use graphic_types::raster_types::{CPU, GPU, Raster};
use graphic_types::{EffectOperation, Graphic, RadialBlurMethod, Vector};
use vector_types::Gradient;
use wgpu_executor::WgpuPipelineCache;

/// Smears the input graphics along a line, as if they moved while being captured.
#[node_macro::node(category("Raster: Filter"), path(blending_nodes::distortions))]
fn motion_blur<T: ApplyEffect>(
	_: impl Ctx,
	/// The content to smear.
	#[implementations(Raster<CPU>, Graphic, Vector, Raster<GPU>, Color, Gradient, String)]
	content: Item<T>,
	/// The direction of the line each point is smeared along, counterclockwise from the right. Opposite directions smear alike.
	#[unit("°")]
	#[range]
	#[soft(-90..90)]
	angle: Item<f64>,
	/// How long the line each point is smeared along is. Negative distances smear like positive ones.
	#[unit(" px")]
	#[range]
	#[soft(0..250)]
	#[default(10.)]
	distance: Item<f64>,
	/// Opt to incorrectly blend the colors in gamma space for compatibility with the results from other software.
	gamma: Item<bool>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = EffectOperation::MotionBlur {
		angle: *angle.element(),
		distance: *distance.element(),
		gamma: *gamma.element(),
	};
	apply_effect(content, operation, pipeline)
}

/// Smears the input graphics along circles around a center, or along lines through it.
#[node_macro::node(category("Raster: Filter"), path(blending_nodes::distortions), version(2))]
fn radial_blur<T: ApplyEffect>(
	_: impl Ctx,
	/// The content to smear.
	#[implementations(Raster<CPU>, Graphic, Vector, Raster<GPU>, Color, Gradient, String)]
	content: Item<T>,
	/// Whether the content spins around the center or zooms toward it.
	method: Item<RadialBlurMethod>,
	/// How far the content smears: the degrees each point spins through, or for a zoom, twice the percentage of its distance from the center that it smears across.
	#[range]
	#[hard(0..360)]
	#[soft(..100)]
	#[default(10.)]
	amount: Item<f64>,
	/// Places the circle the content spins along, with the center it spins around or zooms toward, measured from the origin of the content's local coordinate space. By default, it's a circle 500 px across centered at (250, 250).
	///
	/// Stretching, turning, or slanting the circle makes a spin follow ellipses rather than circles. Its size changes nothing, and a zoom only uses its center.
	#[unit(" px")]
	#[default(250., 250., 500., 500.)]
	transform: Item<DAffine2>,
	/// Opt to incorrectly blend the colors in gamma space for compatibility with the results from other software.
	gamma: Item<bool>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = EffectOperation::RadialBlur {
		method: *method.element(),
		amount: *amount.element(),
		transform: *transform.element(),
		gamma: *gamma.element(),
	};
	apply_effect(content, operation, pipeline)
}
