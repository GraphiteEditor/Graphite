//! Records what's drawn through a render backend, so it can be drawn again into another one.

use crate::backend::{EffectsGroup, GlyphPaintMode, GlyphRun, GroupArea, GroupBounds, Paint, PixelSurface, RenderBackend, StrokedPath};
use core_types::blending::BlendMode;
use glam::{DAffine2, DVec2};
use graphic_types::generator::GeneratorPattern;
use graphic_types::raster_types::{Image, Texture};
use graphic_types::{Adjustment, Effects};
use kurbo::{BezPath, Rect, Stroke};
use std::ops::Range;
use vello_gpu::peniko::{self, Fill};

/// What's drawn so far in the innermost isolated group, which is what lies beneath whatever is drawn next.
#[derive(Default)]
pub struct Recording {
	operations: Vec<Operation>,
	/// The groups and clips begun and not yet ended, innermost last.
	open: Vec<Open>,
	/// The area of the document the output shows, which content without bounds is placed by.
	visible_area: Option<[DVec2; 2]>,
}

enum Open {
	Clip,
	Group {
		opacity: f32,
		blend_mode: BlendMode,
		bounds: Option<Bounds>,
		/// What was drawn before the group in the one around it.
		outside: Vec<Operation>,
	},
}

enum Operation {
	Fill {
		path: BezPath,
		transform: DAffine2,
		paint: Paint,
	},
	Stroke {
		path: BezPath,
		stroke: Stroke,
		transform: DAffine2,
		paint: Paint,
	},
	FillEverywhere(Paint),
	Glyphs {
		run: Glyphs,
		/// The stroke of the glyphs' outlines, or `None` to fill them.
		stroke: Option<Stroke>,
		transform: DAffine2,
		paint: Paint,
	},
	Image {
		image: Image,
		adjustments: Vec<Adjustment>,
		transform: DAffine2,
	},
	Texture {
		texture: Texture,
		transform: DAffine2,
	},
	Generator {
		pattern: GeneratorPattern,
		transform: DAffine2,
	},
	PushClip {
		path: BezPath,
		transform: DAffine2,
		fill_rule: Fill,
	},
	PopClip,
	Group {
		opacity: f32,
		blend_mode: BlendMode,
		bounds: Option<Bounds>,
		content: Vec<Operation>,
	},
	Masked {
		bounds: Option<Bounds>,
		inverted: bool,
		mask: Vec<Operation>,
		content: Vec<Operation>,
	},
	Placed {
		placement: DAffine2,
		content: Vec<Operation>,
	},
	Effects {
		group: Box<EffectsRecord>,
		content: Vec<Operation>,
	},
}

struct EffectsRecord {
	effects: Effects,
	fill: f32,
	opacity: f32,
	blend_mode: BlendMode,
	layered: bool,
	bounds: Option<Rect>,
	effect_space: DAffine2,
	frame: Option<(DAffine2, f64)>,
	/// What each of the effects' drawn paints draws.
	paints: Vec<Vec<Operation>>,
}

struct Bounds {
	transform: DAffine2,
	area: Area,
}

enum Area {
	Rect(Rect),
	Path(BezPath),
}

struct Glyphs {
	font: peniko::FontData,
	font_size: f32,
	normalized_coords: Vec<i16>,
	glyph_transform: DAffine2,
	glyphs: Vec<glifo::Glyph>,
	text: String,
	text_ranges: Vec<Range<usize>>,
}

impl Bounds {
	fn new(bounds: GroupBounds) -> Self {
		let area = match bounds.area {
			GroupArea::Rect(rect) => Area::Rect(rect),
			GroupArea::Path(path) => Area::Path(path.clone()),
		};
		Self { transform: bounds.transform, area }
	}

	fn as_group_bounds(&self) -> GroupBounds<'_> {
		match &self.area {
			Area::Rect(rect) => GroupBounds::rect(self.transform, *rect),
			Area::Path(path) => GroupBounds::path(self.transform, path),
		}
	}
}

impl Recording {
	pub fn new(visible_area: Option<[DVec2; 2]>) -> Self {
		Self { visible_area, ..Default::default() }
	}

	/// Whether nothing lies beneath what's drawn next.
	pub fn is_empty(&self) -> bool {
		self.operations.iter().all(|operation| matches!(operation, Operation::PushClip { .. } | Operation::PopClip))
	}

	/// Draws what's recorded into `backend`, then what `next` draws over it, within the clips still open.
	pub fn draw_beneath(&self, backend: &mut dyn RenderBackend, next: &mut dyn FnMut(&mut dyn RenderBackend)) {
		draw_operations(&self.operations, backend);
		next(backend);

		let open_clips = self.open.iter().rev().take_while(|open| matches!(open, Open::Clip)).count();
		(0..open_clips).for_each(|_| backend.pop());
	}

	/// Records what `draw` draws on its own, over nothing.
	fn record(&self, draw: &mut dyn FnMut(&mut dyn RenderBackend)) -> Vec<Operation> {
		let mut recording = Self::new(self.visible_area);
		draw(&mut recording);
		recording.operations
	}

	/// Records `content` as masked by `mask`, both recorded already.
	pub fn push_masked(&mut self, bounds: Option<GroupBounds>, inverted: bool, mask: Recording, content: Recording) {
		self.operations.push(Operation::Masked {
			bounds: bounds.map(Bounds::new),
			inverted,
			mask: mask.operations,
			content: content.operations,
		});
	}

	/// Records `content`, recorded already, as placed by `placement`.
	pub fn push_placed(&mut self, placement: DAffine2, content: Recording) {
		self.operations.push(Operation::Placed {
			placement,
			content: content.operations,
		});
	}
}

impl RenderBackend for Recording {
	fn pixel_surface(&self) -> Option<PixelSurface> {
		None
	}

	fn visible_area(&self) -> Option<[DVec2; 2]> {
		self.visible_area
	}

	fn fill(&mut self, path: &BezPath, transform: DAffine2, paint: &Paint) {
		self.operations.push(Operation::Fill {
			path: path.clone(),
			transform,
			paint: paint.clone(),
		});
	}

	fn stroke(&mut self, path: &StrokedPath, stroke: &Stroke, transform: DAffine2, paint: &Paint) {
		self.operations.push(Operation::Stroke {
			path: path.path().clone(),
			stroke: stroke.clone(),
			transform,
			paint: paint.clone(),
		});
	}

	fn fill_everywhere(&mut self, paint: &Paint) {
		self.operations.push(Operation::FillEverywhere(paint.clone()));
	}

	fn draws_glyphs(&self, _run: &GlyphRun) -> bool {
		true
	}

	fn glyphs(&mut self, run: &GlyphRun, mode: GlyphPaintMode, transform: DAffine2, paint: &Paint) {
		let run = Glyphs {
			font: run.font.clone(),
			font_size: run.font_size,
			normalized_coords: run.normalized_coords.to_vec(),
			glyph_transform: run.glyph_transform,
			glyphs: run.glyphs.to_vec(),
			text: run.text.to_string(),
			text_ranges: run.text_ranges.to_vec(),
		};
		let stroke = match mode {
			GlyphPaintMode::Fill => None,
			GlyphPaintMode::Stroke(stroke) => Some(stroke.clone()),
		};
		self.operations.push(Operation::Glyphs {
			run,
			stroke,
			transform,
			paint: paint.clone(),
		});
	}

	fn image(&mut self, image: Image, adjustments: Vec<Adjustment>, transform: DAffine2) {
		self.operations.push(Operation::Image { image, adjustments, transform });
	}

	fn texture(&mut self, texture: Texture, transform: DAffine2) {
		self.operations.push(Operation::Texture { texture, transform });
	}

	fn generator(&mut self, pattern: &GeneratorPattern, transform: DAffine2) {
		self.operations.push(Operation::Generator { pattern: pattern.clone(), transform });
	}

	fn push_group(&mut self, opacity: f32, blend_mode: BlendMode, bounds: Option<GroupBounds>) {
		self.open.push(Open::Group {
			opacity,
			blend_mode,
			bounds: bounds.map(Bounds::new),
			outside: std::mem::take(&mut self.operations),
		});
	}

	fn push_clip(&mut self, path: &BezPath, transform: DAffine2, fill_rule: Fill) {
		self.operations.push(Operation::PushClip {
			path: path.clone(),
			transform,
			fill_rule,
		});
		self.open.push(Open::Clip);
	}

	fn pop(&mut self) {
		match self.open.pop() {
			Some(Open::Clip) => self.operations.push(Operation::PopClip),
			Some(Open::Group { opacity, blend_mode, bounds, outside }) => {
				let content = std::mem::replace(&mut self.operations, outside);
				self.operations.push(Operation::Group { opacity, blend_mode, bounds, content });
			}
			None => log::error!("A recording ends a group or clip it never began"),
		}
	}

	fn masked(&mut self, bounds: Option<GroupBounds>, inverted: bool, mask: &mut dyn FnMut(&mut dyn RenderBackend), content: &mut dyn FnMut(&mut dyn RenderBackend)) {
		let (mask, content) = (self.record(mask), self.record(content));
		self.operations.push(Operation::Masked {
			bounds: bounds.map(Bounds::new),
			inverted,
			mask,
			content,
		});
	}

	fn draw_placed(&mut self, placement: DAffine2, draw: &mut dyn FnMut(&mut dyn RenderBackend)) {
		let content = self.record(draw);
		self.operations.push(Operation::Placed { placement, content });
	}

	fn effects(&mut self, group: &EffectsGroup, draw_paint: &mut dyn FnMut(usize, &mut dyn RenderBackend), content: &mut dyn FnMut(&mut dyn RenderBackend)) {
		let paint_count = group.effects.operations().map(|operation| operation.drawn_paints().count()).sum();
		let paints = (0..paint_count).map(|index| self.record(&mut |backend| draw_paint(index, backend))).collect();
		let content = self.record(content);

		let group = Box::new(EffectsRecord {
			effects: group.effects.clone(),
			fill: group.fill,
			opacity: group.opacity,
			blend_mode: group.blend_mode,
			layered: group.layered,
			bounds: group.bounds,
			effect_space: group.effect_space,
			frame: group.frame,
			paints,
		});
		self.operations.push(Operation::Effects { group, content });
	}
}

fn draw_operations(operations: &[Operation], backend: &mut dyn RenderBackend) {
	for operation in operations {
		match operation {
			Operation::Fill { path, transform, paint } => backend.fill(path, *transform, paint),
			Operation::Stroke { path, stroke, transform, paint } => backend.stroke(&StrokedPath::Uncached(path), stroke, *transform, paint),
			Operation::FillEverywhere(paint) => backend.fill_everywhere(paint),
			Operation::Glyphs { run, stroke, transform, paint } => {
				let run = GlyphRun {
					font: &run.font,
					font_size: run.font_size,
					normalized_coords: &run.normalized_coords,
					glyph_transform: run.glyph_transform,
					glyphs: &run.glyphs,
					text: &run.text,
					text_ranges: &run.text_ranges,
				};
				backend.glyphs(&run, stroke.as_ref().map_or(GlyphPaintMode::Fill, GlyphPaintMode::Stroke), *transform, paint);
			}
			Operation::Image { image, adjustments, transform } => backend.image(image.clone(), adjustments.clone(), *transform),
			Operation::Texture { texture, transform } => backend.texture(texture.clone(), *transform),
			Operation::Generator { pattern, transform } => backend.generator(pattern, *transform),
			Operation::PushClip { path, transform, fill_rule } => backend.push_clip(path, *transform, *fill_rule),
			Operation::PopClip => backend.pop(),
			Operation::Group { opacity, blend_mode, bounds, content } => {
				backend.push_group(*opacity, *blend_mode, bounds.as_ref().map(Bounds::as_group_bounds));
				draw_operations(content, backend);
				backend.pop();
			}
			Operation::Masked { bounds, inverted, mask, content } => {
				backend.masked(bounds.as_ref().map(Bounds::as_group_bounds), *inverted, &mut |backend| draw_operations(mask, backend), &mut |backend| {
					draw_operations(content, backend)
				})
			}
			Operation::Placed { placement, content } => backend.draw_placed(*placement, &mut |backend| draw_operations(content, backend)),
			Operation::Effects { group, content } => {
				let effects_group = EffectsGroup {
					effects: &group.effects,
					fill: group.fill,
					opacity: group.opacity,
					blend_mode: group.blend_mode,
					layered: group.layered,
					bounds: group.bounds,
					effect_space: group.effect_space,
					frame: group.frame,
				};
				backend.effects(
					&effects_group,
					&mut |index, backend| {
						if let Some(paint) = group.paints.get(index) {
							draw_operations(paint, backend);
						}
					},
					&mut |backend| draw_operations(content, backend),
				);
			}
		}
	}
}
