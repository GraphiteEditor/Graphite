use glam::{DMat2, UVec2};
use graphic_types::raster_types::{CPU, Raster, Texture};
use graphic_types::resampling::EffectFrame;
use graphic_types::{Adjustment, Effects};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape, Stroke};
use std::borrow::Cow;
use std::collections::HashMap;
use vello_gpu::peniko::{self, BlendMode, Brush, Fill};
use vello_gpu::{Image, ImageSource, PaintType, PencilGradient, TextureId, TextureRegion};

/// Tolerance for turning shapes other than paths into paths, matching Vello's own.
const SHAPE_TOLERANCE: f64 = 0.1;

/// The texture size an effects group's area rounds up to a multiple of, so a group moving across renders keeps reusing the same pooled textures.
const EFFECTS_SIZE_CLASS: u32 = 64;

/// The most pixels an effects group renders across at full resolution, beyond which it renders coarser, bounding the memory a blur or shadow reaching far past the content takes.
/// A fixed budget rather than one measured against the scene, so the parts of a view rendered as separate regions render their effects at the same resolution.
const MAX_EFFECTS_PIXELS: f64 = (1 << 24) as f64;

/// The most pixels an effects group rendered exactly renders across at full resolution, beyond which even it renders coarser and resolves those shown, since its memory would outgrow the GPU's.
const MAX_EXACT_EFFECTS_PIXELS: f64 = (1 << 26) as f64;

/// The most pixels the full-resolution pixels shown of an effects group rendered coarser span with the margin around them, for the effects reaching no farther than it, unless those shown alone are more.
/// Also the most pixels the fields an effect reaching past that margin is cast over have, so a far-reaching outline costs about what the pixels shown do.
const MAX_RESOLVED_PIXELS: f64 = (1 << 22) as f64;

/// The widest margin around the pixels shown that the effects reaching no farther than it are carried out over at full resolution, while those shown are resolved,
/// the same for every region of a view unless the pixels budgeted run out, so the regions route their effects alike.
const RESOLVED_MARGIN: f64 = 256.;

/// How many times the pixels shown with their margin a region reaching past them may span before those shown are resolved even at full resolution.
const FAR_REACHING_REGION: f64 = 4.;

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
}

/// The pixels an effects group's effects are carried out on: a texture of `size` the content is placed in by `view`.
#[derive(Clone, Copy, Debug)]
pub struct EffectsGrid {
	pub size: UVec2,
	pub view: Affine,
	/// Maps the effects' lengths onto the pixels.
	pub lengths_to_pixels: DMat2,
	/// Where the content's origin lies among the pixels.
	pub content_origin: glam::DVec2,
	/// The content's extent among the pixels, for the effects relative to it.
	pub frame: Option<EffectFrame>,
}

/// The pixels shown of an effects group whose effects read from more pixels around them than fit at the output's resolution, at that resolution, with a `margin` around them (in those pixels).
/// The effects reaching no farther than the margin are carried out on these pixels, and those reaching farther on the coarser pixels holding everything they read,
/// from which what they cast from the content is laid on the content here, keeping its edges sharp.
#[derive(Clone, Copy, Debug)]
pub struct EffectsResolve {
	pub grid: EffectsGrid,
	pub margin: f64,
	/// The most pixels the pixels a shadow or glow reaching past the margin is cast over can have.
	pub max_pixels: f64,
	/// The widest side those pixels can have.
	pub max_side: u32,
}

/// Renders the content of a scene's effects groups offscreen and carries out their effects, while the scene is drawn.
pub trait EffectsRenderer: Send {
	/// Whether the GPU can carry out effects, without which effects groups draw their content faded by their fill.
	fn renders_effects(&self) -> bool;

	/// Renders the content `draw` draws, and each of the effects' drawn paints `draw_paint` draws by index, over the `grid`'s pixels, returning textures of its size with `effects` carried out on it, premultiplied and gamma-encoded for Vello GPU to sample as they are.
	/// The last is the content with what lies beneath it blending normally, and any before it are shadows and glows beneath the content, from the bottom up, to blend by their modes onto what lies beneath.
	/// `fill` fades the content but not the shadows and glows cast from it.
	/// With `resolve`, the `grid` is coarser than the pixels shown, and the effects are resolved onto the finer grid's pixels, as [`EffectsResolve`] describes, which the textures then cover.
	fn render_effects(
		&mut self,
		grid: EffectsGrid,
		resolve: Option<EffectsResolve>,
		effects: &Effects,
		fill: f32,
		draw_paint: &mut dyn FnMut(usize, &mut VelloSceneBuilder),
		draw: &mut dyn FnMut(&mut VelloSceneBuilder),
	) -> Vec<(Texture, core_types::blending::BlendMode)>;

	/// A straight-alpha texture of the size of the CPU `raster`, with `adjustments` carried out on its pixels, kept for as long as they're drawn that way.
	/// `None` if they can't be carried out.
	fn adjust_raster(&mut self, raster: &Raster<CPU>, adjustments: &[Adjustment]) -> Option<Texture>;

	/// Renders a drawn `scene`, with the `images` it draws, into a premultiplied gamma-encoded texture of its size for Vello GPU to sample as it is.
	/// A failed render hands the scene back as it was drawn.
	fn render_drawn(&mut self, scene: vello_gpu::Scene, _images: &[SceneImage], _max_texture_size: u32) -> Result<Texture, Box<vello_gpu::Scene>> {
		Err(Box::new(scene))
	}

	/// The premultiplied `layer` blended by `blend_mode` onto the premultiplied `backdrop` beneath it, as what the layer then draws normally over it, in a texture of the layer's size.
	/// `layer_to_backdrop` places the layer's pixels among the backdrop's, and `strength` moves the layer toward the mode's neutral color where it does that
	/// (see [`BlendMode::strength_moves_toward_neutral`](core_types::blending::BlendMode::strength_moves_toward_neutral)).
	fn blend_onto_backdrop(&mut self, _layer: &Texture, _backdrop: &Texture, _layer_to_backdrop: glam::DAffine2, _blend_mode: core_types::blending::BlendMode, _strength: f32) -> Option<Texture> {
		None
	}
}

/// What a fill or stroke paints with.
#[derive(Clone, Debug)]
pub enum SceneBrush {
	/// A solid color, gradient, or image.
	Peniko(Brush),
	/// A gradient whose contours are a pencil of circles, which only Vello GPU's fork can draw.
	PencilGradient(PencilGradient),
}

impl From<Brush> for SceneBrush {
	fn from(brush: Brush) -> Self {
		Self::Peniko(brush)
	}
}

impl From<&Brush> for SceneBrush {
	fn from(brush: &Brush) -> Self {
		Self::Peniko(brush.clone())
	}
}

impl From<peniko::Color> for SceneBrush {
	fn from(color: peniko::Color) -> Self {
		Self::Peniko(Brush::Solid(color))
	}
}

impl From<&peniko::Gradient> for SceneBrush {
	fn from(gradient: &peniko::Gradient) -> Self {
		Self::Peniko(Brush::Gradient(gradient.clone()))
	}
}

impl From<PencilGradient> for SceneBrush {
	fn from(gradient: PencilGradient) -> Self {
		Self::PencilGradient(gradient)
	}
}

/// The pixels behind an image the scene draws.
#[derive(Clone, Debug)]
pub enum SceneImage {
	/// Straight-alpha RGBA8 pixels in CPU memory, identified by their blob's ID so the renderer uploads them once.
	Pixels(peniko::ImageData),
	/// A CPU raster's straight-alpha linear pixels, identified by their buffer's ID so the renderer uploads them once.
	Raster(Raster<CPU>),
	/// Straight-alpha pixels in a GPU texture, whose copy for sampling gets mipmaps if it's drawn `minified`.
	Texture { texture: Texture, minified: bool },
	/// Premultiplied gamma-encoded pixels in a GPU texture Vello GPU samples as it is, like an effects group's result.
	Premultiplied(Texture),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum ImageKey {
	Blob(u64),
	Raster(u64),
	Texture(Texture, bool),
	Premultiplied(Texture),
}

enum Pushed {
	Layer,
	/// A clip, kept so it can begin again in a scene continuing from an image of what's drawn so far (see [`VelloSceneBuilder::backdrop`]).
	Clip {
		path: BezPath,
		transform: Affine,
		fill_rule: Fill,
	},
	/// A layer blending by a mode Vello's layers lack, drawn into a scene of its own until it ends.
	Blended(Box<BlendedLayer>),
}

/// A layer blending by a mode Vello's layers lack, which its content is drawn apart from, holding the scene it's drawn over to continue once it ends.
struct BlendedLayer {
	scene: vello_gpu::Scene,
	images: Vec<SceneImage>,
	image_ids: HashMap<ImageKey, TextureId>,
	blend_mode: core_types::blending::BlendMode,
	/// The fill moving the layer toward the mode's neutral color, or 1.
	strength: f32,
	alpha: f32,
	/// Whether the layer's content is cut to a clip, which ends with it.
	clipped: bool,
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
		}
	}

	/// Renders the effects groups drawn into the scene through `renderer`.
	pub fn with_effects_renderer(mut self, renderer: &'a mut dyn EffectsRenderer) -> Self {
		self.effects_renderer = Some(renderer);
		self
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

	/// The tolerance Vello GPU expands a stroke drawn with `transform` at, so a stroke outline expanded at it fills identically.
	pub fn stroke_tolerance(&self, transform: Affine) -> f64 {
		// Matches `vello_common::flatten::stroke`, including its use of the diagonal coefficients as the scale
		const TOLERANCE: f64 = 0.25;
		let [a, _, _, d, _, _] = (self.view * transform).as_coeffs();
		TOLERANCE / a.abs().max(d.abs()).max(1.)
	}

	/// Fills a shape given in the space of `transform`, with the brush placed by `transform * brush_transform`.
	pub fn fill(&mut self, fill_rule: Fill, transform: Affine, brush: impl Into<SceneBrush>, brush_transform: Option<Affine>, shape: &impl Shape) {
		self.fill_path(fill_rule, transform, brush, brush_transform, &shape.to_path(SHAPE_TOLERANCE));
	}

	/// Like [`Self::fill`] for a path, which it draws without copying.
	pub fn fill_path(&mut self, fill_rule: Fill, transform: Affine, brush: impl Into<SceneBrush>, brush_transform: Option<Affine>, path: &BezPath) {
		let Some(paint_to_brush) = self.set_paint(brush.into()) else { return };
		self.scene.set_transform(self.view * transform);
		self.scene.set_fill_rule(fill_rule);
		self.scene.set_paint_transform(brush_transform.unwrap_or(Affine::IDENTITY) * paint_to_brush);
		self.scene.fill_path(&finite_path(path));
	}

	/// Strokes a shape given in the space of `transform`, with the brush placed by `transform * brush_transform`.
	pub fn stroke(&mut self, stroke: &Stroke, transform: Affine, brush: impl Into<SceneBrush>, brush_transform: Option<Affine>, shape: &impl Shape) {
		let Some(paint_to_brush) = self.set_paint(brush.into()) else { return };
		self.scene.set_transform(self.view * transform);
		self.scene.set_stroke(stroke.clone());
		self.scene.set_paint_transform(brush_transform.unwrap_or(Affine::IDENTITY) * paint_to_brush);
		self.scene.stroke_path(&finite_path(&shape.to_path(SHAPE_TOLERANCE)));
	}

	/// Fills the whole scene, which is how content without bounds (like a color or gradient layer) paints, with the brush placed by `brush_transform` in the space of the drawn content.
	pub fn fill_viewport(&mut self, brush: impl Into<SceneBrush>, brush_transform: Option<Affine>) {
		let Some(paint_to_brush) = self.set_paint(brush.into()) else { return };
		self.scene.set_transform(Affine::IDENTITY);
		self.scene.set_paint_transform(self.view * brush_transform.unwrap_or(Affine::IDENTITY) * paint_to_brush);
		self.scene.fill_rect(&Rect::new(0., 0., self.width() as f64, self.height() as f64));
	}

	/// Begins an isolated layer blending by `blend_mode` at `alpha`, clipped to `clip` given in the space of `transform`, or covering the whole scene without one. Must be balanced by [`Self::pop_layer`].
	/// A layer in a mode Vello's layers lack, or at a `fill` below full moving it toward the mode's neutral color (see [`BlendMode::layer_reads_backdrop`]), is drawn apart
	/// and blended onto an image of what lies beneath it. Where nothing beneath can be read, it draws normally, faded by such a fill.
	///
	/// [`BlendMode::layer_reads_backdrop`]: core_types::blending::BlendMode::layer_reads_backdrop
	pub fn push_blend_layer(&mut self, blend_mode: core_types::blending::BlendMode, fill: f32, alpha: f32, clip: Option<(Affine, &Rect)>) {
		use crate::to_peniko::BlendModeExt;

		let push = |builder: &mut Self, mix: peniko::Mix, alpha: f32| match clip {
			Some((transform, clip)) => builder.push_layer(Fill::NonZero, BlendMode::new(mix, peniko::Compose::SrcOver), alpha, transform, clip),
			None => builder.push_viewport_layer(BlendMode::new(mix, peniko::Compose::SrcOver), alpha),
		};

		let strength = if blend_mode.fill_moves_layer_toward_neutral() { fill.clamp(0., 1.) } else { 1. };
		if !blend_mode.layer_reads_backdrop(strength) {
			return push(self, blend_mode.to_peniko(), alpha);
		}
		if !self.backdrop_readable() {
			return push(self, peniko::Mix::Normal, alpha * strength);
		}

		// The content is drawn into a scene of its own, which the scene drawn so far waits under until the layer ends
		let fresh = vello_gpu::Scene::new(self.width(), self.height());
		let scene = std::mem::replace(&mut self.scene, fresh);
		let images = std::mem::take(&mut self.images);
		// A texture key hashes by the texture's identity, which nothing changes while it's a key
		#[expect(clippy::mutable_key_type)]
		let image_ids = std::mem::take(&mut self.image_ids);
		if let Some((transform, clip)) = clip {
			self.scene.set_transform(self.view * transform);
			self.scene.set_fill_rule(Fill::NonZero);
			self.scene.push_clip_path(&finite_path(&clip.to_path(SHAPE_TOLERANCE)));
		}
		self.pushed.push(Pushed::Blended(Box::new(BlendedLayer {
			scene,
			images,
			image_ids,
			blend_mode,
			strength,
			alpha,
			clipped: clip.is_some(),
		})));
	}

	/// Begins an isolated layer clipped to `clip`, given in the space of `transform`. Must be balanced by [`Self::pop_layer`].
	pub fn push_layer(&mut self, fill_rule: Fill, blend_mode: impl Into<BlendMode>, alpha: f32, transform: Affine, clip: &impl Shape) {
		self.scene.set_transform(self.view * transform);
		self.scene.set_fill_rule(fill_rule);
		self.scene
			.push_layer(Some(&finite_path(&clip.to_path(SHAPE_TOLERANCE))), Some(blend_mode.into()), Some(alpha), None, None);
		self.pushed.push(Pushed::Layer);
	}

	/// Begins an isolated layer covering the whole scene, for content without bounds. Must be balanced by [`Self::pop_layer`].
	pub fn push_viewport_layer(&mut self, blend_mode: impl Into<BlendMode>, alpha: f32) {
		self.scene.push_layer(None, Some(blend_mode.into()), Some(alpha), None, None);
		self.pushed.push(Pushed::Layer);
	}

	/// Clips the content that follows to `clip`, given in the space of `transform`, without isolating it. Must be balanced by [`Self::pop_layer`].
	pub fn push_clip_layer(&mut self, fill_rule: Fill, transform: Affine, clip: &impl Shape) {
		let transform = self.view * transform;
		let path = finite_path(&clip.to_path(SHAPE_TOLERANCE)).into_owned();
		self.scene.set_transform(transform);
		self.scene.set_fill_rule(fill_rule);
		self.scene.push_clip_path(&path);
		self.pushed.push(Pushed::Clip { path, transform, fill_rule });
	}

	/// Ends the most recent layer or clip.
	pub fn pop_layer(&mut self) {
		match self.pushed.pop() {
			Some(Pushed::Layer) => self.scene.pop_layer(),
			Some(Pushed::Clip { .. }) => self.scene.pop_clip(),
			Some(Pushed::Blended(layer)) => self.end_blended_layer(*layer),
			None => log::error!("A scene ends a layer or clip it never began"),
		}
	}

	/// Ends a layer blending by a mode Vello's layers lack: renders its content, continues the scene it's drawn over, and draws the content there blended onto an image of what lies beneath it.
	fn end_blended_layer(&mut self, layer: BlendedLayer) {
		if layer.clipped {
			self.scene.pop_clip();
		}
		let content = std::mem::replace(&mut self.scene, layer.scene);
		let content_images = std::mem::replace(&mut self.images, layer.images);
		self.image_ids = layer.image_ids;

		let max_texture_size = self.max_texture_size;
		let Some(renderer) = self.effects_renderer.as_deref_mut() else { return };
		let Ok(content) = renderer.render_drawn(content, &content_images, max_texture_size) else {
			log::error!("Failed to render a layer blending by {}", layer.blend_mode);
			return;
		};

		// Over nothing readable, the layer shows as it is, faded by a fill it would otherwise move toward neutral
		let blended = self.backdrop().and_then(|backdrop| {
			let renderer = self.effects_renderer.as_deref_mut()?;
			renderer.blend_onto_backdrop(&content, &backdrop, glam::DAffine2::IDENTITY, layer.blend_mode, layer.strength)
		});
		let (texture, alpha) = match blended {
			Some(blended) => (blended, layer.alpha),
			None => (content, layer.alpha * layer.strength),
		};
		self.draw_premultiplied(texture, Affine::IDENTITY, alpha);
	}

	/// Draws a premultiplied texture Vello GPU samples as it is, its pixels placed in the scene's by `transform`, faded by `alpha`.
	fn draw_premultiplied(&mut self, texture: Texture, transform: Affine, alpha: f32) {
		let (width, height) = (texture.width() as f64, texture.height() as f64);
		if alpha < 1. {
			self.push_viewport_layer(peniko::Mix::Normal, alpha);
		}

		self.images.push(SceneImage::Premultiplied(texture));
		let id = TextureId(self.images.len() as u64 - 1);
		self.scene.set_transform(transform);
		self.scene.set_paint(PaintType::Image(Image {
			image: ImageSource::external_texture(id, TextureRegion::Full, true),
			sampler: peniko::ImageSampler::new(),
		}));
		self.scene.set_paint_transform(Affine::IDENTITY);
		self.scene.fill_rect(&Rect::new(0., 0., width, height));

		if alpha < 1. {
			self.pop_layer();
		}
	}

	/// The layers and clips begun since the scene being drawn began, from the most recent back, which is the whole render or a layer drawn apart for its blend mode (see [`Self::push_blend_layer`]).
	fn pushed_in_scene(&self) -> impl Iterator<Item = &Pushed> {
		self.pushed.iter().rev().take_while(|pushed| !matches!(pushed, Pushed::Blended(_)))
	}

	/// Whether content drawn now can read what lies beneath it, which it can't inside an isolated layer of Vello's own, where what lies beneath is only the part inside the layer, or without a renderer.
	/// A layer drawn apart for its blend mode begins a scene of its own, whose content reads only what lies beneath within it.
	fn backdrop_readable(&self) -> bool {
		self.effects_renderer.as_ref().is_some_and(|renderer| renderer.renders_effects()) && !self.pushed_in_scene().any(|pushed| matches!(pushed, Pushed::Layer))
	}

	/// What's drawn so far, which lies beneath what's drawn next, in a premultiplied texture the size of the scene, or `None` where it can't be read (see [`Self::backdrop_readable`]).
	/// The scene is rendered so far and continues from an image of that render.
	fn backdrop(&mut self) -> Option<Texture> {
		if !self.backdrop_readable() {
			return None;
		}

		// The clips end for the render, then begin again in the scene continuing it
		let open_clips = self.pushed_in_scene().count();
		(0..open_clips).for_each(|_| self.scene.pop_clip());

		let (width, height) = (self.width(), self.height());
		let max_texture_size = self.max_texture_size;
		let drawn = std::mem::replace(&mut self.scene, vello_gpu::Scene::new(width, height));
		let renderer = self.effects_renderer.as_deref_mut()?;
		let backdrop = match renderer.render_drawn(drawn, &self.images, max_texture_size) {
			Ok(backdrop) => {
				self.images.clear();
				self.image_ids.clear();
				self.draw_premultiplied(backdrop.clone(), Affine::IDENTITY, 1.);
				Some(backdrop)
			}
			// A failed render leaves the scene to go on drawing what it drew
			Err(drawn) => {
				self.scene = *drawn;
				None
			}
		};

		let clips: Vec<(BezPath, Affine, Fill)> = (self.pushed_in_scene())
			.filter_map(|pushed| match pushed {
				Pushed::Clip { path, transform, fill_rule } => Some((path.clone(), *transform, *fill_rule)),
				_ => None,
			})
			.collect();
		for (path, transform, fill_rule) in clips.into_iter().rev() {
			self.scene.set_transform(transform);
			self.scene.set_fill_rule(fill_rule);
			self.scene.push_clip_path(&path);
		}

		backdrop
	}

	/// Draws an image's rectangle of pixels, from the origin to its width and height, placed by `transform`.
	pub fn draw_image(&mut self, image: &peniko::ImageBrush, transform: Affine) {
		let Some((source, texture_to_image, texture_size)) = self.image_source(SceneImage::Pixels(image.image.clone())) else {
			return;
		};
		self.draw_image_source(source, image.sampler, transform * texture_to_image, texture_size);
	}

	/// Draws a CPU raster's rectangle of pixels, from the origin to its width and height, placed by `transform`.
	pub fn draw_raster(&mut self, raster: Raster<CPU>, sampler: peniko::ImageSampler, transform: Affine) {
		let Some((source, texture_to_image, texture_size)) = self.image_source(SceneImage::Raster(raster)) else {
			return;
		};
		self.draw_image_source(source, sampler, transform * texture_to_image, texture_size);
	}

	/// Draws a GPU texture's rectangle of pixels, from the origin to its width and height, placed by `transform`.
	pub fn draw_texture(&mut self, texture: Texture, sampler: peniko::ImageSampler, transform: Affine) {
		// Mipmaps only for a texture drawn smaller than its pixels, since they're made again at every render
		let [a, b, c, d, _, _] = (self.view * transform).as_coeffs();
		let minified = a.hypot(b) < 1. || c.hypot(d) < 1.;

		let Some((source, texture_to_image, texture_size)) = self.image_source(SceneImage::Texture { texture, minified }) else {
			return;
		};
		self.draw_image_source(source, sampler, transform * texture_to_image, texture_size);
	}

	/// A texture of the CPU `raster`'s pixels with `adjustments` carried out on them, to draw in place of it, if the GPU can carry them out and it fits in one.
	pub fn adjusted_raster(&mut self, raster: &Raster<CPU>, adjustments: &[Adjustment]) -> Option<Texture> {
		if raster.width > self.max_texture_size || raster.height > self.max_texture_size {
			return None;
		}

		self.effects_renderer.as_deref_mut().filter(|renderer| renderer.renders_effects())?.adjust_raster(raster, adjustments)
	}

	/// Draws the content `draw` draws with `effects` carried out on it, within `bounds` in the space of the drawn content (or everywhere for `None`), drawing again for each part of a split render.
	/// `draw_paint` draws each of the effects' drawn paints by its index among them, `fill` fades the content but not the shadows and glows cast from it,
	/// and `content_to_scene` places the content's own space in the space it's drawn in, which the glows' grain is fixed to.
	/// The `frame` places the unit square on the content's bounds in its own space, carried through its transform into the space it's drawn in, for the effects relative to the content's extent.
	/// An `exact` render, as [`core_types::transform::RenderQuality::Full`] asks for, carries out the effects at full resolution wherever their memory allows, rather than coarser wherever they reach far past what's shown.
	#[expect(clippy::too_many_arguments)]
	pub fn draw_effects(
		&mut self,
		effects: &Effects,
		fill: f32,
		bounds: Option<Rect>,
		content_to_scene: glam::DAffine2,
		frame: Option<glam::DAffine2>,
		exact: bool,
		draw_paint: &mut dyn FnMut(usize, &mut VelloSceneBuilder),
		draw: &mut dyn FnMut(&mut VelloSceneBuilder),
	) {
		if !self.effects_renderer.as_ref().is_some_and(|renderer| renderer.renders_effects()) {
			self.push_viewport_layer(peniko::Mix::Normal, fill);
			draw(self);
			self.pop_layer();
			return;
		}

		let [a, b, c, d, _, _] = self.view.as_coeffs();
		let lengths_to_device = DMat2::from_cols_array(&[a, b, c, d]);
		// A radial blur reaches by where the content lies from its origin, which the corners of its bounds give in the effect space
		let document_reach = match bounds {
			Some(bounds) => {
				let corners = [(bounds.x0, bounds.y0), (bounds.x1, bounds.y0), (bounds.x0, bounds.y1), (bounds.x1, bounds.y1)];
				effects.reach_around(corners.map(|(x, y)| glam::DVec2::new(x, y) - content_to_scene.translation))
			}
			None => effects.reach(),
		};
		let reach = document_reach * lengths_to_device.determinant().abs().sqrt();

		// The content reaching into the viewport, rounded out to whole pixels
		let content_origin = self.view * Point::new(content_to_scene.translation.x, content_to_scene.translation.y);
		let effect_to_device = glam::DAffine2::from_mat2_translation(lengths_to_device, glam::DVec2::new(content_origin.x, content_origin.y));

		// The content's frame, measured in the effect space from the content's origin, placed in the device's pixels
		let effect_frame = frame.and_then(|frame| EffectFrame::new(glam::DAffine2::from_translation(-content_to_scene.translation) * frame, effect_to_device));

		// The content reaching into the viewport, and its frame where the effects paint anywhere in it, rounded out to whole pixels
		let viewport = Rect::new(0., 0., self.width() as f64, self.height() as f64);
		let mut content_bounds = bounds.map_or(viewport, |bounds| self.view.transform_rect_bbox(bounds));
		if let Some(frame) = effect_frame.filter(|_| bounds.is_some() && effects.paint_across_frame()) {
			let [min, max] = frame.pixel_bounds();
			content_bounds = content_bounds.union(Rect::new(min.x, min.y, max.x, max.y));
		}
		let mut region = content_bounds.inflate(reach, reach).intersect(viewport.inflate(reach, reach)).expand();

		// Some read beyond their reach, like a warp within its frame, a radial blur along its arcs, or a displacement across the content's frame, so the content is rendered wherever they read to produce what's in view
		let visible = content_bounds.inflate(reach, reach).intersect(viewport);
		let corners = |rect: Rect| [glam::DVec2::new(rect.x0, rect.y0), glam::DVec2::new(rect.x1, rect.y1)];
		if let Some([min, max]) = effects.source_region(corners(visible), effect_frame.as_ref(), effect_to_device) {
			if !(visible.width() > 0. && visible.height() > 0.) {
				return;
			}
			let source = Rect::new(min.x, min.y, max.x, max.y);
			region = match bounds {
				Some(_) => source.intersect(content_bounds.inflate(reach, reach)),
				None => source,
			}
			.expand();
		}
		if !(region.width() > 0. && region.height() > 0.) {
			return;
		}

		// A region too large for one texture, or with too many pixels, renders at a lower resolution.
		// Its size rounds up to a size class so a group that moves between renders keeps reusing the same textures.
		let max_size = self.max_texture_size.min(u16::MAX as u32);
		let max_pixels = if exact { MAX_EXACT_EFFECTS_PIXELS } else { MAX_EFFECTS_PIXELS };
		let resolution_over = |region: Rect| (max_size as f64 / region.width().max(region.height())).min((max_pixels / region.area()).sqrt()).min(1.);
		let view = self.view;
		let grid_over = |region: Rect, resolution: f64| {
			let size_along = |length: f64| ((length * resolution).ceil() as u32).next_multiple_of(EFFECTS_SIZE_CLASS).min(max_size);
			let origin = region.origin().to_vec2();
			let view = Affine::scale(resolution) * Affine::translate(-origin) * view;
			let content_origin = view * Point::new(content_to_scene.translation.x, content_to_scene.translation.y);
			let device_to_pixels = glam::DAffine2::from_scale(glam::DVec2::splat(resolution)) * glam::DAffine2::from_translation(-glam::DVec2::new(origin.x, origin.y));
			EffectsGrid {
				size: UVec2::new(size_along(region.width()), size_along(region.height())),
				view,
				lengths_to_pixels: lengths_to_device * resolution,
				content_origin: glam::DVec2::new(content_origin.x, content_origin.y),
				frame: effect_frame.map(|frame| frame.placed(device_to_pixels)),
			}
		};
		let resolution = resolution_over(region);
		let grid = grid_over(region, resolution);

		// The blurs and shadows that make the region so large hide its lower resolution, but the content's own edges and anything else sharp would show it,
		// so the pixels shown are resolved at full resolution too, with a margin of the content around them for the effects reaching no farther, as wide as the budget allows up to a fixed width.
		// So are those of a region reaching far past them, like the strip a pan uncovers beside effects reaching far, which would otherwise render all they reach at full resolution.
		// An exact render renders those at full resolution instead, as far as its budget allows.
		let (width, height) = (visible.width(), visible.height());
		let margin = (((width - height).powi(2) + 4. * MAX_RESOLVED_PIXELS).sqrt() - (width + height)) / 4.;
		let margin = margin.min((max_size as f64 - width.max(height)) / 2.).clamp(0., reach.min(RESOLVED_MARGIN)).floor();
		let shown = visible.inflate(margin, margin).intersect(region).expand();
		let far_reaching = !exact && region.area() > FAR_REACHING_REGION * shown.area();
		let resolve = ((resolution < 1. || far_reaching) && width > 0. && height > 0.).then(|| {
			let resolution = resolution_over(shown);
			(
				shown,
				resolution,
				EffectsResolve {
					grid: grid_over(shown, resolution),
					margin: margin * resolution,
					max_pixels: MAX_RESOLVED_PIXELS,
					max_side: max_size,
				},
			)
		});

		let Some(renderer) = self.effects_renderer.as_deref_mut() else { return };
		let layers = renderer.render_effects(grid, resolve.map(|(_, _, resolve)| resolve), effects, fill, draw_paint, draw);

		// Draw the result where the content was, each layer beneath the content blending by its mode onto what lies beneath it,
		// one in a mode Vello's layers lack onto an image of what lies beneath, drawn normally where that can't be read
		let (region, resolution) = resolve.map_or((region, resolution), |(shown, resolution, _)| (shown, resolution));
		let texture_to_scene = Affine::translate(region.origin().to_vec2()) * Affine::scale(1. / resolution);
		for (texture, blend_mode) in layers {
			if blend_mode.reads_backdrop() {
				let texture_to_backdrop = glam::DAffine2::from_cols_array(&texture_to_scene.as_coeffs());
				let blended = self.backdrop().and_then(|backdrop| {
					let renderer = self.effects_renderer.as_deref_mut()?;
					renderer.blend_onto_backdrop(&texture, &backdrop, texture_to_backdrop, blend_mode, 1.)
				});
				self.draw_premultiplied(blended.unwrap_or(texture), texture_to_scene, 1.);
				continue;
			}

			let blends = blend_mode != core_types::blending::BlendMode::Normal;
			if blends {
				self.push_viewport_layer(crate::to_peniko::BlendModeExt::to_peniko(&blend_mode), 1.);
			}
			self.draw_premultiplied(texture, texture_to_scene, 1.);
			if blends {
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
	fn set_paint(&mut self, brush: SceneBrush) -> Option<Affine> {
		let brush = match brush {
			SceneBrush::Peniko(brush) => brush,
			SceneBrush::PencilGradient(gradient) => {
				self.scene.set_pencil_gradient_paint(gradient);
				return Some(Affine::IDENTITY);
			}
		};

		let (paint, paint_to_brush) = match brush {
			Brush::Solid(color) => (PaintType::Solid(color), Affine::IDENTITY),
			Brush::Gradient(gradient) => (PaintType::Gradient(gradient), Affine::IDENTITY),
			Brush::Image(image) => {
				let (source, texture_to_image, _) = self.image_source(SceneImage::Pixels(image.image))?;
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
			SceneImage::Raster(raster) => (raster.width, raster.height),
			SceneImage::Texture { texture, .. } => (texture.width(), texture.height()),
			SceneImage::Premultiplied(texture) => (texture.width(), texture.height()),
		};
		if width == 0 || height == 0 {
			return None;
		}

		let key = match &image {
			SceneImage::Pixels(data) => ImageKey::Blob(data.data.id()),
			SceneImage::Raster(raster) => ImageKey::Raster(raster.buffer_id()),
			SceneImage::Texture { texture, minified } => ImageKey::Texture(texture.clone(), *minified),
			SceneImage::Premultiplied(texture) => ImageKey::Premultiplied(texture.clone()),
		};
		let id = *self.image_ids.entry(key).or_insert_with(|| {
			self.images.push(image);
			TextureId(self.images.len() as u64 - 1)
		});

		let (texture_width, texture_height) = image_texture_size(width, height, self.max_texture_size);
		let texture_to_image = Affine::scale_non_uniform(width as f64 / texture_width as f64, height as f64 / texture_height as f64);
		let source = ImageSource::external_texture(id, TextureRegion::Full, true);

		Some((source, texture_to_image, (texture_width, texture_height)))
	}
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

/// The size of the texture an image is drawn from, downscaled by a whole factor until both sides fit within `max_texture_size`.
pub fn image_texture_size(width: u32, height: u32, max_texture_size: u32) -> (u32, u32) {
	let factor = image_downscale_factor(width, height, max_texture_size);
	(width.div_ceil(factor), height.div_ceil(factor))
}

/// The whole factor an image is downscaled by so both sides fit within `max_texture_size`.
pub fn image_downscale_factor(width: u32, height: u32, max_texture_size: u32) -> u32 {
	width.max(height).div_ceil(max_texture_size.min(u16::MAX as u32)).max(1)
}
