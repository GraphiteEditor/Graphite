//! The effects that resample the content from elsewhere than nearby, like blurs along lines and arcs and warps.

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

/// Turns the input graphics around the center of a circle, the most at the center and none at its edge.
#[node_macro::node(category("Raster: Filter"), path(blending_nodes::distortions))]
fn twirl<T: ApplyEffect>(
	_: impl Ctx,
	/// The content to turn.
	#[implementations(Raster<CPU>, Graphic, Vector, Raster<GPU>, Color, Gradient, String)]
	content: Item<T>,
	/// How far the center turns, clockwise for a positive angle.
	#[unit("°")]
	#[range]
	#[soft(-999..999)]
	#[default(50.)]
	angle: Item<f64>,
	/// Places the circle the content turns within, measured from the origin of the content's local coordinate space, which stretching, turning, or slanting makes an ellipse. By default, it's a circle 500 px across centered at (250, 250).
	#[unit(" px")]
	#[default(250., 250., 500., 500.)]
	transform: Item<DAffine2>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = EffectOperation::Twirl {
		angle: *angle.element(),
		transform: *transform.element(),
	};
	apply_effect(content, operation, pipeline)
}

/// Squeezes the input graphics toward the center of a circle, or pushes them out from it.
#[node_macro::node(category("Raster: Filter"), path(blending_nodes::distortions))]
fn pinch<T: ApplyEffect>(
	_: impl Ctx,
	/// The content to squeeze.
	#[implementations(Raster<CPU>, Graphic, Vector, Raster<GPU>, Color, Gradient, String)]
	content: Item<T>,
	/// How strongly the content squeezes toward the center, or pushes out from it when negative. Past 100% either way, it grows stronger until the content folds over.
	#[unit("%")]
	#[range]
	#[soft(-100..100)]
	#[default(50.)]
	amount: Item<f64>,
	/// Places the circle the content squeezes within, measured from the origin of the content's local coordinate space, which stretching, turning, or slanting makes an ellipse. By default, it's a circle 500 px across centered at (250, 250).
	#[unit(" px")]
	#[default(250., 250., 500., 500.)]
	transform: Item<DAffine2>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = EffectOperation::Pinch {
		amount: *amount.element(),
		transform: *transform.element(),
	};
	apply_effect(content, operation, pipeline)
}

/// Bulges the input graphics out from the center of a circle, as if wrapped around a ball or an upright cylinder, or sinks them.
#[node_macro::node(category("Raster: Filter"), path(blending_nodes::distortions))]
fn spherize<T: ApplyEffect>(
	_: impl Ctx,
	/// The content to bulge.
	#[implementations(Raster<CPU>, Graphic, Vector, Raster<GPU>, Color, Gradient, String)]
	content: Item<T>,
	/// How strongly the content bulges out, or sinks in when negative. Past 100% either way, it grows stronger until the content folds over.
	#[unit("%")]
	#[range]
	#[soft(-100..100)]
	#[default(100.)]
	amount: Item<f64>,
	/// Bulges the content only across, as if wrapped around an upright cylinder, rather than both ways around a ball.
	cylindrical: Item<bool>,
	/// Places the circle the content bulges within, measured from the origin of the content's local coordinate space, which stretching, turning, or slanting makes an ellipse. By default, it's a circle 500 px across centered at (250, 250).
	///
	/// When cylindrical, the content bends as if wrapped around a cylinder as wide as the circle, within a band that runs on endlessly along it. Turning the transform turns the cylinder.
	#[unit(" px")]
	#[default(250., 250., 500., 500.)]
	transform: Item<DAffine2>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = EffectOperation::Spherize {
		amount: *amount.element(),
		cylindrical: *cylindrical.element(),
		transform: *transform.element(),
	};
	apply_effect(content, operation, pipeline)
}

/// Wraps the input graphics within a square around its center, or unwraps them, clearing everything outside the square.
#[node_macro::node(category("Raster: Filter"), path(blending_nodes::distortions))]
fn polar_coordinates<T: ApplyEffect>(
	_: impl Ctx,
	/// The content to wrap.
	#[implementations(Raster<CPU>, Graphic, Vector, Raster<GPU>, Color, Gradient, String)]
	content: Item<T>,
	/// Unwraps the content from around the square's center. Unchecked, the content wraps around the center, the square's top edge gathering there and its bottom edge running around the circle within it.
	inverse: Item<bool>,
	/// Places the square the content wraps within, measured from the origin of the content's local coordinate space. The seam where its left and right edges meet runs straight up from its center. By default, it's a square 500 px across centered at (250, 250).
	#[unit(" px")]
	#[default(250., 250., 500., 500.)]
	transform: Item<DAffine2>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = EffectOperation::PolarCoordinates {
		inverse: *inverse.element(),
		transform: *transform.element(),
	};
	apply_effect(content, operation, pipeline)
}
