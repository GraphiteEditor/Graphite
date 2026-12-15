//! Carries out an item's effects on a GPU raster of its content with the kernels of `raster_kernels::effects`,
//! for the renderer drawing an effects group and for the nodes and the Eager node carrying out a raster's effects into its pixels.

use crate::WgpuPipelineCache;
use crate::raster_kernel::{MAX_FRAME_SIDE, adjust_raster, blur_raster, blur_raster_shaped, run_raster_kernel, run_raster_kernel_with_format};
use crate::shader_runtime::raster_kernel_runtime::RasterKernelInput;
use core_types::blending::BlendMode;
use core_types::list::{ATTR_EFFECTS, Item};
use core_types::ops::Convert;
use core_types::transfer_curve::TransferCurve;
use core_types::transform::Footprint;
use core_types::{ATTR_OPACITY_FILL, ATTR_TRANSFORM, Color, NodeError};
use glam::{DAffine2, DMat2, DVec2, UVec2};
use graphic_types::effects::{
	BEVEL_FOOT_FADE, bevel_light, bevel_span, contour_end_slopes, contour_gradient_span, grow_and_tent, operations_reach_around, outline_extents, shadow_offset, slope_contour_reshapes,
};
use graphic_types::masks::{FEATHER_FOOTPRINT_ALPHA, MaskMode, feather_parts, mask_density_line, mask_feather_sigma, masked_radius_blur_levels};
use graphic_types::resampling::{EffectFrame, FrameWarp, RadialBlur, warp_of};
use graphic_types::{Adjustment, BevelDirection, BevelStyle, BevelTechnique, EffectOperation, Effects, GlowFill, GlowSource, GlowTechnique, Graphic, OutlineFill};
use raster_kernels::RasterKernel;
use raster_kernels::adjustments::{leading_adjustments, preserves_alpha};
use raster_kernels::blur::{BlurShape, BlurSpace, variable_box_scale};
use raster_kernels::effects::*;
use raster_types::{CPU, GPU, Raster, Storage};
use rendering::vello_scene_builder::VelloSceneBuilder;
use rendering::{Render, RenderParams};

mod filters;
mod resample;
mod resolve;

pub use resolve::{CoarseGrid, FineGrid, RenderContent, RenderPaint, RenderPaintOver};
use resolve::{FieldKind, Fields, Replay, Resolved};
use std::cell::RefCell;

/// Blurs and spreads shorter than this, in pixels, leave no visible trace.
pub const NEGLIGIBLE_LENGTH: f64 = 0.01;

/// The most pixels a raster may grow to with the margin its effects cast into, beyond which the margin is cut short.
pub const MAX_PIXELS_WITH_MARGIN: f64 = (1 << 24) as f64;

/// The most pixels a raster rendered exactly, as [`core_types::transform::RenderQuality::Full`] asks for, may grow to with the margin its effects cast into, beyond which even it resolves them from coarser pixels.
pub const MAX_EXACT_PIXELS_WITH_MARGIN: f64 = (1 << 26) as f64;

/// The most pixels the fields of a shadow, glow, or outline reaching past the pixels resolved are cast over, as many as a view's, so a far-reaching outline costs about what the view does.
const MAX_FIELD_PIXELS: f64 = (1 << 22) as f64;

/// How many of a coarser pass's texels from an edge the smooth sampling of a distance it holds reaches across the edge,
/// beyond which the distance is taken from it rather than found among the finer pixels (see `EffectsPass::nearest_seeds`).
const NEAR_COARSE_TEXELS: f64 = 4.;

/// The raster with its effects carried out into its pixels, its coverage grown to hold what they cast past its edges, and with the effects and the fill opacity they used removed.
/// A raster without the effects attribute is returned as it is.
pub fn evaluate_raster_effects(item: Item<Raster<GPU>>, pipeline: &WgpuPipelineCache) -> Result<Item<Raster<GPU>>, NodeError> {
	evaluate_raster_effects_over(item, None, pipeline)
}

/// The raster with its effects carried out into its pixels like [`evaluate_raster_effects`], for a view whose result only matters within the `needed` bounds in the document,
/// grown by how far the effects reach. A raster covering all of those already holds everything casting into the view, so it isn't grown by a margin past its edges.
pub fn evaluate_raster_effects_over(item: Item<Raster<GPU>>, needed: Option<[DVec2; 2]>, pipeline: &WgpuPipelineCache) -> Result<Item<Raster<GPU>>, NodeError> {
	// Effects that change nothing neither take a pass nor grow the raster
	let Some(operations) = item
		.attribute::<Effects>(ATTR_EFFECTS)
		.map(|effects| effects.operations().filter(|operation| !operation.changes_nothing()).collect::<Vec<_>>())
	else {
		return Ok(item);
	};
	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let fill = item.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.) as f32;

	let (raster, attributes) = item.into_parts();
	let grows = !needed.is_some_and(|needed| covers(transform * raster.coverage(), needed));
	let raster = evaluate(&raster, transform, &operations, fill, grows, pipeline)?.unwrap_or(raster);

	Ok(without_effects(Item::from_parts(raster, attributes), transform))
}

/// The item with the effects and the fill opacity they used removed, now carried out into its pixels, keeping its `transform`.
/// Which attributes come out depends only on whether the effects attribute came in, not on what it holds.
fn without_effects(mut item: Item<Raster<GPU>>, transform: DAffine2) -> Item<Raster<GPU>> {
	item.remove_attribute::<Effects>(ATTR_EFFECTS);
	item.remove_attribute::<f64>(ATTR_OPACITY_FILL);
	item.set_attribute(ATTR_TRANSFORM, transform);
	item
}

/// Whether the parallelogram `placement` puts the unit square on covers the axis-aligned `bounds`, to within a hundredth of a unit.
pub fn covers(placement: DAffine2, bounds: [DVec2; 2]) -> bool {
	if placement.matrix2.determinant() == 0. {
		return false;
	}
	let to_unit = placement.inverse();
	let [min, max] = bounds;
	[min, DVec2::new(max.x, min.y), DVec2::new(min.x, max.y), max].into_iter().all(|corner| {
		let unit = to_unit.transform_point2(corner);
		let tolerance = 0.01 * DVec2::new(to_unit.matrix2.row(0).length(), to_unit.matrix2.row(1).length());
		unit.cmpge(-tolerance).all() && unit.cmple(DVec2::ONE + tolerance).all()
	})
}

/// The `fine` raster item, evaluated over the view, with the effects it carries resolved into its pixels from the `coarse` one, the same content evaluated with coarser pixels
/// over the view grown by how far the effects reach (see [`Resolved`]). So it keeps its own resolution and holds what casts into it from past its edges,
/// with the memory it takes bounded by the view rather than by the effects' reach.
pub fn resolve_raster_effects(fine: Item<Raster<GPU>>, coarse: &Item<Raster<GPU>>, pipeline: &WgpuPipelineCache) -> Result<Item<Raster<GPU>>, NodeError> {
	let Some(operations) = fine
		.attribute::<Effects>(ATTR_EFFECTS)
		.map(|effects| effects.operations().filter(|operation| !operation.changes_nothing()).collect::<Vec<_>>())
	else {
		return Ok(fine);
	};
	let transform: DAffine2 = fine.attribute_cloned_or_default(ATTR_TRANSFORM);
	let fill = fine.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.) as f32;
	let coarse_transform: DAffine2 = coarse.attribute_cloned_or_default(ATTR_TRANSFORM);

	let (Some(fine_grid), Some(coarse_grid)) = (RasterGrid::of(fine.element(), transform), RasterGrid::of(coarse.element(), coarse_transform)) else {
		return evaluate_raster_effects(fine, pipeline);
	};
	let executor = pipeline.executor().ok_or_else(|| NodeError::new("A GPU is required to carry out effects"))?;

	// A drawn paint lies in the raster item's own space, like a fill's, and is rendered over each grid's pixels
	let render_paint_over = |size: UVec2, content_to_pixels: DAffine2, paint: &Graphic| {
		let render_params = RenderParams::default().for_pattern();
		let mut draw = |scene: &mut VelloSceneBuilder| paint.render_to_vello(scene, DAffine2::IDENTITY, &render_params);
		let texture = executor.render_vello_raster(size, content_to_pixels, &mut draw).map_err(|error| NodeError::new(error.to_string()))?;
		Ok(Raster::<GPU>::new_gpu(texture))
	};
	let mut render_paint = |size: UVec2, fine_to_target: DAffine2, _: usize, paint: &Graphic| render_paint_over(size, fine_to_target * fine_grid.content_to_pixels, paint);

	// The content as the kernels work with it, sampled from the coarse pixels over any others, which the fine pixels are placed among by the given map
	let to_coarse = coarse_grid.document_to_pixels() * fine_grid.document_to_pixels().inverse();
	let coarse_raster = coarse.element();
	let mut render_content = |size: UVec2, fine_to_target: DAffine2| {
		let input = RasterKernelInput {
			raster: coarse_raster,
			output_to_texel: to_coarse * fine_to_target.inverse(),
		};
		// Pixels laid along a motion blur's line, longer along it than across and than the content's, average what each spans along it, as Vello's coverage does
		let along = input.output_to_texel.matrix2.x_axis;
		if along.length() > input.output_to_texel.matrix2.y_axis.length().max(1.) {
			let kernel = EffectEncodeAveraged {
				amount: 1.,
				step_x: along.x as f32,
				step_y: along.y as f32,
				count: along.length().ceil().min(MAX_LINE_SAMPLES) as u32,
			};
			return run_raster_kernel(&kernel, vec![input], size, pipeline);
		}
		run_raster_kernel(&EffectEncode { amount: 1. }, vec![input], size, pipeline)
	};

	let content = run_raster_kernel(
		&EffectEncode { amount: 1. },
		vec![RasterKernelInput {
			raster: fine.element(),
			output_to_texel: DAffine2::IDENTITY,
		}],
		fine_grid.size,
		pipeline,
	)?;
	let coarse_grid_for_effects = CoarseGrid { size: coarse_grid.size };
	let fine_grid_for_effects = FineGrid {
		content,
		lengths_to_pixels: fine_grid.lengths_to_pixels,
		content_origin: fine_grid.content_to_pixels.translation,
		frame: fine_grid.frame(transform),
		to_coarse,
		margin: 0.,
		max_pixels: MAX_FIELD_PIXELS,
		max_side: MAX_FRAME_SIDE,
		render_paint: &mut render_paint,
		render_content: &mut render_content,
	};

	let mut resolved = Resolved::new(coarse_grid_for_effects, fine_grid_for_effects, &operations, fill, pipeline)?;
	for operation in &operations {
		resolved.apply(operation)?;
	}
	let result = resolved.finish()?.with_coverage(fine.element().coverage());

	let (_, attributes) = fine.into_parts();
	Ok(without_effects(Item::from_parts(result, attributes), transform))
}

/// The pixels of a raster item, placed in the document by its `transform` and its coverage.
struct RasterGrid {
	size: UVec2,
	/// Places the unit square, onto which the pixels are spread, in the document.
	placement: DAffine2,
	/// Maps lengths in the document onto the pixels.
	lengths_to_pixels: DMat2,
	/// Maps the item's own space, where its effects' drawn paints lie, onto the pixels.
	content_to_pixels: DAffine2,
}

impl RasterGrid {
	fn of(raster: &Raster<GPU>, transform: DAffine2) -> Option<Self> {
		let size = raster.size();
		let placement = transform * raster.coverage();
		if size.x == 0 || size.y == 0 || placement.matrix2.determinant() == 0. {
			return None;
		}

		Some(Self {
			size,
			placement,
			lengths_to_pixels: DMat2::from_diagonal(size.as_dvec2()) * placement.matrix2.inverse(),
			content_to_pixels: DAffine2::from_scale(size.as_dvec2()) * placement.inverse() * transform,
		})
	}

	/// Maps the document onto the pixels.
	fn document_to_pixels(&self) -> DAffine2 {
		DAffine2::from_scale(self.size.as_dvec2()) * self.placement.inverse()
	}

	/// The raster's extent, measured in the effect space from the content's origin at the item's `transform`, which displacements take as their frame.
	fn frame(&self, transform: DAffine2) -> Option<EffectFrame> {
		let effect_to_pixels = DAffine2::from_mat2_translation(self.lengths_to_pixels, self.content_to_pixels.translation);
		EffectFrame::new(DAffine2::from_translation(-transform.translation) * self.placement, effect_to_pixels)
	}
}

/// The CPU raster uploaded with its effects carried out into its pixels, for the Eager node and the input adapter that feeds a CPU raster to a node taking only GPU rasters.
pub fn upload_raster(image: Item<Raster<CPU>>, pipeline: &WgpuPipelineCache) -> Result<Item<Raster<GPU>>, NodeError> {
	let executor = pipeline.executor().cloned().ok_or_else(|| NodeError::new("A GPU is required to upload a raster"))?;

	let (image, attributes) = image.into_parts();
	let uploaded: Raster<GPU> = image.convert(Footprint::DEFAULT, executor);

	evaluate_raster_effects(Item::from_parts(uploaded, attributes), pipeline)
}

/// The larger raster of the effects carried out on `raster`, an item's whose `transform` is kept, with the coverage placing that larger raster where the original's pixels were.
/// Unless it `grows`, as when it already covers everything that casts into what's needed of it, it keeps its own pixels with no margin.
/// `None` when there's nothing to carry out, or the raster is empty or its placement can't be inverted.
fn evaluate(raster: &Raster<GPU>, transform: DAffine2, operations: &[EffectOperation], fill: f32, grows: bool, pipeline: &WgpuPipelineCache) -> Result<Option<Raster<GPU>>, NodeError> {
	let size = raster.size();
	let coverage = raster.coverage();
	let placement = transform * coverage;
	if (operations.is_empty() && fill >= 1.) || size.x == 0 || size.y == 0 || placement.matrix2.determinant() == 0. {
		return Ok(None);
	}

	// Leading adjustments change the raster's own colors, keeping even transparent pixels' colors
	let leading = leading_adjustments(operations.iter().cloned(), fill);
	let operations = &operations[leading.len()..];
	let mut adjusted = raster.clone();
	for adjustment in &leading {
		adjusted = adjust_raster(adjustment, adjusted, pipeline)?;
	}
	if operations.is_empty() && fill >= 1. {
		return Ok(Some(adjusted));
	}
	let raster = &adjusted;

	// Lengths in the document map onto the raster's own pixels, through which the margin the effects cast into is measured along each axis
	let lengths_to_pixels = DMat2::from_diagonal(size.as_dvec2()) * placement.matrix2.inverse();
	// A radial blur reaches by where the raster lies from the content's origin, which its corners give in the effect space
	let corners = [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE].map(|corner| placement.transform_point2(corner) - transform.translation);
	let reach = operations_reach_around(operations, corners);
	let pixels_along = |row: DVec2| reach * row.length();
	let mut margin = match grows {
		true => DVec2::new(pixels_along(lengths_to_pixels.row(0)), pixels_along(lengths_to_pixels.row(1))).ceil(),
		false => DVec2::ZERO,
	};

	// A margin that would grow the raster past its limits is cut short, leaving what reaches farther out
	let grown = |margin: DVec2| size.as_dvec2() + 2. * margin;
	let area = grown(margin).x * grown(margin).y;
	if area > MAX_PIXELS_WITH_MARGIN {
		margin = (margin * (MAX_PIXELS_WITH_MARGIN / area).sqrt()).floor();
	}
	margin = margin.min(((DVec2::splat(MAX_FRAME_SIDE as f64) - size.as_dvec2()) / 2.).max(DVec2::ZERO).floor());
	let grown_size = grown(margin).as_uvec2();

	// A drawn paint lies in the raster item's own space, like a fill's, and is rendered over the grown raster's pixels
	let content_to_pixels = DAffine2::from_translation(margin) * DAffine2::from_scale(size.as_dvec2()) * placement.inverse() * transform;
	let mut render_paint = |_: usize, paint: &Graphic| {
		let executor = pipeline.executor().ok_or_else(|| NodeError::new("A GPU is required to render a paint"))?;
		let render_params = RenderParams::default().for_pattern();
		let mut draw = |scene: &mut VelloSceneBuilder| paint.render_to_vello(scene, DAffine2::IDENTITY, &render_params);
		let texture = executor
			.render_vello_raster(grown_size, content_to_pixels, &mut draw)
			.map_err(|error| NodeError::new(error.to_string()))?;
		Ok(Raster::<GPU>::new_gpu(texture))
	};

	// The raster's extent, measured in the effect space from the content's origin, is the frame displacements take
	let effect_to_pixels = DAffine2::from_mat2_translation(lengths_to_pixels, content_to_pixels.translation);
	let frame = EffectFrame::new(DAffine2::from_translation(-transform.translation) * placement, effect_to_pixels);
	let mut pass = EffectsPass::new(raster, grown_size, DAffine2::from_translation(-margin), fill, lengths_to_pixels, pipeline)?
		.with_content_origin(content_to_pixels.translation)
		.with_frame(frame);
	for operation in operations {
		pass.apply(operation, &mut render_paint)?;
	}
	let result = pass.finish()?;

	let grown_coverage = coverage * DAffine2::from_scale(1. / size.as_dvec2()) * DAffine2::from_translation(-margin) * DAffine2::from_scale(grown_size.as_dvec2());
	Ok(Some(result.with_coverage(grown_coverage)))
}

/// Carries out `operations` in order on `content`, premultiplied gamma-encoded as Vello GPU renders it, in the pixels `lengths_to_pixels` maps the effects' lengths onto,
/// into rasters of its size and of `format` that are premultiplied and gamma-encoded too, for Vello GPU to sample as they are, as [`EffectsPass::finish_layers`] gives them.
/// `fill` fades the content but not the shadows and glows cast from it, `content_origin` places the content's origin among the pixels to fix the glows' grain to it, `frame` places its extent among them for displacements,
/// and `render_paint` renders each of the effects' drawn paints, by its index among them (see [`EffectOperation::drawn_paints`]), over the same pixels.
#[expect(clippy::too_many_arguments)]
pub fn apply_effects(
	content: Raster<GPU>,
	operations: impl IntoIterator<Item = EffectOperation>,
	fill: f32,
	lengths_to_pixels: DMat2,
	content_origin: DVec2,
	frame: Option<EffectFrame>,
	format: wgpu::TextureFormat,
	render_paint: &mut RenderPaint,
	pipeline: &WgpuPipelineCache,
) -> Result<Vec<(Raster<GPU>, BlendMode)>, NodeError> {
	let mut pass = EffectsPass::from_premultiplied(content, fill, lengths_to_pixels, pipeline)?
		.with_content_origin(content_origin)
		.with_frame(frame);
	for operation in operations {
		pass.apply(&operation, render_paint)?;
	}
	pass.finish_layers(format)
}

/// Carries out `operations` like [`apply_effects`] for content whose effects read from more pixels around those shown than fit at the output's resolution,
/// onto the `fine` grid's pixels shown at that resolution, which the rasters cover, from coarser pixels within the `coarse` grid's region holding what the effects read where they need them (see [`Resolved`]).
pub fn resolve_effects(
	coarse: CoarseGrid,
	fine: FineGrid,
	operations: impl IntoIterator<Item = EffectOperation>,
	fill: f32,
	format: wgpu::TextureFormat,
	pipeline: &WgpuPipelineCache,
) -> Result<Vec<(Raster<GPU>, BlendMode)>, NodeError> {
	let operations: Vec<EffectOperation> = operations.into_iter().collect();
	let mut resolved = Resolved::new(coarse, fine, &operations, fill, pipeline)?;
	for operation in &operations {
		resolved.apply(operation)?;
	}
	resolved.finish_layers(format)
}

/// The images of an effects group, all of one size and in the premultiplied gamma-encoded channels the kernels work with, as its effects are carried out in turn.
pub struct EffectsPass<'a> {
	pipeline: &'a WgpuPipelineCache,
	lengths_to_pixels: DMat2,
	/// Where the content's origin lies among the pixels, which fixes the grain of the glows to it.
	content_origin: DVec2,
	/// The content's extent among the pixels, its bounds in its own space carried through its transform, which displacements take as their frame.
	frame: Option<EffectFrame>,
	size: UVec2,
	/// The content at full strength, which casts every silhouette.
	full: Raster<GPU>,
	/// The content faded by the fill, which shows in the result, when the fill fades it.
	filled: Option<Raster<GPU>>,
	/// The shadows and glows stacked beneath the content, from the bottom up, each blending onto those below by its mode, with neighbors blending normally merged.
	beneath: Vec<(BlendMode, Raster<GPU>)>,
	/// The run of adjustments met since the last other effect, carried out together once that run ends.
	adjustments: Vec<Adjustment>,
	/// How many of the effects' drawn paints have been rendered.
	drawn_paints: usize,
	/// How much the fill fades the content but not the shadows and glows cast from it.
	fill: f32,
	/// The fields reaching far across the content that the effects read, while recording them for a pass over finer pixels to resolve the same effects from.
	recording: RefCell<Option<Fields>>,
	/// The fields recorded by a pass over coarser pixels, which this one takes in place of those reaching farther than it can trust, while carrying out the same effect.
	replay: Option<Replay>,
	/// The length, in these pixels along their x axis, of the box of the motion blur that a lane laid along its line carries out in place of the blur's own measure.
	pub(super) motion_box: Option<f64>,
}

impl<'a> EffectsPass<'a> {
	/// Starts the effects of the straight-alpha `content`, placed by `output_to_texel` in images of `size`, whose pixels `lengths_to_pixels` maps the effects' lengths onto.
	pub fn new(content: &Raster<GPU>, size: UVec2, output_to_texel: DAffine2, fill: f32, lengths_to_pixels: DMat2, pipeline: &'a WgpuPipelineCache) -> Result<Self, NodeError> {
		let encode = |amount| run_raster_kernel(&EffectEncode { amount }, vec![RasterKernelInput { raster: content, output_to_texel }], size, pipeline);
		let full = encode(1.)?;
		let filled = if fill < 1. { Some(encode(fill)?) } else { None };

		Ok(Self::with_images(full, filled, fill, size, lengths_to_pixels, pipeline))
	}

	/// Starts the effects of `content` already in the channels the kernels work with, as Vello GPU renders it, whose pixels `lengths_to_pixels` maps the effects' lengths onto.
	pub fn from_premultiplied(content: Raster<GPU>, fill: f32, lengths_to_pixels: DMat2, pipeline: &'a WgpuPipelineCache) -> Result<Self, NodeError> {
		let size = content.size();
		let filled = match fill < 1. {
			true => {
				let input = RasterKernelInput {
					raster: &content,
					output_to_texel: DAffine2::IDENTITY,
				};
				Some(run_raster_kernel(&Fade { amount: fill }, vec![input], size, pipeline)?)
			}
			false => None,
		};

		Ok(Self::with_images(content, filled, fill, size, lengths_to_pixels, pipeline))
	}

	/// The pass with the content's origin at `content_origin` among its pixels, where the grain of the glows is fixed.
	pub fn with_content_origin(self, content_origin: DVec2) -> Self {
		Self { content_origin, ..self }
	}

	/// The pass with the content's extent among its pixels, which displacements take as their frame.
	pub fn with_frame(self, frame: Option<EffectFrame>) -> Self {
		Self { frame, ..self }
	}

	/// Where the pixels lie in the effect space, measured in document lengths from the content's origin, where random fields lie.
	fn pixels_to_effect(&self) -> DAffine2 {
		DAffine2::from_mat2(self.lengths_to_pixels.inverse()) * DAffine2::from_translation(-self.content_origin)
	}

	fn with_images(full: Raster<GPU>, filled: Option<Raster<GPU>>, fill: f32, size: UVec2, lengths_to_pixels: DMat2, pipeline: &'a WgpuPipelineCache) -> Self {
		Self {
			pipeline,
			lengths_to_pixels,
			content_origin: DVec2::ZERO,
			frame: None,
			size,
			full,
			filled,
			beneath: Vec::new(),
			adjustments: Vec::new(),
			drawn_paints: 0,
			fill,
			recording: RefCell::new(None),
			replay: None,
			motion_box: None,
		}
	}

	/// Carries out the next effect, with `render_paint` rendering each drawn paint, by its index among them, into a straight-alpha raster over the images' pixels.
	pub fn apply(&mut self, operation: &EffectOperation, render_paint: &mut dyn FnMut(usize, &Graphic) -> Result<Raster<GPU>, NodeError>) -> Result<(), NodeError> {
		if operation.changes_nothing() {
			return Ok(());
		}

		// A run of adjustments is carried out at once, decoding the images from the channels the other effects work with only at its start and encoding them at its end
		if let EffectOperation::Adjustment(adjustment) = operation {
			self.adjustments.push(adjustment.clone());
			return Ok(());
		}
		self.adjust()?;

		let lengths_to_pixels = self.lengths_to_pixels;
		let length_scale = lengths_to_pixels.determinant().abs().sqrt();

		match *operation {
			EffectOperation::Blur {
				ref radius_mask,
				radius,
				box_blur,
				gamma,
			} => {
				// The radius mask is rendered over the same pixels, like any drawn paint
				let radius_mask = match operation.varies_blur_radius() {
					true => {
						let rendered = render_paint(self.drawn_paints, radius_mask)?;
						self.drawn_paints += 1;
						Some(rendered)
					}
					false => None,
				};

				let document_radius = radius;
				let radius = radius * length_scale;
				if radius < NEGLIGIBLE_LENGTH {
					return Ok(());
				}

				// What lies beneath blurs together with the content
				self.merge_beneath()?;

				let Some(radius_mask) = radius_mask else {
					self.full = self.blur_image(&self.full, radius, box_blur, gamma)?;
					if let Some(filled) = &self.filled {
						self.filled = Some(self.blur_image(filled, radius, box_blur, gamma)?);
					}
					return Ok(());
				};

				// The radius mask's luminance, as SVG's `luminanceToAlpha` weighs it, picks each texel's fraction of the radius
				let luminance = self.run(&MaskCoverage::new(MaskMode::LuminanceSvg), &[&radius_mask])?;
				let levels: Vec<f64> = masked_radius_blur_levels(document_radius, length_scale).into_iter().map(|level| level * length_scale).collect();
				let blur = |pass: &Self, image: &Raster<GPU>| match box_blur {
					true => pass.variable_box_blur(image, &luminance, radius, gamma),
					false => pass.masked_radius_blur(image, &luminance, &levels, gamma),
				};
				self.full = blur(self, &self.full)?;
				if let Some(filled) = &self.filled {
					self.filled = Some(blur(self, filled)?);
				}
			}
			EffectOperation::DropShadow {
				color,
				blend_mode,
				angle,
				distance,
				spread,
				size,
				ref contour,
				knockout,
			} => {
				let silhouette = self.silhouette(lengths_to_pixels * shadow_offset(angle, distance), false)?;
				let strength = self.cast_strength(silhouette, size * length_scale, spread, GlowTechnique::Softer, length_scale)?;
				let strength = self.shaped(strength, 100., contour)?;
				self.accumulate(&strength, color, blend_mode, knockout)?;
			}
			EffectOperation::OuterGlow {
				ref color,
				blend_mode,
				technique,
				spread,
				size,
				range,
				ref contour,
				noise,
				jitter,
				seed,
			} => {
				let Some(fill) = GlowFill::of(color) else { return Ok(()) };
				let silhouette = self.silhouette(DVec2::ZERO, false)?;
				let raw = self.cast_strength(silhouette, size * length_scale, spread, technique, length_scale)?;
				let strength = self.shaped(raw.clone(), range, contour)?;

				// For PSD interop, a glow filled with a gradient or roughened by noise fades out where its raw strength is faint
				let fades = matches!(fill, GlowFill::Gradient { .. }) || noise > 0.;
				let tinted = match GlowGrain::new(&fill, noise, jitter, seed, fades, self.pixels_to_effect()) {
					Some(grain) => self.run(&grain, &[&strength, &raw, &strength])?,
					None => self.glow_tint(&fill, &strength, &raw, fades)?,
				};
				self.accumulate_tinted(tinted, blend_mode, true)?;
			}
			EffectOperation::InnerShadow {
				color,
				blend_mode,
				angle,
				distance,
				choke,
				size,
				ref contour,
			} => {
				// Cast from the area outside the content, which the margin and anything moved in from past it belong to
				let outside = self.silhouette(lengths_to_pixels * shadow_offset(angle, distance), true)?;
				let strength = self.cast_strength(outside, size * length_scale, choke, GlowTechnique::Softer, length_scale)?;
				let strength = self.shaped(strength, 100., contour)?;
				self.shade_within(&strength, color, blend_mode)?;
			}
			EffectOperation::InnerGlow {
				ref color,
				blend_mode,
				technique,
				source,
				choke,
				size,
				range,
				ref contour,
				noise,
				jitter,
				seed,
			} => {
				let Some(fill) = GlowFill::of(color) else { return Ok(()) };
				let outside = self.silhouette(DVec2::ZERO, true)?;
				let strength = self.cast_strength(outside, size * length_scale, choke, technique, length_scale)?;
				let mut strength = self.shaped(strength, range, contour)?;

				// A glow from the center is strongest where the glow from the edges is weakest
				if source == GlowSource::Center {
					strength = self.run(&InvertCoverage {}, &[&strength])?;
				}

				// An inner glow doesn't fade, since the content bounds it. For PSD interop, an edge glow's grain reaches a pixel past its size into the content,
				// measured half a pixel farther so rounding can't decide it.
				let tinted = match GlowGrain::new(&fill, noise, jitter, seed, false, self.pixels_to_effect()) {
					Some(grain) => match source {
						GlowSource::Edge => {
							let reach = (size + 1.) * length_scale + 0.5;
							let to_outside = self.nearest_seeds(&self.full, reach + 1., true)?;
							self.run(&grain.within(reach), &[&strength, &strength, &to_outside])?
						}
						GlowSource::Center => self.run(&grain, &[&strength, &strength, &strength])?,
					},
					None => self.glow_tint(&fill, &strength, &strength, false)?,
				};
				self.shade_within_tinted(&tinted, blend_mode)?;
			}
			EffectOperation::Satin {
				color,
				blend_mode,
				angle,
				distance,
				size,
				invert,
				ref contour,
			} => {
				// For PSD interop, the difference between the silhouette cast both ways along the offset, each softened by the size and reshaped by the contour first
				let offset = lengths_to_pixels * shadow_offset(angle, distance);
				let forward = self.silhouette(offset, false)?;
				let forward = self.cast_strength(forward, size * length_scale, 0., GlowTechnique::Softer, length_scale)?;
				let forward = self.shaped(forward, 100., contour)?;
				let backward = self.silhouette(-offset, false)?;
				let backward = self.cast_strength(backward, size * length_scale, 0., GlowTechnique::Softer, length_scale)?;
				let backward = self.shaped(backward, 100., contour)?;
				let strength = self.run(&SatinShading { invert }, &[&forward, &backward])?;
				self.shade_within(&strength, color, blend_mode)?;
			}
			EffectOperation::Outline {
				ref paint,
				blend_mode,
				weight,
				align,
				contour_gradient,
			} => {
				let Some(fill) = OutlineFill::of(paint, contour_gradient) else { return Ok(()) };

				// The drawn paint is rendered over the same pixels, while a contour gradient runs across the outline by each pixel's distances from the edge
				let drawn = match fill {
					OutlineFill::Drawn(paint) => {
						let rendered = render_paint(self.drawn_paints, paint)?;
						self.drawn_paints += 1;
						Some(rendered)
					}
					_ => None,
				};
				let contour = match &fill {
					OutlineFill::ContourGradient(gradient) => {
						let (start, span) = contour_gradient_span(weight, align);
						let kernel = ContourGradientBand::new(gradient, start * length_scale, span * length_scale).expect("a contour gradient has samples");
						let reach = (start + span) * length_scale + 1.;
						Some((kernel, self.nearest_seeds(&self.full, reach, false)?, self.nearest_seeds(&self.full, reach, true)?))
					}
					_ => None,
				};
				let painted = |pass: &Self, band: &Raster<GPU>| match (&fill, &drawn, &contour) {
					(OutlineFill::Solid(color), ..) => pass.tint(band, *color),
					(_, Some(drawn), _) => pass.run(&PaintBand {}, &[band, drawn]),
					(_, _, Some((kernel, to_inside, to_outside))) => pass.run(kernel, &[band, to_inside, to_outside]),
					_ => unreachable!("an outline's fill is solid, drawn, or a contour gradient"),
				};

				// The band outside lies beneath the content like a shadow, and the band inside over it like an inner shadow
				let (outside, inside) = outline_extents(weight * length_scale, align);
				if outside >= NEGLIGIBLE_LENGTH {
					let band = self.edge_band(outside, false)?;
					let tinted = painted(self, &band)?;
					self.accumulate_tinted(tinted, blend_mode, true)?;
				}
				if inside >= NEGLIGIBLE_LENGTH {
					let band = self.edge_band(inside, true)?;
					let tinted = painted(self, &band)?;
					self.shade_within_tinted(&tinted, blend_mode)?;
				}
			}
			EffectOperation::BevelAndEmboss {
				style,
				technique,
				depth,
				direction,
				size,
				soften,
				angle,
				altitude,
				highlight_color,
				highlight_blend_mode,
				shadow_color,
				shadow_blend_mode,
				ref texture,
				texture_depth,
				slope_range,
				gloss_antialiased,
				slope_antialiased,
				ref gloss_contour,
				ref slope_contour,
			} => {
				// The texture is rendered over the same pixels, like any drawn paint
				let rendered_texture = match operation.drawn_paints().next() {
					Some(_) => {
						let rendered = render_paint(self.drawn_paints, texture)?;
						self.drawn_paints += 1;
						Some(rendered)
					}
					None => None,
				};
				let size = size * length_scale;
				if size < NEGLIGIBLE_LENGTH && gloss_contour.is_identity() {
					return Ok(());
				}

				// The surface's height, reshaped by the contour and sunk by the texture, lit from the light's direction into its highlights and shadows
				let (height, rise) = self.bevel_height(style, technique, size)?;
				let rise = rise * depth / 100. * if direction == BevelDirection::Down { -1. } else { 1. };
				let light = bevel_light(angle, altitude, lengths_to_pixels);
				let (_, soften) = grow_and_tent(soften * length_scale, 0.);

				// Under a gloss contour or texture, the shading beneath the content fades out across the slopes' foot
				let glossy = !gloss_contour.is_identity();
				let fades_at_foot = glossy || rendered_texture.is_some();

				let reshapes = slope_contour_reshapes(slope_contour, style, slope_range);
				let end_slopes = contour_end_slopes(&slope_contour.evaluator());
				let lit = |pass: &Self, rise: f64, amount: BevelLighting| {
					let kernel = BevelLit {
						rise: rise as f32,
						light_x: light.x as f32,
						light_y: light.y as f32,
						light_z: light.z as f32,
						amount,
						reshapes,
						style: match style {
							BevelStyle::InnerBevel => 0,
							BevelStyle::OuterBevel => 1,
							BevelStyle::Emboss | BevelStyle::PillowEmboss => 2,
						},
						range: (slope_range.clamp(1., 100.) / 100.) as f32,
						start_slope: end_slopes.0 as f32,
						end_slope: end_slopes.1 as f32,
						texture_depth: if rendered_texture.is_some() { (texture_depth / 100.) as f32 } else { 0. },
						antialiased: slope_antialiased && reshapes,
						slope_contour: contour_table(slope_contour),
					};
					// Without a texture, the height stands in for it, which a depth of zero leaves out
					pass.run(&kernel, &[&height, rendered_texture.as_ref().unwrap_or(&height)])
				};
				// How much brighter the slopes are lit, needed only by a gloss contour or the fade at the foot, without which the highlight and shadow are lit directly
				let amounts = |pass: &Self, rise: f64, fades: bool| -> Result<[Raster<GPU>; 2], NodeError> {
					let brighter = match glossy || fades_at_foot {
						true => Some(lit(pass, rise, BevelLighting::Brighter)?),
						false => None,
					};
					let amount = |shadow: bool| {
						let amount = match &brighter {
							Some(brighter) => {
								let kernel = BevelAmount {
									light_z: light.z as f32,
									shadow,
									glossy,
									antialiased: gloss_antialiased,
									fades,
									fade: BEVEL_FOOT_FADE as f32,
									gloss_contour: contour_table(gloss_contour),
								};
								pass.run(&kernel, &[brighter, &height])?
							}
							None => lit(pass, rise, if shadow { BevelLighting::Shadow } else { BevelLighting::Highlight })?,
						};
						match soften >= NEGLIGIBLE_LENGTH {
							true => pass.soften(&amount, soften),
							false => Ok(amount),
						}
					};
					Ok([amount(false)?, amount(true)?])
				};

				// The slopes inside the content are lit over it, and those outside lie beneath it, mirrored for a pillow so they rise away from the edge
				let colors = [(highlight_color, highlight_blend_mode), (shadow_color, shadow_blend_mode)];
				let inside = match style {
					BevelStyle::OuterBevel => None,
					_ => Some(amounts(self, rise, false)?),
				};
				let outside = match style {
					BevelStyle::InnerBevel => None,
					BevelStyle::Emboss if !fades_at_foot => inside.clone(),
					BevelStyle::OuterBevel | BevelStyle::Emboss => Some(amounts(self, rise, fades_at_foot)?),
					BevelStyle::PillowEmboss => Some(amounts(self, -rise, fades_at_foot)?),
				};
				for (amount, (color, blend_mode)) in inside.iter().flatten().zip(colors) {
					self.shade_within(amount, color, blend_mode)?;
				}
				for (amount, (color, blend_mode)) in outside.iter().flatten().zip(colors) {
					self.accumulate(amount, color, blend_mode, true)?;
				}
			}
			EffectOperation::PaintOverlay { ref paint, blend_mode, opacity } => {
				let paint = render_paint(self.drawn_paints, paint)?;
				self.drawn_paints += 1;

				let overlay = PaintOverlay {
					blend_mode,
					opacity: (opacity / 100.) as f32,
				};
				self.full = self.run(&overlay, &[&self.full, &paint])?;
				if let Some(filled) = &self.filled {
					self.filled = Some(self.run(&overlay, &[filled, &paint])?);
				}
			}
			EffectOperation::Mask {
				ref mask,
				mode,
				density,
				feather,
				invert,
			} => {
				let rendered = render_paint(self.drawn_paints, mask)?;
				self.drawn_paints += 1;

				// The mask's coverage, softened by its feather, shows the content and what lies beneath it alike, mapped by the density
				let mut coverage = self.run(&MaskCoverage::new(mode), &[&rendered])?;
				let sigma = mask_feather_sigma(feather) * length_scale;
				if sigma >= NEGLIGIBLE_LENGTH {
					coverage = blur_raster(&coverage, sigma, false, BlurSpace::Premultiplied, self.pipeline)?;
				}
				let (slope, intercept) = mask_density_line(density, invert);
				let kernel = MaskApply { slope, intercept };

				self.full = self.run(&kernel, &[&self.full, &coverage])?;
				if let Some(filled) = &self.filled {
					self.filled = Some(self.run(&kernel, &[filled, &coverage])?);
				}
				for (mode, layer) in std::mem::take(&mut self.beneath) {
					let masked = self.run(&kernel, &[&layer, &coverage])?;
					self.beneath.push((mode, masked));
				}
			}
			EffectOperation::ConvolutionKernel { .. }
			| EffectOperation::Emboss { .. }
			| EffectOperation::FindEdges
			| EffectOperation::MinimumMaximum { .. }
			| EffectOperation::Sharpen { .. }
			| EffectOperation::HighPass { .. }
			| EffectOperation::Speckle { .. }
			| EffectOperation::Dissolve { .. } => self.filter(operation)?,
			EffectOperation::MotionBlur { angle, distance, gamma } => self.motion_blur(angle, distance, gamma)?,
			EffectOperation::RadialBlur { method, amount, transform, gamma } => self.radial_blur(&RadialBlur::new(method, amount, transform), gamma)?,
			EffectOperation::Ripple { .. } | EffectOperation::Wave { .. } | EffectOperation::Displace { .. } => self.displace(operation, render_paint)?,
			EffectOperation::Pixelate { cell_size, offset } => self.pixelate(cell_size, offset)?,
			EffectOperation::ColorHalftone { .. } => self.color_halftone(operation)?,
			EffectOperation::Warp { .. } => {
				if let Some((warp, transform)) = warp_of(operation) {
					self.warp(&warp, transform)?;
				}
			}
			EffectOperation::Twirl { .. } | EffectOperation::Pinch { .. } | EffectOperation::Spherize { .. } | EffectOperation::PolarCoordinates { .. } => {
				if let Some((warp, transform)) = FrameWarp::of(operation) {
					self.frame_warp(&warp, transform)?;
				}
			}
			EffectOperation::Feather { distance } => {
				// What lies beneath fades together with the content
				self.merge_beneath()?;

				// Taken from a coarser pass while resolving, as smooth as its blur makes it
				let distance = distance * length_scale;
				let strength = self.field(FieldKind::FeatherStrength, distance, |pass| pass.feather_strength(distance))?;
				let kernel = MaskApply { slope: 1., intercept: 0. };
				self.full = self.run(&kernel, &[&self.full, &strength])?;
				if let Some(filled) = &self.filled {
					self.filled = Some(self.run(&kernel, &[filled, &strength])?);
				}
			}
			EffectOperation::Adjustment(_) => unreachable!("adjustments are gathered into runs"),
		}

		Ok(())
	}

	/// Places what lies beneath under the full-strength content and the faded fill, so a filter after it (a blur, a feather, or a pixel filter) processes them together.
	fn merge_beneath(&mut self) -> Result<(), NodeError> {
		let Some(beneath) = self.flattened_beneath()? else { return Ok(()) };

		if let Some(filled) = &self.filled {
			self.filled = Some(self.composite_beneath(filled, &beneath)?);
		}
		self.full = self.composite_beneath(&self.full, &beneath)?;
		Ok(())
	}

	/// The `image` blurred at each texel by the interpolation between the Gaussian `levels` (in pixels) that the radius mask's `luminance` picks, in linear light unless `gamma`.
	/// The levels are summed in gamma on purpose (see `masked_radius_blur_interpolation`).
	fn masked_radius_blur(&self, image: &Raster<GPU>, luminance: &Raster<GPU>, levels: &[f64], gamma: bool) -> Result<Raster<GPU>, NodeError> {
		let interpolation = self.run(&MaskedBlurInterpolation::new(levels), &[luminance])?;

		let mut sum: Option<Raster<GPU>> = None;
		for (index, &sigma) in levels.iter().enumerate() {
			let blurred = match sigma >= NEGLIGIBLE_LENGTH {
				true => self.blur_image(image, sigma, false, gamma)?,
				false => image.clone(),
			};
			let kernel = MaskedBlurLevel {
				level: index as u32,
				accumulates: sum.is_some(),
			};
			let accumulated = self.run(&kernel, &[&blurred, &interpolation, sum.as_ref().unwrap_or(&blurred)])?;
			sum = Some(accumulated);
		}
		Ok(sum.unwrap_or_else(|| image.clone()))
	}

	/// The `image` box blurred at each texel by its own half width, the fraction of `radius` pixels the radius mask's `luminance` gives, in linear light unless `gamma`.
	/// Each box sums from running sums (a summed-area table) of whole-number counts, exact at any size, so it's O(width × height × log(width × height)) at any radius.
	fn variable_box_blur(&self, image: &Raster<GPU>, luminance: &Raster<GPU>, radius: f64, gamma: bool) -> Result<Raster<GPU>, NodeError> {
		let linear = !gamma;
		let decoded = match linear {
			true => Some(self.run(&PremultipliedLinear {}, &[image])?),
			false => None,
		};
		let source = decoded.as_ref().unwrap_or(image);
		let scale = variable_box_scale((self.size.x as usize) * (self.size.y as usize));

		let mut blurred: Option<Raster<GPU>> = None;
		for pair in 0..2 {
			let sums = self.running_sums(source, pair, scale)?;
			let kernel = VariableBox {
				radius_x: radius as f32,
				radius_y: radius as f32,
				scale: scale as f32,
				pair,
				linear,
			};
			let next = self.run(&kernel, &[blurred.as_ref().unwrap_or(image), luminance, &sums])?;
			blurred = Some(next);
		}
		Ok(blurred.expect("the box blurs two pairs of channels"))
	}

	/// The running sums (a summed-area table) of two channels of the `image`, red and green for `pair` 0 and blue and alpha for 1, counted in `scale` steps from 0 to 1.
	/// Each pass sums blocks 16 times as long along an axis.
	fn running_sums(&self, image: &Raster<GPU>, pair: u32, scale: f64) -> Result<Raster<GPU>, NodeError> {
		let mut sums = self.run(&VariableBoxDigits { pair, scale: scale as f32 }, &[image])?;
		for (vertical, length) in [(false, self.size.x), (true, self.size.y)] {
			let mut block = 1;
			while block < length {
				sums = self.run(&VariableBoxRunningSums { block: block as i32, vertical }, &[&sums])?;
				block *= 16;
			}
		}
		Ok(sums)
	}

	/// How much a feather of `distance` pixels keeps of the full-strength content at each pixel, from 0 to 1 in every channel, as `feather_parts` defines it.
	/// O(width × height × log(distance)).
	fn feather_strength(&self, distance: f64) -> Result<Raster<GPU>, NodeError> {
		let outside = self.run(
			&FeatherOutside {
				footprint_alpha: FEATHER_FOOTPRINT_ALPHA,
			},
			&[&self.full],
		)?;
		let (erosion, sigma) = feather_parts(distance);
		let to_outside = self.nearest_seeds(&outside, erosion + 2., false)?;
		let eroded = self.run(&FeatherErode { erosion: erosion as f32 }, &[&to_outside, &outside])?;

		match sigma >= NEGLIGIBLE_LENGTH {
			true => blur_raster(&eroded, sigma, false, BlurSpace::Premultiplied, self.pipeline),
			false => Ok(eroded),
		}
	}

	/// The straight-alpha raster of the content with its effects carried out: the image shown, with the shadows and glows beneath it blended with each other by their modes over nothing.
	pub fn finish(mut self) -> Result<Raster<GPU>, NodeError> {
		self.adjust()?;
		let beneath = self.flattened_beneath()?;
		let shown = self.filled.as_ref().unwrap_or(&self.full);
		let result = match beneath {
			Some(beneath) => self.composite_beneath(shown, &beneath)?,
			None => shown.clone(),
		};
		self.run(&EffectDecode {}, &[&result])
	}

	/// The content with its effects carried out like [`Self::finish`], but left in the channels the kernels work with, in rasters of `format`.
	/// The shadows and glows beneath the content that blend by a mode other than normal come first, from the bottom up, each with its mode,
	/// for the renderer to blend onto what lies beneath the content, and the content with those blending normally beneath it comes last.
	pub fn finish_layers(mut self, format: wgpu::TextureFormat) -> Result<Vec<(Raster<GPU>, BlendMode)>, NodeError> {
		self.adjust()?;

		// Neighbors blending normally were already merged, so only the topmost layer can join the content
		let mut beneath = std::mem::take(&mut self.beneath);
		let normal_under_content = beneath.pop_if(|(mode, _)| *mode == BlendMode::Normal).map(|(_, layer)| layer);

		let mut layers = Vec::with_capacity(beneath.len() + 1);
		for (mode, layer) in &beneath {
			layers.push((self.into_format(layer, format)?, *mode));
		}

		let shown = self.filled.as_ref().unwrap_or(&self.full);
		let content = match &normal_under_content {
			Some(beneath) => self.run_into(&CompositeBeneath {}, &[shown, beneath], format)?,
			None => self.into_format(shown, format)?,
		};
		layers.push((content, BlendMode::Normal));
		Ok(layers)
	}

	/// The image in a raster of `format`, as it is if it already has it.
	fn into_format(&self, image: &Raster<GPU>, format: wgpu::TextureFormat) -> Result<Raster<GPU>, NodeError> {
		match image.texture().is_some_and(|texture| texture.format() == format) {
			true => Ok(image.clone()),
			false => self.run_into(&Fade { amount: 1. }, &[image], format),
		}
	}

	/// The shadows and glows beneath the content stacked into one image, each blended by its mode onto those before it over nothing.
	fn flattened_beneath(&mut self) -> Result<Option<Raster<GPU>>, NodeError> {
		let mut flattened: Option<Raster<GPU>> = None;
		for (mode, layer) in std::mem::take(&mut self.beneath) {
			flattened = Some(match flattened {
				None => layer,
				Some(below) if mode == BlendMode::Normal => self.composite_beneath(&layer, &below)?,
				Some(below) => self.run(&BlendLayer { blend_mode: mode }, &[&layer, &below])?,
			});
		}
		Ok(flattened)
	}
	/// Carries out the run of adjustments gathered since the last other effect, if any, on the content at full strength and faded by the fill.
	fn adjust(&mut self) -> Result<(), NodeError> {
		if self.adjustments.is_empty() {
			return Ok(());
		}
		let adjustments = std::mem::take(&mut self.adjustments);

		self.full = self.adjust_image(&self.full, &adjustments)?;
		if let Some(filled) = &self.filled {
			self.filled = Some(self.adjust_image(filled, &adjustments)?);
		}
		Ok(())
	}

	/// Runs `kernel` on `inputs`, each at the images' own placement, into an image of the images' size.
	fn run<K: RasterKernel>(&self, kernel: &K, inputs: &[&Raster<GPU>]) -> Result<Raster<GPU>, NodeError> {
		run_raster_kernel(kernel, Self::inputs(inputs), self.size, self.pipeline)
	}

	/// Runs `kernel` like [`Self::run`] into a raster of `format`.
	fn run_into<K: RasterKernel>(&self, kernel: &K, inputs: &[&Raster<GPU>], format: wgpu::TextureFormat) -> Result<Raster<GPU>, NodeError> {
		run_raster_kernel_with_format(kernel, Self::inputs(inputs), self.size, format, self.pipeline)
	}

	fn inputs<'r>(rasters: &[&'r Raster<GPU>]) -> Vec<RasterKernelInput<'r>> {
		rasters
			.iter()
			.map(|raster| RasterKernelInput {
				raster,
				output_to_texel: DAffine2::IDENTITY,
			})
			.collect()
	}

	/// Carries out a run of adjustments in turn on an image's straight colors, leaving its fully transparent pixels empty since they keep no color to adjust.
	fn adjust_image(&self, image: &Raster<GPU>, adjustments: &[Adjustment]) -> Result<Raster<GPU>, NodeError> {
		let mut adjusted = self.run(&EffectDecode {}, &[image])?;
		for adjustment in adjustments {
			let before = adjusted.clone();
			adjusted = adjust_raster(adjustment, adjusted, self.pipeline)?;

			// Only an adjustment that changes alpha can put anything in them
			if !preserves_alpha(adjustment) {
				adjusted = self.run(&KeepEmpty {}, &[&adjusted, &before])?;
			}
		}
		self.run(&EffectEncode { amount: 1. }, &[&adjusted])
	}

	/// Blurs an image by `radius` pixels, in linear light unless `gamma`.
	fn blur_image(&self, image: &Raster<GPU>, radius: f64, box_blur: bool, gamma: bool) -> Result<Raster<GPU>, NodeError> {
		// The images' premultiplied gamma-encoded channels are what a blur in gamma space sums
		if gamma {
			return blur_raster(image, radius, box_blur, BlurSpace::Premultiplied, self.pipeline);
		}

		let decoded = self.run(&EffectDecode {}, &[image])?;
		let blurred = blur_raster(&decoded, radius, box_blur, BlurSpace::Linear, self.pipeline)?;
		self.run(&EffectEncode { amount: 1. }, &[&blurred])
	}

	/// The coverage of the content's silhouette (or of the area outside it, if `inverse`), cast by `offset` pixels.
	/// While replaying a cast farther than this pass can trust what it holds, it's the coarser pass's, from the distance to its edge, so the edge stays as sharp as these pixels.
	fn silhouette(&self, offset: DVec2, inverse: bool) -> Result<Raster<GPU>, NodeError> {
		let cast = |pass: &Self| {
			let input = RasterKernelInput {
				raster: &pass.full,
				output_to_texel: DAffine2::from_translation(-offset),
			};
			run_raster_kernel(&CastSilhouette { inverse }, vec![input], pass.size, pass.pipeline)
		};

		if let Some(replay) = &self.replay {
			return match replay.take(FieldKind::Silhouette) {
				Some(coarse) if offset.length() > replay.trust => {
					let distance = self.upsample(&coarse, replay.to_coarse)?;
					self.run(&CoverageOfDistance { scale: replay.scale() as f32 }, &[&distance])
				}
				_ => cast(self),
			};
		}

		let silhouette = cast(self)?;
		if let Some(recording) = self.recording.borrow_mut().as_mut() {
			// Only the distance near the edge matters, beyond which the coverage is whole or none
			let nearest = self.flood(&silhouette, 2., false)?;
			recording.push((FieldKind::Silhouette, self.run(&SeedDistance {}, &[&nearest])?));
		}
		Ok(silhouette)
	}

	/// The `coverage` softened by a tent `radius` pixels wide, as shadows, glows, and bevels soften theirs.
	fn soften(&self, coverage: &Raster<GPU>, radius: f64) -> Result<Raster<GPU>, NodeError> {
		self.field(FieldKind::Softened, radius, |pass| {
			blur_raster_shaped(coverage, radius, BlurShape::Tent, BlurSpace::Premultiplied, pass.pipeline)
		})
	}

	/// The field `compute` gives, reaching `reach` pixels across the content, recorded while recording.
	/// While replaying, the recorded field of the `kind` from the coarser pass sampled over these pixels instead, if it reaches farther than this pass can trust what it holds.
	fn field(&self, kind: FieldKind, reach: f64, compute: impl FnOnce(&Self) -> Result<Raster<GPU>, NodeError>) -> Result<Raster<GPU>, NodeError> {
		if let Some(replay) = &self.replay {
			return match replay.take(kind) {
				Some(coarse) if reach > replay.trust => self.upsample(&coarse, replay.to_coarse),
				_ => compute(self),
			};
		}

		let field = compute(self)?;
		if let Some(recording) = self.recording.borrow_mut().as_mut() {
			recording.push((kind, field.clone()));
		}
		Ok(field)
	}

	/// The coarser `image` sampled smoothly over these pixels, which `to_coarse` places among its texels.
	fn upsample(&self, image: &Raster<GPU>, to_coarse: DAffine2) -> Result<Raster<GPU>, NodeError> {
		upsample_onto(image, to_coarse, self.size, Sampling::Smooth, self.pipeline)
	}

	/// The pass over pixels of `size`, whose pixels `lengths_to_pixels` maps the effects' lengths onto, holding this one's images sampled smoothly onto them,
	/// with `to_self` placing them among this one's pixels, by the `sampling`, as far through the effects as this one is.
	/// Its content's origin and frame are left for the caller to place.
	fn resampled(&self, size: UVec2, to_self: DAffine2, lengths_to_pixels: DMat2, sampling: Sampling) -> Result<Self, NodeError> {
		let sample = |image: &Raster<GPU>| upsample_onto(image, to_self, size, sampling, self.pipeline);
		let full = sample(&self.full)?;
		let filled = self.filled.as_ref().map(sample).transpose()?;
		let mut pass = Self::with_images(full, filled, self.fill, size, lengths_to_pixels, self.pipeline);
		pass.beneath = (self.beneath.iter()).map(|(blend_mode, layer)| Ok((*blend_mode, sample(layer)?))).collect::<Result<_, NodeError>>()?;
		pass.adjustments = self.adjustments.clone();
		pass.drawn_paints = self.drawn_paints;
		Ok(pass)
	}

	/// The strength from 0 to 1 of a shadow or glow cast from a `silhouette`'s coverage before its range and contour shape it, shaped for PSD interop:
	/// grown by the `spread` percentage of its `size` (in pixels), softened over the rest by the `technique`, with `unit` pixels to a document unit.
	fn cast_strength(&self, silhouette: Raster<GPU>, size: f64, spread: f64, technique: GlowTechnique, unit: f64) -> Result<Raster<GPU>, NodeError> {
		let (grow, tent) = grow_and_tent(size, spread);

		if technique == GlowTechnique::Precise {
			// Falls evenly with the straight-line distance from the content, measured as far as it reaches
			let nearest = self.nearest_seeds(&silhouette, (size + unit).max(grow + 3.), false)?;
			let kernel = PreciseFalloff {
				grow: grow as f32,
				size: size as f32,
				unit: unit as f32,
			};
			return self.run(&kernel, &[&nearest]);
		}

		let mut strength = silhouette;
		if grow >= NEGLIGIBLE_LENGTH {
			strength = self.grow(&strength, grow)?;
		}
		if tent >= NEGLIGIBLE_LENGTH {
			strength = self.soften(&strength, tent)?;
		}
		Ok(strength)
	}

	/// The `strength` from 0 to 1 at each pixel, strengthened by the `range` percentage and reshaped by the `contour`.
	fn shaped(&self, strength: Raster<GPU>, range: f64, contour: &TransferCurve) -> Result<Raster<GPU>, NodeError> {
		match ShapeStrength::new(range, contour) {
			Some(kernel) => self.run(&kernel, &[&strength]),
			None => Ok(strength),
		}
	}

	/// The shapes in `coverage` grown by `distance` pixels, measured in straight lines so it rounds corners, with the grown edge fading out over one pixel.
	fn grow(&self, coverage: &Raster<GPU>, distance: f64) -> Result<Raster<GPU>, NodeError> {
		let nearest = self.nearest_seeds(coverage, distance + 1., false)?;
		self.run(&EdgeBand { width: distance as f32 }, &[&nearest])
	}

	/// A coverage tinted `color`, premultiplied as the passes work with.
	fn tint(&self, coverage: &Raster<GPU>, color: Color) -> Result<Raster<GPU>, NodeError> {
		let color = premultiplied_gamma_channels(color);
		self.run(&Tint { color }, &[coverage])
	}

	/// A glow filled by `fill` where its `strength` (after its range and contour) is, given its `raw` strength before them, held under its fade if it `fades`.
	fn glow_tint(&self, fill: &GlowFill, strength: &Raster<GPU>, raw: &Raster<GPU>, fades: bool) -> Result<Raster<GPU>, NodeError> {
		match (fill, GlowTint::new(fill, fades)) {
			(_, Some(kernel)) => self.run(&kernel, &[strength, raw]),
			(GlowFill::Solid(color), None) => self.tint(strength, *color),
			(GlowFill::Gradient { .. }, None) => unreachable!("a gradient fill has samples"),
		}
	}

	/// Stacks a silhouette's coverage, tinted `color`, over what lies beneath the content so far by `blend_mode`, hidden behind the content where it covers it if `knocks_out`.
	fn accumulate(&mut self, coverage: &Raster<GPU>, color: Color, blend_mode: BlendMode, knocks_out: bool) -> Result<(), NodeError> {
		let tinted = self.tint(coverage, color)?;
		self.accumulate_tinted(tinted, blend_mode, knocks_out)
	}

	/// Stacks a premultiplied `tinted` image over what lies beneath the content so far by `blend_mode`, hidden behind the content where it covers it if `knocks_out`.
	fn accumulate_tinted(&mut self, tinted: Raster<GPU>, blend_mode: BlendMode, knocks_out: bool) -> Result<(), NodeError> {
		// The faded content shows what lies beneath through it, which a knockout hides where the content covers it at full strength
		let mut tinted = tinted;
		if knocks_out && self.fill < 1. {
			tinted = self.run(&KnockOut { fill: self.fill }, &[&tinted, &self.full])?;
		}

		// A layer blending normally onto one that does too merges with it
		match self.beneath.pop() {
			Some((BlendMode::Normal, below)) if blend_mode == BlendMode::Normal => {
				let merged = self.composite_beneath(&tinted, &below)?;
				self.beneath.push((BlendMode::Normal, merged));
			}
			below => {
				self.beneath.extend(below);
				self.beneath.push((blend_mode, tinted));
			}
		}
		Ok(())
	}

	/// Places a silhouette's coverage, tinted `color`, over both the full-strength content and the faded fill, within the content, mixed with its colors by `blend_mode`.
	fn shade_within(&mut self, coverage: &Raster<GPU>, color: Color, blend_mode: BlendMode) -> Result<(), NodeError> {
		let tinted = self.tint(coverage, color)?;
		self.shade_within_tinted(&tinted, blend_mode)
	}

	/// Places a premultiplied `tinted` image over both the full-strength content and the faded fill, within the content, mixed with its colors by `blend_mode`.
	fn shade_within_tinted(&mut self, tinted: &Raster<GPU>, blend_mode: BlendMode) -> Result<(), NodeError> {
		let kernel = CompositeWithin { blend_mode };
		if let Some(filled) = &self.filled {
			self.filled = Some(self.run(&kernel, &[filled, tinted, &self.full])?);
		}
		self.full = self.run(&kernel, &[&self.full, tinted, &self.full])?;
		Ok(())
	}
	/// The image with the shadows and glows `beneath` placed under it, each already knocked out as far as the content hides it.
	fn composite_beneath(&self, image: &Raster<GPU>, beneath: &Raster<GPU>) -> Result<Raster<GPU>, NodeError> {
		self.run(&CompositeBeneath {}, &[image, beneath])
	}

	/// A bevel's height plus a half, from 0 at its slopes' foot to 1 on their top, over the `style`'s slopes `size` pixels wide shaped by the `technique`, with how many pixels they rise.
	/// Smooth slopes are a tent blur of the silhouette, and chiseled ones rise evenly with the distance from its edge.
	fn bevel_height(&self, style: BevelStyle, technique: BevelTechnique, size: f64) -> Result<(Raster<GPU>, f64), NodeError> {
		let span = bevel_span(size, style);
		let silhouette = self.silhouette(DVec2::ZERO, false)?;

		// Slopes too narrow to see leave a flat surface, of the coverage
		if span < NEGLIGIBLE_LENGTH {
			return Ok((silhouette, 0.));
		}

		if technique == BevelTechnique::Smooth {
			let (_, tent) = grow_and_tent(span, 0.);
			return Ok((self.soften(&silhouette, tent)?, span));
		}

		// For PSD interop, the slope continues through the edge from 0 at the first pixel outside, and levels off a pixel past its span having risen half the span.
		// The height spans only the part across the edge the style lights.
		let near = if technique == BevelTechnique::ChiselSoft { 3. } else { 2. };
		let (low, high) = match style {
			BevelStyle::InnerBevel => (-near, span + 1.),
			BevelStyle::OuterBevel => (-span - 1., near),
			BevelStyle::Emboss | BevelStyle::PillowEmboss => (-span - 1., span + 1.),
		};
		let to_outside = self.nearest_seeds(&silhouette, high + 1., true)?;
		let to_inside = self.nearest_seeds(&silhouette, -low + 1., false)?;
		let kernel = ChiselHeight {
			low: low as f32,
			high: high as f32,
			reach: (span + 1.) as f32,
			soft: technique == BevelTechnique::ChiselSoft,
		};
		Ok((self.run(&kernel, &[&to_outside, &to_inside])?, span))
	}

	/// The coverage of the band reaching `width` pixels from the content's silhouette edge, outward or (if `inward`) inward, measured in straight lines so it rounds corners.
	fn edge_band(&self, width: f64, inward: bool) -> Result<Raster<GPU>, NodeError> {
		let nearest = self.nearest_seeds(&self.full, width, inward)?;
		self.run(&EdgeBand { width: width as f32 }, &[&nearest])
	}

	/// Each texel's offset to the nearest texel across the edge of the shapes in `coverage`: outside them if `inward`, or inside them otherwise, in the layout [`JumpFloodStep`] keeps.
	/// Jump flooding finds them in a pass for each halving of a step whose halvings add up past `reach`, so farther texels may find none.
	/// While replaying, those farther than a few of the coarser pass's pixels are found among them instead, so only their distance is kept:
	/// sampled smoothly, the distance it holds is as exact as these pixels give it once its texels around a pixel all lie off the edge, where it changes evenly.
	fn nearest_seeds(&self, coverage: &Raster<GPU>, reach: f64, inward: bool) -> Result<Raster<GPU>, NodeError> {
		if let Some(replay) = &self.replay {
			let trust = replay.trust.min(NEAR_COARSE_TEXELS * replay.scale());
			let local = self.flood(coverage, reach.min(trust), inward)?;
			return match replay.take(FieldKind::Distance) {
				Some(coarse) if reach > trust => {
					let coarse = self.upsample(&coarse, replay.to_coarse)?;
					let kernel = MergeSeeds {
						scale: replay.scale() as f32,
						trust: trust as f32,
					};
					self.run(&kernel, &[&local, &coarse])
				}
				_ => Ok(local),
			};
		}

		let nearest = self.flood(coverage, reach, inward)?;
		if let Some(recording) = self.recording.borrow_mut().as_mut() {
			recording.push((FieldKind::Distance, self.run(&SeedDistance {}, &[&nearest])?));
		}
		Ok(nearest)
	}

	/// Each texel's offset to the nearest seed in `coverage` within about `reach`, as [`Self::nearest_seeds`] finds them among these pixels alone.
	fn flood(&self, coverage: &Raster<GPU>, reach: f64, inward: bool) -> Result<Raster<GPU>, NodeError> {
		let mut nearest = self.run(&JumpFloodSeed { inward }, &[coverage])?;

		// Steps from this one down to a texel add up to one short of twice it, reaching the texel past `reach` that an edge within it may lie in
		let mut step = ((reach.max(0.).ceil() as u32 + 2).next_power_of_two() / 2) as i32;
		while step >= 1 {
			nearest = self.run(&JumpFloodStep { step }, &[&nearest])?;
			step /= 2;
		}

		Ok(nearest)
	}
}

/// How an image is sampled onto other pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sampling {
	/// Smoothly, by a cubic B-spline.
	Smooth,
	/// Onto pixels laid along a motion blur's line, along which each may span many of the image's: averaged across what each spans along it.
	IntoLine,
	/// From pixels laid along a motion blur's line: smoothly along the line, and linearly across it, keeping what lies across it sharp.
	OutOfLine,
}

/// The most samples an image sampled into pixels laid along a motion blur's line averages along it for each.
const MAX_LINE_SAMPLES: f64 = 256.;

/// The `image` sampled onto pixels of `size` by the `sampling`, with `to_image` placing them among its pixels, or taken as it is when they line up with its pixels.
fn upsample_onto(image: &Raster<GPU>, to_image: DAffine2, size: UVec2, sampling: Sampling, pipeline: &WgpuPipelineCache) -> Result<Raster<GPU>, NodeError> {
	let input = RasterKernelInput {
		raster: image,
		output_to_texel: to_image,
	};
	// Pixels lined up with the image's, as a region resolved for reaching far past what it shows at full resolution has them, are taken as they are
	if to_image.matrix2 == DMat2::IDENTITY && to_image.translation == to_image.translation.round() {
		return run_raster_kernel(&Shift {}, vec![input], size, pipeline);
	}

	let along = to_image.matrix2.x_axis;
	match sampling {
		Sampling::IntoLine if along.length() > 1. => {
			let kernel = ResampleAveraged {
				step_x: along.x as f32,
				step_y: along.y as f32,
				count: along.length().ceil().min(MAX_LINE_SAMPLES) as u32,
			};
			run_raster_kernel(&kernel, vec![input], size, pipeline)
		}
		Sampling::OutOfLine => run_raster_kernel(&UpsampleAlong {}, vec![input], size, pipeline),
		_ => run_raster_kernel(&Upsample {}, vec![input], size, pipeline),
	}
}
