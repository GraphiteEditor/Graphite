use super::style::LayerRowStyle;
use crate::components::editor::Cx;
use crate::components::widgets::labels::text_label;
use crate::theme;
use crate::utility_functions::colors::{Pattern, pattern_texture};
use egui::class::Classes;
use egui::emath::GuiRounding;
use egui::widget_style::{TextVisuals, WidgetState};
use egui::{Align2, Color32, ColorImage, Context, Mesh, Pos2, Rect, TextureHandle, TextureId, TextureOptions, Ui, Vec2, pos2};
use graph_craft::document::NodeId;
use std::collections::HashMap;

#[derive(Clone, Default)]
pub(super) struct Textures {
	stripes: Option<(f32, TextureHandle)>,
	pub(super) thumbnails: HashMap<NodeId, (u64, TextureHandle)>,
}

pub(super) fn fill(ui: &Ui, rect: Rect, corner_radius: f32, color: Color32) {
	if corner_radius == 0. {
		ui.painter().rect_filled(rect.round_to_pixels(ui.pixels_per_point()), 0, color);
	} else {
		paint_rounded(ui, rect, corner_radius, None, color, None);
	}
}

pub(super) fn paint_rounded(ui: &Ui, rect: Rect, radius: f32, thickness: Option<f32>, color: Color32, texture: Option<(TextureId, Rect)>) {
	const SUBSAMPLES: usize = 8;
	let scale = ui.ctx().pixels_per_point();
	let rect = rect.round_to_pixels(scale);
	let (min, max) = (rect.min * scale, rect.max * scale);
	let (radius, thickness) = (radius * scale, thickness.map(|thickness| thickness * scale));
	if max.x <= min.x || max.y <= min.y {
		return;
	}

	let inside_rounded = |x: f32, y: f32, inset: f32| {
		let radius = (radius - inset).max(0.);
		let (left, top, right, bottom) = (min.x + inset, min.y + inset, max.x - inset, max.y - inset);
		if x < left || x > right || y < top || y > bottom {
			return false;
		}
		let dx = (left + radius - x).max(x - (right - radius)).max(0.);
		let dy = (top + radius - y).max(y - (bottom - radius)).max(0.);
		dx * dx + dy * dy <= radius * radius
	};
	let inside = |x: f32, y: f32| inside_rounded(x, y, 0.) && thickness.is_none_or(|thickness| !inside_rounded(x, y, thickness));

	let (texture_id, uv) = texture.unwrap_or((TextureId::default(), Rect::from_min_max(egui::epaint::WHITE_UV, egui::epaint::WHITE_UV)));
	let mut mesh = Mesh::with_texture(texture_id);
	let mut quad = |from: Pos2, to: Pos2, coverage: f32| {
		if coverage <= 0. || to.x <= from.x || to.y <= from.y {
			return;
		}
		let along = |point: Pos2| pos2(egui::emath::remap(point.x, min.x..=max.x, uv.x_range()), egui::emath::remap(point.y, min.y..=max.y, uv.y_range()));
		let quad_uv = Rect::from_min_max(along(from), along(to));
		mesh.add_rect_with_uv(Rect::from_min_max(from / scale, to / scale), quad_uv, color.gamma_multiply(coverage));
	};

	let corner = radius.max(thickness.unwrap_or(0.)).ceil().min(((max.x - min.x) / 2.).floor()).min(((max.y - min.y) / 2.).floor());
	let corner_pixels = corner as usize;
	for (origin_x, origin_y) in [(min.x, min.y), (max.x - corner, min.y), (min.x, max.y - corner), (max.x - corner, max.y - corner)] {
		for pixel_y in 0..corner_pixels {
			for pixel_x in 0..corner_pixels {
				let (x, y) = (origin_x + pixel_x as f32, origin_y + pixel_y as f32);
				let mut covered = 0;
				for sub_y in 0..SUBSAMPLES {
					for sub_x in 0..SUBSAMPLES {
						let sample = |sub: usize| (sub as f32 + 0.5) / SUBSAMPLES as f32;
						covered += usize::from(inside(x + sample(sub_x), y + sample(sub_y)));
					}
				}
				quad(pos2(x, y), pos2(x + 1., y + 1.), covered as f32 / (SUBSAMPLES * SUBSAMPLES) as f32);
			}
		}
	}
	match thickness {
		None => {
			quad(pos2(min.x + corner, min.y), pos2(max.x - corner, max.y), 1.);
			quad(pos2(min.x, min.y + corner), pos2(min.x + corner, max.y - corner), 1.);
			quad(pos2(max.x - corner, min.y + corner), pos2(max.x, max.y - corner), 1.);
		}
		Some(thickness) => {
			quad(pos2(min.x + corner, min.y), pos2(max.x - corner, min.y + thickness), 1.);
			quad(pos2(min.x + corner, max.y - thickness), pos2(max.x - corner, max.y), 1.);
			quad(pos2(min.x, min.y + corner), pos2(min.x + thickness, max.y - corner), 1.);
			quad(pos2(max.x - thickness, min.y + corner), pos2(max.x, max.y - corner), 1.);
		}
	}
	ui.painter().add(mesh);
}

pub(super) fn measure_name(ui: &Ui, text: &str, visuals: &TextVisuals) -> f32 {
	let job = text_label::job(text.to_string(), visuals.font_id.clone(), visuals.color);
	ui.ctx().fonts_mut(|fonts| fonts.layout_job(job)).size().x
}

pub(super) fn paint_name(ui: &Ui, rect: Rect, text: &str, visuals: &TextVisuals) {
	let width = rect.width();
	let shown = if measure_name(ui, text, visuals) <= width {
		text.to_string()
	} else {
		let boundaries: Vec<usize> = text.char_indices().map(|(index, _)| index).skip(1).collect();
		let fits = |end: usize| measure_name(ui, &format!("{}…", &text[..end]), visuals) <= width;
		let kept = boundaries.partition_point(|end| fits(*end));
		let end = if kept == 0 { boundaries.first().copied().unwrap_or(text.len()) } else { boundaries[kept - 1] };
		format!("{}…", &text[..end])
	};
	let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(text_label::job(shown, visuals.font_id.clone(), visuals.color)));
	let position = Align2::LEFT_CENTER.anchor_size(rect.left_center(), galley.size()).min;
	ui.painter().with_clip_rect(rect).galley(position, galley, visuals.color);
}

pub(super) fn paint_unsnapped(ui: &Ui, rect: Rect, color: Color32) {
	let scale = ui.ctx().pixels_per_point();
	let (left, right) = (rect.min.x * scale, rect.max.x * scale);
	let (inner_left, inner_right) = (left.ceil(), right.floor());
	let painter = ui.painter();
	let column = |from: f32, to: f32, coverage: f32| {
		if coverage > 0. {
			let rect = Rect::from_min_max(pos2(from / scale, rect.min.y), pos2(to / scale, rect.max.y));
			painter.rect_filled(rect, 0, color.gamma_multiply(coverage));
		}
	};
	if inner_left > inner_right {
		column(left.floor(), left.ceil(), right - left);
		return;
	}
	column(inner_left, inner_right, 1.);
	column(inner_left - 1., inner_left, inner_left - left);
	column(inner_right, inner_right + 1., right - inner_right);
}

pub(super) fn paint_tiled(ui: &Ui, rect: Rect, radius: f32, pattern: Pattern, tint: Color32) {
	let uv = Rect::from_min_size(Pos2::ZERO, rect.round_to_pixels(ui.pixels_per_point()).size() / pattern.size());
	paint_rounded(ui, rect, radius, None, tint, Some((pattern_texture(ui.ctx(), pattern), uv)));
}

pub(super) fn paint_stretched(ui: &Ui, rect: Rect, radius: f32, texture: TextureId) {
	paint_rounded(ui, rect, radius, None, Color32::WHITE, Some((texture, Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)))));
}

impl Textures {
	pub(super) fn stripes(&mut self, ui: &Ui, color: Color32) -> TextureId {
		let ctx = ui.ctx();
		let scale = ctx.pixels_per_point();
		if let Some((built_at, handle)) = &self.stripes
			&& *built_at == scale
		{
			return handle.id();
		}

		let Vec2 { x: width, y: height } = theme::style::<LayerRowStyle>(ui, &Classes::default(), WidgetState::Inactive).visibility;
		let (columns, rows) = ((width * scale).round() as usize, (height * scale).round() as usize);
		let root_half = std::f32::consts::FRAC_1_SQRT_2;
		let period = 6. * root_half;
		let stripe = 3. * root_half;
		let pixels = (0..columns * rows)
			.map(|index| {
				let (x, y) = (((index % columns) as f32 + 0.5) / scale, ((index / columns) as f32 + 0.5) / scale);
				let along = root_half * (width + height - x - y);
				let phase = along.rem_euclid(period);
				if (phase - stripe).abs() < 0.5 { color } else { Color32::TRANSPARENT }
			})
			.collect();
		let handle = ctx.load_texture("layers-stripes", ColorImage::new([columns, rows], pixels), TextureOptions::NEAREST);
		let id = handle.id();
		self.stripes = Some((scale, handle));
		id
	}

	pub(super) fn thumbnail(&mut self, ctx: &Context, cx: &Cx, id: NodeId) -> Option<TextureId> {
		let thumbnail = cx.stores.node_graph.layer_thumbnails.get(&id)?;
		let image = || ColorImage::from_rgba_unmultiplied([thumbnail.width as usize, thumbnail.height as usize], &thumbnail.rgba);
		let (generation, handle) = self
			.thumbnails
			.entry(id)
			.or_insert_with(|| (thumbnail.generation, ctx.load_texture(format!("layer-thumbnail-{}", id.0), image(), TextureOptions::LINEAR)));
		if *generation != thumbnail.generation {
			*generation = thumbnail.generation;
			handle.set(image(), TextureOptions::LINEAR);
		}
		Some(handle.id())
	}
}
