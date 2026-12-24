use crate::deferred_image::{self, DeferredContent, DeferredImage, EffectMap};
use crate::render_ext::{PaintTarget, RenderExt};
use crate::svg_backdrop::{self, OpenGroup, OpenGroups};
use crate::svg_blend_if;
use crate::svg_layer_blend::{self, SvgLayerBlend};
use crate::to_peniko::{BlendModeExt, ToPenikoColor};
use crate::vello_scene_builder::{GlyphPaintMode, GlyphRunStyle, SceneBrush, VelloSceneBuilder};
use core_types::CacheHash;
use core_types::FallibleVec2Operations;
use core_types::blending::{BlendMode, blend_colors};
use core_types::bounds::BoundingBox;
use core_types::bounds::RenderBoundingBox;
use core_types::color::Color;
use core_types::color::SRGBA8;
use core_types::consts::DEFAULT_FONT_SIZE;
use core_types::list::ATTR_APPEARANCE;
use core_types::list::{ATTR_GEOMETRY_CACHE, ATTR_PATHS};
use core_types::list::{Item, List, NodeIdPath};
use core_types::math::quad::Quad;
use core_types::transform::Footprint;
use core_types::uuid::{NodeId, generate_uuid};
use core_types::{
	ATTR_BACKGROUND, ATTR_BLEND_MODE, ATTR_CLIP, ATTR_CLIPPING_MASK, ATTR_DIMENSIONS, ATTR_EDITOR_CLICK_TARGET, ATTR_EDITOR_LAYER_PATH, ATTR_EDITOR_MERGED_LAYERS, ATTR_EDITOR_TEXT_FRAME,
	ATTR_EFFECTS, ATTR_FONT, ATTR_FONT_SIZE, ATTR_GRADIENT_END_CURVATURE, ATTR_GRADIENT_HUE_DIRECTION, ATTR_GRADIENT_INTERPOLATION, ATTR_GRADIENT_MODEL, ATTR_GRADIENT_SPACE,
	ATTR_GRADIENT_START_CURVATURE, ATTR_LETTER_SPACING, ATTR_LETTER_TILT, ATTR_LINE_HEIGHT, ATTR_LOCATION, ATTR_MAX_HEIGHT, ATTR_MAX_WIDTH, ATTR_OPACITY, ATTR_OPACITY_FILL, ATTR_TEXT_ALIGN,
	ATTR_TRANSFORM,
};
use dyn_any::DynAny;
use glam::{DAffine2, DMat2, DVec2};
use graphene_resource::Resource;
use graphic_types::blend_if::{BlendIfRanges, ChannelRanges, blend_ifs_acting_before, fades_content, paint_overlay_folds, underlying_ranges};
use graphic_types::effect_layers::{EffectLayers, LayerPart, PiecePlace, content_image_effects, effects_read_backdrop, is_pixel_filter, piece_blend_mode};
use graphic_types::effects::{EffectCapture, GlowFill, effect_space, spans_along_axes};
use graphic_types::filters::is_random_field_filter;
use graphic_types::generator::{ChannelsSettings, GeneratorPattern};
use graphic_types::masks::{MaskMode, masked_radius_blur_levels};
use graphic_types::raster_types::{Brushwork, Image};
use graphic_types::resampling::{EffectFrame, frame_of_bounds};
use graphic_types::vector_types::gradient::{Gradient, GradientForm};
use graphic_types::vector_types::gradient_apollonian::{AxisCircle, CrossingSelection, GradientApollonian};
use graphic_types::vector_types::gradient_standard::{AxisRamp, Cone, GradientShape, GradientStandard, HalfPlane, RampEnd};
use graphic_types::vector_types::vector::click_target::{ClickTarget, FreePoint, TargetPath};
use graphic_types::vector_types::vector::misc::dvec2_to_point;
use graphic_types::vector_types::vector::style::{RenderMode, StrokeAlign, StrokeCap, StrokeJoin};
use graphic_types::vector_types::vector::{
	GeometryCache, Path, PlacedContours, contour_bezpaths, contours_bounding_box, contours_stroke_inclusive_bounding_box, edit_item_geometry, edit_list_row_geometry, no_paths,
};
use graphic_types::{Adjustment, Appearance, Artboard, BevelStyle, Cover, Coverage, EffectOperation, Effects, FillAndStroke, Generator, Graphic, Vector};
use kurbo::{Affine, BezPath, Cap, Join, PathEl, Shape};
use num_traits::Zero;
use raster_kernels::adjustments::adjusted_raster;
use raster_kernels::effect_planning::NEGLIGIBLE_LENGTH;
use raster_kernels::value_effects::{
	BlendIfStep, adjusted_color, adjusted_gradient, adjusted_gradient_with_blend_ifs, blend_ifs_span_runs, carries_out_every_effect, filled_color_after_effects, filled_color_with_blend_ifs,
	filled_gradient_after_effects,
};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::FontRef as SkrifaFontRef;
use skrifa::{GlyphId, MetadataProvider};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::hash::Hash;
use std::ops::Range;
use std::sync::Arc;
use vector_types::gradient::{GradientSettings, GradientSpread};
use vello_gpu::peniko;

mod filters;
mod masks;
mod styles;

/// A borrowed view of one item of ranked content: one index of a `List<T>`'s attributes, or a lone `Item<T>` reading its own envelope.
/// Lets the per-item render logic serve both the list impls and the `Graphic` leaf variants without cloning.
pub(crate) enum ItemRef<'a, T> {
	ListItem(&'a List<T>, usize),
	Item(&'a Item<T>),
}

impl<T> Copy for ItemRef<'_, T> {}
impl<T> Clone for ItemRef<'_, T> {
	fn clone(&self) -> Self {
		*self
	}
}

impl<'a, T> ItemRef<'a, T> {
	pub(crate) fn element(self) -> Option<&'a T> {
		match self {
			ItemRef::ListItem(list, index) => list.element(index),
			ItemRef::Item(item) => Some(item.element()),
		}
	}

	pub(crate) fn attribute<A: 'static>(self, key: &str) -> Option<&'a A> {
		match self {
			ItemRef::ListItem(list, index) => list.attribute(key, index),
			ItemRef::Item(item) => item.attribute(key),
		}
	}

	pub(crate) fn attribute_any(self, key: &str) -> Option<&'a dyn std::any::Any> {
		match self {
			ItemRef::ListItem(list, index) => list.attribute_any(key, index),
			ItemRef::Item(item) => item.attributes().get_any(key),
		}
	}

	pub(crate) fn attribute_cloned_or<A: Clone + 'static>(self, key: &str, fallback: A) -> A {
		match self {
			ItemRef::ListItem(list, index) => list.attribute_cloned_or(key, index, fallback),
			ItemRef::Item(item) => item.attribute_cloned_or(key, fallback),
		}
	}

	pub(crate) fn attribute_cloned_or_default<A: Clone + Default + 'static>(self, key: &str) -> A {
		match self {
			ItemRef::ListItem(list, index) => list.attribute_cloned_or_default(key, index),
			ItemRef::Item(item) => item.attribute_cloned_or_default(key),
		}
	}

	/// The fill and opacity this item's opacity attributes fade it by when it serves as a paint, the fill before its effects and the opacity after them, as for any content.
	/// A masker drops the fill so it cannot reach the content clipped to it.
	pub(crate) fn paint_fill_and_opacity(self, for_mask: bool) -> (f32, f32) {
		let fill = if for_mask { 1. } else { self.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.) };

		(fill as f32, self.attribute_cloned_or::<f64>(ATTR_OPACITY, 1.) as f32)
	}

	/// How the item's opacity attributes and effects apply as it renders, with `content_transform` placing its content in the space it's drawn in.
	fn compositing(self, render_params: &RenderParams, content_transform: DAffine2) -> ItemCompositing<'a> {
		let opacity = self.attribute_cloned_or::<f64>(ATTR_OPACITY, 1.) as f32;
		let placement = self.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM);
		let fill = if render_params.for_mask {
			1.
		} else {
			self.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.) as f32
		};

		// Outline mode shows only geometry
		let outline = render_params.render_mode == RenderMode::Outline;
		let stamped_effects = self.attribute::<Effects>(ATTR_EFFECTS);
		let effects = stamped_effects.filter(|effects| !effects.change_nothing() && !outline);
		let blend_mode: BlendMode = self.attribute_cloned_or_default(ATTR_BLEND_MODE);

		// A layer reading what lies beneath to blend by its mode at its fill draws through an effects group, even of no effects
		let effects = effects.or_else(|| (blend_mode.layer_reads_backdrop(fill) && !outline).then(|| stamped_effects.unwrap_or(no_effects())));

		match effects {
			Some(effects) => ItemCompositing {
				opacity,
				blend_mode,
				effects: Some((effects, fill)),
				layered: true,
				placement,
				content_transform,
				svg_approximates_paint: false,
			},
			None => ItemCompositing {
				opacity: opacity * fill,
				blend_mode,
				effects: None,
				layered: true,
				placement,
				content_transform,
				svg_approximates_paint: false,
			},
		}
	}

	pub(crate) fn clone_item_attributes(self) -> core_types::list::ItemAttributeValues {
		match self {
			ItemRef::ListItem(list, index) => list.clone_item_attributes(index),
			ItemRef::Item(item) => item.attributes().clone(),
		}
	}

	/// The last layer ID of the item's `editor:layer_path` tag, if any.
	fn layer(self) -> Option<NodeId> {
		self.attribute::<NodeIdPath>(ATTR_EDITOR_LAYER_PATH).and_then(|path| path.0.iter_element_values().next_back().copied())
	}
}

/// Geometry derived from a vector item, extracted once per geometry when the item carries a geometry cache.
impl<'a> ItemRef<'a, Vector> {
	fn paths(self) -> &'a List<Path> {
		self.attribute::<List<Path>>(ATTR_PATHS).unwrap_or_else(|| no_paths())
	}

	fn contours(self) -> Arc<[BezPath]> {
		let Some(vector) = self.element() else { return Arc::default() };
		match self.attribute::<GeometryCache>(ATTR_GEOMETRY_CACHE) {
			Some(cache) => cache.contours(vector, self.paths()),
			None => contour_bezpaths(&vector.0, self.paths()).into(),
		}
	}

	fn faces(self) -> Arc<[BezPath]> {
		let Some(vector) = self.element() else { return Arc::default() };
		match self.attribute::<GeometryCache>(ATTR_GEOMETRY_CACHE) {
			Some(cache) => cache.faces(vector, self.paths()),
			None => vector.construct_faces(self.paths()).into(),
		}
	}

	/// Whether SVG fills the item's faces, as its segments branch, rather than the interiors of its contours.
	fn fills_faces(self) -> bool {
		self.element().is_some_and(|vector| vector.use_face_fill(self.paths()))
	}

	/// The contours combined into one click target path, covering what the fill paints when `filled`.
	fn target_path(self, filled: bool) -> Option<Arc<TargetPath>> {
		let vector = self.element()?;
		match self.attribute::<GeometryCache>(ATTR_GEOMETRY_CACHE) {
			Some(cache) => cache.target_path(vector, self.paths(), filled),
			None => GeometryCache::default().target_path(vector, self.paths(), filled),
		}
	}

	/// The item's geometry cache, for a copy of the item drawing the same geometry, or a fresh one if it has none.
	fn geometry_cache(self) -> GeometryCache {
		self.attribute::<GeometryCache>(ATTR_GEOMETRY_CACHE).cloned().unwrap_or_default()
	}

	/// The bounding box of the contours in the item's own space.
	fn contours_bounding_box(self) -> Option<[DVec2; 2]> {
		let vector = self.element()?;
		match self.attribute::<GeometryCache>(ATTR_GEOMETRY_CACHE) {
			Some(cache) => cache.bounding_box(vector, self.paths()),
			None => contours_bounding_box(&self.contours(), DAffine2::IDENTITY),
		}
	}

	/// The contours placed in the stroke space given by `transform`, with the outlines of the strokes drawn around them.
	/// Copies of the item drawn in the same stroke space share these, so their strokes are expanded once.
	fn placed_contours(self, transform: DAffine2) -> Option<Arc<PlacedContours>> {
		Some(self.geometry_cache().placed_contours(self.element()?, self.paths(), transform))
	}
}

/// No effects, for content whose blend mode draws it through an effects group anyway.
fn no_effects() -> &'static Effects {
	static NO_EFFECTS: std::sync::LazyLock<Effects> = std::sync::LazyLock::new(Effects::default);
	&NO_EFFECTS
}

/// How an item composites: the alpha and blend mode of the layer it draws through, and the effects its content renders through.
#[derive(Clone, Copy)]
struct ItemCompositing<'a> {
	opacity: f32,
	blend_mode: BlendMode,
	/// With the fill opacity, which the effects group applies to the content alone so the shadows and glows cast from it stay at full strength.
	effects: Option<(&'a Effects, f32)>,
	/// Whether the effects draw as layers blending onto what lies beneath, rather than all flattened into the content's image as for content clipped by a mask.
	layered: bool,
	/// The item's own placement, which the graphics of effects that follow the content are placed by.
	placement: DAffine2,
	/// Places the content in the space it's drawn in, which the effects' spaces follow.
	content_transform: DAffine2,
	/// Whether SVG can only approximate a paint the content draws, like a gradient of Apollonian circles, so an image the GPU renders replaces its markup.
	svg_approximates_paint: bool,
}

impl ItemCompositing<'_> {
	/// How far the effects reach past content with these `bounds` in the space it's drawn in, along each of that space's axes, farther for a radial blur the farther they lie from its center.
	/// The content's `overhang` is how far it already paints past its frame there, as a group's nested effects do.
	fn reach_around(&self, bounds: [DVec2; 2], overhang: f64) -> DVec2 {
		self.effects.map_or(DVec2::ZERO, |(effects, _)| effects.reach_around(self.content_transform, bounds, overhang))
	}

	/// Like [`Self::reach_around`], along each axis of the content's own space, in which it has these `bounds`.
	fn reach_around_in_content_space(&self, bounds: [DVec2; 2]) -> DVec2 {
		self.effects.map_or(DVec2::ZERO, |(effects, _)| effects.reach_around(DAffine2::IDENTITY, bounds, 0.))
	}

	/// This compositing for content clipped by the content beneath it, if `clipped`, which flattens every effect into the content's image so the clip cuts the whole result.
	/// Inside the clip's layer, a mode that reads what lies beneath finds nothing there, so content with no effects but that mode draws normally.
	fn clipped(self, clipped: bool) -> Self {
		if clipped && let Some((_, fill)) = self.effects.filter(|(effects, fill)| self.blend_mode.layer_reads_backdrop(*fill) && effects.change_nothing()) {
			return Self {
				opacity: self.opacity * fill,
				effects: None,
				layered: false,
				..self
			};
		}

		Self {
			layered: self.layered && !clipped,
			..self
		}
	}

	/// Blend If's ranges of what lies beneath, which fade all the item draws if it's `bounded`. As on the GPU, content without bounds reads nothing beneath it, which hides nothing.
	fn underlying_ranges_read(&self, bounded: bool) -> Vec<ChannelRanges> {
		match self.effects.filter(|_| bounded) {
			Some((effects, _)) => underlying_ranges(&effects.operations().collect::<Vec<_>>()),
			None => Vec::new(),
		}
	}

	/// Whether the item's layer reads what lies beneath it to blend by its mode at its fill (see [`EffectLayers::content_reads_backdrop`]).
	fn layer_reads_backdrop(&self) -> bool {
		let fill = self.effects.map_or(1., |(_, fill)| fill);
		self.layers().is_some_and(|layers| layers.content_reads_backdrop(fill))
	}

	/// Whether a layer of the effects' pieces, beneath the content, reads what lies beneath it to blend by its mode.
	fn pieces_read_backdrop(&self) -> bool {
		self.layers()
			.is_some_and(|layers| layers.layers.iter().any(|layer| !layer.holds_content() && layer.blend_mode.reads_backdrop()))
	}

	/// Whether the effects group draws the item's opacity and blend mode itself, as its layers blend onto what lies beneath, so the item pushes no layer of its own.
	fn effects_draw_compositing(&self) -> bool {
		self.effects.is_some() && self.layered
	}

	/// How the effects split into those flattened into the content's image and the layers drawn after them.
	fn layers(&self) -> Option<EffectLayers> {
		let (effects, fill) = self.effects?;
		Some(EffectLayers::plan_runs(effects, self.blend_mode, fill, self.layered))
	}

	/// The adjustments at the start of the effects, which can be carried out on the content's own colors ahead of the rest.
	/// A fill fades the content before the effects adjust it, so with one, only adjustments that keep alpha commute with it.
	/// A solid paint overlay paints over the content unfaded by the fill, so it mixes into the content's colors only at a full fill, and only where it blends with the content alone: flattened, or in the content's own layer.
	fn leading_adjustments(&self) -> Vec<Adjustment> {
		let (Some((effects, fill)), Some(layers)) = (self.effects, self.layers()) else {
			return Vec::new();
		};

		let operations: Vec<EffectOperation> = effects.operations().collect();
		(operations.iter().cloned().enumerate())
			.map_while(|(index, operation)| {
				let flattened = index < layers.flattened;
				match operation {
					EffectOperation::Adjustment(adjustment @ Adjustment::ColorOverlay { .. }) => {
						let with_content = flattened || layers.layer_of(EffectCapture { index, plane: 0 }) == layers.content_layer();
						(fill == 1. && with_content && paint_overlay_folds(&operations, index)).then_some(adjustment)
					}
					EffectOperation::Adjustment(adjustment) if flattened && (fill == 1. || raster_kernels::adjustments::preserves_alpha(&adjustment)) => Some(adjustment),
					_ => None,
				}
			})
			.collect()
	}

	/// The leading adjustments for the content to carry out on its own colors, and the compositing left for it, holding the effects after them in `remaining`.
	fn split_leading_adjustments<'b>(&self, remaining: &'b mut Effects) -> (Vec<Adjustment>, ItemCompositing<'b>)
	where
		Self: 'b,
	{
		let leading_adjustments = self.leading_adjustments();
		let Some((effects, _)) = self.effects.filter(|_| !leading_adjustments.is_empty()) else {
			return (leading_adjustments, ItemCompositing { ..*self });
		};

		*remaining = effects.after(leading_adjustments.len());
		(leading_adjustments, self.with_remaining_effects(remaining))
	}

	/// This compositing with only the `remaining` effects, those after the leading adjustments the content has taken.
	fn with_remaining_effects<'b>(&self, remaining: &'b Effects) -> ItemCompositing<'b> {
		let fill = self.effects.map_or(1., |(_, fill)| fill);

		// A mode that reads what lies beneath keeps the effects group to blend through
		match remaining.change_nothing() && !(self.blend_mode.layer_reads_backdrop(fill) && self.layered) {
			true => ItemCompositing {
				opacity: self.opacity * fill,
				effects: None,
				..*self
			},
			false => ItemCompositing {
				effects: Some((remaining, fill)),
				..*self
			},
		}
	}

	/// The content's `bounds` grown to cover its `frame` (placed in the same space) where the effects paint anywhere in their frame, since a turned item's own bounds leave out its frame's corners.
	fn bounds_with_frame(&self, bounds: RenderBoundingBox, frame: impl FnOnce() -> Option<DAffine2>) -> RenderBoundingBox {
		let RenderBoundingBox::Rectangle([min, max]) = bounds else { return bounds };
		if !self.effects.is_some_and(|(effects, _)| effects.paint_across_frame()) {
			return bounds;
		}
		let Some([frame_min, frame_max]) = frame().and_then(|frame| EffectFrame::new(frame, DAffine2::IDENTITY)).map(|frame| frame.pixel_bounds()) else {
			return bounds;
		};
		RenderBoundingBox::Rectangle([min.min(frame_min), max.max(frame_max)])
	}

	/// Draws the content `draw` draws through the effects group, given the content's bounds in the scene's space. Rendering a split scene calls `draw` again for each part.
	/// `transform` maps the space the content's item is placed in, where the effects' drawn paints are placed too, into the scene's space.
	/// The `frame` places the unit square on the content's bounds in its own space, carried into the scene's space, for effects relative to the content's extent.
	/// The content's `overhang` is how far it already paints past its frame, in document units, as a group's nested effects do.
	#[expect(clippy::too_many_arguments)]
	fn draw_with_effects(
		&self,
		scene: &mut VelloSceneBuilder,
		transform: DAffine2,
		render_params: &RenderParams,
		bounds: impl FnOnce() -> RenderBoundingBox,
		frame: impl FnOnce() -> Option<DAffine2>,
		overhang: f64,
		mut draw: impl FnMut(&mut VelloSceneBuilder),
	) {
		let Some((effects, fill)) = self.effects else { return draw(scene) };

		let bounds = match bounds() {
			RenderBoundingBox::Rectangle(bounds) => Some(bounds),
			RenderBoundingBox::Infinite => None,
			// The item pushed no layer of its own, so it still takes its opacity and blend mode
			RenderBoundingBox::None if self.effects_draw_compositing() && (self.opacity < 1. || self.blend_mode != BlendMode::Normal) => {
				scene.push_viewport_layer(peniko::BlendMode::new(self.blend_mode.to_peniko(), peniko::Compose::SrcOver), self.opacity);
				draw(scene);
				return scene.pop_layer();
			}
			RenderBoundingBox::None => return draw(scene),
		};

		// A drawn paint lies in the space the content's item is placed in, or one following the content in the content's own space
		let paint_params = render_params.for_pattern();
		let mut paints: Vec<(Graphic, DAffine2)> = Vec::new();
		for operation in effects.operations() {
			let paint_transform = if operation.drawn_paint_follows_content() { transform * self.placement } else { transform };
			paints.extend(operation.drawn_paints().map(|paint| (paint.clone(), paint_transform)));
		}
		let draw_paint = |index: usize, scene: &mut VelloSceneBuilder| {
			let Some((paint, paint_transform)) = paints.get(index) else { return };
			paint.render_to_vello(scene, *paint_transform, &paint_params);
		};

		// A capture names an effect by its place in the whole list, which falls in one run, so the runs after that one are left out of its map.
		// The share showing through the fill belongs to the outermost run, which draws the layers.
		let mut runs = effects.runs();
		let mut captures_inner_run = false;
		if let Some(capture) = scene.take_effect_capture() {
			let capture = match runs.iter().position(|(_, rows)| rows.contains(&capture.index)) {
				Some(capture_run) => {
					let run_start = runs[capture_run].1.start;
					captures_inner_run = capture_run + 1 < runs.len();
					runs.truncate(capture_run + 1);
					EffectCapture {
						index: capture.index - run_start,
						plane: capture.plane,
					}
				}
				None => capture,
			};
			scene.capture_next_effects(capture);
		}

		// Runs within the outermost one flatten, as does clipped content inside the layer the item pushes for its opacity and blend mode
		let compositing = match self.layered && !captures_inner_run {
			true => (self.opacity, self.blend_mode, true),
			false => (1., BlendMode::Normal, false),
		};
		let bounds = bounds.map(|[min, max]| kurbo::Rect::new(min.x, min.y, max.x, max.y));
		let frame = effects.any_takes_frame().then(frame).flatten().map(|frame| (frame, overhang));
		draw_effect_runs(scene, effects, &runs, fill, compositing, self.content_transform, bounds, frame, &draw_paint, &mut draw);
	}

	/// The opacity for content drawn without the effects group, as SVG draws content its filter can't apply to.
	fn opacity_without_effects(&self) -> f32 {
		self.opacity * self.effects.map_or(1., |(_, fill)| fill)
	}

	/// How an endless item (a color or gradient filling everything) draws, alike in SVG and Vello, from the layers its effects plan as one run (see [`carried_out_in_view`]).
	/// Its other effects, mostly casting from edges it lacks, are left undone.
	fn endless_paint(&self) -> EndlessPaint {
		let blend_ifs_fade = self.effects.is_some_and(|(effects, _)| fades_content(&effects.operations().collect::<Vec<_>>()));
		self.endless_paint_where(blend_ifs_fade)
	}

	/// [`Self::endless_paint`] for an endless `color`, which the Blend Ifs fade only if its one weight is partial, unlike a gradient's weight varying along its ramp.
	fn endless_color_paint(&self, color: Color) -> EndlessPaint {
		let unfaded = self.endless_paint_where(false);
		if unfaded.blend_if_weight(color) < 1. { self.endless_paint_where(true) } else { unfaded }
	}

	/// [`Self::endless_paint`] where the Blend Ifs fade the content if `blend_ifs_fade`, as a fill does.
	fn endless_paint_where(&self, blend_ifs_fade: bool) -> EndlessPaint {
		let mut paint = EndlessPaint {
			adjustments: Vec::new(),
			blend_ifs: Vec::new(),
			fill: 1.,
			opacity: self.opacity,
			blend_mode: self.blend_mode,
			overlays: Vec::new(),
		};
		let (Some((effects, fill)), Some(layers)) = (self.effects, self.layers()) else { return paint };
		let content_layer = layers.content_layer();
		paint.fill = fill;
		paint.blend_mode = content_layer.map_or(self.blend_mode, |layer| layers.layers[layer].blend_mode);

		// Where a fill or a Blend If fades the content, a blended overlay in its layer and every one after paint over everything, exact for a paint covering everything
		let mut over_everything = false;
		let operations: Vec<EffectOperation> = effects.operations().collect();
		let faded = fill < 1. || blend_ifs_fade;
		for (index, operation) in operations.iter().cloned().enumerate() {
			// A solid color has one weight, and a gradient one along its ramp, of the paint as the adjustments before the Blend If leave it
			for ranges in blend_ifs_acting_before(&operations, index).into_iter().filter(|ranges| !ranges.content.show_everything()) {
				paint.blend_ifs.push((paint.adjustments.len(), BlendIfStep::Fade(ranges.content)));
			}

			let EffectOperation::Adjustment(adjustment) = operation else { continue };
			let capture = EffectCapture { index, plane: 0 };
			let in_content_layer = content_layer.is_some_and(|layer| layers.layers[layer].parts.iter().any(|part| matches!(part, LayerPart::Piece(piece) if piece.capture == capture)));
			let piece = layers.piece(capture).map(|(_, piece)| piece);
			over_everything |= faded && in_content_layer && piece.is_some_and(|piece| piece.blend_mode != BlendMode::Normal);

			match (adjustment, piece) {
				// A solid paint overlay in a layer of its own paints over everything beneath it
				(Adjustment::ColorOverlay { color, opacity, .. }, Some(piece)) if !in_content_layer || over_everything => {
					paint.overlays.push((color.with_alpha(color.a() * (opacity / 100.) as f32), piece.blend_mode));
				}
				// Flattened, or within the content's own share, an adjustment mixes into the paint
				(adjustment, _) => paint.adjustments.push(adjustment),
			}
		}
		paint
	}

	/// Whether SVG filters can carry out every one of the effects, rather than leaving some undone.
	fn svg_expresses_effects(&self) -> bool {
		self.effects
			.is_none_or(|(effects, _)| effects.operations().all(|operation| operation.changes_nothing() || svg_expresses(&operation)))
	}

	/// A vector's solid `fill` and `stroke` paints with the leading adjustments carried out on their colors, sparing the content an effects group or an SVG filter
	/// that might not express them. Only the antialiased seam where an opaque fill meets an opaque stroke differs. `strokes` is whether the stroke is drawn at all.
	fn fold_into_solid_paints(&self, fill: Option<&Graphic>, stroke: Option<&Graphic>, strokes: bool, for_mask: bool) -> Option<FoldedPaints> {
		// Antialiased edges are translucent, so an adjustment changing alpha would act differently on them than on the paint
		let adjustments: Vec<Adjustment> = self.leading_adjustments().into_iter().take_while(raster_kernels::adjustments::preserves_alpha).collect();
		let (effects, _) = self.effects.filter(|_| !adjustments.is_empty())?;

		// The color a solid paint draws, which is `None` for no paint, or no color at all for a paint that isn't solid
		let solid_color = |paint: Option<&Graphic>| match paint {
			None | Some(Graphic::None(_) | Graphic::NoneList(_)) => Some(None),
			Some(paint) if !paint_draws_by_its_colors(paint) => None,
			Some(Graphic::Color(item)) => Some(faded_paint_color(ItemRef::Item(item), for_mask)),
			Some(Graphic::ColorList(list)) => Some(composite_paint_colors(list, for_mask)),
			Some(_) => None,
		};
		let fill_color = solid_color(fill)?;
		let stroke_color = if strokes { solid_color(stroke)? } else { None };

		// Where translucent paints overlap, the adjustment would act on their blend rather than on each
		if let (Some(fill_color), Some(stroke_color)) = (fill_color, stroke_color)
			&& (fill_color.a() < 1. || stroke_color.a() < 1.)
		{
			return None;
		}

		let adjusted = |color: Option<Color>| Some(Graphic::Color(Item::new_from_element(adjusted_color(color?, &adjustments))));
		Some(FoldedPaints {
			fill: adjusted(fill_color),
			stroke: adjusted(stroke_color),
			remaining_effects: effects.after(adjustments.len()),
		})
	}

	/// Writes the SVG filters and masks carrying out the effects, if there are any to apply, given the content's bounds in the current user space, where `content_transform` places it.
	/// Each run before the last is flattened into a group, and the last draws one group for each layer it plans, which blend onto what lies beneath.
	/// The item's `content` is what the GPU renders the maps of its effects' coverages from, given whether it keeps its opacity and blend mode, which a layered knockout depends on.
	fn svg_filters(&self, render: &mut SvgRender, render_params: &RenderParams, bounds: impl FnOnce() -> RenderBoundingBox, content: impl FnOnce(bool) -> Graphic) -> Option<SvgEffects> {
		self.effects?;

		// Effects change nothing visible about content without edges, like a color or gradient layer filling everything
		let RenderBoundingBox::Rectangle(bounds) = bounds() else { return None };

		self.svg_filters_within(render, render_params, bounds, true, content)
	}

	/// Writes the SVG filters and masks as [`Self::svg_filters`] does, within `bounds` in the current user space. Unless `bounded`, the content is endless and reads nothing beneath it, as on the GPU.
	fn svg_filters_within(&self, render: &mut SvgRender, render_params: &RenderParams, bounds: [DVec2; 2], bounded: bool, content: impl FnOnce(bool) -> Graphic) -> Option<SvgEffects> {
		let (effects, fill) = self.effects?;

		// A mode `mix-blend-mode` lacks blends the content's layer onto what lies beneath, and a fill moving it toward the mode's neutral color leaves it at full strength for the blend
		let blends_onto_backdrop = self.layered && bounded && self.layer_reads_backdrop();
		let (fill, blend_fill) = match blends_onto_backdrop && self.blend_mode.fill_moves_layer_toward_neutral() {
			true => (1., fill),
			false => (fill, 1.),
		};

		// Each run's filter measures in its effect space, which a group's transform sets up unless the content is only moved since the effects were stamped.
		// Content without effects, drawn through them for its blend mode, takes one run of none in its own space.
		let mut runs = svg_runs(effects);
		if runs.is_empty() {
			runs.push((self.content_transform, 0..0));
		}
		let spaces: Vec<DAffine2> = runs.iter().map(|(stamped_transform, _)| effect_space(self.content_transform, *stamped_transform)).collect();
		if spaces.iter().any(|space| !space.matrix2.determinant().is_normal()) {
			return None;
		}
		let transformed = spaces.len() > 1 || spaces.iter().any(|space| space.matrix2 != DMat2::IDENTITY);

		// The fill fades the first of the effects' runs after its splits flatten together, so it fades the last of them
		let faded_run = runs
			.first()
			.map_or(0, |(first, _)| runs.iter().take_while(|(stamped_transform, _)| stamped_transform == first).count() - 1);

		// Masks leading or trailing the other effects become SVG's own masks around the filters, which carry out those between.
		// SVG's own masks measure in the user space, so effects measuring in a space of their own leave every mask to the filters.
		let (leading_masks, trailing_masks) = if transformed { (0..0, effects.len()..effects.len()) } else { masks::native_masks(effects) };

		// Blend If's ranges of what lies beneath fade every layer by a mask copying it before any of the item is drawn
		let underlying = self.underlying_ranges_read(bounded);
		let blend_if_mask = (!underlying.is_empty())
			.then(|| svg_blend_if::underlying_mask(render, &underlying, bounds, self.reach_around(bounds, 0.), render_params))
			.flatten();

		// Each layer takes one mask, so beside Blend If's the masks trailing the effects are carried out in the filters instead
		let trailing_masks = if blend_if_mask.is_some() { effects.len()..effects.len() } else { trailing_masks };
		let filtered = leading_masks.end..trailing_masks.start;

		// That blend, and those of pieces in modes `mix-blend-mode` lacks, read one copy of what lies beneath, taken before any of the item is drawn, over its reach and a document pixel more
		let layer_blend = (blends_onto_backdrop || (self.layered && bounded && self.pieces_read_backdrop())).then(|| {
			let reach = self.reach_around(bounds, 0.) + spans_along_axes(render.transform.matrix2.inverse());
			SvgLayerBlend::new(render, render_params, self.blend_mode, [bounds[0] - reach, bounds[1] + reach], blend_fill as f64)
		});

		// The effects' drawn paints as markup in a run's effect space, where the content's placement places those following it.
		// The markup of SVG's own masks lies in the document, where the maps and images of its own effects reach it, unlike markup a filter embeds as an image.
		let paint_params = render_params.for_pattern();
		let live_params = RenderParams {
			inherited_appearance: None,
			embeds_images: true,
			..render_params.clone()
		};
		let in_document = !render_params.inside_pattern && !render.drawing_deferred_markup;
		let user_to_document = render.transform;
		let paints_in = |render: &mut SvgRender, rows: &Range<usize>, fading_rows: &Range<usize>, space: DAffine2, user_to_space: DAffine2| -> Vec<String> {
			let space_to_document = spans_along_axes((user_to_document * space).matrix2).max_element();
			let mut paints = Vec::new();
			for (index, operation) in (rows.clone()).zip(effects.operations_in(rows.clone())) {
				let Some(paint) = svg_drawn_paint(&operation) else { continue };
				let paint = match operation.drawn_paint_follows_content() {
					true => masks::placed(paint, self.placement),
					false => paint.clone(),
				};

				// The maps of a live mask graphic's own effects cover past the view as far as its feather, the effects after a leading one, and the groups around the content read it
				let live = in_document && (leading_masks.contains(&index) || trailing_masks.contains(&index) || fading_rows.contains(&index));
				let read_after = if leading_masks.contains(&index) {
					effects.after(index + 1).read_reach(user_to_document * self.content_transform)
				} else {
					0.
				};
				let mut paint_render = SvgRender::new();
				paint_render.transform = user_to_document;
				paint_render.ancestors_reach = render.ancestors_reach + operation.reach() * space_to_document + read_after;
				paint.render_svg(&mut paint_render, if live { &live_params } else { &paint_params });
				if live {
					render.take_gpu_images(&mut paint_render, render_params);
				} else if paint_render.paint_needs_gpu {
					render.leave_out_for_gpu(render_params);
				}

				let (defs, markup) = (paint_render.svg_defs, paint_render.svg.to_svg_string());
				paints.push(match format_transform_matrix(user_to_space) {
					matrix if matrix.is_empty() => format!("<defs>{defs}</defs>{markup}"),
					matrix => format!(r#"<defs>{defs}</defs><g transform="{matrix}">{markup}</g>"#),
				});
			}
			paints
		};

		// Filters on the pixel lattice run natively only for an export at full size whose filter space is the document's
		let full_size_export = render_params.for_export && [0., 1.].contains(&render_params.scale) && render_params.viewport_zoom.is_none_or(|zoom| zoom == 1.);

		// The GPU reads what lies beneath for every row of its last run, so the last split draws it for the splits before it too
		let reading_rows = effects.runs().last().map_or(0, |(_, rows)| rows.start)..effects.len();
		let reading_split = runs.iter().position(|(_, rows)| rows.start == reading_rows.start).unwrap_or_default();
		let reading_run = effects.run(reading_rows.clone());
		let (mut reads_backdrop, mut reading_bounds, mut reading_paints) = (false, bounds, Vec::new());

		let (mut build_content, mut built_content) = (Some(content), None);
		let (mut inner, mut layers) = (Vec::with_capacity(runs.len() - 1), Vec::new());
		let (mut leading_mask, mut trailing_mask) = (None, None);
		let (mut backdrop, mut backdrop_masks, mut layer_fade_mask) = (None, Vec::new(), None);
		let (mut region, mut region_to_space) = (bounds, DAffine2::IDENTITY);
		for (index, ((_, rows), space)) in runs.iter().zip(&spaces).enumerate() {
			// The run's content is the content itself or the result of the runs before it, in its effect space
			let user_to_space = if transformed { space.inverse() } else { DAffine2::IDENTITY };
			let to_space = if index == 0 { user_to_space } else { user_to_space * region_to_space };
			let content_bounds = (to_space * Quad::from_box(region)).bounding_box();
			let run_fill = if index == faded_run { fill } else { 1. };
			if index == reading_split {
				reading_bounds = content_bounds;
			}

			// Only the last run draws layers, those the GPU plans for its whole last run, while those within it flatten into its content
			let run = effects.run(rows.clone());
			let last = index == runs.len() - 1;
			let (run_layers, opacity) = match last {
				true => {
					let reading_layers = EffectLayers::plan(&reading_run, self.blend_mode, run_fill, self.layered);
					reads_backdrop = reading_layers.reads_backdrop() || blends_onto_backdrop;
					(layers_of_last_split(reading_layers, rows.start - reading_rows.start), self.opacity)
				}
				false => (EffectLayers::plan(&run, BlendMode::Normal, run_fill, false), 1.),
			};

			// The screen pixels a length in the filter's user space spans, by the canvas images' scale
			let space_to_document = if transformed { render.transform * *space } else { render.transform };
			let pixels_per_length = render_params.canvas_image_scale * space_to_document.matrix2.determinant().abs().sqrt();

			// What lies beneath, filtered and cut to the content, is copied before any of the item is drawn, so the copy holds none of it
			if last && bounded && reads_backdrop {
				backdrop = svg_backdrop::backdrop_markup(render, &reading_run, reading_bounds, transformed.then_some(*space), pixels_per_length, render_params);
			}
			// The trailing masks then fade the copy with the content as one finished layer, as on the GPU, from a group around both
			let fading = Some(run_layers.trailing_masks.clone()).filter(|rows| backdrop.is_some() && !rows.is_empty());
			let fading_rows = fading.as_ref().map_or(0..0, |fading| rows.start + fading.start..rows.start + fading.end);
			let paints = paints_in(render, rows, &fading_rows, *space, user_to_space);
			if index >= reading_split {
				reading_paints.extend(paints.iter().cloned());
			}

			// The filters carry out the effects between the native masks, other than those reading what lies beneath, so with only those at a full fill there are none
			let run_filtered = filtered.start.clamp(rows.start, rows.end) - rows.start..filtered.end.clamp(rows.start, rows.end) - rows.start;
			let reads_only_beneath = |operation: &EffectOperation| match operation {
				EffectOperation::BackgroundBlur { .. } => true,
				EffectOperation::BlendIf(ranges) => ranges.content.show_everything(),
				_ => false,
			};
			let filters_content = (run.operations_in(run_filtered.clone())).any(|operation| !operation.changes_nothing() && !reads_only_beneath(&operation));
			let needs_filter = filters_content || run_fill < 1.;
			let pixel_exact = full_size_export && space_to_document.matrix2 == DMat2::IDENTITY;

			// The content's layer leaves the fading masks to the group around it and the copy
			let layer_filtered = |layer: usize| match &fading {
				Some(fading) if run_layers.layers[layer].holds_content() => run_filtered.start..run_filtered.end.min(fading.start),
				_ => run_filtered.clone(),
			};
			let filters: Vec<Option<SvgEffectsFilter>> = (0..run_layers.layers.len())
				.map(|layer| match needs_filter {
					true => write_svg_effects_filter_on_lattice(
						&mut render.svg_defs,
						&run,
						&run_layers,
						layer,
						run_fill,
						opacity,
						content_bounds,
						rows.start,
						&paints,
						layer_filtered(layer),
						pixels_per_length,
						pixel_exact,
					)
					.map(Some),
					false => Some(None),
				})
				.collect::<Option<_>>()?;
			// What lies beneath takes the masks its cut lacks, but the fading ones: past the leading ones, or in a space of its own, all the GPU's last run's
			if !transformed {
				let fading_masks = fading.clone().unwrap_or(effects.len()..effects.len());
				let between_masks = if backdrop.is_some() {
					leading_masks.end..trailing_masks.start.min(fading_masks.start)
				} else {
					0..0
				};

				// The fading masks are the trailing ones, written once, unless a row changing nothing splits them
				let distinct_fading_masks = if fading_masks == trailing_masks { 0..0 } else { fading_masks };
				let ranges = [leading_masks.clone(), trailing_masks.clone(), between_masks, distinct_fading_masks];
				let [leading, trailing, between, distinct_fading] = masks::write_native_masks(&mut render.svg_defs, effects, ranges, &paints, bounds);

				layer_fade_mask = distinct_fading.or_else(|| trailing.clone().filter(|_| fading.is_some()));
				backdrop_masks = [between, trailing.clone().filter(|_| backdrop.is_some() && fading.is_none())].into_iter().flatten().collect();
				(leading_mask, trailing_mask) = (leading, trailing);
			} else if last && backdrop.is_some() {
				// The rows of the GPU's last run, which the last split starts partway into
				let split_start = rows.start - reading_rows.start;
				let fading_masks = fading.map_or(reading_run.len()..reading_run.len(), |fading| split_start + fading.start..split_start + fading.end);

				let ranges = [0..fading_masks.start, fading_masks];
				let [cutting, fading_mask] = masks::write_native_masks(&mut render.svg_defs, &reading_run, ranges, &reading_paints, reading_bounds);
				backdrop_masks = cutting.into_iter().collect();
				layer_fade_mask = fading_mask;
			}

			// A paint's markup is embedded as an image, where no map can reach its placeholders, and deferred content's image already covers its effects
			let maps: Vec<(SvgEffectMap, [DVec2; 2])> = (filters.iter().flatten()).flat_map(|filter| filter.maps.iter().map(|map| (map.clone(), filter.region))).collect();
			if !maps.is_empty() && !in_document {
				render.leave_out_for_gpu(render_params);
			}
			if !maps.is_empty() && in_document {
				if let Some(build_content) = build_content.take() {
					built_content = Some(build_content(self.layered));
				}
				for (map, map_region) in maps {
					// The effects after the map's (none, for the share showing through the fill), and the groups' around the content, read past the view
					let margin = effects.after(map.capture.index.saturating_add(1)).read_reach(render.transform * self.content_transform) + render.ancestors_reach;
					render.effect_maps.push(EffectMap {
						id: map.id,
						content: built_content.clone().unwrap_or_default(),
						render_params: render_params.clone(),
						capture: map.capture,
						result: map.result,
						user_to_document: space_to_document,
						content_to_document: render.transform,
						bounds: map_region,
						margin,
					});
				}
			}

			region = (filters.iter().flatten().map(|filter| filter.region))
				.reduce(|[min, max], [other_min, other_max]| [min.min(other_min), max.max(other_max)])
				.unwrap_or(content_bounds);
			region_to_space = if transformed { *space } else { DAffine2::IDENTITY };
			match last {
				true => {
					layers = (filters.into_iter().zip(&run_layers.layers))
						.map(|(filter, layer)| SvgLayer {
							filters: filter.as_ref().map(SvgEffectsFilter::references).unwrap_or_default(),
							region: filter.map(|filter| filter.region),
							blend_mode: layer.blend_mode,
							holds_content: layer.holds_content(),
						})
						.collect();
				}
				false => inner.extend(filters.iter().map(|filter| filter.as_ref().map(SvgEffectsFilter::references).unwrap_or_default())),
			}
		}

		let content_id = (layers.len() > 1).then(|| format!("effects-content-{}", generate_uuid()));

		Some(SvgEffects {
			inner,
			layers,
			spaces: transformed.then_some(spaces),
			content_id,
			draws_to_canvases: render_params.to_canvas(),
			leading_mask,
			trailing_mask,
			layer_fade_mask,
			reads_backdrop,
			backdrop,
			backdrop_cut_depth: reading_split,
			backdrop_masks,
			blend_if_mask,
			layer_blend,
			content_blends: blends_onto_backdrop,
		})
	}
}

/// The layers of an item's effects in SVG, siblings that each blend onto what lies beneath the item, with what their groups take to carry out the effects.
struct SvgEffects {
	/// The filter references of the runs before the last (see [`Effects::runs`]), innermost first, each flattening its effects into the content of the run around it, as [`SvgLayer::filters`] are.
	inner: Vec<Vec<String>>,
	/// The last run's layers, siblings that each blend onto what lies beneath the item.
	layers: Vec<SvgLayer>,
	/// Each run's effect space placed in the user space, innermost first, when groups have to transform into them.
	spaces: Option<Vec<DAffine2>>,
	/// The ID the content's markup takes for the other layers to reference, if there are others.
	content_id: Option<String>,
	/// Whether images draw to canvases, as in the viewport, where the image of deferred content draws to one too.
	draws_to_canvases: bool,
	/// The reference for the mask of a group wrapping the content's own markup, for the masks before the filters' effects.
	leading_mask: Option<String>,
	/// The reference for the layers' own `mask` attribute, which applies after their filters, for the masks after the filters' effects.
	trailing_mask: Option<String>,
	/// The reference for the mask fading the content's finished layer, what lies beneath it included, from a group around both in the last run's effect space.
	layer_fade_mask: Option<String>,
	/// Whether the effects read what lies beneath, for which the GPU isolates the content, copied here or not.
	reads_backdrop: bool,
	/// What lies beneath the item, filtered and cut to the content, at the bottom of the content's layer.
	backdrop: Option<svg_backdrop::SvgBackdrop>,
	/// How many of the inner runs' groups the content cutting what lies beneath is drawn through: those of the GPU's runs before its last.
	backdrop_cut_depth: usize,
	/// The references for the masks cutting what lies beneath that the content cutting it isn't drawn through, in the last run's effect space.
	backdrop_masks: Vec<String>,
	/// The reference for the mask fading every layer by Blend If's ranges of what lies beneath, if any.
	blend_if_mask: Option<String>,
	/// What the layers blending by modes `mix-blend-mode` lacks blend onto, in the content's mode, if any do.
	layer_blend: Option<SvgLayerBlend>,
	/// Whether the content's layer is one of them.
	content_blends: bool,
}

/// One layer of an item's effects in SVG: a group filtering the content into the layer, blending by its mode.
struct SvgLayer {
	/// The references for the filters carrying out its effects one after another, if any, each in a group of its own nested in the next since many viewers take one filter per element.
	filters: Vec<String>,
	/// The filter's region in the group's user space, if it has a filter.
	region: Option<[DVec2; 2]>,
	blend_mode: BlendMode,
	/// Whether the content's own markup goes in this layer's group, which the others reference.
	holds_content: bool,
}

/// The item with its own attributes as content for the GPU to render the maps of its effects from, keeping its opacity and blend mode if `keeps_compositing`, which a layered knockout depends on.
fn effects_content<T>(item: ItemRef<'_, T>, element: T, keeps_compositing: bool) -> Item<T> {
	match keeps_compositing {
		true => Item::from_parts(element, item.clone_item_attributes()),
		false => without_opacity_and_blend_mode(item, element),
	}
}

/// Draws the content `draw` draws through the last of the `runs` of `effects`, around the content drawn through the runs before it, each in its own effect space.
/// The innermost run fades the content by the `fill`, and each run around it takes the result within as its content, at full strength.
/// The outermost run draws in the `compositing` opacity and blend mode, layered if it says so, while those within it flatten into its content.
/// `draw_paint` draws each of the effects' drawn paints by its index among those in all of `effects`.
#[allow(clippy::too_many_arguments)]
fn draw_effect_runs(
	scene: &mut VelloSceneBuilder,
	effects: &Effects,
	runs: &[(DAffine2, Range<usize>)],
	fill: f32,
	(opacity, blend_mode, layered): (f32, BlendMode, bool),
	content_transform: DAffine2,
	bounds: Option<kurbo::Rect>,
	frame: Option<(DAffine2, f64)>,
	draw_paint: &dyn Fn(usize, &mut VelloSceneBuilder),
	draw: &mut dyn FnMut(&mut VelloSceneBuilder),
) {
	// Content without effects draws through a group of its own for a blend mode reading what lies beneath, though without bounds it reads nothing, as in SVG, so it draws natively faded by its fill
	let Some(((stamped_transform, rows), earlier)) = runs.split_last() else {
		if bounds.is_none() {
			scene.push_viewport_layer(blend_mode.to_peniko(), opacity * fill);
			draw(scene);
			return scene.pop_layer();
		}
		return scene.draw_effects(effects, fill, opacity, blend_mode, layered, bounds, DAffine2::IDENTITY, frame, &mut |_, _| {}, draw);
	};
	let space = effect_space(content_transform, *stamped_transform);
	let run = effects.run(rows.clone());

	// The run's drawn paints follow those of the rows before it
	let paints_before = effects.operations_in(0..rows.start).map(|operation| operation.drawn_paints().count()).sum::<usize>();
	let mut draw_run_paint = |index: usize, scene: &mut VelloSceneBuilder| draw_paint(paints_before + index, scene);

	if earlier.is_empty() {
		return scene.draw_effects(&run, fill, opacity, blend_mode, layered, bounds, space, frame, &mut draw_run_paint, draw);
	}

	// Blending onto what lies beneath, a fill moving the content toward neutral leaves the runs within at full strength
	let blends_onto_backdrop = layered && bounds.is_some() && EffectLayers::plan(&run, blend_mode, fill, layered).content_reads_backdrop(fill);
	let (inner_fill, outer_fill) = match blends_onto_backdrop && blend_mode.fill_moves_layer_toward_neutral() {
		true => (1., fill),
		false => (fill, 1.),
	};

	// The runs before this one paint past the content, which this run then reaches from
	let content_bounds = bounds.map_or([DVec2::ZERO; 2], |bounds| [DVec2::new(bounds.x0, bounds.y0), DVec2::new(bounds.x1, bounds.y1)]);
	let earlier_effects = effects.run(0..rows.start);
	let earlier_reach = earlier_effects.reach_around(content_transform, content_bounds, frame.map_or(0., |(_, overhang)| overhang));
	let earlier_bounds = bounds.map(|bounds| bounds.inflate(earlier_reach.x, earlier_reach.y));
	let earlier_frame = frame.map(|(frame, overhang)| (frame, overhang + earlier_reach.max_element()));

	// Blend If's ranges of what lies beneath fade every layer the item draws, as in SVG, so those stamped in the runs within join this run, which reads what lies beneath
	let mut run = run.into_owned();
	for operation in earlier_effects.operations() {
		if let EffectOperation::BlendIf(ranges) = operation
			&& !ranges.underlying.show_everything()
		{
			let underlying = EffectOperation::BlendIf(Box::new(BlendIfRanges {
				content: Default::default(),
				..*ranges
			}));
			let row = Item::new_from_element(graphic_types::Effect::new(&underlying)).with_attribute(ATTR_TRANSFORM, *stamped_transform);
			run.0.push(row);
		}
	}
	scene.draw_effects(
		&run,
		outer_fill,
		opacity,
		blend_mode,
		layered,
		earlier_bounds,
		space,
		earlier_frame,
		&mut draw_run_paint,
		&mut |scene| {
			let flattened = (1., BlendMode::Normal, false);

			// The runs within are drawn into this run's content, over nothing of their own, so they read nothing beneath them, as in SVG
			scene.draw_placed(kurbo::Affine::IDENTITY, |scene| {
				draw_effect_runs(scene, effects, earlier, inner_fill, flattened, content_transform, bounds, frame, draw_paint, draw)
			});
		},
	);
}

/// The item as content of its own, without the opacity and blend mode that act on its effects' result as a whole, which an image of it takes instead.
fn without_opacity_and_blend_mode<T>(item: ItemRef<'_, T>, element: T) -> Item<T> {
	let mut content = Item::from_parts(element, item.clone_item_attributes());
	content.remove_attribute::<f64>(ATTR_OPACITY);
	content.remove_attribute::<BlendMode>(ATTR_BLEND_MODE);
	content
}

/// How an endless item (a color or gradient filling everything) draws: its paint with `adjustments` carried out and faded by `fill`, though not the paint overlays among them,
/// in a layer of `opacity` and `blend_mode`, then each solid paint overlay in a layer of its own, a color over everything in that opacity and its own mode.
struct EndlessPaint {
	adjustments: Vec<Adjustment>,
	/// The content ranges of each Blend If, after how many of the adjustments it reads the paint's colors.
	blend_ifs: Vec<(usize, BlendIfStep)>,
	fill: f32,
	opacity: f32,
	blend_mode: BlendMode,
	/// Each overlay's color with its strength in alpha, and its layer's mode. It paints within the full-strength paint, which an endless gradient is taken to cover everywhere.
	overlays: Vec<(Color, BlendMode)>,
}

impl EndlessPaint {
	/// The fill to carry out along a gradient's ramp and the opacity of its layer. With nothing to carry out, the fill fades the layer instead, sparing a resampled ramp.
	fn ramp_fill_and_opacity(&self) -> (f32, f32) {
		match self.adjustments.is_empty() && self.blend_ifs.is_empty() {
			true => (1., self.opacity * self.fill),
			false => (self.fill, self.opacity),
		}
	}

	/// How strongly the Blend Ifs show the paint where it's `color`, each reading the color as the adjustments before it leave it.
	fn blend_if_weight(&self, color: Color) -> f32 {
		(self.blend_ifs.iter())
			.filter_map(|(before, step)| match step {
				BlendIfStep::Fade(ranges) => {
					let [red, green, blue, _] = adjusted_color(color, &self.adjustments[..*before]).to_gamma_srgb_channels();
					Some(ranges.weight([red, green, blue].map(f64::from)) as f32)
				}
				BlendIfStep::NextRun => None,
			})
			.product()
	}

	/// The color the paint shows where it's `color`, with the adjustments carried out over it and faded by the `fill`, and by each Blend If where it reads the paint.
	fn shown_color(&self, color: Color, fill: f32) -> Color {
		filled_color_with_blend_ifs(color, &self.adjustments, &self.blend_ifs, fill)
	}

	/// The gradient with the adjustments carried out along its ramp and faded as [`Self::shown_color`] fades a color, with the settings to read it with, or `None` with nothing to carry out.
	fn adjusted_gradient(&self, gradient: &Gradient, settings: GradientSettings, fill: f32) -> Option<(Gradient, GradientSettings)> {
		adjusted_gradient_with_blend_ifs(gradient, settings, &self.adjustments, &self.blend_ifs, fill)
	}
}

/// A vector's solid paints with adjustments carried out on their colors, and the effects left after those adjustments.
struct FoldedPaints {
	fill: Option<Graphic>,
	stroke: Option<Graphic>,
	remaining_effects: Effects,
}

/// How far `effects`, on content that `content_transform` places in the document, reach past it along the document's axes, counting those that `counts` accepts,
/// given how far the content already paints past its frame (its `overhang`). The content's `bounds` are found only for effects with a reach depending on them, like a radial blur.
fn effects_reach_around(effects: &Effects, content_transform: DAffine2, bounds: impl FnOnce() -> RenderBoundingBox, overhang: f64, counts: fn(&EffectOperation) -> bool) -> DVec2 {
	let bounds = match effects.reach_depends_on_size().then(bounds) {
		Some(RenderBoundingBox::Rectangle(bounds)) => bounds,
		_ => [DVec2::ZERO; 2],
	};
	effects.reach_around_by(content_transform, bounds, overhang, counts)
}

/// How far the effects of the items nested anywhere inside `graphic`, which `transform` places in the document, reach past its bounds along the document's axes, counting those that `counts` accepts.
/// Each item's effects take the size of its bounds (a list's whole bounds for its leaves), and how far the effects nested in it already paint past them.
fn nested_effects_reach(graphic: &Graphic, transform: DAffine2, counts: fn(&EffectOperation) -> bool) -> DVec2 {
	fn placed<T>(item: &Item<T>) -> (Option<&Effects>, DAffine2) {
		(item.attribute(ATTR_EFFECTS), item.attribute_cloned_or_default(ATTR_TRANSFORM))
	}
	fn leaves_reach<T>(list: &List<T>, leaf_reach: impl Fn((Option<&Effects>, DAffine2)) -> DVec2) -> DVec2 {
		(0..list.len())
			.map(|index| leaf_reach((list.attribute(ATTR_EFFECTS, index), list.attribute_cloned_or_default(ATTR_TRANSFORM, index))))
			.fold(DVec2::ZERO, DVec2::max)
	}

	// Found once for all of a list's leaves measuring from them
	let whole_bounds = std::cell::OnceCell::new();
	let whole_bounds = || *whole_bounds.get_or_init(|| drawn_bounding_box(graphic, transform));
	let leaf_reach =
		|(effects, item_transform): (Option<&Effects>, DAffine2)| effects.map_or(DVec2::ZERO, |effects| effects_reach_around(effects, transform * item_transform, whole_bounds, 0., counts));
	let group_reach = |element: &Graphic, effects: Option<&Effects>, content_transform: DAffine2| {
		let nested = nested_effects_reach(element, content_transform, counts);
		let own = effects.map_or(DVec2::ZERO, |effects| {
			effects_reach_around(effects, content_transform, || drawn_bounding_box(element, content_transform), nested.max_element(), counts)
		});
		own + nested
	};

	match graphic {
		Graphic::None(_) | Graphic::NoneList(_) | Graphic::StrokeList(_) => DVec2::ZERO,
		Graphic::Graphic(item) => group_reach(item.element(), item.attribute(ATTR_EFFECTS), transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM)),
		Graphic::Vector(item) => leaf_reach(placed(item)),
		Graphic::Image(item) => leaf_reach(placed(item)),
		Graphic::Brushwork(item) => leaf_reach(placed(item)),
		Graphic::Color(item) => leaf_reach(placed(item)),
		Graphic::Gradient(item) => leaf_reach(placed(item)),
		Graphic::Generator(item) => leaf_reach(placed(item)),
		Graphic::Text(item) => leaf_reach(placed(item)),
		Graphic::GraphicList(list) => (0..list.len())
			.filter_map(|index| {
				let content_transform = transform * list.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM, index);
				Some(group_reach(list.element(index)?, list.attribute(ATTR_EFFECTS, index), content_transform))
			})
			.fold(DVec2::ZERO, DVec2::max),
		Graphic::VectorList(list) => leaves_reach(list, leaf_reach),
		Graphic::ImageList(list) => leaves_reach(list, leaf_reach),
		Graphic::BrushworkList(list) => leaves_reach(list, leaf_reach),
		Graphic::ColorList(list) => leaves_reach(list, leaf_reach),
		Graphic::GradientList(list) => leaves_reach(list, leaf_reach),
		Graphic::GeneratorList(list) => leaves_reach(list, leaf_reach),
		Graphic::TextList(list) => leaves_reach(list, leaf_reach),
	}
}

/// The bounds of the items in `list`, as [`graphic_list_bounding_box`] finds them, each grown to the frames its effects and those nested anywhere inside it paint anywhere in, and by how far they paint past it.
pub fn graphic_list_painted_bounds(list: &List<Graphic>) -> RenderBoundingBox {
	let counts: fn(&EffectOperation) -> bool = |operation| !operation.paints_only_within_content();

	let item_bounds = |index| {
		let element = list.element(index)?;
		let transform = list.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM, index);
		let RenderBoundingBox::Rectangle(bounds) = graphic_thumbnail_bounding_box(element, transform) else {
			return None;
		};
		let frames = item_painted_frames(element, list.attribute(ATTR_EFFECTS, index), transform);
		let [min, max] = frames.map_or(bounds, |frames| Quad::combine_bounds(bounds, frames));

		let nested = nested_effects_reach(element, transform, counts);
		let own = (list.attribute::<Effects>(ATTR_EFFECTS, index)).map_or(DVec2::ZERO, |effects| {
			effects_reach_around(effects, transform, || drawn_bounding_box(element, transform), nested.max_element(), counts)
		});
		let reach = own + nested;
		Some([min - reach, max + reach])
	};

	match (0..list.len()).filter_map(item_bounds).reduce(Quad::combine_bounds) {
		Some(bounds) => RenderBoundingBox::Rectangle(bounds),
		None => graphic_list_bounding_box(list, DAffine2::IDENTITY),
	}
}

/// The effects' runs (see [`Effects::runs`]), split before each Gaussian blur varying its radius with other effects before it in its run, which it flattens anyway, unless it takes its results as maps.
/// One reads its input once per level, and browsers redo a filter's input for each read, so a fresh source keeps chained ones from multiplying the work.
fn svg_runs(effects: &Effects) -> Vec<(DAffine2, Range<usize>)> {
	let operations: Vec<EffectOperation> = effects.operations().collect();

	let mut runs = Vec::new();
	for (stamped_transform, rows) in effects.runs() {
		let mut start = rows.start;
		for index in rows.start + 1..rows.end {
			let gaussian = matches!(operations[index], EffectOperation::Blur { box_blur: false, .. });
			let masked_radius_blur = gaussian && operations[index].varies_blur_radius() && !operations[index].changes_nothing();
			let reads_input = !masked_radius_blur_takes_maps(&operations[start..index]);
			if masked_radius_blur && reads_input && operations[start..index].iter().any(|operation| !operation.changes_nothing()) {
				runs.push((stamped_transform, start..index));
				start = index;
			}
		}
		runs.push((stamped_transform, start..rows.end));
	}
	runs
}

/// Whether SVG takes the results of a Gaussian blur varying its radius after the `rows_before` it in its run as the GPU's maps, as it takes a box's.
/// After a Blend If fading the content by its own colors, the blur has the full-strength content and the faded one to blur, and a filter starting afresh before it takes only one.
fn masked_radius_blur_takes_maps(rows_before: &[EffectOperation]) -> bool {
	fades_content(rows_before)
}

/// The `layers` the GPU plans for its last run of effects, narrowed to the last split of that run (see [`svg_runs`]) starting `split_start` rows in, numbering the pieces within it.
/// The splits before it are flattened, so their rows draw no pieces but what lies beneath, which the last split copies for them.
fn layers_of_last_split(mut layers: EffectLayers, split_start: usize) -> EffectLayers {
	for layer in &mut layers.layers {
		layer.parts.retain(|part| !matches!(part, LayerPart::Piece(piece) if piece.capture.index < split_start));
		for part in &mut layer.parts {
			if let LayerPart::Piece(piece) = part {
				piece.capture.index -= split_start;
			}
		}
	}

	layers.flattened = layers.flattened.saturating_sub(split_start);
	layers.trailing_masks = layers.trailing_masks.start.saturating_sub(split_start)..layers.trailing_masks.end.saturating_sub(split_start);
	layers
}

/// Whether any item nested anywhere inside `graphic` reads what lies beneath it, by its effects (like a background blur) or by its blend mode. O(items inside).
fn nested_effects_read_backdrop(graphic: &Graphic) -> bool {
	fn item_reads<T>(item: &Item<T>) -> bool {
		let fill = item.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.) as f32;
		item.attribute::<Effects>(ATTR_EFFECTS).is_some_and(effects_read_backdrop) || item.attribute_cloned_or_default::<BlendMode>(ATTR_BLEND_MODE).layer_reads_backdrop(fill)
	}
	fn list_reads<T>(list: &List<T>, nested: impl Fn(&T) -> bool) -> bool {
		(0..list.len()).any(|index| {
			let fill = list.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, index, 1.) as f32;
			let blend_mode = list.attribute_cloned_or_default::<BlendMode>(ATTR_BLEND_MODE, index);
			let reads = list.attribute::<Effects>(ATTR_EFFECTS, index).is_some_and(effects_read_backdrop) || blend_mode.layer_reads_backdrop(fill);
			reads || list.element(index).is_some_and(&nested)
		})
	}

	match graphic {
		Graphic::None(_) | Graphic::NoneList(_) | Graphic::StrokeList(_) => false,
		Graphic::Graphic(item) => item_reads(item) || nested_effects_read_backdrop(item.element()),
		Graphic::Vector(item) => item_reads(item),
		Graphic::Image(item) => item_reads(item),
		Graphic::Brushwork(item) => item_reads(item),
		Graphic::Color(item) => item_reads(item),
		Graphic::Gradient(item) => item_reads(item),
		Graphic::Generator(item) => item_reads(item),
		Graphic::Text(item) => item_reads(item),
		Graphic::GraphicList(list) => list_reads(list, nested_effects_read_backdrop),
		Graphic::VectorList(list) => list_reads(list, |_| false),
		Graphic::ImageList(list) => list_reads(list, |_| false),
		Graphic::BrushworkList(list) => list_reads(list, |_| false),
		Graphic::ColorList(list) => list_reads(list, |_| false),
		Graphic::GradientList(list) => list_reads(list, |_| false),
		Graphic::GeneratorList(list) => list_reads(list, |_| false),
		Graphic::TextList(list) => list_reads(list, |_| false),
	}
}

/// Wraps an item's SVG `content` in its effects' groups, if it has effects SVG carries out: one for each layer the last run draws, applying the layer's filter, the item's opacity, and the layer's blend mode.
/// The layers are siblings so each blends onto what lies beneath the item, with the content (inside the groups of the runs before the last) drawn once in its own layer's group and referenced by the others,
/// or copied into them where it holds canvases standing in for images in the viewport, which a `<use>` copy leaves out.
/// The leading masks wrap the content's markup itself, so every layer takes the masked content, and the trailing masks apply to each layer after its filter.
/// What lies beneath, cut to the masked content, takes the other masks too, any fading the finished layer with the content.
fn render_svg_through_filters(render: &mut SvgRender, effects: Option<SvgEffects>, opacity: f32, content: impl FnOnce(&mut SvgRender)) {
	let Some(SvgEffects {
		inner,
		layers,
		spaces,
		content_id,
		draws_to_canvases,
		leading_mask,
		trailing_mask,
		layer_fade_mask,
		reads_backdrop,
		backdrop,
		backdrop_cut_depth,
		backdrop_masks,
		blend_if_mask,
		layer_blend,
		content_blends,
	}) = effects
	else {
		return content(render);
	};

	// The other layers each stand in for their copy until the content's markup shows which kind it can be
	let stand_in = content_id.as_ref().map(|id| format!("<!--{id}-->"));
	let layers_start = render.svg.len();

	// Each layer transforms from the last run's effect space into the user space
	let transform = spaces.as_ref().and_then(|spaces| spaces.last()).copied().unwrap_or_default();
	let matrix = format_transform_matrix(transform);

	// The content's markup through the runs before the last for the other layers to copy, and through the GPU's earlier runs to cut what lies beneath
	let keeps_markup = stand_in.is_some() || backdrop.is_some();
	let (mut content_markup, mut cut_markup): (Option<String>, Option<String>) = (None, None);
	let mut content = Some(content);
	let mut draw_content = |render: &mut SvgRender| {
		let Some(content) = content.take() else { return };
		let mut content = Some(content);
		let group = render.open_groups.groups.len() - 1;
		let cut_depth = backdrop.is_some().then_some(backdrop_cut_depth);
		cut_markup = render_svg_filter_groups(render, &inner, spaces.as_deref(), cut_depth, &mut |render| {
			let Some(content) = content.take() else { return };
			match &leading_mask {
				Some(mask) => render.parent_tag("g", |attributes| attributes.push("mask", mask.clone()), content),
				None => content(render),
			}
		});
		if keeps_markup {
			let start = render.open_groups.groups[group].content_start;
			content_markup = Some(render.svg[start..].iter().map(SvgSegment::as_str).collect());
		}
	};

	let mut draw_layer = |render: &mut SvgRender, layer: &SvgLayer, compositing: bool| {
		// The group fading the content's finished layer with what lies beneath takes the layer's transform and trailing mask
		let in_faded_layer = !compositing && layer.holds_content && layer_fade_mask.is_some();
		let layer_transform = if in_faded_layer { DAffine2::IDENTITY } else { transform };

		render.parent_tag(
			"g",
			|attributes| {
				// A mode `mix-blend-mode` lacks, without what lies beneath to blend onto, draws normally
				let blends = compositing && layer.blend_mode != BlendMode::default() && !layer.blend_mode.reads_backdrop();
				let fades = compositing && opacity < 1.;
				if !matrix.is_empty() && !in_faded_layer {
					attributes.push(ATTR_TRANSFORM, matrix.clone());
				}
				if let Some(filter) = layer.filters.last() {
					attributes.push("filter", filter.clone());
				}
				let trailing_mask = trailing_mask.as_ref().filter(|_| !in_faded_layer);
				if let Some(mask) = trailing_mask {
					attributes.push("mask", mask.clone());
				}
				// With nothing else to isolate it, the content still blends within its own group, as the GPU renders it offscreen
				if reads_backdrop && layer.holds_content && layer.filters.is_empty() && trailing_mask.is_none() && !fades && !blends {
					attributes.push("style", "isolation: isolate");
				}
				if fades {
					attributes.push("opacity", opacity.to_string());
				}
				if blends {
					attributes.push("style", layer.blend_mode.render());
				}
				if let Some(mask) = blend_if_mask.as_ref().filter(|_| compositing) {
					attributes.push_backdrop("mask", mask);
				}
			},
			|render| {
				let outside_transform = render.transform;
				render.transform = outside_transform * layer_transform;
				let earlier_filters = &layer.filters[..layer.filters.len().saturating_sub(1)];
				render_svg_nested_filters(render, earlier_filters, &mut |render| match (&content_id, &stand_in, layer.holds_content) {
					(Some(id), _, true) => render.parent_tag("g", |attributes| attributes.push("id", id.clone()), &mut draw_content),
					(_, Some(stand_in), false) => render.leaf_node(stand_in.clone()),
					_ => draw_content(render),
				});

				// Browsers cull and cut a filtered group by its children's geometry, so an unpainted rectangle spans the filter's region
				if let Some([min, max]) = layer.region {
					render.leaf_tag("rect", |attributes| {
						attributes.push("x", min.x.to_string());
						attributes.push("y", min.y.to_string());
						attributes.push("width", (max.x - min.x).to_string());
						attributes.push("height", (max.y - min.y).to_string());
						attributes.push("fill", "none");
					});
				}
				render.transform = outside_transform;
			},
		);
	};

	for layer in &layers {
		// What lies beneath, filtered, goes beneath the content's filtered group in a group taking the layer's opacity and blend mode.
		// So does a transformed layer beside Blend If's mask, which measures in the user space of the group taking it, and a layer blending onto what lies beneath.
		let backdrop = backdrop.as_ref().filter(|_| layer.holds_content);

		// The content's layer blends by its blend, and a piece's layer in a mode `mix-blend-mode` lacks by its own mode at full strength, onto the same copy
		let piece_blend = layer_blend
			.as_ref()
			.filter(|_| !layer.holds_content && layer.blend_mode.reads_backdrop())
			.map(|blend| blend.with_mode(layer.blend_mode));
		let layer_blend = match layer.holds_content {
			true => layer_blend.as_ref().filter(|_| content_blends),
			false => piece_blend.as_ref(),
		};
		if backdrop.is_none() && layer_blend.is_none() && (blend_if_mask.is_none() || matrix.is_empty()) {
			draw_layer(render, layer, true);
			continue;
		}

		let draw_contents = |render: &mut SvgRender| {
			// Its markup lies in the last run's effect space, like the layer's content
			if let Some(backdrop) = backdrop {
				let masked = (backdrop_masks.iter()).fold(backdrop.markup.clone(), |markup, mask| format!(r#"<g mask="{mask}">{markup}</g>"#));
				if let Some(mask) = &layer_fade_mask {
					return render.parent_tag(
						"g",
						|attributes| {
							if !matrix.is_empty() {
								attributes.push(ATTR_TRANSFORM, matrix.clone());
							}
							attributes.push("mask", mask.clone());
						},
						|render| {
							let outside_transform = render.transform;
							render.transform = outside_transform * transform;
							render.leaf_node(SvgSegment::Backdrop(masked));
							draw_layer(render, layer, false);
							render.transform = outside_transform;
						},
					);
				}
				let markup = if matrix.is_empty() { masked } else { format!(r#"<g transform="{matrix}">{masked}</g>"#) };
				render.leaf_node(SvgSegment::Backdrop(markup));
			}
			draw_layer(render, layer, false);
		};

		// Blend If's mask fades the layer once it's blended
		match (layer_blend, &blend_if_mask) {
			(Some(layer_blend), None) => svg_layer_blend::draw_blended_layer(render, layer_blend, opacity, draw_contents),
			(Some(layer_blend), Some(mask)) => render.parent_tag(
				"g",
				|attributes| attributes.push_backdrop("mask", mask),
				|render| svg_layer_blend::draw_blended_layer(render, layer_blend, opacity, draw_contents),
			),
			(None, _) => render.parent_tag(
				"g",
				|attributes| {
					if opacity < 1. {
						attributes.push("opacity", opacity.to_string());
					}
					if layer.blend_mode != BlendMode::default() && !layer.blend_mode.reads_backdrop() {
						attributes.push("style", layer.blend_mode.render());
					}
					if let Some(mask) = &blend_if_mask {
						attributes.push_backdrop("mask", mask);
					}
				},
				draw_contents,
			),
		}
	}

	let Some(markup) = content_markup else { return };
	let draws_canvases = markup.contains("data-canvas-placeholder") || (draws_to_canvases && deferred_image::holds_image_markers(&markup));
	if let (Some(id), Some(stand_in)) = (&content_id, &stand_in) {
		let copy = if draws_canvases { markup.clone() } else { format!(r##"<use href="#{id}" />"##) };

		// Content drawn inside may have wrapped what lies beneath it at outer levels, which only moves the stand-ins later
		for segment in render.svg[layers_start..].iter_mut().filter(|segment| segment.as_str() == stand_in) {
			*segment = copy.clone().into();
		}
	}

	if let Some(backdrop) = backdrop {
		let markup = match draws_canvases {
			true => {
				let [min, max] = backdrop.content_bounds;
				let rect = format!(r#"<rect x="{}" y="{}" width="{}" height="{}" />"#, min.x, min.y, max.x - min.x, max.y - min.y);
				match &leading_mask {
					Some(mask) => format!(r#"<g mask="{mask}">{rect}</g>"#),
					None => rect,
				}
			}
			false => cut_markup.unwrap_or(markup),
		};
		write!(render.svg_defs, "{}{markup}</mask>", backdrop.mask_tag).unwrap();
	}
}

/// Wraps `content` in the group of the last of the `filters` (innermost first, and none for a run SVG's own masks carry out), around the groups of those before it,
/// each transforming into its run's effect space in `spaces`. Inside the innermost group, the content returns to the user space it's drawn in.
/// Returns the markup within the groups of the first `captured_depth` filters, if asked for, which lies in the effect space of the run after them.
fn render_svg_filter_groups(render: &mut SvgRender, filters: &[Vec<String>], spaces: Option<&[DAffine2]>, captured_depth: Option<usize>, content: &mut dyn FnMut(&mut SvgRender)) -> Option<String> {
	// The markup drawn at this depth is all that the group open around it holds
	let group = render.open_groups.groups.len().saturating_sub(1);
	let captured = |render: &SvgRender| -> Option<String> {
		if captured_depth != Some(filters.len()) {
			return None;
		}
		let start = render.open_groups.groups.get(group)?.content_start;
		Some(render.svg[start..].iter().map(SvgSegment::as_str).collect())
	};

	let Some((filter, inner_filters)) = filters.split_last() else {
		match spaces.and_then(|spaces| spaces.first()) {
			Some(innermost_space) => render_svg_transformed(render, innermost_space.inverse(), content),
			None => content(render),
		}
		return captured(render);
	};

	// The group transforms from its run's effect space into the space of the run outside it
	let index = inner_filters.len();
	let transform = spaces.map(|spaces| match spaces.get(index + 1) {
		Some(outside_space) => outside_space.inverse() * spaces[index],
		None => spaces[index],
	});

	let mut inner_captured = None;
	render.parent_tag(
		"g",
		|attributes| {
			let matrix = transform.map(format_transform_matrix).unwrap_or_default();
			if !matrix.is_empty() {
				attributes.push(ATTR_TRANSFORM, matrix);
			}
			if let Some(last) = filter.last() {
				attributes.push("filter", last.clone());
			}
		},
		|render| {
			let outside_transform = render.transform;
			render.transform = outside_transform * transform.unwrap_or_default();
			let earlier_filters = &filter[..filter.len().saturating_sub(1)];
			render_svg_nested_filters(render, earlier_filters, &mut |render| {
				inner_captured = render_svg_filter_groups(render, inner_filters, spaces, captured_depth, content);
			});
			render.transform = outside_transform;
		},
	);
	captured(render).or(inner_captured)
}

/// Wraps `content` in a group for each of the `filters` (innermost first), so each carries out its filter on the result of those inside it.
fn render_svg_nested_filters(render: &mut SvgRender, filters: &[String], content: &mut dyn FnMut(&mut SvgRender)) {
	let Some((filter, inner_filters)) = filters.split_last() else { return content(render) };
	render.parent_tag(
		"g",
		|attributes| attributes.push("filter", filter.clone()),
		|render| render_svg_nested_filters(render, inner_filters, content),
	);
}

/// Wraps `content` in a group placing it by `transform`, keeping the render's transform into the document in step.
fn render_svg_transformed(render: &mut SvgRender, transform: DAffine2, content: &mut dyn FnMut(&mut SvgRender)) {
	let matrix = format_transform_matrix(transform);
	if matrix.is_empty() {
		return content(render);
	}

	render.parent_tag(
		"g",
		|attributes| attributes.push(ATTR_TRANSFORM, matrix),
		|render| {
			let outside_transform = render.transform;
			render.transform = outside_transform * transform;
			content(render);
			render.transform = outside_transform;
		},
	);
}

/// Draws an item's SVG `content` within a group taking its `mask` and blend mode, if it has a mask.
fn render_svg_within_mask(render: &mut SvgRender, mask: Option<String>, blend_mode: BlendMode, content: impl FnOnce(&mut SvgRender)) {
	let Some(mask) = mask else { return content(render) };

	render.parent_tag(
		"g",
		|attributes| {
			attributes.push("mask", mask);
			if blend_mode != BlendMode::default() {
				attributes.push("style", blend_mode.render());
			}
		},
		content,
	);
}

/// Markup standing in for an image the GPU renders of an item whose effects hold one that SVG filters can't carry out, or whose paint SVG only approximates.
struct DeferredMarkup {
	id: u64,
	/// The content's extent with how far its effects reach past it, in the user space the markup is drawn in.
	bounds: [DVec2; 2],
	/// The reference for the mask fading the image by Blend If's ranges of what lies beneath, if any.
	mask: Option<String>,
	/// What the image blends onto by a mode `mix-blend-mode` lacks, if anything lies beneath it, with where its markup starts among the render's segments.
	layer_blend: Option<(SvgLayerBlend, usize)>,
	/// The item's opacity, which the image takes, or else the blend.
	opacity: f32,
	/// Whether the opacity takes the item's fill too, as it does without effects, so the image's content leaves the fill out.
	opacity_takes_fill: bool,
}

impl SvgRender {
	/// Whether images the GPU renders can replace the markup drawn now, unlike in masks and paints, nested markup no image can replace, or in deferred content, whose image holds it already.
	pub(crate) fn images_replace_markup(&self, render_params: &RenderParams) -> bool {
		!self.drawing_deferred_markup && !render_params.for_mask && !render_params.inside_pattern
	}

	/// Notes that content drawn now leaves out what only the GPU draws, so a paint holding it becomes the GPU's image.
	pub(crate) fn leave_out_for_gpu(&mut self, render_params: &RenderParams) {
		if render_params.inside_pattern && !self.drawing_deferred_markup {
			self.paint_needs_gpu = true;
		}
	}

	/// Takes on the GPU's maps and images for the markup of the `nested` render, which this one holds, and what that markup leaves out.
	pub(crate) fn take_gpu_images(&mut self, nested: &mut SvgRender, render_params: &RenderParams) {
		self.effect_maps.append(&mut nested.effect_maps);
		self.deferred_images.append(&mut nested.deferred_images);
		if nested.paint_needs_gpu {
			self.leave_out_for_gpu(render_params);
		}
	}
}

/// The render parameters for content blending onto what's drawn beneath it by a mode CSS lacks, which in the viewport embed its images rather than draw them through canvases,
/// since the masks blending it read their pixels.
fn embedding_images_to_blend<'a>(render: &SvgRender, render_params: &'a RenderParams, compositing: &ItemCompositing) -> Cow<'a, RenderParams> {
	let blends = || compositing.layered && compositing.effects.is_some() && (compositing.layer_reads_backdrop() || compositing.pieces_read_backdrop());
	match render_params.to_canvas() && blends() && render.draws_beneath() {
		true => Cow::Owned(RenderParams {
			embeds_images: true,
			..render_params.clone()
		}),
		false => Cow::Borrowed(render_params),
	}
}

/// Opens markup standing in for an image the GPU renders of an item, if SVG filters can't carry out all its effects or SVG only approximates its paint, which [`finish_deferred_markup`] then closes.
/// `bounds` gives the content's extent in the current user space, and `overhang` how far it already paints past its frame there, as a group's nested effects do.
/// Endless content, like a color or gradient filling everything, is given its extent but isn't `bounded`.
/// Returns the compositing the markup then draws in, which leaves out what a blend around it carries out.
fn start_deferred_markup<'a>(
	render: &mut SvgRender,
	render_params: &RenderParams,
	compositing: &ItemCompositing<'a>,
	bounds: impl FnOnce() -> RenderBoundingBox,
	bounded: bool,
	overhang: f64,
) -> (Option<DeferredMarkup>, ItemCompositing<'a>) {
	// A paint alone takes an image only where the effects' layers composite as one, as nothing beneath the image reaches them to blend with
	let paint_falls_short = compositing.svg_approximates_paint && compositing.layers().is_none_or(|layers| layers.layers.len() <= 1 && !layers.reads_around_backdrop());
	let effects_fall_short = !compositing.svg_expresses_effects();
	if !(paint_falls_short || effects_fall_short) || !render.transform.matrix2.determinant().is_normal() {
		return (None, *compositing);
	}

	// Where no image can replace the markup, SVG's stand-in for a paint it only approximates draws, but effects needing the GPU leave their part out
	if !render.images_replace_markup(render_params) {
		if effects_fall_short {
			render.leave_out_for_gpu(render_params);
		}
		return (None, *compositing);
	}
	let RenderBoundingBox::Rectangle([min, max]) = bounds() else { return (None, *compositing) };

	// The image covers how far the effects reach past the content, measured in this user space, where effects relative to its extent take its size
	let reach = compositing.reach_around([min, max], overhang);
	let reached = [min - reach, max + reach];

	// The image, rendered on its own, reads nothing beneath it, so a mask applies Blend If's ranges of what lies beneath to it, copied before the image's markup begins
	let underlying = compositing.underlying_ranges_read(bounded);
	let mask = (!underlying.is_empty())
		.then(|| svg_blend_if::underlying_mask(render, &underlying, reached, DVec2::ZERO, render_params))
		.flatten();

	// A mode `mix-blend-mode` lacks blends the image as it blends markup, onto a copy of what lies beneath taken before the image's markup begins.
	// Pieces of effects in layers of their own keep their modes only within the image, which then blends whole at full strength, its content faded by the fill.
	let (blend_mode, fill) = (compositing.blend_mode, compositing.effects.map_or(1., |(_, fill)| fill));
	let moves_by_fill = blend_mode.fill_moves_layer_toward_neutral() && !compositing.layers().is_some_and(|layers| layers.layers.len() > 1);
	let layer_blend = (compositing.layered && bounded && compositing.layer_reads_backdrop())
		.then(|| {
			let pixel = spans_along_axes(render.transform.matrix2.inverse());
			let blend_fill = if moves_by_fill { fill } else { 1. };
			let blend = SvgLayerBlend::new(render, render_params, blend_mode, [reached[0] - pixel, reached[1] + pixel], blend_fill as f64);
			(blend, render.svg.len())
		})
		.filter(|(blend, _)| blend.blends());

	// The blend fades the markup standing in for the image, and moves it by the fill if it does that
	let within = match &layer_blend {
		Some((blend, _)) => ItemCompositing {
			opacity: 1.,
			effects: compositing.effects.map(|(effects, fill)| (effects, if blend.moves_by_fill() { 1. } else { fill })),
			..*compositing
		},
		None => *compositing,
	};

	let id = generate_uuid();
	render.leaf_node(deferred_image::image_markers(id).0);
	render.drawing_deferred_markup = true;

	let markup = DeferredMarkup {
		id,
		bounds: reached,
		mask,
		layer_blend,
		opacity: compositing.opacity,
		opacity_takes_fill: compositing.effects.is_none(),
	};
	(Some(markup), within)
}

/// Closes the markup [`start_deferred_markup`] opened, if it did, recording the item `content` makes without its opacity and blend mode for the GPU to render.
fn finish_deferred_markup(render: &mut SvgRender, markup: Option<DeferredMarkup>, render_params: &RenderParams, blend_mode: BlendMode, content: impl FnOnce() -> Graphic) {
	let Some(DeferredMarkup {
		id,
		bounds,
		mask,
		layer_blend,
		opacity,
		opacity_takes_fill,
	}) = markup
	else {
		return;
	};

	render.drawing_deferred_markup = false;
	render.leaf_node(deferred_image::image_markers(id).1);

	// The image blending onto what lies beneath takes the blend's groups around it, and Blend If's mask around those, embedded so the masks within read its pixels
	let mut content = content();
	if opacity_takes_fill {
		without_fill(&mut content);
	}
	let (opacity, blend_mode, mask, render_params) = match layer_blend {
		Some((blend, start)) if svg_layer_blend::wrap_blended_layer(render, &blend, opacity, start) => {
			if let Some(mask) = &mask {
				render.svg.insert(start, SvgSegment::Slice(">"));
				render.svg.insert(start, SvgSegment::Backdrop(format!(r#" mask="{mask}""#)));
				render.svg.insert(start, SvgSegment::Slice("<g"));
				render.svg.push(SvgSegment::Slice("</g>"));
			}

			// A fill moving the content toward neutral leaves the image at full strength, for the blend to move it
			if blend.moves_by_fill() {
				without_fill(&mut content);
			}

			let render_params = RenderParams {
				embeds_images: true,
				..render_params.clone()
			};
			(1., BlendMode::Normal, None, render_params)
		}
		_ if blend_mode.reads_backdrop() => (opacity, BlendMode::Normal, mask, render_params.clone()),
		_ => (opacity, blend_mode, mask, render_params.clone()),
	};

	render.deferred_images.push(DeferredImage {
		id,
		content: DeferredContent::Item(content),
		render_params,
		user_to_document: render.transform,
		bounds,
		margin: render.ancestors_reach,
		opacity,
		blend_mode,
		mask,
	});
}

/// Removes the fill from the item `graphic` holds, if it's one item.
fn without_fill(graphic: &mut Graphic) {
	match graphic {
		Graphic::Graphic(item) => _ = item.remove_attribute::<f64>(ATTR_OPACITY_FILL),
		Graphic::Vector(item) => _ = item.remove_attribute::<f64>(ATTR_OPACITY_FILL),
		Graphic::Image(item) => _ = item.remove_attribute::<f64>(ATTR_OPACITY_FILL),
		Graphic::Brushwork(item) => _ = item.remove_attribute::<f64>(ATTR_OPACITY_FILL),
		Graphic::Color(item) => _ = item.remove_attribute::<f64>(ATTR_OPACITY_FILL),
		Graphic::Gradient(item) => _ = item.remove_attribute::<f64>(ATTR_OPACITY_FILL),
		Graphic::Generator(item) => _ = item.remove_attribute::<f64>(ATTR_OPACITY_FILL),
		Graphic::Text(item) => _ = item.remove_attribute::<f64>(ATTR_OPACITY_FILL),
		_ => {}
	}
}

/// Whether SVG filter primitives can carry out the effect operation, rather than leaving it undone.
fn svg_expresses(operation: &EffectOperation) -> bool {
	match operation {
		EffectOperation::Adjustment(adjustment) => svg_expresses_adjustment(adjustment),
		// No primitive resamples as the GPU does: browsers displace with nearest-neighbor sampling, and nothing blurs along a line or averages a cell
		EffectOperation::MotionBlur { .. }
		| EffectOperation::RadialBlur { .. }
		| EffectOperation::Twirl { .. }
		| EffectOperation::Pinch { .. }
		| EffectOperation::Spherize { .. }
		| EffectOperation::PolarCoordinates { .. }
		| EffectOperation::Warp { .. }
		| EffectOperation::Ripple { .. }
		| EffectOperation::Wave { .. }
		| EffectOperation::Displace { .. }
		| EffectOperation::Pixelate { .. }
		| EffectOperation::ColorHalftone { .. } => false,
		_ => true,
	}
}

/// Whether SVG's color primitives can carry out the adjustment, which [`SvgFilterPrimitives::adjust`] otherwise leaves undone.
fn svg_expresses_adjustment(adjustment: &Adjustment) -> bool {
	use graphic_types::adjustment::DesaturateMethod;

	match adjustment {
		Adjustment::Threshold { .. } | Adjustment::GradientMap { .. } | Adjustment::ChannelMixer(_) | Adjustment::ColorOverlay { .. } | Adjustment::ShuffleChannels(_) => true,
		Adjustment::Desaturate { method } => matches!(
			method,
			DesaturateMethod::LuminanceRec709 | DesaturateMethod::ChannelsAverage | DesaturateMethod::LumaRec709 | DesaturateMethod::LumaRec601
		),
		_ => adjustment.is_per_channel(),
	}
}

/// Builds the primitives of an SVG filter, naming each result so later primitives can take it as an input.
#[derive(Default)]
struct SvgFilterPrimitives {
	markup: String,
	count: usize,
	maps: Vec<SvgEffectMap>,
}

impl SvgFilterPrimitives {
	/// Appends a primitive tag with `attributes` (and `children`, if any), returning the name of its result.
	fn push(&mut self, tag: &str, attributes: &str, children: &str) -> String {
		self.count += 1;
		let result = format!("effect-{}", self.count);

		match children.is_empty() {
			true => write!(self.markup, r#"<{tag} {attributes} result="{result}" />"#),
			false => write!(self.markup, r#"<{tag} {attributes} result="{result}">{children}</{tag}>"#),
		}
		.unwrap();

		result
	}

	/// The sum of two premultiplied images, for composites whose terms SVG's other operators can't express.
	fn add(&mut self, first: &str, second: &str) -> String {
		self.push("feComposite", &format!(r#"in="{first}" in2="{second}" operator="arithmetic" k2="1" k3="1""#), "")
	}

	/// Places what lies `beneath` under the full-strength content and the faded fill, so a pixel filter after it (a blur, an adjustment, a mask, or a feather) processes them together.
	fn merge_beneath(&mut self, full: &mut String, filled: &mut Option<String>, beneath: Option<String>) {
		let Some(beneath) = beneath else { return };

		*filled = filled.take().map(|filled| self.composite_beneath(&filled, &beneath));
		*full = self.composite_beneath(full, &beneath);
	}

	/// A paint's markup, drawn in the user space, as an image filling the `region` of it from its minimum to its maximum corner.
	/// Filters take outside graphics only as images, which an embedded SVG document keeps portable to viewers that can't reference elements.
	fn paint_image(&mut self, markup: &str, [min, max]: [DVec2; 2]) -> String {
		use base64::Engine;

		let size = max - min;
		let document = format!(
			r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:graphite="https://graphite.art" viewBox="{} {} {} {}" width="{}" height="{}" preserveAspectRatio="none">{markup}</svg>"#,
			min.x, min.y, size.x, size.y, size.x, size.y
		);
		let href = format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(document));

		let placement = format!(r#"x="{}" y="{}" width="{}" height="{}" preserveAspectRatio="none""#, min.x, min.y, size.x, size.y);
		self.push("feImage", &format!(r#"href="{href}" {placement}"#), "")
	}

	/// Opaque copies of the `image` and `paint` blended by the mode in the color `space` ("sRGB" or "linearRGB"), along with the image's opaque copy, or `None` for a mode that mixes no color.
	/// The modes SVG lacks are built from other primitives.
	fn opaque_blend(&mut self, image: &str, paint: &str, blend_mode: BlendMode, space: &str) -> Option<(String, String)> {
		use BlendMode::*;

		let space = format!(r#"color-interpolation-filters="{space}""#);
		let arithmetic = |primitives: &mut Self, first: &str, second: &str, [k1, k2, k3, k4]: [f64; 4]| {
			primitives.push(
				"feComposite",
				&format!(r#"in="{first}" in2="{second}" operator="arithmetic" k1="{k1}" k2="{k2}" k3="{k3}" k4="{k4}" {space}"#),
				"",
			)
		};
		let transfer = |primitives: &mut Self, input: &str, function: &str| {
			let functions = ["R", "G", "B"].map(|channel| format!("<feFunc{channel} {function} />")).concat();
			primitives.push("feComponentTransfer", &format!(r#"in="{input}" {space}"#), &functions)
		};
		let blend = |primitives: &mut Self, source: &str, backdrop: &str, mode: &str| primitives.push("feBlend", &format!(r#"in="{source}" in2="{backdrop}" mode="{mode}" {space}"#), "");
		let composite = |primitives: &mut Self, first: &str, second: &str, operator: &str| primitives.push("feComposite", &format!(r#"in="{first}" in2="{second}" operator="{operator}" {space}"#), "");

		// Straight colors made opaque, so every primitive below blends whole colors
		let opaque = |primitives: &mut Self, input: &str| primitives.push("feColorMatrix", &format!(r#"in="{input}" type="matrix" values="1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 0 0 0 0 1" {space}"#), "");
		let backdrop = opaque(self, image);
		let source = opaque(self, paint);
		let doubled = |primitives: &mut Self| transfer(primitives, &source, r#"type="linear" slope="2""#);
		let doubled_less_one = |primitives: &mut Self| transfer(primitives, &source, r#"type="linear" slope="2" intercept="-1""#);

		// Whichever of the backdrop or source has the lower luma, or the higher if `lighter`
		let pick_by_luma = |primitives: &mut Self, lighter: bool| {
			let luma = |primitives: &mut Self, input: &str| {
				primitives.push(
					"feColorMatrix",
					&format!(r#"in="{input}" type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0.3 0.59 0.11 0 0" {space}"#),
					"",
				)
			};
			let (backdrop_luma, source_luma) = (luma(primitives, &backdrop), luma(primitives, &source));
			// Half the difference past a middle, in alpha, which a step turns into where the backdrop wins
			let difference = arithmetic(primitives, &backdrop_luma, &source_luma, [0., 0.5, -0.5, 0.5]);
			let steps = if lighter { "0 1" } else { "1 0" };
			let backdrop_wins = primitives.push(
				"feComponentTransfer",
				&format!(r#"in="{difference}" {space}"#),
				&format!(r#"<feFuncA type="discrete" tableValues="{steps}" />"#),
			);
			let kept = composite(primitives, &backdrop, &backdrop_wins, "in");
			let taken = composite(primitives, &source, &backdrop_wins, "out");
			arithmetic(primitives, &kept, &taken, [0., 1., 1., 0.])
		};

		let blended = match blend_mode {
			BlendMode::LinearBurn => arithmetic(self, &source, &backdrop, [0., 1., 1., -1.]),
			BlendMode::LinearDodge => arithmetic(self, &source, &backdrop, [0., 1., 1., 0.]),
			BlendMode::LinearLight => arithmetic(self, &source, &backdrop, [0., 2., 1., -1.]),
			// The backdrop less the source is one less the inverted backdrop plus the source, which clips at zero where it should
			BlendMode::Subtract => {
				let inverted = transfer(self, &backdrop, r#"type="table" tableValues="1 0""#);
				let sum = arithmetic(self, &source, &inverted, [0., 1., 1., 0.]);
				transfer(self, &sum, r#"type="table" tableValues="1 0""#)
			}
			BlendMode::PinLight => {
				let (doubled, doubled_less_one) = (doubled(self), doubled_less_one(self));
				let darkened = blend(self, &doubled, &backdrop, "darken");
				blend(self, &doubled_less_one, &darkened, "lighten")
			}
			// A ramp a 256th wide around where the channels sum to 1
			BlendMode::HardMix => arithmetic(self, &source, &backdrop, [0., 255., 256., -255.]),
			// Color Burn by twice the source where it's dark, and Color Dodge by twice it less one where it's light
			BlendMode::VividLight => {
				let (doubled, doubled_less_one) = (doubled(self), doubled_less_one(self));
				let burned = blend(self, &doubled, &backdrop, "color-burn");
				let dodged = blend(self, &doubled_less_one, &backdrop, "color-dodge");
				let light = transfer(self, &source, r#"type="discrete" tableValues="0 1""#);
				let dark = transfer(self, &source, r#"type="discrete" tableValues="1 0""#);
				let burned = arithmetic(self, &burned, &dark, [1., 0., 0., 0.]);
				let dodged = arithmetic(self, &dodged, &light, [1., 0., 0., 0.]);
				arithmetic(self, &burned, &dodged, [0., 1., 1., 0.])
			}
			BlendMode::DarkerColor => pick_by_luma(self, false),
			BlendMode::LighterColor => pick_by_luma(self, true),
			// Dividing by the paint is Color Dodge by its inverse, which keeps black backdrops black just as Divide does
			Divide => {
				let inverted = transfer(self, &source, r#"type="table" tableValues="1 0""#);
				blend(self, &inverted, &backdrop, "color-dodge")
			}
			_ => blend(self, &source, &backdrop, blend_mode.to_svg_style_name()?),
		};
		Some((backdrop, blended))
	}

	/// The `tinted` image placed over the `image` within the full-strength content, keeping the image's alpha.
	fn atop_within(&mut self, image: &str, tinted: &str, full_content: &str) -> String {
		let within = self.push("feComposite", &format!(r#"in="{tinted}" in2="{full_content}" operator="in""#), "");
		let uncovered = self.push("feComposite", &format!(r#"in="{image}" in2="{tinted}" operator="out""#), "");
		self.add(&within, &uncovered)
	}

	/// The image with the shadows and glows `beneath` it.
	fn composite_beneath(&mut self, image: &str, beneath: &str) -> String {
		self.push("feComposite", &format!(r#"in="{image}" in2="{beneath}" operator="over""#), "")
	}

	/// A placeholder for the map of an effect's coverage that `capture` names, which the GPU renders, returning the name of the result it stands for.
	/// Until it's resolved, the placeholder covers nothing.
	fn map(&mut self, capture: EffectCapture) -> String {
		self.map_unresolved_as(capture, Color::TRANSPARENT)
	}

	/// Like [`Self::map`], with the placeholder flooding the region with `flood` until it's resolved, the value that leaves the effect out where it can.
	/// A map already taken for the same capture is read again.
	fn map_unresolved_as(&mut self, capture: EffectCapture, flood: Color) -> String {
		if let Some(map) = self.maps.iter().find(|map| map.capture == capture) {
			return map.result.clone();
		}

		self.count += 1;
		let result = format!("effect-{}", self.count);
		let id = generate_uuid();

		self.markup.push_str(&deferred_image::map_placeholder(id, &result, flood));
		self.maps.push(SvgEffectMap { id, capture, result: result.clone() });
		result
	}

	/// Like [`Self::map`], with a primitive `tag` of `attributes` standing for the map until the GPU resolves it, such as an approximation of the effect.
	fn map_standing_in(&mut self, capture: EffectCapture, tag: &str, attributes: &str) -> String {
		self.count += 1;
		let result = format!("effect-{}", self.count);
		let id = generate_uuid();

		let stand_in = format!(r#"<{tag} {attributes} result="{result}" />"#);
		self.markup.push_str(&deferred_image::map_placeholder_primitive(id, &stand_in));
		self.maps.push(SvgEffectMap { id, capture, result: result.clone() });
		result
	}

	/// Like [`Self::map`], for a map of a filter's whole result, with the placeholder showing the `image` unfiltered until the GPU resolves it.
	fn map_showing(&mut self, capture: EffectCapture, image: &str) -> String {
		self.map_standing_in(capture, "feOffset", &format!(r#"in="{image}""#))
	}

	/// The coverage tinted `color`.
	fn tint(&mut self, coverage: &str, color: Color) -> String {
		let flood = self.push(
			"feFlood",
			&format!(r##"flood-color="#{}" flood-opacity="{}""##, SRGBA8::from(color.with_alpha(1.)).to_rgb_hex(), color.a()),
			"",
		);
		self.push("feComposite", &format!(r#"in="{flood}" in2="{coverage}" operator="in""#), "")
	}

	/// The coverage tinted `color`, or with no color the already tinted coverage as it is.
	fn tinted(&mut self, coverage: &str, color: Option<Color>) -> String {
		match color {
			Some(color) => self.tint(coverage, color),
			None => coverage.to_string(),
		}
	}

	/// Stacks the coverage, tinted `color` (or with no color, already tinted), over the shadows and glows already `beneath` the content.
	fn shade_beneath(&mut self, beneath: Option<String>, coverage: &str, color: Option<Color>) -> String {
		let tinted = self.tinted(coverage, color);
		match beneath {
			Some(beneath) => self.push("feComposite", &format!(r#"in="{tinted}" in2="{beneath}" operator="over""#), ""),
			None => tinted,
		}
	}

	/// Places the coverage, tinted `color` (or with no color, already tinted), as a whole interior piece within the full-strength content's share of both it and the faded fill,
	/// mixed with each image's own colors by the blend mode in gamma.
	fn shade_within(&mut self, full_content: &mut String, filled: &mut Option<String>, coverage: &str, color: Option<Color>, blend_mode: BlendMode) {
		let tinted = self.tinted(coverage, color);
		let blend_mode = piece_blend_mode(color, blend_mode);
		*filled = filled.take().map(|filled| self.composite_in_share(&filled, &tinted, full_content, blend_mode, true));
		*full_content = self.composite_in_share(full_content, &tinted, full_content, blend_mode, true);
	}

	/// The image with a `tinted` part of an interior piece composited within the full-strength content's share of each pixel, mixed with the image's own colors by the blend mode in gamma.
	/// The `whole` piece also paints plainly where the fill lets nothing of the content show, which a part through the fill otherwise takes.
	fn composite_in_share(&mut self, image: &str, tinted: &str, full_content: &str, blend_mode: BlendMode, whole: bool) -> String {
		if whole && blend_mode == BlendMode::Normal {
			return self.atop_within(image, tinted, full_content);
		}

		// The paint blended with the image's opaque colors, at its own strength, weighted by how much of the share the image covers
		let blended = match self.opaque_blend(image, tinted, blend_mode, "sRGB") {
			Some((_, blended)) => self.push("feComposite", &format!(r#"in="{blended}" in2="{tinted}" operator="in""#), ""),
			None => tinted.to_string(),
		};
		let within = self.push("feComposite", &format!(r#"in="{blended}" in2="{image}" operator="in""#), "");
		let uncovered = self.push("feComposite", &format!(r#"in="{image}" in2="{tinted}" operator="out""#), "");
		let composited = self.add(&within, &uncovered);
		// The full-strength content leaves none of its share bare
		if !whole || image == full_content {
			return composited;
		}

		// Plain paint over the part of the share the image leaves bare
		let in_share = self.push("feComposite", &format!(r#"in="{tinted}" in2="{full_content}" operator="in""#), "");
		let in_image = self.push("feComposite", &format!(r#"in="{tinted}" in2="{image}" operator="in""#), "");
		let plain = self.push("feComposite", &format!(r#"in="{in_share}" in2="{in_image}" operator="arithmetic" k2="1" k3="-1""#), "");
		self.add(&composited, &plain)
	}

	/// The image with `adjustment` applied where SVG's color primitives can express it, or left as it is where they can't.
	fn adjust(&mut self, image: &str, adjustment: &graphic_types::Adjustment) -> String {
		use graphic_types::Adjustment;
		use graphic_types::adjustment::DesaturateMethod;

		// Enough entries that interpolating between them strays less than a level from the curve
		const TABLE_SIZE: usize = 256;

		if !svg_expresses_adjustment(adjustment) {
			return image.to_string();
		}

		let table = |values: &[f32]| values.iter().map(|value| format!("{:.4}", value.clamp(0., 1.))).collect::<Vec<_>>().join(" ");
		let functions = |kind: &str, [red, green, blue]: [&[f32]; 3]| {
			[("R", red), ("G", green), ("B", blue)]
				.map(|(channel, values)| format!(r#"<feFunc{channel} type="{kind}" tableValues="{}" />"#, table(values)))
				.concat()
		};
		let in_gamma = |input: &str| format!(r#"in="{input}" color-interpolation-filters="sRGB""#);
		// A matrix whose three color rows each hold `weights` (red, green, blue, constant), leaving alpha as it is
		let matrix = |rows: [[f32; 4]; 3]| {
			let row = |[red, green, blue, constant]: [f32; 4]| format!("{red} {green} {blue} 0 {constant}");
			format!(r#"type="matrix" values="{} {} {} 0 0 0 1 0""#, row(rows[0]), row(rows[1]), row(rows[2]))
		};

		if let Some([red, green, blue, mut alpha]) = raster_kernels::adjustments::channel_curves(adjustment, TABLE_SIZE) {
			// Fully transparent pixels keep no color to adjust, so they stay empty as on the GPU
			alpha[0] = 0.;
			let curves = functions("table", [&red, &green, &blue]) + &format!(r#"<feFuncA type="table" tableValues="{}" />"#, table(&alpha));
			return self.push("feComponentTransfer", &in_gamma(image), &curves);
		}

		match adjustment {
			Adjustment::Threshold { min_luminance, max_luminance } => {
				// The same fixed-point Rec. 601 luma the kernel compares, then white where it falls within the range
				let weight = [4915., 9667., 1802., 0.].map(|weight| weight / 16384.);
				let luma = self.push("feColorMatrix", &format!("{} {}", in_gamma(image), matrix([weight; 3])), "");
				let (min, max) = ((min_luminance / 100.) as f32, (max_luminance / 100.) as f32);
				let steps: Vec<f32> = (0..TABLE_SIZE)
					.map(|index| index as f32 / TABLE_SIZE as f32)
					.map(|luma| if luma >= min && luma <= max { 1. } else { 0. })
					.collect();
				self.push("feComponentTransfer", &in_gamma(&luma), &functions("discrete", [&steps, &steps, &steps]))
			}
			Adjustment::GradientMap { gradient, reverse } => {
				// The classic luma picks each color's position along the gradient, whose colors the tables hold
				let luma = self.push("feColorMatrix", &format!("{} {}", in_gamma(image), matrix([[0.3, 0.59, 0.11, 0.]; 3])), "");
				let evaluator = gradient.element().evaluator(GradientSettings::from_item_attributes(gradient));
				let colors: Vec<[f32; 4]> = (0..TABLE_SIZE)
					.map(|index| index as f64 / (TABLE_SIZE - 1) as f64)
					.map(|position| evaluator.evaluate_mapped(if *reverse { 1. - position } else { position }).to_gamma_srgb_channels())
					.collect();
				let channel = |index: usize| colors.iter().map(|color| color[index]).collect::<Vec<_>>();
				self.push("feComponentTransfer", &in_gamma(&luma), &functions("table", [&channel(0), &channel(1), &channel(2)]))
			}
			Adjustment::ChannelMixer(settings) => {
				// Weights are 10-bit fixed point truncated toward zero, as the kernel takes them
				let row = |row: graphic_types::adjustment::ChannelMixerRow| [row.red, row.green, row.blue, row.constant].map(|percent| (percent as f32 * 1024. / 100.).trunc() / 1024.);
				let rows = match settings.monochrome {
					true => [row(settings.monochrome_mix); 3],
					false => [row(settings.red), row(settings.green), row(settings.blue)],
				};
				self.push("feColorMatrix", &format!("{} {}", in_gamma(image), matrix(rows)), "")
			}
			Adjustment::Desaturate { method } => {
				let (weights, space) = match method {
					DesaturateMethod::LuminanceRec709 => ([0.2126, 0.7152, 0.0722, 0.], "linearRGB"),
					DesaturateMethod::ChannelsAverage => ([1. / 3., 1. / 3., 1. / 3., 0.], "linearRGB"),
					DesaturateMethod::LumaRec709 => ([0.2126, 0.7152, 0.0722, 0.], "sRGB"),
					DesaturateMethod::LumaRec601 => ([0.299, 0.587, 0.114, 0.], "sRGB"),
					// The rest take the extremes of the channels or a perceptual lightness, which a matrix can't express
					_ => return image.to_string(),
				};
				self.push("feColorMatrix", &format!(r#"in="{image}" color-interpolation-filters="{space}" {}"#, matrix([weights; 3])), "")
			}
			Adjustment::ShuffleChannels(shuffle) => {
				use graphic_types::adjustment::ChannelSource;

				let row = |source: ChannelSource| match source {
					ChannelSource::Red => "1 0 0 0 0",
					ChannelSource::Green => "0 1 0 0 0",
					ChannelSource::Blue => "0 0 1 0 0",
					ChannelSource::Alpha => "0 0 0 1 0",
					ChannelSource::Zero => "0 0 0 0 0",
					ChannelSource::One => "0 0 0 0 1",
				};

				// An opaque alpha is left to a transfer that keeps fully transparent pixels empty, as on the GPU
				let opaque = shuffle.alpha == ChannelSource::One;
				let alpha_row = row(if opaque { ChannelSource::Alpha } else { shuffle.alpha });
				let values = [row(shuffle.red), row(shuffle.green), row(shuffle.blue), alpha_row].join(" ");
				let shuffled = self.push("feColorMatrix", &format!(r#"{} type="matrix" values="{values}""#, in_gamma(image)), "");
				if !opaque {
					return shuffled;
				}
				// Steep enough that any alpha above zero becomes opaque, whatever the precision of the filter's alpha
				self.push("feComponentTransfer", &in_gamma(&shuffled), r#"<feFuncA type="linear" slope="1000000" />"#)
			}
			// TODO: Express the other cross-channel adjustments, which no SVG primitive covers exactly
			_ => image.to_string(),
		}
	}
}

/// A map an SVG filter takes as an image the GPU renders of an effect's coverage.
#[derive(Clone)]
struct SvgEffectMap {
	id: u64,
	capture: EffectCapture,
	result: String,
}

/// The region of the user space an item's effects cover, being the content's `bounds` grown by how far the effects reach past it and SVG's filters read past that (see [`filters::svg_region_reach_beyond`]),
/// with `length_scale` the user space's units along each axis per unit of the effects' lengths.
fn svg_effects_region(effects: &Effects, bounds: [DVec2; 2], length_scale: DVec2) -> [DVec2; 2] {
	let reach = (effects.working_reach() + filters::svg_region_reach_beyond(effects)) * length_scale;
	[bounds[0] - reach, bounds[1] + reach]
}

/// An SVG filter written into the defs, with the maps of effects' coverages it takes.
struct SvgEffectsFilter {
	/// The filters carried out one after another, each reading the last one's result as its source.
	ids: Vec<String>,
	/// The filter's region in its user space.
	region: [DVec2; 2],
	maps: Vec<SvgEffectMap>,
}

impl SvgEffectsFilter {
	/// The values of the `filter` attributes carrying out the filters in order.
	fn references(&self) -> Vec<String> {
		self.ids.iter().map(|id| format!("url(#{id})")).collect()
	}
}

/// Writes the SVG filter as [`write_svg_effects_filter_on_lattice`] does where one user unit is one device pixel.
#[cfg(test)]
#[expect(clippy::too_many_arguments)]
fn write_svg_effects_filter(
	svg_defs: &mut String,
	effects: &Effects,
	layers: &EffectLayers,
	layer: usize,
	fill: f32,
	opacity: f32,
	bounds: [DVec2; 2],
	capture_offset: usize,
	paints: &[String],
	filtered: std::ops::Range<usize>,
	pixels_per_length: f64,
) -> Option<SvgEffectsFilter> {
	write_svg_effects_filter_on_lattice(svg_defs, effects, layers, layer, fill, opacity, bounds, capture_offset, paints, filtered, pixels_per_length, true)
}

/// The drawn paint of an effect that SVG draws as markup, which is any but a bevel's texture, a displacement's maps, a box blur's radius mask, or a radius mask embedded markup can't draw (see [`masks::draws_as_embedded_markup`]), since those reach SVG through the GPU.
fn svg_drawn_paint(operation: &EffectOperation) -> Option<&Graphic> {
	match operation {
		EffectOperation::BevelAndEmboss { .. } | EffectOperation::Displace { .. } => None,
		EffectOperation::Blur { radius_mask, box_blur, .. } if *box_blur || !masks::draws_as_embedded_markup(radius_mask) => None,
		_ => operation.drawn_paints().next(),
	}
}

/// Writes an SVG filter into `svg_defs` that carries out a run of `effects` like the GPU passes do, in a user space that is their effect space, giving the layer at `layer` among their `layers` drawn at `opacity`.
/// `bounds` is the content's extent in that space, and `capture_offset` is the run's place in its item's list, which numbers the maps' captures. `None` if there's no such layer.
/// `paints` holds the markup of the drawn paints SVG draws (see [`svg_drawn_paint`]) in order, the filter carries out only the effects in the `filtered` range, and `pixel_exact` says whether one user unit is one device pixel, so filters on the pixel lattice can run natively.
/// Shadows and glows shaped for PSD interop measure distances no filter can, so the filter takes their coverages as maps the GPU renders. A length in the user space spans `pixels_per_length` output pixels.
#[expect(clippy::too_many_arguments)]
fn write_svg_effects_filter_on_lattice(
	svg_defs: &mut String,
	effects: &Effects,
	layers: &EffectLayers,
	layer: usize,
	fill: f32,
	opacity: f32,
	bounds: [DVec2; 2],
	capture_offset: usize,
	paints: &[String],
	filtered: std::ops::Range<usize>,
	pixels_per_length: f64,
	pixel_exact: bool,
) -> Option<SvgEffectsFilter> {
	use graphic_types::EffectOperation;
	use graphic_types::effects::{OutlineFill, outline_extents};
	use styles::OutlineBandColors;

	// SVG takes a length along each axis as a pair of numbers
	let pair = |length: DVec2| format!("{} {}", length.x, length.y);

	// The filter covers how far the effects reach past the content, measured one for one in its effect space
	let region = svg_effects_region(effects, bounds, DVec2::ONE);

	let mut primitives = SvgFilterPrimitives::default();
	let mut paints = paints.iter();
	// The markup of the filters before the last, when filters reading their input many times start their own
	let mut earlier_filters = Vec::new();

	// Only the content's own layer shows the flattened effects' colors, and another layer needs at most the content's alpha to cut its pieces within it to
	let this_layer = layers.layers.get(layer)?;
	let (parts, shows_content) = (this_layer.parts.as_slice(), this_layer.holds_content());
	let cuts_within = !shows_content && parts.iter().any(|part| matches!(part, LayerPart::Piece(piece) if piece.place == PiecePlace::Within));

	// The content at full strength, which casts every silhouette, and the content faded by the fill, which shows in the result
	let mut full = "SourceGraphic".to_string();
	let mut filled = (fill < 1. && shows_content).then(|| primitives.push("feComponentTransfer", r#"in="SourceGraphic""#, &format!(r#"<feFuncA type="linear" slope="{fill}" />"#)));
	// The shadows and glows stacked beneath the content
	let mut beneath: Option<String> = None;
	// This layer's pieces, each tinted, with those beneath the content knocked out by it
	let mut pieces: HashMap<EffectCapture, String> = HashMap::new();

	// The strengths of the trailing masks this filter carries out, fading its result, and of them all, fading the opacity a part over the content works from
	let (mut layer_fade, mut opacity_fade): (Option<String>, Option<String>) = (None, None);
	let fades_opacity = parts
		.iter()
		.any(|part| matches!(part, LayerPart::Piece(piece) if piece.place == PiecePlace::IntoContent { over: true }));

	// A glow's solid color tints its maps, a gradient's maps come tinted (so it has no color), and a fill that paints nothing (even with the glow's `noise`) has neither
	let glow_color = |paint: &Graphic, noise: f64| match GlowFill::of(paint)? {
		GlowFill::Solid(color) => Some(Some(color)),
		fill => (!fill.is_invisible(noise)).then_some(None),
	};

	// The coverage planes that the GPU works out for an effect, each shading within the content or beneath it, in a color (or none, for a map already tinted) mixed by a blend mode
	let shade = |planes: &[(usize, bool)], color: Option<Color>, blend_mode: BlendMode| planes.iter().map(|&(plane, within)| (plane, within, color, blend_mode)).collect::<Vec<_>>();
	const BENEATH: &[(usize, bool)] = &[(0, false)];
	const WITHIN: &[(usize, bool)] = &[(0, true)];

	let operations: Vec<EffectOperation> = effects.operations().collect();
	let last_pixel_filter = (operations[..layers.flattened].iter()).rposition(|operation| !operation.changes_nothing() && is_pixel_filter(operation));
	let last_operation = operations.iter().rposition(|operation| !operation.changes_nothing());
	// Shadows beneath the content reach its alpha only through a later pixel filter (see `is_pixel_filter`)
	let flattened_shown = |index: usize, within: bool| shows_content || (cuts_within && !within && last_pixel_filter.is_some_and(|last| index < last));
	let blend_ifs: Vec<Vec<BlendIfRanges>> = (0..operations.len()).map(|index| blend_ifs_acting_before(&operations, index).into_iter().copied().collect()).collect();
	let takes_maps: Vec<bool> = (0..operations.len()).map(|index| masked_radius_blur_takes_maps(&operations[..index])).collect();

	for (index, operation) in operations.into_iter().enumerate() {
		// Blend If fades the content by its own colors like a fill varying across it, which only the content's own layer shows
		for ranges in blend_ifs[index].iter().filter(|_| shows_content) {
			let mut push = |tag: &str, attributes: &str, children: &str| primitives.push(tag, attributes, children);
			if let Some(weight) = svg_blend_if::weight(&mut push, &full, &ranges.content) {
				let image = filled.take().unwrap_or_else(|| full.clone());
				filled = Some(primitives.push("feComposite", &format!(r#"in="{image}" in2="{weight}" operator="in""#), ""));
			}
		}

		if operation.changes_nothing() {
			continue;
		}
		let paint_markup = svg_drawn_paint(&operation).and_then(|_| paints.next());
		// A trailing mask that SVG's own mask carries out still fades the opacity here
		let (carried_out, fades_layers) = (filtered.contains(&index), layers.trailing_masks.contains(&index));
		if !carried_out && !(fades_layers && fades_opacity) {
			continue;
		}

		// A layered effect's coverages become pieces, kept for the layer drawing each, while the flattened ones are carried out within the content's image
		let layered = index >= layers.flattened;
		let in_this_layer = |plane: usize| parts.iter().any(|part| matches!(part, LayerPart::Piece(piece) if piece.capture == EffectCapture { index, plane }));
		// The maps of the run's effects are numbered by their places in the item's whole list
		let map_capture = |plane: usize| EffectCapture { index: capture_offset + index, plane };
		// An outline painted with anything but a solid color takes each band's colors from the paint
		let mut band_colors: Option<OutlineBandColors> = None;

		let planes = match operation {
			EffectOperation::Blur { radius, box_blur, gamma, .. } if !operation.varies_blur_radius() => {
				let radius = DVec2::splat(radius);
				if radius.max_element() * pixels_per_length.max(1.) < NEGLIGIBLE_LENGTH || !(shows_content || cuts_within) {
					continue;
				}

				primitives.merge_beneath(&mut full, &mut filled, beneath.take());
				let space = if gamma { "sRGB" } else { "linearRGB" };

				if box_blur {
					filled = filled.map(|filled| primitives.box_blur(&filled, radius.x, space, pixel_exact, map_capture(1)));
					full = primitives.box_blur(&full, radius.x, space, pixel_exact, map_capture(0));
					continue;
				}

				let attributes = |input: &str| format!(r#"in="{input}" stdDeviation="{}" color-interpolation-filters="{space}""#, pair(radius));
				filled = filled.map(|filled| primitives.push("feGaussianBlur", &attributes(&filled), ""));
				full = primitives.push("feGaussianBlur", &attributes(&full), "");
				continue;
			}
			// A blur varying its radius by its radius mask
			EffectOperation::Blur { radius, box_blur, gamma, .. } => {
				if radius * pixels_per_length.max(1.) < NEGLIGIBLE_LENGTH || !(shows_content || cuts_within) {
					continue;
				}
				primitives.merge_beneath(&mut full, &mut filled, beneath.take());

				// No SVG primitive sizes a box by each pixel, and a Gaussian after a Blend If can't start a fresh filter (see `masked_radius_blur_takes_maps`),
				// so the results come from the GPU as maps, leaving the content unblurred until they resolve
				if box_blur || takes_maps[index] {
					// A box's results are its planes 0 and 1, and a Gaussian's 1 and 2, past its radius mask's luminance
					let (full_plane, filled_plane) = if box_blur { (0, 1) } else { (1, 2) };

					// The full-strength content takes a map only where it shows unfaded or a later effect reads it
					let full_is_read = filled.is_none() || last_operation.is_some_and(|last| index < last);
					filled = filled.map(|filled| primitives.map_standing_in(map_capture(filled_plane), "feOffset", &format!(r#"in="{filled}""#)));
					if full_is_read {
						full = primitives.map_standing_in(map_capture(full_plane), "feOffset", &format!(r#"in="{full}""#));
					}
					continue;
				}

				// The radius mask's luminance as the 8-bit codes the GPU interpolates between levels by, from its markup, or the GPU's map where markup can't draw it
				let luminance = match paint_markup {
					Some(markup) => {
						let image = primitives.paint_image(markup, region);
						primitives.mask_coverage(&image, MaskMode::LuminanceSvg)
					}
					None => primitives.map(map_capture(0)),
				};
				let levels = masked_radius_blur_levels(radius, pixels_per_length);
				let weights = primitives.masked_radius_blur_weights(&luminance, &levels);
				filled = filled.map(|filled| primitives.masked_radius_blur(&filled, &weights, &levels, gamma));
				full = primitives.masked_radius_blur(&full, &weights, &levels, gamma);
				continue;
			}
			EffectOperation::DropShadow { color, .. } => shade(BENEATH, Some(color), BlendMode::Normal),
			EffectOperation::InnerShadow { color, blend_mode, .. } | EffectOperation::Satin { color, blend_mode, .. } => shade(WITHIN, Some(color), blend_mode),
			EffectOperation::OuterGlow { color, noise, .. } => match glow_color(&color, noise) {
				Some(color) => shade(BENEATH, color, BlendMode::Normal),
				None => continue,
			},
			EffectOperation::InnerGlow { color, blend_mode, noise, .. } => match glow_color(&color, noise) {
				Some(color) => shade(WITHIN, color, blend_mode),
				None => continue,
			},
			// The band outside lies beneath the content, and the band inside within it
			EffectOperation::Outline {
				paint,
				blend_mode,
				weight,
				align,
				contour_gradient,
			} => {
				let (color, colors) = match OutlineFill::of(&paint, contour_gradient) {
					Some(OutlineFill::Solid(color)) => (Some(color), None),
					Some(OutlineFill::Drawn(_)) => match paint_markup {
						Some(_) if !masks::draws_as_embedded_markup(&paint) => (None, Some(OutlineBandColors::DrawnOnGpu)),
						Some(markup) => (None, Some(OutlineBandColors::Drawn(markup.clone()))),
						None => continue,
					},
					Some(OutlineFill::ContourGradient(gradient)) => (None, Some(OutlineBandColors::ContourGradient(gradient))),
					None => continue,
				};
				band_colors = colors;

				let (outside, inside) = outline_extents(weight, align);
				let bands = [(0, false, outside), (1, true, inside)].into_iter().filter(|band| band.2 > 0.);
				bands.map(|(plane, within, _)| (plane, within, color, if within { blend_mode } else { BlendMode::Normal })).collect()
			}
			// Planes 0 and 1 light the slopes inside the content with the highlight and shadow, and 2 and 3 those outside it, beneath it
			EffectOperation::BevelAndEmboss {
				style,
				size,
				highlight_color,
				highlight_blend_mode,
				shadow_color,
				shadow_blend_mode,
				ref gloss_contour,
				..
			} => {
				if size <= 0. && gloss_contour.is_identity() {
					continue;
				}
				let inside = (style != BevelStyle::OuterBevel).then_some([(0, true, Some(highlight_color), highlight_blend_mode), (1, true, Some(shadow_color), shadow_blend_mode)]);
				let outside = (style != BevelStyle::InnerBevel).then_some([(2, false, Some(highlight_color), BlendMode::Normal), (3, false, Some(shadow_color), BlendMode::Normal)]);
				inside.into_iter().chain(outside).flatten().collect()
			}
			// A paint overlay paints within the content alone, as a piece of its own when layered
			EffectOperation::PaintOverlay { .. } | EffectOperation::Adjustment(Adjustment::ColorOverlay { .. }) => {
				let markup = matches!(operation, EffectOperation::PaintOverlay { .. }).then_some(paint_markup).flatten();
				if if layered { !in_this_layer(0) } else { !shows_content } {
					continue;
				}

				let (paint, blend_mode) = match (operation, markup) {
					(EffectOperation::PaintOverlay { ref paint, blend_mode, opacity }, Some(markup)) => {
						// The GPU's map gives a paint that embedding its markup as an image can't draw whole
						let paint = match masks::draws_as_embedded_markup(paint) {
							true => primitives.paint_image(markup, region),
							false => primitives.map(map_capture(EffectCapture::DRAWN_PAINT_PLANE)),
						};
						let slope = opacity / 100.;
						match opacity < 100. {
							true => (
								primitives.push("feComponentTransfer", &format!(r#"in="{paint}""#), &format!(r#"<feFuncA type="linear" slope="{slope}" />"#)),
								blend_mode,
							),
							false => (paint, blend_mode),
						}
					}
					(EffectOperation::Adjustment(Adjustment::ColorOverlay { color, blend_mode, opacity }), _) => {
						let paint = color.with_alpha(color.a() * (opacity / 100.) as f32);
						let flood = format!(r##"flood-color="#{}" flood-opacity="{}""##, SRGBA8::from(paint.with_alpha(1.)).to_rgb_hex(), paint.a());
						(primitives.push("feFlood", &flood, ""), piece_blend_mode(Some(color), blend_mode))
					}
					_ => continue,
				};

				match layered {
					true => {
						pieces.insert(EffectCapture { index, plane: 0 }, paint);
					}
					false => primitives.shade_within(&mut full, &mut filled, &paint, None, blend_mode),
				}
				continue;
			}
			EffectOperation::Mask {
				ref mask,
				mode,
				density,
				feather,
				invert,
			} => {
				let Some(markup) = paint_markup else { continue };
				if !(fades_layers || shows_content || cuts_within) {
					continue;
				}
				if !fades_layers {
					primitives.merge_beneath(&mut full, &mut filled, beneath.take());
				}

				// The GPU's map gives the strength where embedding the markup as an image can't: a graphic only the GPU draws whole, or markup that's live in the document
				let strength = match !masks::draws_as_embedded_markup(mask) || !carried_out {
					true => primitives.map_unresolved_as(map_capture(0), Color::BLACK),
					false => {
						let image = primitives.paint_image(markup, region);
						primitives.mask_strength(&image, mode, density, masks::svg_feather_sigma(feather, DVec2::ONE), invert)
					}
				};
				let mut masked = |image: &str| primitives.push("feComposite", &format!(r#"in="{image}" in2="{strength}" operator="in""#), "");

				if fades_layers {
					let mut faded = |fade: Option<String>| fade.map_or_else(|| strength.clone(), |fade| masked(&fade));
					if carried_out {
						layer_fade = Some(faded(layer_fade.take()));
					}
					if fades_opacity {
						opacity_fade = Some(faded(opacity_fade.take()));
					}
					continue;
				}

				filled = filled.map(|filled| masked(&filled));
				full = masked(&full);
				continue;
			}
			// The strength the content is faded by measures distances no filter can, so the GPU renders it as a map
			EffectOperation::Feather { .. } => {
				if !(shows_content || cuts_within) {
					continue;
				}
				primitives.merge_beneath(&mut full, &mut filled, beneath.take());

				// Until the GPU resolves it, the map leaves the content unfeathered
				let strength = primitives.map_unresolved_as(map_capture(0), Color::BLACK);
				let mut faded = |image: &str| primitives.push("feComposite", &format!(r#"in="{image}" in2="{strength}" operator="in""#), "");
				filled = filled.map(|filled| faded(&filled));
				full = faded(&full);
				continue;
			}
			// What lies beneath is copied outside the filter, which can't read it, and Blend If fades the content where it acts
			EffectOperation::BackgroundBlur { .. } | EffectOperation::BlendIf(_) => continue,
			EffectOperation::Adjustment(ref adjustment) => {
				if !(shows_content || cuts_within) {
					continue;
				}
				primitives.merge_beneath(&mut full, &mut filled, beneath.take());
				filled = filled.map(|filled| primitives.adjust(&filled, adjustment));
				full = primitives.adjust(&full, adjustment);
				continue;
			}
			EffectOperation::ConvolutionKernel { .. }
			| EffectOperation::Emboss { .. }
			| EffectOperation::FindEdges
			| EffectOperation::MinimumMaximum { .. }
			| EffectOperation::Median { .. }
			| EffectOperation::Kuwahara { .. }
			| EffectOperation::Sharpen { .. }
			| EffectOperation::HighPass { .. }
			| EffectOperation::Speckle { .. }
			| EffectOperation::Dissolve { .. } => {
				if !(shows_content || cuts_within) {
					continue;
				}
				primitives.merge_beneath(&mut full, &mut filled, beneath.take());

				// Those keeping the content's coverage leave alone all a layer cutting its pieces within the content reads
				let changes_coverage = matches!(
					operation,
					EffectOperation::MinimumMaximum { .. } | EffectOperation::Median { .. } | EffectOperation::Kuwahara { .. } | EffectOperation::Dissolve { .. }
				) || graphic_types::filters::sharpens_coverage(&operation);
				if !shows_content && !changes_coverage {
					continue;
				}

				// Filters run natively only where the fill doesn't fork the content, and those reading their input many times start their own filter so chains don't multiply the cost
				let native = pixel_exact && filled.is_none();
				if filled.is_none() && full != "SourceGraphic" && primitives.reads_input_often(&operation, native) {
					primitives.push("feOffset", &format!(r#"in="{full}""#), "");
					earlier_filters.push(std::mem::take(&mut primitives.markup));
					full = "SourceGraphic".to_string();
				}

				let forked = filled.is_some();
				filled = filled.map(|filled| primitives.filter(&filled, &operation, pixel_exact, forked, map_capture(1)));
				full = primitives.filter(&full, &operation, pixel_exact, forked, map_capture(0));
				continue;
			}
			// The whole item becomes an image the GPU renders, which replaces this filter
			EffectOperation::MotionBlur { .. }
			| EffectOperation::RadialBlur { .. }
			| EffectOperation::Twirl { .. }
			| EffectOperation::Pinch { .. }
			| EffectOperation::Spherize { .. }
			| EffectOperation::PolarCoordinates { .. }
			| EffectOperation::Warp { .. }
			| EffectOperation::Ripple { .. }
			| EffectOperation::Wave { .. }
			| EffectOperation::Displace { .. }
			| EffectOperation::Pixelate { .. }
			| EffectOperation::ColorHalftone { .. } => continue,
		};

		for (plane, within, color, blend_mode) in planes {
			if color.is_some_and(|color| color.a() <= 0.) || (layered && !in_this_layer(plane)) || (!layered && !flattened_shown(index, within)) {
				continue;
			}
			let colors = band_colors.as_mut().map(|colors| primitives.outline_band_colors(colors, capture_offset + index, region));
			let coverage = primitives.map(map_capture(plane));
			let coverage = match colors {
				Some(colors) => primitives.push("feComposite", &format!(r#"in="{colors}" in2="{coverage}" operator="in""#), ""),
				None => coverage,
			};
			match (layered, within) {
				(true, _) => {
					pieces.insert(EffectCapture { index, plane }, primitives.tinted(&coverage, color));
				}
				(false, true) => primitives.shade_within(&mut full, &mut filled, &coverage, color, blend_mode),
				(false, false) => beneath = Some(primitives.shade_beneath(beneath.take(), &coverage, color)),
			}
		}
	}

	// The share each pixel's fill lets show through within the content, which the GPU works out from the content's finished layer
	let mut through_share = None;
	let mut through_share = |primitives: &mut SvgFilterPrimitives| through_share.get_or_insert_with(|| primitives.map(EffectCapture::THROUGH_MASK)).clone();

	// This layer stacks its parts in order: what lies beneath the content, then the content, then what lies within it, in the content's own layer
	let shown = filled.unwrap_or_else(|| full.clone());
	let mut stack = beneath.filter(|_| shows_content);
	let mut content_with_within: Option<String> = None;
	for part in parts {
		let LayerPart::Piece(piece) = part else {
			content_with_within = Some(shown.clone());
			continue;
		};
		let Some(tinted) = pieces.get(&piece.capture) else { continue };

		let upper = match (piece.place, &mut content_with_within) {
			(PiecePlace::Within, Some(image)) => {
				*image = primitives.atop_within(image, tinted, &full);
				continue;
			}
			(PiecePlace::IntoContent { over }, Some(image)) => {
				// A part over the content takes the share showing through the fill, faded by the opacity, leaving this the rest
				let tinted = match over {
					true => {
						let mut share = through_share(&mut primitives);
						if opacity < 1. {
							share = primitives.push("feComponentTransfer", &format!(r#"in="{share}""#), &format!(r#"<feFuncA type="linear" slope="{opacity}" />"#));
						}
						if let Some(fade) = &opacity_fade {
							share = primitives.push("feComposite", &format!(r#"in="{share}" in2="{fade}" operator="in""#), "");
						}
						primitives.push("feComposite", &format!(r#"in="{tinted}" in2="{share}" operator="out""#), "")
					}
					false => tinted.clone(),
				};
				*image = primitives.composite_in_share(image, &tinted, &full, piece.blend_mode, false);
				continue;
			}
			(PiecePlace::Within, None) => primitives.push("feComposite", &format!(r#"in="{tinted}" in2="{full}" operator="in""#), ""),
			(PiecePlace::Through { .. }, _) => {
				let share = through_share(&mut primitives);
				primitives.push("feComposite", &format!(r#"in="{tinted}" in2="{share}" operator="in""#), "")
			}
			(PiecePlace::Beneath, _) | (PiecePlace::IntoContent { .. }, None) => tinted.clone(),
			(PiecePlace::Backdrop, _) => continue,
		};
		stack = Some(match stack {
			Some(stack) => primitives.composite_beneath(&upper, &stack),
			None => upper,
		});
	}

	// The filter's result is its last primitive's, so finish with the layer's image
	let image = match (content_with_within, stack) {
		(Some(image), Some(stack)) => primitives.composite_beneath(&image, &stack),
		(Some(image), None) | (None, Some(image)) => primitives.push("feOffset", &format!(r#"in="{image}""#), ""),
		(None, None) => primitives.push("feFlood", r#"flood-opacity="0""#, ""),
	};
	if let Some(fade) = layer_fade {
		primitives.push("feComposite", &format!(r#"in="{image}" in2="{fade}" operator="in""#), "");
	}

	let [min, max] = region;
	earlier_filters.push(primitives.markup);
	let ids = earlier_filters
		.into_iter()
		.map(|markup| {
			let id = format!("effects-{}", generate_uuid());
			write!(
				svg_defs,
				r#"<filter id="{id}" filterUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}" color-interpolation-filters="sRGB">{markup}</filter>"#,
				min.x,
				min.y,
				max.x - min.x,
				max.y - min.y,
			)
			.unwrap();
			id
		})
		.collect();

	Some(SvgEffectsFilter {
		ids,
		region: [min, max],
		maps: primitives.maps,
	})
}

/// Grows a layer's bounds in the scene's space by a length along each of its axes.
fn inflate_bounds(bounds: [DVec2; 2], amount: DVec2) -> kurbo::Rect {
	kurbo::Rect::new(bounds[0].x, bounds[0].y, bounds[1].x, bounds[1].y).inflate(amount.x, amount.y)
}

fn rect_bounds(rect: kurbo::Rect) -> RenderBoundingBox {
	RenderBoundingBox::Rectangle([DVec2::new(rect.x0, rect.y0), DVec2::new(rect.x1, rect.y1)])
}

/// Whether a solid or gradient paint draws by its colors, with each item's effects carried out on them (see [`faded_paint_color`] and [`painted_gradient`]), which is exact
/// only where every effect changes each color on its own. Any other paint renders as content with its whole effect stack, clipped to the shape.
pub(crate) fn paint_draws_by_its_colors(paint: &Graphic) -> bool {
	match paint {
		// Stacked gradients can't composite into one brush
		Graphic::GradientList(list) if list.len() > 1 => false,
		Graphic::Color(_) | Graphic::ColorList(_) | Graphic::Gradient(_) | Graphic::GradientList(_) => !paint_has_effects_beyond_its_colors(paint),
		_ => false,
	}
}

/// Whether an item of a solid or gradient paint has an effect that doesn't change each color on its own (see [`carries_out_every_effect`]).
fn paint_has_effects_beyond_its_colors(paint: &Graphic) -> bool {
	fn beyond_colors(effects: Option<&Effects>) -> bool {
		effects.is_some_and(|effects| !carries_out_every_effect(effects))
	}
	fn list_beyond_colors<T>(list: &List<T>) -> bool {
		(0..list.len()).any(|index| beyond_colors(list.attribute(ATTR_EFFECTS, index)))
	}

	match paint {
		Graphic::Color(item) => beyond_colors(item.attribute(ATTR_EFFECTS)),
		Graphic::Gradient(item) => beyond_colors(item.attribute(ATTR_EFFECTS)),
		Graphic::ColorList(list) => list_beyond_colors(list),
		Graphic::GradientList(list) => list_beyond_colors(list),
		_ => false,
	}
}

/// The color one paint item contributes, faded by its fill with its effects carried out over that (see [`filled_color_after_effects`]), then faded by its opacity.
pub(crate) fn faded_paint_color(item: ItemRef<'_, Color>, for_mask: bool) -> Option<Color> {
	let color = *item.element()?;
	let (fill, opacity) = item.paint_fill_and_opacity(for_mask);

	let filled = match item.attribute::<Effects>(ATTR_EFFECTS) {
		Some(effects) => filled_color_after_effects(color, effects, fill),
		None => color.with_alpha(color.a() * fill),
	};
	Some(filled.with_alpha(filled.a() * opacity))
}

/// The ramp one gradient paint item contributes, faded by its fill with its effects carried out along it (see [`filled_gradient_after_effects`]), the settings to read it with,
/// and the opacity left to fade it by, which takes the fill too where there was nothing to carry out along the ramp.
pub(crate) fn painted_gradient(item: ItemRef<'_, Gradient>, for_mask: bool) -> Option<(Cow<'_, Gradient>, GradientSettings, f32)> {
	let gradient = item.element()?;
	let settings = gradient_settings_from_item(item);
	let (fill, opacity) = item.paint_fill_and_opacity(for_mask);

	let adjusted = item
		.attribute::<Effects>(ATTR_EFFECTS)
		.and_then(|effects| filled_gradient_after_effects(gradient, settings, effects, fill));
	Some(match adjusted {
		Some((gradient, settings)) => (Cow::Owned(gradient), settings, opacity),
		None => (Cow::Borrowed(gradient), settings, opacity * fill),
	})
}

/// Flattens a rank-1 color paint into the single color the fast path emits, stacking the items in paint order.
pub(crate) fn composite_paint_colors(list: &List<Color>, for_mask: bool) -> Option<Color> {
	let mut composited = None;

	for index in 0..list.len() {
		let item = ItemRef::ListItem(list, index);
		let Some(faded) = faded_paint_color(item, for_mask) else { continue };

		composited = Some(match composited {
			// The lowest paint has nothing beneath it, so its blend mode has nothing to act on
			None => faded,
			Some(under) => blend_colors(faded, under, item.attribute_cloned_or_default(ATTR_BLEND_MODE), 1.),
		});
	}

	composited
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
enum MaskType {
	Clip,
	Mask,
}

impl MaskType {
	fn to_attribute(self) -> String {
		match self {
			Self::Mask => "mask".to_string(),
			Self::Clip => "clip-path".to_string(),
		}
	}

	/// Writes the clip or mask of the masker's `svg_string` into the defs, a mask covering the masker's `region` in the clipped content's user space if it has one.
	fn write_to_defs(self, svg_defs: &mut String, uuid: u64, svg_string: String, region: Option<[DVec2; 2]>) {
		let id = format!("mask-{uuid}");
		match (self, region) {
			(Self::Clip, _) => write!(svg_defs, r##"<clipPath id="{id}">{svg_string}</clipPath>"##).unwrap(),
			// By default a mask covers only a tenth past the clipped content's geometry, which cuts off its effects
			(Self::Mask, Some([min, max])) => write!(
				svg_defs,
				r##"<mask id="{id}" mask-type="alpha" maskUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}">{svg_string}</mask>"##,
				min.x,
				min.y,
				max.x - min.x,
				max.y - min.y,
			)
			.unwrap(),
			(Self::Mask, None) => write!(svg_defs, r##"<mask id="{id}" mask-type="alpha">{svg_string}</mask>"##).unwrap(),
		}
	}
}

/// Mutable state used while rendering to an SVG
pub struct SvgRender {
	pub svg: Vec<SvgSegment>,
	pub svg_defs: String,
	/// Maps the user space of the content being rendered into the document's space.
	pub transform: DAffine2,
	/// The images drawn to canvases rather than embedded, by the canvas ID their placeholders name.
	pub image_data: HashMap<u64, CanvasImage>,
	/// The maps of effects' coverages the filters take, for the GPU to render.
	pub effect_maps: Vec<EffectMap>,
	/// The content with effects SVG filters can't carry out, for the GPU to render images of in place of the markup standing in for it.
	pub deferred_images: Vec<DeferredImage>,
	/// The fonts already embedded into the defs, by the IDs of their data.
	embedded_fonts: HashSet<u64>,
	/// Whether markup standing in for deferred content is being drawn, inside which nothing more is deferred since the content's image covers it.
	pub(crate) drawing_deferred_markup: bool,
	/// Whether content drawn inside a paint left out what only the GPU draws, so the paint is drawn whole as the GPU's image.
	pub(crate) paint_needs_gpu: bool,
	/// How far the filters of the groups around the content being drawn read past it, in document pixels, which the maps and images inside cover past the view.
	pub(crate) ancestors_reach: f64,
	/// The groups open so far, which content reading what lies beneath it copies its backdrop from.
	pub(crate) open_groups: OpenGroups,
	indent: usize,
}

impl SvgRender {
	pub fn new() -> Self {
		Self {
			svg: Vec::default(),
			svg_defs: String::new(),
			transform: DAffine2::IDENTITY,
			image_data: HashMap::new(),
			effect_maps: Vec::new(),
			deferred_images: Vec::new(),
			embedded_fonts: HashSet::new(),
			drawing_deferred_markup: false,
			paint_needs_gpu: false,
			ancestors_reach: 0.,
			open_groups: OpenGroups::default(),
			indent: 0,
		}
	}

	pub fn indent(&mut self) {
		// The first markup inside a group is drawn in its content's user space
		if let Some(group) = self.open_groups.groups.last_mut()
			&& group.user_to_document.is_none()
		{
			group.user_to_document = Some(self.transform);
		}

		self.svg.push("\n".into());
		self.svg.push("\t".repeat(self.indent).into());
	}

	/// Add an outer `<svg>...</svg>` tag with a `viewBox` and the `<defs />`
	pub fn format_svg(&mut self, bounds_min: DVec2, bounds_max: DVec2) {
		let (x, y) = bounds_min.into();
		let (size_x, size_y) = (bounds_max - bounds_min).into();
		let svg_header = format!(
			r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:graphite="https://graphite.art" viewBox="{x} {y} {size_x} {size_y}"><defs>{defs}</defs>"#,
			defs = self.svg_defs
		);
		self.svg_defs = String::new();
		self.svg.insert(0, svg_header.into());
		self.svg.push("</svg>".into());
	}

	/// Wraps the SVG with `<svg><g transform="...">...</g></svg>`, which allows for rotation
	pub fn wrap_with_transform(&mut self, transform: DAffine2, size: Option<DVec2>) {
		let view_box = size
			.map(|size| format!("viewBox=\"0 0 {} {}\" width=\"{}\" height=\"{}\"", size.x, size.y, size.x, size.y))
			.unwrap_or_default();

		let matrix = format_transform_matrix(transform);
		let transform = if matrix.is_empty() { String::new() } else { format!(r#" transform="{matrix}""#) };

		let svg_header = format!(
			r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:graphite="https://graphite.art" {view_box}><defs>{defs}</defs><g{transform}>"#,
			defs = self.svg_defs
		);
		self.svg_defs = String::new();
		self.svg.insert(0, svg_header.into());
		self.svg.push("</g></svg>".into());
	}

	pub fn leaf_tag(&mut self, name: impl Into<SvgSegment>, attributes: impl FnOnce(&mut SvgRenderAttrs)) {
		self.indent();

		self.svg.push("<".into());
		self.svg.push(name.into());

		attributes(&mut SvgRenderAttrs(self));

		self.svg.push("/>".into());
	}

	pub fn leaf_node(&mut self, content: impl Into<SvgSegment>) {
		self.indent();
		self.svg.push(content.into());
	}

	pub fn parent_tag(&mut self, name: impl Into<SvgSegment>, attributes: impl FnOnce(&mut SvgRenderAttrs), inner: impl FnOnce(&mut Self)) {
		let name = name.into();
		self.indent();
		let tag_start = self.svg.len();
		self.svg.push("<".into());
		self.svg.push(name.clone());
		// Wraps `self` in a newtype (1-tuple) which is then mutated by the `attributes` closure
		self.open_groups.opening_isolates = false;
		self.open_groups.opening_clip_path = None;
		attributes(&mut SvgRenderAttrs(self));
		self.svg.push(">".into());
		let length = self.svg.len();
		let isolates = std::mem::take(&mut self.open_groups.opening_isolates);
		let clip_path = self.open_groups.opening_clip_path.take();
		self.open_groups.groups.push(OpenGroup::new(tag_start, length, isolates, clip_path));
		self.indent += 1;
		inner(self);
		self.indent -= 1;
		self.open_groups.groups.pop();
		if self.svg.len() != length {
			self.indent();
			self.svg.push("</".into());
			self.svg.push(name);
			self.svg.push(">".into());
		} else {
			self.svg.pop();
			self.svg.push("/>".into());
		}
	}
}

pub struct SvgRenderOutput {
	pub svg: String,
	pub svg_defs: String,
	pub image_data: HashMap<u64, CanvasImage>,
	pub effect_maps: Vec<EffectMap>,
	pub deferred_images: Vec<DeferredImage>,
}

impl From<&SvgRenderOutput> for SvgRender {
	fn from(value: &SvgRenderOutput) -> Self {
		Self {
			svg: vec![value.svg.clone().into()],
			svg_defs: value.svg_defs.clone(),
			transform: DAffine2::IDENTITY,
			image_data: value.image_data.clone(),
			effect_maps: value.effect_maps.clone(),
			deferred_images: value.deferred_images.clone(),
			embedded_fonts: HashSet::new(),
			drawing_deferred_markup: false,
			paint_needs_gpu: false,
			ancestors_reach: 0.,
			open_groups: OpenGroups::default(),
			indent: 0,
		}
	}
}

impl From<SvgRender> for SvgRenderOutput {
	fn from(val: SvgRender) -> Self {
		Self {
			svg: val.svg.to_svg_string(),
			svg_defs: val.svg_defs,
			image_data: val.image_data,
			effect_maps: val.effect_maps,
			deferred_images: val.deferred_images,
		}
	}
}

impl Default for SvgRender {
	fn default() -> Self {
		Self::new()
	}
}

#[derive(Default, Clone, Copy, Hash, graphene_hash::CacheHash)]
pub enum RenderOutputType {
	#[default]
	Svg,
	Vello,
}

/// Static state used while rendering
#[derive(Default, Clone, CacheHash)]
pub struct RenderParams {
	pub render_mode: RenderMode,
	pub footprint: Footprint,
	/// The view an SVG is shown through, mapping the document into its pixels, of which content filling the plane (like a generator) draws only the part in view, or nothing without one.
	pub view: Option<Footprint>,
	/// Set by an SVG render without a `view` that leaves out content drawing only the part of it in view, so its markup depends on the view.
	#[cache_hash(skip)]
	pub view_wanted: Arc<std::sync::atomic::AtomicBool>,
	#[cache_hash(skip)]
	pub scale: f64,
	pub render_output_type: RenderOutputType,
	/// Are we exporting
	pub for_export: bool,
	/// Emits text as SVG `<text>` with its fonts embedded, for an SVG file, rather than as glyph outlines.
	pub embed_fonts: bool,
	/// Are we generating a mask in this render pass? Used to see if fill should be multiplied with alpha.
	pub for_mask: bool,
	/// Are we generating a mask for alignment? Used to prevent unnecessary transforms in masks
	pub alignment_parent_transform: Option<DAffine2>,
	pub aligned_strokes: bool,
	/// Paint the stroke below the fill within the same SVG path element
	pub stroke_below: bool,
	/// Are we rendering for a pattern content
	pub inside_pattern: bool,
	/// Whether images are embedded in the markup instead of drawn to canvases, which don't paint within an SVG mask.
	pub embeds_images: bool,
	pub artboard_background: Option<Color>,
	/// Viewport zoom level (document-space scale). Used to compute constant viewport-pixel stroke widths in Outline mode.
	pub viewport_zoom: Option<f64>,
	/// Screen pixels per document unit for sizing the images drawn to canvases, rounded up to a power of two so the render reruns only when it doubles or halves.
	/// Zero sends them at full resolution.
	pub canvas_image_scale: f64,
	/// The nearest ancestor's appearance, cascading to items that lack their own.
	pub inherited_appearance: Option<Appearance>,
	/// The frame in the document of the shape a paint fills, within which endless content painting it is seen and has its effects carried out.
	pub paint_frame: Option<DAffine2>,
}

impl RenderParams {
	pub fn for_clipper(&self) -> Self {
		Self { for_mask: true, ..self.clone() }
	}

	pub fn for_alignment(&self, transform: DAffine2) -> Self {
		Self {
			alignment_parent_transform: Some(transform),
			..self.clone()
		}
	}

	pub fn for_pattern(&self) -> Self {
		// A paint subtree supplies its own styling, so the painted element's appearance must not cascade into it
		Self {
			inside_pattern: true,
			inherited_appearance: None,
			..self.clone()
		}
	}

	/// Params for rendering a child item, cascading this item's appearance to descendants lacking their own.
	/// Callers only build these when the item carries a declared appearance, so an item without one clones nothing.
	pub fn for_child_item(&self, item_appearance: &Appearance) -> Self {
		Self {
			inherited_appearance: Some(item_appearance.clone()),
			..self.clone()
		}
	}

	pub fn to_canvas(&self) -> bool {
		!self.for_export && !self.for_mask && !self.inside_pattern && !self.embeds_images
	}
}

pub fn format_transform_matrix(transform: DAffine2) -> String {
	if transform == DAffine2::IDENTITY {
		return String::new();
	}

	transform.to_cols_array().iter().enumerate().fold("matrix(".to_string(), |val, (i, num)| {
		let num = if num.abs() < 1_000_000_000. { (num * 1_000_000_000.).round() / 1_000_000_000. } else { *num };
		let num = if num.is_zero() { "0".to_string() } else { num.to_string() };
		let comma = if i == 5 { "" } else { "," };
		val + &(num + comma)
	}) + ")"
}

/// `(max, min)` factors by which a unit vector is stretched under `transform`'s linear part — the
/// principal and minor singular values, equal to the semi-axes of the ellipse a unit circle maps to.
/// Equivalent to `(max(sx, sy), min(sx, sy))` for axis-aligned scales, but accounts for shear.
fn singular_values(transform: DAffine2) -> (f64, f64) {
	let m = transform.matrix2;
	let a = m.x_axis.x;
	let b = m.x_axis.y;
	let c = m.y_axis.x;
	let d = m.y_axis.y;
	// Eigenvalues of MᵀM via the closed form for a 2×2, both are non-negative
	let trace = a * a + b * b + c * c + d * d;
	let det = a * d - b * c;
	let discriminant = (trace * trace - 4. * det * det).max(0.).sqrt();
	let largest_eigenvalue = (trace + discriminant) * 0.5;
	let smallest_eigenvalue = ((trace - discriminant) * 0.5).max(0.);
	(largest_eigenvalue.sqrt(), smallest_eigenvalue.sqrt())
}

pub fn black_or_white_for_best_contrast(background: Option<Color>) -> Color {
	let Some(bg) = background else { return core_types::consts::LAYER_OUTLINE_STROKE_COLOR };

	// Composite over black in gamma sRGB space, then decode to linear for the luminance test.
	let [gamma_r, gamma_g, gamma_b, alpha] = bg.to_gamma_srgb_channels();
	let composited = Color::from_gamma_srgb_channels(gamma_r * alpha, gamma_g * alpha, gamma_b * alpha, 1.);

	let threshold = (1.05 * 0.05f32).sqrt() - 0.05;

	if composited.luminance_rec_709() > threshold { Color::BLACK } else { Color::WHITE }
}

pub fn to_transform(transform: DAffine2) -> usvg::Transform {
	let cols = transform.to_cols_array();
	usvg::Transform::from_row(cols[0] as f32, cols[1] as f32, cols[2] as f32, cols[3] as f32, cols[4] as f32, cols[5] as f32)
}

fn get_outline_styles(render_params: &RenderParams) -> (kurbo::Stroke, peniko::Color) {
	use core_types::consts::LAYER_OUTLINE_STROKE_WEIGHT;

	let zoom = render_params.viewport_zoom.unwrap_or(1.);
	let outline_stroke = kurbo::Stroke {
		width: LAYER_OUTLINE_STROKE_WEIGHT / if zoom > 0. { zoom } else { 1. },
		miter_limit: 4.,
		join: Join::Miter,
		start_cap: Cap::Butt,
		end_cap: Cap::Butt,
		dash_pattern: Default::default(),
		dash_offset: 0.,
	};

	let outline_color = black_or_white_for_best_contrast(render_params.artboard_background);
	let outline_color_peniko = SRGBA8::from(outline_color).to_peniko_color();

	(outline_stroke, outline_color_peniko)
}

fn draw_raster_outline(scene: &mut VelloSceneBuilder, outline_transform: &DAffine2, render_params: &RenderParams) {
	let (outline_stroke, outline_color_peniko) = get_outline_styles(render_params);

	let mut outline_path = rectangle_path(DVec2::ZERO, DVec2::ONE);
	outline_path.apply_affine(Affine::new(outline_transform.to_cols_array()));

	scene.stroke(&outline_stroke, Affine::IDENTITY, outline_color_peniko, None, &outline_path);
}

/// Emits an SVG `<path>` element for each outline in `outlines`, all filled by the `fill_paint` through one paint server, so the GPU renders a paint only it draws once for all of them.
#[allow(clippy::too_many_arguments)]
fn emit_svg_fill_paths(
	render: &mut SvgRender,
	outlines: impl IntoIterator<Item = String>,
	fill_paint: Option<&Graphic>,
	item_transform: DAffine2,
	element_transform: DAffine2,
	applied_stroke_transform: DAffine2,
	bounds_matrix: DAffine2,
	render_params: &RenderParams,
) {
	let mut outlines = outlines.into_iter().peekable();
	if outlines.peek().is_none() {
		return;
	}

	let fill_attribute = fill_paint
		.map(|paint| paint.render(render, item_transform, element_transform, applied_stroke_transform, bounds_matrix, render_params, PaintTarget::Fill))
		.unwrap_or_else(|| r#" fill="none""#.to_string());
	let matrix = format_transform_matrix(element_transform);

	for d in outlines {
		render.leaf_tag("path", |attributes| {
			attributes.push("d", d);
			if !matrix.is_empty() {
				attributes.push(ATTR_TRANSFORM, matrix.clone());
			}
			attributes.push_val(fill_attribute.clone());
		});
	}
}

/// The whole-ramp settings a gradient item carries beside its element, defaulting each absent one.
pub(crate) fn gradient_settings_from_item(item: ItemRef<'_, Gradient>) -> GradientSettings {
	match item {
		ItemRef::ListItem(list, index) => GradientSettings::from_list_row_attributes(list, index),
		ItemRef::Item(item) => GradientSettings::from_item_attributes(item),
	}
}

/// Whether the affine transform inverts to a finite matrix (a zero, subnormal, or NaN determinant does not).
pub(crate) fn transform_is_invertible(transform: DAffine2) -> bool {
	transform.matrix2.determinant().recip().is_finite()
}

/// Maps `transform` into the space of `reference`, exactly for the reference itself even when it can't be inverted.
fn transform_relative_to(reference: DAffine2, transform: DAffine2) -> DAffine2 {
	if transform == reference {
		DAffine2::IDENTITY
	} else if transform_is_invertible(reference) {
		reference.inverse() * transform
	} else {
		transform
	}
}

/// How a gradient item's contours are laid out, decided by its curvatures and model.
pub(crate) fn gradient_shape(item: ItemRef<'_, Gradient>) -> GradientShape {
	GradientShape::new(
		item.attribute_cloned_or_default(ATTR_GRADIENT_START_CURVATURE),
		item.attribute_cloned_or_default(ATTR_GRADIENT_END_CURVATURE),
		item.attribute_cloned_or_default(ATTR_GRADIENT_MODEL),
		item.attribute_cloned_or_default(ATTR_TRANSFORM),
	)
}

/// Whether a gradient item draws as one paint masked by another in SVG, which a single SVG paint server can't hold.
pub(crate) fn gradient_draws_masked(item: ItemRef<'_, Gradient>) -> bool {
	svg_gradient_standard(gradient_shape(item)).is_some_and(|gradient| gradient.is_masked())
}

/// How SVG draws a gradient of this shape when it isn't one of the forms: as SVG 2 draws its curvatures, or under the Apollonian model, as its stand-in where no image the GPU renders replaces it.
pub(crate) fn svg_gradient_standard(shape: GradientShape) -> Option<GradientStandard> {
	match shape {
		GradientShape::Linear | GradientShape::Radial => None,
		GradientShape::Standard(gradient) | GradientShape::Apollonian(GradientApollonian { svg_stand_in: gradient, .. }) => Some(gradient),
	}
}

/// Whether a paint holds a gradient SVG only approximates (see [`GradientShape::svg_draws_exactly`]), among its own gradients or those of the graphics it nests.
fn svg_only_approximates(paint: &Graphic) -> bool {
	match paint {
		Graphic::Gradient(item) => !gradient_shape(ItemRef::Item(item)).svg_draws_exactly(),
		Graphic::GradientList(list) => (0..list.len()).any(|index| !gradient_shape(ItemRef::ListItem(list, index)).svg_draws_exactly()),
		Graphic::Graphic(item) => svg_only_approximates(item.element()),
		Graphic::GraphicList(list) => list.iter_element_values().any(svg_only_approximates),
		_ => false,
	}
}

/// Whether a solid or gradient paint rendering as content (see [`paint_draws_by_its_colors`]) takes maps or images from the GPU for its effects, which can't reach the pattern it paints through.
/// Found by rendering it as content in the document, placed by `content_transform` in the current user space.
fn svg_paint_needs_the_gpu(paint: &Graphic, render: &SvgRender, content_transform: DAffine2, render_params: &RenderParams) -> bool {
	if !paint_has_effects_beyond_its_colors(paint) || !render.images_replace_markup(render_params) {
		return false;
	}

	let mut content = SvgRender::new();
	content.transform = render.transform * content_transform;
	content.ancestors_reach = render.ancestors_reach;
	let paint_render_params = RenderParams {
		inherited_appearance: None,
		..render_params.clone()
	};
	paint.render_svg(&mut content, &paint_render_params);
	!content.effect_maps.is_empty() || !content.deferred_images.is_empty()
}

/// Maps a gradient's `transform` into the frame handed to the renderer: most shapes keep the full matrix (so a
/// non-uniform transform makes an ellipse), while linear is reduced to the equivalent non-sheared gradient line (the
/// axis projected onto the band normal) so the iso-color bands keep following a sheared transform, which Vello can
/// represent since it stores only two endpoints.
pub(crate) fn gradient_placement(transform: DAffine2, shape: GradientShape) -> DAffine2 {
	if shape != GradientShape::Linear {
		return transform;
	}
	desheared_placement(transform)
}

/// The frame with the same gradient-space position along the gradient line as `transform` but no shear, as [`gradient_placement`] places a linear gradient.
fn desheared_placement(transform: DAffine2) -> DAffine2 {
	let axis = transform.matrix2.x_axis;
	let band_normal = transform.matrix2.y_axis.perp();
	let line = axis.try_project_onto(band_normal).unwrap_or(axis);
	DAffine2 {
		matrix2: DMat2::from_cols(line, line.perp()),
		translation: transform.translation,
	}
}

/// Renderable gradient samples of `(position, color, original midpoint)`, as produced by [`Gradient::interpolated_samples`].
type GradientSamples = Vec<(f64, Color, Option<f64>)>;

/// The gradient's renderable samples, bracketed for the `Clear` spread (which neither SVG nor Vello supports natively) by transparent guard stops.
///
/// The guards share the unit range's end offsets, ordered so the pad extension paints transparency outward while the later
/// of each pair of coincident stops cuts the paint off exactly at the range's boundaries. The guard at the start is left out
/// when the gradient's position can't reach before it.
pub(crate) fn spread_adjusted_samples(gradient: &Gradient, settings: GradientSettings, reaches_before_start: bool) -> GradientSamples {
	let samples = gradient.interpolated_samples(settings);
	if settings.spread != GradientSpread::Clear {
		return samples;
	}

	// A stopless gradient paints solid black, matching `Gradient::evaluate`
	let first_color = samples.first().map_or(Color::BLACK, |&(_, color, _)| color);
	let last_color = samples.last().map_or(Color::BLACK, |&(_, color, _)| color);
	let needs_start_anchor = samples.first().is_none_or(|&(position, ..)| position > 0.);
	let needs_end_anchor = samples.last().is_none_or(|&(position, ..)| position < 1.);

	let mut adjusted = Vec::with_capacity(samples.len() + 4);

	// Lead with the transparent guard, then anchor the visible range's start color
	if reaches_before_start {
		adjusted.push((0., Color::TRANSPARENT, None));
	}
	if needs_start_anchor {
		adjusted.push((0., first_color, None));
	}

	adjusted.extend(samples);

	// Anchor the visible range's end color, then cut to the trailing transparent guard
	if needs_end_anchor {
		adjusted.push((1., last_color, None));
	}
	adjusted.push((1., Color::TRANSPARENT, None));

	adjusted
}

/// Converts a gradient's renderer samples to peniko color stops, keeping each color's full precision.
fn peniko_color_stops(samples: &[(f64, Color, Option<f64>)]) -> peniko::ColorStops {
	let stop = |offset: f64, color: Color| peniko::ColorStop {
		offset: offset as f32,
		color: peniko::color::DynamicColor::from_alpha_color(peniko::Color::new(color.to_gamma_srgb_channels())),
	};

	// A gradient with no stops paints as solid black, matching `Gradient::evaluate`
	if samples.is_empty() {
		return peniko::ColorStops([stop(0., Color::BLACK)].into_iter().collect());
	}

	peniko::ColorStops(samples.iter().map(|&(position, color, _)| stop(position, color)).collect())
}

/// The gradient in its own space before the brush transform places it: the line from the origin along +X to 1 for linear, or the unit circle about the origin for radial.
fn unit_gradient_kind(gradient_form: GradientForm) -> peniko::GradientKind {
	match gradient_form {
		GradientForm::Linear => peniko::LinearGradientPosition {
			start: kurbo::Point::ORIGIN,
			end: kurbo::Point::new(1., 0.),
		}
		.into(),
		GradientForm::Radial => peniko::RadialGradientPosition {
			start_center: kurbo::Point::ORIGIN,
			start_radius: 0.,
			end_center: kurbo::Point::ORIGIN,
			end_radius: 1.,
		}
		.into(),
	}
}

/// The radius an end circle shrunk to a point is drawn with, since SVG paints a gradient ending in a circle of radius 0 as its last stop's color rather than the cone's limit.
const POINT_END_RADIUS: f64 = 1e-7;

/// The color an end stop gives when painted alone, from a gradient's renderable `samples`, with no stops painting black.
fn end_stop_color(samples: &[(f64, Color, Option<f64>)], end: RampEnd) -> Color {
	let sample = match end {
		RampEnd::First => samples.first(),
		RampEnd::Last => samples.last(),
	};
	sample.map_or(Color::BLACK, |&(_, color, _)| color)
}

/// What one layer of a curved gradient paints, in gradient space.
#[derive(Clone, Copy, Debug, PartialEq)]
enum StandardPaint {
	/// The ramp read along the cone's circles.
	Cone(Cone),
	/// The ramp read along the gradient line.
	Ramp(AxisRamp),
	/// An end stop's color.
	Solid(RampEnd),
}

/// The layers a curved gradient draws, from the bottom up, each hidden past the side of a line across the gradient line that it's kept to, if any.
fn standard_layers(gradient: GradientStandard) -> Vec<(StandardPaint, Option<HalfPlane>)> {
	let side = |at, keeps_before| Some(HalfPlane { at, keeps_before });

	match gradient {
		GradientStandard::Cone(cone) => vec![(StandardPaint::Cone(cone), None)],
		GradientStandard::Ramp { ramp, keep } => vec![(StandardPaint::Ramp(ramp), keep)],
		GradientStandard::Solid { end, keep } => vec![(StandardPaint::Solid(end), keep)],
		GradientStandard::Profile { split, before, after } => vec![(StandardPaint::Ramp(before), side(split, true)), (StandardPaint::Ramp(after), side(split, false))],
		GradientStandard::Nothing => Vec::new(),
	}
}

/// A ramp drawn from its end nearer the gradient's start, returned too, to its other end measured from there, which a renderer's single precision then keeps precise.
/// Drawn from its last stop, it's `reversed` (from 1 to 0) so its position nears 0 rather than 1 there, where single precision is finer.
fn rebased_ramp(ramp: AxisRamp) -> (f64, f64, bool) {
	let (anchor, anchor_t) = ramp.anchor();
	let reversed = anchor_t == 1.;
	let far_end = if reversed { -ramp.width } else { ramp.width };
	(anchor, far_end, reversed)
}

/// A gradient's renderable samples read from its last stop to its first. Since a midpoint shapes the span after its stop, each stop takes the mirrored midpoint of the stop before it, and the first takes the last's.
fn reversed_samples(samples: &[(f64, Color, Option<f64>)]) -> GradientSamples {
	let midpoints: Vec<f64> = samples.iter().filter_map(|&(_, _, midpoint)| midpoint).collect();
	let mut preceding_midpoints = midpoints.iter().rev().skip(1).chain(midpoints.last());

	samples
		.iter()
		.rev()
		.map(|&(position, color, midpoint)| (1. - position, color, midpoint.and_then(|_| preceding_midpoints.next()).map(|preceding| 1. - preceding)))
		.collect()
}

/// The `transform` of gradient space moved along the gradient line to `origin`, in double precision before a renderer takes it in single precision.
fn rebased_transform(transform: DAffine2, origin: f64) -> DAffine2 {
	transform * DAffine2::from_translation(DVec2::new(origin, 0.))
}

/// A gradient's renderable samples with at least the two stops SVG and Vello need to read a curved gradient along its contours, rather than painting a solid color everywhere.
pub(crate) fn with_two_stops_at_least(shape: GradientShape, samples: &mut GradientSamples) {
	if matches!(shape, GradientShape::Linear | GradientShape::Radial) {
		return;
	}

	match samples.as_slice() {
		[] => *samples = vec![(0., Color::BLACK, None), (1., Color::BLACK, None)],
		&[(_, color, midpoint)] => *samples = vec![(0., color, midpoint), (1., color, None)],
		_ => {}
	}
}

/// One layer of a gradient's SVG paint: a paint server written into the defs, shown only where the luminance mask, if any, lets it through.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SvgGradientLayer {
	pub paint: u64,
	pub mask: Option<u64>,
}

/// Writes the SVG paint servers drawing a gradient of this `shape` into `defs`, returning its layers from the bottom up, none if it paints nothing. Those reading its ramp take its
/// `stops` markup (of its `samples`) and its `spread` attribute, every server is placed by `transform` from gradient space, and a mask paints over `area`, an element's tag and geometry.
pub(crate) fn write_svg_gradient_paint(
	defs: &mut String,
	shape: GradientShape,
	samples: &[(f64, Color, Option<f64>)],
	stops: &str,
	spread: &str,
	transform: DAffine2,
	area: &str,
) -> Vec<SvgGradientLayer> {
	fn server(defs: &mut String, element: &str, geometry: &str, attributes: &str, stops: &str) -> u64 {
		let id = generate_uuid();
		let _ = write!(defs, r#"<{element} id="{id}" gradientUnits="userSpaceOnUse"{geometry}{attributes}>{stops}</{element}>"#);
		id
	}
	let placed = |transform: DAffine2| {
		let matrix = format_transform_matrix(transform);
		if matrix.is_empty() { String::new() } else { format!(r#" gradientTransform="{matrix}""#) }
	};
	let unmasked = |paint| vec![SvgGradientLayer { paint, mask: None }];

	let gradient = match shape {
		GradientShape::Linear => return unmasked(server(defs, "linearGradient", r#" x1="0" y1="0" x2="1" y2="0""#, &format!("{spread}{}", placed(transform)), stops)),
		GradientShape::Radial => return unmasked(server(defs, "radialGradient", r#" cx="0" cy="0" r="1""#, &format!("{spread}{}", placed(transform)), stops)),
		GradientShape::Standard(gradient) | GradientShape::Apollonian(GradientApollonian { svg_stand_in: gradient, .. }) => gradient,
	};

	let linear = |[x1, x2]: [f64; 2]| format!(r#" x1="{x1}" y1="0" x2="{x2}" y2="0""#);
	let radial = |cone: Cone| {
		let end_radius = cone.end_radius.max(POINT_END_RADIUS);
		format!(r#" cx="{}" cy="0" r="{end_radius}" fx="{}" fy="0" fr="{}""#, cone.end_center, cone.start_center, cone.start_radius)
	};
	let end_color = |end| end_stop_color(samples, end);

	// A step at `at` from one color to the other, as a unit-long gradient there with both stops at its start
	let step = |defs: &mut String, at: f64, direction: f64, [before, after]: [Color; 2]| {
		let stops = format!("{}{}", svg_stop(0., before), svg_stop(0., after));
		server(defs, "linearGradient", &linear([0., direction.signum()]), &placed(rebased_transform(transform, at)), &stops)
	};

	let mut layers = Vec::new();
	for (paint, mask) in standard_layers(gradient) {
		let paint = match paint {
			StandardPaint::Cone(cone) => server(defs, "radialGradient", &radial(cone), &format!("{spread}{}", placed(transform)), stops),
			StandardPaint::Ramp(ramp) if ramp.is_step() => step(defs, ramp.start, ramp.width, [end_color(RampEnd::First), end_color(RampEnd::Last)]),
			StandardPaint::Ramp(ramp) => {
				let (anchor, far_end, reversed) = rebased_ramp(ramp);
				let stops = match reversed {
					true => reversed_samples(samples)
						.iter()
						.map(|&(position, color, midpoint)| svg_stop_with_midpoint(position, color, midpoint))
						.collect(),
					false => stops.to_string(),
				};
				server(
					defs,
					"linearGradient",
					&linear([0., far_end]),
					&format!("{spread}{}", placed(rebased_transform(transform, anchor))),
					&stops,
				)
			}
			// A single stop paints its color everywhere
			StandardPaint::Solid(end) => server(defs, "linearGradient", "", "", &svg_stop(0., end_color(end))),
		};

		// A luminance mask of white where the layer shows and black where it's hidden
		let mask = mask.map(|keep| {
			let colors = if keep.keeps_before { [Color::WHITE, Color::BLACK] } else { [Color::BLACK, Color::WHITE] };
			let fill = format!("url(#{})", step(defs, keep.at, 1., colors));

			let id = generate_uuid();
			let _ = write!(defs, r#"<mask id="{id}"><{area} fill="{fill}" /></mask>"#);
			id
		});

		layers.push(SvgGradientLayer { paint, mask });
	}
	layers
}

/// The markup of an SVG gradient stop at `offset` with this color.
fn svg_stop(offset: f64, color: Color) -> String {
	svg_stop_with_midpoint(offset, color, None)
}

/// The markup of an SVG gradient stop at `offset` with this color, marked with the `midpoint` of the gradient stop it is, if any, which SVG import reads back.
fn svg_stop_with_midpoint(offset: f64, color: Color, midpoint: Option<f64>) -> String {
	let mut stop = format!(r##"<stop offset="{offset}" stop-color="#{}""##, SRGBA8::from(color).to_rgb_hex());
	if color.a() < 1. {
		let _ = write!(stop, r#" stop-opacity="{}""#, (color.a() * 1000.).round() / 1000.);
	}
	if let Some(midpoint) = midpoint {
		let _ = write!(stop, r#" graphite:midpoint="{}""#, (midpoint * 1000.).round() / 1000.);
	}
	stop.push_str(" />");
	stop
}

/// The peniko extend mode for a spread; `Clear` rides pad, with the transparent guard stops from `spread_adjusted_samples` doing the clearing.
fn peniko_extend(gradient_spread: GradientSpread) -> peniko::Extend {
	match gradient_spread {
		GradientSpread::Pad | GradientSpread::Clear => peniko::Extend::Pad,
		GradientSpread::Reflect => peniko::Extend::Reflect,
		GradientSpread::Repeat => peniko::Extend::Repeat,
	}
}

/// A brush Vello draws one layer of a gradient with.
#[derive(Clone, Debug)]
enum GradientBrush {
	Peniko(peniko::Brush),
	/// Apollonian circles, which only Vello GPU's fork draws.
	Apollonian(vello_gpu::PencilGradient),
}

impl<'b> From<&'b GradientBrush> for SceneBrush<'b> {
	fn from(brush: &'b GradientBrush) -> Self {
		match brush {
			GradientBrush::Peniko(brush) => brush.into(),
			GradientBrush::Apollonian(gradient) => gradient.into(),
		}
	}
}

/// A Vello brush and the transform placing it, in the space the gradient's own transform is placed in.
type PlacedBrush = (GradientBrush, DAffine2);

/// How Vello draws a gradient: layers from the bottom up, each a brush erased wherever its eraser, if any, paints.
#[derive(Clone, Debug)]
pub(crate) struct VelloGradientPaint(Vec<(PlacedBrush, Option<PlacedBrush>)>);

impl VelloGradientPaint {
	/// Draws it, with `draw` filling what it paints with a brush and the transform placing that brush.
	fn draw(&self, scene: &mut VelloSceneBuilder, draw: impl Fn(&mut VelloSceneBuilder, SceneBrush<'_>, DAffine2)) {
		for ((brush, transform), eraser) in &self.0 {
			let Some((eraser, eraser_transform)) = eraser else {
				draw(scene, brush.into(), *transform);
				continue;
			};

			// The eraser fills the whole view, so it leaves the edges of what the brush paints antialiased as they were
			scene.push_viewport_layer(peniko::Mix::Normal, 1.);
			draw(scene, brush.into(), *transform);
			scene.push_viewport_layer(peniko::BlendMode::new(peniko::Mix::Normal, peniko::Compose::DestOut), 1.);
			scene.fill_viewport(eraser, Some(kurbo::Affine::new(eraser_transform.to_cols_array())));
			scene.pop_layer();
			scene.pop_layer();
		}
	}
}

/// How Vello draws a gradient of this `shape` from its renderable `samples` read with its `spread`, with `placement` placing its gradient space, or `None` if it paints nothing.
fn vello_gradient_paint(shape: GradientShape, samples: &[(f64, Color, Option<f64>)], spread: GradientSpread, placement: DAffine2) -> Option<VelloGradientPaint> {
	let gradient = |kind: peniko::GradientKind, stops: peniko::ColorStops, extend: peniko::Extend| peniko::Gradient {
		kind,
		extend,
		stops,
		// Straight alpha, keeping parity with the SVG renderer's stop interpolation
		interpolation_alpha_space: peniko::InterpolationAlphaSpace::Unpremultiplied,
		..Default::default()
	};
	let brush = |kind: peniko::GradientKind, stops: peniko::ColorStops, extend: peniko::Extend| GradientBrush::Peniko(peniko::Brush::Gradient(gradient(kind, stops, extend)));
	let ramp = |kind: peniko::GradientKind| brush(kind, peniko_color_stops(samples), peniko_extend(spread));

	let gradient = match shape {
		GradientShape::Linear => return Some(VelloGradientPaint(vec![((ramp(unit_gradient_kind(GradientForm::Linear)), gradient_placement(placement, shape)), None)])),
		GradientShape::Radial => return Some(VelloGradientPaint(vec![((ramp(unit_gradient_kind(GradientForm::Radial)), placement), None)])),
		// Its contours come from its own geometry, so its ramp takes the linear kind, which goes unused
		GradientShape::Apollonian(parameters) => {
			let ramp = gradient(unit_gradient_kind(GradientForm::Linear), peniko_color_stops(samples), peniko_extend(spread));
			let apollonian = vello_gpu::PencilGradient {
				ramp,
				geometry: apollonian_geometry(&parameters),
			};
			return Some(VelloGradientPaint(vec![((GradientBrush::Apollonian(apollonian), placement), None)]));
		}
		GradientShape::Standard(gradient) => gradient,
	};

	// Ramps along the gradient line are placed like the linear form, and circles by the full placement
	let desheared = desheared_placement(placement);
	let linear = |[start, end]: [f64; 2]| -> peniko::GradientKind {
		peniko::LinearGradientPosition {
			start: kurbo::Point::new(start, 0.),
			end: kurbo::Point::new(end, 0.),
		}
		.into()
	};
	let radial = |cone: Cone| -> peniko::GradientKind {
		peniko::RadialGradientPosition {
			start_center: kurbo::Point::new(cone.start_center, 0.),
			start_radius: cone.start_radius as f32,
			end_center: kurbo::Point::new(cone.end_center, 0.),
			end_radius: cone.end_radius as f32,
		}
		.into()
	};
	let stops = |colors: &[(f32, Color)]| {
		let stop = |&(offset, color): &(f32, Color)| peniko::ColorStop {
			offset,
			color: peniko::color::DynamicColor::from_alpha_color(peniko::Color::new(color.to_gamma_srgb_channels())),
		};
		peniko::ColorStops(colors.iter().map(stop).collect())
	};
	let end_color = |end| end_stop_color(samples, end);

	// A step at `at` from one color to the other, as a unit-long gradient there with both stops at its start
	let step = |at: f64, direction: f64, [before, after]: [Color; 2]| {
		let brush = brush(linear([0., direction.signum()]), stops(&[(0., before), (0., after)]), peniko::Extend::Pad);
		(brush, rebased_transform(desheared, at))
	};

	let layers: Vec<_> = standard_layers(gradient)
		.into_iter()
		.map(|(paint, mask)| {
			let paint = match paint {
				StandardPaint::Cone(cone) => (ramp(radial(cone)), placement),
				StandardPaint::Ramp(axis_ramp) if axis_ramp.is_step() => step(axis_ramp.start, axis_ramp.width, [end_color(RampEnd::First), end_color(RampEnd::Last)]),
				StandardPaint::Ramp(axis_ramp) => {
					let (anchor, far_end, reversed) = rebased_ramp(axis_ramp);
					let stops = if reversed { peniko_color_stops(&reversed_samples(samples)) } else { peniko_color_stops(samples) };
					(brush(linear([0., far_end]), stops, peniko_extend(spread)), rebased_transform(desheared, anchor))
				}
				StandardPaint::Solid(end) => (GradientBrush::Peniko(peniko::Brush::Solid(peniko::Color::new(end_color(end).to_gamma_srgb_channels()))), placement),
			};

			// The eraser is opaque wherever the layer is hidden
			let eraser = mask.map(|keep| {
				let colors = if keep.keeps_before {
					[Color::TRANSPARENT, Color::BLACK]
				} else {
					[Color::BLACK, Color::TRANSPARENT]
				};
				step(keep.at, 1., colors)
			});

			(paint, eraser)
		})
		.collect();

	(!layers.is_empty()).then_some(VelloGradientPaint(layers))
}

/// The Apollonian circles of a gradient as Vello GPU's Apollonian gradient paint takes them, in single precision.
fn apollonian_geometry(parameters: &GradientApollonian) -> vello_gpu::PencilGeometry {
	let circle = |circle: &AxisCircle| [circle.a as f32, circle.b as f32, circle.c as f32];

	vello_gpu::PencilGeometry {
		start: circle(&parameters.start),
		end: circle(&parameters.end),
		selection: match parameters.selection {
			CrossingSelection::SameSideAs { radical_x } => vello_gpu::PencilSelection::SameSideAs { radical_x: radical_x as f32 },
			CrossingSelection::OnArc { quadratic } => vello_gpu::PencilSelection::OnArc {
				quadratic: quadratic.map(|coefficient| coefficient as f32),
			},
		},
		wrap: parameters.wrap.map(|wrap| vello_gpu::PencilWrap {
			reference_x: wrap.reference_x as f32,
			band_side: wrap.band_side as f32,
			t: wrap.t as f32,
		}),
		t_scale: parameters.t_scale as f32,
		t_offset: parameters.t_offset as f32,
	}
}

/// How Vello draws one gradient paint item, in the space `multiplied_transform` places it in.
/// `for_mask` keeps the fill opacity at full, as [`ItemRef::paint_fill_and_opacity`] explains.
fn create_gradient_paint(gradient_item: ItemRef<'_, Gradient>, multiplied_transform: &DAffine2, for_mask: bool) -> Option<VelloGradientPaint> {
	let (stops, settings, paint_opacity) = painted_gradient(gradient_item, for_mask)?;

	let shape = gradient_shape(gradient_item);
	let gradient_transform: DAffine2 = gradient_item.attribute_cloned_or_default(ATTR_TRANSFORM);

	let mut samples = spread_adjusted_samples(&stops, settings, shape.reaches_before_start());
	with_two_stops_at_least(shape, &mut samples);

	if paint_opacity < 1. {
		// A stopless ramp gets its black stop downstream, too late to be faded, so it needs one here instead
		if samples.is_empty() {
			samples.push((0., Color::BLACK, None));
		}

		for (_, color, _) in &mut samples {
			*color = color.with_alpha(color.a() * paint_opacity);
		}
	}

	// The unit gradient is placed by the full transform so a non-uniform transform produces the intended ellipse
	vello_gradient_paint(shape, &samples, settings.spread, multiplied_transform * gradient_transform)
}

/// The Vello stroke style for a vector stroke, with negative dash lengths clamped to zero.
fn to_kurbo_stroke(stroke: &graphic_types::vector_types::vector::style::Stroke) -> kurbo::Stroke {
	let cap = match stroke.cap {
		StrokeCap::Butt => Cap::Butt,
		StrokeCap::Round => Cap::Round,
		StrokeCap::Square => Cap::Square,
	};
	let join = match stroke.join {
		StrokeJoin::Miter => Join::Miter,
		StrokeJoin::Bevel => Join::Bevel,
		StrokeJoin::Round => Join::Round,
	};

	kurbo::Stroke {
		width: stroke.weight,
		miter_limit: stroke.join_miter_limit,
		join,
		start_cap: cap,
		end_cap: cap,
		dash_pattern: stroke.dash_lengths.iter().map(|length| length.max(0.)).collect(),
		dash_offset: stroke.dash_offset,
	}
}
/// How a paint covers the area of a filled or stroked shape.
enum PaintBrush {
	/// The paint shows nothing, like a fully transparent color.
	Nothing,
	Solid(peniko::Color),
	/// A gradient, with the transform from the content's space into the shape's.
	Gradient(VelloGradientPaint, DAffine2),
	/// Content no brush can carry, which draws clipped to the area instead.
	Clipped,
}

impl PaintBrush {
	/// The brush with a solid color made opaque, and the opacity taken from it.
	fn split_opacity(self) -> (Self, f32) {
		match self {
			Self::Solid(color) => (Self::Solid(color.with_alpha(1.)), color.components[3]),
			brush => (brush, 1.),
		}
	}

	/// Draws what the paint covers with, by `draw` given each brush and the transform placing it in the shape's space. Draws nothing for [`Self::Clipped`].
	fn draw(&self, scene: &mut VelloSceneBuilder, draw: impl Fn(&mut VelloSceneBuilder, SceneBrush<'_>, Option<kurbo::Affine>)) {
		match self {
			Self::Nothing | Self::Clipped => {}
			Self::Solid(color) => draw(scene, (*color).into(), None),
			Self::Gradient(paint, inverse_element_transform) => paint.draw(scene, |scene, brush, gradient_to_device| {
				let brush_transform = kurbo::Affine::new((*inverse_element_transform * gradient_to_device).to_cols_array());
				draw(scene, brush, Some(brush_transform));
			}),
		}
	}
}

/// Which way a paint covers a shape, without building anything to draw it with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PaintKind {
	/// No paint, or one that shows nothing.
	Nothing,
	/// A solid color or a gradient drawn by its colors (see [`paint_draws_by_its_colors`]), which brushes carry.
	Brush,
	/// Content no brush can carry, which draws clipped to the area instead.
	Clipped,
}

fn paint_kind(paint: Option<&Graphic>) -> PaintKind {
	match paint {
		None | Some(Graphic::None(_) | Graphic::NoneList(_)) => PaintKind::Nothing,
		Some(paint) if paint_draws_by_its_colors(paint) => PaintKind::Brush,
		Some(_) => PaintKind::Clipped,
	}
}

/// The brush `paint` covers a shape with, drawn under `element_transform` within content placed by `multiplied_transform`.
fn paint_brush(paint: &Graphic, multiplied_transform: DAffine2, element_transform: DAffine2, for_mask: bool) -> PaintBrush {
	match paint_kind(Some(paint)) {
		PaintKind::Nothing => return PaintBrush::Nothing,
		PaintKind::Clipped => return PaintBrush::Clipped,
		PaintKind::Brush => {}
	}

	let solid = |color: Option<Color>| match color {
		Some(color) => PaintBrush::Solid(SRGBA8::from(color).to_peniko_color()),
		None => PaintBrush::Nothing,
	};
	let gradient = |gradient_item: ItemRef<'_, Gradient>| {
		let Some(paint) = create_gradient_paint(gradient_item, &multiplied_transform, for_mask) else {
			return PaintBrush::Nothing;
		};

		let inverse_element_transform = if transform_is_invertible(element_transform) {
			element_transform.inverse()
		} else {
			Default::default()
		};
		PaintBrush::Gradient(paint, inverse_element_transform)
	};

	match paint {
		Graphic::Color(item) => solid(faded_paint_color(ItemRef::Item(item), for_mask)),
		Graphic::ColorList(list) => solid(composite_paint_colors(list, for_mask)),
		Graphic::Gradient(item) => gradient(ItemRef::Item(item)),
		Graphic::GradientList(list) => gradient(ItemRef::ListItem(list, 0)),
		// Every other paint was classified as drawing nothing or clipped above
		_ => PaintBrush::Nothing,
	}
}

// TODO: Click targets can be removed from the render output, since the vector data is available in the vector modify data the editor observes on 'Path' nodes.
// This will require that the transform for child layers into that layer space be calculated, or it could be returned from the RenderOutput instead of click targets.
#[derive(Debug, Default, Clone, PartialEq, DynAny)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RenderMetadata {
	pub upstream_footprints: HashMap<NodeId, Footprint>,
	pub local_transforms: HashMap<NodeId, DAffine2>,
	pub first_element_source_id: HashMap<NodeId, Option<NodeId>>,
	/// A layer's own click targets in its space, which for a group leaves out its child layers.
	pub click_targets: HashMap<NodeId, Vec<Arc<ClickTarget>>>,
	/// Source-geometry outlines for hover/selection overlays, separate from `click_targets` so
	/// nodes with an `editor:click_target` override still outline the precise geometry.
	pub outlines: HashMap<NodeId, Vec<Arc<ClickTarget>>>,
	/// Group layers, whose child layers' targets the editor composes into theirs instead of `click_targets` holding them.
	pub group_layers: HashSet<NodeId>,
	/// Per-layer text frame from item 0's `editor:text_frame` attribute.
	/// The Text tool composes this with `transform_to_viewport(layer)` to position its drag cage.
	pub text_frames: HashMap<NodeId, DAffine2>,
	pub clip_targets: HashSet<NodeId>,
	/// Per-layer source geometry as the holder item, carrying the pool element and its paths attribute.
	#[cfg_attr(feature = "serde", serde(skip))]
	pub vector_data: HashMap<NodeId, Arc<Item<Vector>>>,
	/// Per-layer `ATTR_APPEARANCE` item attribute, exposed so message handlers can read it.
	#[cfg_attr(feature = "serde", serde(skip))]
	pub appearance_attributes: HashMap<NodeId, Arc<Appearance>>,
	/// Per-layer distance its effects paint past its content, in document pixels, for layers with effects.
	pub effects_reach: HashMap<NodeId, f64>,
	/// Per-layer bounding box of the frames that its effects and those nested in it paint anywhere in, in document pixels, for layers with such effects.
	pub effects_frames: HashMap<NodeId, [DVec2; 2]>,
	pub backgrounds: Vec<Background>,
}

impl RenderMetadata {
	pub fn apply_transform(&mut self, transform: DAffine2) {
		for value in self.upstream_footprints.values_mut() {
			value.transform = transform * value.transform;
		}
	}

	/// Merge another RenderMetadata into this one.
	/// Values from `other` take precedence for duplicate keys.
	pub fn merge(&mut self, other: &RenderMetadata) {
		// Destructure Self to get errors when new fields are added to the struct
		let RenderMetadata {
			upstream_footprints,
			local_transforms,
			first_element_source_id,
			click_targets,
			outlines,
			group_layers,
			text_frames,
			clip_targets,
			vector_data,
			appearance_attributes,
			effects_reach,
			effects_frames,
			backgrounds,
		} = self;
		upstream_footprints.extend(other.upstream_footprints.iter());
		local_transforms.extend(other.local_transforms.iter());
		first_element_source_id.extend(other.first_element_source_id.iter());
		click_targets.extend(other.click_targets.iter().map(|(k, v)| (*k, v.clone())));
		outlines.extend(other.outlines.iter().map(|(k, v)| (*k, v.clone())));
		group_layers.extend(other.group_layers.iter());
		text_frames.extend(other.text_frames.iter());
		clip_targets.extend(other.clip_targets.iter());
		vector_data.extend(other.vector_data.iter().map(|(id, data)| (*id, data.clone())));
		appearance_attributes.extend(other.appearance_attributes.iter().map(|(id, data)| (*id, data.clone())));
		effects_reach.extend(other.effects_reach.iter());
		effects_frames.extend(other.effects_frames.iter());

		// TODO: Find a better non O(n^2) way to merge backgrounds
		for background in &other.backgrounds {
			if !backgrounds.contains(background) {
				backgrounds.push(background.clone());
			}
		}
	}
}

#[derive(Debug, Default, Clone, PartialEq, DynAny, serde::Serialize, serde::Deserialize)]
pub struct Background {
	pub location: DVec2,
	pub dimensions: DVec2,
}

// TODO: Rename to "Graphical"
pub trait Render: BoundingBox {
	fn render_svg(&self, render: &mut SvgRender, render_params: &RenderParams);

	fn render_to_vello(&self, scene: &mut VelloSceneBuilder, transform: DAffine2, _render_params: &RenderParams);

	/// The upstream click targets for each layer are collected during the render so that they do not have to be calculated for each click detection.
	/// `inherited_appearance` is the nearest ancestor's appearance, cascading to items that lack their own, mirroring the render cascade.
	fn add_upstream_click_targets(&self, _click_targets: &mut Vec<ClickTarget>, _inherited_appearance: Option<&Appearance>) {}

	/// Like `add_upstream_click_targets` but for visual outlines. `List<Vector>` overrides this to ignore `editor:click_target` so outlines reflect the actual geometry.
	fn add_upstream_outline_targets(&self, outlines: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
		self.add_upstream_click_targets(outlines, inherited_appearance);
	}

	// TODO: Store all click targets in a vec which contains the AABB, click target, and path
	// fn add_click_targets(&self, click_targets: &mut Vec<([DVec2; 2], ClickTarget, Vec<NodeId>)>, current_path: Option<NodeId>) {}

	/// Recursively iterate over data in the render (including nested layer stacks upstream of a vector node, in the case of a boolean operation) to collect the footprints, click targets, and vector modify.
	fn collect_metadata(&self, _metadata: &mut RenderMetadata, _footprint: Footprint, _element_id: Option<NodeId>, _inherited_appearance: Option<&Appearance>) {}

	fn contains_artboard(&self) -> bool {
		false
	}

	fn new_ids_from_hash(&mut self, _reference: Option<NodeId>) {}
}

// SAFETY: The trait object borrows nothing, so it is already its own static type
unsafe impl dyn_any::StaticType for dyn Render + Send + Sync {
	type Static = dyn Render + Send + Sync;
}

/// The graphic with the effects of its items at every depth cut down to those carried out in their content's own image (see [`content_image_effects`]), which is the shape it clips by as a clipping base.
/// `None` if that leaves nothing out.
fn content_image(graphic: &Graphic) -> Option<Graphic> {
	fn reduced_effects(effects: Option<&Effects>) -> Option<Effects> {
		match content_image_effects(effects?) {
			Cow::Owned(reduced) => Some(reduced),
			Cow::Borrowed(_) => None,
		}
	}
	fn reduced_item<T: Clone>(item: &Item<T>, nested: fn(&T) -> Option<T>) -> Option<Item<T>> {
		let effects = reduced_effects(item.attribute::<Effects>(ATTR_EFFECTS));
		let element = nested(item.element());
		if effects.is_none() && element.is_none() {
			return None;
		}

		let mut reduced = Item::from_parts(element.unwrap_or_else(|| item.element().clone()), item.attributes().clone());
		if let Some(effects) = effects {
			reduced.set_attribute(ATTR_EFFECTS, effects);
		}
		Some(reduced)
	}
	fn reduced_list<T: Clone>(list: &List<T>, nested: fn(&T) -> Option<T>) -> Option<List<T>> {
		let mut reduced: Option<List<T>> = None;
		for index in 0..list.len() {
			let effects = reduced_effects(list.attribute::<Effects>(ATTR_EFFECTS, index));
			let element = list.element(index).and_then(nested);
			if effects.is_none() && element.is_none() {
				continue;
			}

			let reduced = reduced.get_or_insert_with(|| list.clone());
			if let Some(effects) = effects {
				reduced.set_attribute(ATTR_EFFECTS, index, effects);
			}
			if let Some(element) = element
				&& let Some(slot) = reduced.element_mut(index)
			{
				*slot = element;
			}
		}
		reduced
	}
	fn none<T>(_: &T) -> Option<T> {
		None
	}

	match graphic {
		Graphic::None(_) | Graphic::NoneList(_) | Graphic::StrokeList(_) => None,
		Graphic::Graphic(item) => reduced_item(item, content_image).map(|item| Graphic::Graphic(Box::new(item))),
		Graphic::Vector(item) => reduced_item(item, none).map(|item| Graphic::Vector(Box::new(item))),
		Graphic::Image(item) => reduced_item(item, none).map(|item| Graphic::Image(Box::new(item))),
		Graphic::Brushwork(item) => reduced_item(item, none).map(Graphic::Brushwork),
		Graphic::Color(item) => reduced_item(item, none).map(Graphic::Color),
		Graphic::Gradient(item) => reduced_item(item, none).map(Graphic::Gradient),
		Graphic::Generator(item) => reduced_item(item, none).map(Graphic::Generator),
		Graphic::Text(item) => reduced_item(item, none).map(Graphic::Text),
		Graphic::GraphicList(list) => reduced_list(list, content_image).map(Graphic::GraphicList),
		Graphic::VectorList(list) => reduced_list(list, none).map(Graphic::VectorList),
		Graphic::ImageList(list) => reduced_list(list, none).map(Graphic::ImageList),
		Graphic::BrushworkList(list) => reduced_list(list, none).map(Graphic::BrushworkList),
		Graphic::ColorList(list) => reduced_list(list, none).map(Graphic::ColorList),
		Graphic::GradientList(list) => reduced_list(list, none).map(Graphic::GradientList),
		Graphic::GeneratorList(list) => reduced_list(list, none).map(Graphic::GeneratorList),
		Graphic::TextList(list) => reduced_list(list, none).map(Graphic::TextList),
	}
}

/// The clipping base an item makes of its `element` placed by `item_transform` with its `effects`, as its content's image (see [`content_image`]),
/// and whether it's nested in a group taking the item's transform and the effects left, rather than being the element alone.
fn clipping_base<'a>(element: &'a Graphic, item_transform: DAffine2, effects: Option<&Effects>) -> (Cow<'a, Graphic>, bool) {
	let element = content_image(element).map_or(Cow::Borrowed(element), Cow::Owned);

	match effects.map(content_image_effects).filter(|effects| !effects.change_nothing()) {
		Some(effects) => {
			let nested = Item::new_from_element(element.into_owned())
				.with_attribute(ATTR_TRANSFORM, item_transform)
				.with_attribute(ATTR_EFFECTS, effects.into_owned());
			(Cow::Owned(Graphic::Graphic(Box::new(nested))), true)
		}
		None => (element, false),
	}
}

/// The clipping base the item of a `vector` makes as its content's image (see [`content_image`]), in a list of its own.
fn vector_clipping_base(vector: &Vector, item: ItemRef<'_, Vector>) -> List<Vector> {
	let mut base = Item::from_parts(vector.clone(), item.clone_item_attributes());
	if let Some(Cow::Owned(effects)) = item.attribute::<Effects>(ATTR_EFFECTS).map(content_image_effects) {
		base.set_attribute(ATTR_EFFECTS, effects);
	}
	List::new_from_item(base)
}

/// The region a mask of the `masker` placed by `transform` covers in the user space: its drawn bounds grown by the reach of the effects nested inside, or `None` without edges.
fn masker_region(masker: &Graphic, transform: DAffine2) -> Option<[DVec2; 2]> {
	let RenderBoundingBox::Rectangle([min, max]) = drawn_bounding_box(masker, transform) else {
		return None;
	};

	let reach = nested_effects_reach(masker, transform, |_| true);
	Some([min - reach, max + reach])
}

/// The shapes in the document a clipping `base` reducible to a clip path clips by the union of, which `base_to_document` places there, each filled by the nonzero rule.
/// They're the paths SVG draws of each vector: its contours together, and each face it fills where its segments branch.
fn clip_base_shapes(base: &Graphic, base_to_document: DAffine2) -> Vec<BezPath> {
	let mut shapes = Vec::new();
	let mut add = |item: ItemRef<'_, Vector>| {
		let placement = Affine::new((base_to_document * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM)).to_cols_array());
		shapes.push(item.contours().iter().flat_map(|contour| (placement * contour).into_iter()).collect());
		if item.fills_faces() {
			shapes.extend(item.faces().iter().map(|face| placement * face));
		}
	};

	match base {
		Graphic::Vector(item) => add(ItemRef::Item(item)),
		Graphic::VectorList(list) => (0..list.len()).for_each(|index| add(ItemRef::ListItem(list, index))),
		_ => {}
	}
	shapes
}

/// Emits one item of graphic content as SVG, wrapped in a group carrying the item's transform, opacity, and blend mode.
/// `mask_state` carries the sibling clipping run between a list's items; a lone item has no siblings, so both mask inputs stay inert.
fn render_graphic_item_svg(item: ItemRef<'_, Graphic>, next_clips: bool, mask_state: &mut Option<(u64, MaskType)>, render: &mut SvgRender, render_params: &RenderParams) {
	let Some(element) = item.element() else { return };
	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let blend_mode: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);
	// This item's declared appearance (if any) cascades to descendants lacking their own
	let child_render_params = item
		.attribute::<Appearance>(ATTR_APPEARANCE)
		.and_then(Appearance::declared)
		.map(|appearance| render_params.for_child_item(appearance));
	let render_params = child_render_params.as_ref().unwrap_or(render_params);
	let compositing = item.compositing(render_params, transform).clipped(mask_state.is_some());
	let render_params = &embedding_images_to_blend(render, render_params, &compositing);

	let matrix = format_transform_matrix(transform);
	let mut masked_by = None;

	if next_clips && mask_state.is_none() {
		let uuid = generate_uuid();
		let (base, nested) = clipping_base(element, transform, item.attribute::<Effects>(ATTR_EFFECTS));
		let mask_type = if base.can_reduce_to_clip_path(render_params.inherited_appearance.as_ref()) {
			MaskType::Clip
		} else {
			MaskType::Mask
		};

		// A base nested to take the item's effects carries the item's transform itself
		let base_transform = if nested { DAffine2::IDENTITY } else { transform };
		let mut svg = SvgRender::new();
		svg.transform = render.transform * base_transform;
		svg.ancestors_reach = render.ancestors_reach;
		svg.open_groups.clip = true;
		base.render_svg(&mut svg, &render_params.for_clipper());

		// The def is resolved in this list's space, so the masker's own transform has to be baked into it
		let masker = match matrix.is_empty() || nested {
			true => svg.svg.to_svg_string(),
			false => format!(r##"<g transform="{matrix}">{}</g>"##, svg.svg.to_svg_string()),
		};

		render.svg_defs.push_str(&svg.svg_defs);
		render.take_gpu_images(&mut svg, render_params);
		mask_type.write_to_defs(&mut render.svg_defs, uuid, masker, masker_region(&base, base_transform));
		if mask_type == MaskType::Clip {
			render.record_clip_shapes(&format!("url(#mask-{uuid})"), || clip_base_shapes(&base, svg.transform), render_params);
		}

		*mask_state = Some((uuid, mask_type));
	} else if let Some((uuid, mask_type)) = *mask_state {
		if !next_clips {
			*mask_state = None;
		}

		masked_by = Some((mask_type.to_attribute(), format!("url(#mask-{uuid})")));
	}

	let render_item = |render: &mut SvgRender| {
		// The filter also covers how far the effects nested inside reach past the content, measured in this user space
		let effects = compositing.effects.map(|(effects, _)| effects);
		let bounds = || match drawn_bounding_box(element, transform) {
			RenderBoundingBox::Rectangle([min, max]) => {
				let nested_reach = nested_effects_reach(element, transform, |_| true);
				RenderBoundingBox::Rectangle([min - nested_reach, max + nested_reach])
			}
			// Masks can give content without edges, like a color layer, the edges its effects need
			RenderBoundingBox::Infinite => match effects.and_then(|effects| masks::masked_extent(effects, transform)) {
				Some(extent) => RenderBoundingBox::Rectangle(extent),
				None => RenderBoundingBox::Infinite,
			},
			bounds => bounds,
		};
		let frame = || match drawn_bounding_box(element, DAffine2::IDENTITY) {
			RenderBoundingBox::Rectangle(bounds) => Some(frame_of_bounds(bounds, transform)),
			_ => None,
		};

		// Warps change even content without edges within their frames, so its effects, masks included, are carried out over the area in view, as for an endless color or gradient
		let endless_area = match effects {
			Some(effects) if warps_change_endless_content(effects) && matches!(bounds(), RenderBoundingBox::Infinite) => filtered_endless_area(effects, &compositing, render, render_params),
			_ => None,
		};
		let effects_bounds = || match (bounds(), endless_area) {
			(RenderBoundingBox::Infinite, Some(area)) => RenderBoundingBox::Rectangle(area),
			(bounds, _) => bounds,
		};

		// Masks that leave it without edges wrap it in a group of their own, which takes the blend mode so it blends with what lies beneath
		let has_mask = effects.is_some_and(|effects| effects.operations().any(|operation| matches!(operation, EffectOperation::Mask { .. })));
		let endless_mask = match effects {
			Some(effects) if has_mask && matches!(effects_bounds(), RenderBoundingBox::Infinite) => masks::write_endless_content_mask(render, effects, transform, render_params),
			_ => None,
		};
		let endless_masked = endless_mask.is_some();

		render_svg_within_mask(render, endless_mask, blend_mode, |render| {
			// Found only for effects taking the content's frame, the only ones measuring from what's painted past it
			let nested_reach = match effects {
				Some(effects) if effects.any_takes_frame() => nested_effects_reach(element, transform, |_| true),
				_ => DVec2::ZERO,
			};

			let (deferred, compositing) = start_deferred_markup(
				render,
				render_params,
				&compositing,
				|| compositing.bounds_with_frame(effects_bounds(), frame),
				endless_area.is_none(),
				nested_reach.max_element(),
			);
			let filters = compositing.svg_filters(render, render_params, effects_bounds, |keeps| Graphic::Graphic(Box::new(effects_content(item, element.clone(), keeps))));
			let filtered = filters.is_some();

			render_svg_through_filters(render, filters, compositing.opacity, |render| {
				render.parent_tag(
					"g",
					|attributes| {
						if !matrix.is_empty() {
							attributes.push(ATTR_TRANSFORM, matrix.clone());
						}

						// A filter's wrapping group takes the opacity and blend mode instead
						if filtered {
							return;
						}

						let opacity = compositing.opacity_without_effects();
						if opacity < 1. {
							attributes.push("opacity", opacity.to_string());
						}

						if blend_mode != BlendMode::default() && !endless_masked {
							attributes.push("style", blend_mode.render());
						}
					},
					|render| {
						let (parent_transform, parent_reach) = (render.transform, render.ancestors_reach);
						render.transform = parent_transform * transform;
						if filtered && let Some((effects, _)) = compositing.effects {
							// Measured in the document, where effects with a reach depending on the content's bounds, like a radial blur, take them there
							let content_bounds = match effects.reach_depends_on_size().then(bounds) {
								Some(RenderBoundingBox::Rectangle(content_bounds)) => (parent_transform * Quad::from_box(content_bounds)).bounding_box(),
								_ => [DVec2::ZERO; 2],
							};
							let overhang = (nested_reach * spans_along_axes(parent_transform.matrix2)).max_element();
							render.ancestors_reach += effects.read_reach_around(render.transform, content_bounds, overhang);
						}
						element.render_svg(render, render_params);
						(render.transform, render.ancestors_reach) = (parent_transform, parent_reach);
					},
				);
			});

			finish_deferred_markup(render, deferred, render_params, blend_mode, || {
				Graphic::Graphic(Box::new(without_opacity_and_blend_mode(item, element.clone())))
			});
		});
	};

	// The mask rides an untransformed wrapper so it resolves in this list's space rather than the item's own
	match masked_by {
		Some((attribute, selector)) => render.parent_tag("g", |attributes| attributes.push(attribute, selector), render_item),
		None => render_item(render),
	}
}

/// Draws one item of graphic content into the Vello scene, layering for the item's opacity, blend mode, and sibling clipping.
/// `mask_element_and_transform` carries the clipping run between a list's items; a lone item passes inert mask inputs.
#[allow(clippy::too_many_arguments)]
fn render_graphic_item_to_vello<'a>(
	item: ItemRef<'a, Graphic>,
	next_clips: bool,
	mask_element_and_transform: &mut Option<(Cow<'a, Graphic>, DAffine2)>,
	scene: &mut VelloSceneBuilder,
	parent_transform: DAffine2,
	render_params: &RenderParams,
) {
	let Some(element) = item.element() else { return };
	let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let transform = parent_transform * item_transform;
	let blend_mode_attr: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);
	// This item's declared appearance (if any) cascades to descendants lacking their own
	let child_render_params = item
		.attribute::<Appearance>(ATTR_APPEARANCE)
		.and_then(Appearance::declared)
		.map(|appearance| render_params.for_child_item(appearance));
	let render_params = child_render_params.as_ref().unwrap_or(render_params);
	let compositing = item.compositing(render_params, transform).clipped(mask_element_and_transform.is_some());

	let blend_mode = match render_params.render_mode {
		RenderMode::Outline => peniko::Mix::Normal,
		_ => blend_mode_attr.to_peniko(),
	};
	let needs_layer = !compositing.effects_draw_compositing() && (compositing.opacity < 1. || (render_params.render_mode != RenderMode::Outline && blend_mode_attr != BlendMode::default()));

	// The bounds are only worth finding for the layers or effects group that need them
	let bounds = if needs_layer || mask_element_and_transform.is_some() || compositing.effects.is_some() {
		drawn_bounding_box(element, transform)
	} else {
		RenderBoundingBox::None
	};

	// The layers and effects group also cover how far the effects nested inside reach past the content
	let nested_reach = match bounds {
		RenderBoundingBox::Rectangle(_) => nested_effects_reach(element, transform, |_| true),
		_ => DVec2::ZERO,
	};
	// The frame is the group's bounds in its own space, without what nested effects reach past them
	let frame = || match drawn_bounding_box(element, DAffine2::IDENTITY) {
		RenderBoundingBox::Rectangle(bounds) => Some(frame_of_bounds(bounds, transform)),
		_ => None,
	};
	let layer_rect = match compositing.bounds_with_frame(bounds, frame) {
		RenderBoundingBox::Rectangle(bounds) => Some(inflate_bounds(bounds, compositing.reach_around(bounds, nested_reach.max_element()) + nested_reach)),
		_ => None,
	};

	// Content reading what lies beneath it would find nothing inside a layer (its own, or a clipping mask's), so a group holding some renders offscreen instead, where what it drew so far lies beneath
	let isolated = needs_layer || mask_element_and_transform.is_some();
	let offscreen = isolated && render_params.render_mode != RenderMode::Outline && nested_effects_read_backdrop(element);
	let layer = if needs_layer
		&& !offscreen
		&& let Some(rect) = layer_rect
	{
		scene.push_layer(
			peniko::Fill::NonZero,
			peniko::BlendMode::new(blend_mode, peniko::Compose::SrcOver),
			compositing.opacity,
			kurbo::Affine::IDENTITY,
			&rect,
		);
		true
	} else {
		false
	};

	let effects_bounds = || match bounds {
		RenderBoundingBox::Rectangle(bounds) => rect_bounds(inflate_bounds(bounds, nested_reach)),
		bounds => bounds,
	};
	let draw_content = |scene: &mut VelloSceneBuilder| {
		let mut draw = |scene: &mut VelloSceneBuilder| {
			compositing.draw_with_effects(scene, parent_transform, render_params, effects_bounds, frame, nested_reach.max_element(), |scene| {
				element.render_to_vello(scene, transform, render_params)
			});
		};
		match (offscreen, bounds) {
			(false, _) => draw(scene),
			(true, RenderBoundingBox::None) => {}
			(true, _) => scene.draw_effects(
				&Effects::default(),
				1.,
				compositing.opacity,
				blend_mode_attr,
				true,
				layer_rect,
				DAffine2::IDENTITY,
				None,
				&mut |_, _| {},
				&mut draw,
			),
		}
	};

	if next_clips && mask_element_and_transform.is_none() {
		// A base nested to take the item's effects carries the item's transform itself
		let (base, nested) = clipping_base(element, item_transform, item.attribute::<Effects>(ATTR_EFFECTS));
		let base_transform = if nested { parent_transform } else { transform };
		*mask_element_and_transform = Some((base, base_transform));

		draw_content(scene);
	} else if let Some((mask_element, transform_mask)) = mask_element_and_transform.clone() {
		if !next_clips {
			*mask_element_and_transform = None;
		}

		// Content without edges, like a color layer, is clipped in layers covering the whole render
		let push_layer = |scene: &mut VelloSceneBuilder, blend_mode: peniko::BlendMode| match layer_rect {
			Some(rect) => scene.push_layer(peniko::Fill::NonZero, blend_mode, 1., kurbo::Affine::IDENTITY, &rect),
			None => scene.push_viewport_layer(blend_mode, 1.),
		};
		let clipped = layer_rect.is_some() || bounds == RenderBoundingBox::Infinite;

		if clipped {
			push_layer(scene, peniko::Mix::Normal.into());
			mask_element.render_to_vello(scene, transform_mask, &render_params.for_clipper());
			push_layer(scene, peniko::BlendMode::new(peniko::Mix::Normal, peniko::Compose::SrcIn));
		}

		draw_content(scene);

		if clipped {
			scene.pop_layer();
			scene.pop_layer();
		}
	} else {
		draw_content(scene);
	}

	if layer {
		scene.pop_layer();
	}
}

/// Recurses one item of graphic content for metadata, composing the item's transform into the footprint and cascading its appearance.
fn collect_graphic_item_metadata(item: ItemRef<'_, Graphic>, metadata: &mut RenderMetadata, footprint: Footprint, inherited_appearance: Option<&Appearance>) {
	let Some(element) = item.element() else { return };
	let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	// This item's appearance (if any) cascades to descendants lacking their own
	let child_appearance = Appearance::cascade(item.attribute::<Appearance>(ATTR_APPEARANCE), inherited_appearance);

	let mut footprint = footprint;
	footprint.transform *= item_transform;

	if let Some(layer) = item.layer() {
		let painted: fn(&EffectOperation) -> bool = |operation| !operation.paints_only_within_content();
		let nested = nested_effects_reach(element, footprint.transform, painted);
		let own = (item.attribute::<Effects>(ATTR_EFFECTS)).map_or(DVec2::ZERO, |effects| {
			effects_reach_around(effects, footprint.transform, || drawn_bounding_box(element, footprint.transform), nested.max_element(), painted)
		});
		let reach = (own + nested).max_element();
		if reach > 0. {
			metadata.effects_reach.insert(layer, reach);
		}
		if let Some(frames) = item_painted_frames(element, item.attribute(ATTR_EFFECTS), footprint.transform) {
			metadata.effects_frames.insert(layer, frames);
		}
	}

	// An anonymous wrapper item (no layer tag) still recurses to reach nested content with "editor:layer_path" attributes
	element.collect_metadata(metadata, footprint, item.layer(), child_appearance);
}

/// Collects one graphic item's click and outline targets, baked through the item's transform.
fn collect_graphic_item_targets(item: ItemRef<'_, Graphic>, inherited_appearance: Option<&Appearance>, click_targets: &mut Vec<ClickTarget>, outlines: &mut Vec<ClickTarget>) {
	let Some(element) = item.element() else { return };
	let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let child_appearance = Appearance::cascade(item.attribute::<Appearance>(ATTR_APPEARANCE), inherited_appearance);

	let mut new_click_targets = Vec::new();
	element.add_upstream_click_targets(&mut new_click_targets, child_appearance);
	for click_target in new_click_targets.iter_mut() {
		click_target.apply_transform(item_transform)
	}
	click_targets.extend(new_click_targets);

	let mut new_outlines = Vec::new();
	element.add_upstream_outline_targets(&mut new_outlines, child_appearance);
	for outline in new_outlines.iter_mut() {
		outline.apply_transform(item_transform)
	}
	outlines.extend(new_outlines);
}

/// The full metadata pass over a run of graphic items: per-item recursion, then the aggregated targets when an `element_id` names the run.
fn collect_graphic_items_metadata<'a>(
	items: impl Iterator<Item = ItemRef<'a, Graphic>> + Clone,
	metadata: &mut RenderMetadata,
	footprint: Footprint,
	element_id: Option<NodeId>,
	inherited_appearance: Option<&Appearance>,
) {
	for item in items.clone() {
		collect_graphic_item_metadata(item, metadata, footprint, inherited_appearance);
	}

	if let Some(element_id) = element_id {
		let mut own_click_targets = Vec::new();
		let mut own_outlines = Vec::new();

		// Tagged items are child layers with targets of their own, which the editor composes into the group when queried
		for item in items.filter(|item| item.layer().is_none()) {
			collect_graphic_item_targets(item, inherited_appearance, &mut own_click_targets, &mut own_outlines);
		}

		metadata.click_targets.insert(element_id, own_click_targets.into_iter().map(|x| x.into()).collect());
		metadata.outlines.insert(element_id, own_outlines.into_iter().map(|x| x.into()).collect());
		metadata.group_layers.insert(element_id);
	}
}

/// Collects one graphic item's click targets into the caller's list, baked through the item's transform.
fn add_graphic_item_click_targets(item: ItemRef<'_, Graphic>, click_targets: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
	let Some(element) = item.element() else { return };
	let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let child_appearance = Appearance::cascade(item.attribute::<Appearance>(ATTR_APPEARANCE), inherited_appearance);
	let mut new_click_targets = Vec::new();

	element.add_upstream_click_targets(&mut new_click_targets, child_appearance);

	for click_target in new_click_targets.iter_mut() {
		click_target.apply_transform(item_transform)
	}

	click_targets.extend(new_click_targets);
}

/// Collects one graphic item's outline targets into the caller's list, baked through the item's transform.
fn add_graphic_item_outline_targets(item: ItemRef<'_, Graphic>, outlines: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
	let Some(element) = item.element() else { return };
	let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let child_appearance = Appearance::cascade(item.attribute::<Appearance>(ATTR_APPEARANCE), inherited_appearance);
	let mut new_outlines = Vec::new();

	element.add_upstream_outline_targets(&mut new_outlines, child_appearance);

	for outline in new_outlines.iter_mut() {
		outline.apply_transform(item_transform)
	}

	outlines.extend(new_outlines);
}

/// Draws each of the `list`'s items with `draw`, recording them as they're drawn for images of what lies beneath content drawn after them.
fn render_list_items_svg<T: Clone + Send + Sync + 'static>(list: &List<T>, render: &mut SvgRender, render_params: &RenderParams, mut draw: impl FnMut(usize, &mut SvgRender))
where
	List<T>: Render,
{
	let record = render.record_drawn(|| list.clone(), render.transform, render_params);

	for index in 0..list.len() {
		draw(index, render);
		render.drew_items(record, index + 1);
	}
}

impl Render for Graphic {
	fn render_svg(&self, render: &mut SvgRender, render_params: &RenderParams) {
		// A lone item is recorded for images of what lies beneath content drawn after it, as a list records its own items
		let lone_item = matches!(
			self,
			Graphic::Graphic(_) | Graphic::Vector(_) | Graphic::Image(_) | Graphic::Brushwork(_) | Graphic::Color(_) | Graphic::Gradient(_) | Graphic::Generator(_) | Graphic::Text(_)
		);
		let record = if lone_item { render.record_drawn(|| self.clone(), render.transform, render_params) } else { None };

		match self {
			Graphic::None(_) | Graphic::NoneList(_) => (),
			Graphic::Graphic(item) => render_graphic_item_svg(ItemRef::Item(item), false, &mut None, render, render_params),
			Graphic::Vector(item) => render_vector_item_svg(ItemRef::Item(item), false, &mut None, render, render_params),
			Graphic::Image(item) => render_image_item_svg(ItemRef::Item(item), render, render_params),
			Graphic::Brushwork(item) => render_raster_gpu_item_svg(ItemRef::Item(item), render, render_params),
			Graphic::Color(item) => render_color_item_svg(ItemRef::Item(item), render, render_params),
			Graphic::Gradient(item) => render_gradient_item_svg(ItemRef::Item(item), render, render_params),
			Graphic::Generator(item) => render_generator_item_svg(ItemRef::Item(item), render, render_params),
			Graphic::Text(item) => render_text_item_svg(ItemRef::Item(item), render, render_params),
			Graphic::GraphicList(list) => list.render_svg(render, render_params),
			Graphic::VectorList(list) => list.render_svg(render, render_params),
			Graphic::ImageList(list) => list.render_svg(render, render_params),
			Graphic::BrushworkList(list) => list.render_svg(render, render_params),
			Graphic::ColorList(list) => list.render_svg(render, render_params),
			Graphic::GradientList(list) => list.render_svg(render, render_params),
			Graphic::GeneratorList(list) => list.render_svg(render, render_params),
			Graphic::TextList(list) => list.render_svg(render, render_params),
			Graphic::StrokeList(_) => (),
		}

		render.drew_items(record, 1);
	}

	fn render_to_vello(&self, scene: &mut VelloSceneBuilder, transform: DAffine2, render_params: &RenderParams) {
		match self {
			Graphic::None(_) | Graphic::NoneList(_) => (),
			Graphic::Graphic(item) => render_graphic_item_to_vello(ItemRef::Item(item), false, &mut None, scene, transform, render_params),
			Graphic::Vector(item) => {
				// A paint subtree supplies its own styling, so an element's appearance must not cascade into it
				let paint_render_params = RenderParams {
					inherited_appearance: None,
					..render_params.clone()
				};
				render_vector_item_to_vello(ItemRef::Item(item), false, &mut None, scene, transform, render_params, &paint_render_params);
			}
			Graphic::Image(item) => render_image_item_to_vello(ItemRef::Item(item), scene, transform, render_params),
			Graphic::Brushwork(item) => render_raster_gpu_item_to_vello(ItemRef::Item(item), scene, transform, render_params),
			Graphic::Color(item) => render_color_item_to_vello(ItemRef::Item(item), scene, transform, render_params),
			Graphic::Gradient(item) => render_gradient_item_to_vello(ItemRef::Item(item), scene, transform, render_params),
			Graphic::Generator(item) => render_generator_item_to_vello(ItemRef::Item(item), scene, transform, render_params),
			Graphic::Text(item) => render_text_item_to_vello(ItemRef::Item(item), scene, transform, render_params),
			Graphic::GraphicList(list) => list.render_to_vello(scene, transform, render_params),
			Graphic::VectorList(list) => list.render_to_vello(scene, transform, render_params),
			Graphic::ImageList(list) => list.render_to_vello(scene, transform, render_params),
			Graphic::BrushworkList(list) => list.render_to_vello(scene, transform, render_params),
			Graphic::ColorList(list) => list.render_to_vello(scene, transform, render_params),
			Graphic::GradientList(list) => list.render_to_vello(scene, transform, render_params),
			Graphic::GeneratorList(list) => list.render_to_vello(scene, transform, render_params),
			Graphic::TextList(list) => list.render_to_vello(scene, transform, render_params),
			Graphic::StrokeList(_) => (),
		}
	}

	fn collect_metadata(&self, metadata: &mut RenderMetadata, footprint: Footprint, element_id: Option<NodeId>, inherited_appearance: Option<&Appearance>) {
		if let Some(element_id) = element_id {
			// The footprint always lands; the transform (and for vectors the source layer) comes from the first item when one exists
			let first_item_inserts = |metadata: &mut RenderMetadata, transform: DAffine2| {
				metadata.upstream_footprints.insert(element_id, footprint);
				metadata.local_transforms.insert(element_id, transform);
			};

			match self {
				Graphic::None(_) | Graphic::NoneList(_) => {}
				Graphic::Graphic(_) | Graphic::GraphicList(_) => {
					metadata.upstream_footprints.insert(element_id, footprint);
				}
				Graphic::Vector(item) => {
					first_item_inserts(metadata, item.attribute_cloned_or_default(ATTR_TRANSFORM));
					metadata.first_element_source_id.insert(element_id, ItemRef::Item(item).layer());
				}
				Graphic::VectorList(list) => {
					metadata.upstream_footprints.insert(element_id, footprint);
					// TODO: Find a way to handle more than the first item
					if !list.is_empty() {
						let transform: DAffine2 = list.attribute_cloned_or_default(ATTR_TRANSFORM, 0);

						metadata.first_element_source_id.insert(element_id, ItemRef::ListItem(list, 0).layer());
						metadata.local_transforms.insert(element_id, transform);
					}
				}
				Graphic::Image(item) => first_item_inserts(metadata, item.attribute_cloned_or_default(ATTR_TRANSFORM)),
				Graphic::Brushwork(item) => first_item_inserts(metadata, item.attribute_cloned_or_default(ATTR_TRANSFORM)),
				Graphic::Color(item) => first_item_inserts(metadata, item.attribute_cloned_or_default(ATTR_TRANSFORM)),
				Graphic::Gradient(item) => first_item_inserts(metadata, item.attribute_cloned_or_default(ATTR_TRANSFORM)),
				Graphic::Generator(item) => first_item_inserts(metadata, item.attribute_cloned_or_default(ATTR_TRANSFORM)),
				Graphic::Text(item) => first_item_inserts(metadata, item.attribute_cloned_or_default(ATTR_TRANSFORM)),
				Graphic::ImageList(list) => {
					metadata.upstream_footprints.insert(element_id, footprint);

					// TODO: Find a way to handle more than the first item
					if !list.is_empty() {
						metadata.local_transforms.insert(element_id, list.attribute_cloned_or_default(ATTR_TRANSFORM, 0));
					}
				}
				Graphic::BrushworkList(list) => {
					metadata.upstream_footprints.insert(element_id, footprint);

					// TODO: Find a way to handle more than the first item
					if !list.is_empty() {
						metadata.local_transforms.insert(element_id, list.attribute_cloned_or_default(ATTR_TRANSFORM, 0));
					}
				}
				Graphic::ColorList(list) => {
					metadata.upstream_footprints.insert(element_id, footprint);

					// TODO: Find a way to handle more than the first item
					if !list.is_empty() {
						metadata.local_transforms.insert(element_id, list.attribute_cloned_or_default(ATTR_TRANSFORM, 0));
					}
				}
				Graphic::GradientList(list) => {
					metadata.upstream_footprints.insert(element_id, footprint);

					// TODO: Find a way to handle more than the first item
					if !list.is_empty() {
						metadata.local_transforms.insert(element_id, list.attribute_cloned_or_default(ATTR_TRANSFORM, 0));
					}
				}
				Graphic::GeneratorList(list) => {
					metadata.upstream_footprints.insert(element_id, footprint);

					// TODO: Find a way to handle more than the first item
					if !list.is_empty() {
						metadata.local_transforms.insert(element_id, list.attribute_cloned_or_default(ATTR_TRANSFORM, 0));
					}
				}
				Graphic::TextList(list) => {
					metadata.upstream_footprints.insert(element_id, footprint);

					// TODO: Find a way to handle more than the first item
					if !list.is_empty() {
						metadata.local_transforms.insert(element_id, list.attribute_cloned_or_default(ATTR_TRANSFORM, 0));
					}
				}
				Graphic::StrokeList(list) => {
					metadata.upstream_footprints.insert(element_id, footprint);

					// TODO: Find a way to handle more than the first item
					if !list.is_empty() {
						metadata.local_transforms.insert(element_id, list.attribute_cloned_or_default(ATTR_TRANSFORM, 0));
					}
				}
			}
		}

		match self {
			Graphic::None(_) | Graphic::NoneList(_) => (),
			Graphic::Graphic(item) => collect_graphic_items_metadata(std::iter::once(ItemRef::Item(item.as_ref())), metadata, footprint, element_id, inherited_appearance),
			Graphic::Vector(item) => collect_vector_items_metadata(std::iter::once(ItemRef::Item(item.as_ref())), metadata, footprint, element_id, inherited_appearance),
			Graphic::Image(item) => collect_raster_metadata(Some(ItemRef::Item(item)), metadata, footprint, element_id),
			Graphic::Brushwork(item) => collect_raster_metadata(Some(ItemRef::Item(item)), metadata, footprint, element_id),
			Graphic::Color(_) => (),
			Graphic::Gradient(item) => collect_gradient_items_metadata(std::iter::once(ItemRef::Item(item)), metadata, element_id),
			Graphic::Generator(_) => (),
			Graphic::Text(item) => collect_text_items_metadata(std::iter::once(ItemRef::Item(item)), metadata, footprint, element_id, inherited_appearance),
			Graphic::GraphicList(list) => list.collect_metadata(metadata, footprint, element_id, inherited_appearance),
			Graphic::VectorList(list) => list.collect_metadata(metadata, footprint, element_id, inherited_appearance),
			Graphic::ImageList(list) => list.collect_metadata(metadata, footprint, element_id, inherited_appearance),
			Graphic::BrushworkList(list) => list.collect_metadata(metadata, footprint, element_id, inherited_appearance),
			Graphic::ColorList(list) => list.collect_metadata(metadata, footprint, element_id, inherited_appearance),
			Graphic::GradientList(list) => list.collect_metadata(metadata, footprint, element_id, inherited_appearance),
			Graphic::GeneratorList(list) => list.collect_metadata(metadata, footprint, element_id, inherited_appearance),
			Graphic::TextList(list) => list.collect_metadata(metadata, footprint, element_id, inherited_appearance),
			Graphic::StrokeList(list) => list.collect_metadata(metadata, footprint, element_id, inherited_appearance),
		}
	}

	fn add_upstream_click_targets(&self, click_targets: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
		match self {
			Graphic::None(_) | Graphic::NoneList(_) => (),
			Graphic::Graphic(item) => add_graphic_item_click_targets(ItemRef::Item(item), click_targets, inherited_appearance),
			Graphic::Vector(item) => add_vector_item_click_targets(ItemRef::Item(item), click_targets, inherited_appearance),
			Graphic::Image(item) => add_unit_square_click_target(item.attribute_cloned_or_default(ATTR_TRANSFORM), click_targets),
			Graphic::Brushwork(item) => add_unit_square_click_target(item.attribute_cloned_or_default(ATTR_TRANSFORM), click_targets),
			Graphic::Color(_) => (),
			Graphic::Gradient(item) => add_gradient_item_click_targets(ItemRef::Item(item), click_targets),
			Graphic::Generator(_) => (),
			Graphic::Text(item) => add_text_item_click_targets(ItemRef::Item(item), click_targets, inherited_appearance),
			Graphic::GraphicList(list) => list.add_upstream_click_targets(click_targets, inherited_appearance),
			Graphic::VectorList(list) => list.add_upstream_click_targets(click_targets, inherited_appearance),
			Graphic::ImageList(list) => list.add_upstream_click_targets(click_targets, inherited_appearance),
			Graphic::BrushworkList(list) => list.add_upstream_click_targets(click_targets, inherited_appearance),
			Graphic::ColorList(list) => list.add_upstream_click_targets(click_targets, inherited_appearance),
			Graphic::GradientList(list) => list.add_upstream_click_targets(click_targets, inherited_appearance),
			Graphic::GeneratorList(list) => list.add_upstream_click_targets(click_targets, inherited_appearance),
			Graphic::TextList(list) => list.add_upstream_click_targets(click_targets, inherited_appearance),
			Graphic::StrokeList(list) => list.add_upstream_click_targets(click_targets, inherited_appearance),
		}
	}

	fn add_upstream_outline_targets(&self, outlines: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
		match self {
			Graphic::None(_) | Graphic::NoneList(_) => (),
			Graphic::Graphic(item) => add_graphic_item_outline_targets(ItemRef::Item(item), outlines, inherited_appearance),
			Graphic::Vector(item) => add_vector_item_outline_targets(ItemRef::Item(item), outlines, inherited_appearance),
			Graphic::Image(item) => add_unit_square_click_target(item.attribute_cloned_or_default(ATTR_TRANSFORM), outlines),
			Graphic::Brushwork(item) => add_unit_square_click_target(item.attribute_cloned_or_default(ATTR_TRANSFORM), outlines),
			Graphic::Color(_) => (),
			Graphic::Gradient(item) => add_gradient_item_outline_targets(ItemRef::Item(item), outlines),
			Graphic::Generator(_) => (),
			Graphic::Text(item) => add_text_item_outline_targets(ItemRef::Item(item), outlines, inherited_appearance),
			Graphic::GraphicList(list) => list.add_upstream_outline_targets(outlines, inherited_appearance),
			Graphic::VectorList(list) => list.add_upstream_outline_targets(outlines, inherited_appearance),
			Graphic::ImageList(list) => list.add_upstream_outline_targets(outlines, inherited_appearance),
			Graphic::BrushworkList(list) => list.add_upstream_outline_targets(outlines, inherited_appearance),
			Graphic::ColorList(list) => list.add_upstream_outline_targets(outlines, inherited_appearance),
			Graphic::GradientList(list) => list.add_upstream_outline_targets(outlines, inherited_appearance),
			Graphic::GeneratorList(list) => list.add_upstream_outline_targets(outlines, inherited_appearance),
			Graphic::TextList(list) => list.add_upstream_outline_targets(outlines, inherited_appearance),
			Graphic::StrokeList(list) => list.add_upstream_outline_targets(outlines, inherited_appearance),
		}
	}

	fn contains_artboard(&self) -> bool {
		match self {
			Graphic::Graphic(item) => item.element().contains_artboard(),
			Graphic::GraphicList(list) => list.contains_artboard(),
			_ => false,
		}
	}

	fn new_ids_from_hash(&mut self, reference: Option<NodeId>) {
		match self {
			Graphic::Graphic(item) => {
				let layer = ItemRef::Item(item).layer();
				item.element_mut().new_ids_from_hash(layer);
			}
			Graphic::Vector(item) => {
				edit_item_geometry(item, |vector, paths| vector.vector_new_ids_from_hash(paths, reference.map(|id| id.0).unwrap_or_default()));
			}
			Graphic::GraphicList(list) => list.new_ids_from_hash(reference),
			Graphic::VectorList(list) => list.new_ids_from_hash(reference),
			_ => (),
		}
	}
}

/// Reads the artboard metadata for the item at `index` from a `List<Artboard>`.
fn read_artboard_attributes(list: &List<Artboard>, index: usize) -> (DVec2, DVec2, Color, bool) {
	let location: DVec2 = list.attribute_cloned_or_default(ATTR_LOCATION, index);
	let dimensions: DVec2 = list.attribute_cloned_or_default(ATTR_DIMENSIONS, index);
	let background: Color = list.attribute_cloned_or_default(ATTR_BACKGROUND, index);
	let clip: bool = list.attribute_cloned_or_default(ATTR_CLIP, index);
	(location, dimensions, background, clip)
}

impl Render for List<Artboard> {
	fn render_svg(&self, render: &mut SvgRender, render_params: &RenderParams) {
		let record = render.record_drawn(|| self.clone(), render.transform, render_params);

		for index in 0..self.len() {
			let Some(content) = self.element(index).map(Artboard::as_graphic_list) else { continue };
			let (location, dimensions, background, clip) = read_artboard_attributes(self, index);

			let x = location.x.min(location.x + dimensions.x);
			let y = location.y.min(location.y + dimensions.y);
			let width = dimensions.x.abs();
			let height = dimensions.y.abs();

			// Background, which goes inside a clipping artboard's group since a clip path isolates what blends inside it from anything outside
			let outer_transform = render.transform;
			let background_rect = |render: &mut SvgRender, offset: DVec2| {
				render.leaf_tag("rect", |attributes| {
					attributes.push("fill", format!("#{}", SRGBA8::from(background).to_rgb_hex()));
					if background.a() < 1. {
						attributes.push("fill-opacity", ((background.a() * 1000.).round() / 1000.).to_string());
					}
					attributes.push("x", (x - offset.x).to_string());
					attributes.push("y", (y - offset.y).to_string());
					attributes.push("width", width.to_string());
					attributes.push("height", height.to_string());
				});

				// Recorded as the artboard without its content, until the whole artboard is once it's drawn
				let background_only = || List::new_from_item(Item::from_parts(Artboard::new(List::new()), self.clone_item_attributes(index)));
				let background = render.record_drawn(background_only, outer_transform, render_params);
				render.drew_items(background, 1);
			};
			if !clip {
				background_rect(render, DVec2::ZERO);
			}

			// Artwork
			render.parent_tag(
				// SVG group tag
				"g",
				// Group tag attributes
				|attributes| {
					let matrix = format_transform_matrix(DAffine2::from_translation(location));
					if !matrix.is_empty() {
						attributes.push(ATTR_TRANSFORM, matrix);
					}

					if clip {
						let id = format!("artboard-{}", generate_uuid());
						let selector = format!("url(#{id})");

						write!(
							&mut attributes.0.svg_defs,
							r##"<clipPath id="{id}"><rect x="{}" y="{}" width="{width}" height="{height}" /></clipPath>"##,
							x - location.x,
							y - location.y,
						)
						.unwrap();
						let shapes = || vec![Affine::new(outer_transform.to_cols_array()) * kurbo::Rect::new(x, y, x + width, y + height).to_path(0.1)];
						attributes.0.record_clip_shapes(&selector, shapes, render_params);
						attributes.push("clip-path", selector);
					}
				},
				// Artwork content
				|render| {
					// Everything inside is in the group's translated user space, the background included
					let parent_transform = render.transform;
					render.transform = parent_transform * DAffine2::from_translation(location);

					if clip {
						background_rect(render, location);
					}

					let mut render_params = render_params.clone();
					render_params.artboard_background = Some(background);
					content.render_svg(render, &render_params);
					render.transform = parent_transform;
				},
			);

			render.drew_items(record, index + 1);
		}
	}

	fn render_to_vello(&self, scene: &mut VelloSceneBuilder, transform: DAffine2, render_params: &RenderParams) {
		for index in 0..self.len() {
			let Some(content) = self.element(index).map(Artboard::as_graphic_list) else { continue };
			let (location, dimensions, background, clip) = read_artboard_attributes(self, index);

			let [a, b] = [location, location + dimensions];
			let rect = kurbo::Rect::new(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y));

			let artboard_transform = kurbo::Affine::new(transform.to_cols_array());

			let color = SRGBA8::from(background).to_peniko_color();
			scene.push_layer(peniko::Fill::NonZero, peniko::Mix::Normal, 1., artboard_transform, &rect);
			scene.fill(peniko::Fill::NonZero, artboard_transform, color, None, &rect);
			scene.pop_layer();

			if clip {
				scene.push_clip_layer(peniko::Fill::NonZero, kurbo::Affine::new(transform.to_cols_array()), &rect);
			}

			// Since the content's transform is right multiplied in when rendering the content, we just need to right multiply by the artboard offset here.
			let child_transform = transform * DAffine2::from_translation(location);
			let mut render_params = render_params.clone();
			render_params.artboard_background = Some(background);
			content.render_to_vello(scene, child_transform, &render_params);
			if clip {
				scene.pop_layer();
			}
		}
	}

	fn collect_metadata(&self, metadata: &mut RenderMetadata, footprint: Footprint, _element_id: Option<NodeId>, inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			let Some(content) = self.element(index).map(Artboard::as_graphic_list) else { continue };
			let (location, dimensions, _background, clip) = read_artboard_attributes(self, index);

			let layer_path: List<NodeId> = self.attribute_cloned_or_default::<NodeIdPath>(ATTR_EDITOR_LAYER_PATH, index).0;
			let element_id = layer_path.iter_element_values().next_back().copied();

			if let Some(element_id) = element_id {
				metadata
					.click_targets
					.insert(element_id, vec![ClickTarget::new_with_path(rectangle_path(DVec2::ZERO, dimensions), 0.).into()]);
				metadata.upstream_footprints.insert(element_id, footprint);
				metadata.local_transforms.insert(element_id, DAffine2::from_translation(location));
				if clip {
					metadata.clip_targets.insert(element_id);
				}
			}

			metadata.backgrounds.push(Background { location, dimensions });

			let mut child_footprint = footprint;
			child_footprint.transform *= DAffine2::from_translation(location);
			content.collect_metadata(metadata, child_footprint, None, inherited_appearance);
		}
	}

	fn add_upstream_click_targets(&self, click_targets: &mut Vec<ClickTarget>, _inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			let dimensions: DVec2 = self.attribute_cloned_or_default(ATTR_DIMENSIONS, index);
			click_targets.push(ClickTarget::new_with_path(rectangle_path(DVec2::ZERO, dimensions), 0.));
		}
	}

	fn contains_artboard(&self) -> bool {
		!self.is_empty()
	}
}

impl Render for List<Graphic> {
	fn render_svg(&self, render: &mut SvgRender, render_params: &RenderParams) {
		let mut mask_state = None;

		render_list_items_svg(self, render, render_params, |index, render| {
			let next_clips = index + 1 < self.len() && self.element(index + 1).unwrap().had_clip_enabled();
			render_graphic_item_svg(ItemRef::ListItem(self, index), next_clips, &mut mask_state, render, render_params);
		});
	}

	fn render_to_vello(&self, scene: &mut VelloSceneBuilder, transform: DAffine2, render_params: &RenderParams) {
		let mut mask_element_and_transform = None;

		for index in 0..self.len() {
			let next_clips = index + 1 < self.len() && self.element(index + 1).unwrap().had_clip_enabled();
			render_graphic_item_to_vello(ItemRef::ListItem(self, index), next_clips, &mut mask_element_and_transform, scene, transform, render_params);
		}
	}

	fn collect_metadata(&self, metadata: &mut RenderMetadata, footprint: Footprint, element_id: Option<NodeId>, inherited_appearance: Option<&Appearance>) {
		collect_graphic_items_metadata((0..self.len()).map(|index| ItemRef::ListItem(self, index)), metadata, footprint, element_id, inherited_appearance);
	}

	fn add_upstream_click_targets(&self, click_targets: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			add_graphic_item_click_targets(ItemRef::ListItem(self, index), click_targets, inherited_appearance);
		}
	}

	fn add_upstream_outline_targets(&self, outlines: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			add_graphic_item_outline_targets(ItemRef::ListItem(self, index), outlines, inherited_appearance);
		}
	}

	fn contains_artboard(&self) -> bool {
		self.iter_element_values().any(|element| element.contains_artboard())
	}

	fn new_ids_from_hash(&mut self, _reference: Option<NodeId>) {
		let (elements, layers) = self.element_and_attribute_slices_mut::<NodeIdPath>(ATTR_EDITOR_LAYER_PATH);
		for (element, layer) in elements.iter_mut().zip(layers.iter()) {
			element.new_ids_from_hash(layer.0.iter_element_values().next_back().copied());
		}
	}
}

/// Emits one vector shape as SVG, with no wrapping group of its own, at the `opacity` and `blend_mode` it draws in.
fn render_vector_shape_svg(item: ItemRef<'_, Vector>, vector: &Vector, opacity: f32, blend_mode: BlendMode, folded: Option<&FoldedPaints>, render: &mut SvgRender, render_params: &RenderParams) {
	let paths = item.attribute::<List<Path>>(ATTR_PATHS).unwrap_or_else(|| no_paths());
	let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);

	// The item's own declared appearance wins over one cascading down from an ancestor
	let own_appearance = item.attribute::<Appearance>(ATTR_APPEARANCE).and_then(Appearance::declared);
	let appearance = own_appearance.or(render_params.inherited_appearance.as_ref());
	let FillAndStroke {
		stroke: stroke_params,
		fill_paint,
		stroke_paint,
		stroke_below: wants_stroke_below,
	} = appearance.map(Appearance::fill_and_stroke).unwrap_or_default();
	let (fill_paint, stroke_paint) = match folded {
		Some(folded) => (folded.fill.as_ref(), folded.stroke.as_ref()),
		None => (fill_paint, stroke_paint),
	};

	// Only consider strokes with nonzero weight, since default strokes with zero weight would prevent assigning the correct stroke transform
	let has_real_stroke = stroke_params.as_ref().filter(|stroke| stroke.weight() > 0.);
	// A cascaded coverage records its stroke space in the ancestor's coordinates, so this item authors its own
	let set_stroke_transform = has_real_stroke
		.map(|stroke| if own_appearance.is_some() { stroke.transform } else { item_transform })
		.filter(|transform| transform_is_invertible(*transform));
	let applied_stroke_transform = set_stroke_transform.unwrap_or(item_transform);
	let applied_stroke_transform = render_params.alignment_parent_transform.unwrap_or(applied_stroke_transform);
	let element_transform = set_stroke_transform.map(|stroke_transform| item_transform * stroke_transform.inverse());
	let element_transform = element_transform.unwrap_or(DAffine2::IDENTITY);
	let contours = item.contours();
	let layer_bounds = contours_bounding_box(&contours, DAffine2::IDENTITY).unwrap_or_default();
	let transformed_bounds = contours_bounding_box(&contours, applied_stroke_transform).unwrap_or_default();
	let stroke_layer_bounds = contours_stroke_inclusive_bounding_box(&contours, DAffine2::IDENTITY, stroke_params.as_ref()).unwrap_or(layer_bounds);

	let bounds_matrix = DAffine2::from_scale_angle_translation(layer_bounds[1] - layer_bounds[0], 0., layer_bounds[0]);
	let stroke_bounds_matrix = DAffine2::from_scale_angle_translation(stroke_layer_bounds[1] - stroke_layer_bounds[0], 0., stroke_layer_bounds[0]);

	let mut path = String::new();

	let stroke_affine = Affine::new(applied_stroke_transform.to_cols_array());
	for bezpath in contours.iter() {
		path.push_str((stroke_affine * bezpath).to_svg().as_str());
	}

	let mask_type = if stroke_params.as_ref().map(|stroke| stroke.align) == Some(StrokeAlign::Inside) {
		MaskType::Clip
	} else {
		MaskType::Mask
	};

	let path_is_closed = contours.iter().all(|path| matches!(path.elements().last(), Some(PathEl::ClosePath)));
	let can_draw_aligned_stroke = path_is_closed
		&& stroke_params.as_ref().is_some_and(|stroke| stroke.has_renderable_stroke() && stroke.align.is_not_centered())
		&& stroke_paint.is_some_and(|graphic| !graphic.is_guaranteed_fully_transparent());
	let can_use_paint_order = !(fill_paint.is_none_or(|graphic| !graphic.is_guaranteed_to_cover_opaquely()) || mask_type == MaskType::Clip);

	let needs_separate_alignment_fill = can_draw_aligned_stroke && !can_use_paint_order;
	let override_paint_order = can_draw_aligned_stroke && can_use_paint_order;
	let use_face_fill = item.fills_faces();

	// Fills drawn as paths of their own composite with the stroke's path as one shape, through a group taking its opacity and blend mode
	if (needs_separate_alignment_fill || use_face_fill) && (opacity < 1. || blend_mode != BlendMode::default()) {
		let group_attributes = |attributes: &mut SvgRenderAttrs| {
			if opacity < 1. {
				attributes.push("opacity", opacity.to_string());
			}
			if blend_mode != BlendMode::default() {
				attributes.push("style", blend_mode.render());
			}
		};
		render.parent_tag("g", group_attributes, |render| {
			render_vector_shape_svg(item, vector, 1., BlendMode::default(), folded, render, render_params)
		});
		return;
	}

	if needs_separate_alignment_fill && !wants_stroke_below {
		emit_svg_fill_paths(
			render,
			[path.clone()],
			fill_paint,
			item_transform,
			element_transform,
			applied_stroke_transform,
			bounds_matrix,
			render_params,
		);
	}

	let push_id = needs_separate_alignment_fill.then_some({
		let id = format!("alignment-{}", generate_uuid());

		let cloned_vector = vector.clone();

		// The mask must draw at full alpha so the SVG `<mask>`/`<clipPath>` fully zeroes the path interior.
		// The wrapping SVG group (above) handles the user-set opacity.
		let mut mask_item = Item::new_from_element(cloned_vector)
			.with_attribute(ATTR_PATHS, paths.clone())
			.with_attribute(ATTR_GEOMETRY_CACHE, item.geometry_cache())
			.with_attribute(ATTR_TRANSFORM, item_transform);
		let black_fill = Graphic::ColorList(List::new_from_element(Color::BLACK));
		mask_item.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), black_fill));
		let vector_item = List::new_from_item(mask_item);

		(id, mask_type, vector_item)
	});

	if use_face_fill {
		let faces = item.faces();
		let face_outlines = faces.iter().map(|face_path| (stroke_affine * face_path).to_svg());
		emit_svg_fill_paths(
			render,
			face_outlines,
			fill_paint,
			item_transform,
			element_transform,
			applied_stroke_transform,
			bounds_matrix,
			render_params,
		);
	}

	render.leaf_tag("path", |attributes| {
		attributes.push("d", path.clone());
		let matrix = format_transform_matrix(element_transform);
		if !matrix.is_empty() {
			attributes.push(ATTR_TRANSFORM, matrix);
		}

		if let Some((ref id, mask_type, ref vector_item)) = push_id {
			let defs = &mut attributes.0.svg_defs;
			let mut svg = SvgRender::new();
			vector_item.render_svg(&mut svg, &render_params.for_alignment(applied_stroke_transform));
			// `push_id` is only `Some` when `can_draw_aligned_stroke`, which is gated on `path_is_closed`
			let (largest_scale, _) = singular_values(applied_stroke_transform);
			let inflation = stroke_params.as_ref().map(|stroke| stroke.max_aabb_inflation(true)).unwrap_or_default() * largest_scale;
			let quad = Quad::from_box(transformed_bounds).inflate(inflation);
			let (x, y) = quad.top_left().into();
			let (width, height) = (quad.bottom_right() - quad.top_left()).into();

			write!(defs, r##"{}"##, svg.svg_defs).unwrap();
			let rect = format!(r##"<rect x="{x}" y="{y}" width="{width}" height="{height}" fill="white" />"##);

			match mask_type {
				MaskType::Clip => write!(defs, r##"<clipPath id="{id}">{}</clipPath>"##, svg.svg.to_svg_string()).unwrap(),
				MaskType::Mask => write!(
					defs,
					r##"<mask id="{id}" maskUnits="userSpaceOnUse" maskContentUnits="userSpaceOnUse" x="{x}" y="{y}" width="{width}" height="{height}">{}{}</mask>"##,
					rect,
					svg.svg.to_svg_string()
				)
				.unwrap(),
			}
		}

		let mut render_params = render_params.clone();
		render_params.aligned_strokes = can_draw_aligned_stroke;
		render_params.stroke_below = override_paint_order || wants_stroke_below;

		let stroke_shape_attribute = stroke_params
			.as_ref()
			.map(|stroke| {
				if stroke_paint.is_some() {
					stroke.render(
						attributes.0,
						item_transform,
						element_transform,
						applied_stroke_transform,
						bounds_matrix,
						&render_params,
						PaintTarget::Stroke,
					)
				} else {
					String::new()
				}
			})
			.unwrap_or_default();

		// Need to avoid generating only paint attribute, otherwise SVG uses 1px width stroke as a fallback
		let stroke_visible = stroke_params.as_ref().is_some_and(|stroke| stroke.has_renderable_stroke()) && stroke_paint.is_some_and(|g| !g.is_guaranteed_fully_transparent());
		let stroke_attribute = if stroke_visible {
			stroke_paint
				.map(|paint| {
					// Gradient should align with the fill path bbox so that a shared gradient lines up across fill and stroke.
					// Only clipping-based paints and gradients drawn through masks need the stroke-inclusive bbox.
					let paint_bounds = match paint {
						Graphic::Gradient(item) if gradient_draws_masked(ItemRef::Item(item)) => stroke_bounds_matrix,
						Graphic::GradientList(list) if list.len() == 1 && gradient_draws_masked(ItemRef::ListItem(list, 0)) => stroke_bounds_matrix,
						Graphic::Color(_) | Graphic::Gradient(_) | Graphic::ColorList(_) | Graphic::GradientList(_) if paint_draws_by_its_colors(paint) => bounds_matrix,
						_ => stroke_bounds_matrix,
					};
					paint.render(
						attributes.0,
						item_transform,
						element_transform,
						applied_stroke_transform,
						paint_bounds,
						&render_params,
						PaintTarget::Stroke,
					)
				})
				.unwrap_or_else(|| r#" stroke="none""#.to_string())
		} else {
			String::new()
		};

		let fill_attribute = if needs_separate_alignment_fill || use_face_fill {
			r#" fill="none""#.to_string()
		} else {
			fill_paint
				.map(|paint| {
					paint.render(
						attributes.0,
						item_transform,
						element_transform,
						applied_stroke_transform,
						bounds_matrix,
						&render_params,
						PaintTarget::Fill,
					)
				})
				.unwrap_or_else(|| r#" fill="none""#.to_string())
		};

		if let Some((id, mask_type, _)) = push_id {
			let selector = format!("url(#{id})");
			attributes.push(mask_type.to_attribute(), selector);
		}
		attributes.push_val(fill_attribute);
		attributes.push_val(stroke_shape_attribute);
		attributes.push_val(stroke_attribute);

		if opacity < 1. {
			attributes.push("opacity", opacity.to_string());
		}

		if blend_mode != BlendMode::default() {
			attributes.push("style", blend_mode.render());
		}
	});

	// When splitting passes and stroke is below, draw the fill after the stroke.
	if needs_separate_alignment_fill && wants_stroke_below {
		emit_svg_fill_paths(
			render,
			[path.clone()],
			fill_paint,
			item_transform,
			element_transform,
			applied_stroke_transform,
			bounds_matrix,
			render_params,
		);
	}
}

/// Emits one item of vector content as SVG, handling the sibling clipping run carried in `clip_mask_state`.
/// A lone item has no siblings, so both mask inputs stay inert.
fn render_vector_item_svg(item: ItemRef<'_, Vector>, next_clips: bool, clip_mask_state: &mut Option<(u64, MaskType)>, render: &mut SvgRender, render_params: &RenderParams) {
	let Some(vector) = item.element() else { return };

	let mut masked_by = None;

	if next_clips && clip_mask_state.is_none() {
		let masker = Graphic::VectorList(vector_clipping_base(vector, item));
		let mask_type = if masker.can_reduce_to_clip_path(render_params.inherited_appearance.as_ref()) {
			MaskType::Clip
		} else {
			MaskType::Mask
		};
		let uuid = generate_uuid();

		let mut masker_svg = SvgRender::new();
		masker_svg.transform = render.transform;
		masker_svg.open_groups.clip = true;
		masker.render_svg(&mut masker_svg, &render_params.for_clipper());
		render.svg_defs.push_str(&masker_svg.svg_defs);
		render.take_gpu_images(&mut masker_svg, render_params);
		mask_type.write_to_defs(&mut render.svg_defs, uuid, masker_svg.svg.to_svg_string(), masker_region(&masker, DAffine2::IDENTITY));
		if mask_type == MaskType::Clip {
			let masker_to_document = render.transform;
			render.record_clip_shapes(&format!("url(#mask-{uuid})"), || clip_base_shapes(&masker, masker_to_document), render_params);
		}

		*clip_mask_state = Some((uuid, mask_type));
	} else if let Some((uuid, mask_type)) = *clip_mask_state {
		if !next_clips {
			*clip_mask_state = None;
		}

		masked_by = Some((mask_type.to_attribute(), format!("url(#mask-{uuid})")));
	}

	let compositing = item.compositing(render_params, item.attribute_cloned_or_default(ATTR_TRANSFORM)).clipped(masked_by.is_some());
	let appearance = || {
		item.attribute::<Appearance>(ATTR_APPEARANCE)
			.and_then(Appearance::declared)
			.or(render_params.inherited_appearance.as_ref())
	};

	// Solid paints take leading adjustments into their colors, which SVG filters can't always express
	let folded = compositing.effects.and_then(|_| {
		let fill_and_stroke = appearance()?.fill_and_stroke();
		let strokes = fill_and_stroke.stroke.as_ref().is_some_and(|stroke| stroke.weight() > 0.);
		compositing.fold_into_solid_paints(fill_and_stroke.fill_paint, fill_and_stroke.stroke_paint, strokes, render_params.for_mask)
	});
	let compositing = match &folded {
		Some(folded) => compositing.with_remaining_effects(&folded.remaining_effects),
		None => compositing,
	};

	// A fill or drawn stroke SVG only approximates, like a gradient of Apollonian circles or a paint with effects needing the GPU, takes the GPU's image of the item
	let item_transform = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let approximates = |paint: &Graphic| svg_only_approximates(paint) || svg_paint_needs_the_gpu(paint, render, item_transform, render_params);
	let svg_approximates_paint = render_params.render_mode != RenderMode::Outline
		&& appearance().is_some_and(|appearance| {
			let FillAndStroke { fill_paint, stroke_paint, stroke, .. } = appearance.fill_and_stroke();
			let strokes = stroke.is_some_and(|stroke| stroke.weight() > 0.);
			fill_paint.is_some_and(approximates) || (strokes && stroke_paint.is_some_and(approximates))
		});
	let compositing = ItemCompositing {
		svg_approximates_paint,
		..compositing
	};

	// The stroke in the space the shape draws it, the item's own for a coverage cascaded from an ancestor (see `render_vector_shape_svg`)
	let drawn_stroke = || {
		let mut stroke = appearance()?.fill_and_stroke().stroke?;
		let own_appearance = item.attribute::<Appearance>(ATTR_APPEARANCE).and_then(Appearance::declared).is_some();
		if !own_appearance || !transform_is_invertible(stroke.transform) {
			stroke.transform = item.attribute_cloned_or_default(ATTR_TRANSFORM);
		}
		Some(stroke)
	};

	let render_shape = |render: &mut SvgRender| {
		let bounds = || {
			let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
			let stroke = drawn_stroke();
			let paths = item.attribute::<List<Path>>(ATTR_PATHS).unwrap_or_else(|| no_paths());

			vector
				.stroke_inclusive_bounding_box_with_transform(paths, item_transform, stroke.as_ref())
				.map_or(RenderBoundingBox::None, RenderBoundingBox::Rectangle)
		};
		let frame = || {
			let stroke = drawn_stroke();
			let paths = item.attribute::<List<Path>>(ATTR_PATHS).unwrap_or_else(|| no_paths());
			let bounds = vector.stroke_inclusive_bounding_box_with_transform(paths, DAffine2::IDENTITY, stroke.as_ref())?;
			Some(frame_of_bounds(bounds, item.attribute_cloned_or_default(ATTR_TRANSFORM)))
		};
		let (deferred, compositing) = start_deferred_markup(render, render_params, &compositing, || compositing.bounds_with_frame(bounds(), frame), true, 0.);
		// The filter's maps are of the effects that remain after those folded into the paints, which it numbers them by, and the folded ones keep alpha
		let filters = compositing.svg_filters(render, render_params, bounds, |keeps| {
			let mut content = effects_content(item, vector.clone(), keeps);
			content.set_attribute(ATTR_EFFECTS, compositing.effects.map(|(effects, _)| effects.clone()).unwrap_or_default());
			Graphic::Vector(Box::new(content))
		});
		let filtered = filters.is_some();
		let blend_mode: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);

		// A filter's wrapping group takes the opacity and blend mode instead
		let (opacity, shape_blend_mode) = match filtered {
			true => (1., BlendMode::default()),
			false => (compositing.opacity_without_effects(), blend_mode),
		};

		render_svg_through_filters(render, filters, compositing.opacity, |render| {
			// The item's own filters read its paints around each pixel, so a pattern paint's images and maps cover past the view as far as they read
			let own_reach = if filtered {
				compositing.effects.map_or(0., |(effects, _)| effects.read_reach(render.transform * compositing.content_transform))
			} else {
				0.
			};
			render.ancestors_reach += own_reach;
			render_vector_shape_svg(item, vector, opacity, shape_blend_mode, folded.as_ref(), render, render_params);
			render.ancestors_reach -= own_reach;
		});

		finish_deferred_markup(render, deferred, render_params, blend_mode, || {
			Graphic::Vector(Box::new(without_opacity_and_blend_mode(item, vector.clone())))
		});
	};

	// Item geometry is baked into the path data instead of a group transform, so mask coordinates line up
	match masked_by {
		Some((attribute, selector)) => render.parent_tag("g", |attributes| attributes.push(attribute, selector), render_shape),
		None => render_shape(render),
	}
}

/// Whether `bounds` placed by `transform` overlaps the scene once widened by `inflation`, measured in the space `inflation_transform` maps from, and by its effects' `reach`, measured in the scene's space.
fn overlaps_scene(scene: &VelloSceneBuilder, bounds: [DVec2; 2], transform: DAffine2, inflation: f64, inflation_transform: DAffine2, reach: f64) -> bool {
	let view = DAffine2::from_cols_array(&scene.view().as_coeffs());
	let (largest_scale, _) = singular_values(view * inflation_transform);
	let (largest_view_scale, _) = singular_values(view);
	let inflation = inflation * largest_scale + reach * largest_view_scale;
	let [min, max] = (view * transform * Quad::from_box(bounds)).bounding_box();

	min.x - inflation < scene.width() as f64 && max.x + inflation > 0. && min.y - inflation < scene.height() as f64 && max.y + inflation > 0.
}

/// Draws one item of vector content into the Vello scene: fill and stroke paints, blend and opacity layering,
/// stroke alignment compositing, and the sibling clipping run carried in `clip_masker` (inert for a lone item).
#[allow(clippy::too_many_arguments)]
fn render_vector_item_to_vello(
	item: ItemRef<'_, Vector>,
	next_clips: bool,
	clip_masker: &mut Option<List<Vector>>,
	scene: &mut VelloSceneBuilder,
	parent_transform: DAffine2,
	render_params: &RenderParams,
	paint_render_params: &RenderParams,
) {
	let Some(element) = item.element() else { return };
	let element_paths = item.attribute::<List<Path>>(ATTR_PATHS).unwrap_or_else(|| no_paths());
	let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let blend_mode_attr: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);
	let multiplied_transform = parent_transform * item_transform;
	let compositing = item.compositing(render_params, multiplied_transform).clipped(clip_masker.is_some());

	// The item's own declared appearance wins over one cascading down from an ancestor
	let own_appearance = item.attribute::<Appearance>(ATTR_APPEARANCE).and_then(Appearance::declared);
	let appearance = own_appearance.or(render_params.inherited_appearance.as_ref());
	let FillAndStroke {
		stroke: stroke_params,
		fill_paint,
		stroke_paint,
		stroke_below: wants_stroke_below,
	} = appearance.map(Appearance::fill_and_stroke).unwrap_or_default();

	let has_real_stroke = stroke_params.as_ref().filter(|stroke| stroke.weight() > 0.);

	// Solid paints take leading adjustments into their colors rather than through an effects group
	let folded = compositing.fold_into_solid_paints(fill_paint, stroke_paint, has_real_stroke.is_some(), render_params.for_mask);
	let (fill_paint, stroke_paint, compositing) = match &folded {
		Some(folded) => (folded.fill.as_ref(), folded.stroke.as_ref(), compositing.with_remaining_effects(&folded.remaining_effects)),
		None => (fill_paint, stroke_paint, compositing),
	};

	// A cascaded coverage records its stroke space in the ancestor's coordinates, so this item authors its own
	let set_stroke_transform = has_real_stroke
		.map(|stroke| if own_appearance.is_some() { stroke.transform } else { item_transform })
		.filter(|transform| transform_is_invertible(*transform));
	let mut applied_stroke_transform = set_stroke_transform.unwrap_or(multiplied_transform);
	let mut element_transform = set_stroke_transform
		.map(|stroke_transform| multiplied_transform * stroke_transform.inverse())
		.unwrap_or(DAffine2::IDENTITY);
	if let Some(alignment_transform) = render_params.alignment_parent_transform {
		applied_stroke_transform = alignment_transform;
		element_transform = if transform_is_invertible(alignment_transform) {
			multiplied_transform * alignment_transform.inverse()
		} else {
			multiplied_transform
		};
	}
	let contours = item.contours();
	let layer_bounds = item.contours_bounding_box().unwrap_or_default();
	let stroke_affine = Affine::new(applied_stroke_transform.to_cols_array());
	let element_affine = Affine::new(element_transform.to_cols_array());

	// If we're using opacity or a blend mode, we need to push a layer
	let blend_mode = match render_params.render_mode {
		RenderMode::Outline => peniko::Mix::Normal,
		_ => blend_mode_attr.to_peniko(),
	};
	let mut layer = false;

	// Whether the renderer will engage the stroke-alignment compositing trick (non-Center align on a fully closed path).
	// Used by both the blend-layer clip rect inflation below (as `max_aabb_inflation`'s `path_is_closed` arg, equivalent here since
	// the function ignores the arg for Center align) and the `SrcIn`/`SrcOut` aligned-stroke branch further down.
	let stroke = stroke_params.as_ref();
	let stroke_fully_transparent = stroke_paint.is_none_or(|paint| paint.is_guaranteed_fully_transparent());
	let can_draw_aligned_stroke =
		!stroke_fully_transparent && stroke.is_some_and(|s| s.has_renderable_stroke() && s.align.is_not_centered()) && contours.iter().all(|p| matches!(p.elements().last(), Some(PathEl::ClosePath)));

	// How far the effects paint past the content, measured from its stroked size in its own space only for effects relative to its extent, since expanding the stroke is costly
	let sized_by_stroke = compositing.effects.is_some_and(|(effects, _)| effects.reach_depends_on_size());
	let sized_bounds = sized_by_stroke
		.then(|| element.stroke_inclusive_bounding_box_with_transform(element_paths, DAffine2::IDENTITY, stroke))
		.flatten()
		.unwrap_or(layer_bounds);
	let effects_reach = compositing.reach_around((multiplied_transform * Quad::from_box(sized_bounds)).bounding_box(), 0.);

	// Vello only culls after expanding strokes and flattening paths, so an item outside the scene is skipped before any of that work
	let stroke_inflation = stroke.map_or(0., |stroke| stroke.max_aabb_inflation(true)).max(get_outline_styles(render_params).0.width);
	if !overlaps_scene(scene, layer_bounds, multiplied_transform, stroke_inflation, element_transform, effects_reach.length()) {
		if next_clips && clip_masker.is_none() {
			*clip_masker = Some(vector_clipping_base(element, item));
		} else if clip_masker.is_some() && !next_clips {
			*clip_masker = None;
		}
		return;
	}

	let Some(placed) = item.placed_contours(applied_stroke_transform) else { return };
	let path = placed.path();

	let opacity = compositing.opacity;
	let needs_blend_layer = !compositing.effects_draw_compositing() && (opacity < 1. || blend_mode_attr != BlendMode::default());

	// Shared by the layers and effects group below, so it is only worth deriving when one of them is pushed
	let layer_geometry = (needs_blend_layer || clip_masker.is_some() || compositing.effects.is_some()).then(|| {
		// `max_aabb_inflation` is in `applied_stroke_transform`-space; `layer_bounds` is path-local and `push_layer` re-applies `multiplied_transform`.
		// Divide by the smaller axial scale to cover the stroke in both axes after Vello's transform. Skip on a degenerate transform.
		let (_, smallest_scale) = singular_values(applied_stroke_transform);
		let stroke_inflation = stroke.map_or(0., |s| s.max_aabb_inflation(can_draw_aligned_stroke));
		let inflate_amount = if smallest_scale > 0. { stroke_inflation / smallest_scale } else { 0. };
		let bounds = Quad::from_box(layer_bounds).inflate(inflate_amount).bounding_box();

		(
			kurbo::Affine::new(multiplied_transform.to_cols_array()),
			kurbo::Rect::new(bounds[0].x, bounds[0].y, bounds[1].x, bounds[1].y),
		)
	});

	// The layers also cover what the effects paint past the content
	let effects_inflation = compositing.reach_around_in_content_space(sized_bounds);
	let layer_rect_with_effects = |layer_rect: kurbo::Rect| layer_rect.inflate(effects_inflation.x, effects_inflation.y);

	if needs_blend_layer && let Some((layer_affine, layer_rect)) = layer_geometry {
		layer = true;
		scene.push_layer(
			peniko::Fill::NonZero,
			peniko::BlendMode::new(blend_mode, peniko::Compose::SrcOver),
			opacity,
			layer_affine,
			&layer_rect_with_effects(layer_rect),
		);
	}

	// Pushed inside the blend layer so the mask cuts this item's own paint rather than the composited result
	let mut clip_layers = false;
	if next_clips && clip_masker.is_none() {
		*clip_masker = Some(vector_clipping_base(element, item));
	} else if let Some(masker) = clip_masker.as_ref() {
		if let Some((layer_affine, layer_rect)) = layer_geometry {
			let layer_rect = layer_rect_with_effects(layer_rect);

			scene.push_layer(peniko::Fill::NonZero, peniko::Mix::Normal, 1., layer_affine, &layer_rect);
			masker.render_to_vello(scene, parent_transform, &render_params.for_clipper());
			scene.push_layer(
				peniko::Fill::NonZero,
				peniko::BlendMode::new(peniko::Mix::Normal, peniko::Compose::SrcIn),
				1.,
				layer_affine,
				&layer_rect,
			);
			clip_layers = true;
		}

		if !next_clips {
			*clip_masker = None;
		}
	}

	let use_layer = can_draw_aligned_stroke;

	// A paint is seen within the shape it fills, or the stroke's outline for the stroke
	let painting_within = |bounds: [DVec2; 2]| RenderParams {
		paint_frame: Some(frame_of_bounds(bounds, multiplied_transform)),
		..paint_render_params.clone()
	};
	let stroke_bounds = || element.stroke_inclusive_bounding_box_with_transform(element_paths, DAffine2::IDENTITY, stroke).unwrap_or(layer_bounds);

	let do_fill_path = |scene: &mut VelloSceneBuilder, path: &kurbo::BezPath, fill_rule: peniko::Fill| {
		let Some(paint) = fill_paint else { return };

		match paint_brush(paint, multiplied_transform, element_transform, render_params.for_mask) {
			// Any other graphic content paints as a texture clipped to the path
			PaintBrush::Clipped => {
				// The paint composites within its own layer, as in its SVG pattern, so its blend modes act on nothing beneath the shape
				scene.push_layer(fill_rule, peniko::Mix::Normal, 1., kurbo::Affine::new(element_transform.to_cols_array()), path);
				paint.render_to_vello(scene, multiplied_transform, &painting_within(layer_bounds));
				scene.pop_layer();
			}
			brush => brush.draw(scene, |scene, brush, brush_transform| scene.fill_path(fill_rule, element_affine, brush, brush_transform, path)),
		}
	};

	let use_face_fill = element.use_face_fill(element_paths);
	let do_fill = |scene: &mut VelloSceneBuilder| {
		if use_face_fill {
			for face_path in item.faces().iter() {
				do_fill_path(scene, &(stroke_affine * face_path), peniko::Fill::NonZero);
			}
		} else {
			do_fill_path(scene, path, peniko::Fill::NonZero);
		}
	};

	let do_stroke = |scene: &mut VelloSceneBuilder, width_scale: f64| {
		let Some(paint) = stroke_paint else { return };
		let Some(stroke) = stroke else { return };

		let mut stroke = to_kurbo_stroke(stroke);
		stroke.width *= width_scale;

		if stroke.width <= 0. {
			return;
		};

		match paint_brush(paint, multiplied_transform, element_transform, render_params.for_mask) {
			PaintBrush::Nothing => {}
			// Any other graphic content paints as a texture clipped to the stroked region
			PaintBrush::Clipped => {
				let stroked = placed.stroke_outline(&stroke, 0.01);

				// The paint composites within its own layer, as for the fill
				scene.push_layer(peniko::Fill::NonZero, peniko::Mix::Normal, 1., element_affine, &*stroked);
				paint.render_to_vello(scene, multiplied_transform, &painting_within(stroke_bounds()));
				scene.pop_layer();
			}
			brush => {
				let outline = placed.stroke_outline(&stroke, scene.stroke_tolerance(element_affine));
				brush.draw(scene, |scene, brush, brush_transform| {
					scene.fill_path(peniko::Fill::NonZero, element_affine, brush, brush_transform, &outline)
				});
			}
		}
	};

	// Render the path
	match render_params.render_mode {
		RenderMode::Outline => {
			let (outline_stroke, outline_color_peniko) = get_outline_styles(render_params);

			let outline = placed.stroke_outline(&outline_stroke, scene.stroke_tolerance(element_affine));
			scene.fill_path(peniko::Fill::NonZero, element_affine, outline_color_peniko, None, &outline);
		}
		_ => {
			// The shape's own bounds as placed, which SVG also fits a paint overlay to
			let effects_bounds = || {
				let bounds = element.stroke_inclusive_bounding_box_with_transform(element_paths, multiplied_transform, stroke_params.as_ref());
				bounds.map_or(RenderBoundingBox::None, RenderBoundingBox::Rectangle)
			};
			// The frame is the shape's bounds in its own space, carried through its transform
			let frame = || {
				let bounds = element.stroke_inclusive_bounding_box_with_transform(element_paths, DAffine2::IDENTITY, stroke_params.as_ref())?;
				Some(frame_of_bounds(bounds, multiplied_transform))
			};
			compositing.draw_with_effects(scene, parent_transform, render_params, effects_bounds, frame, 0., |scene| {
				if use_layer {
					let cloned_element = element.clone();

					// The mask must draw at full alpha so `SrcOut` fully zeroes the path interior.
					// The outer opacity/blend layer (above) handles the user-set opacity.
					let mut mask_item = Item::new_from_element(cloned_element)
						.with_attribute(ATTR_PATHS, element_paths.clone())
						.with_attribute(ATTR_GEOMETRY_CACHE, item.geometry_cache())
						.with_attribute(ATTR_TRANSFORM, item_transform);
					let black_fill = Graphic::ColorList(List::new_from_element(Color::BLACK));
					mask_item.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), black_fill));
					let vector_list = List::new_from_item(mask_item);

					let bounds = contours_bounding_box(&contours, multiplied_transform).unwrap_or(layer_bounds);
					// This branch is gated on `can_draw_aligned_stroke`, which already requires every subpath is closed
					let inflation = stroke.map_or(0., |stroke| stroke.max_aabb_inflation(true));
					let (largest_scale, _) = singular_values(applied_stroke_transform);
					let quad = Quad::from_box(bounds).inflate(inflation * largest_scale);
					let bounds = quad.bounding_box();
					let rect = kurbo::Rect::new(bounds[0].x, bounds[0].y, bounds[1].x, bounds[1].y);

					let compose = if stroke.is_some_and(|x| x.align == StrokeAlign::Outside) {
						peniko::Compose::SrcOut
					} else {
						peniko::Compose::SrcIn
					};

					if wants_stroke_below {
						scene.push_layer(peniko::Fill::NonZero, peniko::Mix::Normal, 1., kurbo::Affine::IDENTITY, &rect);
						vector_list.render_to_vello(scene, parent_transform, &render_params.for_alignment(applied_stroke_transform));
						scene.push_layer(peniko::Fill::NonZero, peniko::BlendMode::new(peniko::Mix::Normal, compose), 1., kurbo::Affine::IDENTITY, &rect);

						do_stroke(scene, 2.);

						scene.pop_layer();
						scene.pop_layer();

						do_fill(scene);
					} else {
						// Fill first (unclipped), then stroke (clipped) above
						do_fill(scene);

						scene.push_layer(peniko::Fill::NonZero, peniko::Mix::Normal, 1., kurbo::Affine::IDENTITY, &rect);
						vector_list.render_to_vello(scene, parent_transform, &render_params.for_alignment(applied_stroke_transform));
						scene.push_layer(peniko::Fill::NonZero, peniko::BlendMode::new(peniko::Mix::Normal, compose), 1., kurbo::Affine::IDENTITY, &rect);

						do_stroke(scene, 2.);

						scene.pop_layer();
						scene.pop_layer();
					}
				} else {
					// Non-aligned strokes or open paths: default order behavior
					enum Op {
						Fill,
						Stroke,
					}

					let order = match wants_stroke_below {
						true => [Op::Stroke, Op::Fill],
						false => [Op::Fill, Op::Stroke], // Default
					};

					for operation in &order {
						match operation {
							Op::Fill => do_fill(scene),
							Op::Stroke => do_stroke(scene, 1.),
						}
					}
				}
			});
		}
	}

	if clip_layers {
		scene.pop_layer();
		scene.pop_layer();
	}

	// If we pushed a layer for opacity or a blend mode, we need to pop it
	if layer {
		scene.pop_layer();
	}
}

/// The full metadata pass over a run of vector items.
/// Aggregates all items' targets per element_id so multi-item lists (e.g. the "Text to Vector Glyphs" node) produce hit areas for every glyph.
/// Targets are baked relative to the first item carrying each element_id, since that is the transform recorded as its `local_transforms` entry.
fn collect_vector_items_metadata<'a>(
	items: impl Iterator<Item = ItemRef<'a, Vector>>,
	metadata: &mut RenderMetadata,
	footprint: Footprint,
	caller_element_id: Option<NodeId>,
	inherited_appearance: Option<&Appearance>,
) {
	let mut reference_transforms: HashMap<NodeId, DAffine2> = HashMap::new();

	let mut accumulated_click_targets: HashMap<NodeId, Vec<Arc<ClickTarget>>> = HashMap::new();
	let mut accumulated_outlines: HashMap<NodeId, Vec<Arc<ClickTarget>>> = HashMap::new();

	for item in items {
		let Some(source) = item.element() else { continue };
		let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
		// The item's own appearance wins over one cascading down from an ancestor
		let appearance = Appearance::cascade(item.attribute::<Appearance>(ATTR_APPEARANCE), inherited_appearance);

		if let Some(element_id) = caller_element_id.or(item.layer()) {
			let reference_transform = *reference_transforms.entry(element_id).or_insert(transform);

			let source_paths = item.attribute::<List<Path>>(ATTR_PATHS).unwrap_or_else(|| no_paths());
			let item_relative_transform = transform_relative_to(reference_transform, transform);

			// Outlines trace the source geometry as drawn (actual letterforms, open paths left open)
			let mut outlines_unwrapped = Vec::new();
			extend_outline_targets_from_vector(&mut outlines_unwrapped, appearance, item, item_relative_transform);
			let outlines: Vec<Arc<ClickTarget>> = outlines_unwrapped.into_iter().map(Arc::new).collect();

			// Use click-target override if the item provides one (e.g. 'Text' node's per-glyph bboxes), otherwise the click targets are the outlines, closed where filled
			let click_targets = match item.attribute::<BezPath>(ATTR_EDITOR_CLICK_TARGET) {
				Some(override_path) => {
					let mut click_targets_unwrapped = Vec::new();
					extend_targets_from_bezpaths(&mut click_targets_unwrapped, appearance, &split_bezpath_contours(override_path), item_relative_transform);
					click_targets_unwrapped.into_iter().map(Arc::new).collect()
				}
				None if is_filled_for_hit_testing(appearance) => {
					let mut click_targets_unwrapped = Vec::new();
					extend_targets_from_vector(&mut click_targets_unwrapped, appearance, item, item_relative_transform, true);
					click_targets_unwrapped.into_iter().map(Arc::new).collect()
				}
				None => outlines.clone(),
			};

			accumulated_click_targets.entry(element_id).or_default().extend(click_targets);
			accumulated_outlines.entry(element_id).or_default().extend(outlines);

			// Source geometry (not the click-target override) so editing tools work on letterforms.
			// Recorded together with `vector_data` from the same (first) item so stroke geometry stays consistent with the paint.
			// Only item 0 is recorded since editing tools can only target a single item currently.
			// If that item has no paint attribute, none is recorded.
			if let std::collections::hash_map::Entry::Vacant(e) = metadata.vector_data.entry(element_id) {
				e.insert(Arc::new(Item::new_from_element(source.clone()).with_attribute(ATTR_PATHS, source_paths.clone())));

				if let Some(appearance) = appearance {
					metadata.appearance_attributes.insert(element_id, Arc::new(appearance.clone()));
				}
			}

			// Surface `editor:text_frame` for the Text tool's drag cage
			if let Some(&frame) = item.attribute::<DAffine2>(ATTR_EDITOR_TEXT_FRAME) {
				metadata.text_frames.entry(element_id).or_insert(frame);
			}
		}

		// If this item carries a snapshot of upstream graphic content (e.g. it was produced by Boolean Operation,
		// Combine Paths, Morph, or any other destructive merge), recurse into that snapshot so the editor can
		// surface the original child layers' click targets.
		let upstream_nested_layers = item.attribute_cloned_or_default::<List<Graphic>>(ATTR_EDITOR_MERGED_LAYERS);
		if !upstream_nested_layers.is_empty() {
			let mut upstream_footprint = footprint;
			upstream_footprint.transform *= transform;
			// Snapshot layers carry their own styling, so the merged result's appearance must not cascade into them
			upstream_nested_layers.collect_metadata(metadata, upstream_footprint, None, None);
		}
	}

	// Overwrite with the full accumulated set (not just item 0's contribution)
	for (element_id, targets) in accumulated_click_targets {
		metadata.click_targets.insert(element_id, targets);
	}
	for (element_id, targets) in accumulated_outlines {
		metadata.outlines.insert(element_id, targets);
	}

	// Recovering element_id from `editor:layer_path` means `Graphic::collect_metadata` skipped this transform metadata.
	// It lands after the snapshot recursion above so each element keeps the pair its targets were baked against.
	if caller_element_id.is_none() {
		for (element_id, reference_transform) in reference_transforms {
			metadata.upstream_footprints.insert(element_id, footprint);
			metadata.local_transforms.insert(element_id, reference_transform);
		}
	}
}

/// Collects one vector item's click target into the caller's list, baked through the item's transform.
fn add_vector_item_click_targets(item: ItemRef<'_, Vector>, click_targets: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let appearance = Appearance::cascade(item.attribute::<Appearance>(ATTR_APPEARANCE), inherited_appearance);

	extend_click_targets_from_vector(click_targets, appearance, item, transform);
}

/// Appends where an item is clicked: its click-target override if it provides one (e.g. 'Text' node's per-glyph bounding boxes), otherwise its geometry, closed where filled.
fn extend_click_targets_from_vector(targets: &mut Vec<ClickTarget>, appearance: Option<&Appearance>, item: ItemRef<'_, Vector>, transform: DAffine2) {
	match item.attribute::<BezPath>(ATTR_EDITOR_CLICK_TARGET) {
		Some(override_path) => extend_targets_from_bezpaths(targets, appearance, &split_bezpath_contours(override_path), transform),
		None => extend_targets_from_vector(targets, appearance, item, transform, true),
	}
}

/// Appends an item's geometry as drawn, or its click-target override if it has no geometry to outline, like text of only spaces.
fn extend_outline_targets_from_vector(targets: &mut Vec<ClickTarget>, appearance: Option<&Appearance>, item: ItemRef<'_, Vector>, transform: DAffine2) {
	let target_count = targets.len();
	extend_targets_from_vector(targets, appearance, item, transform, false);

	if targets.len() == target_count
		&& let Some(override_path) = item.attribute::<BezPath>(ATTR_EDITOR_CLICK_TARGET)
	{
		extend_targets_from_bezpaths(targets, appearance, &split_bezpath_contours(override_path), transform);
	}
}

/// Like [`add_vector_item_click_targets`] but tracing the source geometry as drawn, without `editor:click_target` or closing open paths.
fn add_vector_item_outline_targets(item: ItemRef<'_, Vector>, outlines: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let appearance = Appearance::cascade(item.attribute::<Appearance>(ATTR_APPEARANCE), inherited_appearance);

	extend_outline_targets_from_vector(outlines, appearance, item, transform);
}

impl Render for List<Vector> {
	fn render_svg(&self, render: &mut SvgRender, render_params: &RenderParams) {
		let mut clip_mask_state: Option<(u64, MaskType)> = None;

		render_list_items_svg(self, render, render_params, |index, render| {
			// A clip-flagged item is masked by its nearest preceding unflagged sibling, which a consecutive run shares
			let next_clips = index + 1 < self.len() && self.attribute_cloned_or_default::<bool>(ATTR_CLIPPING_MASK, index + 1);
			render_vector_item_svg(ItemRef::ListItem(self, index), next_clips, &mut clip_mask_state, render, render_params);
		});
	}

	fn render_to_vello(&self, scene: &mut VelloSceneBuilder, parent_transform: DAffine2, render_params: &RenderParams) {
		let mut clip_masker: Option<List<Vector>> = None;

		// A paint subtree supplies its own styling, so an element's appearance must not cascade into it
		let paint_render_params = RenderParams {
			inherited_appearance: None,
			..render_params.clone()
		};

		for index in 0..self.len() {
			let next_clips = index + 1 < self.len() && self.attribute_cloned_or_default::<bool>(ATTR_CLIPPING_MASK, index + 1);
			render_vector_item_to_vello(
				ItemRef::ListItem(self, index),
				next_clips,
				&mut clip_masker,
				scene,
				parent_transform,
				render_params,
				&paint_render_params,
			);
		}
	}

	fn collect_metadata(&self, metadata: &mut RenderMetadata, footprint: Footprint, caller_element_id: Option<NodeId>, inherited_appearance: Option<&Appearance>) {
		collect_vector_items_metadata(
			(0..self.len()).map(|index| ItemRef::ListItem(self, index)),
			metadata,
			footprint,
			caller_element_id,
			inherited_appearance,
		);
	}

	fn add_upstream_click_targets(&self, click_targets: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			add_vector_item_click_targets(ItemRef::ListItem(self, index), click_targets, inherited_appearance);
		}
	}

	fn add_upstream_outline_targets(&self, outlines: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			add_vector_item_outline_targets(ItemRef::ListItem(self, index), outlines, inherited_appearance);
		}
	}

	fn new_ids_from_hash(&mut self, reference: Option<NodeId>) {
		for index in 0..self.len() {
			edit_list_row_geometry(self, index, |vector, paths| vector.vector_new_ids_from_hash(paths, reference.map(|id| id.0).unwrap_or_default()));
		}
	}
}

/// Append one multi-contour target (nonzero fill rule, so holes like the inside of an "O" work correctly)
/// plus one `FreePoint` per disconnected anchor, placed by the transform.
/// The target's path is shared through the item's geometry cache with every copy drawing the same geometry.
fn extend_targets_from_vector(targets: &mut Vec<ClickTarget>, appearance: Option<&Appearance>, item: ItemRef<'_, Vector>, transform: DAffine2, close_filled_contours: bool) {
	// Click targets cover a filled layer's fill so a click anywhere on it hits
	let target_path = item.target_path(close_filled_contours && is_filled_for_hit_testing(appearance));
	push_path_target(targets, appearance, target_path, &item.contours(), transform);

	let Some(geometry) = item.element() else { return };
	for click_target in extend_free_point_targets(geometry, item.paths(), transform) {
		targets.push(click_target);
	}
}

/// The contour half of [`extend_targets_from_vector`] for `editor:click_target` overrides, which have no geometry cache.
fn extend_targets_from_bezpaths(targets: &mut Vec<ClickTarget>, appearance: Option<&Appearance>, bezpaths: &[BezPath], transform: DAffine2) {
	let target_path = TargetPath::from_contours(bezpaths, is_filled_for_hit_testing(appearance)).map(Arc::new);
	push_path_target(targets, appearance, target_path, bezpaths, transform);
}

/// A coverage whose paint is `Graphic::None` exists but paints nothing, so it does not close subpaths for hit testing.
fn is_filled_for_hit_testing(appearance: Option<&Appearance>) -> bool {
	appearance.is_some_and(|appearance| appearance.has_painted_cover(Cover::Fill))
}

/// Appends a target placing `target_path` (combined from `contours`) by `transform`, with the appearance's stroke as its click inflation.
fn push_path_target(targets: &mut Vec<ClickTarget>, appearance: Option<&Appearance>, target_path: Option<Arc<TargetPath>>, contours: &[BezPath], transform: DAffine2) {
	let Some(target_path) = target_path else { return };

	let all_contours_closed = contours
		.iter()
		.filter(|bezpath| !bezpath.elements().is_empty())
		.all(|bezpath| matches!(bezpath.elements().last(), Some(PathEl::ClosePath)));

	// Inside/Outside-aligned strokes reach `weight` from the centerline rather than `weight / 2` per side,
	// so they need double the click inflation. Alignment is only honored by the renderer for fully-closed paths.
	let stroke_width = appearance.and_then(|appearance| appearance.first_coverage_of(Cover::Stroke)).map_or(0., |coverage| {
		let stroke = coverage.stroke_params();
		if stroke.align.is_not_centered() && all_contours_closed {
			stroke.weight * 2.
		} else {
			stroke.weight
		}
	});

	targets.push(ClickTarget::new_with_shared_path(target_path, transform, stroke_width));
}

/// Splits a compound bezpath into its contours, so per-contour closing behaves as with source geometry.
fn split_bezpath_contours(bezpath: &BezPath) -> Vec<BezPath> {
	let mut contours = Vec::new();

	for &element in bezpath.elements() {
		if matches!(element, PathEl::MoveTo(_)) || contours.is_empty() {
			contours.push(BezPath::new());
		}
		if let Some(contour) = contours.last_mut() {
			contour.push(element);
		}
	}

	contours
}

fn extend_free_point_targets<'a>(vector: &'a Vector, geometry_paths: &List<Path>, transform: DAffine2) -> impl Iterator<Item = ClickTarget> + 'a {
	// A pool point that no path references is a free point, since handles and anchors are all referenced
	let mut referenced = vec![false; vector.point_count()];
	for path in geometry_paths.iter_element_values() {
		for point in path.references() {
			if let Some(slot) = referenced.get_mut(point as usize) {
				*slot = true;
			}
		}
	}

	(0..vector.point_count() as u32).filter_map(move |point_index| {
		if referenced[point_index as usize] {
			return None;
		}

		let point_id = vector.point_id_at(point_index).unwrap_or_default();
		let anchor = vector.position(point_index as usize).unwrap_or_default();
		let mut click_target = ClickTarget::new_with_free_point(FreePoint::new(point_id, anchor));
		click_target.apply_transform(transform);
		Some(click_target)
	})
}

/// The most times an image drawn to a canvas is halved, which is when 4096 of its pixels fit on one screen pixel.
const MAX_CANVAS_HALVINGS: u32 = 12;

/// The most pixels an image may have for its adjustments to be carried out on a copy of its texture, past which an effects group carries them out at the render's resolution.
const MAX_ADJUSTED_TEXTURE_PIXELS: u64 = 4096 * 4096;

/// An image the frontend draws to a canvas rather than an SVG embedding it, at a resolution to suit how large it appears.
#[derive(Clone, Debug, PartialEq, CacheHash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CanvasImage {
	pub raster: Image,
	/// How many times the pixels are halved along each axis for display.
	pub halvings: u32,
}

/// Names the canvas for one resolution of an image's pixels, staying the same while the pixels do.
fn canvas_image_id(buffer_id: u64, halvings: u32) -> u64 {
	(buffer_id << 4) | halvings as u64
}

/// Emits one image item as SVG, as a canvas placeholder or an embedded base64 image.
fn render_image_item_svg(item: ItemRef<'_, Image>, render: &mut SvgRender, render_params: &RenderParams) {
	let Some(image) = item.element() else { return };

	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let blend_mode_attr: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);
	let compositing = item.compositing(render_params, transform);
	let render_params = &embedding_images_to_blend(render, render_params, &compositing);

	if image.data.is_empty() {
		return;
	}

	// SVG filters can't carry out every adjustment, so those leading the effects are carried out in the image's pixels
	let source_image = image;
	let mut remaining_effects = Effects::default();
	let (leading_adjustments, compositing) = compositing.split_leading_adjustments(&mut remaining_effects);
	let adjusted_image;
	let image = match leading_adjustments.is_empty() {
		true => image,
		false => {
			adjusted_image = adjusted_raster(image, &leading_adjustments);
			&adjusted_image
		}
	};

	let bounds = || RenderBoundingBox::Rectangle((transform * Quad::from_box([DVec2::ZERO, DVec2::ONE])).bounding_box());
	let (deferred, compositing) = start_deferred_markup(render, render_params, &compositing, bounds, true, 0.);
	// The filter's maps are of the adjusted image with the effects that remain, which the filter numbers them by
	let filters = compositing.svg_filters(render, render_params, bounds, |keeps| {
		let mut content = effects_content(item, image.clone(), keeps);
		content.set_attribute(ATTR_EFFECTS, compositing.effects.map(|(effects, _)| effects.clone()).unwrap_or_default());
		Graphic::Image(Box::new(content))
	});

	// A filter's wrapping group takes the opacity and blend mode instead
	let (opacity, blend_mode) = match filters {
		Some(_) => (1., BlendMode::default()),
		None => (compositing.opacity_without_effects(), blend_mode_attr),
	};

	render_svg_through_filters(render, filters, compositing.opacity, |render| {
		render_image_svg(image, transform, opacity, blend_mode, render, render_params)
	});

	// The GPU carries out the leading adjustments too, on the image as it was
	finish_deferred_markup(render, deferred, render_params, blend_mode_attr, || {
		Graphic::Image(Box::new(without_opacity_and_blend_mode(item, source_image.clone())))
	});
}

/// Emits an image as SVG, either as a placeholder for a canvas or as an embedded PNG.
pub(crate) fn render_image_svg(image: &Image, transform: DAffine2, opacity: f32, blend_mode: BlendMode, render: &mut SvgRender, render_params: &RenderParams) {
	if render_params.to_canvas() {
		// An image drawn smaller than its pixels is sent at a resolution halved enough times to still cover each screen pixel
		let document_to_screen = DAffine2::from_scale(DVec2::splat(render_params.canvas_image_scale));
		let image_to_screen = document_to_screen * render.transform * transform * DAffine2::from_scale(1. / DVec2::new(image.width as f64, image.height as f64));
		let (largest_scale, _) = singular_values(image_to_screen);
		let halvings = if largest_scale > 0. {
			(1. / largest_scale).log2().floor().clamp(0., MAX_CANVAS_HALVINGS as f64) as u32
		} else {
			0
		};

		let id = canvas_image_id(image.buffer_id(), halvings);
		render.image_data.entry(id).or_insert_with(|| CanvasImage { raster: image.clone(), halvings });

		render.parent_tag(
			"foreignObject",
			|attributes| {
				let size = DVec2::new(image.width as f64, image.height as f64);

				let matrix = transform * DAffine2::from_scale(1. / size);
				let matrix = format_transform_matrix(matrix);
				if !matrix.is_empty() {
					attributes.push(ATTR_TRANSFORM, matrix);
				}

				attributes.push("width", size.x.to_string());
				attributes.push("height", size.y.to_string());

				if opacity < 1. {
					attributes.push("opacity", opacity.to_string());
				}

				if blend_mode != BlendMode::default() {
					attributes.push("style", blend_mode.render());
				}
			},
			|render| {
				render.leaf_tag(
					"img", // Must be a self-closing (void element) tag, so we can't use `div` or `span`, for example
					|attributes| {
						// Prefixed to stay apart from the numbered thumbnail and viewport canvases on `window.imageCanvases`
						attributes.push("data-canvas-placeholder", format!("image-{id}"));
					},
				)
			},
		);
	} else {
		render.leaf_tag("image", |attributes| {
			attributes.push("width", "1");
			attributes.push("height", "1");
			attributes.push("preserveAspectRatio", "none");
			attributes.push("href", image.png_data_url().to_string());
			let matrix = format_transform_matrix(transform);
			if !matrix.is_empty() {
				attributes.push(ATTR_TRANSFORM, matrix);
			}

			if opacity < 1. {
				attributes.push("opacity", opacity.to_string());
			}
			if blend_mode != BlendMode::default() {
				attributes.push("style", blend_mode.render());
			}
		});
	}
}

/// The adjustments at the start of the image's effects that its render carries out on its own pixels, ahead of the rest.
pub fn leading_raster_adjustments(item: &Item<Image>) -> Vec<Adjustment> {
	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	ItemRef::Item(item).compositing(&RenderParams::default(), transform).leading_adjustments()
}

/// Draws one image item into the Vello scene.
fn render_image_item_to_vello(item: ItemRef<'_, Image>, scene: &mut VelloSceneBuilder, transform: DAffine2, render_params: &RenderParams) {
	let Some(image) = item.element() else { return };
	if image.data.is_empty() {
		return;
	}

	let blend_mode_attr: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);
	let transform_attribute: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let compositing = item.compositing(render_params, transform * transform_attribute);
	let blend_mode = blend_mode_attr.to_peniko();

	// Leading adjustments are carried out on the image's texture as it's drawn, rather than on a render of it in an effects group
	let mut remaining_effects = Effects::default();
	let (leading_adjustments, split_compositing) = compositing.split_leading_adjustments(&mut remaining_effects);
	let changes_alpha = leading_adjustments.iter().any(|adjustment| !raster_kernels::adjustments::preserves_alpha(adjustment));
	let fits_texture_copy = image.width as u64 * image.height as u64 <= MAX_ADJUSTED_TEXTURE_PIXELS;
	let adjusted_image;
	let (image, adjustments, compositing) = if leading_adjustments.is_empty() || !(changes_alpha || fits_texture_copy) {
		(image, Vec::new(), compositing)
	} else if changes_alpha {
		// GPU passes, an effects group's included, leave fully transparent pixels empty, so adjustments changing alpha are carried out on the CPU like in SVG at any size
		adjusted_image = adjusted_raster(image, &leading_adjustments);
		(&adjusted_image, Vec::new(), split_compositing)
	} else {
		(image, leading_adjustments, split_compositing)
	};

	let opacity = compositing.opacity;
	let mut layer = false;

	let whole_bounds = || match item {
		ItemRef::ListItem(list, _) => list.bounding_box(transform, false),
		ItemRef::Item(item) => item.bounding_box(transform, false),
	};
	if !compositing.effects_draw_compositing()
		&& (opacity < 1. || (render_params.render_mode != RenderMode::Outline && blend_mode_attr != BlendMode::default()))
		&& let RenderBoundingBox::Rectangle(bounds) = whole_bounds()
	{
		let blending = peniko::BlendMode::new(blend_mode, peniko::Compose::SrcOver);
		let rect = inflate_bounds(bounds, compositing.reach_around(bounds, 0.));
		scene.push_layer(peniko::Fill::NonZero, blending, opacity, kurbo::Affine::IDENTITY, &rect);
		layer = true;
	}

	if let RenderMode::Outline = render_params.render_mode {
		let outline_transform: DAffine2 = transform * transform_attribute;
		draw_raster_outline(scene, &outline_transform, render_params);

		if layer {
			scene.pop_layer();
		}

		return;
	}

	let image_transform = transform * transform_attribute * DAffine2::from_scale(1. / DVec2::new(image.width as f64, image.height as f64));
	let sampler = peniko::ImageSampler::new().with_extend(peniko::Extend::Pad);

	let item_bounds = || RenderBoundingBox::Rectangle((transform * transform_attribute * Quad::from_box([DVec2::ZERO, DVec2::ONE])).bounding_box());
	let frame = || Some(transform * transform_attribute);
	compositing.draw_with_effects(scene, transform, render_params, item_bounds, frame, 0., |scene| {
		scene.draw_raster(image.clone(), adjustments.clone(), sampler, kurbo::Affine::new(image_transform.to_cols_array()))
	});

	if layer {
		scene.pop_layer();
	}
}

/// Emits one item of generator content as SVG, as a placeholder for the GPU's image of the part in view, through its effects as for other endless content.
fn render_generator_item_svg(item: ItemRef<'_, Generator>, render: &mut SvgRender, render_params: &RenderParams) {
	let Some(&generator) = item.element() else { return };
	if generator == Generator::Channels {
		return channels_content(item).render_svg(render, render_params);
	}

	// Outline mode shows only geometry, and a generator filling the plane has none
	if render_params.render_mode == RenderMode::Outline {
		return;
	}

	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let blend_mode_attr: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);
	let compositing = item.compositing(render_params, transform);

	// The image covers the area in view, grown by how far its own filters and those of the groups around it read around each pixel, so they find no edges in view
	let reach = compositing.effects.map_or(0., |(effects, _)| effects.read_reach(render.transform * transform)) + render.ancestors_reach;
	let Some(area) = area_in_view(transform, reach, render, render_params) else { return };
	let bounds = (transform * Quad::from_box(area)).bounding_box();

	let (deferred, compositing) = start_deferred_markup(render, render_params, &compositing, || RenderBoundingBox::Rectangle(bounds), false, 0.);
	let filters = compositing.svg_filters_within(render, render_params, bounds, false, |keeps| {
		let mut content = effects_content(item, generator, keeps);
		content.set_attribute(ATTR_EFFECTS, compositing.effects.map(|(effects, _)| effects.clone()).unwrap_or_default());
		Graphic::Generator(content)
	});

	// A filter's wrapping group takes the opacity and blend mode instead
	let (opacity, blend_mode) = match filters {
		Some(_) => (1., BlendMode::default()),
		None => (compositing.opacity_without_effects(), blend_mode_attr),
	};
	render_svg_through_filters(render, filters, compositing.opacity, |render| {
		// The pattern alone, since the markup around the markers carries out the rest
		let bare = || Graphic::Generator(bare_content(item, generator));
		render_gpu_placeholder_svg(bare, bounds, reach, (opacity, blend_mode), render, render_params)
	});

	finish_deferred_markup(render, deferred, render_params, blend_mode_attr, || Graphic::Generator(without_opacity_and_blend_mode(item, generator)));
}

/// Emits one item of GPU raster content as SVG, as a placeholder for the GPU's image of it, through its effects as for an image.
fn render_raster_gpu_item_svg(item: ItemRef<'_, Brushwork>, render: &mut SvgRender, render_params: &RenderParams) {
	let Some(raster) = item.element() else { return };
	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let blend_mode_attr: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);
	let compositing = item.compositing(render_params, transform);
	let render_params = &embedding_images_to_blend(render, render_params, &compositing);

	let reach = compositing.effects.map_or(0., |(effects, _)| effects.read_reach(render.transform * transform)) + render.ancestors_reach;
	let bounds = (transform * Quad::from_box([DVec2::ZERO, DVec2::ONE])).bounding_box();
	let (deferred, compositing) = start_deferred_markup(render, render_params, &compositing, || RenderBoundingBox::Rectangle(bounds), true, 0.);
	let filters = compositing.svg_filters(
		render,
		render_params,
		|| RenderBoundingBox::Rectangle(bounds),
		|keeps| {
			let mut content = effects_content(item, raster.clone(), keeps);
			content.set_attribute(ATTR_EFFECTS, compositing.effects.map(|(effects, _)| effects.clone()).unwrap_or_default());
			Graphic::Brushwork(content)
		},
	);

	// A filter's wrapping group takes the opacity and blend mode instead
	let (opacity, blend_mode) = match filters {
		Some(_) => (1., BlendMode::default()),
		None => (compositing.opacity_without_effects(), blend_mode_attr),
	};
	render_svg_through_filters(render, filters, compositing.opacity, |render| {
		let bare = || Graphic::Brushwork(bare_content(item, raster.clone()));
		render_gpu_placeholder_svg(bare, bounds, reach, (opacity, blend_mode), render, render_params)
	});

	finish_deferred_markup(render, deferred, render_params, blend_mode_attr, || {
		Graphic::Brushwork(without_opacity_and_blend_mode(item, raster.clone()))
	});
}

/// The item's element without the effects, fill, opacity, and blend mode that markup around it carries out.
fn bare_content<T>(item: ItemRef<'_, T>, element: T) -> Item<T> {
	let mut content = without_opacity_and_blend_mode(item, element);
	content.remove_attribute::<Effects>(ATTR_EFFECTS);
	content.remove_attribute::<f64>(ATTR_OPACITY_FILL);
	content
}

/// Emits markers that `svg_readback.rs` replaces with the GPU's image of the `content` across `bounds` in the current user space and `margin` document pixels past the view, drawn in the `opacity` and `blend_mode`.
/// Deferred content's image already holds the content, and a paint holding it is drawn whole as the GPU's image.
fn render_gpu_placeholder_svg(content: impl FnOnce() -> Graphic, bounds: [DVec2; 2], margin: f64, (opacity, blend_mode): (f32, BlendMode), render: &mut SvgRender, render_params: &RenderParams) {
	if render.drawing_deferred_markup || render_params.inside_pattern {
		return render.leave_out_for_gpu(render_params);
	}

	let id = generate_uuid();
	render.deferred_images.push(DeferredImage {
		id,
		content: DeferredContent::Item(content()),
		render_params: render_params.clone(),
		user_to_document: render.transform,
		bounds,
		margin,
		opacity,
		blend_mode,
		mask: None,
	});

	let (opening, closing) = deferred_image::image_markers(id);
	render.leaf_node(opening);
	render.leaf_node(closing);
}

/// The part of an item's own space in view, which `transform` places, grown past the view by `reach` in document pixels.
fn area_in_view(transform: DAffine2, reach: f64, render: &SvgRender, render_params: &RenderParams) -> Option<[DVec2; 2]> {
	let Some(footprint) = render_params.view else {
		render_params.view_wanted.store(true, std::sync::atomic::Ordering::Relaxed);
		return None;
	};
	let document_to_view = footprint.transform;
	let local_to_view = document_to_view * render.transform * transform;
	if local_to_view.matrix2.determinant() == 0. || !local_to_view.is_finite() || footprint.resolution.min_element() <= 1 {
		return None;
	}

	let reach = reach * document_to_view.matrix2.determinant().abs().sqrt();
	let view = Quad::from_box([DVec2::splat(-reach), footprint.resolution.as_dvec2() + reach]);
	Some((local_to_view.inverse() * view).bounding_box())
}

/// The graphic a channels generator item's channels combine into, standing in its place with its transform, opacity, blend mode, and effects.
fn channels_content(item: ItemRef<'_, Generator>) -> List<Graphic> {
	let combined = ChannelsSettings::decode(&|key| item.attribute_any(key)).combined();
	List::new_from_item(Item::from_parts(Graphic::Graphic(Box::new(combined)), item.clone_item_attributes()))
}

/// Draws one item of generator content into the Vello scene, which renders its pattern for each render at the resolution it needs.
fn render_generator_item_to_vello(item: ItemRef<'_, Generator>, scene: &mut VelloSceneBuilder, transform: DAffine2, render_params: &RenderParams) {
	let Some(&generator) = item.element() else { return };
	if generator == Generator::Channels {
		return channels_content(item).render_to_vello(scene, transform, render_params);
	}

	// Outline mode shows only geometry, and a generator filling the plane has none
	if let RenderMode::Outline = render_params.render_mode {
		return;
	}
	let Some(pattern) = GeneratorPattern::decode(generator, &|key| item.attribute_any(key)) else {
		return;
	};

	let blend_mode_attr: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);
	let local_to_scene = transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM);
	let compositing = item.compositing(render_params, local_to_scene);
	let bounds = generator.bounding_box(local_to_scene, false);
	if bounds == RenderBoundingBox::None {
		return;
	}

	// Opacity and blend modes composite through a layer covering the whole render
	let mut layer = false;
	if !compositing.effects_draw_compositing() && (compositing.opacity < 1. || blend_mode_attr != BlendMode::default()) {
		let blending = peniko::BlendMode::new(blend_mode_attr.to_peniko(), peniko::Compose::SrcOver);
		scene.push_viewport_layer(blending, compositing.opacity);
		layer = true;
	}

	compositing.draw_with_effects(
		scene,
		transform,
		render_params,
		|| bounds,
		|| None,
		0.,
		|scene| scene.draw_generator(&pattern, kurbo::Affine::new(local_to_scene.to_cols_array())),
	);

	if layer {
		scene.pop_layer();
	}
}

impl Render for List<Generator> {
	fn render_svg(&self, render: &mut SvgRender, render_params: &RenderParams) {
		render_list_items_svg(self, render, render_params, |index, render| {
			render_generator_item_svg(ItemRef::ListItem(self, index), render, render_params)
		});
	}

	fn render_to_vello(&self, scene: &mut VelloSceneBuilder, transform: DAffine2, render_params: &RenderParams) {
		for index in 0..self.len() {
			render_generator_item_to_vello(ItemRef::ListItem(self, index), scene, transform, render_params);
		}
	}
}

/// The metadata a raster contributes under an `element_id`: a unit-square click target,
/// plus the first item's transform and any merged-layers snapshot when a first item exists.
fn collect_raster_metadata<T>(first_row: Option<ItemRef<'_, T>>, metadata: &mut RenderMetadata, footprint: Footprint, element_id: Option<NodeId>) {
	let Some(element_id) = element_id else { return };
	metadata
		.click_targets
		.insert(element_id, vec![ClickTarget::new_with_path(rectangle_path(DVec2::ZERO, DVec2::ONE), 0.).into()]);
	metadata.upstream_footprints.insert(element_id, footprint);
	// TODO: Find a way to handle more than one item of the `List<Raster<...>>`
	if let Some(item) = first_row {
		let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
		metadata.local_transforms.insert(element_id, transform);

		// If this raster carries a snapshot of upstream graphic content (e.g. it was produced by Rasterize,
		// which destructively merges its inputs into pixels), recurse into that snapshot so the editor can
		// surface the original child layers' click targets (the same mechanism Boolean Operation uses).
		// The snapshot was captured before Rasterize shifted its input transforms to align with the rasterization
		// area, so the children are already in the coordinate space matching `footprint` here, meaning we must NOT
		// multiply in `transform` (which is the rasterization area, not a layer-stack transform).
		let upstream_nested_layers = item.attribute_cloned_or_default::<List<Graphic>>(ATTR_EDITOR_MERGED_LAYERS);
		if !upstream_nested_layers.is_empty() {
			upstream_nested_layers.collect_metadata(metadata, footprint, None, None);
		}
	}
}

/// Adds the unit-square click target every raster item presents, placed by the item's transform.
fn add_unit_square_click_target(transform: DAffine2, click_targets: &mut Vec<ClickTarget>) {
	// The unit square is the raster's own space, so its placement only exists in the item transform
	let mut path = rectangle_path(DVec2::ZERO, DVec2::ONE);
	path.apply_affine(Affine::new(transform.to_cols_array()));

	click_targets.push(ClickTarget::new_with_path(path, 0.));
}

impl Render for List<Image> {
	fn render_svg(&self, render: &mut SvgRender, render_params: &RenderParams) {
		render_list_items_svg(self, render, render_params, |index, render| {
			render_image_item_svg(ItemRef::ListItem(self, index), render, render_params)
		});
	}

	fn render_to_vello(&self, scene: &mut VelloSceneBuilder, transform: DAffine2, render_params: &RenderParams) {
		for index in 0..self.len() {
			render_image_item_to_vello(ItemRef::ListItem(self, index), scene, transform, render_params);
		}
	}

	fn collect_metadata(&self, metadata: &mut RenderMetadata, footprint: Footprint, element_id: Option<NodeId>, _inherited_appearance: Option<&Appearance>) {
		collect_raster_metadata((!self.is_empty()).then_some(ItemRef::ListItem(self, 0)), metadata, footprint, element_id);
	}

	fn add_upstream_click_targets(&self, click_targets: &mut Vec<ClickTarget>, _inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			add_unit_square_click_target(self.attribute_cloned_or_default(ATTR_TRANSFORM, index), click_targets);
		}
	}
}

impl Render for List<Brushwork> {
	fn render_svg(&self, render: &mut SvgRender, render_params: &RenderParams) {
		render_list_items_svg(self, render, render_params, |index, render| {
			render_raster_gpu_item_svg(ItemRef::ListItem(self, index), render, render_params)
		});
	}

	fn render_to_vello(&self, scene: &mut VelloSceneBuilder, transform: DAffine2, render_params: &RenderParams) {
		for index in 0..self.len() {
			render_raster_gpu_item_to_vello(ItemRef::ListItem(self, index), scene, transform, render_params);
		}
	}

	fn collect_metadata(&self, metadata: &mut RenderMetadata, footprint: Footprint, element_id: Option<NodeId>, _inherited_appearance: Option<&Appearance>) {
		collect_raster_metadata((!self.is_empty()).then_some(ItemRef::ListItem(self, 0)), metadata, footprint, element_id);
	}

	fn add_upstream_click_targets(&self, click_targets: &mut Vec<ClickTarget>, _inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			add_unit_square_click_target(self.attribute_cloned_or_default(ATTR_TRANSFORM, index), click_targets);
		}
	}
}

/// Draws one item of GPU raster content into the Vello scene.
fn render_raster_gpu_item_to_vello(item: ItemRef<'_, Brushwork>, scene: &mut VelloSceneBuilder, transform: DAffine2, render_params: &RenderParams) {
	let Some(raster) = item.element() else { return };
	let blend_mode_attr: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);
	let transform_attribute: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let compositing = item.compositing(render_params, transform * transform_attribute);
	let clip_attr: bool = item.attribute_cloned_or_default(ATTR_CLIPPING_MASK);
	let blend_mode = match render_params.render_mode {
		RenderMode::Outline => peniko::Mix::Normal,
		_ => blend_mode_attr.to_peniko(),
	};

	let mut layer = false;

	let whole_bounds = || match item {
		ItemRef::ListItem(list, _) => list.bounding_box(transform, true),
		ItemRef::Item(item) => item.bounding_box(transform, true),
	};
	// The effects group blends by the item's opacity and blend mode itself, if it takes them
	let (blend_mode, opacity) = match compositing.effects_draw_compositing() {
		true => (peniko::Mix::Normal, 1.),
		false => (blend_mode, compositing.opacity),
	};
	let any_nondefault = blend_mode != peniko::Mix::Normal || opacity < 1. || (clip_attr && !compositing.effects_draw_compositing());
	if (render_params.render_mode != RenderMode::Outline && any_nondefault)
		&& let RenderBoundingBox::Rectangle(bounds) = whole_bounds()
	{
		let blending = peniko::BlendMode::new(blend_mode, peniko::Compose::SrcOver);
		let rect = inflate_bounds(bounds, compositing.reach_around(bounds, 0.));
		scene.push_layer(peniko::Fill::NonZero, blending, opacity, kurbo::Affine::IDENTITY, &rect);
		layer = true;
	}

	if let RenderMode::Outline = render_params.render_mode {
		let outline_transform = transform * transform_attribute;
		draw_raster_outline(scene, &outline_transform, render_params);

		if layer {
			scene.pop_layer();
		}

		return;
	}

	let width = raster.data().width();
	let height = raster.data().height();

	let sampler = peniko::ImageSampler::new().with_extend(peniko::Extend::Pad);
	let image_transform = transform * transform_attribute * DAffine2::from_scale(1. / DVec2::new(width as f64, height as f64));

	let item_bounds = || RenderBoundingBox::Rectangle((transform * transform_attribute * Quad::from_box([DVec2::ZERO, DVec2::ONE])).bounding_box());
	let frame = || Some(transform * transform_attribute);
	compositing.draw_with_effects(scene, transform, render_params, item_bounds, frame, 0., |scene| {
		scene.draw_texture(raster.texture.clone(), sampler, kurbo::Affine::new(image_transform.to_cols_array()))
	});

	if layer {
		scene.pop_layer()
	}
}

impl Render for List<brush_types::Stroke> {
	fn render_svg(&self, _render: &mut SvgRender, _render_params: &RenderParams) {}

	fn render_to_vello(&self, _scene: &mut VelloSceneBuilder, _transform: DAffine2, _render_params: &RenderParams) {}
}

// Since colors and gradients are technically infinitely big, we have to implement
// workarounds for rendering them correctly in a way which still allows us
// to cache the intermediate render data (SVG string/Vello scene).
// For SVG, this is is achived by creating a truly giant rectangle.
// For Vello, the scene records a viewport fill that covers whatever area each render draws.
impl Render for List<Color> {
	fn render_svg(&self, render: &mut SvgRender, render_params: &RenderParams) {
		render_list_items_svg(self, render, render_params, |index, render| {
			render_color_item_svg(ItemRef::ListItem(self, index), render, render_params)
		});
	}

	fn render_to_vello(&self, scene: &mut VelloSceneBuilder, parent_transform: DAffine2, render_params: &RenderParams) {
		for index in 0..self.len() {
			render_color_item_to_vello(ItemRef::ListItem(self, index), scene, parent_transform, render_params);
		}
	}
}

/// Emits one item of color content as SVG, painting a stand-in for an infinite background.
fn render_color_item_svg(item: ItemRef<'_, Color>, render: &mut SvgRender, render_params: &RenderParams) {
	let Some(&color) = item.element() else { return };
	let compositing = item.compositing(render_params, item.attribute_cloned_or_default(ATTR_TRANSFORM));

	// Leading masks that give the color edges let its effects be carried out within them like any other content's, and filters, warps, or Blend Ifs spanning runs carry them out over the area in view
	let extent = compositing
		.effects
		.and_then(|(effects, _)| masks::masked_extent(effects, compositing.placement).or_else(|| filtered_endless_area(effects, &compositing, render, render_params)));
	if let Some(extent) = extent {
		let blend_mode: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);
		let bounds = || RenderBoundingBox::Rectangle(extent);
		let (deferred, compositing) = start_deferred_markup(render, render_params, &compositing, bounds, false, 0.);
		let filters = compositing.svg_filters_within(render, render_params, extent, false, |keeps| Graphic::Color(effects_content(item, color, keeps)));

		// Without filters, as in an effect space that collapses, the color takes its opacity and blend mode as if its masks left it without edges
		let filtered = filters.is_some();
		render_svg_through_filters(render, filters, compositing.opacity, |render| match filtered {
			true => emit_endless_color(render, color, 1., BlendMode::Normal),
			false => render_edgeless_color_svg(item, render, &compositing, color, render_params),
		});
		finish_deferred_markup(render, deferred, render_params, blend_mode, || Graphic::Color(without_opacity_and_blend_mode(item, color)));
		return;
	}

	render_edgeless_color_svg(item, render, &compositing, color, render_params);
}

/// Whether endless content carries out its `effects` over the area in view rather than on its paint: for those reading the pixels around each one (like filters, warps, blurs, and Pixelate),
/// which change a ramp and some even a flat color, and for Blend Ifs spanning effect runs, which the paint's layers can't carry from one run to the next.
fn carried_out_in_view(effects: &Effects) -> bool {
	effects.operations().any(|operation| operation.reads_pixels_around() && !operation.changes_nothing()) || blend_ifs_span_runs(effects)
}

/// Whether any of the effects is a warp that changes something, which it does within its frame even to endless content.
fn warps_change_endless_content(effects: &Effects) -> bool {
	effects.operations().any(|operation| operation.is_warp() && !operation.changes_nothing())
}

/// The area in view in the current user space, grown past it by how far the `effects` and the groups around them read, for endless content carrying them out there (see [`carried_out_in_view`]).
fn filtered_endless_area(effects: &Effects, compositing: &ItemCompositing, render: &SvgRender, render_params: &RenderParams) -> Option<[DVec2; 2]> {
	if !carried_out_in_view(effects) {
		return None;
	}
	let own_reach = effects
		.reach_along_axes_by(render.transform * compositing.content_transform, EffectOperation::working_reach)
		.max_element();
	area_in_view(DAffine2::IDENTITY, render.ancestors_reach + own_reach, render, render_params)
}

/// Emits a color filling everything, which its masks may confine, with its compositing carried out on the color and its masks rather than by filters.
fn render_edgeless_color_svg(item: ItemRef<'_, Color>, render: &mut SvgRender, compositing: &ItemCompositing, color: Color, render_params: &RenderParams) {
	// Random field filters (like Speckle) change it within the area in view, through filters taking the adjustments before them on the color itself
	let field_filters = endless_field_filters(compositing, render, render_params, |effects, keeps, adjustments| {
		let mut content = effects_content(item, adjusted_color(color, adjustments), keeps);
		content.set_attribute(ATTR_EFFECTS, effects);
		Graphic::ColorList(List::new_from_item(content))
	});
	if let Some((filters, adjustments)) = field_filters {
		let color = adjusted_color(color, &adjustments);
		return render_svg_through_filters(render, Some(filters), compositing.opacity, |render| emit_endless_color(render, color, 1., BlendMode::Normal));
	}

	// SVG filters change nothing else visible about an endless color, so its adjustments are carried out on the color itself
	let paint = compositing.endless_color_paint(color);
	let shown = paint.shown_color(color, paint.fill);
	let full_alpha = adjusted_color(color, &paint.adjustments).a();

	// The masks among its effects wrap it in a group, which takes its blend mode so it blends with what lies beneath the group
	let mask = (compositing.effects).and_then(|(effects, _)| masks::write_endless_content_mask(render, effects, compositing.placement, render_params));
	let content_blend_mode = if mask.is_some() { BlendMode::Normal } else { paint.blend_mode };
	render_svg_within_mask(render, mask, paint.blend_mode, |render| {
		emit_endless_color(render, shown, paint.opacity, content_blend_mode);
		for &(overlay, blend_mode) in &paint.overlays {
			emit_endless_color(render, overlay.with_alpha(overlay.a() * full_alpha), paint.opacity, blend_mode);
		}
	});
}

/// Emits a stand-in for an infinite background, filled with `color` in a layer of `opacity` and `blend_mode`.
fn emit_endless_color(render: &mut SvgRender, color: Color, opacity: f32, blend_mode: BlendMode) {
	render.leaf_tag("polyline", |attributes| {
		emit_endless_shape(attributes);

		attributes.push("fill", format!("#{}", SRGBA8::from(color).to_rgb_hex()));
		if color.a() < 1. {
			attributes.push("fill-opacity", ((color.a() * 1000.).round() / 1000.).to_string());
		}
		if opacity < 1. {
			attributes.push("opacity", opacity.to_string());
		}
		if blend_mode != BlendMode::default() {
			attributes.push("style", blend_mode.render());
		}
	});
}

/// How far a stand-in for endless content, like a color or gradient filling everything, extends each way.
/// Chrome's SVG renderer keeps internal coordinates in f32 and loses precision past about 2^24, causing tile-boundary artifacts that pop in and out during panning, so this stays under that while far larger than any practical document extent.
pub(crate) const ENDLESS_EXTENT: f64 = 1e7;

/// Pushes the geometry of a stand-in for an infinite background.
fn emit_endless_shape(attributes: &mut SvgRenderAttrs) {
	let extent = ENDLESS_EXTENT;
	attributes.push("points", format!("{extent},{extent} -{extent},{extent} -{extent},-{extent} {extent},-{extent}"));
}

/// For endless content (a color or gradient filling everything) with random field filters (like Speckle), the adjustments before the first of them, which its paint takes instead,
/// and the effects from there that change it: the random field filters with the adjustments, blurs, masks, and Blend Ifs' content ranges after them. Its other effects have no edges to cast from. `None` without a random field filter.
fn endless_field_effects(compositing: &ItemCompositing) -> Option<(Vec<Adjustment>, Effects)> {
	let (effects, fill) = compositing.effects?;
	let mut shown_effects = effects.keeping(|operation| match operation {
		EffectOperation::BlendIf(ranges) => !ranges.content.show_everything(),
		operation => {
			let changes_endless_content = matches!(operation, EffectOperation::Adjustment(_) | EffectOperation::Blur { .. } | EffectOperation::Mask { .. });
			!operation.changes_nothing() && (changes_endless_content || is_random_field_filter(operation))
		}
	});

	// Content without bounds reads nothing beneath it, so a Blend If acts by its content's ranges alone
	for index in 0..shown_effects.len() {
		if let Some(effect) = shown_effects.0.element_mut(index)
			&& let EffectOperation::BlendIf(ranges) = effect.operation()
		{
			let underlying = Default::default();
			*effect = graphic_types::Effect::new(&EffectOperation::BlendIf(Box::new(BlendIfRanges { underlying, ..*ranges })));
		}
	}
	let shown: Vec<EffectOperation> = shown_effects.operations().collect();
	if !shown.iter().any(is_random_field_filter) {
		return None;
	}

	// The paint takes the leading adjustments as `ItemCompositing::leading_adjustments` does, where a fill limits them to those commuting with it
	let layers = EffectLayers::plan(&shown_effects, compositing.blend_mode, fill, compositing.layered);
	let leading = (shown.iter().enumerate())
		.take_while(|(index, operation)| match operation {
			EffectOperation::Adjustment(Adjustment::ColorOverlay { .. }) => {
				let with_content = *index < layers.flattened || layers.layer_of(EffectCapture { index: *index, plane: 0 }) == layers.content_layer();
				fill == 1. && with_content && paint_overlay_folds(&shown, *index)
			}
			EffectOperation::Adjustment(adjustment) => fill == 1. || raster_kernels::adjustments::preserves_alpha(adjustment),
			_ => false,
		})
		.count();

	let adjustments = shown[..leading]
		.iter()
		.filter_map(|operation| match operation {
			EffectOperation::Adjustment(adjustment) => Some(adjustment.clone()),
			_ => None,
		})
		.collect();
	Some((adjustments, shown_effects.after(leading)))
}

/// For endless content, the SVG filters carrying out the effects [`endless_field_effects`] finds within the area in view, with the adjustments its paint takes instead.
/// `content` gives the item for the GPU to render the maps from, with the effects the filters number them by and the adjustments before them carried out on it.
fn endless_field_filters(
	compositing: &ItemCompositing,
	render: &mut SvgRender,
	render_params: &RenderParams,
	content: impl FnOnce(Effects, bool, &[Adjustment]) -> Graphic,
) -> Option<(SvgEffects, Vec<Adjustment>)> {
	let (adjustments, remaining) = endless_field_effects(compositing)?;

	// Only content with these filters depends on the view, so the area is asked for once they're found
	let reach = compositing.effects.map_or(0., |(effects, _)| effects.read_reach(render.transform * compositing.content_transform)) + render.ancestors_reach;
	let area = area_in_view(DAffine2::IDENTITY, reach, render, render_params)?;

	let filters = compositing
		.with_remaining_effects(&remaining)
		.svg_filters_within(render, render_params, area, false, |keeps| content(remaining.clone(), keeps, &adjustments))?;
	Some((filters, adjustments))
}

/// Draws an endless item's layer, whose content `draw` fills the viewport with, in `opacity` and `blend_mode`.
fn draw_endless_layer(scene: &mut VelloSceneBuilder, opacity: f32, blend_mode: BlendMode, draw: impl FnOnce(&mut VelloSceneBuilder)) {
	let layer = opacity < 1. || blend_mode != BlendMode::default();
	if layer {
		scene.push_viewport_layer(peniko::BlendMode::new(blend_mode.to_peniko(), peniko::Compose::SrcOver), opacity);
	}
	draw(scene);
	if layer {
		scene.pop_layer();
	}
}

/// The masks among an endless item's effects, if it has any, which wrap its paint as SVG's mask group does, with its other effects left undone.
fn endless_masks(compositing: &ItemCompositing) -> Option<Effects> {
	let (effects, _) = compositing.effects?;
	let mask_rows = (effects.operations().enumerate()).filter(|(_, operation)| matches!(operation, EffectOperation::Mask { .. }));
	let masks = Effects(mask_rows.filter_map(|(index, _)| effects.0.clone_item(index)).collect());
	(!masks.is_empty()).then_some(masks)
}

/// Draws the layers of an endless item that `draw` draws through its `masks` (see [`endless_masks`]), if any, in a layer taking the `blend_mode` like SVG's mask group.
fn draw_through_endless_masks(
	scene: &mut VelloSceneBuilder,
	compositing: &ItemCompositing,
	masks: Option<&Effects>,
	blend_mode: BlendMode,
	parent_transform: DAffine2,
	render_params: &RenderParams,
	mut draw: impl FnMut(&mut VelloSceneBuilder),
) {
	let Some(masks) = masks else { return draw(scene) };

	let masking = ItemCompositing {
		opacity: 1.,
		blend_mode,
		effects: Some((masks, 1.)),
		layered: true,
		placement: compositing.placement,
		content_transform: compositing.content_transform,
		svg_approximates_paint: false,
	};
	masking.draw_with_effects(scene, parent_transform, render_params, || RenderBoundingBox::Infinite, || None, 0., draw);
}

/// Draws an endless item through its effects group, for leading masks that give it edges (see [`masks::masked_extent`]), filters reading its details, or random field filters (see [`endless_field_effects`]),
/// pushing a layer of its own for its opacity and blend mode unless the group draws them.
fn draw_endless_item_with_effects(
	scene: &mut VelloSceneBuilder,
	compositing: &ItemCompositing,
	blend_mode: BlendMode,
	parent_transform: DAffine2,
	render_params: &RenderParams,
	draw: impl FnMut(&mut VelloSceneBuilder),
) {
	let layer = !compositing.effects_draw_compositing() && (compositing.opacity < 1. || blend_mode != BlendMode::default());
	if layer {
		scene.push_viewport_layer(peniko::BlendMode::new(blend_mode.to_peniko(), peniko::Compose::SrcOver), compositing.opacity);
	}

	// Effects relative to the content's extent, like Pixelate, take the region it's seen in, being the shape it paints or else the view
	let view = scene.view().inverse().transform_rect_bbox(kurbo::Rect::new(0., 0., scene.width() as f64, scene.height() as f64));
	let frame = (render_params.paint_frame).unwrap_or_else(|| frame_of_bounds([DVec2::new(view.x0, view.y0), DVec2::new(view.x1, view.y1)], DAffine2::IDENTITY));
	let bounds = match render_params.paint_frame {
		Some(frame) => RenderBoundingBox::Rectangle((frame * Quad::from_box([DVec2::ZERO, DVec2::ONE])).bounding_box()),
		None => RenderBoundingBox::Infinite,
	};
	compositing.draw_with_effects(scene, parent_transform, render_params, || bounds, || Some(frame), 0., draw);
	if layer {
		scene.pop_layer();
	}
}

/// Draws one item of color content into the Vello scene, covering the whole render area, as SVG does.
fn render_color_item_to_vello(item: ItemRef<'_, Color>, scene: &mut VelloSceneBuilder, parent_transform: DAffine2, render_params: &RenderParams) {
	let Some(&color) = item.element() else { return };
	let compositing = item.compositing(render_params, parent_transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM));

	let blend_mode: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);

	// Leading masks that give the color edges let its effects be carried out within them like any other content's, and filters, warps, or Blend Ifs spanning runs carry them out over the area in view, as in SVG
	let carried_out = |effects: &Effects| masks::masked_extent(effects, compositing.placement).is_some() || carried_out_in_view(effects);
	if compositing.effects.is_some_and(|(effects, _)| carried_out(effects)) {
		let vello_color = SRGBA8::from(color).to_peniko_color();
		return draw_endless_item_with_effects(scene, &compositing, blend_mode, parent_transform, render_params, |scene| scene.fill_viewport(vello_color, None));
	}

	// Random field filters change it with the effects after them, as in SVG, with the adjustments before them taken by the color itself
	if let Some((adjustments, remaining)) = endless_field_effects(&compositing) {
		let vello_color = SRGBA8::from(adjusted_color(color, &adjustments)).to_peniko_color();
		let compositing = compositing.with_remaining_effects(&remaining);
		return draw_endless_item_with_effects(scene, &compositing, blend_mode, parent_transform, render_params, |scene| scene.fill_viewport(vello_color, None));
	}

	let paint = compositing.endless_color_paint(color);
	let shown = SRGBA8::from(paint.shown_color(color, paint.fill)).to_peniko_color();
	let full_alpha = adjusted_color(color, &paint.adjustments).a();

	let masks = endless_masks(&compositing);
	let content_blend_mode = if masks.is_some() { BlendMode::Normal } else { paint.blend_mode };
	draw_through_endless_masks(scene, &compositing, masks.as_ref(), paint.blend_mode, parent_transform, render_params, |scene| {
		draw_endless_layer(scene, paint.opacity, content_blend_mode, |scene| scene.fill_viewport(shown, None));
		for &(overlay, blend_mode) in &paint.overlays {
			let overlay = SRGBA8::from(overlay.with_alpha(overlay.a() * full_alpha)).to_peniko_color();
			draw_endless_layer(scene, paint.opacity, blend_mode, |scene| scene.fill_viewport(overlay, None));
		}
	});
}

/// The closed rectangular path spanning the two opposite corners, used for the box-shaped click targets.
fn rectangle_path(corner1: DVec2, corner2: DVec2) -> BezPath {
	kurbo::Rect::from_points(dvec2_to_point(corner1), dvec2_to_point(corner2)).to_path(kurbo::DEFAULT_ACCURACY)
}

/// A gradient's control geometry in its local space: the unit circle a radial gradient's transform carries to its drawn ellipse, or the (0,0) to (1,0) gradient line for a linear one.
fn gradient_control_outline(gradient_form: GradientForm) -> BezPath {
	match gradient_form {
		GradientForm::Linear => BezPath::from_path_segments(std::iter::once(kurbo::PathSeg::Line(kurbo::Line::new(dvec2_to_point(DVec2::ZERO), dvec2_to_point(DVec2::X))))),
		GradientForm::Radial => {
			// Four-cubic kappa circle with anchors on the axes, so the tight bounding box is exactly the unit square
			// <https://en.wikipedia.org/wiki/Composite_B%C3%A9zier_curve#Using_four_curves>
			const KAPPA: f64 = 4. / 3. * (std::f64::consts::SQRT_2 - 1.);
			let mut path = BezPath::new();
			path.move_to((1., 0.));
			path.curve_to((1., KAPPA), (KAPPA, 1.), (0., 1.));
			path.curve_to((-KAPPA, 1.), (-1., KAPPA), (-1., 0.));
			path.curve_to((-1., -KAPPA), (-KAPPA, -1.), (0., -1.));
			path.curve_to((KAPPA, -1.), (1., -KAPPA), (1., 0.));
			path.close_path();
			path
		}
	}
}

/// Whether the control geometry's interior is a draggable click area: a radial's main ellipse acts as the layer's handle regardless of spread, while a linear's control line has no interior.
fn gradient_control_interior_is_clickable(gradient_form: GradientForm) -> bool {
	gradient_form == GradientForm::Radial
}

impl Render for List<Gradient> {
	fn render_svg(&self, render: &mut SvgRender, render_params: &RenderParams) {
		render_list_items_svg(self, render, render_params, |index, render| {
			render_gradient_item_svg(ItemRef::ListItem(self, index), render, render_params)
		});
	}

	fn render_to_vello(&self, scene: &mut VelloSceneBuilder, parent_transform: DAffine2, render_params: &RenderParams) {
		for index in 0..self.len() {
			render_gradient_item_to_vello(ItemRef::ListItem(self, index), scene, parent_transform, render_params);
		}
	}

	fn collect_metadata(&self, metadata: &mut RenderMetadata, _footprint: Footprint, element_id: Option<NodeId>, _inherited_appearance: Option<&Appearance>) {
		collect_gradient_items_metadata((0..self.len()).map(|index| ItemRef::ListItem(self, index)), metadata, element_id);
	}

	fn add_upstream_click_targets(&self, click_targets: &mut Vec<ClickTarget>, _inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			add_gradient_item_click_targets(ItemRef::ListItem(self, index), click_targets);
		}
	}

	fn add_upstream_outline_targets(&self, outlines: &mut Vec<ClickTarget>, _inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			add_gradient_item_outline_targets(ItemRef::ListItem(self, index), outlines);
		}
	}
}

/// Emits one item of gradient content as SVG, painting an infinite-background stand-in.
fn render_gradient_item_svg(item: ItemRef<'_, Gradient>, render: &mut SvgRender, render_params: &RenderParams) {
	let Some(source_gradient) = item.element() else { return };
	let compositing = item.compositing(render_params, item.attribute_cloned_or_default(ATTR_TRANSFORM));
	let settings = gradient_settings_from_item(item);
	let blend_mode: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);

	// A shape SVG only approximates, like Apollonian circles, takes the GPU's image of it
	let svg_approximates_paint = render_params.render_mode != RenderMode::Outline && render.images_replace_markup(render_params) && !gradient_shape(item).svg_draws_exactly();
	let compositing = ItemCompositing {
		svg_approximates_paint,
		..compositing
	};

	// Leading masks that give the gradient edges let its effects be carried out within them like any other content's, and filters reading its details, warps, or Blend Ifs spanning runs carry them out over the area in view
	let extent = compositing
		.effects
		.and_then(|(effects, _)| masks::masked_extent(effects, compositing.placement).or_else(|| filtered_endless_area(effects, &compositing, render, render_params)));
	if let Some(extent) = extent {
		let bounds = || RenderBoundingBox::Rectangle(extent);
		let (deferred, compositing) = start_deferred_markup(render, render_params, &compositing, bounds, false, 0.);
		let filters = compositing.svg_filters_within(render, render_params, extent, false, |keeps| Graphic::Gradient(effects_content(item, source_gradient.clone(), keeps)));

		// Without filters, as in an effect space that collapses, the gradient takes its opacity and blend mode as if its masks left it without edges
		let filtered = filters.is_some();
		render_svg_through_filters(render, filters, compositing.opacity, |render| match filtered {
			true => render_gradient_shape_svg(item, source_gradient, settings, 1., BlendMode::Normal, render, render_params),
			false => render_edgeless_gradient_svg(item, source_gradient, settings, &compositing, render, render_params),
		});
		finish_deferred_markup(render, deferred, render_params, blend_mode, || {
			Graphic::Gradient(without_opacity_and_blend_mode(item, source_gradient.clone()))
		});
		return;
	}

	// Without an extent from its effects, that image covers the area in view
	if svg_approximates_paint && let Some(area) = area_in_view(DAffine2::IDENTITY, render.ancestors_reach, render, render_params) {
		let (deferred, compositing) = start_deferred_markup(render, render_params, &compositing, || RenderBoundingBox::Rectangle(area), false, 0.);
		render_edgeless_gradient_svg(item, source_gradient, settings, &compositing, render, render_params);
		finish_deferred_markup(render, deferred, render_params, blend_mode, || {
			Graphic::Gradient(without_opacity_and_blend_mode(item, source_gradient.clone()))
		});
		return;
	}

	render_edgeless_gradient_svg(item, source_gradient, settings, &compositing, render, render_params);
}

/// Emits a gradient filling everything, which its masks may confine, with its compositing carried out along its ramp and by its masks rather than by filters.
fn render_edgeless_gradient_svg(
	item: ItemRef<'_, Gradient>,
	source_gradient: &Gradient,
	settings: GradientSettings,
	compositing: &ItemCompositing,
	render: &mut SvgRender,
	render_params: &RenderParams,
) {
	// Random field filters (like Speckle) change it within the area in view, through filters taking the adjustments before them along its ramp
	let field_filters = endless_field_filters(compositing, render, render_params, |effects, keeps, adjustments| {
		let mut content = match adjusted_gradient(source_gradient, settings, adjustments, 1.) {
			// An adjusted ramp may be read with other settings
			Some((adjusted, settings)) => {
				let mut content = effects_content(item, adjusted, keeps);
				content.set_attribute(ATTR_GRADIENT_SPACE, settings.space);
				content.set_attribute(ATTR_GRADIENT_HUE_DIRECTION, settings.hue_direction);
				content.set_attribute(ATTR_GRADIENT_INTERPOLATION, settings.interpolation);
				content
			}
			None => effects_content(item, source_gradient.clone(), keeps),
		};
		content.set_attribute(ATTR_EFFECTS, effects);
		Graphic::GradientList(List::new_from_item(content))
	});
	if let Some((filters, adjustments)) = field_filters {
		let (gradient, settings) = match adjusted_gradient(source_gradient, settings, &adjustments, 1.) {
			Some((adjusted, settings)) => (Cow::Owned(adjusted), settings),
			None => (Cow::Borrowed(source_gradient), settings),
		};
		return render_svg_through_filters(render, Some(filters), compositing.opacity, |render| {
			render_gradient_shape_svg(item, &gradient, settings, 1., BlendMode::Normal, render, render_params)
		});
	}

	// SVG filters change nothing else visible about an endless gradient, so its adjustments are carried out along its ramp
	let paint = compositing.endless_paint();
	let (fill, opacity) = paint.ramp_fill_and_opacity();
	let (gradient, settings) = match paint.adjusted_gradient(source_gradient, settings, fill) {
		Some((adjusted, settings)) => (Cow::Owned(adjusted), settings),
		None => (Cow::Borrowed(source_gradient), settings),
	};

	// The masks among its effects wrap it in a group, which takes its blend mode so it blends with what lies beneath the group
	let mask = (compositing.effects).and_then(|(effects, _)| masks::write_endless_content_mask(render, effects, compositing.placement, render_params));
	let content_blend_mode = if mask.is_some() { BlendMode::Normal } else { paint.blend_mode };
	render_svg_within_mask(render, mask, paint.blend_mode, |render| {
		render_gradient_shape_svg(item, &gradient, settings, opacity, content_blend_mode, render, render_params);
		for &(overlay, blend_mode) in &paint.overlays {
			emit_endless_color(render, overlay, paint.opacity, blend_mode);
		}
	});
}

/// Emits a stand-in for the endless area a gradient item fills, filled by the `gradient` read with its `settings`, faded by `opacity` and mixed by `blend_mode`.
fn render_gradient_shape_svg(item: ItemRef<'_, Gradient>, gradient: &Gradient, settings: GradientSettings, opacity: f32, blend_mode: BlendMode, render: &mut SvgRender, render_params: &RenderParams) {
	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let shape = gradient_shape(item);

	let mut samples = spread_adjusted_samples(gradient, settings, shape.reaches_before_start());
	with_two_stops_at_least(shape, &mut samples);

	let mut stop_string = String::new();
	for &(position, color, original_midpoint) in &samples {
		let _ = write!(stop_string, r##"<stop offset="{}" stop-color="#{}""##, position, SRGBA8::from(color).to_rgb_hex());
		if color.a() < 1. {
			let _ = write!(stop_string, r#" stop-opacity="{}""#, color.a());
		}
		if let Some(midpoint) = original_midpoint {
			let _ = write!(stop_string, r#" graphite:midpoint="{}""#, (midpoint * 1000.).round() / 1000.);
		}
		stop_string.push_str(" />");
	}

	let gradient_transform = render_params.footprint.transform * transform;

	let gradient_spread_attribute = if matches!(settings.spread, GradientSpread::Pad | GradientSpread::Clear) {
		String::new()
	} else {
		format!(r#" spreadMethod="{}""#, settings.spread.svg_name())
	};

	// The unit gradient line is the +X unit vector in local space, before the item's transform is applied
	let area = format!(r#"polyline points="{ENDLESS_EXTENT},{ENDLESS_EXTENT} -{ENDLESS_EXTENT},{ENDLESS_EXTENT} -{ENDLESS_EXTENT},-{ENDLESS_EXTENT} {ENDLESS_EXTENT},-{ENDLESS_EXTENT}""#);
	let defs = &mut render.svg_defs;
	let layers = write_svg_gradient_paint(defs, shape, &samples, &stop_string, &gradient_spread_attribute, gradient_transform, &area);

	let emit = |render: &mut SvgRender, fill: u64, mask: Option<u64>, opacity: f32, blend_mode: BlendMode| {
		render.leaf_tag("polyline", |attributes| {
			emit_endless_shape(attributes);
			attributes.push("fill", format!("url('#{fill}')"));
			if let Some(mask) = mask {
				attributes.push("mask", format!("url('#{mask}')"));
			}

			if opacity < 1. {
				attributes.push("opacity", opacity.to_string());
			}
			if blend_mode != BlendMode::default() {
				attributes.push("style", blend_mode.render());
			}
		});
	};

	match layers.as_slice() {
		[] => {}
		&[SvgGradientLayer { paint, mask }] => emit(render, paint, mask, opacity, blend_mode),
		// The layers composite together before they fade and blend with what lies beneath
		layers => render.parent_tag(
			"g",
			|attributes| {
				if opacity < 1. {
					attributes.push("opacity", opacity.to_string());
				}
				if blend_mode != BlendMode::default() {
					attributes.push("style", blend_mode.render());
				}
			},
			|render| {
				for &SvgGradientLayer { paint, mask } in layers {
					emit(render, paint, mask, 1., BlendMode::Normal);
				}
			},
		),
	}
}

/// Draws one item of gradient content into the Vello scene, covering the whole render area.
fn render_gradient_item_to_vello(item: ItemRef<'_, Gradient>, scene: &mut VelloSceneBuilder, parent_transform: DAffine2, render_params: &RenderParams) {
	if let RenderMode::Outline = render_params.render_mode {
		return;
	}

	let Some(source_gradient) = item.element() else { return };
	let compositing = item.compositing(render_params, parent_transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM));
	let settings = gradient_settings_from_item(item);

	let blend_mode: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);

	// Leading masks that give the gradient edges let its effects be carried out within them like any other content's, and filters reading its details, warps, or Blend Ifs spanning runs carry them out over the area in view, as in SVG
	let carried_out = |effects: &Effects| masks::masked_extent(effects, compositing.placement).is_some() || carried_out_in_view(effects);
	if compositing.effects.is_some_and(|(effects, _)| carried_out(effects)) {
		let paint = endless_gradient_paint(item, source_gradient, settings, parent_transform);
		return draw_endless_item_with_effects(scene, &compositing, blend_mode, parent_transform, render_params, |scene| {
			fill_viewport_with_gradient(scene, paint.as_ref())
		});
	}

	// Random field filters change it with the effects after them, as in SVG, with the adjustments before them carried out along its ramp
	if let Some((adjustments, remaining)) = endless_field_effects(&compositing) {
		let (gradient, settings) = match adjusted_gradient(source_gradient, settings, &adjustments, 1.) {
			Some((adjusted, settings)) => (Cow::Owned(adjusted), settings),
			None => (Cow::Borrowed(source_gradient), settings),
		};
		let paint = endless_gradient_paint(item, &gradient, settings, parent_transform);
		let compositing = compositing.with_remaining_effects(&remaining);
		return draw_endless_item_with_effects(scene, &compositing, blend_mode, parent_transform, render_params, |scene| {
			fill_viewport_with_gradient(scene, paint.as_ref())
		});
	}

	// Its adjustments are carried out along the ramp, as in SVG
	let paint = compositing.endless_paint();
	let (fill, opacity) = paint.ramp_fill_and_opacity();
	let (gradient, settings) = match paint.adjusted_gradient(source_gradient, settings, fill) {
		Some((adjusted, settings)) => (Cow::Owned(adjusted), settings),
		None => (Cow::Borrowed(source_gradient), settings),
	};
	let gradient_paint = endless_gradient_paint(item, &gradient, settings, parent_transform);

	let masks = endless_masks(&compositing);
	let content_blend_mode = if masks.is_some() { BlendMode::Normal } else { paint.blend_mode };
	draw_through_endless_masks(scene, &compositing, masks.as_ref(), paint.blend_mode, parent_transform, render_params, |scene| {
		draw_endless_layer(scene, opacity, content_blend_mode, |scene| fill_viewport_with_gradient(scene, gradient_paint.as_ref()));
		for &(overlay, blend_mode) in &paint.overlays {
			draw_endless_layer(scene, paint.opacity, blend_mode, |scene| scene.fill_viewport(SRGBA8::from(overlay).to_peniko_color(), None));
		}
	});
}

/// How Vello fills the viewport with a gradient item's `gradient` read with its `settings`, given the transform placing the item's space, or `None` if it paints nothing.
fn endless_gradient_paint(item: ItemRef<'_, Gradient>, gradient: &Gradient, settings: GradientSettings, parent_transform: DAffine2) -> Option<VelloGradientPaint> {
	let shape = gradient_shape(item);
	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let mut samples = spread_adjusted_samples(gradient, settings, shape.reaches_before_start());
	with_two_stops_at_least(shape, &mut samples);

	vello_gradient_paint(shape, &samples, settings.spread, parent_transform * transform)
}

/// Fills the viewport with a gradient's paint, if any.
fn fill_viewport_with_gradient(scene: &mut VelloSceneBuilder, paint: Option<&VelloGradientPaint>) {
	let Some(paint) = paint else { return };
	paint.draw(scene, |scene, brush, transform| scene.fill_viewport(brush, Some(kurbo::Affine::new(transform.to_cols_array()))));
}

/// The metadata pass over a run of gradient items: each contributes its control geometry as targets under the
/// run's `element_id`, baked relative to the first item's transform (recorded as its `local_transforms` entry).
fn collect_gradient_items_metadata<'a>(items: impl Iterator<Item = ItemRef<'a, Gradient>>, metadata: &mut RenderMetadata, element_id: Option<NodeId>) {
	let Some(element_id) = element_id else { return };

	let mut item_zero_transform = None;
	let mut outline_targets = Vec::new();
	let mut click_targets = Vec::new();
	for item in items {
		let gradient_form = gradient_control_form(item);
		let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);

		// The first item's transform is the reference all targets bake against
		let item_zero_transform = *item_zero_transform.get_or_insert(item_transform);

		let mut target = ClickTarget::new_with_path(gradient_control_outline(gradient_form), 0.);
		target.apply_transform(transform_relative_to(item_zero_transform, item_transform));
		let target = Arc::new(target);

		if gradient_control_interior_is_clickable(gradient_form) {
			click_targets.push(target.clone());
		}
		outline_targets.push(target);
	}

	if outline_targets.is_empty() {
		return;
	}

	metadata.outlines.insert(element_id, outline_targets);
	if !click_targets.is_empty() {
		metadata.click_targets.insert(element_id, click_targets);
	}
}

/// The form of the control geometry a gradient item shows, which is linear for every shape but the radial one.
fn gradient_control_form(item: ItemRef<'_, Gradient>) -> GradientForm {
	match gradient_shape(item) {
		GradientShape::Radial => GradientForm::Radial,
		GradientShape::Linear | GradientShape::Standard(_) | GradientShape::Apollonian(_) => GradientForm::Linear,
	}
}

/// Collects one gradient item's control geometry as a click target when its interior is draggable.
fn add_gradient_item_click_targets(item: ItemRef<'_, Gradient>, click_targets: &mut Vec<ClickTarget>) {
	let gradient_form = gradient_control_form(item);
	if !gradient_control_interior_is_clickable(gradient_form) {
		return;
	}

	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let mut target = ClickTarget::new_with_path(gradient_control_outline(gradient_form), 0.);
	target.apply_transform(transform);
	click_targets.push(target);
}

/// Collects one gradient item's control geometry as an outline target.
fn add_gradient_item_outline_targets(item: ItemRef<'_, Gradient>, outlines: &mut Vec<ClickTarget>) {
	let gradient_form = gradient_control_form(item);
	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);

	let mut target = ClickTarget::new_with_path(gradient_control_outline(gradient_form), 0.);
	target.apply_transform(transform);
	outlines.push(target);
}

/// Records whether a glyph outline drawn into it has any geometry.
#[derive(Default)]
struct GeometryProbe {
	has_geometry: bool,
}

impl OutlinePen for GeometryProbe {
	fn move_to(&mut self, _x: f32, _y: f32) {
		self.has_geometry = true;
	}
	fn line_to(&mut self, _x: f32, _y: f32) {
		self.has_geometry = true;
	}
	fn quad_to(&mut self, _cx: f32, _cy: f32, _x: f32, _y: f32) {
		self.has_geometry = true;
	}
	fn curve_to(&mut self, _cx1: f32, _cy1: f32, _cx2: f32, _cy2: f32, _x: f32, _y: f32) {
		self.has_geometry = true;
	}
	fn close(&mut self) {}
}

/// The tangent of the skew a glyph run's font synthesizes for a missing italic style, zero if none.
fn synthesized_tilt_tan(run: &parley::Run<'_, ()>) -> f64 {
	run.synthesis().skew().map_or(0., |angle| (angle as f64).to_radians().tan())
}

/// Positions the glyphs of `glyph_run` where [`text_nodes::shape_text_item`] places their outlines, for drawing as a native glyph run.
/// With a nonzero `space_extra`, blank glyphs advance by it for justified spacing, and they and glyphs missing from the font are left out.
fn positioned_glyphs(glyph_run: &parley::GlyphRun<'_, ()>, x_offset: f32, space_extra: f32) -> Vec<glifo::Glyph> {
	let mut run_x = glyph_run.offset() + x_offset;
	let run_y = glyph_run.baseline();

	// Only justified lines need to know which glyphs are blank, which takes drawing their outlines
	let run = glyph_run.run();
	let font = run.font();
	let font_ref = (space_extra != 0.).then(|| SkrifaFontRef::from_index(font.data.as_ref(), font.index).ok()).flatten();
	let outlines = font_ref.as_ref().map(|font_ref| font_ref.outline_glyphs());
	let normalized_coords: Vec<NormalizedCoord> = run.normalized_coords().iter().map(|c| NormalizedCoord::from_bits(c.to_bits())).collect();

	let mut glyphs = Vec::new();
	for glyph in glyph_run.glyphs() {
		let position = glifo::Glyph {
			id: glyph.id,
			x: run_x + glyph.x,
			y: run_y - glyph.y,
		};
		run_x += glyph.advance;

		let Some(outlines) = &outlines else {
			glyphs.push(position);
			continue;
		};
		let Some(outline) = outlines.get(GlyphId::from(glyph.id)) else { continue };

		let settings = DrawSettings::unhinted(Size::new(run.font_size()), LocationRef::new(&normalized_coords));
		let mut probe = GeometryProbe::default();
		if outline.draw(settings, &mut probe).is_ok() && probe.has_geometry {
			glyphs.push(position);
		} else if glyph.advance > 0. {
			run_x += space_extra;
		}
	}

	glyphs
}

/// A laid-out glyph run with what drawing it natively takes, kept so a text's fill and stroke can each draw across all of its runs.
struct NativeGlyphRun {
	font: peniko::FontData,
	font_size: f32,
	normalized_coords: Vec<i16>,
	glyph_transform: Affine,
	glyphs: Vec<glifo::Glyph>,
}

impl NativeGlyphRun {
	fn new(glyph_run: &parley::GlyphRun<'_, ()>, x_offset: f32, space_extra: f32, tilt_tan: f64) -> Self {
		let run = glyph_run.run();

		Self {
			font: run.font().clone(),
			font_size: run.font_size(),
			normalized_coords: run.normalized_coords().iter().map(|coord| coord.to_bits()).collect(),
			// Glyph transforms apply in the layout's downward Y, which flips the sign of a skew leaning glyph tops to the right
			glyph_transform: Affine::skew(-(tilt_tan + synthesized_tilt_tan(run)), 0.),
			glyphs: positioned_glyphs(glyph_run, x_offset, space_extra),
		}
	}

	fn draw(&self, scene: &mut VelloSceneBuilder, mode: GlyphPaintMode, transform: Affine, brush: SceneBrush<'_>, brush_transform: Option<Affine>) {
		let style = GlyphRunStyle {
			font: &self.font,
			font_size: self.font_size,
			normalized_coords: &self.normalized_coords,
			glyph_transform: self.glyph_transform,
		};
		scene.draw_glyphs(&style, mode, transform, brush, brush_transform, &self.glyphs);
	}
}

/// The uniform scale of a transform that only rotates, reflects, and scales evenly, or `None` for one that stretches or skews.
fn similarity_scale(transform: DAffine2) -> Option<f64> {
	let (x_axis, y_axis) = (transform.matrix2.x_axis, transform.matrix2.y_axis);
	let scale = x_axis.length();

	let tolerance = 1e-9 * scale.max(1.);
	let uniform = (y_axis.length() - scale).abs() <= tolerance && x_axis.dot(y_axis).abs() <= tolerance * scale;
	(uniform && scale > 0.).then_some(scale)
}

/// The color of a paint that draws as one solid color, with its fading applied, or `None` for any other paint.
fn solid_paint_color(paint: &Graphic, for_mask: bool) -> Option<Color> {
	match paint {
		Graphic::Color(item) if paint_draws_by_its_colors(paint) => faded_paint_color(ItemRef::Item(item), for_mask),
		Graphic::ColorList(list) if paint_draws_by_its_colors(paint) => composite_paint_colors(list, for_mask),
		_ => None,
	}
}

/// Whether a paint's transparency varies across what it covers, as a gradient's can. Glyphs are painted one by one, so this would show wherever they overlap,
/// where a solid paint's can instead be given to all the glyphs as a group.
fn paint_transparency_varies(paint: &Graphic, for_mask: bool) -> bool {
	let gradient = match paint {
		Graphic::Gradient(item) => ItemRef::Item(item),
		Graphic::GradientList(list) => ItemRef::ListItem(list, 0),
		_ => return false,
	};
	painted_gradient(gradient, for_mask).is_some_and(|(stops, _, opacity)| opacity < 1. || stops.iter().any(|stop| stop.color.a() < 1.))
}

/// Whether native glyph runs (or SVG text) can draw a text's fill and stroke exactly as its outlines would draw as vector geometry.
/// `stroke_scale` is the uniform scale of the stroke's space relative to the text's layout, or `None` if that space stretches or skews.
fn draws_natively(fill: PaintKind, stroke: Option<&graphic_types::vector_types::vector::style::Stroke>, stroke_paint: PaintKind, stroke_scale: Option<f64>) -> bool {
	if fill == PaintKind::Clipped {
		return false;
	}

	let Some(stroke) = stroke else { return true };
	match stroke_paint {
		PaintKind::Nothing => true,
		PaintKind::Clipped => false,
		// Aligned strokes need the fill's area as a mask, and dashes might restart differently than along the compound outline
		PaintKind::Brush => !stroke.align.is_not_centered() && stroke.dash_lengths.is_empty() && stroke_scale.is_some(),
	}
}

/// How far a stroke measured in its own space can reach past the letters, in the text's layout space.
fn text_stroke_reach(stroke: &graphic_types::vector_types::vector::style::Stroke) -> f64 {
	let (_, smallest_scale) = singular_values(stroke.transform);
	if smallest_scale > 0. { stroke.max_aabb_inflation(true) / smallest_scale } else { 0. }
}

/// The font and typesetting a text item's attributes set, with the fallback font when none is attached.
fn text_item_typesetting(item: ItemRef<'_, String>) -> (Resource, text_nodes::TypesettingConfig) {
	let font: Resource = item.attribute_cloned_or_default(ATTR_FONT);
	let font = if font.is_empty() { text_nodes::FALLBACK_FONT_RESOURCE.clone() } else { font };

	let typesetting = text_nodes::TypesettingConfig {
		font_size: item.attribute_cloned_or(ATTR_FONT_SIZE, DEFAULT_FONT_SIZE),
		line_height_ratio: item.attribute_cloned_or(ATTR_LINE_HEIGHT, 1.2),
		letter_spacing: item.attribute_cloned_or(ATTR_LETTER_SPACING, 0.),
		letter_tilt: item.attribute_cloned_or(ATTR_LETTER_TILT, 0.),
		max_width: item.attribute::<f64>(ATTR_MAX_WIDTH).copied().filter(|width| *width > 0.),
		max_height: item.attribute::<f64>(ATTR_MAX_HEIGHT).copied().filter(|height| *height > 0.),
		align: item.attribute_cloned_or_default(ATTR_TEXT_ALIGN),
	};

	(font, typesetting)
}

/// Lays out one text item and returns its local size and transform. The `BoundingBox` trait can't do
/// this since a bare `String` carries no typography, so click-target and bounding-box computation share this.
fn text_item_size_and_transform(item: ItemRef<'_, String>) -> Option<(DVec2, DAffine2)> {
	let size = text_nodes::text_item_size(item.element()?, |key| item.attribute_any(key));
	Some((size, item.attribute_cloned_or_default(ATTR_TRANSFORM)))
}

/// Union bounding box of a styled `List<String>`, laid out per item. The `BoundingBox` trait returns `None` for `List<String>`
/// (a bare `String` has no extent), so text-layer thumbnails and bounds use this instead. Each item is laid out under `outer_transform`.
pub fn text_list_bounding_box(list: &List<String>, outer_transform: DAffine2) -> RenderBoundingBox {
	let mut bounds: Option<[DVec2; 2]> = None;
	for index in 0..list.len() {
		accumulate_text_item_bounds(ItemRef::ListItem(list, index), outer_transform, false, &mut bounds);
	}
	match bounds {
		Some(bounds) => RenderBoundingBox::Rectangle(bounds),
		None => RenderBoundingBox::None,
	}
}

/// Folds one laid-out text item's corner points into the running bounds, padded by its font size for glyphs overhanging their layout box and by its stroke's reach if `padded`.
fn accumulate_text_item_bounds(item: ItemRef<'_, String>, outer_transform: DAffine2, padded: bool, bounds: &mut Option<[DVec2; 2]>) {
	let Some((size, transform)) = text_item_size_and_transform(item) else { return };
	let padding = if padded {
		let stroke = item.attribute::<Appearance>(ATTR_APPEARANCE).and_then(Appearance::first_stroke_params);
		item.attribute_cloned_or(ATTR_FONT_SIZE, DEFAULT_FONT_SIZE) + stroke.map_or(0., |stroke| text_stroke_reach(&stroke))
	} else {
		0.
	};
	let (min, max) = (DVec2::splat(-padding), size + padding);

	let full_transform = outer_transform * transform;
	for corner in [min, DVec2::new(max.x, min.y), DVec2::new(min.x, max.y), max] {
		let point = full_transform.transform_point2(corner);
		*bounds = Some(match *bounds {
			Some([min, max]) => [min.min(point), max.max(point)],
			None => [point, point],
		});
	}
}

/// Like `List<Graphic>::thumbnail_bounding_box`, but lays out `Graphic::TextList` items, which the `BoundingBox` trait reports as `None`.
/// Used for layer thumbnails so text layers (whose content is a `List<Graphic>` wrapping the text) frame their content.
pub fn graphic_list_bounding_box(list: &List<Graphic>, transform: DAffine2) -> RenderBoundingBox {
	let mut combined: Option<[DVec2; 2]> = None;
	let mut any_infinite = false;

	for index in 0..list.len() {
		let item_transform = transform * list.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM, index);
		let Some(graphic) = list.element(index) else { continue };
		match graphic_thumbnail_bounding_box(graphic, item_transform) {
			RenderBoundingBox::None => {}
			RenderBoundingBox::Infinite => any_infinite = true,
			RenderBoundingBox::Rectangle([min, max]) => {
				combined = Some(match combined {
					Some([existing_min, existing_max]) => [existing_min.min(min), existing_max.max(max)],
					None => [min, max],
				})
			}
		}
	}

	match (combined, any_infinite) {
		(Some(bounds), _) => RenderBoundingBox::Rectangle(bounds),
		(None, true) => RenderBoundingBox::Infinite,
		(None, false) => RenderBoundingBox::None,
	}
}

/// One graphic's thumbnail bounds, laying out text (which the `BoundingBox` trait reports as `None`) and recursing into groups.
fn graphic_thumbnail_bounding_box(graphic: &Graphic, item_transform: DAffine2) -> RenderBoundingBox {
	match graphic {
		Graphic::Text(item) => {
			let mut bounds = None;
			accumulate_text_item_bounds(ItemRef::Item(item), item_transform, false, &mut bounds);
			match bounds {
				Some(bounds) => RenderBoundingBox::Rectangle(bounds),
				None => RenderBoundingBox::None,
			}
		}
		Graphic::TextList(text_list) => text_list_bounding_box(text_list, item_transform),
		// A lone graphic recurses like a one-item group, composing its envelope transform
		Graphic::Graphic(item) => {
			let inner_transform = item_transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM);
			graphic_thumbnail_bounding_box(item.element(), inner_transform)
		}
		Graphic::GraphicList(sub_list) => graphic_list_bounding_box(sub_list, item_transform),
		Graphic::Generator(item) => generator_thumbnail_bounding_box(ItemRef::Item(item), item_transform),
		Graphic::GeneratorList(list) => {
			(0..list.len())
				.map(|index| generator_thumbnail_bounding_box(ItemRef::ListItem(list, index), item_transform))
				.fold(RenderBoundingBox::None, |combined, bounds| match (combined, bounds) {
					(RenderBoundingBox::Rectangle(a), RenderBoundingBox::Rectangle(b)) => RenderBoundingBox::Rectangle(Quad::combine_bounds(a, b)),
					(RenderBoundingBox::Rectangle(bounds), _) | (_, RenderBoundingBox::Rectangle(bounds)) => RenderBoundingBox::Rectangle(bounds),
					(RenderBoundingBox::Infinite, _) | (_, RenderBoundingBox::Infinite) => RenderBoundingBox::Infinite,
					_ => RenderBoundingBox::None,
				})
		}
		other => other.thumbnail_bounding_box(item_transform, true),
	}
}

/// A generator item's thumbnail bounds, framing the part of its pattern worth showing, like a fractal's body, or the whole plane for a pattern alike across it.
/// One combining channels frames the graphics it combines, rather than the endless black they add onto.
fn generator_thumbnail_bounding_box(item: ItemRef<'_, Generator>, transform: DAffine2) -> RenderBoundingBox {
	let Some(&generator) = item.element() else { return RenderBoundingBox::None };
	let item_transform = transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM);

	let Some(pattern) = GeneratorPattern::decode(generator, &|key| item.attribute_any(key)) else {
		let ChannelsSettings { red, green, blue, alpha } = ChannelsSettings::decode(&|key| item.attribute_any(key));
		let framed = [red, green, blue, alpha]
			.iter()
			.filter_map(|input| match graphic_thumbnail_bounding_box(input, item_transform) {
				RenderBoundingBox::Rectangle(bounds) => Some(bounds),
				_ => None,
			})
			.reduce(Quad::combine_bounds);
		return framed.map_or_else(|| generator.thumbnail_bounding_box(item_transform, true), RenderBoundingBox::Rectangle);
	};
	match raster_kernels::generators::thumbnail_area(&pattern) {
		Some(area) if item_transform.matrix2.determinant() != 0. => RenderBoundingBox::Rectangle((item_transform * Quad::from_box(area)).bounding_box()),
		_ => generator.thumbnail_bounding_box(item_transform, true),
	}
}

/// The bounds a graphic draws within, like the `BoundingBox` trait's with strokes included, but laying out its text, which that reports as `None`.
/// They also hold the frames of the items with effects that paint anywhere in their frame, since a turned item's own bounds leave out its frame's corners. O(items), with a layout for each text item.
fn drawn_bounding_box(graphic: &Graphic, transform: DAffine2) -> RenderBoundingBox {
	// A group's frame holds its content, so it stands in for the content's bounds, while a vector's is added to them
	if matches!(graphic, Graphic::Graphic(_) | Graphic::GraphicList(_)) {
		return drawn_bounds(graphic, transform, true);
	}

	match (drawn_content_bounding_box(graphic, transform), painted_frames_bounds(graphic, transform)) {
		(RenderBoundingBox::Rectangle(drawn), Some(frames)) => RenderBoundingBox::Rectangle(Quad::combine_bounds(drawn, frames)),
		(RenderBoundingBox::None, Some(frames)) => RenderBoundingBox::Rectangle(frames),
		(drawn, _) => drawn,
	}
}

/// The bounding box, in the space `transform` maps into, of the frames of the vector items directly in `graphic` with effects that paint anywhere in their frame.
/// A group's frame takes the place of its content's bounds in [`drawn_bounds`].
fn painted_frames_bounds(graphic: &Graphic, transform: DAffine2) -> Option<[DVec2; 2]> {
	let paints_across = |effects: Option<&Effects>| effects.is_some_and(Effects::paint_across_frame);
	let placed = |local: [DVec2; 2], item_transform: DAffine2| (transform * item_transform * Quad::from_box(local)).bounding_box();

	let frames: Vec<[DVec2; 2]> = match graphic {
		Graphic::Vector(item) if paints_across(item.attribute(ATTR_EFFECTS)) => graphic_types::graphic::vector_item_local_bounds(item)
			.map(|local| placed(local, item.attribute_cloned_or_default(ATTR_TRANSFORM)))
			.into_iter()
			.collect(),
		Graphic::VectorList(list) => (0..list.len())
			.filter(|&index| paints_across(list.attribute(ATTR_EFFECTS, index)))
			.filter_map(|index| {
				Some(placed(
					graphic_types::graphic::vector_list_item_local_bounds(list, index)?,
					list.attribute_cloned_or_default(ATTR_TRANSFORM, index),
				))
			})
			.collect(),
		_ => Vec::new(),
	};
	frames.into_iter().reduce(Quad::combine_bounds)
}

/// The bounding box, in the space `transform` maps into, of the frames of the items in `graphic` and nested anywhere inside it with effects that paint anywhere in their frame.
/// Thumbnails and exports add these to the content's bounds, which leave out a turned item's frame corners. O(items), with a layout for each such text item.
fn nested_painted_frames(graphic: &Graphic, transform: DAffine2) -> Option<[DVec2; 2]> {
	let paints_across = |effects: Option<&Effects>| effects.is_some_and(Effects::paint_across_frame);
	// A text item's frame is its padded layout
	let text_frame = |item: ItemRef<'_, String>| {
		let mut bounds = None;
		accumulate_text_item_bounds(item, transform, true, &mut bounds);
		bounds
	};

	match graphic {
		Graphic::Graphic(item) => item_painted_frames(item.element(), item.attribute(ATTR_EFFECTS), transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM)),
		Graphic::GraphicList(list) => (0..list.len())
			.filter_map(|index| {
				let placement = transform * list.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM, index);
				item_painted_frames(list.element(index)?, list.attribute(ATTR_EFFECTS, index), placement)
			})
			.reduce(Quad::combine_bounds),
		Graphic::Text(item) if paints_across(item.attribute(ATTR_EFFECTS)) => text_frame(ItemRef::Item(item)),
		Graphic::TextList(list) => (0..list.len())
			.filter(|&index| paints_across(list.attribute(ATTR_EFFECTS, index)))
			.filter_map(|index| text_frame(ItemRef::ListItem(list, index)))
			.reduce(Quad::combine_bounds),
		// A raster's frame is its own bounds, which the content's bounds already hold
		other => painted_frames_bounds(other, transform),
	}
}

/// The [`nested_painted_frames`] of an item with the `element` that `placement` places and these `effects`: its own frame, which holds the rest, if the effects paint anywhere in it.
fn item_painted_frames(element: &Graphic, effects: Option<&Effects>, placement: DAffine2) -> Option<[DVec2; 2]> {
	if !effects.is_some_and(Effects::paint_across_frame) {
		return nested_painted_frames(element, placement);
	}

	// Placed as the renderers place it: the element's drawn bounds in its own space, carried through the placement
	match drawn_bounding_box(element, DAffine2::IDENTITY) {
		RenderBoundingBox::Rectangle(local) => Some((placement * Quad::from_box(local)).bounding_box()),
		_ => None,
	}
}

/// The bounds a graphic's content draws within, without the frames that [`drawn_bounding_box`] adds, confining content without edges (like a color layer) to the extent its leading masks give it.
fn drawn_content_bounding_box(graphic: &Graphic, transform: DAffine2) -> RenderBoundingBox {
	drawn_bounds(graphic, transform, false)
}

/// The bounds [`drawn_content_bounding_box`] gives, or if `group_frames`, with each group directly in `graphic` bounded by its frame where its effects paint anywhere in the frame.
/// The frame holds the group's content, so a group is descended into once either way.
fn drawn_bounds(graphic: &Graphic, transform: DAffine2, group_frames: bool) -> RenderBoundingBox {
	fn confined(bounds: RenderBoundingBox, effects: Option<&Effects>, placement: DAffine2) -> RenderBoundingBox {
		match (bounds, effects.and_then(|effects| masks::masked_extent(effects, placement))) {
			(RenderBoundingBox::Infinite, Some(extent)) => RenderBoundingBox::Rectangle(extent),
			(bounds, _) => bounds,
		}
	}
	fn combined(rows: impl Iterator<Item = RenderBoundingBox>) -> RenderBoundingBox {
		let mut combined = RenderBoundingBox::None;
		for bounds in rows {
			combined = match (combined, bounds) {
				(RenderBoundingBox::Infinite, _) | (_, RenderBoundingBox::Infinite) => return RenderBoundingBox::Infinite,
				(RenderBoundingBox::Rectangle(existing), RenderBoundingBox::Rectangle(bounds)) => RenderBoundingBox::Rectangle(Quad::combine_bounds(existing, bounds)),
				(RenderBoundingBox::None, bounds) | (bounds, RenderBoundingBox::None) => bounds,
			};
		}
		combined
	}
	// Each row of a list of edgeless content, confined by its own masks
	fn edgeless_rows<T>(list: &List<T>, transform: DAffine2) -> RenderBoundingBox {
		combined((0..list.len()).map(|index| {
			let placement = transform * list.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM, index);
			confined(RenderBoundingBox::Infinite, list.attribute::<Effects>(ATTR_EFFECTS, index), placement)
		}))
	}

	// A group's bounds as placed, or its frame's: its element's bounds in its own space, carried through the placement
	let group = |element: &Graphic, effects: Option<&Effects>, placement: DAffine2| {
		let framed = group_frames && effects.is_some_and(Effects::paint_across_frame);
		let bounds = match framed.then(|| drawn_bounding_box(element, DAffine2::IDENTITY)) {
			Some(RenderBoundingBox::Rectangle(local)) => RenderBoundingBox::Rectangle((placement * Quad::from_box(local)).bounding_box()),
			// Content without edges, or with nothing drawn, is so wherever it's placed
			Some(bounds) => bounds,
			None => drawn_bounding_box(element, placement),
		};
		confined(bounds, effects, placement)
	};

	let mut text_bounds = None;
	match graphic {
		Graphic::Text(item) => accumulate_text_item_bounds(ItemRef::Item(item), transform, true, &mut text_bounds),
		Graphic::TextList(list) => (0..list.len()).for_each(|index| accumulate_text_item_bounds(ItemRef::ListItem(list, index), transform, true, &mut text_bounds)),
		Graphic::Graphic(item) => {
			let placement = transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM);
			return group(item.element(), item.attribute::<Effects>(ATTR_EFFECTS), placement);
		}
		Graphic::GraphicList(list) => {
			return combined((0..list.len()).filter_map(|index| {
				let placement = transform * list.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM, index);
				Some(group(list.element(index)?, list.attribute::<Effects>(ATTR_EFFECTS, index), placement))
			}));
		}
		Graphic::Color(item) => {
			let placement = transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM);
			return confined(graphic.bounding_box(transform, true), item.attribute::<Effects>(ATTR_EFFECTS), placement);
		}
		Graphic::Gradient(item) => {
			let placement = transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM);
			return confined(graphic.bounding_box(transform, true), item.attribute::<Effects>(ATTR_EFFECTS), placement);
		}
		Graphic::ColorList(list) => return edgeless_rows(list, transform),
		Graphic::GradientList(list) => return edgeless_rows(list, transform),
		other => return other.bounding_box(transform, true),
	}

	match text_bounds {
		Some(bounds) => RenderBoundingBox::Rectangle(bounds),
		None => RenderBoundingBox::None,
	}
}

/// One glyph run's characters for SVG `<text>`, each placed where the layout put its cluster so viewers don't lay the text out again.
struct SvgTextRun {
	font: peniko::FontData,
	/// The font's own family name, which viewers that can't load embedded fonts fall back to finding installed.
	family_name: Option<String>,
	font_size: f32,
	baseline: f32,
	/// The tangent of the faux-italic skew around the baseline.
	tilt_tan: f64,
	characters: String,
	x_positions: Vec<f32>,
}

impl SvgTextRun {
	/// The run's characters with their positions, or `None` if its font can't be embedded to draw it as laid out:
	/// one face of a font collection, an instance of a variable font, or a synthesized bold.
	fn new(glyph_run: &parley::GlyphRun<'_, ()>, text: &str, x_offset: f32, space_extra: f32, tilt_tan: f64) -> Option<Self> {
		let run = glyph_run.run();
		let font = run.font();
		let default_instance = run.normalized_coords().iter().all(|coord| coord.to_bits() == 0);
		if font.index != 0 || !default_instance || run.synthesis().embolden() {
			return None;
		}

		// Clusters map to characters only while the glyph run spans its whole run, as it does for text in one style
		if (glyph_run.advance() - run.advance()).abs() > 1e-3 {
			return None;
		}

		let mut clusters = Vec::new();
		let mut cluster_x = glyph_run.offset() + x_offset;
		for cluster in run.visual_clusters() {
			clusters.push((cluster.text_range(), cluster_x));
			cluster_x += cluster.advance();
			if space_extra != 0. && cluster.is_space_or_nbsp() {
				cluster_x += space_extra;
			}
		}

		// Characters are listed in reading order, and those after the first of a cluster (like in a ligature) share its position
		clusters.sort_by_key(|(range, _)| range.start);
		let mut characters = String::new();
		let mut x_positions = Vec::new();
		for (range, x) in clusters {
			for character in text.get(range).unwrap_or_default().chars().filter(|character| !character.is_control()) {
				characters.push(character);
				x_positions.push(x);
			}
		}

		let font_ref = SkrifaFontRef::from_index(font.data.as_ref(), font.index).ok();
		let family_name = font_ref.and_then(|font_ref| {
			let names = |id| font_ref.localized_strings(id).english_or_first().map(|name| name.to_string());
			names(skrifa::string::StringId::TYPOGRAPHIC_FAMILY_NAME).or_else(|| names(skrifa::string::StringId::FAMILY_NAME))
		});

		Some(Self {
			font: font.clone(),
			family_name,
			font_size: run.font_size(),
			baseline: glyph_run.baseline(),
			tilt_tan: tilt_tan + synthesized_tilt_tan(run),
			characters,
			x_positions,
		})
	}

	/// The `<text>` element drawing the run with its embedded font, given the paint and stroke attributes it draws with.
	fn markup(&self, paint_attributes: &str) -> String {
		let x_positions = self.x_positions.iter().map(|x| ((*x as f64 * 1000.).round() / 1000.).to_string()).collect::<Vec<_>>().join(" ");

		// Skewed around the baseline, so glyph tops lean right as the outlines' faux italics do
		let skew = match self.tilt_tan {
			0. => String::new(),
			tilt_tan => {
				let skew = DAffine2::from_cols_array(&[1., 0., -tilt_tan, 1., tilt_tan * self.baseline as f64, 0.]);
				format!(r#" transform="{}""#, format_transform_matrix(skew))
			}
		};

		let mut font_family = embedded_font_family(&self.font);
		if let Some(family_name) = &self.family_name {
			let family_name: String = family_name.chars().filter(|character| !matches!(character, '\'' | '"' | '<' | '>' | '&' | '\\')).collect();
			let _ = write!(font_family, ", '{family_name}'");
		}

		format!(
			r#"<text font-family="{font_family}" font-size="{}" x="{x_positions}" y="{}"{skew} xml:space="preserve"{paint_attributes}>{}</text>"#,
			self.font_size,
			self.baseline,
			escape_xml_text(&self.characters),
		)
	}
}

/// The family name an embedded font is known by in an SVG document.
fn embedded_font_family(font: &peniko::FontData) -> String {
	format!("graphite-font-{}", font.data.id())
}

/// Adds an `@font-face` rule to `svg_defs` holding the whole font file, under its [`embedded_font_family`] name.
fn write_embedded_font(svg_defs: &mut String, font: &peniko::FontData) {
	use base64::Engine;

	let data = font.data.data();
	let (media_type, format) = match data.get(..4) {
		Some(b"OTTO") => ("font/otf", "opentype"),
		Some(b"wOFF") => ("font/woff", "woff"),
		Some(b"wOF2") => ("font/woff2", "woff2"),
		_ => ("font/ttf", "truetype"),
	};
	let encoded = base64::engine::general_purpose::STANDARD.encode(data);

	let _ = write!(
		svg_defs,
		r#"<style>@font-face{{font-family:"{}";src:url(data:{media_type};base64,{encoded}) format("{format}")}}</style>"#,
		embedded_font_family(font)
	);
}

/// Escapes the characters that would otherwise be read as markup in an XML text node.
fn escape_xml_text(text: &str) -> String {
	text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Emits one item of text content as SVG `<text>` with its fonts embedded, returning whether it could draw it exactly as its outlines would.
fn render_text_item_as_svg_text(item: ItemRef<'_, String>, render: &mut SvgRender, render_params: &RenderParams) -> bool {
	let Some(text) = item.element() else { return false };
	let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);

	with_text_paints(item, render_params, item_transform, |paints| {
		if matches!(render_params.render_mode, RenderMode::Outline) || !paints.draw_natively() {
			return false;
		}

		// A paint SVG only approximates takes the GPU's image of the item, which its outlines go through as vector content
		let approximates = |paint: &Graphic| svg_only_approximates(paint) || svg_paint_needs_the_gpu(paint, render, item_transform, render_params);
		if paints.fill_paint.is_some_and(approximates) || (paints.stroke.is_some() && paints.stroke_paint.is_some_and(approximates)) {
			return false;
		}

		// A translucent paint is given to its glyphs as a group, so it stays even where they overlap. One text element can't group its fill apart from its stroke.
		let drawn = |paint: Option<&'_ Graphic>| paint_kind(paint) != PaintKind::Nothing;
		let both_drawn = drawn(paints.fill_paint) && paints.stroke.is_some() && drawn(paints.stroke_paint);
		let translucent_color = |paint: Option<&Graphic>| paint.and_then(|paint| solid_paint_color(paint, render_params.for_mask)).filter(|color| color.a() < 1.);
		let (translucent_fill, translucent_stroke) = (translucent_color(paints.fill_paint), translucent_color(paints.stroke_paint.filter(|_| paints.stroke.is_some())));
		let paint_opacity = translucent_fill.or(translucent_stroke).map_or(1., |color| color.a());
		if paint_opacity < 1. && both_drawn {
			return false;
		}
		let opaque_paint = |color: Color| Graphic::ColorList(List::new_from_element(color.with_alpha(1.)));
		let (opaque_fill, opaque_stroke) = (translucent_fill.map(opaque_paint), translucent_stroke.map(opaque_paint));
		let (fill_paint, stroke_paint) = (opaque_fill.as_ref().or(paints.fill_paint), opaque_stroke.as_ref().or(paints.stroke_paint));

		let (font, typesetting) = text_item_typesetting(item);
		let Some((runs, layout_size)) = text_nodes::TextContext::with_thread_local(|ctx| {
			let layout = ctx.layout_text(text, &font, typesetting)?;
			let tilt_tan = typesetting.letter_tilt.to_radians().tan();

			let mut runs = Some(Vec::new());
			text_nodes::for_each_styled_glyph_run(&layout, text, typesetting, |glyph_run, x_offset, space_extra| {
				let run = SvgTextRun::new(glyph_run, text, x_offset, space_extra, tilt_tan);
				runs = runs.take().zip(run).map(|(mut runs, run)| {
					runs.push(run);
					runs
				});
			});

			let alignment_width = typesetting.max_width.unwrap_or(layout.full_width() as f64);
			Some((runs?, DVec2::new(alignment_width, layout.height() as f64)))
		}) else {
			return false;
		};

		for run in &runs {
			if render.embedded_fonts.insert(run.font.data.id()) {
				write_embedded_font(&mut render.svg_defs, &run.font);
			}
		}

		let padding = DVec2::splat(paints.reach(typesetting.font_size));
		let layout_bounds = RenderBoundingBox::Rectangle((item_transform * Quad::from_box([-padding, layout_size + padding])).bounding_box());
		let compositing = &paints.compositing;
		let blend_mode: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);

		let (deferred, compositing) = start_deferred_markup(render, render_params, compositing, || layout_bounds, true, 0.);
		let filters = compositing.svg_filters(render, render_params, || layout_bounds, |keeps| Graphic::Text(effects_content(item, text.clone(), keeps)));
		let filtered = filters.is_some();

		render_svg_through_filters(render, filters, compositing.opacity, |render| {
			// The text sits in its layout space inside the group placing it, which its paints are placed relative to
			let bounds = DAffine2::from_scale(layout_size);
			let paint = |paint: Option<&Graphic>, render: &mut SvgRender, render_params: &RenderParams, target: PaintTarget| match paint {
				Some(paint) => paint.render(render, item_transform, item_transform, DAffine2::IDENTITY, bounds, render_params, target),
				None => format!(r#" {}="none""#, target.paint_attr()),
			};

			let mut paint_attributes = paint(fill_paint, render, render_params, PaintTarget::Fill);
			if let Some(local_stroke) = paints.local_stroke()
				&& stroke_paint.is_some()
			{
				let stroke_render_params = RenderParams {
					stroke_below: paints.stroke_below,
					..render_params.clone()
				};
				let shape = local_stroke.render(render, item_transform, item_transform, DAffine2::IDENTITY, bounds, &stroke_render_params, PaintTarget::Stroke);
				paint_attributes.push_str(&shape);
				paint_attributes.push_str(&paint(stroke_paint, render, &stroke_render_params, PaintTarget::Stroke));
			}

			render.parent_tag(
				"g",
				|attributes| {
					let matrix = format_transform_matrix(item_transform);
					if !matrix.is_empty() {
						attributes.push("transform", matrix);
					}
					if filtered {
						return;
					}

					let opacity = compositing.opacity_without_effects();
					if opacity < 1. {
						attributes.push("opacity", opacity.to_string());
					}
					if blend_mode != BlendMode::default() {
						attributes.push("style", blend_mode.render());
					}
				},
				|render| {
					let write_runs = |render: &mut SvgRender| {
						for run in runs.iter().filter(|run| !run.characters.is_empty()) {
							render.leaf_node(run.markup(&paint_attributes));
						}
					};
					match paint_opacity < 1. {
						true => render.parent_tag("g", |attributes| attributes.push("opacity", ((paint_opacity * 1000.).round() / 1000.).to_string()), write_runs),
						false => write_runs(render),
					}
				},
			);
		});

		finish_deferred_markup(render, deferred, render_params, blend_mode, || Graphic::Text(without_opacity_and_blend_mode(item, text.clone())));

		true
	})
}

/// Emits one item of text content as SVG, as text with its fonts embedded where the render keeps it, else as its outlines.
fn render_text_item_svg(item: ItemRef<'_, String>, render: &mut SvgRender, render_params: &RenderParams) {
	let Some(text) = item.element() else { return };
	if text.is_empty() {
		return;
	}

	if render_params.embed_fonts && render_text_item_as_svg_text(item, render, render_params) {
		return;
	}

	// The vector renderer carries out every paint and stroke as SVG
	if let Some(vectors) = text_item_as_vectors(item) {
		vectors.render_svg(render, render_params);
	}
}

/// The paints a text item draws with, resolved like a vector item's appearance.
struct TextPaints<'a> {
	/// The item's compositing, without the adjustments folded into its solid paints.
	compositing: ItemCompositing<'a>,
	fill_paint: Option<&'a Graphic>,
	stroke_paint: Option<&'a Graphic>,
	/// The stroke, if it draws anything.
	stroke: Option<graphic_types::vector_types::vector::style::Stroke>,
	stroke_below: bool,
	/// The uniform scale from the text's layout space to its stroke's space, or `None` if that space stretches or skews.
	stroke_scale: Option<f64>,
	/// Whether the transparency of either paint varies (see [`paint_transparency_varies`]).
	transparency_varies: bool,
}

impl TextPaints<'_> {
	/// Whether native glyph runs (or SVG text) can draw these paints exactly as the text's outlines would.
	fn draw_natively(&self) -> bool {
		!self.transparency_varies && draws_natively(paint_kind(self.fill_paint), self.stroke.as_ref(), paint_kind(self.stroke_paint), self.stroke_scale)
	}

	/// How far the paints can reach past the text's layout box, in its layout space: the font size, since glyphs can overhang the box, and the stroke around them.
	fn reach(&self, font_size: f64) -> f64 {
		font_size + self.local_stroke().map_or(0., |stroke| stroke.max_aabb_inflation(true))
	}

	/// The stroke style in the text's layout space, whose width and dashes are measured in the stroke's own space.
	fn local_stroke(&self) -> Option<graphic_types::vector_types::vector::style::Stroke> {
		let (stroke, scale) = self.stroke.as_ref().zip(self.stroke_scale)?;

		let mut local_stroke = stroke.clone();
		local_stroke.weight /= scale;
		local_stroke.dash_lengths.iter_mut().for_each(|length| *length /= scale);
		local_stroke.dash_offset /= scale;
		Some(local_stroke)
	}
}

/// Calls `draw` with the paints of a text item placed by `content_transform`, whose own declared appearance wins over one cascading down from an ancestor.
fn with_text_paints<R>(item: ItemRef<'_, String>, render_params: &RenderParams, content_transform: DAffine2, draw: impl FnOnce(TextPaints) -> R) -> R {
	let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let compositing = item.compositing(render_params, content_transform);

	let own_appearance = item.attribute::<Appearance>(ATTR_APPEARANCE).and_then(Appearance::declared);
	let appearance = own_appearance.or(render_params.inherited_appearance.as_ref());
	let FillAndStroke {
		stroke,
		fill_paint,
		stroke_paint,
		stroke_below,
	} = appearance.map(Appearance::fill_and_stroke).unwrap_or_default();
	let stroke = stroke.filter(|stroke| stroke.has_renderable_stroke());

	// Solid paints take leading adjustments into their colors rather than through an effects group
	let folded = compositing.fold_into_solid_paints(fill_paint, stroke_paint, stroke.is_some(), render_params.for_mask);
	let (fill_paint, stroke_paint, compositing) = match &folded {
		Some(folded) => (folded.fill.as_ref(), folded.stroke.as_ref(), compositing.with_remaining_effects(&folded.remaining_effects)),
		None => (fill_paint, stroke_paint, compositing),
	};

	// A cascaded coverage records its stroke space in the ancestor's coordinates, so this item authors its own
	let stroke_space = (stroke.as_ref())
		.map(|stroke| if own_appearance.is_some() { stroke.transform } else { item_transform })
		.filter(|transform| transform_is_invertible(*transform))
		.unwrap_or(content_transform);

	let drawn_paints = [fill_paint, stroke_paint.filter(|_| stroke.is_some())];
	let transparency_varies = drawn_paints.into_iter().flatten().any(|paint| paint_transparency_varies(paint, render_params.for_mask));

	draw(TextPaints {
		compositing,
		fill_paint,
		stroke_paint,
		stroke,
		stroke_below,
		stroke_scale: similarity_scale(stroke_space),
		transparency_varies,
	})
}

/// Draws one item of text content into the Vello scene, as native glyph runs where they can draw its appearance, else as its outlines.
fn render_text_item_to_vello(item: ItemRef<'_, String>, scene: &mut VelloSceneBuilder, transform: DAffine2, render_params: &RenderParams) {
	let Some(text) = item.element() else { return };
	if text.is_empty() {
		return;
	}

	let multiplied_transform = transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM);
	let outline_mode = matches!(render_params.render_mode, RenderMode::Outline);

	with_text_paints(item, render_params, multiplied_transform, |paints| {
		if !scene.can_draw_glyphs() || !(outline_mode || paints.draw_natively()) {
			if let Some(vectors) = text_item_as_vectors(item) {
				vectors.render_to_vello(scene, transform, render_params);
			}
			return;
		}

		let (font, typesetting) = text_item_typesetting(item);
		let Some((runs, layout_size)) = text_nodes::TextContext::with_thread_local(|ctx| {
			let layout = ctx.layout_text(text, &font, typesetting)?;
			let tilt_tan = typesetting.letter_tilt.to_radians().tan();

			let mut runs = Vec::new();
			text_nodes::for_each_styled_glyph_run(&layout, text, typesetting, |glyph_run, x_offset, space_extra| {
				runs.push(NativeGlyphRun::new(glyph_run, x_offset, space_extra, tilt_tan));
			});

			let alignment_width = typesetting.max_width.unwrap_or(layout.full_width() as f64);
			Some((runs, DVec2::new(alignment_width, layout.height() as f64)))
		}) else {
			return;
		};

		let affine = Affine::new(multiplied_transform.to_cols_array());
		let padding = paints.reach(typesetting.font_size);
		let layout_bounds = [DVec2::splat(-padding), layout_size + padding];
		let transformed_bounds = affine.transform_rect_bbox(kurbo::Rect::new(layout_bounds[0].x, layout_bounds[0].y, layout_bounds[1].x, layout_bounds[1].y));

		let compositing = &paints.compositing;
		let blend_mode: BlendMode = item.attribute_cloned_or_default(ATTR_BLEND_MODE);
		let needs_layer = !compositing.effects_draw_compositing() && (compositing.opacity < 1. || blend_mode != BlendMode::default());
		if needs_layer {
			let blending = peniko::BlendMode::new(blend_mode.to_peniko(), peniko::Compose::SrcOver);
			let corners = [DVec2::new(transformed_bounds.x0, transformed_bounds.y0), DVec2::new(transformed_bounds.x1, transformed_bounds.y1)];
			let reach = compositing.reach_around(corners, 0.);
			scene.push_layer(
				peniko::Fill::NonZero,
				blending,
				compositing.opacity,
				kurbo::Affine::IDENTITY,
				&transformed_bounds.inflate(reach.x, reach.y),
			);
		}

		// Glyphs are drawn in the text's layout space, so their brushes are placed relative to the whole transform
		let brush_for = |paint: Option<&Graphic>| paint.map_or(PaintBrush::Nothing, |paint| paint_brush(paint, multiplied_transform, multiplied_transform, render_params.for_mask));
		let (fill_brush, fill_opacity) = brush_for(paints.fill_paint).split_opacity();
		let (stroke_brush, stroke_opacity) = brush_for(paints.stroke_paint).split_opacity();
		let local_stroke = paints.local_stroke().map(|stroke| to_kurbo_stroke(&stroke));

		compositing.draw_with_effects(
			scene,
			transform,
			render_params,
			|| rect_bounds(transformed_bounds),
			|| Some(frame_of_bounds(layout_bounds, multiplied_transform)),
			0.,
			|scene| {
				if outline_mode {
					let (outline_stroke, outline_color) = get_outline_styles(render_params);
					runs.iter().for_each(|run| run.draw(scene, GlyphPaintMode::Stroke(&outline_stroke), affine, outline_color.into(), None));
					return;
				}

				// A translucent paint is given to its glyphs as a group, so it stays even where they overlap
				let draw_glyphs = |scene: &mut VelloSceneBuilder, mode: GlyphPaintMode, brush: &PaintBrush, opacity: f32| {
					let translucent = opacity < 1.;
					if translucent {
						scene.push_layer(peniko::Fill::NonZero, peniko::Mix::Normal, opacity, kurbo::Affine::IDENTITY, &transformed_bounds);
					}
					brush.draw(scene, |scene, brush, brush_transform| {
						runs.iter().for_each(|run| run.draw(scene, mode, affine, brush, brush_transform));
					});
					if translucent {
						scene.pop_layer();
					}
				};
				let draw_fill = |scene: &mut VelloSceneBuilder| draw_glyphs(scene, GlyphPaintMode::Fill, &fill_brush, fill_opacity);
				let draw_stroke = |scene: &mut VelloSceneBuilder| {
					let Some(local_stroke) = &local_stroke else { return };
					draw_glyphs(scene, GlyphPaintMode::Stroke(local_stroke), &stroke_brush, stroke_opacity);
				};

				if paints.stroke_below {
					draw_stroke(scene);
					draw_fill(scene);
				} else {
					draw_fill(scene);
					draw_stroke(scene);
				}
			},
		);

		if needs_layer {
			scene.pop_layer();
		}
	});
}

/// One item of text content as its outlines, carrying the text item's attributes so they render like it as vector content.
fn text_item_as_vectors(item: ItemRef<'_, String>) -> Option<List<Vector>> {
	let text = item.element()?;

	match text_nodes::shape_text_item(&Item::from_parts(text.clone(), item.clone_item_attributes()), false) {
		Ok(vectors) => Some(vectors),
		Err(error) => {
			log::warn!("Text can't be drawn as outlines: {error}");
			None
		}
	}
}

/// The metadata pass over a run of text items. Click targets are baked relative to the first item's transform,
/// which `Graphic::collect_metadata` records as `local_transforms[element_id]`.
fn collect_text_items_metadata<'a>(
	items: impl Iterator<Item = ItemRef<'a, String>>,
	metadata: &mut RenderMetadata,
	footprint: Footprint,
	caller_element_id: Option<NodeId>,
	inherited_appearance: Option<&Appearance>,
) {
	let mut item_zero_transform = None;

	let mut accumulated_click_targets: HashMap<NodeId, Vec<Arc<ClickTarget>>> = HashMap::new();
	let mut accumulated_outlines: HashMap<NodeId, Vec<Arc<ClickTarget>>> = HashMap::new();

	for item in items {
		// The first item's transform is the reference all targets bake against
		let item_zero_transform = *item_zero_transform.get_or_insert_with(|| item.attribute_cloned_or_default(ATTR_TRANSFORM));

		let Some(element_id) = caller_element_id.or(item.layer()) else { continue };

		// When recovering element_id from the item's tag (caller passed None), also store the transform metadata.
		if caller_element_id.is_none() {
			metadata.upstream_footprints.entry(element_id).or_insert(footprint);
			metadata.local_transforms.entry(element_id).or_insert(item_zero_transform);
		}

		let Some((size, item_transform)) = text_item_size_and_transform(item) else { continue };
		let item_to_item_zero = transform_relative_to(item_zero_transform, item_transform);

		let TextTargets { click_targets, outlines } = text_item_targets(item, inherited_appearance, size, item_to_item_zero);
		accumulated_click_targets.entry(element_id).or_default().extend(click_targets.into_iter().map(Arc::new));
		accumulated_outlines.entry(element_id).or_default().extend(outlines.into_iter().map(Arc::new));

		// Surfaced like the outlines' `editor:text_frame` so tools treat the layer as text, with the first item's frame for the Text tool's drag cage
		metadata.text_frames.entry(element_id).or_insert(item_to_item_zero * DAffine2::from_scale(size));
	}

	for (element_id, targets) in accumulated_click_targets {
		metadata.click_targets.insert(element_id, targets);
	}
	for (element_id, targets) in accumulated_outlines {
		metadata.outlines.insert(element_id, targets);
	}
}

/// Where a text item is clicked, and the outlines it's drawn with when selected.
struct TextTargets {
	click_targets: Vec<ClickTarget>,
	outlines: Vec<ClickTarget>,
}

/// The targets of a text item laid out in a box of `size` that `transform` places, the same as its letters have as vector content.
/// Empty text, or text its font can't shape, is clicked and outlined by its box.
fn text_item_targets(item: ItemRef<'_, String>, inherited_appearance: Option<&Appearance>, size: DVec2, transform: DAffine2) -> TextTargets {
	let appearance = Appearance::cascade(item.attribute::<Appearance>(ATTR_APPEARANCE), inherited_appearance);
	let (mut click_targets, mut outlines) = (Vec::new(), Vec::new());

	let letters = text_item_as_vectors(item).unwrap_or_default();
	for index in 0..letters.len() {
		let letters = ItemRef::ListItem(&letters, index);
		extend_click_targets_from_vector(&mut click_targets, appearance, letters, transform);
		extend_outline_targets_from_vector(&mut outlines, appearance, letters, transform);
	}

	let layout_box = || {
		let mut target = ClickTarget::new_with_path(rectangle_path(DVec2::ZERO, size), 0.);
		target.apply_transform(transform);
		vec![target]
	};
	TextTargets {
		click_targets: if click_targets.is_empty() { layout_box() } else { click_targets },
		outlines: if outlines.is_empty() { layout_box() } else { outlines },
	}
}

/// Collects the click targets of one text item's letters.
fn add_text_item_click_targets(item: ItemRef<'_, String>, click_targets: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
	let Some((size, transform)) = text_item_size_and_transform(item) else { return };
	click_targets.extend(text_item_targets(item, inherited_appearance, size, transform).click_targets);
}

/// Collects one text item's letters as outline targets.
fn add_text_item_outline_targets(item: ItemRef<'_, String>, outlines: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
	let Some((size, transform)) = text_item_size_and_transform(item) else { return };
	outlines.extend(text_item_targets(item, inherited_appearance, size, transform).outlines);
}

impl Render for List<String> {
	fn render_svg(&self, render: &mut SvgRender, render_params: &RenderParams) {
		render_list_items_svg(self, render, render_params, |index, render| render_text_item_svg(ItemRef::ListItem(self, index), render, render_params));
	}

	fn render_to_vello(&self, scene: &mut VelloSceneBuilder, transform: DAffine2, render_params: &RenderParams) {
		for index in 0..self.len() {
			render_text_item_to_vello(ItemRef::ListItem(self, index), scene, transform, render_params);
		}
	}

	fn collect_metadata(&self, metadata: &mut RenderMetadata, footprint: Footprint, caller_element_id: Option<NodeId>, inherited_appearance: Option<&Appearance>) {
		collect_text_items_metadata(
			(0..self.len()).map(|index| ItemRef::ListItem(self, index)),
			metadata,
			footprint,
			caller_element_id,
			inherited_appearance,
		);
	}

	fn add_upstream_click_targets(&self, click_targets: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			add_text_item_click_targets(ItemRef::ListItem(self, index), click_targets, inherited_appearance);
		}
	}

	fn add_upstream_outline_targets(&self, outlines: &mut Vec<ClickTarget>, inherited_appearance: Option<&Appearance>) {
		for index in 0..self.len() {
			add_text_item_outline_targets(ItemRef::ListItem(self, index), outlines, inherited_appearance);
		}
	}
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SvgSegment {
	Slice(&'static str),
	String(String),
	/// Markup showing what lies beneath content reading it, or referencing a mask that does, which copies of what lies beneath can leave out.
	Backdrop(String),
}

impl From<String> for SvgSegment {
	fn from(value: String) -> Self {
		Self::String(value)
	}
}

impl From<&'static str> for SvgSegment {
	fn from(value: &'static str) -> Self {
		Self::Slice(value)
	}
}

impl SvgSegment {
	pub fn as_str(&self) -> &str {
		match self {
			Self::Slice(text) => text,
			Self::String(text) | Self::Backdrop(text) => text,
		}
	}
}

pub trait RenderSvgSegmentList {
	fn to_svg_string(&self) -> String;
}

impl RenderSvgSegmentList for Vec<SvgSegment> {
	fn to_svg_string(&self) -> String {
		let mut result = String::new();
		for segment in self.iter() {
			result.push_str(segment.as_str());
		}
		result
	}
}

pub struct SvgRenderAttrs<'a>(&'a mut SvgRender);

impl SvgRenderAttrs<'_> {
	pub fn push_complex(&mut self, name: impl Into<SvgSegment>, value: impl FnOnce(&mut SvgRender)) {
		self.0.svg.push(" ".into());
		self.0.svg.push(name.into());
		self.0.svg.push("=\"".into());
		value(self.0);
		self.0.svg.push("\"".into());
	}
	pub fn push(&mut self, name: impl Into<SvgSegment>, value: impl Into<SvgSegment>) {
		let (name, value) = (name.into(), value.into());
		if svg_backdrop::isolates(name.as_str(), value.as_str()) {
			self.0.open_groups.opening_isolates = true;
		}
		if name.as_str() == "clip-path" {
			self.0.open_groups.opening_clip_path = Some(value.as_str().to_string());
		}
		self.push_complex(name, move |renderer| renderer.svg.push(value));
	}
	/// Pushes an attribute holding a copy of what lies beneath, as one segment that copies of what lies beneath can leave out (see [`SvgSegment::Backdrop`]).
	pub fn push_backdrop(&mut self, name: &str, value: &str) {
		if svg_backdrop::isolates(name, value) {
			self.0.open_groups.opening_isolates = true;
		}
		self.0.svg.push(SvgSegment::Backdrop(format!(r#" {name}="{value}""#)));
	}
	pub fn push_val(&mut self, value: impl Into<SvgSegment>) {
		self.0.svg.push(value.into());
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use vector_types::gradient::{GradientModel, GradientSpace};

	#[test]
	fn stacked_paint_colors_composite_in_straight_alpha() {
		// A half-transparent red over an opaque blue lands halfway between the two
		let mut list = List::new();
		list.push(Item::new_from_element(Color::from_rgbaf32_unchecked(0., 0., 1., 1.)));
		list.push(Item::new_from_element(Color::from_rgbaf32_unchecked(1., 0., 0., 0.5)));

		let composited = composite_paint_colors(&list, false).expect("a non-empty paint list composites to a color");

		assert!((composited.r() - 0.5).abs() < 1e-5, "red was {}", composited.r());
		assert!((composited.g() - 0.).abs() < 1e-5, "green was {}", composited.g());
		assert!((composited.b() - 0.5).abs() < 1e-5, "blue was {}", composited.b());
		assert!((composited.a() - 1.).abs() < 1e-5, "alpha was {}", composited.a());
	}

	#[test]
	fn stacked_paint_blending_interpolates_by_backdrop_coverage() {
		// Multiply over half-covering black only half-multiplies the red
		let mut list = List::new();
		list.push(Item::new_from_element(Color::from_rgbaf32_unchecked(0., 0., 0., 0.5)));
		list.push(Item::new_from_element(Color::from_rgbaf32_unchecked(1., 0., 0., 1.)).with_attribute(ATTR_BLEND_MODE, BlendMode::Multiply));

		let composited = composite_paint_colors(&list, false).expect("a non-empty paint list composites to a color");

		assert!((composited.r() - 0.5).abs() < 1e-5, "red was {}", composited.r());
		assert!((composited.a() - 1.).abs() < 1e-5, "alpha was {}", composited.a());

		// Multiply over no backdrop at all leaves the source color untouched
		let mut list = List::new();
		list.push(Item::new_from_element(Color::TRANSPARENT));
		list.push(Item::new_from_element(Color::from_rgbaf32_unchecked(1., 0., 0., 1.)).with_attribute(ATTR_BLEND_MODE, BlendMode::Multiply));

		let composited = composite_paint_colors(&list, false).expect("a non-empty paint list composites to a color");

		assert!((composited.r() - 1.).abs() < 1e-5, "red was {}", composited.r());
		assert!((composited.a() - 1.).abs() < 1e-5, "alpha was {}", composited.a());
	}

	#[test]
	fn spread_adjusted_samples_wraps_clear_in_transparent_guards() {
		let gradient = Gradient::from(vec![Color::BLACK, Color::WHITE]);
		let settings = |spread| GradientSettings {
			spread,
			space: GradientSpace::RgbGamma,
			..Default::default()
		};

		// Other spreads pass the samples through unchanged
		let samples = spread_adjusted_samples(&gradient, settings(GradientSpread::Repeat), true);
		assert_eq!(samples, gradient.interpolated_samples(settings(GradientSpread::Pad)));

		// The guards share the range ends' exact offsets, ordered so the pad extension resolves to the transparent outer stops
		let samples = spread_adjusted_samples(&gradient, settings(GradientSpread::Clear), true);
		assert_eq!(
			samples,
			vec![(0., Color::TRANSPARENT, None), (0., Color::BLACK, None), (1., Color::WHITE, None), (1., Color::TRANSPARENT, None)]
		);

		// A radial has no guard below the center
		let samples = spread_adjusted_samples(&gradient, settings(GradientSpread::Clear), GradientShape::Radial.reaches_before_start());
		assert_eq!(samples, vec![(0., Color::BLACK, None), (1., Color::WHITE, None), (1., Color::TRANSPARENT, None)]);
	}

	#[test]
	fn spread_adjusted_samples_keeps_a_stopless_clear_gradient_black_inside_the_range() {
		let samples = spread_adjusted_samples(
			&Gradient::from(Vec::new()),
			GradientSettings {
				spread: GradientSpread::Clear,
				space: GradientSpace::RgbGamma,
				..Default::default()
			},
			true,
		);
		let colors: Vec<Color> = samples.iter().map(|&(_, color, _)| color).collect();
		assert_eq!(colors, vec![Color::TRANSPARENT, Color::BLACK, Color::BLACK, Color::TRANSPARENT]);
	}

	#[test]
	fn text_draws_natively_unless_its_paint_or_stroke_needs_outlines() {
		use graphic_types::vector_types::vector::style::Stroke;

		let centered = Stroke { weight: 2., ..Default::default() };
		let (nothing, brush, clipped) = (PaintKind::Nothing, PaintKind::Brush, PaintKind::Clipped);

		// Brush paints and centered strokes in a uniformly scaled space draw as glyph runs
		assert!(draws_natively(brush, None, nothing, None));
		assert!(draws_natively(brush, Some(&centered), brush, Some(2.)));
		assert!(draws_natively(nothing, Some(&centered), brush, Some(1.)));

		// Clipped paints, aligned or dashed strokes, and stretched stroke spaces need the outlines
		assert!(!draws_natively(clipped, None, nothing, None));
		assert!(!draws_natively(brush, Some(&centered), clipped, Some(1.)));
		assert!(!draws_natively(brush, Some(&centered), brush, None));
		let inside = Stroke {
			align: StrokeAlign::Inside,
			..centered.clone()
		};
		assert!(!draws_natively(brush, Some(&inside), brush, Some(1.)));
		let dashed = Stroke {
			dash_lengths: vec![4., 2.],
			..centered.clone()
		};
		assert!(!draws_natively(brush, Some(&dashed), brush, Some(1.)));

		// A stroke that paints nothing never needs the outlines
		assert!(draws_natively(brush, Some(&inside), nothing, None));
	}

	/// Renders `text` into a standalone SVG document, as `<text>` with embedded fonts or as glyph outlines.
	fn text_svg_document(text: &List<String>, embed_fonts: bool) -> String {
		let mut render = SvgRender::new();
		let render_params = RenderParams {
			for_export: true,
			embed_fonts,
			..Default::default()
		};
		text.render_svg(&mut render, &render_params);
		render.wrap_with_transform(DAffine2::IDENTITY, Some(DVec2::new(400., 200.)));
		render.svg.to_svg_string()
	}

	fn black_fill() -> Appearance {
		Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::BLACK)))
	}

	/// The bounds of the ink an SVG document draws, laying out its text with the fallback font.
	fn drawn_svg_bounds(svg: &str) -> [f32; 4] {
		// Text reports its line box as its bounds, so its glyphs' paths are measured instead
		fn ink_bounds(group: &usvg::Group, bounds: &mut [f32; 4]) {
			for node in group.children() {
				match node {
					usvg::Node::Group(group) => ink_bounds(group, bounds),
					usvg::Node::Text(text) => ink_bounds(text.flattened(), bounds),
					usvg::Node::Path(path) if path.fill().is_none() && path.stroke().is_none() => {}
					usvg::Node::Path(path) => {
						let path_bounds = path.abs_bounding_box();
						*bounds = [
							bounds[0].min(path_bounds.left()),
							bounds[1].min(path_bounds.top()),
							bounds[2].max(path_bounds.right()),
							bounds[3].max(path_bounds.bottom()),
						];
					}
					usvg::Node::Image(_) => {}
				}
			}
		}

		let mut options = usvg::Options::default();
		options.fontdb_mut().load_font_data(include_bytes!("../../../nodes/text/src/source-sans-pro-regular.ttf").to_vec());
		let tree = usvg::Tree::from_str(svg, &options).expect("the rendered SVG parses");

		let mut bounds = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
		ink_bounds(tree.root(), &mut bounds);
		bounds
	}

	#[test]
	fn exported_text_lays_out_like_its_outlines() {
		use core_types::{ATTR_FONT_SIZE, ATTR_LETTER_SPACING, ATTR_LETTER_TILT, ATTR_MAX_WIDTH, ATTR_TEXT_ALIGN};

		let styled = |text: &str| {
			Item::new_from_element(text.to_string())
				.with_attribute(ATTR_FONT_SIZE, 36.)
				.with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(10., 10.)))
				.with_attribute(ATTR_APPEARANCE, black_fill())
		};

		// Each case alone in its document, so the feature it covers decides the bounds compared
		let cases = [
			("tilted", styled("Tilted").with_attribute(ATTR_LETTER_TILT, 12.)),
			// A justified last line reaches the right edge only through the extra spacing of its space
			(
				"justified",
				styled("a b").with_attribute(ATTR_MAX_WIDTH, 300.).with_attribute(ATTR_TEXT_ALIGN, text_nodes::TextAlign::JustifyAll),
			),
			("letter spaced", styled("Spaced").with_attribute(ATTR_LETTER_SPACING, 9.)),
			("wrapped", styled("Wraps onto lines").with_attribute(ATTR_MAX_WIDTH, 120.)),
		];

		for (case, item) in cases {
			let text = List::new_from_item(item);
			let exported = text_svg_document(&text, true);
			assert!(exported.contains("<text "), "the {case} text is exported as text");

			let outlined = text_svg_document(&text, false);
			assert!(!outlined.contains("<text"), "other SVG renders draw text as outlines");

			let (text_bounds, outline_bounds) = (drawn_svg_bounds(&exported), drawn_svg_bounds(&outlined));
			for (text_edge, outline_edge) in text_bounds.iter().zip(outline_bounds) {
				assert!((text_edge - outline_edge).abs() < 0.5, "the {case} text spans {text_bounds:?} but its outlines span {outline_bounds:?}");
			}
		}
	}

	#[test]
	fn text_is_clicked_and_outlined_like_its_letters() {
		let layer = NodeId(1);
		fn metadata_of(content: &impl Render, layer: NodeId) -> RenderMetadata {
			let mut metadata = RenderMetadata::default();
			content.collect_metadata(&mut metadata, Footprint::default(), Some(layer), None);
			metadata
		}
		let bounds = |targets: &HashMap<NodeId, Vec<Arc<ClickTarget>>>| targets[&layer].iter().filter_map(|target| target.bounding_box()).reduce(Quad::combine_bounds).unwrap();
		let hits = |metadata: &RenderMetadata, point: DVec2| metadata.click_targets[&layer].iter().any(|target| target.intersect_point(point, DAffine2::IDENTITY));

		// The second line is short, leaving most of its width empty
		let text = Item::new_from_element("no caps\nno".to_string())
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(10., 10.)))
			.with_attribute(ATTR_APPEARANCE, black_fill());
		let letters = text_nodes::shape_text_item(&text, false).expect("the fallback font shapes the text");
		let (of_text, of_letters) = (metadata_of(&List::new_from_item(text), layer), metadata_of(&letters, layer));
		assert_eq!(bounds(&of_text.outlines), bounds(&of_letters.outlines));
		assert_eq!(bounds(&of_text.click_targets), bounds(&of_letters.click_targets));
		assert!(of_text.text_frames[&layer].abs_diff_eq(of_letters.text_frames[&layer], 1e-6));

		let frame = of_text.text_frames[&layer];
		for (corner, expected) in [(DVec2::new(0.1, 0.35), true), (DVec2::new(0.9, 0.85), false)] {
			let point = frame.transform_point2(corner);
			assert_eq!((hits(&of_text, point), hits(&of_letters, point)), (expected, expected), "clicking at {corner} of the text area");
		}

		// Spaces have no letters, so their whole area is clicked and outlined
		let spaces = Item::new_from_element("   ".to_string());
		let letters = text_nodes::shape_text_item(&spaces, false).expect("the fallback font shapes the text");
		for metadata in [metadata_of(&List::new_from_item(spaces), layer), metadata_of(&letters, layer)] {
			let area = (metadata.text_frames[&layer] * Quad::from_box([DVec2::ZERO, DVec2::ONE])).bounding_box();
			assert!(area[1].x > 1., "spaces take up room");
			assert_eq!((bounds(&metadata.click_targets), bounds(&metadata.outlines)), (area, area));
		}
	}

	#[test]
	fn text_without_an_appearance_draws_nothing() {
		let unpainted = Item::new_from_element("Unpainted".to_string());
		let painted = unpainted.clone().with_attribute(ATTR_APPEARANCE, black_fill());

		for embed_fonts in [true, false] {
			let draws_ink = |item: &Item<String>| drawn_svg_bounds(&text_svg_document(&List::new_from_item(item.clone()), embed_fonts))[0].is_finite();
			assert!(draws_ink(&painted), "filled text draws");
			assert!(!draws_ink(&unpainted), "text draws only what its appearance paints, like vector content");
		}
	}

	#[test]
	fn exported_text_embeds_each_font_once() {
		let mut text = List::new();
		text.push(Item::new_from_element("First".to_string()));
		text.push(Item::new_from_element("Second\nline".to_string()).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(0., 50.))));

		let exported = text_svg_document(&text, true);
		assert_eq!(exported.matches("<text ").count(), 3, "each line of each item is a text element");
		assert_eq!(exported.matches("@font-face").count(), 1, "the font both items share is embedded once");
		assert!(exported.contains("'Source Sans Pro'"), "the font's own family name is a fallback for viewers without embedded fonts");
	}

	#[test]
	fn exported_text_escapes_its_characters_and_carries_its_paints() {
		use graphic_types::appearance::{CoverPlacement, stamp_coverage};
		use graphic_types::vector_types::vector::style::Stroke;

		let mut item = Item::new_from_element("a<b & c".to_string()).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(2.)));
		let gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE])).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(50.)));
		stamp_coverage(&mut item, Coverage::new_fill(), Graphic::Gradient(gradient), CoverPlacement::Above);
		let stroke = Stroke { weight: 4., ..Default::default() };
		stamp_coverage(
			&mut item,
			Coverage::new_stroke(&stroke),
			Graphic::ColorList(List::new_from_element(Color::BLACK)),
			CoverPlacement::Above,
		);

		let exported = text_svg_document(&List::new_from_item(item), true);
		assert!(exported.contains(">a&lt;b &amp; c</text>"), "markup characters are escaped in {exported}");
		assert!(exported.contains(r#"fill="url(#"#), "the gradient fill is a paint server");
		// The stroke is 4 wide in the space the item's transform doubles, so it is 2 wide in the text's own space
		assert!(exported.contains(r#"stroke-width="2""#), "the stroke width is measured in the stroke's space in {exported}");

		// A dashed stroke can't be drawn exactly by viewers stroking each glyph, so the text keeps its outlines
		let mut dashed = Item::new_from_element("Dashed".to_string());
		let dashed_stroke = Stroke { dash_lengths: vec![3., 1.], ..stroke };
		stamp_coverage(
			&mut dashed,
			Coverage::new_stroke(&dashed_stroke),
			Graphic::ColorList(List::new_from_element(Color::BLACK)),
			CoverPlacement::Above,
		);
		assert!(!text_svg_document(&List::new_from_item(dashed), true).contains("<text"));
	}

	#[test]
	fn exported_translucent_text_fades_as_a_group() {
		use graphic_types::appearance::{CoverPlacement, stamp_coverage};
		use graphic_types::vector_types::vector::style::Stroke;

		let translucent = Graphic::ColorList(List::new_from_element(Color::BLACK.with_alpha(0.5)));
		let mut item = Item::new_from_element("Faded".to_string());
		stamp_coverage(&mut item, Coverage::new_fill(), translucent, CoverPlacement::Above);

		let exported = text_svg_document(&List::new_from_item(item.clone()), true);
		assert!(exported.contains("<text ") && exported.contains(r#"opacity="0.5""#), "the text stays text in {exported}");
		assert!(!exported.contains("fill-opacity"), "overlapping glyphs don't each fade in {exported}");

		// One text element can't fade its fill apart from its stroke, so the outlines draw both
		let stroke = Stroke { weight: 2., ..Default::default() };
		stamp_coverage(
			&mut item,
			Coverage::new_stroke(&stroke),
			Graphic::ColorList(List::new_from_element(Color::WHITE)),
			CoverPlacement::Above,
		);
		assert!(!text_svg_document(&List::new_from_item(item), true).contains("<text"));
	}

	#[test]
	fn similarity_scale_accepts_only_even_scales() {
		assert_eq!(
			similarity_scale(DAffine2::from_scale_angle_translation(DVec2::splat(3.), 0.7, DVec2::new(5., 1.))).map(|scale| (scale * 1e9).round()),
			Some(3e9)
		);
		assert_eq!(similarity_scale(DAffine2::from_scale(DVec2::new(2., 1.))), None);
		assert_eq!(similarity_scale(DAffine2::from_cols_array(&[1., 0., 0.5, 1., 0., 0.])), None);
	}

	#[test]
	fn canvas_images_are_halved_to_suit_the_canvas_image_scale() {
		use graphic_types::raster_types::PixelGrid;

		// An image placed at one pixel per document unit
		let image = Image::new(PixelGrid::new(64, 64, Color::WHITE));
		let list = List::new_from_item(Item::new_from_element(image).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(64.))));

		let halvings = |canvas_image_scale| {
			let mut render = SvgRender::new();
			list.render_svg(
				&mut render,
				&RenderParams {
					canvas_image_scale,
					..Default::default()
				},
			);
			render.image_data.values().map(|canvas_image| canvas_image.halvings).collect::<Vec<_>>()
		};

		// Zoomed out to a quarter, two halvings still cover each screen pixel
		assert_eq!(halvings(0.25), [2]);
		// Zoomed in, or without a scale as in thumbnails, the full resolution is sent
		assert_eq!(halvings(4.), [0]);
		assert_eq!(halvings(0.), [0]);
	}

	#[test]
	fn gradient_shapes_follow_their_curvatures() {
		let shape = |curvatures: Option<(f64, f64)>, model: GradientModel| {
			let mut item = Item::new_from_element(Gradient::from(Vec::new()));
			if let Some((start, end)) = curvatures {
				item.set_attribute(ATTR_GRADIENT_START_CURVATURE, start);
				item.set_attribute(ATTR_GRADIENT_END_CURVATURE, end);
			}
			if model != GradientModel::default() {
				item.set_attribute(ATTR_GRADIENT_MODEL, model);
			}
			gradient_shape(ItemRef::Item(&item))
		};

		// Absent curvatures are the linear form's, and either form's presets take the native path under either model
		for model in [GradientModel::Standard, GradientModel::Apollonian] {
			assert_eq!(shape(None, model), GradientShape::Linear);
			assert_eq!(shape(Some((0., 0.)), model), GradientShape::Linear);
			assert_eq!(shape(Some((-1., 0.5)), model), GradientShape::Radial);

			// A curvature wraps around, with 1 and 3 both being the end's own point like -1
			assert_eq!(shape(Some((1., 0.5)), model), GradientShape::Radial);
			assert_eq!(shape(Some((3., 0.5)), model), GradientShape::Radial);
		}
		assert!(matches!(shape(Some((0.5, 0.25)), GradientModel::Standard), GradientShape::Standard(GradientStandard::Cone(_))));
		assert!(matches!(shape(Some((0.5, 0.25)), GradientModel::Apollonian), GradientShape::Apollonian(_)));
	}

	/// The markup an endless gradient renders as in SVG, its defs then its elements, with each ID numbered by its order of appearance.
	fn gradient_svg(item: Item<Gradient>) -> String {
		let mut render = SvgRender::new();
		Graphic::Gradient(item).render_svg(&mut render, &RenderParams::default());
		let mut markup = format!("{}{}", render.svg_defs, render.svg.to_svg_string().trim_start());

		let mut index = 0;
		while let Some(found) = markup.find(r#"id=""#) {
			let start = found + r#"id=""#.len();
			let length = markup[start..].find('"').unwrap_or_default();
			let id = markup[start..start + length].to_string();
			markup = markup.replace(&format!(r#"id="{id}""#), &format!(r#"ID="{index}""#)).replace(&format!("#{id}"), &format!("#{index}"));
			index += 1;
		}
		markup.replace(r#"ID=""#, r#"id=""#)
	}

	/// A black to white gradient read in gamma, with these curvatures and model.
	fn curved_gradient(curvatures: [f64; 2], model: GradientModel) -> Item<Gradient> {
		Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE]))
			.with_attribute(ATTR_GRADIENT_SPACE, GradientSpace::RgbGamma)
			.with_attribute(ATTR_GRADIENT_START_CURVATURE, curvatures[0])
			.with_attribute(ATTR_GRADIENT_END_CURVATURE, curvatures[1])
			.with_attribute(ATTR_GRADIENT_MODEL, model)
	}

	const BLACK_TO_WHITE_STOPS: &str = r##"<stop offset="0" stop-color="#000000" /><stop offset="1" stop-color="#ffffff" />"##;
	const ENDLESS_POINTS: &str = "10000000,10000000 -10000000,10000000 -10000000,-10000000 10000000,-10000000";

	#[test]
	fn gradient_presets_render_in_svg_as_their_forms_did() {
		let placement = DAffine2::from_cols(DVec2::new(40., 10.), DVec2::new(-5., 25.), DVec2::new(7., 3.));
		for (form, element, geometry) in [
			(GradientForm::Linear, "linearGradient", r#"x1="0" y1="0" x2="1" y2="0""#),
			(GradientForm::Radial, "radialGradient", r#"cx="0" cy="0" r="1""#),
		] {
			// The markup each form wrote before curvatures, which its curvatures write too, under either model
			let transform = format_transform_matrix(placement);
			let expected_defs = format!(
				r#"<{element} id="0" gradientUnits="userSpaceOnUse" {geometry} gradientTransform="{transform}">{BLACK_TO_WHITE_STOPS}</{element}><polyline points="{ENDLESS_POINTS}" fill="url('#0')"/>"#
			);
			for model in [GradientModel::Standard, GradientModel::Apollonian] {
				let by_curvatures = gradient_svg(curved_gradient(form.curvatures(), model).with_attribute(ATTR_TRANSFORM, placement));
				assert_eq!(by_curvatures, expected_defs, "{form:?} curvatures, {model:?} model");
			}
		}
	}

	#[test]
	fn curved_gradients_render_in_svg_as_focal_radial_gradients() {
		use graphic_types::vector_types::gradient_standard::{curvature_radius, radius_curvature};

		// A focal point inside its end circle, off its center, is SVG 2's focal radial gradient alone
		let curvatures = [-1., radius_curvature(0.75)];
		let end_radius = curvature_radius(curvatures[1]);
		assert!((end_radius - 0.75).abs() < 1e-12);
		assert_eq!(
			gradient_svg(curved_gradient(curvatures, GradientModel::Standard)),
			format!(
				r#"<radialGradient id="0" gradientUnits="userSpaceOnUse" cx="{}" cy="0" r="{end_radius}" fx="0" fy="0" fr="0">{BLACK_TO_WHITE_STOPS}</radialGradient><polyline points="{ENDLESS_POINTS}" fill="url('#0')"/>"#,
				1. - end_radius
			)
		);

		// Crossing circles are SVG 2's focal radial gradient too, leaving the gaps they never reach unpainted as SVG does
		let curvatures = [radius_curvature(0.6), radius_curvature(0.6)];
		let GradientShape::Standard(GradientStandard::Cone(cone)) = gradient_shape(ItemRef::Item(&curved_gradient(curvatures, GradientModel::Standard))) else {
			panic!("crossing circles should draw as a cone");
		};
		assert!((cone.start_center - 0.6).abs() < 1e-12 && (cone.end_center - 0.4).abs() < 1e-12);
		let geometry = format!(
			r#"cx="{}" cy="0" r="{}" fx="{}" fy="0" fr="{}""#,
			cone.end_center, cone.end_radius, cone.start_center, cone.start_radius
		);
		assert_eq!(
			gradient_svg(curved_gradient(curvatures, GradientModel::Standard)),
			format!(r#"<radialGradient id="0" gradientUnits="userSpaceOnUse" {geometry}>{BLACK_TO_WHITE_STOPS}</radialGradient><polyline points="{ENDLESS_POINTS}" fill="url('#0')"/>"#)
		);

		// An end line beside a start circle reaching past the end point ramps back from its far crossing, unpainted beyond it.
		// The linear gradient is written from its end nearer the gradient's start, which its transform moves it to, reversed when that's its last stop.
		let moved_to = |x: f64| format_transform_matrix(DAffine2::from_translation(DVec2::new(x, 0.)));
		let reversed = r##"<stop offset="0" stop-color="#ffffff" /><stop offset="1" stop-color="#000000" />"##;
		let curvatures = [radius_curvature(0.8), 0.];
		let crossing = 2. * curvature_radius(curvatures[0]);
		assert!((crossing - 1.6).abs() < 1e-12);
		assert_eq!(
			gradient_svg(curved_gradient(curvatures, GradientModel::Standard)),
			format!(
				r##"<linearGradient id="0" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="{}" y2="0" gradientTransform="{}">{reversed}</linearGradient><linearGradient id="1" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="1" y2="0" gradientTransform="{}"><stop offset="0" stop-color="#ffffff" /><stop offset="0" stop-color="#000000" /></linearGradient><mask id="2"><polyline points="{ENDLESS_POINTS}" fill="url(#1)" /></mask><polyline points="{ENDLESS_POINTS}" fill="url('#0')" mask="url('#2')"/>"##,
				-(1. - crossing),
				moved_to(1.),
				moved_to(crossing)
			)
		);
	}

	#[test]
	fn apollonian_gradients_render_in_svg_exactly_where_they_coincide_with_svg_2() {
		use graphic_types::vector_types::gradient_standard::radius_curvature;

		// Concentric end circles, centered at 2 with radii 2 and 1, whose Apollonian circles are SVG 2's own
		let concentric = [radius_curvature(2.), radius_curvature(-1.)];
		let markup = gradient_svg(curved_gradient(concentric, GradientModel::Apollonian));
		assert_eq!(markup, gradient_svg(curved_gradient(concentric, GradientModel::Standard)));
		let attribute = |name: &str| markup.split(&format!(r#" {name}=""#)).nth(1)?.split('"').next()?.parse::<f64>().ok();
		for (name, expected) in [("cx", 2.), ("cy", 0.), ("r", 1.), ("fx", 2.), ("fy", 0.), ("fr", 2.)] {
			assert!(attribute(name).is_some_and(|value| (value - expected).abs() < 1e-12), "{name} should be {expected} in {markup}");
		}
		assert!(markup.starts_with("<radialGradient"), "{markup}");

		// Elsewhere, crossing end circles stand in as the plain ramp along the gradient line
		let markup = gradient_svg(curved_gradient([radius_curvature(0.6), radius_curvature(0.6)], GradientModel::Apollonian));
		assert!(
			markup.contains(r#"<linearGradient id="0" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="1" y2="0">"#) && !markup.contains("radialGradient"),
			"{markup}"
		);
	}

	/// The images deferred to the GPU when `graphic` renders to SVG with these render parameters.
	fn deferred_images_of(graphic: Graphic, render_params: &RenderParams) -> Vec<DeferredImage> {
		let mut render = SvgRender::new();
		List::new_from_element(graphic).render_svg(&mut render, render_params);
		render.deferred_images
	}

	/// A square 100 across covered by a `paint`.
	fn square_painted(coverage: Coverage, paint: Item<Gradient>) -> Item<Vector> {
		use kurbo::Shape;

		let mut square = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., 100., 100.).to_path(0.1));
		square.set_attribute(ATTR_APPEARANCE, Appearance::new_single(coverage, Graphic::Gradient(paint)));
		square
	}

	#[test]
	fn svg_vectors_painted_by_apollonian_circles_svg_only_approximates_take_the_gpus_image() {
		use graphic_types::vector_types::gradient_standard::radius_curvature;
		use graphic_types::vector_types::vector::style::Stroke;

		let (crossing, concentric) = ([radius_curvature(0.6), radius_curvature(0.6)], [radius_curvature(2.), radius_curvature(-1.)]);
		let images_of = |square: Item<Vector>, render_params: &RenderParams| deferred_images_of(Graphic::VectorList(List::new_from_item(square)), render_params);
		let render_params = RenderParams::default();

		// Between end circles that aren't concentric, a fill or a stroke takes an image of the vector
		for coverage in [Coverage::new_fill(), Coverage::new_stroke(&Stroke::new(4.))] {
			let images = images_of(square_painted(coverage, curved_gradient(crossing, GradientModel::Apollonian)), &render_params);
			assert!(
				matches!(
					&images[..],
					[DeferredImage {
						content: DeferredContent::Item(Graphic::Vector(_)),
						..
					}]
				),
				"{} images",
				images.len()
			);
		}

		// Without effects, the image takes the fill along with the opacity, which its content leaves out
		let faded = square_painted(Coverage::new_fill(), curved_gradient(crossing, GradientModel::Apollonian))
			.with_attribute(ATTR_OPACITY, 0.5)
			.with_attribute(ATTR_OPACITY_FILL, 0.5);
		let [image] = &images_of(faded, &render_params)[..] else { panic!("expected one image") };
		let DeferredContent::Item(Graphic::Vector(content)) = &image.content else {
			panic!("expected the vector")
		};
		assert!((image.opacity - 0.25).abs() < 1e-6, "{}", image.opacity);
		assert!(content.attribute::<f64>(ATTR_OPACITY).is_none() && content.attribute::<f64>(ATTR_OPACITY_FILL).is_none());

		// A shadow in the content's own layer goes in the image, while one blending onto what lies beneath by its own mode keeps the markup
		for (blend_mode, images) in [(BlendMode::Normal, 1), (BlendMode::Multiply, 0)] {
			let shadow = graphic_types::EffectOperation::DropShadow {
				color: Color::RED,
				blend_mode,
				angle: 90.,
				distance: 4.,
				spread: 0.,
				size: 2.,
				contour: Default::default(),
				knockout: true,
			};
			let shadowed = square_painted(Coverage::new_fill(), curved_gradient(crossing, GradientModel::Apollonian)).with_attribute(ATTR_EFFECTS, Effects::from_operations([shadow]));
			assert_eq!(images_of(shadowed, &render_params).len(), images, "{blend_mode:?} shadow");
		}

		// A stroke cascaded from an ancestor is drawn in the item's own space, which its image covers, here 10 wide around a square 10 across at 20
		let inherited = RenderParams {
			inherited_appearance: Some(Appearance::new_single(
				Coverage::new_stroke(&Stroke::new(10.)),
				Graphic::Gradient(curved_gradient(crossing, GradientModel::Apollonian)),
			)),
			..Default::default()
		};
		let mut square = Vector::item_from_bezpath(&kurbo::Shape::to_path(&kurbo::Rect::new(0., 0., 100., 100.), 0.1));
		square.set_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(20.)) * DAffine2::from_scale(DVec2::splat(0.1)));
		let [image] = &images_of(square, &inherited)[..] else { panic!("expected one image") };
		let [min, max] = image.bounds;
		assert!(min.abs_diff_eq(DVec2::splat(15.), 1e-6) && max.abs_diff_eq(DVec2::splat(35.), 1e-6), "{:?}", image.bounds);

		// SVG draws concentric Apollonian circles and SVG 2's own curvatures exactly
		for paint in [curved_gradient(concentric, GradientModel::Apollonian), curved_gradient(crossing, GradientModel::Standard)] {
			assert!(images_of(square_painted(Coverage::new_fill(), paint), &render_params).is_empty());
		}

		// No image replaces markup in a mask or a pattern
		for render_params in [
			RenderParams { for_mask: true, ..Default::default() },
			RenderParams {
				inside_pattern: true,
				..Default::default()
			},
		] {
			assert!(images_of(square_painted(Coverage::new_fill(), curved_gradient(crossing, GradientModel::Apollonian)), &render_params).is_empty());
		}
	}

	#[test]
	fn svg_text_painted_by_apollonian_circles_takes_the_gpus_image_of_its_outlines() {
		use graphic_types::vector_types::gradient_standard::radius_curvature;

		let crossing = [radius_curvature(0.6), radius_curvature(0.6)];
		let render_params = RenderParams {
			for_export: true,
			embed_fonts: true,
			..Default::default()
		};
		let painted = |paint: Item<Gradient>| {
			let text = Item::new_from_element("Text".to_string()).with_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::Gradient(paint)));
			let mut render = SvgRender::new();
			List::new_from_item(text).render_svg(&mut render, &render_params);
			(render.svg.to_svg_string(), render.deferred_images.len())
		};

		// A gradient SVG draws exactly keeps the embedded text
		let (svg, images) = painted(Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE])));
		assert!(svg.contains("<text") && images == 0, "{images} images: {svg}");

		// One SVG only approximates goes through the outlines, which take the GPU's image
		let (svg, images) = painted(curved_gradient(crossing, GradientModel::Apollonian));
		assert!(!svg.contains("<text") && images == 1, "{images} images: {svg}");
	}

	#[test]
	fn svg_endless_apollonian_gradients_svg_only_approximates_take_the_gpus_image_of_the_view() {
		use glam::UVec2;
		use graphic_types::vector_types::gradient_standard::radius_curvature;

		let view = Footprint {
			resolution: UVec2::new(96, 64),
			..Default::default()
		};
		let render_params = RenderParams {
			view: Some(view),
			..Default::default()
		};
		let crossing = [radius_curvature(0.6), radius_curvature(0.6)];

		let images = deferred_images_of(Graphic::Gradient(curved_gradient(crossing, GradientModel::Apollonian)), &render_params);
		let [image] = &images[..] else { panic!("expected one image, got {}", images.len()) };
		assert!(matches!(image.content, DeferredContent::Item(Graphic::Gradient(_))));
		assert_eq!(image.bounds, [DVec2::ZERO, DVec2::new(96., 64.)]);

		// Concentric ones SVG draws exactly
		assert!(
			deferred_images_of(
				Graphic::Gradient(curved_gradient([radius_curvature(2.), radius_curvature(-1.)], GradientModel::Apollonian)),
				&render_params
			)
			.is_empty()
		);
	}

	#[test]
	fn a_cut_far_along_the_gradient_line_keeps_its_place_on_screen() {
		use graphic_types::vector_types::gradient_standard::radius_curvature;

		// A start line beside an end circle of radius 2e7 is cut off 4e7 gradient lengths back, which a tiny gradient line brings onscreen at 600.00001
		let placement = DAffine2::from_scale_angle_translation(DVec2::splat(1e-5), 0., DVec2::new(1000., 0.));
		let markup = gradient_svg(curved_gradient([0., radius_curvature(2e7)], GradientModel::Standard).with_attribute(ATTR_TRANSFORM, placement));

		let step = markup
			.split("<linearGradient")
			.find(|gradient| gradient.contains(r##"stop-color="#000000""##) && gradient.contains(r##"stop-color="#ffffff""##))
			.expect("the cut's mask");
		let matrix = step
			.split(r#"gradientTransform="matrix("#)
			.nth(1)
			.and_then(|matrix| matrix.split(')').next())
			.expect("the cut's placement");
		let cut = matrix.split(',').nth(4).and_then(|x| x.parse::<f64>().ok()).expect("the cut's position");
		assert!((cut - 600.00001).abs() < 1e-6, "the cut should be at 600.00001 onscreen, not {cut}");
	}

	#[test]
	fn a_curved_gradient_of_one_stop_reads_it_along_its_contours() {
		use graphic_types::vector_types::gradient_standard::radius_curvature;

		// SVG paints a gradient of one stop as a solid color filling everything, which would cover the gaps the cone leaves unpainted
		let half_red = Item::new_from_element(Gradient::from(vec![Color::from_rgbaf32_unchecked(1., 0., 0., 0.5)]))
			.with_attribute(ATTR_GRADIENT_SPACE, GradientSpace::RgbGamma)
			.with_attribute(ATTR_GRADIENT_START_CURVATURE, radius_curvature(0.6))
			.with_attribute(ATTR_GRADIENT_END_CURVATURE, radius_curvature(0.6));
		let markup = gradient_svg(half_red);

		let one_stop_server = markup
			.split("Gradient id=")
			.skip(1)
			.any(|server| server.split("</").next().is_some_and(|server| server.matches("<stop").count() < 2));
		assert!(!one_stop_server, "every paint server should have two stops or more: {markup}");
		assert!(markup.contains(r##"<stop offset="1" stop-color="#ff0000" stop-opacity="0.5" />"##), "{markup}");
	}

	#[test]
	fn a_nearly_flat_cone_renders_in_svg_as_ramps_either_side_of_its_apex() {
		use graphic_types::vector_types::gradient_standard::radius_curvature;

		// Both ends nearly flat with the apex at x = 6, where SVG 2 paints both sides
		let curvatures = [radius_curvature(3000.), radius_curvature(-2500.)];
		let GradientShape::Standard(GradientStandard::Profile { split, .. }) = gradient_shape(ItemRef::Item(&curved_gradient(curvatures, GradientModel::Standard))) else {
			panic!("a nearly flat cone painting both sides of its apex should draw its profile");
		};
		assert!((split - 6.).abs() < 1e-9, "the apex should be at 6, not {split}");

		let markup = gradient_svg(curved_gradient(curvatures, GradientModel::Standard));
		assert!(markup.contains("<g>") && markup.matches(r#" mask="url('#"#).count() == 2, "{markup}");
	}

	#[test]
	fn extreme_curvatures_render_in_svg_with_finite_numbers() {
		use graphic_types::vector_types::gradient_standard::radius_curvature;

		// Curvatures whose radii overflow when doubled, and either side of the flattest radius an end is drawn with
		for curvatures in [
			[4e-309, 0.],
			[7e-31, 0.3],
			[7e-31, -7e-31],
			[6e-31, 6e-31],
			[-4e-309, 1e-300],
			[radius_curvature(1.), radius_curvature(0.5)],
		] {
			for model in [GradientModel::Standard, GradientModel::Apollonian] {
				let markup = gradient_svg(curved_gradient(curvatures, model));

				// Every number fits a renderer's single precision
				let numbers = markup
					.split(|character: char| !(character.is_ascii_digit() || matches!(character, '.' | '-' | 'e')))
					.filter_map(|token| token.parse::<f64>().ok());
				for number in numbers {
					assert!(number.abs() <= f32::MAX as f64, "curvatures {curvatures:?}, {model:?} model: {number} in {markup}");
				}
				assert!(!markup.contains("inf") && !markup.contains("NaN"), "curvatures {curvatures:?}, {model:?} model: {markup}");
			}
		}
	}

	#[test]
	fn reversed_ramps_keep_their_stops_midpoints() {
		// The approximation sample between stops carries no midpoint, and each stop takes the mirrored midpoint shaping the span now after it
		let samples = [(0., Color::RED, Some(0.3)), (0.25, Color::WHITE, None), (0.5, Color::GREEN, Some(0.6)), (1., Color::BLUE, Some(0.5))];
		let expected = [
			(0., Color::BLUE, Some(1. - 0.6)),
			(0.5, Color::GREEN, Some(1. - 0.3)),
			(0.75, Color::WHITE, None),
			(1., Color::RED, Some(1. - 0.5)),
		];
		assert_eq!(reversed_samples(&samples), expected);
	}

	/// Writes the filters of each layer `effects` draw on content blending normally, in order, as a run starting at `capture_offset` in its item's list.
	fn write_filters(defs: &mut String, effects: &Effects, fill: f32, bounds: [DVec2; 2], capture_offset: usize, paints: &[String]) -> Vec<SvgEffectsFilter> {
		write_filters_at(defs, effects, fill, bounds, capture_offset, paints, 1.)
	}

	/// Like [`write_filters`], with a length in the filters' user space spanning `pixels_per_length` output pixels.
	fn write_filters_at(defs: &mut String, effects: &Effects, fill: f32, bounds: [DVec2; 2], capture_offset: usize, paints: &[String], pixels_per_length: f64) -> Vec<SvgEffectsFilter> {
		let layers = EffectLayers::plan(effects, BlendMode::Normal, fill, true);
		(0..layers.layers.len())
			.filter_map(|layer| write_svg_effects_filter(defs, effects, &layers, layer, fill, 1., bounds, capture_offset, paints, 0..effects.len(), pixels_per_length))
			.collect()
	}

	/// A hard-edged drop shadow of `size` falling at `distance` from the content in the direction `angle`.
	fn drop_shadow(angle: f64, distance: f64, size: f64) -> graphic_types::EffectOperation {
		graphic_types::EffectOperation::DropShadow {
			color: Color::BLACK,
			blend_mode: BlendMode::Multiply,
			angle,
			distance,
			spread: 0.,
			size,
			contour: Default::default(),
			knockout: true,
		}
	}

	#[test]
	fn svg_effects_filters_take_shadows_as_maps_the_gpu_renders() {
		let mut defs = String::new();
		let [filter] = write_filters(&mut defs, &Effects::from_operations([drop_shadow(180., 4., 2.)]), 1., [DVec2::ZERO, DVec2::splat(10.)], 0, &[])
			.try_into()
			.unwrap_or_else(|_| panic!("a black shadow multiplying draws as one layer"));

		// The shadow's coverage waits in a placeholder that leaves nothing covered, which its map replaces
		assert_eq!(filter.maps.len(), 1);
		assert_eq!(filter.maps[0].capture, EffectCapture { index: 0, plane: 0 });
		assert!(
			defs.contains(&format!(
				r##"<!--effect-map-{}--><feFlood flood-color="#000000" flood-opacity="0" result="{}" />"##,
				filter.maps[0].id, filter.maps[0].result
			)),
			"{defs}"
		);
	}

	#[test]
	fn svg_effects_filters_measure_lengths_as_given_in_their_effect_space() {
		let mut defs = String::new();

		// The filter's user space is the effects' own, so the shadow's 7 unit reach is 7 units, and its map is numbered by the run's place in the list
		let effects = Effects::from_operations([drop_shadow(180., 4., 2.)]);
		let filters = write_filters(&mut defs, &effects, 1., [DVec2::ZERO, DVec2::splat(10.)], 2, &[]);

		assert!(defs.contains(r#"x="-7" y="-7" width="24" height="24""#), "{defs}");
		assert_eq!(filters[0].region, [DVec2::splat(-7.), DVec2::splat(17.)]);
		assert_eq!(filters[0].maps[0].capture, EffectCapture { index: 2, plane: 0 });
	}

	/// The SVG of a 10 unit orange square blurred by 3 units, placed by a scale of 2 applied before the blur, or after it when `scaled_after`.
	fn blurred_square_scaled_svg(scaled_after: bool) -> String {
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		let blur = EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 3.,
			box_blur: false,
			gamma: false,
		};
		let mut item = orange_square_item(&[], 1., 1.);
		if !scaled_after {
			item.set_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(2.)));
		}
		stamp_effect(&mut item, Effect::new(&blur));
		if scaled_after {
			item.set_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(2.)));
		}

		let mut render = SvgRender::new();
		List::new_from_item(item).render_svg(&mut render, &RenderParams::default());
		render.svg.to_svg_string()
	}

	#[test]
	fn svg_effects_before_a_transform_scale_with_it() {
		// The filter measures in the square's own units, which the group around it scales up by 2, before the square returns to the user space inside
		let svg = blurred_square_scaled_svg(true);
		assert!(svg.contains(r#"<g transform="matrix(2,0,0,2,0,0)" filter="url(#effects-"#), "{svg}");
		assert!(svg.contains(r#"<g transform="matrix(0.5,0,0,0.5,0,0)">"#), "{svg}");
	}

	#[test]
	fn svg_effects_after_a_transform_measure_as_viewed() {
		// The blur was stamped on the scaled square, so its filter measures in the user space as it's viewed, with no group transforming into it
		let svg = blurred_square_scaled_svg(false);
		assert!(svg.contains(r#"<g filter="url(#effects-"#), "{svg}");
		assert!(!svg.contains("matrix(0.5"), "{svg}");
	}

	#[test]
	fn svg_maps_draw_their_content_where_it_lies_whatever_space_their_filter_measures_in() {
		use graphic_types::{Effect, stamp_effect};

		// The shadow's filter measures in the square's own units, which a scale applied after stamping doubles, while its map draws the square where it lies
		let mut item = orange_square_item(&[], 1., 1.);
		stamp_effect(&mut item, Effect::new(&drop_shadow(135., 10., 2.)));
		item.set_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(2.)));

		let mut render = SvgRender::new();
		List::new_from_item(item).render_svg(&mut render, &RenderParams::default());
		assert_eq!(render.effect_maps.len(), 1);
		assert_eq!(render.effect_maps[0].user_to_document, DAffine2::from_scale(DVec2::splat(2.)));
		assert_eq!(render.effect_maps[0].content_to_document, DAffine2::IDENTITY);
	}

	#[test]
	fn svg_effects_on_content_left_as_stamped_add_no_groups() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, stamp_effect};

		// An image's pixel scale times its inverse rounds away from the identity, which mustn't set up groups or move its map's content
		let placement = DAffine2::from_scale_angle_translation(DVec2::new(4000., 3000.), 10_f64.to_radians(), DVec2::new(250., 100.));
		let mut image = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, placement);
		stamp_effect(&mut image, Effect::new(&drop_shadow(135., 10., 2.)));

		let mut render = SvgRender::new();
		List::new_from_element(Graphic::Image(Box::new(image))).render_svg(&mut render, &RenderParams::default());
		let svg = render.svg.to_svg_string();
		assert!(svg.contains(r#"<g filter="url(#effects-"#), "{svg}");
		assert_eq!(render.effect_maps.len(), 1);
		assert_eq!(render.effect_maps[0].user_to_document, DAffine2::IDENTITY);
		assert_eq!(render.effect_maps[0].content_to_document, DAffine2::IDENTITY);
	}

	#[test]
	fn svg_effects_filters_end_with_the_image_shown() {
		use graphic_types::EffectOperation;

		let blur = EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 3.,
			box_blur: false,
			gamma: false,
		};
		let mut defs = String::new();
		write_filters(&mut defs, &Effects::from_operations([blur]), 0.5, [DVec2::ZERO, DVec2::ONE], 0, &[]);

		// The fill fades a copy of the content, which is blurred in linear light and passed through as the filter's last result
		assert!(defs.contains(r#"<feFuncA type="linear" slope="0.5" />"#), "{defs}");
		assert!(defs.contains(r#"in="effect-1" stdDeviation="3 3" color-interpolation-filters="linearRGB""#), "{defs}");
		assert!(defs.ends_with(r#"<feOffset in="effect-2" result="effect-4" /></filter>"#), "{defs}");
	}

	#[test]
	fn svg_effects_filters_map_glows_satins_outlines_and_bevels_and_embed_paint_overlays() {
		use graphic_types::effects::GRADIENT_TABLE_SIZE;
		use graphic_types::vector_types::vector::style::StrokeAlign;
		use graphic_types::{BevelStyle, EffectKind, EffectOperation};
		use vector_types::GradientStop;

		// The planes of the maps the GPU renders for an effect, across the filters of all its layers
		let planes = |operation| {
			let filters = write_filters(&mut String::new(), &Effects::from_operations([operation]), 1., [DVec2::ZERO, DVec2::splat(10.)], 0, &[]);
			filters.iter().flat_map(|filter| filter.maps.iter().map(|map| map.capture.plane)).collect::<Vec<_>>()
		};

		// Inner glows and satins shade within the content from one map, and an outline takes one map beneath the content and another within it
		assert_eq!(planes(EffectOperation::default_for(EffectKind::InnerGlow)), [0]);
		assert_eq!(planes(EffectOperation::default_for(EffectKind::Satin)), [0]);
		let outline = |paint: Graphic, align, contour_gradient| EffectOperation::Outline {
			paint,
			blend_mode: BlendMode::Normal,
			weight: 4.,
			align,
			contour_gradient,
		};
		let black = || Graphic::from(Color::BLACK);
		assert_eq!(planes(outline(black(), StrokeAlign::Center, false)), [0, 1]);
		assert_eq!(planes(outline(black(), StrokeAlign::Outside, false)), [0]);
		assert_eq!(planes(outline(black(), StrokeAlign::Inside, true)), [1]);

		// A contour gradient colors the bands from a third map, of each pixel's place across the outline, looked up in tables of the gradient
		let stops = [(0., Color::RED), (1., Color::from_rgbaf32_unchecked(0., 0., 1., 0.5))].map(|(position, color)| GradientStop { position, midpoint: 0.5, color });
		let contour_gradient = outline(Graphic::from(Gradient::new(stops)), StrokeAlign::Center, true);
		assert_eq!(planes(contour_gradient.clone()), [2, 0, 1]);
		let mut contour_gradient_defs = String::new();
		write_filters(&mut contour_gradient_defs, &Effects::from_operations([contour_gradient]), 1., [DVec2::ZERO, DVec2::splat(10.)], 0, &[]);
		let red_table = contour_gradient_defs
			.split(r#"<feFuncR type="table" tableValues=""#)
			.nth(1)
			.and_then(|rest| rest.split('"').next())
			.unwrap_or_default();
		let red_table: Vec<&str> = red_table.split(' ').collect();
		let (samples, _) = GlowFill::of(&Graphic::from(Gradient::new(stops))).and_then(|fill| fill.gradient_samples(GRADIENT_TABLE_SIZE)).unwrap();
		assert_eq!(red_table.len(), GRADIENT_TABLE_SIZE, "{contour_gradient_defs}");
		assert_eq!(red_table[100], format!("{:.4}", samples[100][0]), "the table holds the gradient's samples in order");
		// The gradient's alpha is looked up on its own, since it isn't opaque
		assert!(contour_gradient_defs.contains(r#"<feFuncA type="table" tableValues="1.0000 "#), "{contour_gradient_defs}");

		// Without a contour gradient, a gradient is drawn like a paint overlay's paint, embedded as an image the bands take their colors from
		let mut drawn_defs = String::new();
		let paints = [r#"<rect width="10" height="10" fill="red" />"#.to_string()];
		let drawn = outline(Graphic::from(Gradient::new(stops)), StrokeAlign::Outside, false);
		let filters = write_filters(&mut drawn_defs, &Effects::from_operations([drawn]), 1., [DVec2::ZERO, DVec2::splat(10.)], 0, &paints);
		assert_eq!(filters.iter().flat_map(|filter| filter.maps.iter().map(|map| map.capture.plane)).collect::<Vec<_>>(), [0]);
		assert!(drawn_defs.contains(r#"<feImage href="data:image/svg+xml;base64,"#), "{drawn_defs}");

		// A bevel lights the slopes inside the content from the first two maps and those outside, beneath it, from the last two
		let bevel = |style| {
			let mut bevel = EffectOperation::default_for(EffectKind::BevelAndEmboss);
			if let EffectOperation::BevelAndEmboss { style: bevel_style, .. } = &mut bevel {
				*bevel_style = style;
			}
			bevel
		};
		assert_eq!(planes(bevel(BevelStyle::InnerBevel)), [0, 1]);
		assert_eq!(planes(bevel(BevelStyle::OuterBevel)), [2, 3]);
		assert_eq!(planes(bevel(BevelStyle::PillowEmboss)), [0, 1, 2, 3]);

		// A paint overlay embeds its paint's markup as an image of the filter region, which blends with the content's colors within its share at a full fill
		let overlay = EffectOperation::PaintOverlay {
			paint: Graphic::from(Gradient::default()),
			blend_mode: BlendMode::Multiply,
			opacity: 50.,
		};
		let mut overlay_defs = String::new();
		let paints = [r#"<rect width="10" height="10" fill="red" />"#.to_string()];
		let filters = write_filters(&mut overlay_defs, &Effects::from_operations([overlay]), 1., [DVec2::ZERO, DVec2::splat(10.)], 0, &paints);
		assert_eq!(filters.len(), 1, "the content's layer alone");
		assert!(
			overlay_defs.contains(r#"<feImage href="data:image/svg+xml;base64,"#) && overlay_defs.contains(r#"x="0" y="0" width="10" height="10""#),
			"{overlay_defs}"
		);
		assert!(overlay_defs.contains(r#"<feFuncA type="linear" slope="0.5" />"#), "{overlay_defs}");
		assert!(overlay_defs.contains(r#"mode="multiply" color-interpolation-filters="sRGB""#), "{overlay_defs}");

		// So can a blend mode CSS lacks, built from arithmetic on opaque copies, here the backdrop plus the source less one
		let linear_burn = EffectOperation::PaintOverlay {
			paint: Graphic::from(Gradient::default()),
			blend_mode: BlendMode::LinearBurn,
			opacity: 100.,
		};
		let mut linear_burn_defs = String::new();
		write_filters(&mut linear_burn_defs, &Effects::from_operations([linear_burn]), 1., [DVec2::ZERO, DVec2::splat(10.)], 0, &paints);
		assert!(
			linear_burn_defs.contains(r#"operator="arithmetic" k1="0" k2="1" k3="1" k4="-1""#) && !linear_burn_defs.contains("feBlend"),
			"{linear_burn_defs}"
		);
	}

	#[test]
	fn svg_effects_filters_map_glows_of_a_transparent_gradient_only_with_noise() {
		use graphic_types::{EffectKind, EffectOperation};
		use vector_types::GradientStop;

		// The planes of the maps the GPU renders for a glow of a gradient transparent throughout, roughened by `noise`
		let planes = |kind, noise| {
			let stops = [0., 1.].map(|position| GradientStop {
				position,
				midpoint: 0.5,
				color: Color::RED.with_alpha(0.),
			});
			let mut glow = EffectOperation::default_for(kind);
			if let EffectOperation::OuterGlow { color, noise: amount, .. } | EffectOperation::InnerGlow { color, noise: amount, .. } = &mut glow {
				(*color, *amount) = (Graphic::from(Gradient::new(stops)), noise);
			}
			let filters = write_filters(&mut String::new(), &Effects::from_operations([glow]), 1., [DVec2::ZERO, DVec2::splat(10.)], 0, &[]);
			filters.iter().flat_map(|filter| filter.maps.iter().map(|map| map.capture.plane)).collect::<Vec<_>>()
		};

		// The noise's grain raises the gradient's alpha where nothing else does
		for kind in [EffectKind::OuterGlow, EffectKind::InnerGlow] {
			assert!(planes(kind, 0.).is_empty(), "{kind:?} without noise");
			assert_eq!(planes(kind, 100.), [0], "{kind:?} with noise");
		}
	}

	#[test]
	fn svg_effects_filters_express_adjustments_where_svg_can() {
		use graphic_types::adjustment::{ChannelShuffle, ChannelSource, DesaturateMethod};
		use graphic_types::{Adjustment, EffectOperation};

		let filter = |adjustment| {
			let mut defs = String::new();
			write_filters(&mut defs, &Effects::from_operations([EffectOperation::Adjustment(adjustment)]), 1., [DVec2::ZERO, DVec2::ONE], 0, &[]);
			defs
		};

		// A per-channel adjustment becomes curves on the gamma-encoded channels, and Invert's run from white to black
		let invert = filter(Adjustment::Invert);
		assert!(invert.contains(r#"<feComponentTransfer in="SourceGraphic" color-interpolation-filters="sRGB""#), "{invert}");
		assert!(invert.contains(r#"<feFuncR type="table" tableValues="1.0000 0.9961"#), "{invert}");

		// Making the content opaque leaves the empty space around it empty, a partial strength lifts alpha partway, and none is left out for changing nothing
		let make_opaque = |strength| filter(Adjustment::MakeOpaque { strength });
		let full = make_opaque(100.);
		assert!(full.contains(r#"<feFuncA type="table" tableValues="0.0000 1.0000"#), "{full}");
		let half = make_opaque(50.);
		assert!(half.contains(r#"<feFuncA type="table" tableValues="0.0000 0.5020 0.5039"#), "{half}");
		let none = make_opaque(0.);
		assert!(!none.contains("feComponentTransfer"), "{none}");

		// A luma in linear light is a matrix there
		let desaturate = filter(Adjustment::Desaturate {
			method: DesaturateMethod::LuminanceRec709,
		});
		assert!(
			desaturate.contains(r#"color-interpolation-filters="linearRGB" type="matrix" values="0.2126 0.7152 0.0722 0 0"#),
			"{desaturate}"
		);

		// A shuffle is a matrix moving channels, and like Make Opaque, an opaque alpha leaves the empty space around the content empty
		let shuffle = |sources| filter(Adjustment::ShuffleChannels(ChannelShuffle::from_sources(sources)));
		let gray = shuffle([ChannelSource::Green, ChannelSource::Green, ChannelSource::Green, ChannelSource::One]);
		assert!(gray.contains(r#"type="matrix" values="0 1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 0 0 1 0""#), "{gray}");
		assert!(gray.contains(r#"<feFuncA type="linear" slope="1000000" />"#), "{gray}");
		let swapped = shuffle([ChannelSource::Blue, ChannelSource::Green, ChannelSource::Red, ChannelSource::Alpha]);
		assert!(swapped.contains(r#"values="0 0 1 0 0 0 1 0 0 0 1 0 0 0 0 0 0 0 1 0""#) && !swapped.contains("feFuncA"), "{swapped}");

		// One no primitive expresses passes the content through unchanged
		let vibrance = filter(Adjustment::Vibrance { vibrance: 50., saturation: 0. });
		assert!(!vibrance.contains("feComponentTransfer") && !vibrance.contains("feColorMatrix"), "{vibrance}");
	}

	#[test]
	fn image_adjustments_changing_alpha_are_carried_out_on_the_cpu_for_vello() {
		use crate::vello_scene_builder::{SceneImage, VelloSceneBuilder};
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// A hidden color under full transparency, which only the CPU's straight colors keep for Make Opaque to reveal
		let hidden = Color::from_rgbaf32_unchecked(0.8, 0.4, 0.2, 0.);
		let mut item = Item::new_from_element(Image::new(PixelGrid::new(2, 2, hidden)));
		stamp_effect(&mut item, Effect::new(&EffectOperation::Adjustment(Adjustment::MakeOpaque { strength: 100. })));
		stamp_effect(&mut item, Effect::new(&EffectOperation::Adjustment(Adjustment::Invert)));

		let mut scene = VelloSceneBuilder::new(16, 16, kurbo::Affine::IDENTITY, 4096);
		List::new_from_item(item).render_to_vello(&mut scene, DAffine2::IDENTITY, &RenderParams::default());
		let (_, images) = scene.finish();
		let drawn = images.into_iter().find_map(|image| match image {
			SceneImage::Raster { raster, adjustments } => Some((raster, adjustments)),
			_ => None,
		});
		let (raster, adjustments) = drawn.expect("the image is drawn");
		assert!(adjustments.is_empty(), "the texture takes no adjustments of its own");
		assert_eq!(raster.data[0], raster_kernels::adjustments::adjust_color(&Adjustment::Invert, hidden.with_alpha(1.)));
	}

	#[test]
	fn solid_vector_paints_take_their_adjustments_into_their_colors() {
		use crate::vello_scene_builder::{EffectsRenderer, VelloSceneBuilder};
		use graphic_types::{Effect, EffectOperation, stamp_effect};
		use kurbo::Shape;

		let orange = Color::from_gamma_srgb_channels(1., 0.5, 0., 1.);
		let mut item = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., 10., 10.).to_path(0.1));
		item.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(orange))));
		stamp_effect(&mut item, Effect::new(&EffectOperation::Adjustment(Adjustment::Vibrance { vibrance: 0., saturation: -100. })));
		let vector = List::new_from_item(item);
		let is_gray = |[red, green, blue]: [u8; 3]| red.abs_diff(green) <= 1 && green.abs_diff(blue) <= 1;

		// SVG fills the shape gray rather than leaving Vibrance, which no filter primitive expresses, undone
		let mut render = SvgRender::new();
		vector.render_svg(&mut render, &RenderParams::default());
		let svg = render.svg.to_svg_string();
		assert!(!render.svg_defs.contains("<filter"), "{}", render.svg_defs);
		let hex = svg.split(r##"fill="#"##).nth(1).map(|rest| &rest[..6]).expect("a solid fill");
		let channel = |index: usize| u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).unwrap();
		assert!(is_gray([channel(0), channel(1), channel(2)]), "expected a gray fill, got #{hex}");

		// Vello fills it without rendering it through an effects group
		struct NoEffectsGroups;
		impl EffectsRenderer for NoEffectsGroups {
			fn renders_effects(&self) -> bool {
				true
			}

			fn render_effects(
				&mut self,
				_: glam::UVec2,
				_: kurbo::Affine,
				_: &Effects,
				_: &EffectLayers,
				_: f32,
				_: f32,
				_: DAffine2,
				_: Option<graphic_types::resampling::EffectFrame>,
				_: Option<(&wgpu::Texture, kurbo::Affine)>,
				_: Option<graphic_types::effects::EffectCapture>,
				_: Option<&crate::vello_scene_builder::CoarseRender>,
				_: &mut dyn FnMut(usize, &mut VelloSceneBuilder),
				_: &mut dyn FnMut(&mut VelloSceneBuilder),
			) -> Vec<(wgpu::Texture, BlendMode)> {
				panic!("the vector is drawn through an effects group");
			}
		}
		let mut effects_renderer = NoEffectsGroups;
		let mut scene = VelloSceneBuilder::new(16, 16, kurbo::Affine::IDENTITY, 4096).with_effects_renderer(&mut effects_renderer);
		vector.render_to_vello(&mut scene, DAffine2::IDENTITY, &RenderParams::default());
	}

	/// A 10 unit orange square with `effects` stamped on it, its `fill` opacity, and its `opacity`.
	fn orange_square(effects: &[graphic_types::EffectOperation], fill: f64, opacity: f64) -> List<Vector> {
		List::new_from_item(orange_square_item(effects, fill, opacity))
	}

	fn orange_square_item(effects: &[graphic_types::EffectOperation], fill: f64, opacity: f64) -> Item<Vector> {
		use graphic_types::{Effect, stamp_effect};
		use kurbo::Shape;

		let orange = Color::from_gamma_srgb_channels(1., 0.5, 0., 1.);
		let mut item = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., 10., 10.).to_path(0.1));
		item.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(orange))));
		item.set_attribute(ATTR_OPACITY_FILL, fill);
		item.set_attribute(ATTR_OPACITY, opacity);
		effects.iter().for_each(|operation| stamp_effect(&mut item, Effect::new(operation)));
		item
	}

	#[test]
	fn svg_draws_each_layer_of_effects_as_a_sibling_group() {
		use graphic_types::EffectOperation;

		let mut red_shadow = drop_shadow(180., 3., 0.);
		if let EffectOperation::DropShadow { color, .. } = &mut red_shadow {
			*color = Color::RED;
		}
		let svg = |effects: &[EffectOperation], render_params: &RenderParams| {
			let mut render = SvgRender::new();
			orange_square(effects, 1., 0.5).render_svg(&mut render, render_params);
			render.svg.to_svg_string()
		};
		let export = RenderParams {
			for_export: true,
			..Default::default()
		};

		// A red shadow multiplying blends in a layer of its own, beneath the content's, each faded by the opacity, with the content's markup drawn once
		let layered = svg(std::slice::from_ref(&red_shadow), &export);
		assert_eq!(layered.matches("<g filter=").count(), 2, "{layered}");
		assert_eq!(layered.matches(r#"opacity="0.5""#).count(), 2, "{layered}");
		assert_eq!(layered.matches("mix-blend-mode: multiply").count(), 1, "{layered}");
		let content_id = layered.split(r#"id=""#).nth(1).and_then(|rest| rest.split('"').next()).expect("the content's group has an id");
		assert!(content_id.starts_with("effects-content-") && layered.contains(&format!(r##"<use href="#{content_id}""##)), "{layered}");
		assert_eq!(layered.matches("<path").count(), 1, "{layered}");

		// The viewport copies vector markup the same way
		let in_viewport = svg(std::slice::from_ref(&red_shadow), &RenderParams::default());
		assert!(in_viewport.contains("<use") && in_viewport.matches("<path").count() == 1, "{in_viewport}");

		// But an image is a canvas there, which a `<use>` copy leaves out, so its markup is copied into each layer
		let mut image = Item::new_from_element(Image::new(graphic_types::raster_types::PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(10.)));
		graphic_types::stamp_effect(&mut image, graphic_types::Effect::new(&red_shadow));
		let mut render = SvgRender::new();
		List::new_from_item(image).render_svg(&mut render, &RenderParams::default());
		let image = render.svg.to_svg_string();
		assert!(!image.contains("<use") && image.matches("data-canvas-placeholder").count() == 2, "{image}");

		// A black shadow multiplying blends normally, so everything draws as one layer
		let single = svg(&[drop_shadow(180., 3., 0.)], &export);
		assert!(single.matches("<g filter=").count() == 1 && !single.contains("<use") && !single.contains("mix-blend-mode"), "{single}");
	}

	#[test]
	fn svg_filtered_groups_hold_an_unpainted_rectangle_spanning_their_filter_region() {
		let mut red_shadow = drop_shadow(180., 30., 10.);
		if let graphic_types::EffectOperation::DropShadow { color, .. } = &mut red_shadow {
			*color = Color::RED;
		}

		// Within a group blurring it, the shadow blends in a layer of its own beside the content's
		let mut group = Item::new_from_element(Graphic::VectorList(orange_square(&[red_shadow], 1., 1.)));
		let blur = graphic_types::EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		group.set_attribute(ATTR_EFFECTS, Effects::from_operations([blur]));
		let mut render = SvgRender::new();
		List::new_from_item(group).render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();

		// Each of the three layers' groups, the group's own and the item's two, spans its filter's region whatever lies in view
		let regions: Vec<&str> = (render.svg_defs.split(r#"<filter id="effects-"#).skip(1))
			.filter_map(|filter| filter.split(r#"filterUnits="userSpaceOnUse" "#).nth(1)?.split(" color-interpolation-filters").next())
			.collect();
		assert_eq!(regions.len(), 3, "{}", render.svg_defs);
		for region in regions {
			assert!(svg.contains(&format!(r#"<rect {region} fill="none"/>"#)), "{region} in {svg}");
		}
	}

	#[test]
	fn solid_paint_overlays_fold_into_solid_vector_paints_at_a_full_fill() {
		use graphic_types::{Adjustment, EffectOperation};

		let white_overlay = EffectOperation::Adjustment(Adjustment::ColorOverlay {
			color: Color::WHITE,
			blend_mode: BlendMode::Normal,
			opacity: 50.,
		});
		let render = |fill: f64| {
			let mut render = SvgRender::new();
			orange_square(std::slice::from_ref(&white_overlay), fill, 1.).render_svg(&mut render, &RenderParams::default());
			render
		};

		// Half of white over orange, mixed in gamma, fills the shape with no filter
		let folded = render(1.);
		assert!(!folded.svg_defs.contains("<filter"), "{}", folded.svg_defs);
		let svg = folded.svg.to_svg_string();
		let hex = svg.split(r##"fill="#"##).nth(1).map(|rest| &rest[..6]).expect("a solid fill");
		let channels = [0, 1, 2].map(|index| u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).unwrap());
		assert!(channels.iter().zip([255_u8, 191, 128]).all(|(actual, expected)| actual.abs_diff(expected) <= 1), "#{hex}");

		// A fill fades the content but not the overlay painted over it, which a filter draws
		let faded = render(0.5);
		assert!(faded.svg_defs.contains("<filter"), "{}", faded.svg_defs);
	}

	#[test]
	fn a_clipping_artboard_draws_its_background_inside_its_clip() {
		let artboard = Artboard::default();
		let mut list = List::new_from_element(artboard);
		list.set_attribute(ATTR_LOCATION, 0, DVec2::new(10., 20.));
		list.set_attribute(ATTR_DIMENSIONS, 0, DVec2::new(-30., 40.));
		list.set_attribute(ATTR_BACKGROUND, 0, Color::RED);
		list.set_attribute(ATTR_CLIP, 0, true);

		let mut render = SvgRender::new();
		list.render_svg(&mut render, &RenderParams::default());
		let svg = render.svg.to_svg_string();

		// Content blends with the background within the clip, which spans the artboard however its dimensions run
		let clip = svg.find("clip-path=").expect("the artboard clips");
		let background = svg.find(r##"fill="#ff0000""##).expect("the background is drawn");
		assert!(background > clip, "{svg}");
		assert!(svg.contains(r#"x="-30" y="0" width="30" height="40""#), "{svg}");
		assert!(render.svg_defs.contains(r#"<rect x="-30" y="0" width="30" height="40" />"#), "{}", render.svg_defs);
	}

	#[test]
	fn svg_masks_of_clipping_content_cover_it_whatever_the_clipped_content_draws() {
		use graphic_types::raster_types::PixelGrid;

		// A raster can't reduce to a clip path, so it masks the square above it, which casts a shadow far past its own geometry
		let raster = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(200.)));
		let square = orange_square_item(&[drop_shadow(135., 60., 10.)], 1., 1.).with_attribute(ATTR_CLIPPING_MASK, true);
		let mut list = List::new_from_element(Graphic::Image(Box::new(raster)));
		list.push(Item::new_from_element(Graphic::Vector(Box::new(square))));

		let mut render = SvgRender::new();
		list.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);

		// The mask covers the raster rather than a tenth past the square's geometry
		assert!(
			render.svg_defs.contains(r#"mask-type="alpha" maskUnits="userSpaceOnUse" x="0" y="0" width="200" height="200">"#),
			"{}",
			render.svg_defs
		);
	}

	/// Records the size of each effects group's region a Vello scene renders, drawing nothing.
	struct RegionSizes(Vec<glam::UVec2>);

	impl crate::vello_scene_builder::EffectsRenderer for RegionSizes {
		fn renders_effects(&self) -> bool {
			true
		}

		fn render_effects(
			&mut self,
			size: glam::UVec2,
			_: kurbo::Affine,
			_: &Effects,
			_: &EffectLayers,
			_: f32,
			_: f32,
			_: DAffine2,
			_: Option<graphic_types::resampling::EffectFrame>,
			_: Option<(&wgpu::Texture, kurbo::Affine)>,
			_: Option<graphic_types::effects::EffectCapture>,
			_: Option<&crate::vello_scene_builder::CoarseRender>,
			_: &mut dyn FnMut(usize, &mut VelloSceneBuilder),
			_: &mut dyn FnMut(&mut VelloSceneBuilder),
		) -> Vec<(wgpu::Texture, BlendMode)> {
			self.0.push(size);
			Vec::new()
		}
	}

	#[test]
	fn vello_groups_turned_past_their_nested_effects_carry_them_through_effects_relative_to_their_extent() {
		use kurbo::Shape;

		// A circle of radius 50 casting a shadow 5 past it, in a group turned 10 degrees, which puts its frame's corners 57.9 from the center along each axis, past the shadow
		let mut circle = Vector::item_from_bezpath(&kurbo::Circle::new((0., 0.), 50.).to_path(0.1));
		circle.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::WHITE))));
		circle.set_attribute(ATTR_EFFECTS, Effects::from_operations([drop_shadow(0., 4., 0.)]));
		let mut group = Item::new_from_element(Graphic::VectorList(List::new_from_item(circle)));
		group.set_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(200.)) * DAffine2::from_angle(10_f64.to_radians()));
		let pixelate = graphic_types::EffectOperation::Pixelate { cell_size: 20., offset: DVec2::ZERO };
		group.set_attribute(ATTR_EFFECTS, Effects::from_operations([pixelate]));

		// Pixelate's cells holding the shadow reach a cell's diagonal past the frame, so its region covers that far past the frame's 116 across
		let mut region_sizes = RegionSizes(Vec::new());
		let mut scene = VelloSceneBuilder::new(400, 400, kurbo::Affine::IDENTITY, 4096).with_effects_renderer(&mut region_sizes);
		List::new_from_item(group).render_to_vello(&mut scene, DAffine2::IDENTITY, &RenderParams::default());
		drop(scene);
		let [size] = region_sizes.0[..] else {
			panic!("expected the group's region, got {:?}", region_sizes.0)
		};
		assert!(size.x as f64 >= 115.8 + 2. * 20. * std::f64::consts::SQRT_2, "{size}");
	}

	#[test]
	fn svg_images_of_effects_relative_to_the_extent_reach_by_the_contents_size_in_the_document() {
		// A zoom blur, which no filter expresses, toward the middle of a square 10 across in a group scaled 2 times, so it's 20 across in the document
		let zoom = graphic_types::EffectOperation::RadialBlur {
			method: graphic_types::RadialBlurMethod::Zoom,
			amount: 100.,
			transform: DAffine2::from_translation(DVec2::splat(5.)),
			gamma: false,
		};
		let group = Item::new_from_element(Graphic::VectorList(orange_square(std::slice::from_ref(&zoom), 1., 1.))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(2.)));
		let mut render = SvgRender::new();
		List::new_from_item(group).render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);

		// The image covers how far the smear reaches from the square as the document places it, carried into the group's space at half the length
		let [image] = &render.deferred_images[..] else {
			panic!("expected the square's image, got {}", render.deferred_images.len())
		};
		let reach = Effects::from_operations([zoom])
			.reach_around(DAffine2::from_scale(DVec2::splat(2.)), [DVec2::ZERO, DVec2::splat(20.)], 0.)
			.x
			/ 2.;
		assert!((image.bounds[1].x - (10. + reach)).abs() < 1e-6, "{:?} for {reach}", image.bounds);
	}

	#[test]
	fn vello_keeps_a_vector_with_effects_reaching_into_the_scene_from_its_stroke() {
		use graphic_types::vector_types::vector::style::Stroke;
		use kurbo::Shape;

		// A zoom blur smears farther from larger content, and a line's round-capped stroke 40 wide reaches 20 past each end
		let zoom = graphic_types::EffectOperation::RadialBlur {
			method: graphic_types::RadialBlurMethod::Zoom,
			amount: 200.,
			transform: DAffine2::IDENTITY,
			gamma: false,
		};
		let effects = Effects::from_operations([zoom]);
		let reach = |half_size: DVec2| effects.reach_around(DAffine2::IDENTITY, [-half_size, half_size], 0.).x;
		let (contour_reach, stroked_reach) = (reach(DVec2::new(100., 0.)), reach(DVec2::new(120., 20.)));
		assert!(stroked_reach > contour_reach + 10., "{contour_reach} and {stroked_reach}");

		// A line 200 long left of the scene by more than the smear reaches from its contour but less than it reaches from its stroke
		let mut stroke = Stroke::new(40.);
		(stroke.cap, stroke.join) = (StrokeCap::Round, StrokeJoin::Round);
		let gap = (contour_reach + stroked_reach) / 2.;
		let mut line = Vector::item_from_bezpath(&kurbo::Line::new((-100., 0.), (100., 0.)).to_path(0.1));
		line.set_attribute(
			ATTR_APPEARANCE,
			Appearance::new_single(Coverage::new_stroke(&stroke), Graphic::ColorList(List::new_from_element(Color::WHITE))),
		);
		line.set_attribute(ATTR_EFFECTS, effects);
		line.set_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(-120. - gap, 50.)));

		// So it's drawn through its effects group rather than culled
		let mut region_sizes = RegionSizes(Vec::new());
		let mut scene = VelloSceneBuilder::new(100, 100, kurbo::Affine::IDENTITY, 4096).with_effects_renderer(&mut region_sizes);
		List::new_from_item(line).render_to_vello(&mut scene, DAffine2::IDENTITY, &RenderParams::default());
		drop(scene);
		assert_eq!(region_sizes.0.len(), 1, "the line is culled");
	}

	/// Records where in the document each effects group's region a Vello scene renders begins, drawing nothing.
	/// Its far corner isn't recorded, since a region's texture rounds its size up.
	struct RegionOrigins(Vec<DVec2>);

	impl crate::vello_scene_builder::EffectsRenderer for RegionOrigins {
		fn renders_effects(&self) -> bool {
			true
		}

		fn render_effects(
			&mut self,
			_: glam::UVec2,
			view: kurbo::Affine,
			_: &Effects,
			_: &EffectLayers,
			_: f32,
			_: f32,
			_: DAffine2,
			_: Option<graphic_types::resampling::EffectFrame>,
			_: Option<(&wgpu::Texture, kurbo::Affine)>,
			_: Option<graphic_types::effects::EffectCapture>,
			_: Option<&crate::vello_scene_builder::CoarseRender>,
			_: &mut dyn FnMut(usize, &mut VelloSceneBuilder),
			_: &mut dyn FnMut(&mut VelloSceneBuilder),
		) -> Vec<(wgpu::Texture, BlendMode)> {
			let origin = view.inverse() * kurbo::Point::ZERO;
			self.0.push(DVec2::new(origin.x, origin.y));
			Vec::new()
		}
	}

	#[test]
	fn vello_regions_of_warped_groups_hold_what_their_children_paint_past_them() {
		use graphic_types::WarpStyle;
		use kurbo::Shape;

		// A group bent within a square on the rectangle it holds, whose shadow paints past the rectangle and outside the square, where it stays
		let size = DVec2::new(400., 200.);
		let shadow = drop_shadow(0., 0., 20.);
		let mut rectangle = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., size.x, size.y).to_path(0.1));
		rectangle.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::WHITE))));
		rectangle.set_attribute(ATTR_EFFECTS, Effects::from_operations([shadow.clone()]));
		let placement = DAffine2::from_translation(DVec2::splat(300.));

		for style in [WarpStyle::Flag, WarpStyle::Arc, WarpStyle::Twist] {
			let warp = warp_effect(style, 50., square_on(DAffine2::from_scale(size)));
			let mut group = Item::new_from_element(Graphic::VectorList(List::new_from_item(rectangle.clone())));
			group.set_attribute(ATTR_TRANSFORM, placement);
			group.set_attribute(ATTR_EFFECTS, Effects::from_operations([warp.clone()]));

			let mut region_origins = RegionOrigins(Vec::new());
			let mut scene = VelloSceneBuilder::new(1200, 1000, kurbo::Affine::IDENTITY, 4096).with_effects_renderer(&mut region_origins);
			List::new_from_item(group).render_to_vello(&mut scene, DAffine2::IDENTITY, &RenderParams::default());
			drop(scene);

			let [origin] = region_origins.0[..] else {
				panic!("expected the group's region, got {:?}", region_origins.0)
			};
			let [patch_min, _] = warp_patch_box(&warp, placement, |_| true);
			let shadow_min = placement.translation - shadow.reach();
			assert!(
				origin.cmple(patch_min).all() && origin.cmple(shadow_min).all(),
				"{style:?} bends to {patch_min} and the shadow reaches {shadow_min}, past the region from {origin}"
			);
		}
	}

	#[test]
	fn vello_keeps_a_vector_with_a_warp_reaching_into_a_tilted_canvas() {
		use graphic_types::WarpStyle;
		use kurbo::Shape;

		// A rise with both distortions within a square on the rectangle, which reaches past a corner of the square on both sides there, which a tilted canvas turns off the view's axes
		let size = DVec2::new(200., 100.);
		let warp = graphic_types::EffectOperation::Warp {
			style: WarpStyle::Rise,
			bend: -50.,
			horizontal_distortion: 50.,
			vertical_distortion: 50.,
			vertical: false,
			transform: square_on(DAffine2::from_scale(size)),
		};
		let mut rectangle = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., size.x, size.y).to_path(0.1));
		rectangle.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::WHITE))));
		rectangle.set_attribute(ATTR_EFFECTS, Effects::from_operations([warp.clone()]));

		let extent = 1000.;
		for degrees in [30_f64, -30., 45., 135.] {
			let turn = DAffine2::from_angle(degrees.to_radians());
			let [min, max] = warp_patch_box(&warp, turn, |_| true);
			let middle = (min + max) / 2.;

			// The bent square reaching 6 pixels into the view past each of its edges, so it's drawn through its effects group rather than culled
			for shift in [
				DVec2::new(6. - max.x, extent / 2. - middle.y),
				DVec2::new(extent / 2. - middle.x, 6. - max.y),
				DVec2::new(extent - 6. - min.x, extent / 2. - middle.y),
				DVec2::new(extent / 2. - middle.x, extent - 6. - min.y),
			] {
				let view = kurbo::Affine::new((DAffine2::from_translation(shift) * turn).to_cols_array());
				let mut region_origins = RegionOrigins(Vec::new());
				let mut scene = VelloSceneBuilder::new(extent as u16, extent as u16, view, 4096).with_effects_renderer(&mut region_origins);
				List::new_from_item(rectangle.clone()).render_to_vello(&mut scene, DAffine2::IDENTITY, &RenderParams::default());
				drop(scene);
				assert_eq!(region_origins.0.len(), 1, "tilted {degrees} degrees and shifted by {shift}, the rectangle is culled");
			}
		}
	}

	#[test]
	fn vello_finds_the_frame_of_content_only_for_effects_that_take_it() {
		/// Records whether each effects group a Vello scene renders comes with its content's frame, drawing nothing.
		struct FramesGiven(Vec<bool>);

		impl crate::vello_scene_builder::EffectsRenderer for FramesGiven {
			fn renders_effects(&self) -> bool {
				true
			}

			fn render_effects(
				&mut self,
				_: glam::UVec2,
				_: kurbo::Affine,
				_: &Effects,
				_: &EffectLayers,
				_: f32,
				_: f32,
				_: DAffine2,
				frame: Option<graphic_types::resampling::EffectFrame>,
				_: Option<(&wgpu::Texture, kurbo::Affine)>,
				_: Option<graphic_types::effects::EffectCapture>,
				_: Option<&crate::vello_scene_builder::CoarseRender>,
				_: &mut dyn FnMut(usize, &mut VelloSceneBuilder),
				_: &mut dyn FnMut(&mut VelloSceneBuilder),
			) -> Vec<(wgpu::Texture, BlendMode)> {
				self.0.push(frame.is_some());
				Vec::new()
			}
		}

		// A shadow takes no frame, nor do a motion blur and a radial blur, which measure from the content's origin
		let motion_blur = |distance: f64| graphic_types::EffectOperation::MotionBlur { angle: 0., distance, gamma: false };
		let radial_blur = graphic_types::EffectOperation::RadialBlur {
			method: graphic_types::RadialBlurMethod::Spin,
			amount: 30.,
			transform: DAffine2::from_translation(DVec2::splat(5.)),
			gamma: false,
		};
		// Nor does a warp, which acts within the frame its own transform places
		let twirl = graphic_types::EffectOperation::Twirl {
			angle: 90.,
			transform: DAffine2::from_scale(DVec2::splat(10.)),
		};
		let shadow = drop_shadow(180., 3., 2.);
		let cases = [
			(vec![shadow.clone()], false),
			(vec![shadow.clone(), motion_blur(4.)], false),
			(vec![shadow.clone(), motion_blur(0.)], false),
			(vec![shadow.clone(), radial_blur], false),
			(vec![shadow, twirl], false),
		];

		for (effects, takes_frame) in cases {
			let mut frames_given = FramesGiven(Vec::new());
			let mut scene = VelloSceneBuilder::new(100, 100, kurbo::Affine::IDENTITY, 4096).with_effects_renderer(&mut frames_given);
			orange_square(&effects, 1., 1.).render_to_vello(&mut scene, DAffine2::IDENTITY, &RenderParams::default());
			drop(scene);
			assert_eq!(frames_given.0, [takes_frame], "{effects:?}");
		}
	}

	#[test]
	fn vello_draws_content_flattened_after_its_effects_were_stamped_plainly_under_tilted_canvases() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, stamp_effect};

		// An image with a motion blur turned after the blur was stamped and then flattened onto a line by its parent
		let stamped = DAffine2::from_scale(DVec2::new(120., 80.));
		let turned = DAffine2::from_angle(0.1) * stamped;
		let flattened = DAffine2::from_scale(DVec2::new(1., 0.));
		let mut image = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, stamped);
		stamp_effect(
			&mut image,
			Effect::new(&EffectOperation::MotionBlur {
				angle: 0.,
				distance: 10.,
				gamma: false,
			}),
		);
		image.set_attribute(ATTR_TRANSFORM, turned);
		let image = List::new_from_item(image);

		// Its effect space has no inverse, though some tilts of the canvas leave a rounding residue in its determinant in the device's pixels
		let space = effect_space(flattened * turned, stamped);
		let mut with_residue = 0;
		for step in 0..64 {
			let tilted = DAffine2::from_translation(DVec2::splat(200.)) * DAffine2::from_angle(step as f64 * 0.1) * DAffine2::from_scale(DVec2::splat(1.5));
			with_residue += (tilted * space).matrix2.determinant().is_normal() as usize;

			let mut region_sizes = RegionSizes(Vec::new());
			let mut scene = VelloSceneBuilder::new(400, 400, kurbo::Affine::new(tilted.to_cols_array()), 4096).with_effects_renderer(&mut region_sizes);
			image.render_to_vello(&mut scene, flattened, &RenderParams::default());
			drop(scene);
			assert!(region_sizes.0.is_empty(), "tilted by {} radians, the image is drawn through its effects group", step as f64 * 0.1);
		}
		assert!(with_residue > 0, "no tilt leaves a residue to refuse");
	}

	#[test]
	fn lists_paint_as_far_as_the_effects_nested_anywhere_inside_them_paint() {
		use graphic_types::{EffectKind, EffectOperation};

		// A shadow on a square inside a group paints past the group, while an inner shadow paints only within its content
		let shadow = drop_shadow(135., 20., 5.);
		let in_group = |effects: &[EffectOperation]| List::new_from_element(Graphic::VectorList(orange_square(effects, 1., 1.)));
		let square_grown_by = |reach: f64| RenderBoundingBox::Rectangle([DVec2::splat(-reach), DVec2::splat(10. + reach)]);
		assert_eq!(graphic_list_painted_bounds(&in_group(std::slice::from_ref(&shadow))), square_grown_by(shadow.reach()));
		assert_eq!(graphic_list_painted_bounds(&in_group(&[EffectOperation::default_for(EffectKind::InnerShadow)])), square_grown_by(0.));

		// A Maximum shrinks the coverage, so it paints nothing past the square
		let maximum = EffectOperation::MinimumMaximum {
			radius: 3.,
			mode: graphic_types::MinimumMaximumMode::Maximum,
		};
		assert_eq!(graphic_list_painted_bounds(&in_group(std::slice::from_ref(&maximum))), square_grown_by(0.));

		// Each item grows by its own reach, so a plain square far from the shadowed one isn't padded by its shadow
		let mut list = in_group(std::slice::from_ref(&shadow));
		list.push(Item::new_from_element(Graphic::VectorList(orange_square(&[], 1., 1.))).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(100.))));
		assert_eq!(graphic_list_painted_bounds(&list), RenderBoundingBox::Rectangle([DVec2::splat(-shadow.reach()), DVec2::splat(110.)]));
	}

	#[test]
	fn thumbnails_and_exports_hold_the_corners_of_a_turned_square_that_warps_paint_in() {
		use graphic_types::EffectOperation;
		use kurbo::Shape;

		// A disc 30 in radius in a group turned an eighth and unwrapped across the square around it, which reaches 30√2 from the middle along each axis, past the disc's 30
		let mut disc = Vector::item_from_bezpath(&kurbo::Circle::new((0., 0.), 30.).to_path(0.1));
		disc.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::RED))));
		let unwrap = EffectOperation::PolarCoordinates {
			inverse: true,
			transform: DAffine2::from_scale(DVec2::splat(60.)),
		};
		let group = Item::new_from_element(Graphic::Vector(Box::new(disc)))
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(64.)) * DAffine2::from_angle(std::f64::consts::FRAC_PI_4))
			.with_attribute(ATTR_EFFECTS, Effects::from_operations([unwrap]))
			.with_attribute(ATTR_EDITOR_LAYER_PATH, NodeIdPath::from(vec![NodeId(1)]));

		// The group's layer inside another one, which the square reaches past too
		let outer = Item::new_from_element(Graphic::GraphicList(List::new_from_item(group))).with_attribute(ATTR_EDITOR_LAYER_PATH, NodeIdPath::from(vec![NodeId(2)]));
		let document = List::new_from_item(outer);

		let spans = |distance: f64, [min, max]: [DVec2; 2]| (min - DVec2::splat(64. - distance)).abs().max_element() < 0.05 && (max - DVec2::splat(64. + distance)).abs().max_element() < 0.05;
		let corner = 30. * std::f64::consts::SQRT_2;

		// The thumbnail frames the corners
		let RenderBoundingBox::Rectangle(thumbnail) = graphic_list_painted_bounds(&document) else {
			panic!("the disc should be bounded")
		};
		assert!(spans(corner, thumbnail), "the thumbnail frames {thumbnail:?}");

		// Exports hold the corners for both layers by how far the square reaches past the disc, rather than by the content's frame
		let mut metadata = RenderMetadata::default();
		document.collect_metadata(&mut metadata, Footprint::default(), None, None);
		for layer in [NodeId(1), NodeId(2)] {
			let reach = metadata.effects_reach.get(&layer).copied();
			assert!(reach.is_some_and(|reach| (reach - (corner - 30.)).abs() < 0.05), "the layer {layer:?} reaches {reach:?}");
			assert_eq!(metadata.effects_frames.get(&layer), None, "the layer {layer:?} reports a frame");
		}
	}

	#[test]
	fn svg_maps_cover_past_the_view_as_far_as_the_filters_reading_them_reach() {
		let blur = graphic_types::EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 4.,
			box_blur: false,
			gamma: false,
		};
		let blur_reach = Effects::from_operations([blur.clone()]).reach();
		let feathered_mask = graphic_types::EffectOperation::Mask {
			mask: Graphic::from(Color::WHITE),
			mode: graphic_types::MaskMode::Luminance,
			density: 100.,
			feather: 20.,
			invert: false,
		};
		let background_blur = graphic_types::EffectOperation::BackgroundBlur {
			radius: 30.,
			box_blur: false,
			gamma: false,
		};

		// A shadow's map is read by the blur after it and by the blur of the group around the item, but not by the mask's feather or the background blur, which read other images
		let mut group = Item::new_from_element(Graphic::VectorList(orange_square(&[drop_shadow(180., 30., 10.), blur.clone(), feathered_mask], 1., 1.)));
		group.set_attribute(ATTR_EFFECTS, Effects::from_operations([blur, background_blur]));
		let mut render = SvgRender::new();
		List::new_from_item(group).render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let [map] = &render.effect_maps[..] else {
			panic!("expected one map, got {}", render.effect_maps.len())
		};
		assert!((map.margin - 2. * blur_reach).abs() < 1e-9, "{} for {blur_reach}", map.margin);

		// So in a view cutting across the shadow, the map covers that far past each of its edges, with no more pixels than four views hold
		let layout = map.layout(DAffine2::IDENTITY, DVec2::new(5., 5.), 8192).expect("the map lies in view");
		let expected = 5. + 2. * map.margin;
		let covered = layout.placement.transform.matrix2.x_axis.x;
		assert!((covered - expected).abs() <= 1., "{covered} for {expected}");
		assert!(layout.size.x == layout.size.y && layout.size.x <= 10, "{}", layout.size);
	}

	#[test]
	fn svg_maps_cover_past_the_view_as_far_as_a_group_filter_reads_without_painting() {
		// An unsharp mask paints nothing past its content, yet reads around each pixel of a shadow's map inside its group
		let unsharp_mask = graphic_types::EffectOperation::Sharpen {
			amount: 100.,
			radius: 4.,
			threshold: 0.,
			edges_only: false,
		};
		let mut group = Item::new_from_element(Graphic::VectorList(orange_square(&[drop_shadow(180., 30., 10.)], 1., 1.)));
		group.set_attribute(ATTR_EFFECTS, Effects::from_operations([unsharp_mask.clone()]));
		let mut render = SvgRender::new();
		List::new_from_item(group).render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);

		let [map] = &render.effect_maps[..] else {
			panic!("expected one map, got {}", render.effect_maps.len())
		};
		assert!((map.margin - unsharp_mask.reach()).abs() < 1e-9, "{} for {}", map.margin, unsharp_mask.reach());
	}

	#[test]
	fn svg_maps_of_a_mask_graphic_cover_past_the_view_as_far_as_its_feather_and_the_groups_around_it_read() {
		let blur = graphic_types::EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 4.,
			box_blur: false,
			gamma: false,
		};

		// A mask graphic casting a shadow of its own, feathered, on a square inside a blurred group
		let feathered_mask = graphic_types::EffectOperation::Mask {
			mask: Graphic::VectorList(orange_square(&[drop_shadow(180., 30., 10.)], 1., 1.)),
			mode: graphic_types::MaskMode::Luminance,
			density: 100.,
			feather: 2.,
			invert: false,
		};
		let blur_after = graphic_types::EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 2.,
			box_blur: false,
			gamma: false,
		};

		// With a blur after the mask too, which reads the masked content around each pixel
		let cases = [(vec![feathered_mask.clone()], 0.), (vec![feathered_mask.clone(), blur_after.clone()], blur_after.reach())];
		for (effects, reach_after) in cases {
			let mut group = Item::new_from_element(Graphic::VectorList(orange_square(&effects, 1., 1.)));
			group.set_attribute(ATTR_EFFECTS, Effects::from_operations([blur.clone()]));
			let mut render = SvgRender::new();
			List::new_from_item(group).render_svg(
				&mut render,
				&RenderParams {
					for_export: true,
					..Default::default()
				},
			);

			let expected = blur.reach() + feathered_mask.reach() + reach_after;
			let [map] = &render.effect_maps[..] else {
				panic!("expected the mask graphic's one map, got {}", render.effect_maps.len())
			};
			assert!((map.margin - expected).abs() < 1e-9, "{} for {expected}", map.margin);
		}
	}

	#[test]
	fn svg_maps_of_a_clipped_vector_are_of_the_effects_left_after_a_fold() {
		use graphic_types::{Adjustment, EffectKind, EffectOperation};

		// Clipped content flattens its effects, so a red overlay multiplying folds into its solid fill, leaving the inner shadow
		let overlay = EffectOperation::Adjustment(Adjustment::ColorOverlay {
			color: Color::RED,
			blend_mode: BlendMode::Multiply,
			opacity: 100.,
		});
		let mut list = orange_square(&[], 1., 1.);
		list.push(orange_square_item(&[overlay, EffectOperation::default_for(EffectKind::InnerShadow)], 1., 1.));
		list.set_attribute(ATTR_CLIPPING_MASK, 1, true);

		let mut render = SvgRender::new();
		list.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);

		// The map the filter numbers as the first effect is of content whose first effect is the inner shadow
		let [map] = &render.effect_maps[..] else {
			panic!("expected one map, got {}", render.effect_maps.len())
		};
		let Graphic::Vector(content) = &map.content else { panic!("the map is of the vector") };
		let effects: Vec<EffectOperation> = content.attribute::<Effects>(ATTR_EFFECTS).map(|effects| effects.operations().collect()).unwrap_or_default();
		assert_eq!(map.capture, EffectCapture { index: 0, plane: 0 });
		assert!(matches!(effects[..], [EffectOperation::InnerShadow { .. }]), "{effects:?}");
	}

	#[test]
	fn svg_layers_without_the_content_skip_the_flattened_rows_they_cant_show() {
		use graphic_types::EffectOperation;

		let red = |kind| {
			let mut operation = EffectOperation::default_for(kind);
			if let EffectOperation::DropShadow { color, blend_mode, .. } | EffectOperation::InnerShadow { color, blend_mode, .. } = &mut operation {
				(*color, *blend_mode) = (Color::RED, BlendMode::Multiply);
			}
			operation
		};
		let blur = EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		let captures = |filter: &SvgEffectsFilter| filter.maps.iter().map(|map| (map.capture.index, map.capture.plane)).collect::<Vec<_>>();
		let write = |effects: Vec<EffectOperation>| write_filters(&mut String::new(), &Effects::from_operations(effects), 1., [DVec2::ZERO, DVec2::splat(10.)], 0, &[]);

		// A layer of only a shadow beneath the content needs no map of the inner shadow flattened into the content
		let filters = write(vec![red(graphic_types::EffectKind::InnerShadow), blur.clone(), red(graphic_types::EffectKind::DropShadow)]);
		assert_eq!(captures(&filters[0]), [(2, 0)]);
		assert_eq!(captures(&filters[1]), [(0, 0)]);

		// Over content in a mode of its own, a layer of only an inner shadow keeps the flattened shadow a later blur merges into the content's alpha it cuts to
		let effects = Effects::from_operations([red(graphic_types::EffectKind::DropShadow), blur, red(graphic_types::EffectKind::InnerShadow)]);
		let layers = EffectLayers::plan(&effects, BlendMode::Overlay, 1., true);
		let within_layer = write_svg_effects_filter(&mut String::new(), &effects, &layers, 1, 1., 1., [DVec2::ZERO, DVec2::splat(10.)], 0, &[], 0..effects.len(), 1.);
		assert_eq!(within_layer.as_ref().map(captures), Some(vec![(0, 0), (2, 0)]));
	}

	#[test]
	fn svg_color_and_gradient_layers_fade_by_their_fill_once() {
		use graphic_types::{Adjustment, Effect, EffectOperation, stamp_effect};

		let overlay = |blend_mode| {
			Effect::new(&EffectOperation::Adjustment(Adjustment::ColorOverlay {
				color: Color::WHITE,
				blend_mode,
				opacity: 50.,
			}))
		};
		let svg = |item: Graphic| {
			let mut render = SvgRender::new();
			item.render_svg(&mut render, &RenderParams::default());
			render.svg.to_svg_string()
		};

		// Half of white over black at half fill covers three quarters, faded once in the color rather than again by opacity
		let mut color = Item::new_from_element(Color::BLACK).with_attribute(ATTR_OPACITY_FILL, 0.5_f64);
		stamp_effect(&mut color, overlay(BlendMode::Normal));
		let folded = svg(Graphic::Color(color.clone()));
		assert!(folded.contains(r#"fill-opacity="0.75""#) && !folded.contains(" opacity="), "{folded}");

		// Over a color blending in a mode of its own, an overlay draws as a layer of its own
		let layered = svg(Graphic::Color(color.with_attribute(ATTR_BLEND_MODE, BlendMode::Multiply)));
		assert_eq!(layered.matches("<polyline").count(), 2, "{layered}");
		assert_eq!(layered.matches("mix-blend-mode: multiply").count(), 1, "{layered}");

		// Below a full fill, a blended overlay paints over everything in its mode, rather than folding into the faded color
		let mut multiplied = Item::new_from_element(Color::WHITE).with_attribute(ATTR_OPACITY_FILL, 0.5_f64);
		stamp_effect(&mut multiplied, overlay(BlendMode::Multiply));
		let multiplied = svg(Graphic::Color(multiplied));
		assert_eq!(multiplied.matches("<polyline").count(), 2, "{multiplied}");
		assert_eq!(multiplied.matches("mix-blend-mode: multiply").count(), 1, "{multiplied}");

		// A gradient with nothing to carry out keeps its own ramp, faded by its fill as a whole
		let gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE])).with_attribute(ATTR_OPACITY_FILL, 0.5_f64);
		let gradient = svg(Graphic::Gradient(gradient));
		assert!(gradient.contains(r#"opacity="0.5""#), "{gradient}");
	}

	/// The pixels across and down each image the GPU renders for the SVG's deferred content, in the `view`, with where each lies in the user space of its placeholder.
	fn deferred_image_layouts(render: &SvgRender, view: Footprint) -> Vec<((u32, u32), [DVec2; 2])> {
		let layout = |image: &DeferredImage| image.layout(view.transform, view.resolution.as_dvec2(), deferred_image::MAX_DEFERRED_IMAGE_PIXELS);
		let covered = |transform: DAffine2| (transform * Quad::from_box([DVec2::ZERO, DVec2::ONE])).bounding_box();
		render
			.deferred_images
			.iter()
			.filter_map(layout)
			.map(|layout| ((layout.size.x, layout.size.y), covered(layout.placement.transform)))
			.collect()
	}

	#[test]
	fn a_channels_generators_thumbnail_frames_its_inputs() {
		use graphic_types::raster_types::PixelGrid;

		// A red input over 20 to 30, with the default endless white alpha, which frames nothing
		let placement = DAffine2::from_scale_angle_translation(DVec2::splat(10.), 0., DVec2::splat(20.));
		let red = Item::new_from_element(Image::new(PixelGrid::new(1, 1, Color::WHITE))).with_attribute(ATTR_TRANSFORM, placement);
		let mut generator = Item::new_from_element(Generator::Channels);
		ChannelsSettings {
			red: Graphic::from(red),
			..Default::default()
		}
		.stamp(&mut generator);

		let bounds = graphic_thumbnail_bounding_box(&Graphic::Generator(generator), DAffine2::IDENTITY);
		assert_eq!(bounds, RenderBoundingBox::Rectangle([DVec2::splat(20.), DVec2::splat(30.)]));
	}

	#[test]
	fn svg_draws_generators_as_placeholders_for_images_of_the_part_in_view() {
		use glam::UVec2;

		let item = Item::new_from_element(Generator::Mandelbrot).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(100.)));
		let rendered = |render_params: &RenderParams| {
			let mut render = SvgRender::new();
			List::new_from_item(item.clone()).render_svg(&mut render, render_params);
			render
		};

		// Without a view to fit, a pattern filling the plane has no part to draw, so its markup depends on the view
		let without_view = RenderParams::default();
		assert!(rendered(&without_view).deferred_images.is_empty());
		assert!(without_view.view_wanted.load(std::sync::atomic::Ordering::Relaxed));

		// Content drawing all of itself doesn't depend on the view, nor do endless colors and gradients without random field filters, even as a mask's paint
		let gradient_mask = graphic_types::EffectOperation::Mask {
			mask: Graphic::from(Gradient::default()),
			mode: graphic_types::MaskMode::Luminance,
			density: 100.,
			feather: 0.,
			invert: false,
		};
		// A noise of no amount changes nothing either, beside another effect that keeps the effects from being dropped
		let silent_noise = graphic_types::EffectOperation::Speckle {
			amount: 0.,
			distribution: graphic_types::NoiseDistribution::Uniform,
			monochromatic: false,
			seed: 0,
		};
		let levels = graphic_types::EffectOperation::default_for(graphic_types::EffectKind::Levels);
		let silently_noised = Item::new_from_element(Color::BLACK).with_attribute(ATTR_EFFECTS, Effects::from_operations([silent_noise, levels]));
		let drawings_of_all: [&dyn Fn(&RenderParams); 5] = [
			&|render_params| orange_square(&[], 1., 1.).render_svg(&mut SvgRender::new(), render_params),
			&|render_params| List::new_from_element(Color::BLACK).render_svg(&mut SvgRender::new(), render_params),
			&|render_params| List::new_from_element(Gradient::default()).render_svg(&mut SvgRender::new(), render_params),
			&|render_params| orange_square(std::slice::from_ref(&gradient_mask), 1., 1.).render_svg(&mut SvgRender::new(), render_params),
			&|render_params| List::new_from_item(silently_noised.clone()).render_svg(&mut SvgRender::new(), render_params),
		];
		for (index, draw) in drawings_of_all.iter().enumerate() {
			let drawing_all = RenderParams::default();
			draw(&drawing_all);
			assert!(!drawing_all.view_wanted.load(std::sync::atomic::Ordering::Relaxed), "drawing {index} asked for the view");
		}

		// A 25 pixel view at half scale, drawn at the view's resolution
		let view = Footprint {
			transform: DAffine2::from_scale(DVec2::splat(0.5)),
			resolution: UVec2::splat(25),
			..Default::default()
		};
		let in_view = RenderParams {
			view: Some(view),
			..Default::default()
		};
		let render = rendered(&in_view);
		let sizes: Vec<_> = deferred_image_layouts(&render, view).into_iter().map(|(size, _)| size).collect();
		assert_eq!(sizes, vec![(25, 25)]);

		// Markers stand for the GPU's image of the pattern alone, drawn by no CPU image
		let svg = render.svg.to_svg_string();
		let [image] = &render.deferred_images[..] else { panic!("expected one image") };
		let DeferredContent::Item(Graphic::Generator(content)) = &image.content else {
			panic!("expected the generator's image")
		};
		assert!(
			svg.contains(&deferred_image::image_markers(image.id).0) && !svg.contains("<image") && render.image_data.is_empty(),
			"{svg}"
		);
		assert!(content.attribute::<Effects>(ATTR_EFFECTS).is_none() && *content.element() == Generator::Mandelbrot);

		// A blur draws the image past the view by its reach, so the blur finds no edges in view
		let blur = graphic_types::EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: 4.,
			box_blur: false,
			gamma: false,
		};
		let reach = Effects::from_operations([blur.clone()]).reach() * 0.5;
		let with_effects = |operations: Vec<graphic_types::EffectOperation>| {
			let mut item = item.clone();
			operations.iter().for_each(|operation| graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(operation)));
			item
		};
		let image_sizes = |effects: Vec<graphic_types::EffectOperation>| {
			let mut render = SvgRender::new();
			List::new_from_item(with_effects(effects)).render_svg(&mut render, &in_view);
			let sizes = deferred_image_layouts(&render, view).into_iter().map(|(size, _)| size).collect::<Vec<_>>();
			(sizes, render.svg_defs)
		};
		let (sizes, defs) = image_sizes(vec![blur]);
		let grown = 25. + 2. * reach;
		assert!(matches!(sizes[..], [(width, height)] if width == height && (width as f64 - grown).abs() <= 1.), "{sizes:?} for {grown}");
		assert!(defs.contains("<filter"), "{defs}");

		// The filters reading the pixels around each one read its details, as on the GPU, so a sharpen takes a filter
		let (sizes, defs) = image_sizes(vec![graphic_types::EffectOperation::default_for(graphic_types::EffectKind::Sharpen)]);
		assert!(sizes.len() == 1 && defs.contains("<filter"), "{defs}");

		// A shadow is cast from the content's shape, reading none of its pixels, so it grows nothing
		let (sizes, _) = image_sizes(vec![graphic_types::EffectOperation::default_for(graphic_types::EffectKind::DropShadow)]);
		assert_eq!(sizes, vec![(25, 25)]);

		// A blur reaching far past the view gets no more pixels than four views hold, each spanning more of it
		let wide_blur = graphic_types::EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: 100.,
			box_blur: false,
			gamma: false,
		};
		let (sizes, _) = image_sizes(vec![wide_blur]);
		assert!(matches!(sizes[..], [(width, height)] if width == height && (width as f64 - 50.).abs() <= 1.), "{sizes:?}");
	}

	#[test]
	fn svg_generators_painting_a_fill_draw_the_part_of_it_in_view() {
		use glam::UVec2;
		use kurbo::Shape;

		// A square 20 units across its own origin, placed 60 across and 45 down, filled by a generator
		let mut item = Vector::item_from_bezpath(&kurbo::Rect::new(-10., -10., 10., 10.).to_path(0.1));
		item.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::from(Generator::Mandelbrot)));
		item.set_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(60., 45.)));

		let view = Footprint {
			resolution: UVec2::new(96, 64),
			..Default::default()
		};
		let render_params = RenderParams {
			view: Some(view),
			..Default::default()
		};
		let mut render = SvgRender::new();
		List::new_from_item(item).render_svg(&mut render, &render_params);

		// The GPU's image of the paint, placed in the square's own space where the pattern holds its placeholder, covers all of the square
		let [(_, [min, max])] = deferred_image_layouts(&render, view)[..] else {
			panic!("expected one image: {}", render.svg_defs)
		};
		assert!(min.cmple(DVec2::splat(-10.)).all() && max.cmpge(DVec2::splat(10.)).all(), "{min} to {max}");
		assert!(render.svg_defs.contains(&deferred_image::image_markers(render.deferred_images[0].id).0), "{}", render.svg_defs);
	}

	#[test]
	fn svg_generators_painting_the_faces_of_a_mesh_draw_one_image_for_all_of_them() {
		use glam::UVec2;

		// A diamond in a 10 unit square, its walls branching at every point, so SVG fills each of its faces with a path of its own
		let corners_and_midpoints = [(0., 0.), (10., 0.), (10., 10.), (0., 10.), (5., 0.), (10., 5.), (5., 10.), (0., 5.)];
		let walls: [&[u32]; 12] = [&[0, 4], &[1, 4], &[1, 5], &[2, 5], &[2, 6], &[3, 6], &[3, 7], &[0, 7], &[4, 5], &[5, 6], &[6, 7], &[4, 7]];
		let mut mesh = vector_of_paths(&corners_and_midpoints, &walls);
		mesh.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::from(Generator::Noise)));
		let face_count = ItemRef::Item(&mesh).faces().len();
		assert!(ItemRef::Item(&mesh).fills_faces() && face_count > 1);

		let render_params = RenderParams {
			view: Some(Footprint {
				resolution: UVec2::splat(16),
				..Default::default()
			}),
			..Default::default()
		};
		let mut render = SvgRender::new();
		List::new_from_item(mesh).render_svg(&mut render, &render_params);

		// Every face's path takes the same pattern, holding the placeholder for the one image of the paint
		let svg = render.svg.to_svg_string();
		let [image] = &render.deferred_images[..] else {
			panic!("expected one image of the paint, got {}: {}", render.deferred_images.len(), render.svg_defs)
		};
		let [pattern] = render.svg_defs.split(r#"<pattern id=""#).skip(1).collect::<Vec<_>>()[..] else {
			panic!("expected one pattern: {}", render.svg_defs)
		};
		let pattern_id = pattern.split('"').next().unwrap_or_default();
		assert!(pattern.contains(&deferred_image::image_markers(image.id).0), "{pattern}");
		assert_eq!(svg.matches(&format!(r##"fill="url(#{pattern_id})""##)).count(), face_count, "{svg}");
	}

	#[test]
	fn svg_paints_of_strokes_the_gpu_draws_are_seen_within_the_stroke_as_vello_paints_them() {
		use glam::UVec2;
		use graphic_types::vector_types::vector::style::Stroke;
		use kurbo::Shape;

		// A square 20 units across, stroked 4 units wide with noise
		let stroke = Stroke::new(4.);
		let mut square = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., 20., 20.).to_path(0.1));
		square.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_stroke(&stroke), Graphic::from(Generator::Noise)));
		let stroke_bounds = contours_stroke_inclusive_bounding_box(&ItemRef::Item(&square).contours(), DAffine2::IDENTITY, Some(&stroke)).expect("the stroke has bounds");

		let render_params = RenderParams {
			view: Some(Footprint {
				resolution: UVec2::splat(32),
				..Default::default()
			}),
			..Default::default()
		};
		let mut render = SvgRender::new();
		List::new_from_item(square).render_svg(&mut render, &render_params);

		// The paint's frame is the bounds of the stroke's outline, as in Vello, rather than the pattern's tile grown past them
		let [image] = &render.deferred_images[..] else {
			panic!("expected one image of the paint, got {}: {}", render.deferred_images.len(), render.svg_defs)
		};
		let frame = image.render_params.paint_frame.expect("the paint is seen within a frame");
		let [min, max] = (frame * Quad::from_box([DVec2::ZERO, DVec2::ONE])).bounding_box();
		assert!(
			min.abs_diff_eq(stroke_bounds[0], 1e-6) && max.abs_diff_eq(stroke_bounds[1], 1e-6),
			"{min} to {max}, not {stroke_bounds:?}"
		);
		assert!(
			image.bounds[0].cmplt(min).all() && image.bounds[1].cmpgt(max).all(),
			"the tile reaches past the stroke: {:?}",
			image.bounds
		);
	}

	#[test]
	fn svg_draws_a_channels_generator_as_the_content_its_channels_combine_into() {
		use glam::UVec2;

		// Channels with noise in the red one
		let mut generator = Item::new_from_element(Generator::Channels);
		ChannelsSettings {
			red: Graphic::from(Generator::Noise),
			..Default::default()
		}
		.stamp(&mut generator);

		let render_params = RenderParams {
			view: Some(Footprint {
				resolution: UVec2::splat(16),
				..Default::default()
			}),
			..Default::default()
		};
		let mut render = SvgRender::new();
		List::new_from_item(generator).render_svg(&mut render, &render_params);

		// The noise takes an image of its own, rather than all the channels combined taking one
		let generator_drawn = |image: &DeferredImage| match &image.content {
			DeferredContent::Item(Graphic::Generator(item)) => Some(*item.element()),
			_ => None,
		};
		let drawn: Vec<_> = render.deferred_images.iter().filter_map(generator_drawn).collect();
		assert_eq!(drawn, [Generator::Noise], "the generators drawn as the GPU's images");
	}

	#[test]
	fn svg_outlines_draw_no_image_of_a_generator() {
		use glam::UVec2;

		let render_params = RenderParams {
			view: Some(Footprint {
				resolution: UVec2::splat(16),
				..Default::default()
			}),
			render_mode: RenderMode::Outline,
			..Default::default()
		};
		let mut render = SvgRender::new();
		List::new_from_item(Item::new_from_element(Generator::Noise)).render_svg(&mut render, &render_params);

		assert!(render.deferred_images.is_empty(), "the noise has no geometry to outline");
	}

	#[test]
	fn svg_paints_holding_content_masked_by_a_generator_are_drawn_whole_as_the_gpus_image() {
		use glam::UVec2;
		use kurbo::Shape;

		// A rectangle filled with a group holding white, which noise masks at full density
		let mask = EffectOperation::Mask {
			mask: Graphic::from(Generator::Noise),
			mode: graphic_types::MaskMode::Luminance,
			density: 100.,
			feather: 0.,
			invert: false,
		};
		let white = Item::new_from_element(Color::WHITE).with_attribute(ATTR_EFFECTS, Effects::from_operations([mask]));
		let paint = Graphic::GraphicList(List::new_from_element(Graphic::ColorList(List::new_from_item(white))));
		let mut item = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., 20., 20.).to_path(0.1));
		item.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), paint));

		// The noise in the white's mask draws only as the GPU's image, so the paint is drawn whole as one
		let view = Footprint {
			resolution: UVec2::new(32, 32),
			..Default::default()
		};
		let render_params = RenderParams {
			view: Some(view),
			..Default::default()
		};
		let mut render = SvgRender::new();
		List::new_from_item(item).render_svg(&mut render, &render_params);
		let [image] = &render.deferred_images[..] else {
			panic!("expected the paint's image, got {}: {}", render.deferred_images.len(), render.svg_defs)
		};
		assert!(matches!(image.content, DeferredContent::Item(Graphic::GraphicList(_))), "{}", render.svg_defs);
	}

	#[test]
	fn svg_clipping_vectors_draw_in_the_space_they_are_placed_in() {
		use glam::UVec2;
		use kurbo::Shape;

		// A square 20 units across its own origin filled by a generator, in a group placing it 60 across and 45 down, clipping an orange square after it
		let mut generator_square = Vector::item_from_bezpath(&kurbo::Rect::new(-10., -10., 10., 10.).to_path(0.1));
		generator_square.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::from(Generator::Mandelbrot)));
		let mut vectors = List::new_from_item(generator_square);
		vectors.push(orange_square_item(&[], 1., 1.).with_attribute(ATTR_CLIPPING_MASK, true));
		let group = List::new_from_item(Item::new_from_element(Graphic::VectorList(vectors)).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(60., 45.))));

		let view = Footprint {
			resolution: UVec2::new(96, 64),
			..Default::default()
		};
		let render_params = RenderParams {
			view: Some(view),
			..Default::default()
		};
		let mut render = SvgRender::new();
		group.render_svg(&mut render, &render_params);

		// The images of the generator in the clipper and in the square drawn itself, placed in the square's own space, each cover all of the square
		let layouts = deferred_image_layouts(&render, view);
		assert_eq!(layouts.len(), 2, "{}", render.svg_defs);
		for (_, [min, max]) in layouts {
			assert!(min.cmple(DVec2::splat(-10.)).all() && max.cmpge(DVec2::splat(10.)).all(), "{min} to {max}");
		}
		let placed = DAffine2::from_translation(DVec2::new(60., 45.));
		assert!(render.deferred_images.iter().all(|image| image.user_to_document == placed));
	}

	#[test]
	fn svg_generator_images_cover_past_the_view_as_far_as_the_filters_reading_them_reach() {
		use glam::UVec2;
		use kurbo::Shape;

		let blur = graphic_types::EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 10.,
			box_blur: false,
			gamma: false,
		};
		let reach = blur.reach();
		let view = Footprint {
			resolution: UVec2::new(96, 64),
			..Default::default()
		};
		let render_params = RenderParams {
			view: Some(view),
			..Default::default()
		};
		let rectangle = |paint: Graphic| {
			let mut item = Vector::item_from_bezpath(&kurbo::Rect::new(-100., -100., 300., 300.).to_path(0.1));
			item.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), paint));
			item
		};

		// A rectangle past the view filled by a generator, blurred, so the blur reads the fill that far past the view
		let filled = rectangle(Graphic::from(Generator::Mandelbrot)).with_attribute(ATTR_EFFECTS, Effects::from_operations([blur.clone()]));
		let mut render = SvgRender::new();
		List::new_from_item(filled).render_svg(&mut render, &render_params);
		let [(_, [min, max])] = deferred_image_layouts(&render, view)[..] else {
			panic!("expected one image: {}", render.svg_defs)
		};
		assert!(min.cmple(DVec2::splat(-reach + 1e-6)).all() && max.cmpge(DVec2::new(96., 64.) + reach - 1e-6).all(), "{min} to {max}");

		// A generator layer in a group given edges by a mask and then blurred, so the blur reads it that far past the view too
		let mask = graphic_types::EffectOperation::Mask {
			mask: Graphic::VectorList(List::new_from_item(rectangle(Graphic::ColorList(List::new_from_element(Color::WHITE))))),
			mode: graphic_types::MaskMode::Luminance,
			density: 100.,
			feather: 0.,
			invert: false,
		};
		let group = Item::new_from_element(Graphic::GeneratorList(List::new_from_element(Generator::Mandelbrot))).with_attribute(ATTR_EFFECTS, Effects::from_operations([mask, blur]));
		let mut render = SvgRender::new();
		List::new_from_item(group).render_svg(&mut render, &render_params);
		let sizes: Vec<_> = deferred_image_layouts(&render, view).into_iter().map(|(size, _)| size).collect();
		let grown = (96. + 2. * reach, 64. + 2. * reach);
		assert!(
			matches!(sizes[..], [(width, height)] if (width as f64 - grown.0).abs() <= 1. && (height as f64 - grown.1).abs() <= 1.),
			"{sizes:?} for {grown:?}"
		);
	}

	#[test]
	fn svg_images_carry_out_their_adjustments_in_their_pixels() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// Vibrance, which no filter primitive expresses, followed by a blur, which one does
		let orange = Color::from_gamma_srgb_channels(1., 0.5, 0., 1.);
		let mut item = Item::new_from_element(Image::new(PixelGrid::new(2, 2, orange)));
		stamp_effect(&mut item, Effect::new(&EffectOperation::Adjustment(Adjustment::Vibrance { vibrance: 0., saturation: -100. })));
		stamp_effect(
			&mut item,
			Effect::new(&EffectOperation::Blur {
				radius_mask: Graphic::default(),
				radius: 1.,
				box_blur: false,
				gamma: false,
			}),
		);
		let image = List::new_from_item(item);

		let render_canvas_images = || {
			let mut render = SvgRender::new();
			image.render_svg(&mut render, &RenderParams::default());
			assert!(render.svg_defs.contains("feGaussianBlur") && !render.svg_defs.contains("feComponentTransfer"), "{}", render.svg_defs);
			render.image_data
		};

		// The canvas shows gray pixels, and a second render reuses them rather than sending another image
		let first = render_canvas_images();
		let [canvas] = first.values().collect::<Vec<_>>()[..] else {
			panic!("expected one canvas, got {}", first.len())
		};
		let [red, green, blue, _] = canvas.raster.data[0].to_gamma_srgb_channels();
		assert!((red - green).abs() < 1e-3 && (green - blue).abs() < 1e-3, "expected gray, got {:?}", [red, green, blue]);
		assert_eq!(render_canvas_images().keys().collect::<Vec<_>>(), first.keys().collect::<Vec<_>>());
	}

	#[test]
	fn svg_background_blurs_copy_what_lies_beneath_into_a_blurred_group_cut_to_the_content() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		let image = |transform: DAffine2| Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, transform);
		let mut glass = image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)));
		stamp_effect(
			&mut glass,
			Effect::new(&EffectOperation::BackgroundBlur {
				radius: 2.,
				box_blur: false,
				gamma: false,
			}),
		);
		let mut list = List::new_from_item(image(DAffine2::from_scale(DVec2::splat(20.))));
		list.push(glass);

		let mut render = SvgRender::new();
		list.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();

		// The image drawn first is wrapped in a group the glass copies, blurred, beneath its own unfiltered markup, and cut to it by a mask holding that markup
		let backdrop_start = svg.find(r#"<g id="backdrop-"#).expect("the backdrop is wrapped");
		let copy = svg.find(r##"<use href="#backdrop-"##).expect("the backdrop is copied");
		let glass = svg.rfind("<image").expect("the glass is drawn");
		assert!(backdrop_start < copy && copy < glass && !svg.contains("url(#effects-"), "{svg}");
		assert!(
			render.svg_defs.contains(r#"<feGaussianBlur stdDeviation="2" color-interpolation-filters="linearRGB" />"#),
			"{}",
			render.svg_defs
		);
		let mask = render.svg_defs.split("<mask").nth(1).expect("the backdrop is masked");
		assert!(mask.contains(r##"mask-type="alpha""##) && mask.contains("<image"), "{}", render.svg_defs);
	}

	#[test]
	fn endless_random_fields_leave_overlays_and_alpha_changes_to_the_effects_below_a_full_fill() {
		use core_types::transfer_curve::TransferCurve;
		use graphic_types::adjustment::CurvesSettings;
		use graphic_types::{Effect, EffectOperation, NoiseDistribution, stamp_effect};

		let overlay = EffectOperation::Adjustment(Adjustment::ColorOverlay {
			color: Color::RED,
			blend_mode: BlendMode::Normal,
			opacity: 100.,
		});
		let noise = EffectOperation::Speckle {
			amount: 20.,
			distribution: NoiseDistribution::Uniform,
			monochromatic: false,
			seed: 0,
		};
		let taken = |leading: &EffectOperation, fill: f64| {
			let mut item = Item::new_from_element(Color::BLUE).with_attribute(core_types::ATTR_OPACITY_FILL, fill);
			stamp_effect(&mut item, Effect::new(leading));
			stamp_effect(&mut item, Effect::new(&noise));
			let compositing = ItemRef::Item(&item).compositing(&RenderParams::default(), DAffine2::IDENTITY);
			endless_field_effects(&compositing).map(|(adjustments, _)| adjustments.len())
		};

		// The fill fades the paint and not the overlay, so the paint takes the overlay only at a full fill
		assert_eq!(taken(&overlay, 1.), Some(1));
		assert_eq!(taken(&overlay, 0.5), Some(0));

		// A fill fades the paint before an alpha curve bends it, so the paint takes the curve only at a full fill too
		let alpha_curve = EffectOperation::Adjustment(Adjustment::Curves(Box::new(CurvesSettings {
			alpha: TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.5, 0.8), DVec2::ONE]),
			..Default::default()
		})));
		assert_eq!(taken(&alpha_curve, 1.), Some(1));
		assert_eq!(taken(&alpha_curve, 0.5), Some(0));
	}

	#[test]
	fn endless_random_fields_keep_the_blend_ifs_among_the_effects_they_change() {
		use graphic_types::blend_if::BlendIfRanges;
		use graphic_types::{Effect, EffectOperation, NoiseDistribution, stamp_effect};

		// A Blend If hiding the darker half of the color as the paint's adjustment leaves it, which the noise's effects then carry out
		let mut ranges = BlendIfRanges::default();
		ranges.content.gray.range_start = 50.;
		let noise = EffectOperation::Speckle {
			amount: 20.,
			distribution: NoiseDistribution::Uniform,
			monochromatic: false,
			seed: 0,
		};
		let mut item = Item::new_from_element(Color::BLACK);
		for operation in [EffectOperation::Adjustment(Adjustment::Invert), EffectOperation::BlendIf(Box::new(ranges)), noise] {
			stamp_effect(&mut item, Effect::new(&operation));
		}

		let compositing = ItemRef::Item(&item).compositing(&RenderParams::default(), DAffine2::IDENTITY);
		let (adjustments, remaining) = endless_field_effects(&compositing).expect("the noise changes the color");
		assert_eq!(adjustments.len(), 1);
		assert!(matches!(remaining.operations().next(), Some(EffectOperation::BlendIf(_))), "{remaining:?}");
	}

	#[test]
	fn svg_endless_random_fields_fade_by_the_blend_ifs_content_ranges_alone() {
		use graphic_types::blend_if::BlendIfRanges;
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, NoiseDistribution, stamp_effect};

		// A noisy color over an image, with a Blend If reading its own tones and what lies beneath
		let mut ranges = BlendIfRanges::default();
		ranges.content.gray.range_start = 50.;
		ranges.underlying.gray.range_start = 50.;
		let noise = EffectOperation::Speckle {
			amount: 20.,
			distribution: NoiseDistribution::Uniform,
			monochromatic: false,
			seed: 0,
		};
		let mut color = Item::new_from_element(Color::WHITE);
		for operation in [EffectOperation::BlendIf(Box::new(ranges)), noise] {
			stamp_effect(&mut color, Effect::new(&operation));
		}
		let image = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::BLACK))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(20.)));

		let mut render = SvgRender::new();
		let render_params = RenderParams {
			for_export: true,
			view: Some(Footprint {
				resolution: glam::UVec2::splat(20),
				..Default::default()
			}),
			..Default::default()
		};
		List::new_from_item(image).render_svg(&mut render, &render_params);
		List::new_from_item(color).render_svg(&mut render, &render_params);

		// Only its own tones fade it, as on the GPU
		assert!(render.svg_defs.contains(r#"<filter id="effects-"#), "{}", render.svg_defs);
		assert!(!render.svg_defs.contains("blend-if-mask-"), "{}", render.svg_defs);
	}

	#[test]
	fn svg_endless_colors_fade_by_blend_ifs_where_they_read_the_color() {
		use graphic_types::blend_if::BlendIfRanges;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// Shown only where the gray is at least half, which isn't so of the blue an overlay paints or of black
		let mut ranges = BlendIfRanges::default();
		(ranges.content.gray.falloff_start, ranges.content.gray.range_start) = (50., 50.);
		let blend_if = EffectOperation::BlendIf(Box::new(ranges));
		let blue = EffectOperation::Adjustment(Adjustment::ColorOverlay {
			color: Color::BLUE,
			blend_mode: BlendMode::Normal,
			opacity: 100.,
		});
		let exposure = EffectOperation::Adjustment(Adjustment::Exposure {
			exposure: 0.1,
			offset: 0.,
			gamma_correction: 1.,
		});
		let svg_of = |color: Color, operations: &[EffectOperation]| {
			let mut item = Item::new_from_element(color);
			operations.iter().for_each(|operation| stamp_effect(&mut item, Effect::new(operation)));
			let mut render = SvgRender::new();
			List::new_from_item(item).render_svg(&mut render, &RenderParams::default());
			render.svg.to_svg_string()
		};

		// White painted blue and then exposed is read as blue, so it's hidden, as content with edges is
		let painted = svg_of(Color::WHITE, &[blue, exposure, blend_if.clone()]);
		assert!(painted.contains(r#"fill-opacity="0""#), "{painted}");

		// Translucent black made opaque before the Blend If reads it is hidden too
		let make_opaque = EffectOperation::default_for(graphic_types::EffectKind::MakeOpaque);
		let made_opaque = svg_of(Color::BLACK.with_alpha(0.5), &[make_opaque.clone(), blend_if.clone()]);
		assert!(made_opaque.contains(r#"fill-opacity="0""#), "{made_opaque}");

		// Black hidden by the Blend If stays hidden when made opaque after it, as content with edges does
		let hidden_then_made_opaque = svg_of(Color::BLACK, &[blend_if, make_opaque]);
		assert!(hidden_then_made_opaque.contains(r#"fill-opacity="0""#), "{hidden_then_made_opaque}");
	}

	#[test]
	fn endless_gradients_without_stops_fade_the_black_they_read_as_by_blend_ifs() {
		use graphic_types::blend_if::BlendIfRanges;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		let mut ranges = BlendIfRanges::default();
		ranges.content.gray.range_start = 50.;
		let empty = Gradient::from(Vec::<Color>::new());
		let mut item = Item::new_from_element(empty.clone());
		stamp_effect(&mut item, Effect::new(&EffectOperation::BlendIf(Box::new(ranges))));

		let paint = ItemRef::Item(&item).compositing(&RenderParams::default(), DAffine2::IDENTITY).endless_paint();
		let adjusted = paint.adjusted_gradient(&empty, GradientSettings::default(), 1.).map(|(gradient, _)| gradient);
		assert_eq!(adjusted, Some(Gradient::from(vec![Color::BLACK.with_alpha(0.)])));
	}

	#[test]
	fn endless_paint_overlays_paint_over_everything_where_a_blend_if_fades_the_content() {
		use graphic_types::blend_if::BlendIfRanges;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		let mut ranges = BlendIfRanges::default();
		ranges.content.gray.range_start = 50.;
		let overlay = EffectOperation::Adjustment(Adjustment::ColorOverlay {
			color: Color::RED,
			blend_mode: BlendMode::Multiply,
			opacity: 100.,
		});
		let paint = |color: Color| {
			let mut item = Item::new_from_element(color);
			stamp_effect(&mut item, Effect::new(&EffectOperation::BlendIf(Box::new(ranges))));
			stamp_effect(&mut item, Effect::new(&overlay));
			ItemRef::Item(&item).compositing(&RenderParams::default(), DAffine2::IDENTITY).endless_color_paint(color)
		};

		// A Blend If hiding the darker half of the color fades black like a fill, so a blended overlay paints over what shows through
		let hidden = paint(Color::BLACK);
		assert_eq!(hidden.overlays.len(), 1, "{:?}", hidden.adjustments);

		// White shows fully, so the overlay mixes into it as without the Blend If
		let shown = paint(Color::WHITE);
		assert!(shown.overlays.is_empty() && shown.adjustments.len() == 1, "{:?}", shown.overlays);
	}

	#[test]
	fn svg_masks_between_other_effects_cut_what_background_blurs_blur() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, MaskMode, stamp_effect};

		// A mask between the blur and an adjustment is carried out in the content's filter, and cuts the blurred copy in a mask of its own
		let image = |transform: DAffine2| Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, transform);
		let mut glass = image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)));
		let blur = EffectOperation::BackgroundBlur {
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		let mask = EffectOperation::Mask {
			mask: Graphic::from(Color::WHITE),
			mode: MaskMode::Luminance,
			density: 50.,
			feather: 0.,
			invert: false,
		};
		let exposure = EffectOperation::Adjustment(Adjustment::Exposure {
			exposure: 1.,
			offset: 0.,
			gamma_correction: 1.,
		});
		[blur, mask, exposure].iter().for_each(|operation| stamp_effect(&mut glass, Effect::new(operation)));
		let mut list = List::new_from_item(image(DAffine2::from_scale(DVec2::splat(20.))));
		list.push(glass);

		let mut render = SvgRender::new();
		list.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();

		let masked = svg.find(r#"<g mask="url(#mask-"#).expect("the copy is masked");
		let copy = svg.find(r##"<use href="#backdrop-"##).expect("the backdrop is copied");
		assert!(masked < copy && svg.contains("url(#effects-"), "{svg}");
	}

	#[test]
	fn svg_masks_trailing_a_background_blur_fade_its_copy_with_the_content_as_one_layer() {
		use graphic_types::{Effect, EffectOperation, MaskMode, stamp_effect};

		let mask = EffectOperation::Mask {
			mask: Graphic::from(Color::WHITE),
			mode: MaskMode::Luminance,
			density: 50.,
			feather: 0.,
			invert: false,
		};

		// Glass upright, and glass stretched twice as wide since its effects were stamped, which measure in a space of their own
		let stretched = DAffine2::from_translation(DVec2::new(10., 5.)) * DAffine2::from_scale(DVec2::new(20., 10.));
		for (case, placement, fading_group) in [
			("upright", None, r#"<g mask="url(#mask-"#),
			("stretched", Some(stretched), r#"<g transform="matrix(2,0,0,1,10,5)" mask="url(#mask-"#),
		] {
			let mut glass = white_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), true);
			stamp_effect(&mut glass, Effect::new(&mask));
			if let Some(placement) = placement {
				glass.set_attribute(ATTR_TRANSFORM, placement);
			}
			let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
			images.push(glass);

			let mut render = SvgRender::new();
			images.render_svg(
				&mut render,
				&RenderParams {
					for_export: true,
					..Default::default()
				},
			);
			let svg = render.svg.to_svg_string();

			// The mask is written once and applies once, as the GPU fades the finished layer: to a group in the effect space around the blurred copy and the content
			assert_eq!(render.svg_defs.matches(r#"<filter id="mask-strength-"#).count(), 1, "{case}: {}", render.svg_defs);
			assert_eq!(svg.matches(r#"mask="url(#mask-"#).count(), 1, "{case}: {svg}");
			let faded = element_markup(&svg, fading_group).unwrap_or_else(|| panic!("{case}: no group fades the copy with the content in {svg}"));
			assert!(faded.contains(r##"<use href="#backdrop-"##) && faded.contains("<image"), "{case}: {svg}");
			assert!(!render.svg_defs.contains("<feImage"), "{case}: the content's filter leaves the mask to the group: {}", render.svg_defs);
		}
	}

	#[test]
	fn svg_blend_ifs_weigh_the_content_in_its_filter_and_mask_every_layer_by_what_lies_beneath() {
		use graphic_types::blend_if::BlendIfRanges;
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		let image = |transform: DAffine2| Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, transform);
		let mut ranges = BlendIfRanges::default();
		ranges.content.gray.range_start = 40.;
		ranges.underlying.red.falloff_end = 60.;
		let mut item = image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)));
		stamp_effect(&mut item, Effect::new(&EffectOperation::default_for(graphic_types::EffectKind::DropShadow)));
		stamp_effect(&mut item, Effect::new(&EffectOperation::BlendIf(Box::new(ranges))));
		let mut list = List::new_from_item(image(DAffine2::from_scale(DVec2::splat(20.))));
		list.push(item);

		let mut render = SvgRender::new();
		list.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();

		// The content's own gray is looked up in a table of the range's weights within its filter, which fades it before the shadow is knocked out by it
		let effects_filter = render.svg_defs.split(r#"<filter id="effects-"#).nth(1).expect("the content is filtered");
		assert!(effects_filter.contains(r#"values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0.3 0.59 0.11 0 0.0000196"#), "{}", render.svg_defs);
		assert!(effects_filter.contains(r#"<feFuncA type="table" tableValues="0 "#), "{}", render.svg_defs);

		// What lies beneath is copied into a mask that filters it into its weights, which every layer takes
		let mask = render.svg_defs.split(r#"<mask id="blend-if-mask-"#).nth(1).expect("the layers are masked");
		assert!(mask.contains(r##"<use href="#backdrop-"##) && mask.contains(r#"filter="url(#blend-if-"#), "{}", render.svg_defs);
		assert!(svg.contains(r#"mask="url(#blend-if-mask-"#), "{svg}");
	}

	/// A 2 by 2 white raster placed by `transform` with a Blend If row of `ranges`, and a row of Vibrance after it if `deferred`, which no filter expresses.
	fn blend_if_image(transform: DAffine2, ranges: graphic_types::blend_if::BlendIfRanges, deferred: bool) -> Item<Image> {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		let mut image = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, transform);
		stamp_effect(&mut image, Effect::new(&EffectOperation::BlendIf(Box::new(ranges))));
		if deferred {
			stamp_effect(&mut image, Effect::new(&EffectOperation::Adjustment(Adjustment::Vibrance { vibrance: 0., saturation: -100. })));
		}
		image
	}

	#[test]
	fn svg_blend_ifs_mask_the_image_standing_in_for_content_no_filter_expresses_and_copy_no_canvases() {
		let mut ranges = graphic_types::blend_if::BlendIfRanges::default();
		ranges.underlying.gray.range_start = 50.;
		let backdrop = || blend_if_image(DAffine2::from_scale(DVec2::splat(20.)), Default::default(), false);
		let item = blend_if_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), ranges, true);

		// Exported, the image the GPU renders of the content takes the mask, with the image's markup beneath it in the copy
		let mut list = List::new_from_item(backdrop());
		list.push(item.clone());
		let mut render = SvgRender::new();
		list.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let deferred = render.deferred_images.first().expect("the content is deferred");
		assert!(deferred.mask.as_ref().is_some_and(|mask| mask.starts_with("url(#blend-if-mask-")), "{}", render.svg_defs);

		// In the viewport, the copy in the mask leaves out the canvases standing in for images, which a mask can't draw
		let mut list = List::new_from_item(backdrop());
		list.push(blend_if_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), ranges, false));
		let mut render = SvgRender::new();
		list.render_svg(&mut render, &RenderParams::default());
		let mask = render.svg_defs.split(r#"<mask id="blend-if-mask-"#).nth(1).expect("the layers are masked");
		assert!(
			!mask.contains("data-canvas-placeholder") && render.svg.to_svg_string().contains("data-canvas-placeholder"),
			"{}",
			render.svg_defs
		);
	}

	/// A 20 unit white image under `count` images, each a unit farther along the diagonal, hidden where light tones lie beneath them by Blend If.
	fn stacked_blend_ifs(count: usize) -> List<Image> {
		let mut ranges = graphic_types::blend_if::BlendIfRanges::default();
		ranges.underlying.gray.range_end = 40.;
		ranges.underlying.gray.falloff_end = 60.;

		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		for index in 0..count {
			images.push(blend_if_image(
				DAffine2::from_translation(DVec2::splat(index as f64)) * DAffine2::from_scale(DVec2::splat(10.)),
				ranges,
				false,
			));
		}
		images
	}

	/// The markup inside each mask fading layers by Blend If's ranges of what lies beneath, in the order they're written to the `defs`.
	fn blend_if_masks(defs: &str) -> Vec<&str> {
		defs.split(r#"<mask id="blend-if-mask-"#).skip(1).filter_map(|rest| rest.split("</mask>").next()).collect()
	}

	#[test]
	fn svg_blend_ifs_over_other_copies_of_what_lies_beneath_mask_by_an_embedded_image_of_it_rather_than_nested_copies() {
		// Exported, the lowest masks by a copy of what lies beneath in markup, while in the viewport a canvas draws the white image, which no mask can read, so it masks by an image too
		for (case, render_params, copies) in [
			(
				"exported",
				RenderParams {
					for_export: true,
					..Default::default()
				},
				1,
			),
			("in the viewport", RenderParams::default(), 0),
		] {
			for count in [2, 3, 5] {
				let mut render = SvgRender::new();
				stacked_blend_ifs(count).render_svg(&mut render, &render_params);

				// None is dropped and none holds another's copy
				let masks = blend_if_masks(&render.svg_defs);
				assert_eq!(masks.len(), count, "{case}, {count}: {}", render.svg_defs);
				for mask in &masks[..copies] {
					assert!(mask.contains(r##"<use href="#backdrop-"##) && !deferred_image::holds_image_markers(mask), "{case}, {count}: {mask}");
				}

				// The others mask by an image of the white image and the ones beneath them, reading no farther than the view, which a mask draws only when embedded
				assert_eq!(render.deferred_images.len(), count - copies, "{case}, {count}");
				for (index, image) in render.deferred_images.iter().enumerate() {
					let mask = masks[index + copies];
					assert_eq!(drawn_beneath(image), [index + copies + 1], "{case}, {count}");
					assert_eq!(image.margin, 0., "{case}, {count}");
					assert!(!image.render_params.to_canvas(), "{case}, {count}");
					assert!(mask.contains(&deferred_image::image_markers(image.id).0), "{case}, {count}: {mask}");
				}
			}
		}
	}

	#[test]
	fn svg_blend_ifs_where_no_image_can_replace_markup_leave_the_masks_beneath_out_of_theirs() {
		const COUNT: usize = 20;
		let mut render = SvgRender::new();
		let in_pattern = RenderParams {
			inside_pattern: true,
			..Default::default()
		};
		stacked_blend_ifs(COUNT).render_svg(&mut render, &in_pattern);

		// Every image is masked, only the lowest by a copy it references
		let masks = blend_if_masks(&render.svg_defs);
		assert!(render.deferred_images.is_empty());
		assert_eq!(masks.len(), COUNT, "{}", render.svg_defs);
		assert_eq!(render.svg_defs.matches(r##"<use href="#backdrop-"##).count(), 1, "{}", render.svg_defs);

		// Each above copies the images beneath without the masks they take, so it grows with them rather than doubling
		for (index, mask) in masks.iter().enumerate().skip(1) {
			assert!(mask.contains("<image") && !mask.contains("blend-if-mask-"), "mask {index}: {mask}");
			assert!(mask.len() <= (index + 1) * masks[1].len(), "mask {index} holds {} bytes against {}", mask.len(), masks[1].len());
		}
	}

	#[test]
	fn svg_blend_if_masks_stay_in_the_user_space_around_transformed_layers() {
		// The content is stretched twice as wide after its Blend If was stamped
		let mut ranges = graphic_types::blend_if::BlendIfRanges::default();
		ranges.underlying.gray.range_start = 50.;
		let mut item = blend_if_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), ranges, false);
		item.set_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(10., 5.)) * DAffine2::from_scale(DVec2::new(20., 10.)));
		let mut list = List::new_from_item(blend_if_image(DAffine2::from_scale(DVec2::splat(20.)), Default::default(), false));
		list.push(item);

		let mut render = SvgRender::new();
		list.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();

		// The mask goes on a group around the layer, which transforms into the stretched space within it
		let (before_mask, after_mask) = svg.split_once(r#"mask="url(#blend-if-mask-"#).expect("the layer is masked");
		let masked_tag = &before_mask[before_mask.rfind("<g").expect("a group takes the mask")..];
		assert!(!masked_tag.contains("transform"), "{svg}");
		assert!(after_mask.contains(r#"<g transform="matrix(2,0,0,1,10,5)""#), "{svg}");
	}

	/// The mask an item's layers take for its Blend If ranges of what lies beneath, in the viewport, over a white background with the `beneath` items, all over the item.
	fn viewport_blend_if_mask(beneath: Vec<Graphic>) -> (String, String, Vec<DeferredImage>) {
		let mut ranges = graphic_types::blend_if::BlendIfRanges::default();
		ranges.underlying.gray.range_end = 40.;
		ranges.underlying.gray.falloff_end = 60.;
		let item = blend_if_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), ranges, false);

		let mut list = List::new_from_element(Graphic::from(Color::WHITE));
		beneath.into_iter().for_each(|graphic| list.push(Item::new_from_element(graphic)));
		list.push(Item::new_from_element(Graphic::from(item)));
		let mut render = SvgRender::new();
		list.render_svg(&mut render, &RenderParams::default());

		let mask = render
			.svg_defs
			.split(r#"<mask id="blend-if-mask-"#)
			.nth(1)
			.and_then(|rest| rest.split("</mask>").next())
			.expect("the layers are masked");
		(mask.to_string(), render.svg.to_svg_string(), render.deferred_images)
	}

	#[test]
	fn svg_blend_ifs_in_the_viewport_over_canvases_mask_by_an_embedded_image_of_what_lies_beneath() {
		use graphic_types::raster_types::PixelGrid;

		// A dark photo the viewport draws through a canvas, partly covered by a white panel
		let photo = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::BLACK))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(20.)));
		let mut panel = orange_square_item(&[], 1., 1.).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(10.)));
		panel.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::WHITE))));
		let (mask, _, deferred_images) = viewport_blend_if_mask(vec![Graphic::from(photo), Graphic::VectorList(List::new_from_item(panel))]);

		// The mask can't draw the photo's canvas, so it reads an image the GPU renders of the white background, the photo, and the panel, embedded, as later readers' images are
		let [image] = &deferred_images[..] else {
			panic!("expected one image, got {}", deferred_images.len())
		};
		assert_eq!(drawn_beneath(image), [3]);
		assert!(!image.render_params.to_canvas());
		assert!(
			mask.contains(&deferred_image::image_markers(image.id).0) && !mask.contains("<foreignObject") && !mask.contains("deferred-cover"),
			"{mask}"
		);
	}

	#[test]
	fn svg_blend_ifs_in_the_viewport_read_shadows_and_the_gpus_images_beneath_through_an_image_of_them() {
		use graphic_types::EffectOperation;
		use graphic_types::raster_types::PixelGrid;

		// A photo, a square casting a shadow, and a square smeared by a Motion Blur, which the GPU renders as an image in place of its markup
		let photo = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::BLACK))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(20.)));
		let shadowed = orange_square(&[drop_shadow(180., 3., 0.)], 1., 1.);
		let smear = EffectOperation::MotionBlur {
			angle: 0.,
			distance: 4.,
			gamma: false,
		};
		let smeared = orange_square(&[smear], 1., 1.);
		let (mask, svg, deferred_images) = viewport_blend_if_mask(vec![Graphic::from(photo), Graphic::VectorList(shadowed), Graphic::VectorList(smeared)]);

		// The smear's image and the mask's image of all four beneath, which the GPU renders as it draws them, the shadow and the smear included
		let [smeared, beneath] = &deferred_images[..] else {
			panic!("expected two images, got {}", deferred_images.len())
		};
		assert!(matches!(smeared.content, DeferredContent::Item(_)));
		assert_eq!(drawn_beneath(beneath), [4]);

		// So the mask holds neither the shadow's filter nor the smear's stand-in markup to read
		let shadow_filter = svg.split(r#"filter="url(#effects-"#).nth(1).and_then(|rest| rest.split('"').next()).expect("the shadow is filtered");
		assert!(!mask.contains(shadow_filter) && !mask.contains(&deferred_image::image_markers(smeared.id).0), "{mask}");
		assert!(mask.contains(&deferred_image::image_markers(beneath.id).0), "{mask}");
	}

	#[test]
	fn svg_blend_ifs_read_what_lies_beneath_as_displayed_and_as_later_blend_ifs_read_it() {
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// A white image the viewport draws through a canvas, then a black square and a red one over it, each hidden by Blend If where light tones lie beneath
		let mut ranges = graphic_types::blend_if::BlendIfRanges::default();
		ranges.underlying.gray.range_end = 40.;
		ranges.underlying.gray.falloff_end = 60.;
		let square = |color: Color| {
			let mut square = orange_square_item(&[], 1., 1.).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(5.)));
			square.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(color))));
			stamp_effect(&mut square, Effect::new(&EffectOperation::BlendIf(Box::new(ranges))));
			square
		};
		let list: List<Graphic> = [
			Item::new_from_element(Graphic::ImageList(List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false)))),
			Item::new_from_element(Graphic::VectorList(List::new_from_item(square(Color::BLACK)))),
			Item::new_from_element(Graphic::VectorList(List::new_from_item(square(Color::RED)))),
		]
		.into_iter()
		.collect();
		let mut render = SvgRender::new();
		list.render_svg(&mut render, &RenderParams::default());

		// The black square reads the white image's pixels, which the GPU renders, rather than a stand-in for its canvas that would leave the square shown over white
		let masks = blend_if_masks(&render.svg_defs);
		let [black_beneath, red_beneath] = &render.deferred_images[..] else {
			panic!("expected two images, got {}", render.deferred_images.len())
		};
		assert_eq!(drawn_beneath(black_beneath), [1]);
		assert!(masks[0].contains(&deferred_image::image_markers(black_beneath.id).0) && !masks[0].contains("<rect"), "{}", masks[0]);

		// The red square reads the white image and the black square, hidden by its own Blend If as the GPU draws it, matching what's displayed
		assert_eq!(drawn_beneath(red_beneath), [2]);
		assert!(masks[1].contains(&deferred_image::image_markers(red_beneath.id).0), "{}", masks[1]);
	}

	#[test]
	fn blend_ifs_fade_a_solid_color_layer_by_its_one_weight() {
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		let mut ranges = graphic_types::blend_if::BlendIfRanges::default();
		ranges.content.gray.range_start = 60.;
		let mut red = Item::new_from_element(Color::RED);
		stamp_effect(&mut red, Effect::new(&EffectOperation::BlendIf(Box::new(ranges))));

		// Red's gray, level 77 (30.2%), lies just past halfway up the falloff to 60%
		let mut render = SvgRender::new();
		List::new_from_item(red).render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();
		assert!(svg.contains(r#"fill-opacity="0.503""#), "{svg}");
	}

	/// An image of a 2 by 2 white raster placed by `transform`, with a background blur if `glass`.
	fn white_image(transform: DAffine2, glass: bool) -> Item<Image> {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		let mut image = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, transform);
		if glass {
			let blur = EffectOperation::BackgroundBlur {
				radius: 2.,
				box_blur: false,
				gamma: false,
			};
			stamp_effect(&mut image, Effect::new(&blur));
		}
		image
	}

	#[test]
	fn svg_masks_fading_a_background_blur_with_the_content_carry_out_the_effects_of_their_own_graphics() {
		use graphic_types::{Effect, EffectOperation, MaskMode, stamp_effect};

		// A white raster covering the glass, feathered by an effect of its own stamped where it's drawn
		let placement = DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.));
		let mut feathered = white_image(placement, false);
		stamp_effect(&mut feathered, Effect::new(&EffectOperation::Feather { distance: 2. }));
		feathered.set_attribute(ATTR_TRANSFORM, DAffine2::IDENTITY);
		let mask = EffectOperation::Mask {
			mask: Graphic::Image(Box::new(feathered)),
			mode: MaskMode::Alpha,
			density: 100.,
			feather: 0.,
			invert: false,
		};
		let zero_blur = EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 0.,
			box_blur: false,
			gamma: false,
		};

		// Upright with a row changing nothing after the mask, so only the GPU's plan counts it as trailing, and stretched since stamping, measuring in a space of its own
		let stretched = DAffine2::from_translation(DVec2::new(10., 5.)) * DAffine2::from_scale(DVec2::new(20., 10.));
		for (case, operations, placed_since, fading_group) in [
			("upright", vec![mask.clone(), zero_blur], None, r#"<g mask="url(#mask-"#),
			("stretched", vec![mask], Some(stretched), r#"<g transform="matrix(2,0,0,1,10,5)" mask="url(#mask-"#),
		] {
			let mut glass = white_image(placement, true);
			operations.iter().for_each(|operation| stamp_effect(&mut glass, Effect::new(operation)));
			if let Some(placed_since) = placed_since {
				glass.set_attribute(ATTR_TRANSFORM, placed_since);
			}
			let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
			images.push(glass);

			let mut render = SvgRender::new();
			images.render_svg(
				&mut render,
				&RenderParams {
					for_export: true,
					..Default::default()
				},
			);
			let svg = render.svg.to_svg_string();

			// The feather's map, which the GPU renders, is of the mask graphic and stands in the mask fading the copy with the content
			let [map] = &render.effect_maps[..] else { panic!("{case}: {} maps", render.effect_maps.len()) };
			let Graphic::Image(raster) = &map.content else { panic!("{case}: not the mask's map") };
			let feathers = |effects: &Effects| effects.operations().any(|operation| matches!(operation, EffectOperation::Feather { .. }));
			assert!(raster.attribute::<Effects>(ATTR_EFFECTS).is_some_and(feathers), "{case}");

			let faded = element_markup(&svg, fading_group).unwrap_or_else(|| panic!("{case}: no group fades the copy with the content in {svg}"));
			let mask_id = faded.split(r#"mask="url(#"#).nth(1).and_then(|rest| rest.split(')').next()).unwrap_or_default();
			let fading_mask = element_markup(&render.svg_defs, &format!(r#"<mask id="{mask_id}""#)).unwrap_or_else(|| panic!("{case}: no mask {mask_id} in {}", render.svg_defs));
			assert!(fading_mask.contains(&format!("<!--effect-map-{}-->", map.id)), "{case}: {fading_mask}");
		}
	}

	/// The markup of the first element with an opening tag starting with `opening`, through its closing tag, so it holds just that element and those inside it.
	fn element_markup<'a>(markup: &'a str, opening: &str) -> Option<&'a str> {
		let start = markup.find(opening)?;
		let name = opening.strip_prefix('<')?.split([' ', '/', '>']).next()?;
		let (open, close) = (format!("<{name}"), format!("</{name}>"));

		// Its closing tag is the one returning the nesting of tags of its name to none
		let (mut depth, mut index) = (0, start);
		while let Some(offset) = markup[index..].find('<') {
			let tag_start = index + offset;
			index = tag_start + markup[tag_start..].find('>')? + 1;
			let tag = &markup[tag_start..index];

			if tag == close {
				depth -= 1;
				if depth == 0 {
					return Some(&markup[start..index]);
				}
			} else if tag.strip_prefix(&open).is_some_and(|rest| rest.starts_with([' ', '>'])) && !tag.ends_with("/>") {
				depth += 1;
			}
		}
		None
	}

	#[test]
	fn svg_background_blurs_in_a_clipping_artboard_copy_in_its_own_space_and_clip() {
		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		images.push(white_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), true));
		let mut artboards = List::new_from_element(Artboard::new(List::new_from_element(Graphic::ImageList(images))));
		artboards.set_attribute(ATTR_LOCATION, 0, DVec2::new(100., 50.));
		artboards.set_attribute(ATTR_DIMENSIONS, 0, DVec2::splat(40.));
		artboards.set_attribute(ATTR_CLIP, 0, true);

		let mut render = SvgRender::new();
		artboards.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();

		// The copies of the artboard's background and of the image in the group inside it lie in its translated space, clipped by it as the originals are
		let clipped = svg.split(r#"<g clip-path="url(#artboard-"#).nth(1);
		let copies = clipped.and_then(|rest| rest.split("</g>").next()).expect("the copies are clipped");
		assert!(copies.matches(r##"<use href="#backdrop-"##).count() == 2 && !copies.contains("transform"), "{svg}");
	}

	#[test]
	fn svg_background_blurs_within_a_clipping_base_copy_nothing_into_its_clip() {
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// A group of an image and glass over it clips an orange square, with a blur keeping the glass's background blur in the clip
		let blur = EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		let mut glass = white_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), true);
		stamp_effect(&mut glass, Effect::new(&blur));
		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		images.push(glass);
		let clipped = Item::new_from_element(Graphic::VectorList(List::new_from_item(orange_square_item(&[], 1., 1.).with_attribute(ATTR_CLIPPING_MASK, true))));
		let list: List<Graphic> = [Item::new_from_element(Graphic::ImageList(images)), clipped].into_iter().collect();

		let mut render = SvgRender::new();
		list.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);

		// The glass copies the image beneath it where the group is drawn, but not in the clip
		let svg = render.svg.to_svg_string();
		assert_eq!(svg.matches(r##"<use href="#backdrop-"##).count(), 1, "{svg}");
		let clip = clip_def(&render);
		assert!(clip.contains("filter=") && !clip.contains("backdrop-"), "{clip}");
	}

	#[test]
	fn svg_background_blurs_measure_in_their_effect_space() {
		// The glass is stretched twice as wide after its blur was stamped
		let mut glass = white_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), true);
		glass.set_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(10., 5.)) * DAffine2::from_scale(DVec2::new(20., 10.)));
		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		images.push(glass);

		let mut render = SvgRender::new();
		images.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();

		// The copy is blurred by the stamped radius within the stretched space, which the blurred group is then placed by
		assert!(render.svg_defs.contains(r#"stdDeviation="2""#), "{}", render.svg_defs);
		assert!(svg.contains(r#"<g transform="matrix(2,0,0,1,10,5)"><g mask="url(#backdrop-mask-"#), "{svg}");
		assert!(svg.contains(r##"<g transform="matrix(0.5,0,0,1,-5,-5)"><use href="#backdrop-"##), "{svg}");
	}

	/// A 20 unit white image under `panes` panes of 10 unit glass, each a unit farther along the diagonal.
	fn stacked_glass(panes: usize) -> List<Image> {
		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		for index in 0..panes {
			images.push(white_image(DAffine2::from_translation(DVec2::splat(index as f64)) * DAffine2::from_scale(DVec2::splat(10.)), true));
		}
		images
	}

	/// The SVG render of `graphic` for an export.
	fn exported(graphic: &impl Render) -> SvgRender {
		let mut render = SvgRender::new();
		let render_params = RenderParams {
			for_export: true,
			..Default::default()
		};
		graphic.render_svg(&mut render, &render_params);
		render
	}

	/// How many items of each content drawn beneath it the image of what lies beneath content holds, in order.
	fn drawn_beneath(image: &DeferredImage) -> Vec<usize> {
		match &image.content {
			DeferredContent::Beneath { drawn, .. } => drawn.iter().map(|drawn| drawn.count).collect(),
			DeferredContent::Item(_) => panic!("expected an image of what lies beneath"),
		}
	}

	/// The outline in the document cutting what an image of what lies beneath content holds, if any does.
	fn clip_outline_beneath(image: &DeferredImage) -> Option<&BezPath> {
		match &image.content {
			DeferredContent::Beneath { clip, .. } => clip.as_ref(),
			DeferredContent::Item(_) => panic!("expected an image of what lies beneath"),
		}
	}

	/// The bounds in the document of the outline cutting what an image of what lies beneath content holds, if any does.
	fn clip_beneath(image: &DeferredImage) -> Option<[DVec2; 2]> {
		let bounds = clip_outline_beneath(image)?.bounding_box();
		Some([DVec2::new(bounds.x0, bounds.y0), DVec2::new(bounds.x1, bounds.y1)])
	}

	/// Whether the outline cutting what an image of what lies beneath content holds covers the `point`, filled by the nonzero rule.
	fn clip_beneath_covers(image: &DeferredImage, point: kurbo::Point) -> bool {
		clip_outline_beneath(image).is_some_and(|outline| svg_backdrop::closed_subpaths(outline).winding(point) != 0)
	}

	/// The attributes of the innermost group open around the markers of the deferred `image` in the `svg`.
	fn group_around_image<'a>(svg: &'a str, image: &DeferredImage) -> &'a str {
		let (opening, _) = deferred_image::image_markers(image.id);
		let position = svg.find(&opening).unwrap_or_else(|| panic!("no markers of the image in {svg}"));
		svg[..position].rsplit("<g ").next().unwrap_or_default()
	}

	#[test]
	fn svg_background_blurs_over_no_other_copy_what_lies_beneath_as_markup() {
		let render = exported(&stacked_glass(1));
		let svg = render.svg.to_svg_string();

		// The lone pane copies the image beneath it in markup, leaving nothing for the GPU to render
		assert_eq!(svg.matches(r##"<use href="#backdrop-"##).count(), 1, "{svg}");
		assert!(render.deferred_images.is_empty() && !deferred_image::holds_image_markers(&svg), "{svg}");
	}

	#[test]
	fn svg_background_blurs_over_others_blur_an_image_of_what_lies_beneath_rather_than_nested_copies() {
		for panes in [2, 3, 5] {
			let render = exported(&stacked_glass(panes));
			let svg = render.svg.to_svg_string();

			// Only the lowest pane copies what lies beneath it in markup, since a copy for any pane above would hold that copy
			assert_eq!(svg.matches(r##"<use href="#backdrop-"##).count(), 1, "{panes} panes: {svg}");
			assert_eq!(render.deferred_images.len(), panes - 1, "{panes} panes");

			// Every pane above blurs an image of the image and the panes beneath it, which covers the blur's region, the pane's square grown by three radii
			for (index, image) in render.deferred_images.iter().enumerate() {
				assert_eq!(drawn_beneath(image), [index + 2], "{panes} panes");
				assert!(group_around_image(&svg, image).starts_with(r#"filter="url(#background-blur-"#), "{panes} panes: {svg}");

				let corner = index as f64 + 1.;
				assert_eq!(image.bounds, [DVec2::splat(corner - 6.), DVec2::splat(corner + 16.)], "{panes} panes");
				assert_eq!(image.margin, 6., "{panes} panes");
			}

			// So none reads nothing, and the GPU renders each offscreen
			assert_eq!(render.svg_defs.matches("<feGaussianBlur").count(), panes, "{panes} panes: {}", render.svg_defs);
			assert_eq!(svg.matches(r#"style="isolation: isolate""#).count(), panes, "{panes} panes: {svg}");
		}
	}

	#[test]
	fn svg_glass_reading_nothing_beneath_it_still_isolates_what_it_holds() {
		let glass = white_image(DAffine2::from_scale(DVec2::splat(10.)), true);
		let render = exported(&List::new_from_item(glass));
		let svg = render.svg.to_svg_string();

		// The glass drawn first copies nothing, but the GPU still renders it offscreen as it does glass over something
		assert!(!svg.contains("backdrop-") && render.deferred_images.is_empty(), "{svg}");
		assert_eq!(svg.matches(r#"style="isolation: isolate""#).count(), 1, "{svg}");
	}

	#[test]
	fn svg_background_blurs_over_a_group_holding_a_copy_blur_an_image_of_the_group() {
		// A faded group of an image and glass, then glass over the group
		let mut inside = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(10.)), false));
		inside.push(white_image(DAffine2::from_translation(DVec2::splat(2.)) * DAffine2::from_scale(DVec2::splat(5.)), true));
		let group = Item::new_from_element(Graphic::ImageList(inside)).with_attribute(ATTR_OPACITY, 0.5_f64);
		let glass = white_image(DAffine2::from_translation(DVec2::splat(4.)) * DAffine2::from_scale(DVec2::splat(10.)), true);
		let list: List<Graphic> = [group, Item::new_from_element(Graphic::ImageList(List::new_from_item(glass)))].into_iter().collect();

		let render = exported(&list);
		let svg = render.svg.to_svg_string();

		// The glass inside copies what the group drew beneath it, so the glass over the group, whose backdrop holds that copy, blurs an image of the group
		assert_eq!(svg.matches(r##"<use href="#backdrop-"##).count(), 1, "{svg}");
		let [image] = &render.deferred_images[..] else {
			panic!("expected one image, got {}", render.deferred_images.len())
		};
		assert_eq!(drawn_beneath(image), [1]);
	}

	#[test]
	fn svg_background_blur_images_in_artboards_hold_their_backgrounds() {
		for clip in [false, true] {
			let mut artboards = List::new_from_element(Artboard::new(List::new_from_element(Graphic::ImageList(stacked_glass(2)))));
			artboards.set_attribute(ATTR_LOCATION, 0, DVec2::new(100., 50.));
			artboards.set_attribute(ATTR_DIMENSIONS, 0, DVec2::splat(40.));
			artboards.set_attribute(ATTR_CLIP, 0, clip);

			let render = exported(&artboards);
			let svg = render.svg.to_svg_string();

			// Beneath the upper pane lie the artboard without its content, then the image and lower pane inside it
			let [image] = &render.deferred_images[..] else {
				panic!("clip {clip}: expected one image, got {}", render.deferred_images.len())
			};
			assert_eq!(drawn_beneath(image), [1, 2], "clip {clip}");
			assert_eq!(image.user_to_document, DAffine2::from_translation(DVec2::new(100., 50.)), "clip {clip}");

			// A clipping artboard cuts its image, and what the image holds, as it clips copies
			let around = group_around_image(&svg, image);
			let expected = if clip { r#"clip-path="url(#artboard-"# } else { r#"filter="url(#background-blur-"# };
			assert!(around.starts_with(expected), "clip {clip}: {svg}");
			let expected_clip = clip.then_some([DVec2::new(100., 50.), DVec2::new(140., 90.)]);
			assert_eq!(clip_beneath(image), expected_clip, "clip {clip}");
		}
	}

	#[test]
	fn svg_background_blur_images_inside_a_clipping_mask_are_cut_by_its_outline() {
		// A square clipping a group of an image and two panes of glass
		let base = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., 8., 8.).to_path(0.1)).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(3.)));

		// The upper pane's image holds what lies beneath it cut by the square, as the copy for the lower pane is cut by its clip path
		let image = image_beneath_clipped_glass(List::new_from_item(base));
		assert_eq!(clip_beneath(&image), Some([DVec2::splat(3.), DVec2::splat(11.)]));
	}

	/// The image of what lies beneath the upper of two panes of glass over an image, in a group the `base` vectors clip.
	fn image_beneath_clipped_glass(base: List<Vector>) -> DeferredImage {
		let group = Item::new_from_element(Graphic::ImageList(stacked_glass(2))).with_attribute(ATTR_CLIPPING_MASK, true);
		let list: List<Graphic> = [Item::new_from_element(Graphic::VectorList(base)), Item::new_from_element(Graphic::Graphic(Box::new(group)))]
			.into_iter()
			.collect();

		let render = exported(&list);
		let [image] = &render.deferred_images[..] else {
			panic!("expected one image, got {}", render.deferred_images.len())
		};
		image.clone()
	}

	/// A vector of linear `paths` through the `points` they index, each path a run of segments, closed by ending where it starts.
	fn vector_of_paths(points: &[(f64, f64)], paths: &[&[u32]]) -> Item<Vector> {
		use core_types::list::{ATTR_CURVE_TYPE, ATTR_ID};
		use graphic_types::vector_types::vector::{CurveType, PointId, SegmentId};

		let mut vector = Vector::default();
		let mut point_id = PointId::ZERO;
		for (index, &(x, y)) in points.iter().enumerate() {
			vector.0.push(Item::new_from_element(DVec2::new(x, y)));
			vector.0.set_attribute(ATTR_ID, index, point_id.next_id());
		}

		let mut path_list = List::new();
		let mut segment_id = SegmentId::ZERO;
		for references in paths {
			let mut path = Path::from_references(references.iter().copied());
			for span in 0..references.len() - 1 {
				path.0.set_attribute(ATTR_ID, span, segment_id.next_id());
			}
			path_list.push(Item::new_from_element(path).with_attribute(ATTR_CURVE_TYPE, CurveType::Linear));
		}
		Item::new_from_element(vector).with_attribute(ATTR_PATHS, path_list)
	}

	#[test]
	fn svg_background_blur_images_inside_a_branching_clipping_mask_are_cut_by_the_faces_it_fills() {
		// A diamond in a 10 unit square, its twelve walls separate segments branching at every point, so SVG fills its five faces
		let corners_and_midpoints = [(0., 0.), (10., 0.), (10., 10.), (0., 10.), (5., 0.), (10., 5.), (5., 10.), (0., 5.)];
		let walls: [&[u32]; 12] = [&[0, 4], &[1, 4], &[1, 5], &[2, 5], &[2, 6], &[3, 6], &[3, 7], &[0, 7], &[4, 5], &[5, 6], &[6, 7], &[4, 7]];
		let mesh = vector_of_paths(&corners_and_midpoints, &walls).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(3.)));
		assert!(ItemRef::Item(&mesh).fills_faces());
		let image = image_beneath_clipped_glass(List::new_from_item(mesh.clone()));

		// The shapes cover what the faces cover, the whole square, rather than nothing as the wall segments enclose, sampled off every wall
		let faces = ItemRef::Item(&mesh).faces();
		let placement = Affine::translate((3., 3.));
		for index in 0..56 * 56 {
			let point = kurbo::Point::new((index % 56) as f64 * 0.25 + 0.1, (index / 56) as f64 * 0.25 + 0.2);
			let in_faces = faces.iter().any(|face| (placement * face).winding(point) != 0);
			assert_eq!(clip_beneath_covers(&image, point), in_faces, "at {point:?}");
			assert_eq!(in_faces, (3. ..13.).contains(&point.x) && (3. ..13.).contains(&point.y), "at {point:?}");
		}
	}

	#[test]
	fn svg_background_blur_images_inside_a_clipping_mask_keep_every_shape_it_fills_whatever_their_windings() {
		// Two triangles from the origin, crossing as one loop through their shared corners, a spur making the vector branch, and a rectangle inside the lower lobe
		let points = [(0., 0.), (10., 10.), (0., 10.), (6., 0.), (0., -2.), (2., 0.5), (4., 0.5), (4., 1.5), (2., 1.5)];
		let vector = vector_of_paths(&points, &[&[0, 1, 2], &[0, 3, 2], &[0, 4], &[5, 6, 7, 8, 5]]);
		assert!(ItemRef::Item(&vector).fills_faces());
		let image = image_beneath_clipped_glass(List::new_from_item(vector.clone()));

		// Within the rectangle, the faces' windings cancel, so one path joining them would leave it out, though SVG fills each face apart and covers it
		let middle = kurbo::Point::new(3., 1.);
		let faces = ItemRef::Item(&vector).faces();
		assert_eq!(faces.iter().map(|face| face.winding(middle)).sum::<i32>(), 0, "the faces cancel within the rectangle");
		assert!(faces.iter().any(|face| face.winding(middle) != 0), "a face covers the rectangle");

		// The outline unites the shapes, covering the rectangle, both lobes where the triangles cross, and the triangles' contours, but nothing past them
		for (x, y) in [(3., 1.), (5., 0.5), (3., 8.), (1., 5.)] {
			assert!(clip_beneath_covers(&image, kurbo::Point::new(x, y)), "({x}, {y}) is covered");
		}
		for (x, y) in [(8., 3.), (9., 1.), (-1., 5.)] {
			assert!(!clip_beneath_covers(&image, kurbo::Point::new(x, y)), "({x}, {y}) is past every shape");
		}
	}

	#[test]
	fn svg_background_blur_images_inside_a_clipping_mask_of_coincident_shapes_are_cut_by_one_of_them() {
		// Two coincident stripes half a unit wide, which unite into one
		let stripe = || Vector::item_from_bezpath(&kurbo::Rect::new(3., 3., 3.5, 11.).to_path(0.1));
		let image = image_beneath_clipped_glass([stripe(), stripe()].into_iter().collect());

		let outline = clip_outline_beneath(&image).expect("the stripes cut the image");
		assert!((outline.area().abs() - 4.).abs() < 1e-6, "the outline spans one stripe's area, not {}", outline.area());
		assert!(clip_beneath_covers(&image, kurbo::Point::new(3.25, 7.)));
	}

	#[test]
	fn svg_background_blurs_where_no_image_can_replace_markup_leave_the_copies_beneath_out_of_theirs() {
		const PANES: usize = 20;
		let mut render = SvgRender::new();
		let in_pattern = RenderParams {
			inside_pattern: true,
			..Default::default()
		};
		stacked_glass(PANES).render_svg(&mut render, &in_pattern);
		let svg = render.svg.to_svg_string();

		// Nothing replaces a pattern's markup with images, so only the lowest pane references a copy, and every pane shows what lies beneath it blurred
		assert!(render.deferred_images.is_empty(), "{svg}");
		assert_eq!(svg.matches(r##"<use href="#backdrop-"##).count(), 1, "{svg}");
		assert_eq!(render.svg_defs.matches("<feGaussianBlur").count(), PANES, "{}", render.svg_defs);
		assert_eq!(svg.matches(r#"<g mask="url(#backdrop-mask-"#).count(), PANES, "{svg}");

		// Each copy above holds the image and the panes beneath, but no copy of theirs, so it grows with the panes beneath it rather than doubling
		let blurred: Vec<&str> = (svg.match_indices(r#"<g filter="url(#background-blur-"#))
			.filter_map(|(start, _)| element_markup(&svg[start..], r#"<g filter="url(#background-blur-"#))
			.collect();
		assert_eq!(blurred.len(), PANES, "{svg}");
		for (index, copy) in blurred.iter().enumerate().skip(1) {
			let inside = copy.split_once('>').map_or("", |(_, inside)| inside);
			assert!(
				inside.contains("<image") && !inside.contains("background-blur-") && !inside.contains("backdrop-mask-"),
				"pane {index}: {copy}"
			);
			assert!(copy.len() <= (index + 1) * blurred[1].len(), "pane {index} copies {} bytes against {}", copy.len(), blurred[1].len());
		}
	}

	#[test]
	fn svg_background_blurs_in_the_viewport_copy_the_canvases_beneath_as_markup() {
		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		images.push(white_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), true));

		let mut render = SvgRender::new();
		images.render_svg(&mut render, &RenderParams::default());
		let svg = render.svg.to_svg_string();

		// A `<use>` copy would leave out the canvas standing in for the image beneath, so its markup is repeated, once more for the copy
		assert!(!svg.contains("<use"), "{svg}");
		assert_eq!(svg.matches("data-canvas-placeholder").count(), 3, "{svg}");
	}

	#[test]
	fn svg_content_with_only_a_background_blur_isolates_what_it_holds() {
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// An image, then a group with a background blur holding an image and glass of its own
		let mut inside = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(10.)), false));
		inside.push(white_image(DAffine2::from_translation(DVec2::splat(2.)) * DAffine2::from_scale(DVec2::splat(5.)), true));
		let mut group = Item::new_from_element(Graphic::ImageList(inside));
		let blur = EffectOperation::BackgroundBlur {
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		stamp_effect(&mut group, Effect::new(&blur));
		let beneath = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		let mut list = List::new_from_element(Graphic::ImageList(beneath));
		list.push(group);

		let mut render = SvgRender::new();
		list.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();

		// The group takes no filter, so it isolates its content itself, as the GPU's offscreen render of it does
		let isolated = svg.find(r#"<g style="isolation: isolate">"#).expect("the group isolates its content");

		// So the glass inside copies only the image the group drew before it, which is wrapped inside the group
		let copied: Vec<&str> = svg.split(r##"<use href="#"##).skip(1).filter_map(|rest| rest.split('"').next()).collect();
		assert_eq!(copied.len(), 2, "{svg}");
		let wrapped = |id: &str| svg.find(&format!(r#"<g id="{id}">"#)).expect("the copied content is wrapped");
		assert!(wrapped(copied[0]) < isolated && isolated < wrapped(copied[1]), "{svg}");
	}

	/// For each filter in the `defs`, how many Gaussian blurs it holds and how many a browser runs, since it redoes a primitive's result for every primitive reading it.
	fn gaussian_blurs_in_filters(defs: &str) -> Vec<(usize, usize)> {
		let filters = defs.split("<filter ").skip(1).map(|filter| filter.split("</filter>").next().unwrap_or_default());
		filters
			.map(|filter| {
				// Each primitive at the filter's top level: whether it's a Gaussian blur, its result, and the results it and its children read
				let mut primitives: Vec<(bool, String, Vec<String>)> = Vec::new();
				let mut depth = 0_i32;
				for tag in filter.split('<').skip(1).map(|tag| tag.split('>').next().unwrap_or_default()) {
					if tag.starts_with('/') {
						depth -= 1;
						continue;
					}
					let attribute = |name: &str| tag.split(&format!(r#" {name}=""#)).nth(1).and_then(|rest| rest.split('"').next()).map(str::to_string);
					let reads = ["in", "in2"].into_iter().filter_map(attribute);
					match (depth, primitives.last_mut()) {
						(0, _) => primitives.push((tag.starts_with("feGaussianBlur"), attribute("result").unwrap_or_default(), reads.collect())),
						(_, Some((_, _, read))) => read.extend(reads),
						_ => {}
					}
					if !tag.ends_with('/') && !tag.starts_with('!') {
						depth += 1;
					}
				}

				// A result runs its own blur and those of everything it reads, each time it's read
				let mut blurs_run: HashMap<String, usize> = HashMap::new();
				for (gaussian, result, reads) in &primitives {
					let read = reads.iter().map(|read| blurs_run.get(read).copied().unwrap_or_default()).sum::<usize>();
					blurs_run.insert(result.clone(), *gaussian as usize + read);
				}
				let held = primitives.iter().filter(|(gaussian, _, _)| *gaussian).count();
				(held, primitives.last().and_then(|(_, result, _)| blurs_run.get(result).copied()).unwrap_or_default())
			})
			.collect()
	}

	#[test]
	fn svg_background_blurs_before_chained_masked_radius_blurs_copy_what_lies_beneath_without_multiplying_their_work() {
		use graphic_types::{Effect, EffectOperation, MaskMode, stamp_effect};

		// Glass with a mask after its background blur, then three masked radius blurs
		let mask = EffectOperation::Mask {
			mask: Graphic::Image(Box::new(white_image(DAffine2::from_scale(DVec2::splat(10.)), false))),
			mode: MaskMode::Alpha,
			density: 100.,
			feather: 0.,
			invert: false,
		};
		let masked_radius_blur = EffectOperation::Blur {
			radius_mask: Graphic::from(Color::WHITE),
			radius: 8.,
			box_blur: false,
			gamma: false,
		};
		let mut glass = white_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), true);
		stamp_effect(&mut glass, Effect::new(&mask));
		(0..3).for_each(|_| stamp_effect(&mut glass, Effect::new(&masked_radius_blur)));

		// Each masked radius blur starts a filter of its own, reading a fresh source
		let effects = glass.attribute::<Effects>(ATTR_EFFECTS).expect("the glass has effects");
		assert_eq!(svg_runs(effects).into_iter().map(|(_, rows)| rows).collect::<Vec<_>>(), [0..2, 2..3, 3..4, 4..5]);

		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		images.push(glass);
		let mut render = SvgRender::new();
		images.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();

		// So a browser runs each Gaussian blur once, rather than once for each level of every blur before it
		let blurs = gaussian_blurs_in_filters(&render.svg_defs);
		assert_eq!(blurs.iter().filter(|(held, _)| *held > 1).count(), 3, "{blurs:?}");
		assert!(blurs.iter().all(|(held, run)| run == held), "{blurs:?}");

		// The last filter still draws what lies beneath, cut to the glass before its effects and by its mask, as the GPU cuts it by the run's starting content and masks
		assert!(svg.contains(r##"<use href="#backdrop-"##) && svg.contains(r#"<g mask="url(#mask-"#), "{svg}");
		let cut = render.svg_defs.split(r#"<mask id="backdrop-mask-"#).nth(1).and_then(|rest| rest.split("</mask>").next());
		assert!(cut.is_some_and(|cut| cut.contains("<image") && !cut.contains("filter=")), "{}", render.svg_defs);
	}

	#[test]
	fn svg_layers_after_a_masked_radius_blur_know_of_the_background_blur_before_it() {
		use graphic_types::EffectOperation;

		// Half-filled glass with a multiplying inner shadow after two masked radius blurs
		let background_blur = EffectOperation::BackgroundBlur {
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		let masked_radius_blur = EffectOperation::Blur {
			radius_mask: Graphic::from(Color::WHITE),
			radius: 8.,
			box_blur: false,
			gamma: false,
		};
		let inner_shadow = EffectOperation::InnerShadow {
			color: Color::RED,
			blend_mode: BlendMode::Multiply,
			angle: 180.,
			distance: 3.,
			choke: 0.,
			size: 0.,
			contour: Default::default(),
		};
		let operations = [background_blur, masked_radius_blur.clone(), masked_radius_blur, inner_shadow];

		// What lies beneath covers the content's layer, so the GPU draws the shadow's part through the fill over the content
		let planned = EffectLayers::plan(&Effects::from_operations(operations.clone()), BlendMode::Normal, 0.5, true);
		let over = |part: &LayerPart| matches!(part, LayerPart::Piece(piece) if piece.place == PiecePlace::Through { over: true });
		let layers_over = |content_layer: usize| planned.layers[content_layer + 1..].iter().any(|layer| layer.parts.iter().any(over));
		assert!(planned.content_layer().is_some_and(layers_over), "{planned:?}");

		// SVG draws that part in the layer after the content's too, from the last filter, which the blurs split off from the background blur
		let beneath = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		let mut list = List::new_from_element(Graphic::ImageList(beneath));
		list.push(Item::new_from_element(Graphic::VectorList(orange_square(&operations, 0.5, 1.))));
		let mut render = SvgRender::new();
		list.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();
		let content = svg.find(r#"<g id="effects-content-"#).expect("the content is referenced by another layer");
		let copy = svg.find(r##"<use href="#effects-content-"##).expect("another layer copies the content");
		assert!(svg.contains(r##"<use href="#backdrop-"##) && content < copy, "{svg}");
	}

	#[test]
	fn svg_layers_in_the_viewport_copy_content_holding_deferred_content_as_markup() {
		use graphic_types::EffectOperation;

		// A group with a shadow in a layer of its own, holding a square with a twirl, which SVG defers to an image
		let mut red_shadow = drop_shadow(180., 3., 0.);
		if let EffectOperation::DropShadow { color, .. } = &mut red_shadow {
			*color = Color::RED;
		}
		let twirl = EffectOperation::Twirl {
			angle: 90.,
			transform: DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)),
		};
		let mut group = Item::new_from_element(Graphic::VectorList(orange_square(&[twirl], 1., 1.)));
		group.set_attribute(ATTR_EFFECTS, Effects::from_operations([red_shadow]));
		let list = List::new_from_item(group);
		let svg = |render_params: &RenderParams| {
			let mut render = SvgRender::new();
			list.render_svg(&mut render, render_params);
			render.svg.to_svg_string()
		};

		// In the viewport, the deferred image draws to a canvas, which a `<use>` copy would leave out, so each layer holds the markup standing in for it
		let in_viewport = svg(&RenderParams::default());
		assert!(!in_viewport.contains("<use") && in_viewport.matches("<!--deferred-image-").count() == 2, "{in_viewport}");

		// An export embeds the image, which a `<use>` copy draws
		let export = svg(&RenderParams {
			for_export: true,
			..Default::default()
		});
		assert!(export.contains(r##"<use href="#effects-content-"##) && export.matches("<!--deferred-image-").count() == 1, "{export}");
	}

	#[test]
	fn svg_endless_content_reads_nothing_beneath_it() {
		use graphic_types::{Effect, EffectOperation, MaskMode, stamp_effect};

		// A translucent color given edges by a leading mask, with a background blur, over an image
		let mask = EffectOperation::Mask {
			mask: Graphic::Image(Box::new(white_image(DAffine2::from_scale(DVec2::splat(10.)), false))),
			mode: MaskMode::Alpha,
			density: 100.,
			feather: 0.,
			invert: false,
		};
		let blur = EffectOperation::BackgroundBlur {
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		let mut color = Item::new_from_element(Color::WHITE.with_alpha(0.5));
		[mask, blur].iter().for_each(|operation| stamp_effect(&mut color, Effect::new(operation)));
		let beneath = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		let mut list = List::new_from_element(Graphic::ImageList(beneath));
		list.push(Item::new_from_element(Graphic::ColorList(List::new_from_item(color))));

		let mut render = SvgRender::new();
		list.render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let svg = render.svg.to_svg_string();

		// The color is still masked, but copies nothing, as the GPU's effects group without bounds reads nothing
		assert!(svg.contains("<polyline") && svg.contains("mask="), "{svg}");
		assert!(!svg.contains("backdrop-") && !render.svg_defs.contains("background-blur-"), "{svg}\n{}", render.svg_defs);
	}

	#[test]
	fn svg_background_blurs_too_slight_for_the_screen_leave_their_copy_sharp() {
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// Glass with a blur of a two-hundredth of a unit
		let mut glass = white_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), false);
		let blur = EffectOperation::BackgroundBlur {
			radius: 0.005,
			box_blur: false,
			gamma: false,
		};
		stamp_effect(&mut glass, Effect::new(&blur));
		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		images.push(glass);
		let defs = |canvas_image_scale: f64| {
			let mut render = SvgRender::new();
			let render_params = RenderParams {
				for_export: true,
				canvas_image_scale,
				..Default::default()
			};
			images.render_svg(&mut render, &render_params);
			assert!(render.svg.to_svg_string().contains(r##"<use href="#backdrop-"##));
			render.svg_defs
		};

		// It spans too little of a screen pixel to show until the screen's scale magnifies it past a hundredth of one, as the GPU judges it
		assert!(!defs(1.).contains("feGaussianBlur"), "{}", defs(1.));
		assert!(defs(4.).contains(r#"<feGaussianBlur stdDeviation="0.005""#), "{}", defs(4.));
	}

	#[test]
	fn background_blurs_in_a_run_within_another_render_nothing_beneath_them() {
		use crate::vello_scene_builder::{EffectsRenderer, SceneImage};
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		/// Draws each effects group's content into a scene of its own, counting the renders of what lies beneath that are asked of it.
		struct CountsBackdrops(usize);
		impl EffectsRenderer for CountsBackdrops {
			fn renders_effects(&self) -> bool {
				true
			}

			fn render_effects(
				&mut self,
				size: glam::UVec2,
				view: kurbo::Affine,
				_: &Effects,
				_: &EffectLayers,
				_: f32,
				_: f32,
				_: DAffine2,
				_: Option<graphic_types::resampling::EffectFrame>,
				_: Option<(&wgpu::Texture, kurbo::Affine)>,
				_: Option<graphic_types::effects::EffectCapture>,
				_: Option<&crate::vello_scene_builder::CoarseRender>,
				_: &mut dyn FnMut(usize, &mut VelloSceneBuilder),
				draw: &mut dyn FnMut(&mut VelloSceneBuilder),
			) -> Vec<(wgpu::Texture, BlendMode)> {
				let mut scene = VelloSceneBuilder::new(size.x as u16, size.y as u16, view, 4096).with_effects_renderer(self);
				draw(&mut scene);
				Vec::new()
			}

			fn render_backdrop(&mut self, _: &vello_gpu::Scene, _: &[SceneImage], _: u32) -> Option<wgpu::Texture> {
				self.0 += 1;
				None
			}
		}
		let backdrops_rendered = |item: Item<Vector>| {
			let mut renderer = CountsBackdrops(0);
			let mut scene = VelloSceneBuilder::new(64, 64, kurbo::Affine::IDENTITY, 4096).with_effects_renderer(&mut renderer);
			List::new_from_item(item).render_to_vello(&mut scene, DAffine2::IDENTITY, &RenderParams::default());
			drop(scene);
			renderer.0
		};

		// Glass alone asks for what lies beneath it
		let blur = EffectOperation::BackgroundBlur {
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		let glass = orange_square_item(std::slice::from_ref(&blur), 0., 1.);
		assert_eq!(backdrops_rendered(glass.clone()), 1);

		// Scaled before a shadow is stamped, the blur's run is drawn into the content of the shadow's, where nothing lies beneath it to render
		let mut scaled = glass;
		scaled.set_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(2.)));
		stamp_effect(&mut scaled, Effect::new(&drop_shadow(180., 3., 0.)));
		assert_eq!(backdrops_rendered(scaled), 0);
	}

	#[test]
	fn content_with_effects_svg_cannot_express_defers_to_an_image() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// A shadow, which a filter expresses, followed by Vibrance, which none does
		let shadow = EffectOperation::DropShadow {
			color: Color::BLACK,
			blend_mode: BlendMode::Multiply,
			angle: 180.,
			distance: 3.,
			spread: 0.,
			size: 0.,
			contour: Default::default(),
			knockout: true,
		};
		let mut item = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE)))
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(10.)))
			.with_attribute(ATTR_OPACITY, 0.5_f64);
		stamp_effect(&mut item, Effect::new(&shadow));
		stamp_effect(&mut item, Effect::new(&EffectOperation::Adjustment(Adjustment::Vibrance { vibrance: 0., saturation: -100. })));

		let mut render = SvgRender::new();
		List::new_from_item(item).render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		let mut svg = render.svg.to_svg_string();

		// The image's own markup stands between the markers, and the image of it covers the shadow, taking the item's opacity
		let [deferred] = &render.deferred_images[..] else {
			panic!("expected one deferred image, got {}", render.deferred_images.len())
		};
		let (opening, closing) = deferred_image::image_markers(deferred.id);
		let (start, end) = (svg.find(&opening).unwrap(), svg.find(&closing).unwrap());
		assert!(svg[start..end].contains("<image"), "{svg}");
		assert_eq!(deferred.bounds, [DVec2::splat(-4.), DVec2::splat(14.)]);
		assert_eq!(deferred.opacity, 0.5);
		assert!(matches!(&deferred.content, DeferredContent::Item(Graphic::Image(content)) if content.attribute::<f64>(ATTR_OPACITY).is_none()));

		// In a view of the document's first 100 units, the image spans the part of the reach in it, replacing the markup
		let layout = deferred.layout(DAffine2::IDENTITY, DVec2::splat(100.), 8192).unwrap();
		assert_eq!(layout.size, glam::UVec2::splat(14));
		deferred_image::substitute_deferred_image(&mut svg, &mut Vec::new(), &layout.placement, &Image::new(PixelGrid::new(14, 14, Color::BLACK)));
		assert!(!svg.contains(&opening) && !svg.contains(&closing), "{svg}");
		assert!(svg.contains(r#"opacity="0.5""#) && svg.contains("matrix(14,0,0,14,0,0)"), "{svg}");
	}

	#[test]
	fn deferred_images_inside_scaled_groups_cover_how_far_effects_relative_to_the_content_reach() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::resampling::{RadialBlur, RadialBlurMethod};
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// A spin about the middle of an image 10 units square inside a group scaled 5 times, so the image spans 50 units of the document
		let mut image = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(10.)));
		let center = DAffine2::from_translation(DVec2::splat(5.));
		let spin = EffectOperation::RadialBlur {
			method: RadialBlurMethod::Spin,
			amount: 90.,
			transform: center,
			gamma: false,
		};
		stamp_effect(&mut image, Effect::new(&spin));
		let group = Item::new_from_element(Graphic::Image(Box::new(image))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(5.)));

		let mut render = SvgRender::new();
		List::new_from_item(group).render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);

		// The spin carries the corners as far as it does in its effect space, which the group scales into the document and back into its own units
		let [deferred] = &render.deferred_images[..] else {
			panic!("expected one deferred image, got {}", render.deferred_images.len())
		};
		let corners = [DVec2::ZERO, DVec2::new(10., 0.), DVec2::splat(10.), DVec2::new(0., 10.)];
		let reach = RadialBlur::new(RadialBlurMethod::Spin, 90., center).reach_around(corners, 0.);
		let expected = [DVec2::splat(-reach), DVec2::splat(10. + reach)];
		assert!(
			(deferred.bounds[0] - expected[0]).length() < 1e-9 && (deferred.bounds[1] - expected[1]).length() < 1e-9,
			"{:?}",
			deferred.bounds
		);
	}

	fn warp_effect(style: graphic_types::WarpStyle, bend: f64, transform: DAffine2) -> graphic_types::EffectOperation {
		graphic_types::EffectOperation::Warp {
			style,
			bend,
			horizontal_distortion: 0.,
			vertical_distortion: 0.,
			vertical: false,
			transform,
		}
	}

	/// The transform placing a Warp's square on the unit square that `placement` places, as on the frame of content it places.
	fn square_on(placement: DAffine2) -> DAffine2 {
		placement * DAffine2::from_translation(DVec2::splat(0.5))
	}

	/// The box of where the Warp `effect` bends the points (u, v) of its square that `within` takes, sampled densely, in a space that `space` maps its effect space into.
	fn warp_patch_box(effect: &graphic_types::EffectOperation, space: DAffine2, within: impl Fn(DVec2) -> bool) -> [DVec2; 2] {
		let (warp, transform) = graphic_types::resampling::warp_of(effect).unwrap();
		let placement = transform * DAffine2::from_translation(DVec2::splat(-0.5));
		let mesh = warp.mesh(DVec2::new(placement.matrix2.x_axis.length(), placement.matrix2.y_axis.length()));
		(0..201 * 201)
			.map(|index| DVec2::new((index % 201) as f64, (index / 201) as f64) / 200.)
			.filter(|&uv| within(uv))
			.map(|uv| (space * placement).transform_point2(mesh.point(uv)))
			.fold([DVec2::INFINITY, DVec2::NEG_INFINITY], |[min, max], point| [min.min(point), max.max(point)])
	}

	/// The bounds of the images deferred to the GPU when `list` renders to SVG, in the user spaces their markup is drawn in.
	fn deferred_image_bounds(list: List<Graphic>) -> Vec<[DVec2; 2]> {
		let mut render = SvgRender::new();
		let render_params = RenderParams {
			for_export: true,
			..Default::default()
		};
		list.render_svg(&mut render, &render_params);
		render.deferred_images.iter().map(|deferred| deferred.bounds).collect()
	}

	#[test]
	fn deferred_images_of_warped_groups_hold_what_their_children_paint_past_them() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, WarpStyle, stamp_effect};

		// A group bent within a square on the image it holds, which a blur spreads past its edges and the square, where it stays
		let size = DVec2::new(400., 200.);
		let blur = EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: 5.,
			box_blur: false,
			gamma: false,
		};
		let nested = Effects::from_operations([blur.clone()]).reach_around(DAffine2::IDENTITY, [DVec2::ZERO, size], 0.).max_element();
		for style in [WarpStyle::Flag, WarpStyle::Arc, WarpStyle::Rise, WarpStyle::Twist] {
			let warp = warp_effect(style, 50., square_on(DAffine2::from_scale(size)));
			let mut image = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(size));
			stamp_effect(&mut image, Effect::new(&blur));
			let mut group = Item::new_from_element(Graphic::Image(Box::new(image)));
			stamp_effect(&mut group, Effect::new(&warp));

			let [bounds] = deferred_image_bounds(List::new_from_item(group))[..] else {
				panic!("expected one deferred image")
			};
			let [patch_min, patch_max] = warp_patch_box(&warp, DAffine2::IDENTITY, |_| true);
			let [painted_min, painted_max] = [patch_min.min(DVec2::splat(-nested)), patch_max.max(size + nested)];
			assert!(
				bounds[0].cmple(painted_min).all() && bounds[1].cmpge(painted_max).all(),
				"{style:?} paints from {painted_min} to {painted_max}, past the image's {bounds:?}"
			);
		}
	}

	#[test]
	fn deferred_images_of_warped_items_in_turned_groups_hold_their_whole_bend() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, WarpStyle, stamp_effect};

		// An image bent within a square on it inside a group turned by the angle, with its markup drawn upright in the group's space
		for (style, size) in [
			(WarpStyle::Arc, DVec2::new(400., 200.)),
			(WarpStyle::ArcUpper, DVec2::new(400., 100.)),
			(WarpStyle::Rise, DVec2::new(400., 200.)),
		] {
			for degrees in [0_f64, 30., 45., 90.] {
				let warp = warp_effect(style, 50., square_on(DAffine2::from_scale(size)));
				let mut image = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(size));
				stamp_effect(&mut image, Effect::new(&warp));
				let group = Item::new_from_element(Graphic::Image(Box::new(image))).with_attribute(ATTR_TRANSFORM, DAffine2::from_angle(degrees.to_radians()));

				let [bounds] = deferred_image_bounds(List::new_from_item(group))[..] else {
					panic!("expected one deferred image")
				};
				let patch = warp_patch_box(&warp, DAffine2::IDENTITY, |_| true);
				assert!(
					bounds[0].cmple(patch[0]).all() && bounds[1].cmpge(patch[1]).all(),
					"{style:?} turned {degrees} degrees bends to {patch:?}, past the image's {bounds:?}"
				);
			}
		}
	}

	#[test]
	fn layers_grow_by_how_far_their_turned_leaves_bend() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, WarpStyle, stamp_effect};

		// A layer holding an image turned by the angle, bent within a square on it, which turns with it in the effect space
		let cases = [
			(WarpStyle::Rise, DVec2::new(100., 400.)),
			(WarpStyle::Arc, DVec2::new(100., 400.)),
			(WarpStyle::Flag, DVec2::new(100., 400.)),
			(WarpStyle::ArcUpper, DVec2::new(400., 100.)),
		];
		for (style, size) in cases {
			for degrees in [0_f64, 30., 90., 180.] {
				let placement = DAffine2::from_angle(degrees.to_radians()) * DAffine2::from_scale(size);
				let warp = warp_effect(style, 50., square_on(placement));
				let mut image = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, placement);
				stamp_effect(&mut image, Effect::new(&warp));
				let layer = Item::new_from_element(Graphic::Image(Box::new(image)));

				let RenderBoundingBox::Rectangle(bounds) = graphic_list_painted_bounds(&List::new_from_item(layer)) else {
					panic!("expected bounds")
				};
				let patch = warp_patch_box(&warp, DAffine2::IDENTITY, |_| true);
				assert!(
					bounds[0].cmple(patch[0]).all() && bounds[1].cmpge(patch[1]).all(),
					"{style:?} turned {degrees} degrees bends to {patch:?}, past the layer's {bounds:?}"
				);
			}
		}

		// An ellipse doesn't fill its square, so turned off its axes, its bounds hold less than its square's
		use kurbo::Shape;
		let size = DVec2::new(400., 100.);
		let ellipse = kurbo::Ellipse::new((size.x / 2., size.y / 2.), (size.x / 2., size.y / 2.), 0.).to_path(0.01);
		for (style, bend) in [(WarpStyle::Inflate, 50.), (WarpStyle::Arch, 50.), (WarpStyle::ArcUpper, 50.), (WarpStyle::Squeeze, -50.)] {
			for degrees in [30_f64, 45.] {
				let placement = DAffine2::from_angle(degrees.to_radians());
				let warp = warp_effect(style, bend, square_on(placement * DAffine2::from_scale(size)));
				let mut shape = Vector::item_from_bezpath(&ellipse);
				shape.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::WHITE))));
				shape.set_attribute(ATTR_TRANSFORM, placement);
				stamp_effect(&mut shape, Effect::new(&warp));
				let layer = Item::new_from_element(Graphic::Vector(Box::new(shape)));

				let RenderBoundingBox::Rectangle(bounds) = graphic_list_painted_bounds(&List::new_from_item(layer)) else {
					panic!("expected bounds")
				};
				let patch = warp_patch_box(&warp, DAffine2::IDENTITY, |uv| (uv - 0.5).length() <= 0.5);
				assert!(
					bounds[0].cmple(patch[0]).all() && bounds[1].cmpge(patch[1]).all(),
					"{style:?} on an ellipse turned {degrees} degrees bends to {patch:?}, past the layer's {bounds:?}"
				);
			}
		}
	}

	#[test]
	fn layers_grow_by_how_far_their_bent_leaves_stretch() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, WarpStyle, stamp_effect};

		// An image bent within a square on it while square, then stretched four times as wide, as a transform after the warp does
		let square = DVec2::splat(100.);
		let warp = warp_effect(WarpStyle::Arc, 50., square_on(DAffine2::from_scale(square)));
		let mut image = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(square));
		stamp_effect(&mut image, Effect::new(&warp));
		image.set_attribute(ATTR_TRANSFORM, DAffine2::from_scale(square * DVec2::new(4., 1.)));
		let layer = Item::new_from_element(Graphic::Image(Box::new(image)));

		let RenderBoundingBox::Rectangle(bounds) = graphic_list_painted_bounds(&List::new_from_item(layer)) else {
			panic!("expected bounds")
		};

		// The square's arcs, stretched with it
		let patch = warp_patch_box(&warp, DAffine2::from_scale(DVec2::new(4., 1.)), |_| true);
		assert!(
			bounds[0].cmple(patch[0]).all() && bounds[1].cmpge(patch[1]).all(),
			"the bend reaches {patch:?}, past the layer's {bounds:?}"
		);
	}

	#[test]
	fn svg_filter_regions_of_groups_in_turned_groups_hold_their_childrens_bend() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, WarpStyle, stamp_effect};

		// A group turned by the angle, holding a blurred group, holding an image bent within a square on it, upright in the turned group's space
		let size = DVec2::new(400., 100.);
		let warp = warp_effect(WarpStyle::ArcUpper, 50., square_on(DAffine2::from_scale(size)));
		let blur = EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: 5.,
			box_blur: false,
			gamma: false,
		};
		for degrees in [0_f64, 30., 45., 90.] {
			let mut image = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(size));
			stamp_effect(&mut image, Effect::new(&warp));
			let mut blurred = Item::new_from_element(Graphic::Image(Box::new(image)));
			stamp_effect(&mut blurred, Effect::new(&blur));
			let turned = Item::new_from_element(Graphic::Graphic(Box::new(blurred))).with_attribute(ATTR_TRANSFORM, DAffine2::from_angle(degrees.to_radians()));

			let mut render = SvgRender::new();
			let render_params = RenderParams {
				for_export: true,
				..Default::default()
			};
			List::new_from_item(turned).render_svg(&mut render, &render_params);

			// The blur's filter region, in the turned group's space, holds the bulge the image's markup draws
			let filter = render.svg_defs.split("<filter").nth(1).expect("expected the blur's filter");
			let attribute = |name: &str| -> f64 {
				let value = filter.split(&format!(" {name}=\"")).nth(1).and_then(|rest| rest.split('"').next());
				value.and_then(|value| value.parse().ok()).unwrap_or_else(|| panic!("the filter has no {name}"))
			};
			let region = [
				DVec2::new(attribute("x"), attribute("y")),
				DVec2::new(attribute("x") + attribute("width"), attribute("y") + attribute("height")),
			];
			let patch = warp_patch_box(&warp, DAffine2::IDENTITY, |_| true);
			assert!(
				region[0].cmple(patch[0]).all() && region[1].cmpge(patch[1]).all(),
				"turned {degrees} degrees, the bend reaches {patch:?}, past the filter's {region:?}"
			);
		}
	}

	#[test]
	fn effects_svg_cannot_express_that_change_nothing_leave_the_content_live() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectKind, EffectOperation, stamp_effect};

		let mut item = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(10.)));
		stamp_effect(&mut item, Effect::new(&EffectOperation::default_for(EffectKind::DropShadow)));
		stamp_effect(
			&mut item,
			Effect::new(&EffectOperation::Twirl {
				angle: 0.,
				transform: DAffine2::from_scale(DVec2::splat(10.)),
			}),
		);

		let mut render = SvgRender::new();
		List::new_from_item(item).render_svg(
			&mut render,
			&RenderParams {
				for_export: true,
				..Default::default()
			},
		);
		assert!(render.deferred_images.is_empty(), "{}", render.svg.to_svg_string());
	}

	#[test]
	fn drawn_bounds_of_nested_displaced_groups_descend_into_each_once() {
		use graphic_types::EffectOperation;
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::vector_types::GradientSpread;

		// A 10 by 10 image inside 26 groups, each a unit right of the one around it with a displacement painting across its frame
		let image = Item::new_from_element(Image::new(PixelGrid::new(1, 1, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(10.)));
		let ripple = EffectOperation::Ripple {
			amount: 100.,
			size: 16.,
			edge_mode: GradientSpread::Pad,
		};
		let nested = (0..26).fold(Graphic::Image(Box::new(image)), |inner, _| {
			let group = Item::new_from_element(inner)
				.with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::X))
				.with_attribute(ATTR_EFFECTS, Effects::from_operations([ripple.clone()]));
			Graphic::Graphic(Box::new(group))
		});

		// Descending into each group twice would visit the image 2^26 times
		let start = std::time::Instant::now();
		let bounds = drawn_bounding_box(&nested, DAffine2::IDENTITY);
		let duration = start.elapsed();

		assert_eq!(bounds, RenderBoundingBox::Rectangle([DVec2::new(26., 0.), DVec2::new(36., 10.)]));
		assert!(duration.as_secs_f64() < 2., "the bounds took {duration:?}");
	}

	#[test]
	fn drawn_bounds_grow_to_a_turned_frame_for_pixelate_and_a_kuwahara_but_not_a_halftone() {
		use graphic_types::EffectOperation;

		// A circle 10 across turned an eighth, with its frame's corners reaching √2 times as far as the circle does
		let bounds_with = |effect: EffectOperation| {
			let mut circle = Vector::item_from_bezpath(&kurbo::Circle::new((0., 0.), 5.).to_path(0.01));
			circle.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::WHITE))));
			circle.set_attribute(ATTR_TRANSFORM, DAffine2::from_angle(std::f64::consts::FRAC_PI_4));
			circle.set_attribute(ATTR_EFFECTS, Effects::from_operations([effect]));
			match drawn_bounding_box(&Graphic::Vector(Box::new(circle)), DAffine2::IDENTITY) {
				RenderBoundingBox::Rectangle([_, max]) => max.x,
				_ => 0.,
			}
		};

		// Pixelate's cells fill the frame's corners and a Kuwahara averages coverage into them, while a halftone keeps each pixel's alpha, painting nothing there
		let pixelated = bounds_with(EffectOperation::Pixelate { cell_size: 3., offset: DVec2::ZERO });
		let averaged = bounds_with(EffectOperation::Kuwahara {
			radius: 3.,
			sharpness: 0.,
			stretch: 0.,
			gamma: false,
		});
		let halftone = bounds_with(EffectOperation::ColorHalftone {
			radius: 3.,
			red_angle: 108.,
			green_angle: 162.,
			blue_angle: 90.,
			offset: DVec2::ZERO,
			phase: 0.,
		});
		assert!((pixelated - 5. * std::f64::consts::SQRT_2).abs() < 0.01, "Pixelate draws to {pixelated}");
		assert!((averaged - 5. * std::f64::consts::SQRT_2).abs() < 0.01, "the Kuwahara draws to {averaged}");
		assert!((halftone - 5.).abs() < 0.01, "the halftone draws to {halftone}");
	}

	#[test]
	fn svg_paint_overlays_blend_with_the_content_in_gamma() {
		let mut primitives = SvgFilterPrimitives::default();
		let (mut full, mut filled) = ("SourceGraphic".to_string(), Some("filled".to_string()));
		primitives.shade_within(&mut full, &mut filled, "paint", None, BlendMode::Hue);

		// The hue blends gamma-encoded channels, cut to where the paint covers, as on the GPU
		let markup = &primitives.markup;
		assert!(markup.contains(r#"mode="hue" color-interpolation-filters="sRGB""#), "{markup}");
		assert!(!markup.contains("linearRGB"), "{markup}");
		assert!(filled.is_some_and(|filled| filled != "filled"), "the faded fill is painted over too");
	}

	#[test]
	fn svg_masks_around_the_other_effects_are_native_and_those_between_them_are_filter_primitives() {
		use graphic_types::{EffectOperation, MaskMode};

		let mask = || EffectOperation::Mask {
			mask: Graphic::from(Color::WHITE),
			mode: MaskMode::Luminance,
			density: 50.,
			feather: 2.,
			invert: true,
		};
		let blur = || EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 3.,
			box_blur: false,
			gamma: false,
		};
		let effects = Effects::from_operations([mask(), blur(), mask(), blur(), mask(), mask()]);
		let (leading, trailing) = masks::native_masks(&effects);
		assert_eq!((leading.clone(), trailing.clone()), (0..1, 4..6));

		// With nothing layered before them, the trailing masks leave the one layer for its group to take
		let layers = EffectLayers::plan(&effects, BlendMode::Normal, 1., true);
		assert_eq!(layers.layers.len(), 1);

		// The mask between the blurs embeds its graphic's markup as an image, taking its luminance over black, feathering it, then mapping it through its inverted density
		let paints = vec![r#"<rect width="10" height="10" fill="white" />"#.to_string(); 4];
		let bounds = [DVec2::ZERO, DVec2::splat(10.)];
		let mut defs = String::new();
		write_svg_effects_filter(&mut defs, &effects, &layers, 0, 1., 1., bounds, 0, &paints, leading.end..trailing.start, 1.).unwrap();
		assert_eq!(defs.matches("<feImage").count(), 1, "{defs}");
		assert!(defs.contains(r#"type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0.3 0.59 0.11 0 0""#), "{defs}");
		assert!(defs.contains(r#"stdDeviation="2 2""#) && !defs.contains("luminanceToAlpha"), "{defs}");
		assert!(defs.contains(r#"<feFuncA type="linear" slope="-0.5" intercept="1" />"#), "{defs}");

		// The two trailing masks become one, which shows the content the second masks, while the leading one stands alone
		let mut defs = String::new();
		let [leading, trailing] = masks::write_native_masks(&mut defs, &effects, [leading, trailing], &paints, bounds);
		assert!(leading.is_some() && trailing.is_some());
		assert_eq!(defs.matches("<mask ").count(), 3, "{defs}");
		assert_eq!(defs.matches(r#"<g mask="url(#mask-"#).count(), 1, "{defs}");
		assert!(defs.contains(r#"mask-type="alpha" maskUnits="userSpaceOnUse""#), "{defs}");

		// A mask between the effects with a graphic carrying effects of its own takes its strength as the GPU's map, which leaves the content shown until resolved
		let blurred = Item::new_from_element(Color::WHITE).with_attribute(ATTR_EFFECTS, Effects::from_operations([blur()]));
		let mask_with_effects = EffectOperation::Mask {
			mask: Graphic::Color(blurred),
			mode: MaskMode::Luminance,
			density: 100.,
			feather: 0.,
			invert: false,
		};
		let effects = Effects::from_operations([blur(), mask_with_effects, blur()]);
		let mut defs = String::new();
		let [filter] = write_filters(&mut defs, &effects, 1., bounds, 0, &paints[..1])
			.try_into()
			.unwrap_or_else(|_| panic!("blurs and masks draw one layer"));
		assert_eq!(filter.maps.len(), 1);
		assert!(!defs.contains("<feImage") && defs.contains(r##"<feFlood flood-color="#000000" flood-opacity="1""##), "{defs}");
	}

	#[test]
	fn svg_mask_coverage_weighs_luminance_as_the_cpu_and_gpu_do_in_each_mode() {
		use graphic_types::MaskMode;
		use graphic_types::masks::{SVG_LUMINANCE_WEIGHTS, mask_coverage};

		let coverage_markup = |mode| {
			let mut primitives = SvgFilterPrimitives::default();
			primitives.mask_coverage("image", mode);
			primitives.markup
		};
		let primaries = [[1., 0., 0., 1.], [0., 1., 0., 1.], [0., 0., 1., 1.]];

		// The default mode's matrix leaves the color empty and takes the luminance of pure red, green, and blue into alpha as the CPU and GPU do
		let markup = coverage_markup(MaskMode::Luminance);
		let values = markup.split(r#"type="matrix" values=""#).nth(1).and_then(|rest| rest.split('"').next()).unwrap_or_default();
		let values: Vec<f32> = values.split(' ').filter_map(|value| value.parse().ok()).collect();
		assert!(values.len() == 20 && values[..15].iter().all(|&value| value == 0.), "{markup}");
		let alpha_row = |channels: [f32; 4]| (0..4).map(|channel| values[15 + channel] * channels[channel]).sum::<f32>() + values[19];
		let levels = primaries.map(|primary| (alpha_row(primary) * 255.).round() as u8);
		assert_eq!(levels, [77, 150, 28], "{markup}");
		assert_eq!(levels, primaries.map(|primary| (mask_coverage(primary, MaskMode::Luminance) * 255.).round() as u8));

		// The SVG mode is SVG's own `luminanceToAlpha`, whose weights the CPU and GPU take
		let markup = coverage_markup(MaskMode::LuminanceSvg);
		assert!(markup.contains(r#"type="luminanceToAlpha""#) && !markup.contains(r#"type="matrix""#), "{markup}");
		assert_eq!(SVG_LUMINANCE_WEIGHTS, [0.2125, 0.7154, 0.0721]);

		// Both take the luminance over black, which counts the color by its alpha, while the alpha mode takes the image as it is
		for mode in [MaskMode::Luminance, MaskMode::LuminanceSvg] {
			assert!(coverage_markup(mode).contains(r#"in="image" in2="effect-1" operator="over""#), "{mode:?}");
		}
		assert!(coverage_markup(MaskMode::Alpha).is_empty());
	}

	#[test]
	fn svg_leading_masks_wrap_the_content_every_layer_draws() {
		use graphic_types::{EffectOperation, MaskMode};

		let mut circle = Vector::item_from_bezpath(&kurbo::Circle::new((5., 5.), 4.).to_path(0.1));
		circle.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::WHITE))));
		let mask = EffectOperation::Mask {
			mask: Graphic::Vector(Box::new(circle)),
			mode: MaskMode::Luminance,
			density: 100.,
			feather: 0.,
			invert: false,
		};
		let mut red_shadow = drop_shadow(180., 3., 0.);
		if let EffectOperation::DropShadow { color, .. } = &mut red_shadow {
			*color = Color::RED;
		}
		let export = RenderParams {
			for_export: true,
			..Default::default()
		};

		// The red shadow multiplying blends in a layer of its own, which copies the content's group, so the mask goes inside that group
		let mut render = SvgRender::new();
		orange_square(&[mask.clone(), red_shadow.clone()], 1., 1.).render_svg(&mut render, &export);
		let svg = render.svg.to_svg_string();
		assert_eq!(svg.matches("<g filter=").count(), 2, "{svg}");
		let content = svg.split(r#"id="effects-content-"#).nth(1).expect("the content's group has an id");
		assert!(content.split_once('>').is_some_and(|(_, inside)| inside.trim_start().starts_with(r#"<g mask="url(#mask-"#)), "{svg}");

		// A trailing mask leaves the shadow before it in its own layer, and each layer takes the mask after its filter
		let mut render = SvgRender::new();
		orange_square(&[red_shadow, mask], 1., 1.).render_svg(&mut render, &export);
		let svg = render.svg.to_svg_string();
		assert_eq!(svg.matches("<g filter=").count(), 2, "{svg}");
		assert_eq!(svg.matches(r#"mask="url(#mask-"#).count(), 2, "{svg}");
		assert!(svg.contains("mix-blend-mode: multiply") && svg.contains("<use"), "{svg}");
	}

	#[test]
	fn svg_filters_carry_out_the_trailing_masks_their_groups_do_not() {
		use graphic_types::{EffectOperation, MaskMode};

		let mask = EffectOperation::Mask {
			mask: Graphic::from(Color::WHITE),
			mode: MaskMode::Luminance,
			density: 50.,
			feather: 0.,
			invert: false,
		};
		let mut red_shadow = drop_shadow(180., 3., 0.);
		if let EffectOperation::DropShadow { color, .. } = &mut red_shadow {
			*color = Color::RED;
		}
		let paints = vec![r#"<rect width="10" height="10" fill="white" />"#.to_string()];
		let bounds = [DVec2::ZERO, DVec2::splat(10.)];

		// Without a mask of SVG's own, as for effects in a space of their own, each layer's filter ends by cutting its image to the mask's strength
		let effects = Effects::from_operations([red_shadow, mask.clone()]);
		let mut defs = String::new();
		assert_eq!(write_filters(&mut defs, &effects, 1., bounds, 0, &paints).len(), 2);
		for filter in defs.split("</filter>").filter(|filter| !filter.is_empty()) {
			let last = filter.rsplit("<fe").next().unwrap_or_default();
			assert!(filter.contains("<feImage") && last.starts_with("Composite") && last.contains(r#"operator="in""#), "{filter}");
		}

		// A part over the content works from the opacity that SVG's own mask fades too, so its filter takes that mask's strength as the GPU's map
		let overlaying = EffectOperation::InnerShadow {
			color: Color::RED,
			blend_mode: BlendMode::Overlay,
			angle: 180.,
			distance: 3.,
			choke: 0.,
			size: 0.,
			contour: Default::default(),
		};
		let effects = Effects::from_operations([overlaying, mask]);
		let layers = EffectLayers::plan(&effects, BlendMode::Normal, 0.5, true);
		let mut defs = String::new();
		let filter = write_svg_effects_filter(&mut defs, &effects, &layers, 0, 0.5, 1., bounds, 0, &paints, 0..1, 1.).expect("the content's layer comes first");
		assert!(filter.maps.iter().any(|map| map.capture == EffectCapture { index: 1, plane: 0 }), "{defs}");
		assert!(!defs.contains("<feImage"), "{defs}");
	}

	#[test]
	fn svg_masks_give_content_without_edges_the_edges_its_effects_follow() {
		use graphic_types::{EffectOperation, MaskMode};

		let mut circle = Vector::item_from_bezpath(&kurbo::Circle::new((20., 20.), 10.).to_path(0.1));
		circle.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::WHITE))));
		let mask = |density, invert| EffectOperation::Mask {
			mask: Graphic::Vector(Box::new(circle.clone())),
			mode: MaskMode::Luminance,
			density,
			feather: 0.,
			invert,
		};
		let blur = EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		let render = |effects: Vec<EffectOperation>| {
			let color = Graphic::Color(Item::new_from_element(Color::BLUE).with_attribute(ATTR_EFFECTS, Effects::from_operations(effects)));
			let group = Graphic::Graphic(Box::new(Item::new_from_element(Graphic::GraphicList(List::new_from_element(color.clone())))));
			[color, group].map(|graphic| {
				let mut render = SvgRender::new();
				graphic.render_svg(&mut render, &RenderParams::default());
				format!("{}{}", render.svg_defs, render.svg.to_svg_string())
			})
		};

		// A mask confining a color to its graphic's extent lets the blur after it soften the edges it gives
		let [color, _] = render(vec![mask(100., false), blur]);
		assert!(color.contains("<feGaussianBlur") && color.contains(r#"mask="url(#mask-"#), "{color}");

		// At partial density the color shows by one less the density everywhere beneath the mask's coverage, so its region's edge leaves no seam
		let [color, group] = render(vec![mask(50., false)]);
		for markup in [color, group] {
			assert!(markup.contains(r#"fill-opacity="0.5""#) && !markup.contains("evenodd"), "{markup}");
			assert!(markup.contains(r#"<feFuncA type="linear" slope="1" intercept="0" />"#), "{markup}");
		}

		// Inverted, it shows the color fully past its region
		let [color, _] = render(vec![mask(50., true)]);
		assert!(color.contains("evenodd") && color.contains(r#"slope="-0.5" intercept="1""#), "{color}");
	}

	#[test]
	fn svg_masks_in_the_viewport_embed_their_images_since_canvases_dont_paint_within_a_mask() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{EffectOperation, MaskMode};

		let image = PixelGrid {
			width: 2,
			height: 2,
			data: vec![Color::WHITE; 4],
		};
		let mask = EffectOperation::Mask {
			mask: Graphic::Image(Box::new(
				Item::new_from_element(Image::new(image)).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(10.))),
			)),
			mode: MaskMode::Luminance,
			density: 100.,
			feather: 0.,
			invert: false,
		};

		// The viewport otherwise draws images to canvases
		let viewport = RenderParams::default();
		assert!(viewport.to_canvas());
		let mut render = SvgRender::new();
		orange_square(&[mask], 1., 1.).render_svg(&mut render, &viewport);
		assert!(render.svg_defs.contains("<mask") && render.svg_defs.contains("data:image/"), "{}", render.svg_defs);
		assert!(!render.svg_defs.contains("data-canvas-placeholder") && render.image_data.is_empty(), "{}", render.svg_defs);
	}

	/// The def in `defs` that the `url(#…)` reference starting `reference` names, through its closing tag.
	fn referenced_def<'a>(defs: &'a str, reference: &str) -> &'a str {
		let id: String = reference.trim_start_matches("url(#").chars().take_while(|&character| character != ')').collect();
		let Some(position) = defs.find(&format!(r#"id="{id}""#)) else { panic!("no def for {id}: {defs}") };

		let start = defs[..position].rfind('<').unwrap_or_default();
		let tag: String = defs[start + 1..].chars().take_while(char::is_ascii_alphabetic).collect();
		let closing = format!("</{tag}>");
		let end = defs[start..].find(&closing).map_or(defs.len(), |end| start + end + closing.len());
		&defs[start..end]
	}

	/// The def of the clip or mask that the last clipped item in `render` is drawn through.
	fn clip_def(render: &SvgRender) -> &str {
		let body = render.svg.to_svg_string();
		let Some(reference) = body.rfind("url(#mask-") else { panic!("nothing is clipped: {body}") };
		referenced_def(&render.svg_defs, &body[reference..])
	}

	#[test]
	fn svg_clipping_bases_clip_by_their_filters_but_not_the_shadows_they_cast() {
		use graphic_types::{EffectOperation, MaskMode};

		let blur = EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		let shadow = drop_shadow(135., 3., 0.);
		let mut half = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., 5., 10.).to_path(0.1));
		half.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::WHITE))));
		let mask = EffectOperation::Mask {
			mask: Graphic::Vector(Box::new(half)),
			mode: MaskMode::Alpha,
			density: 100.,
			feather: 0.,
			invert: false,
		};

		// An orange square with the base's effects and fill, clipping another after it
		let clipped_by = |base_effects: &[EffectOperation], fill: f64| {
			let mut list = orange_square(base_effects, fill, 1.);
			list.push(orange_square_item(&[], 1., 1.).with_attribute(ATTR_CLIPPING_MASK, true));
			let mut render = SvgRender::new();
			let export = RenderParams {
				for_export: true,
				..Default::default()
			};
			list.render_svg(&mut render, &export);
			render
		};
		let clip_maps = |render: &SvgRender| render.effect_maps.iter().filter(|map| map.render_params.for_mask).count();

		// A shadow cast from the base doesn't reach the clip, which follows the base's outline
		let render = clipped_by(std::slice::from_ref(&shadow), 1.);
		let clip = clip_def(&render);
		assert!(clip.starts_with("<clipPath") && !clip.contains("filter=") && clip_maps(&render) == 0, "{clip}");

		// A blur shapes the clip, unfaded by the base's fill
		let render = clipped_by(std::slice::from_ref(&blur), 0.);
		let clip = clip_def(&render);
		let Some(filter) = clip.find("url(#effects-") else { panic!("the clip is blurred: {clip}") };
		let filter = referenced_def(&render.svg_defs, &clip[filter..]);
		assert!(filter.contains("<feGaussianBlur") && !filter.contains("<feFuncA"), "{filter}");

		// A shadow the blur merges into the content's image is part of the clip, while one cast after it isn't
		let render = clipped_by(&[shadow.clone(), blur.clone()], 1.);
		assert!(clip_def(&render).contains("filter=") && clip_maps(&render) == 1, "{}", clip_def(&render));
		let render = clipped_by(&[blur, shadow.clone()], 1.);
		assert!(clip_def(&render).contains("filter=") && clip_maps(&render) == 0, "{}", clip_def(&render));

		// A mask after the shadow still shapes the clip, fading the content's image
		let render = clipped_by(&[shadow, mask], 1.);
		assert!(clip_def(&render).contains(r#"mask="url(#mask-"#) && clip_maps(&render) == 0, "{}", clip_def(&render));
	}

	#[test]
	fn svg_clipping_layers_clip_by_the_filters_on_their_row_or_inside_it() {
		use graphic_types::EffectOperation;

		let blur = EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 4.,
			box_blur: false,
			gamma: false,
		};
		let shadow = drop_shadow(135., 3., 0.);

		// A layer holds its square with the effects on the square's row, or for an effect on the whole stack, on the layer's own row
		let layer = |effects: &[EffectOperation]| Item::new_from_element(Graphic::VectorList(orange_square(effects, 1., 1.)));
		let on_layer_row = |effects: &[EffectOperation]| layer(&[]).with_attribute(ATTR_EFFECTS, Effects::from_operations(effects.iter().cloned()));
		let clip = |base: Item<Graphic>| {
			let clipped = Item::new_from_element(Graphic::VectorList(List::new_from_item(orange_square_item(&[], 1., 1.).with_attribute(ATTR_CLIPPING_MASK, true))));
			let list: List<Graphic> = [base, clipped].into_iter().collect();
			let mut render = SvgRender::new();
			list.render_svg(&mut render, &RenderParams::default());
			clip_def(&render).to_string()
		};

		for base in [layer(std::slice::from_ref(&shadow)), on_layer_row(std::slice::from_ref(&shadow))] {
			let shadowed = clip(base);
			assert!(shadowed.starts_with("<clipPath") && !shadowed.contains("filter="), "{shadowed}");
		}

		// The clip's mask covers as far as the blur reaches past the square
		for base in [layer(std::slice::from_ref(&blur)), on_layer_row(std::slice::from_ref(&blur))] {
			let blurred = clip(base);
			let region: Vec<f64> = (["x", "width"].iter())
				.filter_map(|name| blurred.split(&format!(r#" {name}=""#)).nth(1)?.split('"').next()?.parse().ok())
				.collect();
			let [x, width] = region[..] else { panic!("the blurred clip covers a region: {blurred}") };
			assert!(blurred.contains("filter=") && x <= -blur.reach() + 1e-9 && x + width >= 10. + blur.reach() - 1e-9, "{blurred}");
		}
	}

	#[test]
	fn svg_feathers_fade_the_content_by_a_map_of_their_strength() {
		use graphic_types::EffectOperation;

		let mut defs = String::new();
		let effects = Effects::from_operations([EffectOperation::Feather { distance: 4. }]);
		let [filter] = write_filters(&mut defs, &effects, 0.5, [DVec2::ZERO, DVec2::splat(10.)], 0, &[])
			.try_into()
			.unwrap_or_else(|_| panic!("a feather draws one layer"));

		// One map the GPU renders fades both the full-strength content and the faded fill
		assert_eq!(filter.maps.len(), 1);
		assert_eq!(filter.maps[0].capture, EffectCapture { index: 0, plane: 0 });
		assert_eq!(defs.matches(&format!(r#"in2="{}" operator="in""#, filter.maps[0].result)).count(), 2, "{defs}");

		// In a later run, the map names the feather by its place among all the effects
		let [filter] = write_filters(&mut String::new(), &effects, 0.5, [DVec2::ZERO, DVec2::splat(10.)], 2, &[])
			.try_into()
			.unwrap_or_else(|_| panic!("a feather draws one layer"));
		assert_eq!(filter.maps[0].capture, EffectCapture { index: 2, plane: 0 });
	}

	#[test]
	fn svg_masked_radius_blurs_interpolate_their_levels_by_the_luminance_of_their_radius_mask() {
		use graphic_types::EffectOperation;
		use graphic_types::masks::{masked_radius_blur_levels, masked_radius_blur_weight};

		let masked_radius_blur = |box_blur: bool| {
			Effects::from_operations([EffectOperation::Blur {
				radius_mask: Graphic::from(Color::WHITE),
				radius: 16.,
				box_blur,
				gamma: false,
			}])
		};
		let paints = [String::new()];
		let write = |defs: &mut String, effects: &Effects, pixels_per_length: f64| {
			let [filter] = write_filters_at(defs, effects, 1., [DVec2::ZERO, DVec2::splat(10.)], 0, &paints, pixels_per_length)
				.try_into()
				.unwrap_or_else(|_| panic!("a blur draws one layer"));
			filter
		};
		let deviations = |defs: &str| -> Vec<f64> { (defs.split(r#"stdDeviation=""#).skip(1)).filter_map(|rest| rest.split(' ').next()?.parse().ok()).collect() };

		// The levels past the sharp first one are Gaussians each twice the last, from a document pixel up to the radius, interpolated by tables of the radius mask's luminance codes
		let mut defs = String::new();
		let filter = write(&mut defs, &masked_radius_blur(false), 1.);
		let levels = masked_radius_blur_levels(16., 1.);
		assert_eq!(levels, [0., 1., 2., 4., 8., 16.]);
		assert!(filter.maps.is_empty() && defs.contains(r#"type="luminanceToAlpha""#), "{defs}");
		assert_eq!(deviations(&defs), levels[1..], "{defs}");
		assert_eq!(defs.matches(r#"<feFuncA type="table""#).count(), levels.len(), "{defs}");

		// Zoomed in, finer levels reach down to an output pixel, and zoomed out, the levels stay as they are
		let mut zoomed_defs = String::new();
		write(&mut zoomed_defs, &masked_radius_blur(false), 4.);
		assert_eq!(deviations(&zoomed_defs), [0.25, 0.5, 1., 2., 4., 8., 16.], "{zoomed_defs}");
		assert_eq!(masked_radius_blur_levels(16., 0.25), levels);

		// A box blur takes its result from the GPU as a map, with no levels, leaving the content unblurred until the map resolves
		let mut box_defs = String::new();
		let box_filter = write(&mut box_defs, &masked_radius_blur(true), 1.);
		assert_eq!(box_filter.maps.iter().map(|map| map.capture).collect::<Vec<_>>(), [EffectCapture { index: 0, plane: 0 }]);
		assert!(deviations(&box_defs).is_empty() && !box_defs.contains("feFuncA"), "{box_defs}");
		assert!(box_defs.contains(&format!(r#"<feOffset in="SourceGraphic" result="{}" />"#, box_filter.maps[0].result)), "{box_defs}");

		// With a fill, the faded content takes a map of its own, and the full-strength content none when nothing after reads it
		let mut faded_defs = String::new();
		let [faded] = write_filters(&mut faded_defs, &masked_radius_blur(true), 0.5, [DVec2::ZERO, DVec2::splat(10.)], 0, &paints)
			.try_into()
			.unwrap_or_else(|_| panic!("a masked radius blur draws one layer"));
		assert_eq!(faded.maps.iter().map(|map| map.capture.plane).collect::<Vec<_>>(), [1]);

		// A larger radius or zoom halves further, and every luminance code's parts across the levels add up to the whole, with none of the sharp level for a white map
		for (radius, pixels_per_length) in [(0.5, 1.), (16., 1.), (100., 1.), (0.5, 8.), (16., 3.), (100., 1e9)] {
			let levels = masked_radius_blur_levels(radius, pixels_per_length);
			assert!(levels[1] >= 1. / pixels_per_length || levels.len() == 2, "{levels:?}");
			for code in 0..=255 {
				let parts: u32 = (0..levels.len()).map(|level| masked_radius_blur_weight(level, code, &levels)).sum();
				assert_eq!(parts, 255);
			}
			assert_eq!(masked_radius_blur_weight(0, 255, &levels), 0);
		}
	}

	#[test]
	fn svg_masked_radius_blurs_draw_their_radius_mask_as_markup_unless_only_the_gpu_can() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		let export = RenderParams {
			for_export: true,
			..Default::default()
		};
		let blur = |radius_mask: Graphic| EffectOperation::Blur {
			radius_mask,
			radius: 8.,
			box_blur: false,
			gamma: false,
		};
		let render_item = |item: Item<Vector>| {
			let mut render = SvgRender::new();
			List::new_from_item(item).render_svg(&mut render, &export);
			(render.svg_defs, render.effect_maps.len())
		};
		let render = |radius_mask: Graphic| render_item(orange_square_item(&[blur(radius_mask)], 1., 1.));

		// Each render generates its own IDs, whose long runs of digits this leaves out
		let without_ids = |markup: &str| {
			let mut kept = String::new();
			let mut digits = String::new();
			for character in markup.chars().map(Some).chain([None]) {
				if let Some(digit) = character.filter(char::is_ascii_digit) {
					digits.push(digit);
					continue;
				}
				if digits.len() < 8 {
					kept.push_str(&digits);
				}
				digits.clear();
				kept.extend(character);
			}
			kept
		};

		// No radius mask, left out of the row or carried as one drawing nothing, blurs evenly with neither markup nor map
		let (plain_defs, plain_maps) = render(Graphic::default());
		assert_eq!(plain_maps, 0, "{plain_defs}");
		assert!(plain_defs.contains(r#"stdDeviation="8 8""#) && !plain_defs.contains("<feImage"), "{plain_defs}");
		for empty in [Graphic::default(), Graphic::GraphicList(List::new())] {
			let mut row = Effect::new(&blur(Graphic::default()));
			row.0.set_attribute("radius_mask", empty);
			let mut item = orange_square_item(&[], 1., 1.);
			stamp_effect(&mut item, row);
			let (defs, maps) = render_item(item);
			assert_eq!((without_ids(&defs), maps), (without_ids(&plain_defs), plain_maps));
		}

		let mut circle = Vector::item_from_bezpath(&kurbo::Circle::new((5., 5.), 4.).to_path(0.1));
		circle.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::WHITE))));
		let gradient = Graphic::from(Gradient::from(vec![Color::BLACK, Color::WHITE]));
		let image = Graphic::from(Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))));

		// A vector, gradient, or image is embedded as markup, its luminance taken over black like the GPU's codes, with no map
		for radius_mask in [Graphic::Vector(Box::new(circle.clone())), gradient, image] {
			let (defs, maps) = render(radius_mask);
			assert_eq!(maps, 0, "{defs}");
			assert!(defs.contains(r#"<feImage href="data:image/svg+xml"#) && defs.contains(r#"type="luminanceToAlpha""#), "{defs}");
			assert!(!defs.contains("<!--effect-map-"), "{defs}");
		}

		// A graphic with effects that SVG takes through maps of their own takes the GPU's map
		let shadowed = Graphic::Vector(Box::new(circle.with_attribute(ATTR_EFFECTS, Effects::from_operations([drop_shadow(180., 3., 0.)]))));
		let (defs, maps) = render(shadowed);
		assert_eq!(maps, 1, "{defs}");
		assert!(defs.contains("<!--effect-map-") && !defs.contains("luminanceToAlpha"), "{defs}");
	}

	#[test]
	fn svg_masked_radius_blurs_after_other_effects_start_filters_of_their_own() {
		use graphic_types::EffectOperation;

		let masked_radius_blur = |radius: f64| EffectOperation::Blur {
			radius_mask: Graphic::from(Color::WHITE),
			radius,
			box_blur: false,
			gamma: false,
		};
		let blur = |radius: f64| EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius,
			box_blur: false,
			gamma: false,
		};
		let rows_of = |effects: Vec<EffectOperation>| svg_runs(&Effects::from_operations(effects)).into_iter().map(|(_, rows)| rows).collect::<Vec<_>>();

		// Each of a chain reads a fresh source rather than the levels of the one before
		assert_eq!(rows_of(vec![masked_radius_blur(8.), masked_radius_blur(8.), masked_radius_blur(8.)]), [0..1, 1..2, 2..3]);
		assert_eq!(rows_of(vec![blur(2.), masked_radius_blur(8.), blur(2.)]), [0..1, 1..3]);

		// Rows changing nothing, before it or as it, split nothing
		assert_eq!(rows_of(vec![blur(0.), masked_radius_blur(8.)]).len(), 1);
		assert_eq!(rows_of(vec![blur(2.), masked_radius_blur(0.)]).len(), 1);

		// A box blur takes its result as a map, reading nothing of its input, so it splits nothing either
		let masked_box_blur = EffectOperation::Blur {
			radius_mask: Graphic::from(Color::WHITE),
			radius: 8.,
			box_blur: true,
			gamma: false,
		};
		assert_eq!(rows_of(vec![blur(2.), masked_box_blur]).len(), 1);

		// Nor does a Gaussian after a Blend If fading the content, which takes its results as maps too, though one before the Blend If still splits
		let mut hides_darks = BlendIfRanges::default();
		hides_darks.content.gray.range_start = 50.;
		let blend_if = EffectOperation::BlendIf(Box::new(hides_darks));
		assert_eq!(rows_of(vec![blend_if.clone(), masked_radius_blur(8.), masked_radius_blur(8.)]).len(), 1);
		assert_eq!(rows_of(vec![blur(2.), masked_radius_blur(8.), blend_if, masked_radius_blur(8.)]), [0..1, 1..4]);

		// A Blend If reading only what lies beneath leaves the content unfaded, so the blur after it still starts afresh
		let mut beneath = BlendIfRanges::default();
		beneath.underlying.gray.range_start = 50.;
		assert_eq!(rows_of(vec![EffectOperation::BlendIf(Box::new(beneath)), masked_radius_blur(8.)]), [0..1, 1..2]);
	}

	#[test]
	fn svg_masked_radius_blurs_after_a_blend_if_fading_the_content_take_both_results_as_maps() {
		use graphic_types::EffectOperation;

		// Hidden by a Blend If, blurred by a radius mask, then painted red, which reads the full-strength result to paint within
		let mut hides_darks = BlendIfRanges::default();
		hides_darks.content.gray.range_start = 50.;
		let red = EffectOperation::Adjustment(Adjustment::ColorOverlay {
			color: Color::RED,
			blend_mode: BlendMode::Normal,
			opacity: 100.,
		});
		let effects = Effects::from_operations([
			EffectOperation::BlendIf(Box::new(hides_darks)),
			EffectOperation::Blur {
				radius_mask: Graphic::from(Color::WHITE),
				radius: 8.,
				box_blur: false,
				gamma: false,
			},
			red,
		]);

		// The faded and full-strength results come from planes 2 and 1, past the radius mask's luminance on plane 0, with no levels blurred in the filter
		let mut defs = String::new();
		let filters = write_filters(&mut defs, &effects, 1., [DVec2::ZERO, DVec2::splat(10.)], 0, &[String::new()]);
		let captures: Vec<EffectCapture> = filters.iter().flat_map(|filter| filter.maps.iter().map(|map| map.capture)).collect();
		assert_eq!(captures, [EffectCapture { index: 1, plane: 2 }, EffectCapture { index: 1, plane: 1 }], "{defs}");
		assert!(!defs.contains("feGaussianBlur"), "{defs}");
	}

	#[test]
	fn paints_fade_by_the_blend_ifs_stamped_on_them_where_they_read_their_colors() {
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// Shown only where the gray is at least half
		let mut hides_darks = BlendIfRanges::default();
		hides_darks.content.gray.falloff_start = 50.;
		hides_darks.content.gray.range_start = 50.;
		let blend_if = || Effect::new(&EffectOperation::BlendIf(Box::new(hides_darks)));
		let invert = || Effect::new(&EffectOperation::Adjustment(Adjustment::Invert));

		// Black is hidden, unless inverted before the Blend If reads it
		let mut hidden = Item::new_from_element(Color::BLACK);
		stamp_effect(&mut hidden, blend_if());
		assert_eq!(faded_paint_color(ItemRef::Item(&hidden), false).map(|color| color.a()), Some(0.));
		let mut inverted = Item::new_from_element(Color::BLACK);
		stamp_effect(&mut inverted, invert());
		stamp_effect(&mut inverted, blend_if());
		assert_eq!(faded_paint_color(ItemRef::Item(&inverted), false), Some(Color::WHITE));

		// A gradient's dark start is hidden and its light end shown
		let mut gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE]));
		stamp_effect(&mut gradient, blend_if());
		let (ramp, settings, _) = painted_gradient(ItemRef::Item(&gradient), false).expect("the Blend If fades the ramp");
		let close = |actual: Color, expected: Color| (actual.to_vec4() - expected.to_vec4()).abs().max_element() < 1e-6;
		assert!(ramp.evaluate(0., settings).a() < 1e-6, "the start is hidden");
		assert!(close(ramp.evaluate(1., settings), Color::WHITE), "the end shows");

		// So a vector filled with the hidden black draws nothing
		let mut square = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., 10., 10.).to_path(0.01));
		square.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::Color(hidden)));
		let mut render = SvgRender::new();
		List::new_from_item(square).render_svg(&mut render, &RenderParams::default());
		let svg = render.svg.to_svg_string();
		assert!(svg.contains(r##"fill="#000000" fill-opacity="0""##), "{svg}");
	}

	#[test]
	fn paints_carry_out_the_adjustments_stamped_on_them() {
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		let invert = || Effect::new(&EffectOperation::Adjustment(Adjustment::Invert));

		let mut color = Item::new_from_element(Color::BLACK);
		stamp_effect(&mut color, invert());
		assert_eq!(faded_paint_color(ItemRef::Item(&color), false), Some(Color::WHITE));

		let mut gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE]));
		stamp_effect(&mut gradient, invert());
		let (ramp, settings, _) = painted_gradient(ItemRef::Item(&gradient), false).unwrap();
		let close = |actual: Color, expected: Color| (actual.to_vec4() - expected.to_vec4()).abs().max_element() < 1e-6;
		assert!(close(ramp.evaluate(0., settings), Color::WHITE), "the start turns white");
		assert!(close(ramp.evaluate(1., settings), Color::BLACK), "the end turns black");
	}

	#[test]
	fn paints_fade_by_their_fill_before_their_adjustments_and_by_their_opacity_after() {
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		let close = |actual: Color, expected: Color| (actual.to_vec4() - expected.to_vec4()).abs().max_element() < 1e-6;
		let make_opaque = || Effect::new(&EffectOperation::Adjustment(Adjustment::MakeOpaque { strength: 100. }));
		let half_filled = |opacity: f64| Item::new_from_element(Color::RED).with_attribute(ATTR_OPACITY_FILL, 0.5).with_attribute(ATTR_OPACITY, opacity);

		// Making a half-filled red opaque restores what the fill faded, though not what the opacity fades after it
		let mut red = half_filled(1.);
		stamp_effect(&mut red, make_opaque());
		assert!(close(faded_paint_color(ItemRef::Item(&red), false).unwrap(), Color::RED));
		let mut faded_red = half_filled(0.5);
		stamp_effect(&mut faded_red, make_opaque());
		assert!(close(faded_paint_color(ItemRef::Item(&faded_red), false).unwrap(), Color::RED.with_alpha(0.5)));

		// Without effects, both fade it, though a masker drops the fill
		assert!(close(faded_paint_color(ItemRef::Item(&half_filled(0.5)), false).unwrap(), Color::RED.with_alpha(0.25)));
		assert!(close(faded_paint_color(ItemRef::Item(&half_filled(0.5)), true).unwrap(), Color::RED.with_alpha(0.5)));

		// A gradient's ramp takes the fill where its effects are carried out along it, leaving only the opacity to fade it by, and otherwise leaves both
		let half_filled_ramp = || Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE])).with_attribute(ATTR_OPACITY_FILL, 0.5);
		let mut opaque_ramp = half_filled_ramp();
		stamp_effect(&mut opaque_ramp, make_opaque());
		let (ramp, settings, opacity) = painted_gradient(ItemRef::Item(&opaque_ramp), false).unwrap();
		assert!(ramp.evaluate(0.5, settings).a() > 1. - 1e-6 && opacity == 1., "{opacity}");
		let plain_ramp = half_filled_ramp();
		let (ramp, settings, opacity) = painted_gradient(ItemRef::Item(&plain_ramp), false).unwrap();
		assert!(ramp.evaluate(0.5, settings).a() > 1. - 1e-6 && opacity == 0.5, "{opacity}");
	}

	/// A square 100 across covered by a `paint`.
	fn square_covered_by(coverage: Coverage, paint: Graphic) -> List<Vector> {
		use kurbo::Shape;

		let mut square = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., 100., 100.).to_path(0.1));
		square.set_attribute(ATTR_APPEARANCE, Appearance::new_single(coverage, paint));
		List::new_from_item(square)
	}

	/// A paint of `element` with the effect `operations` stamped on it.
	fn effected_paint<T>(element: T, operations: impl IntoIterator<Item = graphic_types::EffectOperation>) -> Item<T> {
		Item::new_from_element(element).with_attribute(ATTR_EFFECTS, Effects::from_operations(operations))
	}

	fn speckle(amount: f64) -> graphic_types::EffectOperation {
		graphic_types::EffectOperation::Speckle {
			amount,
			distribution: graphic_types::NoiseDistribution::Uniform,
			monochromatic: false,
			seed: 0,
		}
	}

	#[test]
	fn paints_draw_by_their_colors_only_where_every_effect_changes_each_color_alone() {
		use graphic_types::EffectOperation;

		let invert = EffectOperation::Adjustment(Adjustment::Invert);
		let mut darks_hidden = BlendIfRanges::default();
		darks_hidden.content.gray.falloff_start = 50.;
		darks_hidden.content.gray.range_start = 50.;
		let mut underlying_darks_hidden = BlendIfRanges::default();
		underlying_darks_hidden.underlying.gray.falloff_start = 50.;
		underlying_darks_hidden.underlying.gray.range_start = 50.;
		let twirl = EffectOperation::Twirl {
			angle: 90.,
			transform: DAffine2::from_scale(DVec2::splat(100.)),
		};
		let pixelate = EffectOperation::Pixelate { cell_size: 10., offset: DVec2::ZERO };

		// Adjustments, Blend Ifs reading the paint's own colors, and effects changing nothing keep to the fast path
		for operations in [vec![], vec![invert.clone()], vec![EffectOperation::BlendIf(Box::new(darks_hidden)), invert.clone()], vec![speckle(0.)]] {
			assert!(paint_draws_by_its_colors(&Graphic::Color(effected_paint(Color::BLACK, operations.clone()))), "{operations:?}");
			assert!(paint_draws_by_its_colors(&Graphic::Gradient(effected_paint(Gradient::default(), operations))));
		}

		// Effects reading neighbors, positions, or what lies beneath don't, nor do lists holding a paint with one
		for operation in [speckle(50.), twirl, pixelate, EffectOperation::BlendIf(Box::new(underlying_darks_hidden))] {
			assert!(!paint_draws_by_its_colors(&Graphic::Color(effected_paint(Color::BLACK, [operation.clone()]))), "{operation:?}");
			assert!(!paint_draws_by_its_colors(&Graphic::Gradient(effected_paint(Gradient::default(), [operation.clone()]))));

			let colors: List<Color> = [Item::new_from_element(Color::WHITE), effected_paint(Color::BLACK, [operation])].into_iter().collect();
			assert!(!paint_draws_by_its_colors(&Graphic::ColorList(colors)));
		}

		// So an inverted fill stays a plain color in SVG, without a pattern
		let mut render = SvgRender::new();
		square_covered_by(Coverage::new_fill(), Graphic::Color(effected_paint(Color::BLACK, [invert]))).render_svg(&mut render, &RenderParams::default());
		let svg = render.svg.to_svg_string();
		assert!(svg.contains(r##"fill="#ffffff""##) && !render.svg_defs.contains("<pattern"), "{svg}");
	}

	#[test]
	fn svg_paints_with_effects_beyond_their_colors_render_as_content_clipped_to_the_shape() {
		use glam::UVec2;
		use graphic_types::EffectOperation;
		use graphic_types::vector_types::vector::style::{Stroke, StrokeAlign};

		let in_view = RenderParams {
			view: Some(Footprint {
				resolution: UVec2::new(160, 160),
				..Default::default()
			}),
			..Default::default()
		};
		let stroke = |align: StrokeAlign| Coverage::new_stroke(&Stroke { align, ..Stroke::new(10.) });
		let coverages = || [Coverage::new_fill(), stroke(StrokeAlign::Center), stroke(StrokeAlign::Inside), stroke(StrokeAlign::Outside)];

		// A grained color or a twirled gradient, which SVG's filters can't draw in a pattern, takes the GPU's image of the vector
		let twirl = EffectOperation::Twirl {
			angle: 180.,
			transform: DAffine2::from_scale_angle_translation(DVec2::splat(100.), 0., DVec2::splat(50.)),
		};
		let gradient = || Gradient::from(vec![Color::BLACK, Color::WHITE]);
		for paint in [Graphic::Color(effected_paint(Color::RED, [speckle(50.)])), Graphic::Gradient(effected_paint(gradient(), [twirl]))] {
			for coverage in coverages() {
				let images = deferred_images_of(Graphic::VectorList(square_covered_by(coverage, paint.clone())), &in_view);
				assert!(
					matches!(
						&images[..],
						[DeferredImage {
							content: DeferredContent::Item(Graphic::Vector(_)),
							..
						}]
					),
					"{} images",
					images.len()
				);
			}
		}

		// A masked gradient, which SVG draws, paints natively through a pattern holding the mask
		let mut left_half = Vector::item_from_bezpath(&kurbo::Shape::to_path(&kurbo::Rect::new(0., 0., 50., 100.), 0.1));
		left_half.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::WHITE))));
		let mask = EffectOperation::Mask {
			mask: Graphic::VectorList(List::new_from_item(left_half)),
			mode: graphic_types::MaskMode::Luminance,
			density: 100.,
			feather: 0.,
			invert: false,
		};
		for coverage in coverages() {
			let mut render = SvgRender::new();
			square_covered_by(coverage, Graphic::Gradient(effected_paint(gradient(), [mask.clone()]))).render_svg(&mut render, &in_view);
			let (svg, defs) = (render.svg.to_svg_string(), render.svg_defs);
			assert!(render.deferred_images.is_empty() && render.effect_maps.is_empty(), "{svg}");
			assert!(svg.contains(r##"="url(#pattern-"##) && defs.contains("<pattern") && defs.contains("<mask"), "{svg}\n{defs}");
		}

		// Where no image can replace markup, the grained color paints through a pattern spanning the stroke as well as the fill
		let in_pattern = RenderParams { inside_pattern: true, ..in_view };
		let pattern_width = |coverage: Coverage| {
			let mut render = SvgRender::new();
			square_covered_by(coverage, Graphic::Color(effected_paint(Color::RED, [speckle(50.)]))).render_svg(&mut render, &in_pattern);
			assert!(render.deferred_images.is_empty(), "{}", render.svg.to_svg_string());

			let defs = render.svg_defs;
			let pattern = &defs[defs.find("<pattern").expect("the paint draws through a pattern")..];
			let width = pattern.split(r#"width=""#).nth(1).and_then(|rest| rest.split('"').next()).expect("the pattern has a width");
			width.parse::<f64>().unwrap()
		};
		assert_eq!(pattern_width(Coverage::new_fill()), 100.);
		for (align, stroked_width) in [(StrokeAlign::Center, 110.), (StrokeAlign::Inside, 100.), (StrokeAlign::Outside, 120.)] {
			let width = pattern_width(stroke(align));
			assert!(width >= stroked_width, "{align:?}: {width}");
		}
	}

	#[test]
	fn svg_endless_gradients_and_their_paints_blur_natively_and_pixelate_through_the_gpu() {
		use glam::UVec2;
		use graphic_types::EffectOperation;

		let in_view = RenderParams {
			view: Some(Footprint {
				resolution: UVec2::new(160, 160),
				..Default::default()
			}),
			..Default::default()
		};
		let blur = EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 4.,
			box_blur: false,
			gamma: false,
		};
		let pixelate = EffectOperation::Pixelate { cell_size: 10., offset: DVec2::ZERO };
		let gradient = |operation: &EffectOperation| Graphic::Gradient(effected_paint(Gradient::from(vec![Color::BLACK, Color::WHITE]), [operation.clone()]));
		let render_of = |graphic: Graphic| {
			let mut render = SvgRender::new();
			List::new_from_element(graphic).render_svg(&mut render, &in_view);
			render
		};

		// A gradient layer and a square it fills blur by SVG's own filter
		for graphic in [gradient(&blur), Graphic::VectorList(square_covered_by(Coverage::new_fill(), gradient(&blur)))] {
			let render = render_of(graphic);
			assert!(render.deferred_images.is_empty() && render.svg_defs.contains("feGaussianBlur"), "{}", render.svg_defs);
		}

		// SVG can't pixelate, so each takes the GPU's image of it
		for graphic in [gradient(&pixelate), Graphic::VectorList(square_covered_by(Coverage::new_fill(), gradient(&pixelate)))] {
			let images = render_of(graphic).deferred_images;
			assert_eq!(images.len(), 1);
		}
	}

	#[test]
	fn svg_shortcuts_for_opaque_or_transparent_paints_look_past_effects_that_might_change_alpha() {
		use graphic_types::vector_types::vector::style::{Stroke, StrokeAlign};
		use graphic_types::{CoverPlacement, EffectOperation};

		let svg_of = |list: List<Vector>| {
			let mut render = SvgRender::new();
			list.render_svg(&mut render, &RenderParams::default());
			(render.svg.to_svg_string(), render.svg_defs)
		};

		// Black faded away by a Blend If hiding the darks
		let mut darks_hidden = BlendIfRanges::default();
		darks_hidden.content.gray.falloff_start = 50.;
		darks_hidden.content.gray.range_start = 50.;
		let faded_black = || Graphic::Color(effected_paint(Color::BLACK, [EffectOperation::BlendIf(Box::new(darks_hidden))]));

		// A clipping base filled with it masks what clips to it by its alpha, rather than clipping to its outline as if it were opaque
		for (base_paint, clips) in [(Graphic::Color(Item::new_from_element(Color::BLACK)), true), (faded_black(), false)] {
			let mut list = square_covered_by(Coverage::new_fill(), base_paint);
			let clipped = square_covered_by(Coverage::new_fill(), Graphic::Color(Item::new_from_element(Color::RED)));
			list.push(clipped.into_iter().next().unwrap().with_attribute(ATTR_CLIPPING_MASK, true));

			let (svg, defs) = svg_of(list);
			assert_eq!(defs.contains("<clipPath"), clips, "{svg}\n{defs}");
			assert_eq!(defs.contains("<mask"), !clips, "{svg}\n{defs}");
		}

		// An outside stroke beneath it isn't hidden within the shape by drawing the fill over it, which would leave its inner half showing through
		for (fill_paint, paint_order) in [(Graphic::Color(Item::new_from_element(Color::BLACK)), true), (faded_black(), false)] {
			let mut list = square_covered_by(Coverage::new_fill(), fill_paint);
			let red = Graphic::Color(Item::new_from_element(Color::RED));
			let outside = Stroke {
				align: StrokeAlign::Outside,
				..Stroke::new(10.)
			};
			let mut appearance = list.attribute::<Appearance>(ATTR_APPEARANCE, 0).unwrap().clone();
			appearance.replace_or_insert(Coverage::new_stroke(&outside), red, DAffine2::IDENTITY, CoverPlacement::Above);
			list.set_attribute(ATTR_APPEARANCE, 0, appearance);

			let (svg, defs) = svg_of(list);
			assert_eq!(svg.contains("paint-order"), paint_order, "{svg}");
			assert_eq!(defs.contains("alignment-"), !paint_order, "{svg}\n{defs}");
		}

		// A transparent stroke made opaque is drawn
		let transparent_red = Color::from_rgbaf32_unchecked(1., 0., 0., 0.);
		let made_opaque = Graphic::Color(effected_paint(transparent_red, [EffectOperation::Adjustment(Adjustment::MakeOpaque { strength: 100. })]));
		let (svg, _) = svg_of(square_covered_by(Coverage::new_stroke(&Stroke::new(4.)), made_opaque));
		assert!(svg.contains(r##"stroke="#ff0000""##), "{svg}");
	}

	#[test]
	fn svg_fills_drawn_apart_from_an_aligned_stroke_share_the_shapes_opacity_and_blend_mode() {
		use graphic_types::CoverPlacement;
		use graphic_types::vector_types::vector::style::{Stroke, StrokeAlign};

		// A translucent fill can't hide an outside stroke's inner half, so it's drawn as a path of its own
		let mut list = square_covered_by(Coverage::new_fill(), Graphic::Color(Item::new_from_element(Color::RED.with_alpha(0.5))));
		let outside = Stroke {
			align: StrokeAlign::Outside,
			..Stroke::new(10.)
		};
		let mut appearance = list.attribute::<Appearance>(ATTR_APPEARANCE, 0).unwrap().clone();
		appearance.replace_or_insert(
			Coverage::new_stroke(&outside),
			Graphic::Color(Item::new_from_element(Color::BLUE)),
			DAffine2::IDENTITY,
			CoverPlacement::Above,
		);
		list.set_attribute(ATTR_APPEARANCE, 0, appearance);
		list.set_attribute(ATTR_OPACITY, 0, 0.5);
		list.set_attribute(ATTR_BLEND_MODE, 0, BlendMode::Multiply);

		let mut render = SvgRender::new();
		list.render_svg(&mut render, &RenderParams::default());
		let svg = render.svg.to_svg_string();

		// Both paths lie in one group taking the opacity and blend mode, which neither takes again
		let group = &svg[svg.find("<g").expect("the paths are grouped")..];
		assert!(group.matches("<path").count() == 2, "{svg}");
		assert!(svg.matches(r#" opacity="0.5""#).count() == 1 && group.starts_with(r#"<g opacity="0.5""#), "{svg}");
		assert!(svg.matches("multiply").count() == 1, "{svg}");
	}

	#[test]
	fn svg_clipping_bases_filled_by_an_inherited_paint_clip_by_its_alpha() {
		use graphic_types::EffectOperation;

		// Black faded away by a Blend If hiding the darks, or plain opaque black
		let mut darks_hidden = BlendIfRanges::default();
		darks_hidden.content.gray.falloff_start = 50.;
		darks_hidden.content.gray.range_start = 50.;
		let faded_black = Graphic::Color(effected_paint(Color::BLACK, [EffectOperation::BlendIf(Box::new(darks_hidden))]));
		let opaque_black = Graphic::Color(Item::new_from_element(Color::BLACK));

		// A group's fill cascades to a square without its own, which a red square clips to
		for (inherited_fill, clips) in [(opaque_black, true), (faded_black, false)] {
			let mut squares = square_covered_by(Coverage::new_fill(), Graphic::default());
			squares.set_attribute(ATTR_APPEARANCE, 0, Appearance::default());
			let clipped = square_covered_by(Coverage::new_fill(), Graphic::Color(Item::new_from_element(Color::RED)));
			squares.push(clipped.into_iter().next().unwrap().with_attribute(ATTR_CLIPPING_MASK, true));
			let group = Item::new_from_element(Graphic::VectorList(squares)).with_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), inherited_fill));

			let mut render = SvgRender::new();
			List::new_from_item(group).render_svg(&mut render, &RenderParams::default());
			let (svg, defs) = (render.svg.to_svg_string(), render.svg_defs);
			assert_eq!(defs.contains("<clipPath"), clips, "{svg}\n{defs}");
			assert_eq!(defs.contains("<mask"), !clips, "{svg}\n{defs}");
		}
	}

	#[test]
	fn svg_endless_colors_carry_out_filters_over_the_area_in_view_in_nested_groups() {
		use glam::UVec2;
		use graphic_types::EffectOperation;

		let render_params = RenderParams {
			view: Some(Footprint {
				resolution: UVec2::new(96, 64),
				..Default::default()
			}),
			for_export: true,
			..Default::default()
		};
		let render_of = |effects: Vec<EffectOperation>| {
			let color = Item::new_from_element(Color::BLUE).with_attribute(ATTR_EFFECTS, Effects::from_operations(effects));
			let mut render = SvgRender::new();
			List::new_from_item(color).render_svg(&mut render, &render_params);
			(render.svg.to_svg_string(), render.svg_defs)
		};

		// A kernel whose weights don't sum to one, or an offset, changes even a flat color, so it's carried out over the view
		let (_, defs) = render_of(vec![EffectOperation::convolution_kernel("1", Some(2.), 64., false)]);
		assert!(defs.contains(r#"<filter id="effects-"#), "{defs}");
		assert!(!render_of(Vec::new()).1.contains("<filter"));

		// A native kernel after a blur starts a filter of its own, in a group nested in the layer's rather than listed beside it
		let blur = EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		let (svg, _) = render_of(vec![
			blur,
			EffectOperation::convolution_kernel(
				"0 -1 0
-1 5 -1
0 -1 0",
				Some(1.),
				0.,
				false,
			),
		]);
		assert_eq!(svg.matches(r#"<g filter="url(#effects-"#).count(), 2, "{svg}");
		assert!(!svg.contains(") url("), "{svg}");
	}

	#[test]
	fn svg_endless_gradients_carry_out_filters_over_the_area_in_view() {
		use glam::UVec2;
		use graphic_types::EffectOperation;

		let render_params = RenderParams {
			view: Some(Footprint {
				resolution: UVec2::new(96, 64),
				..Default::default()
			}),
			..Default::default()
		};
		let defs_of = |effects: Vec<EffectOperation>| {
			let gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE])).with_attribute(ATTR_EFFECTS, Effects::from_operations(effects));
			let mut render = SvgRender::new();
			List::new_from_item(gradient).render_svg(&mut render, &render_params);
			render.svg_defs
		};

		// A gradient has details for a kernel to read, which it reads across the view and as far past it as the kernel reaches
		let kernel = EffectOperation::convolution_kernel("-1 0 1", Some(1.), 128., false);
		let margin = 2. * kernel.working_reach();
		let defs = defs_of(vec![kernel]);
		assert!(defs.contains(r#"<filter id="effects-"#), "{defs}");
		let attribute = |name: &str| {
			defs.split(&format!(r#" {name}=""#))
				.nth(1)
				.and_then(|rest| rest.split('"').next())
				.and_then(|value| value.parse::<f64>().ok())
		};
		let region = ["x", "y", "width", "height"].map(|name| attribute(name).unwrap_or(f64::NAN));
		let expected = [-margin, -margin, 96. + 2. * margin, 64. + 2. * margin];
		assert!(region.iter().zip(expected).all(|(actual, expected)| (actual - expected).abs() < 1e-9), "{region:?} in {defs}");
		assert!(!defs_of(Vec::new()).contains("<filter"));
	}

	#[test]
	fn svg_endless_colors_and_gradients_draw_their_warps_as_the_gpu_renders_them_in_view() {
		use glam::UVec2;
		use graphic_types::EffectOperation;

		let render_params = RenderParams {
			view: Some(Footprint {
				resolution: UVec2::new(96, 64),
				..Default::default()
			}),
			for_export: true,
			..Default::default()
		};
		let images_of = |graphic: Graphic| {
			let mut render = SvgRender::new();
			List::new_from_element(graphic).render_svg(&mut render, &render_params);
			render.deferred_images.len()
		};

		// Each warp's circle or square bounds where it changes the content, so it's carried out over the view, unless its transform collapses
		let in_view = DAffine2::from_translation(DVec2::new(48., 32.)) * DAffine2::from_scale(DVec2::splat(40.));
		let twirl = |transform| Effects::from_operations([EffectOperation::Twirl { angle: 90., transform }]);
		let wrap = Effects::from_operations([EffectOperation::PolarCoordinates { inverse: false, transform: in_view }]);
		let gradient = |effects| Graphic::Gradient(Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE])).with_attribute(ATTR_EFFECTS, effects));
		let color = |effects| Graphic::Color(Item::new_from_element(Color::BLUE).with_attribute(ATTR_EFFECTS, effects));

		assert_eq!(images_of(gradient(twirl(in_view))), 1);
		assert_eq!(images_of(color(wrap)), 1);
		assert_eq!(images_of(gradient(twirl(DAffine2::from_scale(DVec2::new(40., 0.))))), 0);

		// Likewise for a warp on a group holding an endless gradient
		let plain_gradient = Graphic::Gradient(Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE])));
		let group = Graphic::Graphic(Box::new(Item::new_from_element(plain_gradient).with_attribute(ATTR_EFFECTS, twirl(in_view))));
		assert_eq!(images_of(group), 1);
	}

	#[test]
	fn warps_reach_their_turned_square_past_what_nested_effects_paint() {
		use graphic_types::EffectOperation;

		// A square 10 across blurred inside a group unwrapped across a square twice as large turned an eighth, with its corners 10√2 from the middle
		let blur = EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: 1.,
			box_blur: false,
			gamma: false,
		};
		let unwrap = EffectOperation::PolarCoordinates {
			inverse: true,
			transform: DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_angle(std::f64::consts::FRAC_PI_4) * DAffine2::from_scale(DVec2::splat(20.)),
		};
		let group = Item::new_from_element(Graphic::VectorList(orange_square(&[blur], 1., 1.))).with_attribute(ATTR_EFFECTS, Effects::from_operations([unwrap]));

		let RenderBoundingBox::Rectangle([min, max]) = graphic_list_painted_bounds(&List::new_from_item(group)) else {
			panic!("the group should have bounds");
		};
		let corner = 10. * std::f64::consts::SQRT_2;
		assert!(
			min.cmple(DVec2::splat(5. - corner)).all() && max.cmpge(DVec2::splat(5. + corner)).all(),
			"the bounds {min} to {max} cut off the square's corners"
		);
	}

	/// A 2 by 2 raster of a dark orange placed by `transform`, blending by `blend_mode`.
	fn blended_image(transform: DAffine2, blend_mode: BlendMode) -> Item<Image> {
		use graphic_types::raster_types::PixelGrid;

		let color = Color::from_gamma_srgb_channels(0.6, 0.3, 0.1, 1.);
		Item::new_from_element(Image::new(PixelGrid::new(2, 2, color)))
			.with_attribute(ATTR_TRANSFORM, transform)
			.with_attribute(ATTR_BLEND_MODE, blend_mode)
	}

	/// A unit square of a solid `color` placed by `transform`, blending by `blend_mode`.
	fn colored_square(color: Color, transform: DAffine2, blend_mode: BlendMode) -> Item<Vector> {
		use kurbo::Shape;

		let mut item = Vector::item_from_bezpath(&kurbo::Rect::new(0., 0., 1., 1.).to_path(0.1));
		item.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(color))));
		item.set_attribute(ATTR_TRANSFORM, transform);
		item.set_attribute(ATTR_BLEND_MODE, blend_mode);
		item
	}

	/// The markup inside each mask showing what lies beneath a layer blending by a mode CSS lacks, in the order they're written to the `defs`.
	fn layer_blend_masks(defs: &str) -> Vec<&str> {
		defs.split(r#"<mask id="layer-blend-beneath-"#).skip(1).filter_map(|rest| rest.split("</mask>").next()).collect()
	}

	#[test]
	fn svg_layers_in_modes_css_lacks_blend_onto_a_copy_of_what_lies_beneath() {
		let placement = DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.));

		for blend_mode in BlendMode::list().into_iter().flatten().copied() {
			let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
			images.push(blended_image(placement, blend_mode));
			let render = exported(&images);
			let svg = render.svg.to_svg_string();

			// The modes CSS has blend natively
			if !blend_mode.reads_backdrop() {
				let native = blend_mode == BlendMode::Normal || svg.contains(&blend_mode.render().trim().to_string());
				assert!(native && layer_blend_masks(&render.svg_defs).is_empty(), "{blend_mode}: {svg}");
				continue;
			}

			// The layer's alpha shows the blend, built on a copy of the image beneath, which also shows it by its alpha, and on copies of the layer
			assert!(svg.contains(r#"mask="url(#layer-blend-shown-"#) && !svg.contains("mix-blend-mode: normal"), "{blend_mode}: {svg}");
			let masks = layer_blend_masks(&render.svg_defs);
			assert!(matches!(masks[..], [mask] if mask.contains(r##"<use href="#backdrop-"##)), "{blend_mode}: {}", render.svg_defs);
			assert!(svg.contains(r##"<use href="#layer-blend-layer-"##), "{blend_mode}: {svg}");
		}

		// Divide is Color Dodge by the inverted layer, and Pin Light darkens then lightens
		let routes = |blend_mode: BlendMode| {
			let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
			images.push(blended_image(placement, blend_mode));
			exported(&images).svg.to_svg_string()
		};
		assert!(routes(BlendMode::Divide).contains("mix-blend-mode: color-dodge"));
		let pin_light = routes(BlendMode::PinLight);
		assert!(pin_light.find("mix-blend-mode: darken") < pin_light.find("mix-blend-mode: lighten"), "{pin_light}");
	}

	#[test]
	fn color_dodge_and_burn_layers_read_what_lies_beneath_only_below_a_full_fill() {
		let placement = DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.));

		for blend_mode in [BlendMode::ColorDodge, BlendMode::ColorBurn] {
			for (fill, opacity) in [(1., 1.), (1., 0.5), (0.5, 1.), (0., 0.5)] {
				let item = blended_image(placement, blend_mode).with_attribute(ATTR_OPACITY_FILL, fill).with_attribute(ATTR_OPACITY, opacity);
				let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
				images.push(item.clone());
				let render = exported(&images);
				let svg = render.svg.to_svg_string();
				let case = format!("{blend_mode} at fill {fill} and opacity {opacity}");

				// At a full fill, at any opacity, the layer blends natively, with no effects group for Vello to draw it through and no copy of what lies beneath in SVG
				let compositing = ItemRef::Item(&item).compositing(&RenderParams::default(), placement);
				if fill >= 1. {
					assert!(compositing.effects.is_none() && svg.contains(blend_mode.render().trim()), "{case}: {svg}");
					assert!(layer_blend_masks(&render.svg_defs).is_empty() && !render.svg_defs.contains("backdrop-"), "{case}: {}", render.svg_defs);
					continue;
				}

				// Below it, the layer moved toward neutral by its fill blends onto a copy of what lies beneath, as in the modes CSS lacks
				assert!(compositing.effects.is_some(), "{case}");
				assert!(
					matches!(layer_blend_masks(&render.svg_defs)[..], [mask] if mask.contains(r##"<use href="#backdrop-"##)),
					"{case}: {}",
					render.svg_defs
				);
				assert!(svg.contains(r#"mask="url(#layer-blend-shown-"#) && render.svg_defs.contains("layer-blend-fill-shown-"), "{case}: {svg}");
			}
		}
	}

	#[test]
	fn svg_pieces_beneath_the_content_blend_by_their_own_modes_unmoved_by_its_fill() {
		use graphic_types::{EffectKind, EffectOperation};

		let in_mode = |mut operation: EffectOperation, mode: BlendMode| {
			if let EffectOperation::DropShadow { blend_mode, .. } | EffectOperation::OuterGlow { blend_mode, .. } = &mut operation {
				*blend_mode = mode;
			}
			operation
		};
		let mut glow = in_mode(EffectOperation::default_for(EffectKind::OuterGlow), BlendMode::ColorDodge);
		if let EffectOperation::OuterGlow { color, spread, size, .. } = &mut glow {
			(*color, *spread, *size) = (Graphic::from(Color::from_gamma_srgb_channels(0.4, 0.2, 0.5, 1.)), 100., 2.);
		}
		let cases = [
			(
				"a Linear Burn shadow under normal content",
				in_mode(drop_shadow(135., 3., 0.), BlendMode::LinearBurn),
				BlendMode::Normal,
				1.,
			),
			(
				"a normal shadow under Linear Burn content at half fill",
				in_mode(drop_shadow(135., 3., 0.), BlendMode::Normal),
				BlendMode::LinearBurn,
				0.5,
			),
			("a Color Dodge glow under Color Dodge content at half fill", glow, BlendMode::ColorDodge, 0.5),
			(
				"a Linear Burn shadow under Linear Burn content at half fill",
				in_mode(drop_shadow(135., 3., 0.), BlendMode::LinearBurn),
				BlendMode::LinearBurn,
				0.5,
			),
		];

		for (case, piece, content_mode, fill) in cases {
			let piece_mode = match &piece {
				EffectOperation::DropShadow { blend_mode, .. } | EffectOperation::OuterGlow { blend_mode, .. } => *blend_mode,
				_ => unreachable!(),
			};
			let mut squares = List::new_from_item(colored_square(Color::WHITE, DAffine2::from_scale(DVec2::splat(30.)), BlendMode::Normal));
			squares.push(orange_square_item(&[piece], fill, 1.).with_attribute(ATTR_BLEND_MODE, content_mode));
			let render = exported(&squares);
			let svg = render.svg.to_svg_string();

			// The content's layer blends onto the copy of what lies beneath where its mode reads it at its fill, and a piece's where its own mode does, at full strength
			let content_blends = content_mode.layer_reads_backdrop(fill as f32);
			let blended_layers: Vec<&str> = svg
				.match_indices(r#"<g id="layer-blend-layer-"#)
				.filter_map(|(start, _)| element_markup(&svg[start..], r#"<g id="layer-blend-layer-"#))
				.collect();
			let holds_content = |layer: &str| layer.contains(r#"<g id="effects-content-"#);
			assert_eq!(blended_layers.iter().filter(|layer| holds_content(layer)).count(), content_blends as usize, "{case}: {svg}");
			assert_eq!(
				blended_layers.iter().filter(|layer| !holds_content(layer)).count(),
				piece_mode.reads_backdrop() as usize,
				"{case}: {svg}"
			);
			assert_eq!(
				render.svg_defs.matches(r#"<mask id="layer-blend-fill-shown-"#).count(),
				(fill < 1. && content_blends) as usize,
				"{case}"
			);

			// A piece in a mode CSS has blends natively, beneath the content
			if piece_mode != BlendMode::Normal && !piece_mode.reads_backdrop() {
				let native = svg.find(piece_mode.render().trim()).unwrap_or(usize::MAX);
				assert!(native < svg.find("layer-blend-shown-").unwrap_or(usize::MAX), "{case}: {svg}");
			}
		}
	}

	#[test]
	fn svg_color_dodge_and_burn_layers_blend_natively_over_a_shadow_beneath_them_not_knocked_out() {
		use graphic_types::EffectOperation;

		for (blend_mode, knockout) in [(BlendMode::ColorDodge, false), (BlendMode::ColorBurn, false), (BlendMode::ColorDodge, true)] {
			let mut shadow = drop_shadow(135., 3., 0.);
			if let EffectOperation::DropShadow { knockout: knocks_out, .. } = &mut shadow {
				*knocks_out = knockout;
			}
			let mut squares = List::new_from_item(colored_square(Color::WHITE, DAffine2::from_scale(DVec2::splat(30.)), BlendMode::Normal));
			squares.push(orange_square_item(&[shadow], 0.5, 1.).with_attribute(ATTR_BLEND_MODE, blend_mode));
			let render = exported(&squares);
			let svg = render.svg.to_svg_string();

			// A copy of what lies beneath the item would leave out the shadow showing beneath the content, so the layer blends natively at its fill
			let native = svg.contains(blend_mode.render().trim()) && layer_blend_masks(&render.svg_defs).is_empty();
			assert_eq!(native, !knockout, "{blend_mode} over a shadow with knockout {knockout}: {svg}");
		}
	}

	#[test]
	fn svg_color_dodge_layers_blending_natively_fade_by_their_fill_in_their_first_effect_run() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// Opaque 0.4 gray in Color Dodge at half fill, made opaque, then scaled, then casting a normal shadow it doesn't knock out
		let gray = Color::from_gamma_srgb_channels(0.4, 0.4, 0.4, 1.);
		let mut content = Item::new_from_element(Image::new(PixelGrid::new(2, 2, gray)))
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(20.)) * DAffine2::from_scale(DVec2::splat(40.)))
			.with_attribute(ATTR_BLEND_MODE, BlendMode::ColorDodge)
			.with_attribute(ATTR_OPACITY_FILL, 0.5);
		stamp_effect(&mut content, Effect::new(&EffectOperation::Adjustment(Adjustment::MakeOpaque { strength: 100. })));
		content.set_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(20.)) * DAffine2::from_scale(DVec2::splat(60.)));
		let mut shadow = drop_shadow(135., 10., 0.);
		if let EffectOperation::DropShadow { knockout, .. } = &mut shadow {
			*knockout = false;
		}
		stamp_effect(&mut content, Effect::new(&shadow));
		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(128.)), false));
		images.push(content);
		let render = exported(&images);
		let svg = render.svg.to_svg_string();

		// It blends natively, and the fill fades it in the filter of the run Make Opaque is in, before that restores its alpha, as on the GPU
		assert!(layer_blend_masks(&render.svg_defs).is_empty() && svg.contains("mix-blend-mode: color-dodge"), "{svg}");
		let filters: Vec<&str> = render.svg_defs.split("<filter ").skip(1).filter_map(|rest| rest.split("</filter>").next()).collect();
		let faded: Vec<&&str> = filters.iter().filter(|filter| filter.contains(r#"<feFuncA type="linear" slope="0.5""#)).collect();
		assert!(
			matches!(faded[..], [filter] if filter.contains(r#"<feFuncA type="table" tableValues="0.0000 1.0000"#)),
			"{}",
			render.svg_defs
		);
	}

	#[test]
	fn svg_layer_blends_with_nothing_beneath_draw_the_layer_faded_by_a_fill_moving_it_toward_neutral() {
		let mut image = blended_image(DAffine2::from_scale(DVec2::splat(10.)), BlendMode::LinearDodge);
		image.set_attribute(ATTR_OPACITY_FILL, 0.5);
		let render = exported(&List::new_from_item(image));
		let svg = render.svg.to_svg_string();

		assert!(layer_blend_masks(&render.svg_defs).is_empty() && svg.contains(r#"opacity="0.5""#), "{svg}");
	}

	/// A 20 unit white image under `count` images, each a unit farther along the diagonal, adding onto what lies beneath them.
	fn stacked_layer_blends(count: usize) -> List<Image> {
		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		for index in 0..count {
			images.push(blended_image(
				DAffine2::from_translation(DVec2::splat(index as f64)) * DAffine2::from_scale(DVec2::splat(10.)),
				BlendMode::LinearDodge,
			));
		}
		images
	}

	#[test]
	fn exported_svg_layer_blends_over_others_blend_onto_an_embedded_image_of_what_lies_beneath_rather_than_nested_copies() {
		for count in [2, 3, 5] {
			let render = exported(&stacked_layer_blends(count));

			// Only the lowest copies what lies beneath in markup, and each above takes an image of the white image and the blends beneath it
			let masks = layer_blend_masks(&render.svg_defs);
			assert_eq!(masks.len(), count, "{count}: {}", render.svg_defs);
			assert!(
				masks[0].contains(r##"<use href="#backdrop-"##) && !deferred_image::holds_image_markers(masks[0]),
				"{count}: {}",
				masks[0]
			);
			assert_eq!(render.deferred_images.len(), count - 1, "{count}");
			for (index, image) in render.deferred_images.iter().enumerate() {
				assert_eq!(drawn_beneath(image), [index + 2], "{count}");
				assert!(masks[index + 1].contains(&deferred_image::image_markers(image.id).0), "{count}: {}", masks[index + 1]);
			}
		}
	}

	#[test]
	fn svg_layer_blends_where_no_image_can_replace_markup_leave_the_blends_beneath_out_of_theirs() {
		const COUNT: usize = 20;
		let images = stacked_layer_blends(COUNT);
		let mut render = SvgRender::new();
		let in_pattern = RenderParams {
			inside_pattern: true,
			..Default::default()
		};
		images.render_svg(&mut render, &in_pattern);

		// Every image blends, only the lowest onto a copy it references
		let masks = layer_blend_masks(&render.svg_defs);
		assert!(render.deferred_images.is_empty());
		assert_eq!(masks.len(), COUNT, "{}", render.svg_defs);
		assert_eq!(render.svg_defs.matches(r##"<use href="#backdrop-"##).count(), 1, "{}", render.svg_defs);

		// Each above copies the images beneath without the blends they draw, so it grows with them rather than doubling
		for (index, mask) in masks.iter().enumerate().skip(1) {
			assert!(mask.contains("<image") && !mask.contains("layer-blend-beneath-"), "mask {index}: {mask}");
			assert!(mask.len() <= (index + 1) * masks[1].len(), "mask {index} holds {} bytes against {}", mask.len(), masks[1].len());
		}
	}

	#[test]
	fn svg_layer_blends_in_a_faded_group_copy_only_what_the_group_drew_beneath_them() {
		let (orange, blue) = (Color::from_gamma_srgb_channels(1., 0.5, 0., 1.), Color::from_gamma_srgb_channels(0., 0., 1., 1.));
		let square = |color: Color, scale: f64, blend_mode: BlendMode| colored_square(color, DAffine2::from_scale(DVec2::splat(scale)), blend_mode);

		// An orange square beneath a faded group of a blue square and one blending onto it
		let mut inner = List::new_from_item(square(blue, 10., BlendMode::Normal));
		inner.push(square(orange, 8., BlendMode::LinearDodge));
		let group = Item::new_from_element(Graphic::VectorList(inner)).with_attribute(ATTR_OPACITY, 0.5);
		let mut list = List::new_from_item(Item::new_from_element(Graphic::VectorList(List::new_from_item(square(orange, 20., BlendMode::Normal)))));
		list.push(group);
		let render = exported(&list);
		let svg = render.svg.to_svg_string();

		// The group isolates what it draws, so the blend copies only the blue square beneath it
		let masks = layer_blend_masks(&render.svg_defs);
		let [mask] = masks[..] else { panic!("one layer blends: {}", render.svg_defs) };
		let copied = mask
			.split(r##"<use href="#"##)
			.nth(1)
			.and_then(|rest| rest.split('"').next())
			.expect("the mask copies what lies beneath");
		let wrapper = element_markup(&svg, &format!(r#"<g id="{copied}""#)).expect("the copied markup is wrapped");
		assert!(wrapper.contains(r##"fill="#0000ff""##) && !wrapper.contains(r##"fill="#ff8000""##), "{wrapper}");
	}

	#[test]
	fn svg_blend_ifs_fade_a_layer_once_it_blends_by_a_mode_css_lacks() {
		let mut ranges = graphic_types::blend_if::BlendIfRanges::default();
		ranges.underlying.gray.range_start = 50.;
		let mut item = blend_if_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), ranges, false);
		item.set_attribute(ATTR_BLEND_MODE, BlendMode::LinearBurn);
		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		images.push(item);
		let render = exported(&images);
		let svg = render.svg.to_svg_string();

		// Blend If's mask goes on a group around the blend, which its layer's alpha shows
		let faded = element_markup(&svg, r#"<g mask="url(#blend-if-mask-"#).unwrap_or_else(|| panic!("Blend If fades the layer: {svg}"));
		assert!(faded.contains(r#"mask="url(#layer-blend-shown-"#), "{faded}");
	}

	#[test]
	fn svg_layer_blends_in_the_viewport_embed_the_layers_images_and_read_an_image_of_the_canvases_beneath() {
		use graphic_types::raster_types::PixelGrid;

		// An opaque white image in Darker Color over an opaque gray one, which keeps the gray
		let gray = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::from_gamma_srgb_channels(0.5, 0.5, 0.5, 1.)))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(20.)));
		let white = white_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), false).with_attribute(ATTR_BLEND_MODE, BlendMode::DarkerColor);
		let mut images = List::new_from_item(gray);
		images.push(white);
		let mut render = SvgRender::new();
		images.render_svg(&mut render, &RenderParams::default());
		let svg = render.svg.to_svg_string();

		// The layer's image is embedded, so the masks reading its alpha and luma through references to it read its own pixels
		let layer = element_markup(&svg, r#"<g id="layer-blend-layer-"#).unwrap_or_else(|| panic!("the layer blends: {svg}"));
		assert!(layer.contains(r#"href="data:image/png"#) && !layer.contains("data-canvas-placeholder"), "{layer}");

		// The gray image draws through a canvas, which no mask can read, so they read the GPU's image of it instead
		let [beneath] = &render.deferred_images[..] else {
			panic!("one image of what lies beneath: {}", render.deferred_images.len())
		};
		assert!(matches!(beneath.content, DeferredContent::Beneath { .. }) && !beneath.render_params.to_canvas());
		let masks = layer_blend_masks(&render.svg_defs);
		assert!(
			svg.contains("data-canvas-placeholder") && !render.svg_defs.contains(r##"<use href="#backdrop-"##),
			"{}",
			render.svg_defs
		);
		assert!(masks.len() == 1 && masks[0].contains(&deferred_image::image_markers(beneath.id).0), "{masks:?}");
	}

	#[test]
	fn svg_layer_blends_in_the_viewport_draw_through_canvases_where_they_blend_onto_nothing() {
		use graphic_types::raster_types::PixelGrid;

		let image = |color: Color, scale: f64| Item::new_from_element(Image::new(PixelGrid::new(2, 2, color))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(scale)));
		let blended = |clipped: bool| {
			let image = image(Color::from_gamma_srgb_channels(0.6, 0.3, 0.1, 1.), 10.).with_attribute(ATTR_CLIPPING_MASK, clipped);
			Item::new_from_element(Graphic::Image(Box::new(image))).with_attribute(ATTR_BLEND_MODE, BlendMode::LinearBurn)
		};

		// Alone, alone in a normal group (whose tag draws nothing beneath it), or clipped by the image beneath, which keeps it from blending
		let alone = List::new_from_item(blended(false));
		let in_group = List::new_from_item(Item::new_from_element(Graphic::Image(Box::new(
			image(Color::from_gamma_srgb_channels(0.6, 0.3, 0.1, 1.), 10.).with_attribute(ATTR_BLEND_MODE, BlendMode::LinearBurn),
		))));
		let mut clipped = List::new_from_item(Item::new_from_element(Graphic::Image(Box::new(image(Color::WHITE, 20.)))));
		clipped.push(blended(true));

		for (case, graphics) in [("alone", alone), ("in a group", in_group), ("clipped", clipped)] {
			let mut render = SvgRender::new();
			graphics.render_svg(&mut render, &RenderParams::default());
			let svg = render.svg.to_svg_string();
			assert!(layer_blend_masks(&render.svg_defs).is_empty() && !svg.contains("data:image/png"), "{case}: {svg}");
		}
	}

	#[test]
	fn svg_layer_blends_wrap_the_image_the_gpu_renders_of_content_no_filter_expresses() {
		use graphic_types::raster_types::PixelGrid;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// No SVG filter carries out the Vibrance, so the GPU renders the image, in Linear Burn at a fill of half and under Blend If's mask
		let mut ranges = graphic_types::blend_if::BlendIfRanges::default();
		ranges.underlying.gray.range_start = 50.;
		let mut item = blended_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), BlendMode::LinearBurn);
		stamp_effect(&mut item, Effect::new(&EffectOperation::BlendIf(Box::new(ranges))));
		stamp_effect(&mut item, Effect::new(&EffectOperation::Adjustment(Adjustment::Vibrance { vibrance: 0., saturation: -100. })));
		item.set_attribute(ATTR_OPACITY_FILL, 0.5);
		item.set_attribute(ATTR_OPACITY, 0.8);
		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		images.push(item);

		for (case, render_params) in [("exported", exported_params()), ("in the viewport", RenderParams::default())] {
			let mut render = SvgRender::new();
			images.render_svg(&mut render, &render_params);
			let mut svg = render.svg.to_svg_string();

			// The image takes the blend's groups and its opacity, and Blend If's mask around them, rather than its mode in CSS, which has none of them
			let items = render.deferred_images.iter().filter(|image| matches!(image.content, DeferredContent::Item(_))).collect::<Vec<_>>();
			let [image] = items[..] else { panic!("{case}: one image of the item, not {}", items.len()) };
			assert!(
				image.blend_mode == BlendMode::Normal && image.opacity == 1. && image.mask.is_none() && !image.render_params.to_canvas(),
				"{case}"
			);
			let DeferredContent::Item(Graphic::Image(content)) = &image.content else {
				panic!("{case}: the raster's image")
			};
			assert!(content.attribute::<f64>(ATTR_OPACITY_FILL).is_none(), "{case}: the blend moves the image by its fill");

			let faded = element_markup(&svg, r#"<g mask="url(#blend-if-mask-"#).unwrap_or_else(|| panic!("{case}: Blend If fades the layer: {svg}"));
			let shown = element_markup(faded, r#"<g mask="url(#layer-blend-shown-"#).unwrap_or_else(|| panic!("{case}: the layer blends: {faded}"));
			assert!(shown.contains(r#"opacity="0.8""#) && render.svg_defs.contains("layer-blend-fill-shown-"), "{case}: {shown}");
			let layer = element_markup(shown, r#"<g id="layer-blend-layer-"#).unwrap_or_else(|| panic!("{case}: the layer is referenced: {shown}"));
			assert!(layer.contains(&deferred_image::image_markers(image.id).0), "{case}: {layer}");

			// The markup between the markers, shown while the GPU renders the image or if it can't, takes the opacity and fill only from the blend around it
			assert!(!layer.contains(" opacity=") && svg.matches(r#" opacity="0.8""#).count() == 1, "{case}: {svg}");

			// Once the GPU's image replaces its markers, it's embedded in the layer the masks read
			let layout = image.layout(DAffine2::IDENTITY, DVec2::splat(100.), 8192).expect("the image lies in view");
			deferred_image::substitute_deferred_image(&mut svg, &mut Vec::new(), &layout.placement, &Image::new(PixelGrid::new(2, 2, Color::BLACK)));
			let layer = element_markup(&svg, r#"<g id="layer-blend-layer-"#).unwrap_or_default();
			assert!(layer.contains(r#"href="data:image/png"#) && !layer.contains("<foreignObject"), "{case}: {layer}");
		}
	}

	#[test]
	fn svg_layer_blends_of_images_the_gpu_renders_with_pieces_in_modes_of_their_own_leave_the_fill_to_the_content() {
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// No SVG filter carries out the Motion Blur, so the GPU renders the image, in Linear Burn at no fill with a shadow multiplying beneath it
		let mut item = blended_image(DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::splat(10.)), BlendMode::LinearBurn);
		stamp_effect(
			&mut item,
			Effect::new(&EffectOperation::MotionBlur {
				angle: 0.,
				distance: 4.,
				gamma: false,
			}),
		);
		stamp_effect(&mut item, Effect::new(&drop_shadow(135., 3., 0.)));
		item.set_attribute(ATTR_OPACITY_FILL, 0.);
		let mut images = List::new_from_item(white_image(DAffine2::from_scale(DVec2::splat(20.)), false));
		images.push(item);
		let render = exported(&images);
		let svg = render.svg.to_svg_string();

		// The image blends whole at full strength, which leaves the shadow shown, while the GPU fades the content by the fill
		let items = render.deferred_images.iter().filter(|image| matches!(image.content, DeferredContent::Item(_))).collect::<Vec<_>>();
		let [image] = items[..] else { panic!("one image of the item, not {}", items.len()) };
		let DeferredContent::Item(Graphic::Image(content)) = &image.content else {
			panic!("the raster's image")
		};
		assert!(content.attribute::<f64>(ATTR_OPACITY_FILL).is_some_and(|fill| *fill == 0.));
		assert!(svg.contains(r#"mask="url(#layer-blend-shown-"#) && !render.svg_defs.contains("layer-blend-fill-shown-"), "{svg}");
	}

	#[test]
	fn svg_layer_blends_of_images_the_gpu_renders_of_shapes_no_filter_draws_fade_the_markup_standing_in_once() {
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// A square in Linear Burn at half opacity with a Motion Blur stamped before its height collapsed, leaving no space for a filter to measure in
		let mut square = colored_square(Color::from_gamma_srgb_channels(1., 0.5, 0., 1.), DAffine2::from_scale(DVec2::splat(10.)), BlendMode::LinearBurn);
		stamp_effect(
			&mut square,
			Effect::new(&EffectOperation::MotionBlur {
				angle: 0.,
				distance: 4.,
				gamma: false,
			}),
		);
		square.set_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(5.)) * DAffine2::from_scale(DVec2::new(10., 0.)));
		square.set_attribute(ATTR_OPACITY, 0.5);
		let mut squares = List::new_from_item(colored_square(Color::WHITE, DAffine2::from_scale(DVec2::splat(20.)), BlendMode::Normal));
		squares.push(square);

		for (case, render_params) in [("exported", exported_params()), ("in the viewport", RenderParams::default())] {
			let mut render = SvgRender::new();
			squares.render_svg(&mut render, &render_params);
			let svg = render.svg.to_svg_string();

			// The markup between the markers, shown while the GPU renders the image or if it can't, takes the opacity only from the blend around it
			let [image] = &render.deferred_images[..] else {
				panic!("{case}: one image of the square, not {}", render.deferred_images.len())
			};
			let layer = element_markup(&svg, r#"<g id="layer-blend-layer-"#).unwrap_or_else(|| panic!("{case}: the square blends: {svg}"));
			assert!(
				layer.contains(&deferred_image::image_markers(image.id).0) && layer.contains("<path") && !layer.contains(" filter="),
				"{case}: {layer}"
			);
			assert!(!layer.contains(" opacity=") && svg.matches(r#" opacity="0.5""#).count() == 1, "{case}: {svg}");
		}
	}

	/// The render parameters of an export.
	fn exported_params() -> RenderParams {
		RenderParams {
			for_export: true,
			..Default::default()
		}
	}
}
