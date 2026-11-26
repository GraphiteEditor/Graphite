use crate::backend::{self, EffectsGroup, GlyphPaintMode, GlyphRun, GroupArea, GroupBounds, Paint, PixelSurface, RenderBackend};
use crate::renderer::{transform_is_invertible, vello_gradient_paint};
use crate::to_peniko::{BlendModeExt, ToPenikoColor};
use core_types::color::SRGBA8;
use glam::{DAffine2, DMat2, DVec2, UVec2};
use graphene_hash::CacheHash;
use graphic_types::effect_layers::{EffectLayers, LayerPart, is_pixel_filter};
use graphic_types::effects::{BEVEL_SLOPE_TEXELS_PER_STENCIL, EffectCapture, bevel_span, grow_and_tent, outline_extents};
use graphic_types::generator::GeneratorPattern;
use graphic_types::raster_types::{self, Texture};
use graphic_types::resampling::EffectFrame;
use graphic_types::{Adjustment, BevelTechnique, EffectOperation, Effects, GlowTechnique};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape, Stroke};
use std::borrow::Cow;
use std::collections::HashMap;
use vello_gpu::peniko::{self, BlendMode, BrushRef, Fill};
use vello_gpu::{Image, ImageSource, PaintType, PencilGradient, TextureId, TextureRegion};

/// Tolerance for turning shapes other than paths into paths, matching Vello's own.
const SHAPE_TOLERANCE: f64 = 0.1;

/// The texture size an effects group's area rounds up to a multiple of, so a group moving across renders keeps reusing the same pooled textures.
const EFFECTS_SIZE_CLASS: u32 = 64;

/// The most pixels an effects group's area, or an image for an SVG, renders with, as a multiple of the viewport's, beyond which it renders at a lower resolution to bound its memory.
pub(crate) const MAX_EFFECTS_AREA_PER_VIEWPORT_AREA: f64 = 4.;

/// The smallest viewport area an effects group's pixel budget is measured against, so the tiles and strips a view renders in apart get the budget of a whole view.
const MIN_EFFECTS_BUDGET_VIEWPORT_AREA: f64 = 1920. * 1080.;

/// How many texels an effects group whose whole result is blurred renders with across each of the blur's lengths, which is as fine as its detail gets.
const TEXELS_PER_BLUR_LENGTH: f64 = 4.;

/// The finest texel, in the view's pixels, worth carrying out an effect's reads around each pixel at apart from the content.
const MIN_COARSE_TEXEL: f64 = 2.;

/// The coarsest texel, in the view's pixels, of the distances an outline or a hard chisel bevel is cut from at full resolution, which round its corners by about half a texel.
const MAX_SHARP_COARSE_TEXEL: f64 = 2.;

/// The pixels across and down a generator's tile covers, besides the samples bordering it that let neighboring tiles overlap seamlessly.
const GENERATOR_TILE_PIXELS: u32 = 256;

/// The samples bordering each side of a generator's tile, and how many of them its neighbor's drawing overlaps.
const GENERATOR_TILE_BORDER: u32 = 2;
const GENERATOR_TILE_OVERLAP: u32 = 1;

/// The most tiles one generator draws in a render, past which larger tiles render at a lower resolution, as for a view skewed far along one axis.
const MAX_GENERATOR_TILES_PER_DRAW: f64 = 256.;

/// Builds a Vello GPU scene of a fixed size, recording the images it draws so the renderer can supply their textures at render time.
pub struct VelloSceneBuilder<'a> {
	scene: vello_gpu::Scene,
	/// Places the drawn content in the scene, applied on top of every transform it's drawn with.
	view: Affine,
	/// The images drawn, each sampled as the external texture whose ID is its index.
	images: Vec<SceneImage>,
	image_ids: HashMap<ImageKey, TextureId>,
	/// The largest width or height an image's texture can have, beyond which images are drawn from a downscaled texture.
	max_texture_size: u32,
	pushed: Vec<Pushed>,
	/// Renders effects groups as they're drawn. A scene drawn ahead of its render has none, so it draws effects groups without their effects.
	effects_renderer: Option<&'a mut dyn EffectsRenderer>,
	/// The coverage the next effects group drawn outputs in place of its result, for an SVG map of it.
	effect_capture: Option<EffectCapture>,
	/// How many placed drawings are open, each a backdrop root of its own, like a thumbnail of an atlas.
	placed_depth: u32,
	/// How many pixels past the scene's edges the content reading what lies beneath it reads, which a render of the scene grown by as much holds.
	backdrop_apron: u32,
	/// Each content drawn so far reading what lies beneath it, as its bounds in the scene and how many pixels past them it reads along each axis, for later content reading through it.
	backdrop_readers: Vec<(Rect, DVec2)>,
	/// The widest apron a render of the scene grown for content reading past its edges can have, up to which such content stops the drawing, or 0 to draw everything.
	largest_apron: u32,
	/// Whether the scene still draws, rather than only measuring the apron after content reading past its edges stopped it.
	drawing: bool,
	/// Whether the scene is the content of an effects group (see [`Self::drawing_effects_content`]).
	drawing_effects_content: bool,
	/// Whether the scene is an effects group's coarse content (see [`Self::drawing_coarse_content`]).
	drawing_coarse_content: bool,
	/// Caches the outlines of glyph runs drawn natively. A scene without it can't draw glyph runs.
	glyph_resources: Option<&'a dyn GlyphResources>,
}

/// Lends out the renderer's resources that glyph runs cache their outlines in.
pub trait GlyphResources: Sync {
	/// Calls `draw` with the resources, held exclusively until it returns.
	fn with_resources(&self, draw: &mut dyn FnMut(&mut vello_gpu::Resources));
}

/// Renders the content of a scene's effects groups offscreen and carries out their effects, while the scene is drawn.
pub trait EffectsRenderer: Send {
	/// Whether the GPU can carry out effects, without which effects groups draw their content faded by their fill.
	fn renders_effects(&self) -> bool;

	/// Renders the content `draw` draws, and each of the effects' drawn paints `draw_paint` draws by index, placed by `view` in premultiplied textures of `size`,
	/// returning one for each of the `layers` that `effects` carried out on it draw, with the mode it blends by.
	/// `effect_to_pixels` places the effects' space on the texture's pixels, `fill` fades the content but not the shadows and glows cast from it, and `opacity` fades the layers.
	/// The `frame`, in the texture's pixels, is what effects relative to the content's extent take as their own.
	/// `backdrop` is what lies beneath, for the effects that read it, with the placement of the textures' pixels in it.
	/// With a `capture`, the only texture instead holds that effect's coverage, as black with it in alpha.
	/// With a `coarse_render`, the effects it names read around each pixel from the content rendered again as it describes.
	#[expect(clippy::too_many_arguments)]
	fn render_effects(
		&mut self,
		size: UVec2,
		view: Affine,
		effects: &Effects,
		layers: &EffectLayers,
		fill: f32,
		opacity: f32,
		effect_to_pixels: DAffine2,
		frame: Option<EffectFrame>,
		backdrop: Option<(&wgpu::Texture, Affine)>,
		capture: Option<EffectCapture>,
		coarse_render: Option<&CoarseRender>,
		draw_paint: &mut dyn FnMut(usize, &mut VelloSceneBuilder),
		draw: &mut dyn FnMut(&mut VelloSceneBuilder),
	) -> Vec<(wgpu::Texture, core_types::blending::BlendMode)>;

	/// Renders a `scene` drawn so far, with the `images` it draws, into a premultiplied texture of its size, as the backdrop of what's drawn next.
	/// `None` if it fails to render.
	fn render_backdrop(&mut self, _scene: &vello_gpu::Scene, _images: &[SceneImage], _max_texture_size: u32) -> Option<wgpu::Texture> {
		None
	}
}

/// How an effects group renders its content again, coarser and wider, for the effects reading around each pixel at a coarser resolution than the rest.
pub struct CoarseRender {
	/// The effects reading there, by their places among the effects.
	pub indices: Vec<usize>,
	/// The size of the texture the content is rendered into for them, placed there by the `view`.
	pub size: UVec2,
	pub view: Affine,
	/// Places the effects' space on that texture's pixels.
	pub effect_to_pixels: DAffine2,
	/// The scale (xy) and offset (zw) carrying the pixel positions of the other effects' textures to UV coordinates in that one.
	pub pixels_to_uv: [f32; 4],
}

/// What a fill or stroke paints with.
#[derive(Clone, Copy, Debug)]
pub enum SceneBrush<'b> {
	/// A solid color, gradient, or image.
	Peniko(BrushRef<'b>),
	/// A gradient whose contours are Apollonian circles, which only Vello GPU's fork draws.
	Apollonian(&'b PencilGradient),
}

impl<'b> From<BrushRef<'b>> for SceneBrush<'b> {
	fn from(brush: BrushRef<'b>) -> Self {
		Self::Peniko(brush)
	}
}

impl<'b> From<&'b peniko::Brush> for SceneBrush<'b> {
	fn from(brush: &'b peniko::Brush) -> Self {
		Self::Peniko(brush.into())
	}
}

impl<'b> From<&'b peniko::Gradient> for SceneBrush<'b> {
	fn from(gradient: &'b peniko::Gradient) -> Self {
		Self::Peniko(gradient.into())
	}
}

impl From<peniko::Color> for SceneBrush<'_> {
	fn from(color: peniko::Color) -> Self {
		Self::Peniko(color.into())
	}
}

impl From<&peniko::Color> for SceneBrush<'_> {
	fn from(color: &peniko::Color) -> Self {
		Self::Peniko((*color).into())
	}
}

impl<'b> From<&'b PencilGradient> for SceneBrush<'b> {
	fn from(gradient: &'b PencilGradient) -> Self {
		Self::Apollonian(gradient)
	}
}

/// The pixels behind an image the scene draws.
#[derive(Clone, Debug)]
pub enum SceneImage {
	/// Straight-alpha RGBA8 pixels in CPU memory, identified by their blob's ID so the renderer uploads them once.
	Pixels(peniko::ImageData),
	/// An image's straight-alpha linear pixels, identified by their buffer's ID so the renderer uploads them once.
	/// The adjustments, if any, are carried out on its pixels before they are sampled.
	Raster { raster: raster_types::Image, adjustments: Vec<Adjustment> },
	/// Straight-alpha pixels in a GPU texture.
	Texture(Texture),
	/// Premultiplied pixels of an effects group's result, rendered for this scene.
	Rendered(wgpu::Texture),
	/// One tile of a generator's pattern, rendered the first time it's drawn.
	GeneratorTile { pattern: GeneratorPattern, tile: GeneratorTile },
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum ImageKey {
	Blob(u64),
	Raster(u64),
	Texture(Texture),
	Rendered(wgpu::Texture),
	GeneratorTile(GeneratorTile),
}

/// One tile of a generator's pattern, from a grid in the pattern's space whose tiles span a power of two of units.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct GeneratorTile {
	/// Identifies the pattern by the hash of its settings.
	pub pattern: u64,
	/// The tiles span `2^-level` units, so a tile is about the same number of pixels in view at any zoom.
	pub level: i32,
	pub column: i64,
	pub row: i64,
}

impl GeneratorTile {
	/// The samples across and down the tile and its border.
	pub const SAMPLES: u32 = GENERATOR_TILE_PIXELS + 2 * GENERATOR_TILE_BORDER;

	/// The corner of the tile's samples, including its border, in the pattern's space, and the span of one sample.
	pub fn corner_and_texel(&self) -> (DVec2, f64) {
		let span = 2_f64.powi(-self.level);
		let texel = span / GENERATOR_TILE_PIXELS as f64;
		(DVec2::new(self.column as f64, self.row as f64) * span - GENERATOR_TILE_BORDER as f64 * texel, texel)
	}
}

#[derive(Debug)]
enum Pushed {
	Layer,
	/// With the path it clips to, given in the scene's space, so it can be pushed again in a scene continuing this one.
	Clip {
		path: BezPath,
		transform: Affine,
		fill_rule: Fill,
	},
}

impl std::fmt::Debug for VelloSceneBuilder<'_> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("VelloSceneBuilder")
			.field("scene", &self.scene)
			.field("view", &self.view)
			.field("images", &self.images)
			.finish_non_exhaustive()
	}
}

impl<'a> VelloSceneBuilder<'a> {
	pub fn new(width: u16, height: u16, view: Affine, max_texture_size: u32) -> Self {
		Self::from_vello(vello_gpu::Scene::new(width, height), view, max_texture_size)
	}

	/// Wraps a Vello GPU scene, resetting it so its allocations can be reused.
	pub fn from_vello(mut scene: vello_gpu::Scene, view: Affine, max_texture_size: u32) -> Self {
		scene.reset();
		Self {
			scene,
			view,
			images: Vec::new(),
			image_ids: HashMap::new(),
			max_texture_size,
			pushed: Vec::new(),
			effects_renderer: None,
			effect_capture: None,
			placed_depth: 0,
			backdrop_apron: 0,
			backdrop_readers: Vec::new(),
			largest_apron: 0,
			drawing: true,
			drawing_effects_content: false,
			drawing_coarse_content: false,
			glyph_resources: None,
		}
	}

	/// Renders the effects groups drawn into the scene through `renderer`.
	pub fn with_effects_renderer(mut self, renderer: &'a mut dyn EffectsRenderer) -> Self {
		self.effects_renderer = Some(renderer);
		self
	}

	/// Stops drawing at the first content reading what lies beneath it past the scene's edges by at most `largest_apron` pixels, which a render grown by as much draws instead.
	/// The scene then only measures how far past its edges the rest reads, for that render's apron.
	pub fn stopping_for_an_apron_up_to(mut self, largest_apron: u32) -> Self {
		self.largest_apron = largest_apron;
		self
	}

	/// Marks the scene as the content of an effects group, which its effects may sharpen, so the blurred results drawn in it keep their full resolution.
	pub fn drawing_effects_content(mut self, drawing_effects_content: bool) -> Self {
		self.drawing_effects_content = drawing_effects_content;
		self
	}

	/// Marks the scene as the coarse content an effects group's layer styles read around each pixel, so the effects groups drawn in it render once, at its resolution, rather than coarser again.
	pub fn drawing_coarse_content(mut self, drawing_coarse_content: bool) -> Self {
		self.drawing_coarse_content = drawing_coarse_content;
		self
	}

	/// Whether the scene drew all its content, rather than stopping at content reading past its edges.
	pub fn drew_everything(&self) -> bool {
		self.drawing
	}

	/// Draws glyph runs natively, caching their outlines in `resources`.
	pub fn with_glyph_resources(mut self, resources: &'a dyn GlyphResources) -> Self {
		self.glyph_resources = Some(resources);
		self
	}

	/// Whether [`Self::draw_glyphs`] can draw, which needs glyph resources.
	pub fn can_draw_glyphs(&self) -> bool {
		self.glyph_resources.is_some()
	}

	/// Has the next effects group drawn output the coverage `capture` names in place of its result, leaving the groups drawn within it as they are.
	pub fn capture_next_effects(&mut self, capture: EffectCapture) {
		self.effect_capture = Some(capture);
	}

	/// The coverage the next effects group drawn was to output, which it then won't.
	pub fn take_effect_capture(&mut self) -> Option<EffectCapture> {
		self.effect_capture.take()
	}

	pub fn width(&self) -> u16 {
		self.scene.width()
	}

	pub fn height(&self) -> u16 {
		self.scene.height()
	}

	pub fn max_texture_size(&self) -> u32 {
		self.max_texture_size
	}

	/// How many pixels past the scene's edges the content drawn so far that reads what lies beneath it reads, which the scene doesn't hold.
	pub fn backdrop_apron(&self) -> u32 {
		self.backdrop_apron
	}

	/// The finished Vello GPU scene and the images its external textures stand for, closing whatever layers and clips were left open.
	pub fn finish(mut self) -> (vello_gpu::Scene, Vec<SceneImage>) {
		if !self.pushed.is_empty() {
			log::error!("A scene leaves {} layers or clips unended", self.pushed.len());
		}
		while !self.pushed.is_empty() {
			self.pop_layer();
		}

		(self.scene, self.images)
	}

	/// The content's placement in the scene, applied on top of every transform it's drawn with.
	pub fn view(&self) -> Affine {
		self.view
	}

	/// Draws what `draw` draws placed by `placement` within the view, as content with its own document space for its effects' lengths, like each thumbnail of an atlas.
	/// It's a backdrop root of its own with nothing beneath it to read, as a run of effects drawn into another run's content is.
	pub fn draw_placed(&mut self, placement: Affine, draw: impl FnOnce(&mut Self)) {
		let outer_view = self.view;
		self.view = outer_view * placement;
		self.placed_depth += 1;
		draw(self);
		self.placed_depth -= 1;
		self.view = outer_view;
	}

	/// The tolerance Vello GPU expands a stroke drawn with `transform` at, so a stroke outline expanded at it fills identically.
	pub fn stroke_tolerance(&self, transform: Affine) -> f64 {
		backend::stroke_tolerance(to_daffine(self.view * transform))
	}

	/// Fills a shape given in the space of `transform`, with the brush placed by `transform * brush_transform`.
	pub fn fill<'b>(&mut self, fill_rule: Fill, transform: Affine, brush: impl Into<SceneBrush<'b>>, brush_transform: Option<Affine>, shape: &impl Shape) {
		self.fill_path(fill_rule, transform, brush, brush_transform, &shape.to_path(SHAPE_TOLERANCE));
	}

	/// Like [`Self::fill`] for a path, which it draws without copying.
	pub fn fill_path<'b>(&mut self, fill_rule: Fill, transform: Affine, brush: impl Into<SceneBrush<'b>>, brush_transform: Option<Affine>, path: &BezPath) {
		if !self.drawing {
			return;
		}
		let Some(paint_to_brush) = self.set_paint(brush.into()) else { return };
		self.scene.set_transform(self.view * transform);
		self.scene.set_fill_rule(fill_rule);
		self.scene.set_paint_transform(brush_transform.unwrap_or(Affine::IDENTITY) * paint_to_brush);
		self.scene.fill_path(&finite_path(path));
	}

	/// Strokes a shape given in the space of `transform`, with the brush placed by `transform * brush_transform`.
	pub fn stroke<'b>(&mut self, stroke: &Stroke, transform: Affine, brush: impl Into<SceneBrush<'b>>, brush_transform: Option<Affine>, shape: &impl Shape) {
		if !self.drawing {
			return;
		}
		let Some(paint_to_brush) = self.set_paint(brush.into()) else { return };
		self.scene.set_transform(self.view * transform);
		self.scene.set_stroke(stroke.clone());
		self.scene.set_paint_transform(brush_transform.unwrap_or(Affine::IDENTITY) * paint_to_brush);
		self.scene.stroke_path(&finite_path(&shape.to_path(SHAPE_TOLERANCE)));
	}

	/// Draws a run of glyphs positioned in the space of `transform`, with the brush placed by `transform * brush_transform`.
	/// Draws nothing without glyph resources, which [`Self::can_draw_glyphs`] tells.
	fn draw_glyphs<'b>(&mut self, run: &GlyphRun, mode: GlyphPaintMode, transform: Affine, brush: impl Into<SceneBrush<'b>>, brush_transform: Option<Affine>) {
		if !self.drawing {
			return;
		}
		let Some(glyph_resources) = self.glyph_resources else {
			log::error!("A scene without glyph resources was asked to draw glyphs");
			return;
		};
		let Some(paint_to_brush) = self.set_paint(brush.into()) else { return };

		self.scene.set_transform(self.view * transform);
		self.scene.set_fill_rule(Fill::NonZero);
		self.scene.set_paint_transform(brush_transform.unwrap_or(Affine::IDENTITY) * paint_to_brush);
		if let GlyphPaintMode::Stroke(stroke) = mode {
			self.scene.set_stroke(stroke.clone());
		}

		let scene = &mut self.scene;
		glyph_resources.with_resources(&mut |resources| {
			// Unhinted, so outlines keep their shapes at every zoom like the rest of the artwork
			let glyph_run = (scene.glyph_run(resources, run.font))
				.font_size(run.font_size)
				.normalized_coords(run.normalized_coords)
				.glyph_transform(to_affine(run.glyph_transform))
				.hint(false);

			let drawn = match mode {
				GlyphPaintMode::Fill => glyph_run.fill_glyphs(run.glyphs.iter().copied()),
				GlyphPaintMode::Stroke(_) => glyph_run.stroke_glyphs(run.glyphs.iter().copied()),
			};
			if let Err(error) = drawn {
				log::warn!("Some glyphs failed to draw: {error:?}");
			}
		});
	}

	/// Fills the whole scene, which is how content without bounds (like a color or gradient layer) paints, with the brush placed by `brush_transform` in the space of the drawn content.
	pub fn fill_viewport<'b>(&mut self, brush: impl Into<SceneBrush<'b>>, brush_transform: Option<Affine>) {
		if !self.drawing {
			return;
		}
		let Some(paint_to_brush) = self.set_paint(brush.into()) else { return };
		self.scene.set_transform(Affine::IDENTITY);
		self.scene.set_paint_transform(self.view * brush_transform.unwrap_or(Affine::IDENTITY) * paint_to_brush);
		self.scene.fill_rect(&Rect::new(0., 0., self.width() as f64, self.height() as f64));
	}

	/// Begins an isolated layer clipped to `clip`, given in the space of `transform`. Must be balanced by [`Self::pop_layer`].
	pub fn push_layer(&mut self, fill_rule: Fill, blend_mode: impl Into<BlendMode>, alpha: f32, transform: Affine, clip: &impl Shape) {
		if self.drawing {
			self.scene.set_transform(self.view * transform);
			self.scene.set_fill_rule(fill_rule);
			self.scene
				.push_layer(Some(&finite_path(&clip.to_path(SHAPE_TOLERANCE))), Some(blend_mode.into()), Some(alpha), None, None);
		}
		self.pushed.push(Pushed::Layer);
	}

	/// Begins an isolated layer covering the whole scene, for content without bounds. Must be balanced by [`Self::pop_layer`].
	pub fn push_viewport_layer(&mut self, blend_mode: impl Into<BlendMode>, alpha: f32) {
		if self.drawing {
			self.scene.push_layer(None, Some(blend_mode.into()), Some(alpha), None, None);
		}
		self.pushed.push(Pushed::Layer);
	}

	/// Clips the content that follows to `clip`, given in the space of `transform`, without isolating it. Must be balanced by [`Self::pop_layer`].
	pub fn push_clip_layer(&mut self, fill_rule: Fill, transform: Affine, clip: &impl Shape) {
		// The path is kept to begin the clip again after a render of the scene so far, copied only if it had to be made finite
		let path = clip.to_path(SHAPE_TOLERANCE);
		let finite = match finite_path(&path) {
			Cow::Owned(finite) => Some(finite),
			Cow::Borrowed(_) => None,
		};
		let (path, transform) = (finite.unwrap_or(path), self.view * transform);
		if self.drawing {
			self.scene.set_transform(transform);
			self.scene.set_fill_rule(fill_rule);
			self.scene.push_clip_path(&path);
		}
		self.pushed.push(Pushed::Clip { path, transform, fill_rule });
	}

	/// Ends the most recent layer or clip.
	pub fn pop_layer(&mut self) {
		match self.pushed.pop() {
			Some(Pushed::Layer) if self.drawing => self.scene.pop_layer(),
			Some(Pushed::Clip { .. }) if self.drawing => self.scene.pop_clip(),
			Some(_) => {}
			None => log::error!("A scene ends a layer or clip it never began"),
		}
	}

	/// What's drawn so far, which lies beneath what's drawn next, in a premultiplied texture the size of the scene.
	/// The scene is rendered so far and continues from an image of that render. `None` where content has nothing beneath it to read, or once the scene stopped drawing.
	pub fn backdrop(&mut self) -> Option<wgpu::Texture> {
		if !self.drawing || !self.backdrop_readable() {
			return None;
		}
		let renderer = self.effects_renderer.as_deref_mut()?;

		// The clips end for the render, then begin again in the scene continuing it
		self.pushed.iter().for_each(|_| self.scene.pop_clip());
		let rendered = renderer.render_backdrop(&self.scene, &self.images, self.max_texture_size);
		if rendered.is_some() {
			self.scene.reset();
			self.images.clear();
			self.image_ids.clear();
		}
		let backdrop = rendered.inspect(|backdrop| {
			self.images.push(SceneImage::Rendered(backdrop.clone()));
			let area = Rect::new(0., 0., backdrop.width() as f64, backdrop.height() as f64);
			self.scene.set_transform(Affine::IDENTITY);
			self.scene.set_paint(PaintType::Image(Image {
				image: ImageSource::external_texture(TextureId(0), TextureRegion::Full, true),
				sampler: peniko::ImageSampler::new(),
			}));
			self.scene.set_paint_transform(Affine::IDENTITY);
			self.scene.fill_rect(&area);
		});
		for pushed in &self.pushed {
			if let Pushed::Clip { path, transform, fill_rule } = pushed {
				self.scene.set_transform(*transform);
				self.scene.set_fill_rule(*fill_rule);
				self.scene.push_clip_path(path);
			}
		}

		backdrop
	}

	/// Whether content drawn now has what lies beneath it to read, which it hasn't within an isolated layer, where what lies beneath is only the part inside the layer,
	/// within a placed drawing, where the content lies over nothing of its own, or without a renderer.
	fn backdrop_readable(&self) -> bool {
		self.placed_depth == 0 && !self.pushed.iter().any(|pushed| matches!(pushed, Pushed::Layer)) && self.effects_renderer.is_some()
	}

	/// Draws an image's rectangle of pixels, from the origin to its width and height, placed by `transform`.
	pub fn draw_image(&mut self, image: &peniko::ImageBrush, transform: Affine) {
		if !self.drawing {
			return;
		}
		let Some((source, texture_to_image, texture_size)) = self.image_source(SceneImage::Pixels(image.image.clone())) else {
			return;
		};
		self.draw_image_source(source, image.sampler, transform * texture_to_image, texture_size);
	}

	/// Draws an image's rectangle of pixels with `adjustments` carried out on them, from the origin to its width and height, placed by `transform`.
	pub fn draw_raster(&mut self, raster: raster_types::Image, adjustments: Vec<Adjustment>, sampler: peniko::ImageSampler, transform: Affine) {
		if !self.drawing {
			return;
		}
		let Some((source, texture_to_image, texture_size)) = self.image_source(SceneImage::Raster { raster, adjustments }) else {
			return;
		};
		self.draw_image_source(source, sampler, transform * texture_to_image, texture_size);
	}

	/// Draws a GPU texture's rectangle of pixels, from the origin to its width and height, placed by `transform`.
	pub fn draw_texture(&mut self, texture: Texture, sampler: peniko::ImageSampler, transform: Affine) {
		if !self.drawing {
			return;
		}
		let Some((source, texture_to_image, texture_size)) = self.image_source(SceneImage::Texture(texture)) else {
			return;
		};
		self.draw_image_source(source, sampler, transform * texture_to_image, texture_size);
	}

	/// Draws a generator's pattern, whose own space `transform` places, across the part of the scene it covers as tiles the renderer makes the first time each is seen.
	/// The tiles span a power of two of the pattern's units, so a pan reuses them, as does a zoom until the scale nears the next power.
	pub fn draw_generator(&mut self, pattern: &GeneratorPattern, transform: Affine) {
		let local_to_device = self.view * transform;
		let [a, b, c, d, _, _] = local_to_device.as_coeffs();
		let determinant = a * d - b * c;
		if !self.drawing || !determinant.is_normal() {
			return;
		}

		// The part of the pattern's space in view
		let viewport = Rect::new(0., 0., self.width() as f64, self.height() as f64);
		let visible = local_to_device.inverse().transform_rect_bbox(viewport);
		if visible.width() <= 0. || visible.height() <= 0. {
			return;
		}

		// The tile size nearest to a tile's pixels in view, grown if the view would otherwise need too many
		let pixels_per_unit = determinant.abs().sqrt();
		let tile_span = |level: i32| 2_f64.powi(-level);
		let tile_range = |start: f64, end: f64, span: f64| (start / span).floor() as i64..(end / span).ceil() as i64;
		// Counted in floats, since a lopsided transform can span more tiles than an integer holds
		let tiles_along = |start: f64, end: f64, span: f64| ((end / span).ceil() - (start / span).floor()).max(0.);
		let tile_count = |level: i32| {
			let span = tile_span(level);
			tiles_along(visible.x0, visible.x1, span) * tiles_along(visible.y0, visible.y1, span)
		};
		let mut level = (pixels_per_unit / GENERATOR_TILE_PIXELS as f64).log2().round() as i32;
		while tile_count(level) > MAX_GENERATOR_TILES_PER_DRAW {
			level -= 1;
		}
		let span = tile_span(level);

		let mut hasher = std::hash::DefaultHasher::new();
		pattern.cache_hash(&mut hasher);
		let pattern_hash = std::hash::Hasher::finish(&hasher);

		let (border, overlap) = (GENERATOR_TILE_BORDER as f64, GENERATOR_TILE_OVERLAP as f64);
		for row in tile_range(visible.y0, visible.y1, span) {
			for column in tile_range(visible.x0, visible.x1, span) {
				let tile = GeneratorTile {
					pattern: pattern_hash,
					level,
					column,
					row,
				};
				let id = *self.image_ids.entry(ImageKey::GeneratorTile(tile)).or_insert_with(|| {
					self.images.push(SceneImage::GeneratorTile { pattern: pattern.clone(), tile });
					TextureId(self.images.len() as u64 - 1)
				});

				// Drawn across the tile and part of its border, overlapping its neighbors' identical samples so no seam shows between them
				let (corner, texel) = tile.corner_and_texel();
				self.scene.set_transform(local_to_device * Affine::translate((corner.x, corner.y)) * Affine::scale(texel));
				self.scene.set_paint(PaintType::Image(Image {
					image: ImageSource::external_texture(id, TextureRegion::Full, true),
					sampler: peniko::ImageSampler::new(),
				}));
				self.scene.set_paint_transform(Affine::IDENTITY);
				let (start, end) = (border - overlap, border + GENERATOR_TILE_PIXELS as f64 + overlap);
				self.scene.fill_rect(&Rect::new(start, start, end, end));
			}
		}
	}

	/// Draws the content `draw` draws with `effects` carried out on it in their `effect_space` (placed in the space of the drawn content), within `bounds` in that space (or everywhere for `None`),
	/// drawing again for each part of a split render. `draw_paint` draws each of the effects' drawn paints by its index among them, and `fill` fades the content but not the shadows and glows cast from it.
	/// The content blends by `blend_mode` and the effects by their own modes, each faded by `opacity`, onto what lies beneath, or with every effect flattened into the content's image if not `layered`.
	/// The `frame` places the unit square on the content's bounds in its own space, carried through its transform into the space of the drawn content, for effects relative to the content's extent.
	/// It comes with how far the content already paints past it in document units (its overhang), as a group's nested effects do, which those effects carry along.
	#[expect(clippy::too_many_arguments)]
	pub fn draw_effects(
		&mut self,
		effects: &Effects,
		fill: f32,
		opacity: f32,
		blend_mode: core_types::blending::BlendMode,
		layered: bool,
		bounds: Option<Rect>,
		effect_space: DAffine2,
		frame: Option<(DAffine2, f64)>,
		draw_paint: &mut dyn FnMut(usize, &mut VelloSceneBuilder),
		draw: &mut dyn FnMut(&mut VelloSceneBuilder),
	) {
		let capture = self.effect_capture.take();
		let effect_to_device = DAffine2::from_cols_array(&self.view.as_coeffs()) * effect_space;

		// The effect space is tested alone too, since a tilted view can leave a rounding residue in the product where its own determinant is 0
		let collapsed = !effect_to_device.matrix2.determinant().is_normal() || !effect_space.matrix2.determinant().is_normal();
		if !self.effects_renderer.as_ref().is_some_and(|renderer| renderer.renders_effects()) || collapsed {
			self.push_viewport_layer(peniko::BlendMode::new(blend_mode.to_peniko(), peniko::Compose::SrcOver), opacity * fill);
			draw(self);
			self.pop_layer();
			return;
		}
		let layers = EffectLayers::plan(effects, blend_mode, fill, layered);

		// The texture follows the viewport's axes if the effect space only turns and evenly scales, or else its own axes, scaled evenly to keep every direction's detail.
		// A box blur (of the content or what lies beneath it) or a minimum or maximum, whose square neighborhoods aren't round, turns with its space only along that space's axes.
		let has_square_kernel = effects.operations().any(|operation| {
			let square = matches!(
				operation,
				EffectOperation::Blur { box_blur: true, .. } | EffectOperation::BackgroundBlur { box_blur: true, .. } | EffectOperation::MinimumMaximum { .. }
			);
			square && !operation.changes_nothing()
		});
		let follows_viewport = is_similarity(effect_to_device.matrix2) && (!has_square_kernel || is_axis_aligned(effect_to_device.matrix2));
		// Effects that don't commute with resampling, like a median, work on the content's own grid of a texel to each unit of the effect space, then resample to the view
		let content_grid_resolution = effects.content_grid_resolution();
		let (frame_to_device, lengths_to_frame) = match (content_grid_resolution, follows_viewport) {
			(Some(_), _) => (effect_to_device, DMat2::IDENTITY),
			(None, true) => (DAffine2::IDENTITY, effect_to_device.matrix2),
			(None, false) => {
				let density = largest_stretch(effect_to_device.matrix2);
				(effect_to_device * DAffine2::from_scale(DVec2::splat(1. / density)), DMat2::from_diagonal(DVec2::splat(density)))
			}
		};
		let device_to_frame = frame_to_device.inverse();
		let document_to_frame = Affine::new(device_to_frame.to_cols_array()) * self.view;

		// Effects relative to the content's extent paint farther from larger content, measured in their effect space, and others read past what they paint, like a kernel or a mask's feather
		let (effect_frame, overhang) = (frame.map(|(frame, _)| frame), frame.map_or(0., |(_, overhang)| overhang));
		let read_beyond_painted = effects.required_reach() - effects.reach();
		let reach = match bounds {
			Some(bounds) => effects.run_reach_around(effect_space, [DVec2::new(bounds.x0, bounds.y0), DVec2::new(bounds.x1, bounds.y1)], overhang) + read_beyond_painted,
			None => effects.required_reach(),
		};
		let length_scale = lengths_to_frame.determinant().abs().sqrt();
		let (reach, working_reach) = (reach * length_scale, (reach + effects.working_reach() - effects.required_reach()) * length_scale);

		// Effects relative to the content's extent take its frame, measured in their effect space
		let effect_to_frame = device_to_frame * effect_to_device;
		let effect_frame = effect_frame.and_then(|frame| EffectFrame::new(effect_space.inverse() * frame, effect_to_frame));

		// A Kuwahara, which runs alone, takes the frame as where the content ends, which it isn't without bounds or painted past by earlier effects
		let ends_at_frame = bounds.is_some() && overhang <= 0.;
		let runs_kuwahara = effects
			.operations()
			.any(|operation| matches!(operation, EffectOperation::Kuwahara { .. }) && !operation.changes_nothing());
		let effect_frame = effect_frame.filter(|_| ends_at_frame || !runs_kuwahara);

		// The content and what its effects read past it, reaching into the viewport and rounded out to whole pixels of the frame, and its effect frame where effects paint anywhere in it.
		// Past the view, what they read without painting or reading around each pixel (like a mask's feather) is kept as far as it fits without lowering the resolution.
		let viewport = Rect::new(0., 0., self.width() as f64, self.height() as f64);
		let viewport_in_frame = Affine::new(device_to_frame.to_cols_array()).transform_rect_bbox(viewport);
		let mut content_bounds = bounds.map_or(viewport_in_frame, |bounds| document_to_frame.transform_rect_bbox(bounds));
		if let Some(frame) = effect_frame.filter(|_| bounds.is_some() && effects.paint_across_frame()) {
			let [min, max] = frame.pixel_bounds();
			content_bounds = content_bounds.union(Rect::new(min.x, min.y, max.x, max.y));
		}
		let max_size = self.max_texture_size.min(u16::MAX as u32);
		let max_area = MAX_EFFECTS_AREA_PER_VIEWPORT_AREA * viewport.area().max(MIN_EFFECTS_BUDGET_VIEWPORT_AREA);
		let painted_region = content_bounds.inflate(working_reach, working_reach).intersect(viewport_in_frame.inflate(reach, reach));
		let read_past_view = reach + growth_that_fits(painted_region, max_area, max_size as f64).min(working_reach - reach).max(0.);
		let mut region = content_bounds
			.inflate(working_reach, working_reach)
			.intersect(viewport_in_frame.inflate(read_past_view, read_past_view))
			.expand();

		// Some read beyond the region, like a radial blur along its arcs, and content without bounds lies wherever they read
		let visible = content_bounds.inflate(reach, reach).intersect(viewport_in_frame);
		let corners = |rect: Rect| [DVec2::new(rect.x0, rect.y0), DVec2::new(rect.x1, rect.y1)];
		let source_region = effects.source_region(corners(visible), effect_frame.as_ref(), effect_to_frame);
		let reads_beyond_region = source_region.is_some();
		if let Some([min, max]) = source_region {
			if !(visible.width() > 0. && visible.height() > 0.) {
				return;
			}
			let source = Rect::new(min.x, min.y, max.x, max.y);
			region = match bounds {
				Some(_) => source.intersect(content_bounds.inflate(working_reach, working_reach)),
				None => source,
			}
			.expand();
		}

		if !(region.width() > 0. && region.height() > 0.) {
			return;
		}

		// A region too large for one texture, or for its memory, renders at a lower resolution, which the blurs and shadows that make it so large hide.
		// Its size rounds up to a size class so a group that moves between renders keeps reusing the same textures.
		let resolution = (max_size as f64 / region.width().max(region.height())).min((max_area / region.area()).sqrt());
		let resolution = resolution.min(content_grid_resolution.unwrap_or(1.)).min(1.);
		let fitting_resolution = resolution;

		// Zoomed in, a result blurred all over needs only a few texels across each of the blur's lengths, but none coarser than at 100%, where coarser texels would average its content's detail before the blur makes it linear
		let reads_backdrop_to_blend = layers.reads_backdrop() || layers.content_reads_backdrop(fill);
		let blur_length = blurred_all_over(effects, &layers).filter(|_| capture.is_none() && content_grid_resolution.is_none() && !reads_backdrop_to_blend && !self.drawing_effects_content);
		let blur_resolution = blur_length
			.map(|length| (TEXELS_PER_BLUR_LENGTH / length).max(1.) / length_scale)
			.filter(|&blur_resolution| blur_resolution < 1.);
		let resolution = resolution.min(blur_resolution.unwrap_or(1.));

		// A coarsened content grid, or a blurred result's coarse texels, stay on one lattice anchored to the document, so they don't slide as the view pans or shift between the tiles it renders in
		let lattice_origin = match content_grid_resolution {
			Some(_) => Some(DVec2::ZERO),
			None => blur_resolution.map(|_| DVec2::new(document_to_frame.translation().x, document_to_frame.translation().y)),
		};
		let snapped = |region: Rect, origin: DVec2, resolution: f64| {
			let snap = |coordinate: f64, origin: f64| origin + ((coordinate - origin) * resolution).floor() / resolution;
			Rect::new(snap(region.x0, origin.x), snap(region.y0, origin.y), region.x1, region.y1)
		};
		if let Some(lattice_origin) = lattice_origin.filter(|_| resolution < 1.) {
			region = snapped(region, lattice_origin, resolution);
		}
		let size_along = |length: f64, resolution: f64| ((length * resolution).ceil() as u32).next_multiple_of(EFFECTS_SIZE_CLASS).min(max_size);

		// Effects whose reads around each pixel hold no detail finer than a few pixels, like soft shadows and the distances strokes are cut from, read a coarse render over the wide region they reach.
		// The rest renders at full resolution over just what's in view and as far past it as they read, sampling them.
		let coarse_reads = coarse_reads(effects, length_scale, fitting_resolution).filter(|_| {
			capture.is_none() && content_grid_resolution.is_none() && blur_resolution.is_none() && !reads_backdrop_to_blend && bounds.is_some() && !reads_beyond_region && !self.drawing_coarse_content
		});
		let coarse_render = coarse_reads.and_then(|CoarseReads { indices, texel, fine_reach }| {
			let in_view = content_bounds.inflate(working_reach, working_reach).intersect(viewport_in_frame);
			if !(in_view.width() > 0. && in_view.height() > 0.) {
				return None;
			}
			let fine_region = in_view.inflate(fine_reach + 1., fine_reach + 1.).intersect(region).expand();
			let fine_resolution = (max_size as f64 / fine_region.width().max(fine_region.height())).min((max_area / fine_region.area()).sqrt()).min(1.);

			// The coarse texels stay on a lattice anchored to the document, like a blurred result's
			let coarse_resolution = (1. / texel).min(resolution);
			let document_origin = DVec2::new(document_to_frame.translation().x, document_to_frame.translation().y);
			let coarse_region = snapped(region, document_origin, coarse_resolution);
			Some((indices, coarse_region, coarse_resolution, fine_region, fine_resolution))
		});
		let (region, resolution) = match &coarse_render {
			Some((_, _, _, fine_region, fine_resolution)) => (*fine_region, *fine_resolution),
			None => (region, resolution),
		};
		if !(region.width() > 0. && region.height() > 0.) {
			return;
		}

		let size = UVec2::new(size_along(region.width(), resolution), size_along(region.height(), resolution));
		let origin = region.origin().to_vec2();

		// What lies beneath, for the effects that read it, where each of the effects texture's pixels lands in it.
		// Content without bounds reads nothing, as in SVG, and content reading past the scene's edges asks for the scene to be rendered grown by as much.
		let reads_backdrop = (layers.reads_backdrop() || layers.content_reads_backdrop(fill)) && capture.is_none() && bounds.is_some() && self.backdrop_readable();
		if reads_backdrop && layers.reads_around_backdrop() {
			// A box reaches as far along each axis of the view as its square turned into it does, and a Gaussian as far every way as its widest stretch
			let readers = (effects.operations()).filter(|operation| matches!(operation, graphic_types::EffectOperation::BackgroundBlur { .. }) && !operation.changes_nothing());
			let linear = effect_to_device.matrix2;
			let backdrop_reach: DVec2 = readers
				.map(|operation| match operation {
					graphic_types::EffectOperation::BackgroundBlur { box_blur: true, .. } => operation.reach() * (linear.abs() * DVec2::ONE),
					_ => DVec2::splat(operation.reach() * largest_stretch(linear)),
				})
				.sum();

			// The content in view reads what lies beneath only within its backdrop readers' reach, however far past the view the region extends
			let region_in_device = Affine::new(frame_to_device.to_cols_array()).transform_rect_bbox(region);
			let mut read_region = region_in_device.intersect(viewport.inflate(backdrop_reach.x, backdrop_reach.y));

			// Content farther from the view than its backdrop reach needs no apron of its own, though later content reading through it may
			if read_region.width() > 0. && read_region.height() > 0. {
				// Where it reads earlier content reading what lies beneath, it reads what that content read too, from the latest back. O(readers drawn so far).
				for &(earlier_bounds, earlier_reach) in self.backdrop_readers.iter().rev() {
					let overlap = earlier_bounds.intersect(read_region);
					if overlap.width() > 0. && overlap.height() > 0. {
						read_region = read_region.union(overlap.inflate(earlier_reach.x, earlier_reach.y));
					}
				}

				let past_edges = (-read_region.x0).max(-read_region.y0).max(read_region.x1 - viewport.x1).max(read_region.y1 - viewport.y1);
				self.backdrop_apron = self.backdrop_apron.max(past_edges.max(0.).ceil() as u32);
			}
			self.backdrop_readers.extend(bounds.map(|bounds| (self.view.transform_rect_bbox(bounds), backdrop_reach)));
		}

		// Content reading past the edges by no more than a grown render holds stops the drawing, leaving all of it to that render
		if (1..=self.largest_apron).contains(&self.backdrop_apron) {
			self.drawing = false;
		}
		if !self.drawing {
			return;
		}
		let backdrop = reads_backdrop.then(|| self.backdrop()).flatten();

		let texture_to_device = Affine::new(frame_to_device.to_cols_array()) * Affine::translate(origin) * Affine::scale(1. / resolution);

		let frame_to_pixels = Affine::scale(resolution) * Affine::translate(-origin);
		let content_view = frame_to_pixels * document_to_frame;
		let effect_to_pixels = DAffine2::from_cols_array(&content_view.as_coeffs()) * effect_space;
		let effect_frame = effect_frame.map(|frame| frame.placed(DAffine2::from_cols_array(&frame_to_pixels.as_coeffs())));

		let coarse_render = coarse_render.map(|(indices, coarse_region, coarse_resolution, ..)| {
			let coarse_size = UVec2::new(size_along(coarse_region.width(), coarse_resolution), size_along(coarse_region.height(), coarse_resolution));
			let coarse_origin = coarse_region.origin().to_vec2();
			let view = Affine::scale(coarse_resolution) * Affine::translate(-coarse_origin) * document_to_frame;

			// The other textures' pixels map into the coarse texture's UV coordinates by the ratio of the resolutions, offset by where their origin lies in it
			let scale = coarse_resolution / resolution / coarse_size.as_dvec2();
			let offset = DVec2::new(origin.x - coarse_origin.x, origin.y - coarse_origin.y) * coarse_resolution / coarse_size.as_dvec2();
			CoarseRender {
				indices,
				size: coarse_size,
				view,
				effect_to_pixels: DAffine2::from_cols_array(&view.as_coeffs()) * effect_space,
				pixels_to_uv: [scale.x as f32, scale.y as f32, offset.x as f32, offset.y as f32],
			}
		});

		let Some(renderer) = self.effects_renderer.as_deref_mut() else { return };
		let backdrop = backdrop.as_ref().map(|backdrop| (backdrop, texture_to_device));
		let results = renderer.render_effects(
			size,
			content_view,
			effects,
			&layers,
			fill,
			opacity,
			effect_to_pixels,
			effect_frame,
			backdrop,
			capture,
			coarse_render.as_ref(),
			draw_paint,
			draw,
		);

		// Draw each layer where the content was, blended onto what lies beneath, except a captured coverage, which is drawn as it is
		let area = Rect::new(0., 0., size.x as f64, size.y as f64);
		for (texture, blend_mode) in results {
			let isolated = capture.is_none() && (opacity < 1. || blend_mode != core_types::blending::BlendMode::Normal);
			if isolated {
				self.scene.set_transform(texture_to_device);
				self.scene.set_fill_rule(Fill::NonZero);
				let blend_mode = peniko::BlendMode::new(blend_mode.to_peniko(), peniko::Compose::SrcOver);
				self.scene.push_layer(Some(&area.to_path(SHAPE_TOLERANCE)), Some(blend_mode), Some(opacity), None, None);
				self.pushed.push(Pushed::Layer);
			}

			self.images.push(SceneImage::Rendered(texture));
			let id = TextureId(self.images.len() as u64 - 1);
			self.scene.set_transform(texture_to_device);
			self.scene.set_paint(PaintType::Image(Image {
				image: ImageSource::external_texture(id, TextureRegion::Full, true),
				sampler: peniko::ImageSampler::new(),
			}));
			self.scene.set_paint_transform(Affine::IDENTITY);
			self.scene.fill_rect(&area);

			if isolated {
				self.pop_layer();
			}
		}
	}

	fn draw_image_source(&mut self, source: ImageSource, sampler: peniko::ImageSampler, transform: Affine, (width, height): (u32, u32)) {
		self.scene.set_transform(self.view * transform);
		self.scene.set_paint(PaintType::Image(Image { image: source, sampler }));
		self.scene.set_paint_transform(Affine::IDENTITY);
		self.scene.fill_rect(&Rect::new(0., 0., width as f64, height as f64));
	}

	/// Paints with `brush`, returning the transform from the paint's space into the brush's (which differ for an image drawn from a downscaled texture).
	fn set_paint(&mut self, brush: SceneBrush<'_>) -> Option<Affine> {
		let (paint, paint_to_brush) = match brush {
			SceneBrush::Apollonian(gradient) => {
				self.scene.set_pencil_gradient_paint(gradient.clone());
				return Some(Affine::IDENTITY);
			}
			SceneBrush::Peniko(BrushRef::Solid(color)) => (PaintType::Solid(color), Affine::IDENTITY),
			SceneBrush::Peniko(BrushRef::Gradient(gradient)) => (PaintType::Gradient(gradient.clone()), Affine::IDENTITY),
			SceneBrush::Peniko(BrushRef::Image(image)) => {
				let (source, texture_to_image, _) = self.image_source(SceneImage::Pixels(image.image.clone()))?;
				let paint = PaintType::Image(Image {
					image: source,
					sampler: image.sampler,
				});
				(paint, texture_to_image)
			}
		};
		self.scene.set_paint(paint);

		Some(paint_to_brush)
	}

	/// The external texture standing for an image, with the transform from its texture's pixels onto the image's own pixels and its texture's size.
	fn image_source(&mut self, image: SceneImage) -> Option<(ImageSource, Affine, (u32, u32))> {
		let (width, height) = match &image {
			SceneImage::Pixels(data) => (data.width, data.height),
			SceneImage::Raster { raster, .. } => (raster.width, raster.height),
			SceneImage::Texture(texture) => (texture.width(), texture.height()),
			SceneImage::Rendered(texture) => (texture.width(), texture.height()),
			SceneImage::GeneratorTile { .. } => (GeneratorTile::SAMPLES, GeneratorTile::SAMPLES),
		};
		if width == 0 || height == 0 {
			return None;
		}

		// Adjusted rasters aren't shared, since the same pixels can be drawn with different adjustments
		let key = match &image {
			SceneImage::Pixels(data) => Some(ImageKey::Blob(data.data.id())),
			SceneImage::Raster { raster, adjustments } if adjustments.is_empty() => Some(ImageKey::Raster(raster.buffer_id())),
			SceneImage::Raster { .. } => None,
			SceneImage::Texture(texture) => Some(ImageKey::Texture(texture.clone())),
			SceneImage::Rendered(texture) => Some(ImageKey::Rendered(texture.clone())),
			SceneImage::GeneratorTile { tile, .. } => Some(ImageKey::GeneratorTile(*tile)),
		};
		let images = &mut self.images;
		let mut add_image = move |image| {
			images.push(image);
			TextureId(images.len() as u64 - 1)
		};
		let id = match key {
			Some(key) => *self.image_ids.entry(key).or_insert_with(|| add_image(image)),
			None => add_image(image),
		};

		let (texture_width, texture_height) = image_texture_size(width, height, self.max_texture_size);
		let texture_to_image = Affine::scale_non_uniform(width as f64 / texture_width as f64, height as f64 / texture_height as f64);
		let source = ImageSource::external_texture(id, TextureRegion::Full, true);

		Some((source, texture_to_image, (texture_width, texture_height)))
	}
}

impl VelloSceneBuilder<'_> {
	/// Draws a backend paint by `draw`, given each brush and the transform placing it in the space of `transform`, which the drawn shape is placed by.
	fn draw_paint(&mut self, paint: &Paint, transform: DAffine2, draw: impl Fn(&mut VelloSceneBuilder, SceneBrush<'_>, Option<Affine>)) {
		let gradient = match paint {
			Paint::Solid(color) => return draw(self, SRGBA8::from(*color).to_peniko_color().into(), None),
			Paint::Gradient(gradient) => gradient,
		};
		let Some(layers) = vello_gradient_paint(gradient.shape, &gradient.samples, gradient.spread, gradient.transform) else {
			return;
		};

		// The gradient is placed in the space the shape's transform maps into, so its brushes are placed back through that transform
		let inverse_transform = if transform_is_invertible(transform) { transform.inverse() } else { DAffine2::IDENTITY };
		layers.draw(self, |scene, brush, placement| draw(scene, brush, Some(to_affine(inverse_transform * placement))));
	}

	/// Begins an isolated layer covering `bounds`. Must be balanced by [`Self::pop_layer`].
	fn push_bounded_layer(&mut self, bounds: GroupBounds, blend_mode: BlendMode, alpha: f32) {
		let transform = to_affine(bounds.transform);
		match bounds.area {
			GroupArea::Rect(rect) => self.push_layer(Fill::NonZero, blend_mode, alpha, transform, &rect),
			GroupArea::Path(path) => self.push_layer(Fill::NonZero, blend_mode, alpha, transform, path),
		}
	}
}

impl RenderBackend for VelloSceneBuilder<'_> {
	fn pixel_surface(&self) -> Option<PixelSurface> {
		Some(PixelSurface {
			view: to_daffine(self.view),
			size: UVec2::new(self.width() as u32, self.height() as u32),
		})
	}

	fn fill(&mut self, path: &BezPath, transform: DAffine2, paint: &Paint) {
		let affine = to_affine(transform);
		self.draw_paint(paint, transform, |scene, brush, brush_transform| scene.fill_path(Fill::NonZero, affine, brush, brush_transform, path));
	}

	fn stroke(&mut self, path: &BezPath, stroke: &Stroke, transform: DAffine2, paint: &Paint) {
		let affine = to_affine(transform);
		self.draw_paint(paint, transform, |scene, brush, brush_transform| {
			VelloSceneBuilder::stroke(scene, stroke, affine, brush, brush_transform, path)
		});
	}

	fn fill_everywhere(&mut self, paint: &Paint) {
		self.draw_paint(paint, DAffine2::IDENTITY, |scene, brush, brush_transform| scene.fill_viewport(brush, brush_transform));
	}

	fn draws_glyphs(&self) -> bool {
		self.can_draw_glyphs()
	}

	fn glyphs(&mut self, run: &GlyphRun, mode: GlyphPaintMode, transform: DAffine2, paint: &Paint) {
		let affine = to_affine(transform);
		self.draw_paint(paint, transform, |scene, brush, brush_transform| scene.draw_glyphs(run, mode, affine, brush, brush_transform));
	}

	fn image(&mut self, image: raster_types::Image, adjustments: Vec<Adjustment>, transform: DAffine2) {
		self.draw_raster(image, adjustments, edge_padded_sampler(), to_affine(transform));
	}

	fn texture(&mut self, texture: Texture, transform: DAffine2) {
		self.draw_texture(texture, edge_padded_sampler(), to_affine(transform));
	}

	fn generator(&mut self, pattern: &GeneratorPattern, transform: DAffine2) {
		self.draw_generator(pattern, to_affine(transform));
	}

	fn push_group(&mut self, opacity: f32, blend_mode: core_types::blending::BlendMode, bounds: Option<GroupBounds>) {
		let blending = BlendMode::new(blend_mode.to_peniko(), peniko::Compose::SrcOver);
		match bounds {
			Some(bounds) => self.push_bounded_layer(bounds, blending, opacity),
			None => self.push_viewport_layer(blending, opacity),
		}
	}

	fn push_clip(&mut self, path: &BezPath, transform: DAffine2) {
		self.push_clip_layer(Fill::NonZero, to_affine(transform), path);
	}

	fn pop(&mut self) {
		self.pop_layer();
	}

	fn masked(&mut self, bounds: Option<GroupBounds>, inverted: bool, mask: &mut dyn FnMut(&mut dyn RenderBackend), content: &mut dyn FnMut(&mut dyn RenderBackend)) {
		let push_layer = |scene: &mut Self, blend_mode: BlendMode| match bounds {
			Some(bounds) => scene.push_bounded_layer(bounds, blend_mode, 1.),
			None => scene.push_viewport_layer(blend_mode, 1.),
		};

		push_layer(self, peniko::Mix::Normal.into());
		mask(self);

		let compose = if inverted { peniko::Compose::SrcOut } else { peniko::Compose::SrcIn };
		push_layer(self, BlendMode::new(peniko::Mix::Normal, compose));
		content(self);

		self.pop_layer();
		self.pop_layer();
	}

	fn draw_placed(&mut self, placement: DAffine2, draw: &mut dyn FnMut(&mut dyn RenderBackend)) {
		VelloSceneBuilder::draw_placed(self, to_affine(placement), |scene| draw(scene));
	}

	fn effects(&mut self, group: &EffectsGroup, draw_paint: &mut dyn FnMut(usize, &mut dyn RenderBackend), content: &mut dyn FnMut(&mut dyn RenderBackend)) {
		self.draw_effects(
			group.effects,
			group.fill,
			group.opacity,
			group.blend_mode,
			group.layered,
			group.bounds,
			group.effect_space,
			group.frame,
			&mut |index, scene| draw_paint(index, scene),
			&mut |scene| content(scene),
		);
	}

	fn capture_next_effects(&mut self, capture: EffectCapture) {
		VelloSceneBuilder::capture_next_effects(self, capture);
	}

	fn take_effect_capture(&mut self) -> Option<EffectCapture> {
		VelloSceneBuilder::take_effect_capture(self)
	}
}

/// Samples images with their edge pixels extending outward, so filtering doesn't fade their edges into transparency.
fn edge_padded_sampler() -> peniko::ImageSampler {
	peniko::ImageSampler::new().with_extend(peniko::Extend::Pad)
}

fn to_affine(transform: DAffine2) -> Affine {
	Affine::new(transform.to_cols_array())
}

fn to_daffine(affine: Affine) -> DAffine2 {
	DAffine2::from_cols_array(&affine.as_coeffs())
}

/// Stands in for an infinite coordinate: far past any viewport, yet small enough for the transforms and clipping it goes through to stay finite.
const UNBOUNDED_COORDINATE: f64 = 1e200;

/// The path with each infinite coordinate replaced by [`UNBOUNDED_COORDINATE`] of the same sign.
/// Points infinite along both axes, or NaN, have no sensible position and are skipped.
fn finite_path(path: &BezPath) -> Cow<'_, BezPath> {
	let element_is_finite = |element: &PathEl| match *element {
		PathEl::MoveTo(p) | PathEl::LineTo(p) => p.is_finite(),
		PathEl::QuadTo(p1, p2) => p1.is_finite() && p2.is_finite(),
		PathEl::CurveTo(p1, p2, p3) => p1.is_finite() && p2.is_finite() && p3.is_finite(),
		PathEl::ClosePath => true,
	};
	if path.elements().iter().all(element_is_finite) {
		return Cow::Borrowed(path);
	}

	let bounded = |value: f64| if value.is_infinite() { value.signum() * UNBOUNDED_COORDINATE } else { value };
	let finite_point = |p: Point| (!p.x.is_nan() && !p.y.is_nan() && !(p.x.is_infinite() && p.y.is_infinite())).then(|| Point::new(bounded(p.x), bounded(p.y)));

	let mut result = BezPath::new();
	// Whether the subpath has yet to reach a point it can start from
	let mut awaiting_start = true;

	for element in path.elements() {
		let end = match *element {
			PathEl::MoveTo(p) => {
				awaiting_start = true;
				p
			}
			PathEl::ClosePath => {
				if !awaiting_start {
					result.close_path();
				}
				continue;
			}
			PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => p,
		};
		let Some(end) = finite_point(end) else { continue };

		if awaiting_start {
			result.move_to(end);
			awaiting_start = false;
			continue;
		}

		// A curve with an unplaceable control point becomes a line to its end
		match *element {
			PathEl::QuadTo(p1, _) => match finite_point(p1) {
				Some(p1) => result.quad_to(p1, end),
				None => result.line_to(end),
			},
			PathEl::CurveTo(p1, p2, _) => match (finite_point(p1), finite_point(p2)) {
				(Some(p1), Some(p2)) => result.curve_to(p1, p2, end),
				_ => result.line_to(end),
			},
			_ => result.line_to(end),
		}
	}

	Cow::Owned(result)
}

/// Whether the linear map only turns, flips, and evenly scales, so it keeps circles round.
fn is_similarity(linear: DMat2) -> bool {
	let (x_axis, y_axis) = (linear.x_axis, linear.y_axis);
	let tolerance = 1e-9 * x_axis.length_squared().max(y_axis.length_squared());
	(x_axis.length_squared() - y_axis.length_squared()).abs() <= tolerance && x_axis.dot(y_axis).abs() <= tolerance
}

/// Whether the linear map keeps the axes along the axes, at most swapping or flipping them.
fn is_axis_aligned(linear: DMat2) -> bool {
	let tolerance = 1e-9 * linear.x_axis.abs().max_element().max(linear.y_axis.abs().max_element());
	(linear.x_axis.y.abs() <= tolerance && linear.y_axis.x.abs() <= tolerance) || (linear.x_axis.x.abs() <= tolerance && linear.y_axis.y.abs() <= tolerance)
}

/// The standard deviation, in their effect space, that the `effects` blur their whole result by, if their last is an even Gaussian blur carried out within the content and nothing else draws.
/// A box blur's result has corners at its radius, which it keeps exact.
fn blurred_all_over(effects: &Effects, layers: &EffectLayers) -> Option<f64> {
	let [layer] = layers.layers.as_slice() else { return None };
	let flattens_everything = layers.flattened == effects.operations().count();
	if layer.parts != [LayerPart::Content] || !flattens_everything || !layers.trailing_masks.is_empty() || layers.fades_by_underlying {
		return None;
	}

	let last = effects.operations().filter(|operation| !operation.changes_nothing()).last()?;
	match &last {
		EffectOperation::Blur { radius, box_blur: false, .. } if !last.varies_blur_radius() => Some(*radius),
		_ => None,
	}
}

/// How an effects group splits its reads around each pixel between a coarse render and the content's own resolution (see [`coarse_reads`]).
struct CoarseReads {
	/// The operations reading coarsely, by their places among the effects.
	indices: Vec<usize>,
	/// The texel they read at, in the frame's pixels.
	texel: f64,
	/// How far past what's in view the rest read at full resolution, in the frame's pixels.
	fine_reach: f64,
}

/// Which of the `effects`, at `length_scale` frame pixels to each unit of their effect space, read around each pixel coarsely, if any do,
/// given the `fitting_resolution` that one render of everything they reach fits in memory at. Those reading the content as an earlier pixel filter changed it don't.
fn coarse_reads(effects: &Effects, length_scale: f64, fitting_resolution: f64) -> Option<CoarseReads> {
	let mut reads = CoarseReads {
		indices: Vec::new(),
		texel: f64::INFINITY,
		fine_reach: 0.,
	};

	// Texels are no coarser than a unit of the effect space, as at 100%, unless one render couldn't fit any finer, so reading coarsely is always worth it then
	let fitting_texel = 1. / fitting_resolution;
	let coarsest = length_scale.max(fitting_texel);
	let finest = if fitting_resolution < 1. { MIN_COARSE_TEXEL.min(fitting_texel) } else { MIN_COARSE_TEXEL };

	let mut filtered = false;
	for (index, operation) in effects.operations().enumerate().filter(|(_, operation)| !operation.changes_nothing()) {
		match coarse_texel(&operation, length_scale).map(|texel| texel.min(coarsest)).filter(|&texel| texel >= finest && !filtered) {
			Some(texel) => {
				reads.indices.push(index);
				reads.texel = reads.texel.min(texel);
				reads.fine_reach += fine_reach_beside_coarse(&operation, length_scale);
			}
			None => reads.fine_reach += operation.working_reach() * length_scale,
		}
		filtered |= is_pixel_filter(&operation);
	}

	(!reads.indices.is_empty()).then_some(reads)
}

/// The coarsest texel, in the frame's pixels at `length_scale` to each unit of the effect space, that the `operation` can read around each pixel at, if it can read coarsely.
fn coarse_texel(operation: &EffectOperation, length_scale: f64) -> Option<f64> {
	// A soft cast holds no detail finer than a quarter of its tent's standard deviation, which is its radius over √6
	let soft = |size: f64, spread: f64| grow_and_tent(size, spread).1 / (TEXELS_PER_BLUR_LENGTH * 6_f64.sqrt());
	// A precise glow falls off at full resolution by distances, whose sharp tips a coarse texel blunts by a few levels at 64 texels across the fall
	let cast = |technique: GlowTechnique, size: f64, spread: f64| match technique {
		GlowTechnique::Softer => soft(size, spread),
		GlowTechnique::Precise => (size.max(0.) - grow_and_tent(size, spread).0 + 1.) / 64.,
	};

	let texel = match *operation {
		EffectOperation::DropShadow { size, spread, .. } | EffectOperation::InnerShadow { size, choke: spread, .. } => soft(size, spread) * length_scale,
		EffectOperation::Satin { size, .. } => soft(size, 0.) * length_scale,
		EffectOperation::OuterGlow { technique, size, spread, .. } => cast(technique, size, spread) * length_scale,
		// An edge glow's grain ends where its distances reach, which a coarse texel moves within the grain's own cells, a unit of the effect space wide
		EffectOperation::InnerGlow { technique, size, choke, .. } => cast(technique, size, choke) * length_scale,
		// An outline is cut from distances, which interpolate exactly but for their corners, and only once its narrowest side spans a few texels
		EffectOperation::Outline { weight, align, .. } => {
			let (outside, inside) = outline_extents(weight, align);
			let narrowest = [outside, inside].into_iter().filter(|extent| *extent > 0.).fold(f64::INFINITY, f64::min);
			(narrowest * length_scale / 3.).min(MAX_SHARP_COARSE_TEXEL)
		}
		// A bevel's lighting measures its height's slopes across a stencil at least as wide as the texel, and a hard chisel's height is cut from distances like an outline.
		// A soft chisel's matte sets its slopes by how its edge's coverage falls off within a texel, which depends on the texel.
		EffectOperation::BevelAndEmboss { style, technique, size, depth, .. } => {
			let stencil = bevel_span(style, size) * length_scale * depth.abs() / 100. / BEVEL_SLOPE_TEXELS_PER_STENCIL;
			match technique {
				BevelTechnique::Smooth => stencil,
				BevelTechnique::ChiselHard => stencil.min(MAX_SHARP_COARSE_TEXEL),
				BevelTechnique::ChiselSoft => return None,
			}
		}
		_ => return None,
	};

	Some(texel)
}

/// How far past each pixel an `operation` reading around it coarsely still reads at full resolution, in the frame's pixels at `length_scale` to each unit of the effect space.
fn fine_reach_beside_coarse(operation: &EffectOperation, length_scale: f64) -> f64 {
	match *operation {
		// A bevel's lighting measures its slopes across its stencil, which its soften then blurs
		EffectOperation::BevelAndEmboss { style, size, depth, soften, .. } => {
			let rise = bevel_span(style, size * length_scale) * depth.abs() / 100.;
			(rise / BEVEL_SLOPE_TEXELS_PER_STENCIL).round().max(1.) + grow_and_tent(soften * length_scale, 0.).1 + 1.
		}
		_ => 0.,
	}
}

/// How far `rect` can grow on every side, a pixel short of reaching `max_area` or `max_size` along either axis, or 0 if it already reaches them.
fn growth_that_fits(rect: Rect, max_area: f64, max_size: f64) -> f64 {
	let (width, height) = (rect.width().max(0.), rect.height().max(0.));

	// The positive root of (width + 2 × growth) × (height + 2 × growth) = max_area, whose discriminant is never negative
	let sum = width + height;
	let by_area = (-sum + (sum * sum - 4. * (width * height - max_area)).sqrt()) / 4.;
	let by_size = (max_size - width.max(height)) / 2.;
	(by_area.min(by_size) - 1.).max(0.)
}

/// The most the linear map stretches any length, its largest singular value.
fn largest_stretch(linear: DMat2) -> f64 {
	let sum_of_squares = linear.x_axis.length_squared() + linear.y_axis.length_squared();
	let determinant = linear.determinant();
	((sum_of_squares + (sum_of_squares * sum_of_squares - 4. * determinant * determinant).max(0.).sqrt()) / 2.).sqrt()
}

/// The size of the texture an image is drawn from, downscaled by a whole factor until both sides fit within `max_texture_size`.
pub fn image_texture_size(width: u32, height: u32, max_texture_size: u32) -> (u32, u32) {
	let factor = image_downscale_factor(width, height, max_texture_size);
	(width.div_ceil(factor), height.div_ceil(factor))
}

/// The whole factor an image is downscaled by so both sides fit within `max_texture_size`.
pub fn image_downscale_factor(width: u32, height: u32, max_texture_size: u32) -> u32 {
	width.max(height).div_ceil(max_texture_size.min(u16::MAX as u32)).max(1)
}
