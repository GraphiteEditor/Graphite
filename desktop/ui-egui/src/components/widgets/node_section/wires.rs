use super::style::WireStyle;
use egui::epaint::CornerRadiusF32;
use egui::{Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2, pos2};

pub(super) fn wire_size(list: bool) -> (f32, f32) {
	if list { (4., 1.) } else { (2., 2.) }
}

pub(super) fn paint_vertical_wire(ui: &Ui, wire: WireStyle, center: f32, top: f32, bottom: f32) {
	let x = center - wire.width / 2.;
	ui.painter().rect_filled(Rect::from_min_max(pos2(x, top), pos2(x + wire.line, bottom)), 0, wire.color);
	if wire.double {
		ui.painter()
			.rect_filled(Rect::from_min_max(pos2(x + wire.width - wire.line, top), pos2(x + wire.width, bottom)), 0, wire.color);
	}
}

pub(super) fn paint_turning_wire(ui: &Ui, wire: WireStyle, corner: Pos2, end: Pos2, background: Option<Color32>) {
	let outer = Rect::from_min_max(corner - Vec2::splat(wire.width / 2.), end);
	if let Some(background) = background {
		ui.painter().rect_filled(
			outer,
			CornerRadius {
				nw: wire.corner_radius as u8,
				..Default::default()
			},
			background,
		);
	}
	paint_corner_wire(ui, outer, wire.line, wire.corner_radius, wire.color);
	if wire.double {
		let inner = Rect::from_min_max(corner + Vec2::splat(wire.width / 2. - 1.), end);
		paint_corner_wire(ui, inner, wire.line, (wire.corner_radius - wire.width + 1.).max(0.), wire.color);
	}
}

fn paint_corner_wire(ui: &Ui, rect: Rect, line: f32, radius: f32, color: Color32) {
	let bordered = Rect::from_min_max(rect.min, rect.max + Vec2::splat(line + 2.));
	let corners = CornerRadiusF32 { nw: radius, ..CornerRadiusF32::ZERO };
	ui.painter().with_clip_rect(rect).rect_stroke(bordered, corners, Stroke::new(line, color), StrokeKind::Inside);
}
