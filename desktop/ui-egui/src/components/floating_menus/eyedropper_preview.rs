use crate::theme::{self, COLOR_0_BLACK, with_alpha};
use egui::class::Classes;
use egui::epaint::{Mesh, RectShape, Shadow};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Color32, ColorImage, Id, LayerId, Order, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2};
use graphite_editor::consts::EYEDROPPER_PREVIEW_AREA_RESOLUTION;
use graphite_editor::messages::frontend::utility_types::EyedropperPreviewImage;
use std::f32::consts::TAU;

const ZOOM_WINDOW_DIMENSIONS_EXPANDED: f32 = 110.;
const UPSCALE_FACTOR: f32 = ZOOM_WINDOW_DIMENSIONS_EXPANDED / EYEDROPPER_PREVIEW_AREA_RESOLUTION as f32;

const RING_PADDING: f32 = 16.;
const RING_BORDER: f32 = 8.;
const CIRCLE_SEGMENTS: u32 = 96;
const SHADOW_BLUR: f32 = 12.;
const SHADOW_OPACITY: f32 = 0.25;
const OUTLINE_OPACITY: f32 = 0.5;
const PIXEL_OUTLINE_WIDTH: f32 = 2.;

#[derive(Clone, Debug)]
pub(crate) struct EyedropperPreviewStyle {
	pub zoom_window_size: f32,
	pub pixel_size: f32,
	pub ring_padding: f32,
	pub ring_border: f32,
	pub shadow: Shadow,
	pub outline: Stroke,
	pub pixel_outline: Stroke,
}

impl WidgetStyle for EyedropperPreviewStyle {}

pub(crate) fn style(_: &StyleArgs<'_>) -> EyedropperPreviewStyle {
	EyedropperPreviewStyle {
		zoom_window_size: ZOOM_WINDOW_DIMENSIONS_EXPANDED,
		pixel_size: UPSCALE_FACTOR,
		ring_padding: RING_PADDING,
		ring_border: RING_BORDER,
		shadow: Shadow {
			offset: [0, 0],
			blur: SHADOW_BLUR as u8,
			spread: 0,
			color: with_alpha(Color32::BLACK, SHADOW_OPACITY),
		},
		outline: Stroke::new(1., with_alpha(Color32::WHITE, OUTLINE_OPACITY)),
		pixel_outline: Stroke::new(PIXEL_OUTLINE_WIDTH, COLOR_0_BLACK),
	}
}

pub(crate) struct EyedropperPreviewProps<'a> {
	pub image: Option<&'a EyedropperPreviewImage>,
	pub color_choice: Color32,
	pub primary_color: Color32,
	pub secondary_color: Color32,
	pub position: Pos2,
}

pub(crate) fn show(ui: &Ui, id: Id, props: &EyedropperPreviewProps) {
	let style = theme::style::<EyedropperPreviewStyle>(ui, &Classes::default(), WidgetState::Noninteractive);
	let painter = &ui.ctx().layer_painter(LayerId::new(Order::Foreground, id.with("eyedropper_preview")));
	let center = props.position;
	let radius = style.zoom_window_size / 2. + style.ring_padding + style.ring_border;

	let ring_rect = Rect::from_center_size(center, Vec2::splat(2. * radius));
	painter.add(style.shadow.as_shape(ring_rect, radius as u8));
	painter.circle_stroke(center, radius, style.outline);

	painter.circle_filled(center, radius - 1., props.color_choice);
	paint_half_ring(painter, center, radius, style.ring_border, 0.5, props.primary_color);
	paint_half_ring(painter, center, radius, style.ring_border, 0., props.secondary_color);

	let canvas_radius = style.zoom_window_size / 2.;
	if let Some(texture) = preview_texture(ui, id, props.image) {
		paint_canvas(painter, center, canvas_radius, &texture);
	}

	paint_inset_shadow(painter, center, canvas_radius, style.shadow);
	painter.circle_stroke(center, canvas_radius - 1., style.outline);

	let outline_width = style.pixel_outline.width;
	let box_size = style.pixel_size - outline_width + 2. * outline_width;
	let pixel_outline = Rect::from_center_size(center - vec2(0., outline_width / 2.), Vec2::splat(box_size));
	painter.rect_stroke(pixel_outline, 0, style.pixel_outline, StrokeKind::Inside);
}

fn paint_half_ring(painter: &Painter, center: Pos2, radius: f32, border: f32, start_turn: f32, color: Color32) {
	let inner = radius - border;
	let feather = 0.5 / painter.pixels_per_point();
	let segments = CIRCLE_SEGMENTS / 2;
	let mut mesh = Mesh::default();
	for segment in 0..=segments {
		let direction = Vec2::angled((start_turn + 0.5 * segment as f32 / segments as f32) * TAU);
		mesh.colored_vertex(center + direction * (radius + feather), Color32::TRANSPARENT);
		mesh.colored_vertex(center + direction * (radius - feather), color);
		mesh.colored_vertex(center + direction * (inner + feather), color);
		mesh.colored_vertex(center + direction * (inner - feather), Color32::TRANSPARENT);
		if segment > 0 {
			let current = 4 * segment;
			let previous = current - 4;
			for band in 0..3 {
				mesh.add_triangle(previous + band, previous + band + 1, current + band);
				mesh.add_triangle(previous + band + 1, current + band + 1, current + band);
			}
		}
	}
	painter.add(Shape::mesh(mesh));
}

fn preview_texture(ui: &Ui, id: Id, image: Option<&EyedropperPreviewImage>) -> Option<TextureHandle> {
	let texture_id = id.with("texture");
	let mut texture: Option<TextureHandle> = ui.data(|data| data.get_temp(texture_id)).flatten();

	if let Some(image) = image.filter(|image| image.data.len() == (image.width * image.height * 4) as usize) {
		let pixels = ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.data);
		match &mut texture {
			Some(texture) => texture.set(pixels, TextureOptions::NEAREST),
			None => texture = Some(ui.ctx().load_texture("eyedropper-preview", pixels, TextureOptions::NEAREST)),
		}
		ui.data_mut(|data| data.insert_temp(texture_id, texture.clone()));
	}

	texture
}

fn paint_canvas(painter: &Painter, center: Pos2, radius: f32, texture: &TextureHandle) {
	let rect = Rect::from_center_size(center, Vec2::splat(2. * radius));
	let uv = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
	painter.add(RectShape::filled(rect, radius as u8, Color32::WHITE).with_texture(texture.id(), uv).with_round_to_pixels(false));
}

fn paint_inset_shadow(painter: &Painter, center: Pos2, radius: f32, shadow: Shadow) {
	let edge = shadow.color.gamma_multiply(0.5);
	let mut mesh = Mesh::default();
	for segment in 0..=CIRCLE_SEGMENTS {
		let direction = Vec2::angled(segment as f32 / CIRCLE_SEGMENTS as f32 * TAU);
		mesh.colored_vertex(center + direction * radius, edge);
		mesh.colored_vertex(center + direction * (radius - shadow.blur as f32 / 2.), Color32::TRANSPARENT);
		if segment > 0 {
			let current = 2 * segment;
			let previous = current - 2;
			mesh.add_triangle(previous, previous + 1, current);
			mesh.add_triangle(previous + 1, current + 1, current);
		}
	}
	painter.add(Shape::mesh(mesh));
}
