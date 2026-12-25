use crate::components::editor::TooltipExt;
use crate::components::layout::flex::FlexItem;
use crate::icons::{self, ICON_EXPAND_COLLAPSE_ARROW, ICON_EXPAND_COLLAPSE_ARROW_DISABLED, ICON_EXPAND_COLLAPSE_ARROW_HOVER, IconData, IconFill, UiIcons};
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::emath::GuiRounding;
use egui::epaint::Vertex;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Color32, Id, Mesh, Painter, Rect, Response, Role, Sense, Shape, Ui, Vec2, Widget, WidgetInfo, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::IconLabel as Props;

const DISABLED: &str = "disabled";

#[derive(Clone, Debug)]
pub(crate) struct IconLabelStyle {
	pub tint: Color32,
}

impl WidgetStyle for IconLabelStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> IconLabelStyle {
	IconLabelStyle {
		tint: if args.classes.has_class(DISABLED) { COLOR_8_UPPERGRAY } else { COLOR_E_NEARWHITE },
	}
}

pub(crate) fn icon_size(name: &str) -> f32 {
	icons::icon(name).map_or(24., |icon| icon.size as f32)
}

pub(crate) fn flex(_ui: &Ui, label: &Props) -> FlexItem {
	FlexItem::fixed(icon_size(&label.icon))
}

pub(crate) fn height(_ui: &Ui, label: &Props, widget_height: f32) -> f32 {
	icon_size(&label.icon).min(widget_height)
}

pub(crate) struct IconLabel<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> IconLabel<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}
}

impl Widget for IconLabel<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props: label } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let classes = Classes::default().with_class_if(DISABLED, label.disabled);
		let style = theme::style::<IconLabelStyle>(ui, &classes, WidgetState::Noninteractive);
		paint(ui, &label.icon, rect, style.tint, label.disabled);

		let response = ui.interact(rect, id, Sense::hover());
		response.widget_info(|| WidgetInfo::labeled(Role::Image, !label.disabled, &label.tooltip_label));
		response.on_hover_tooltip(|| TooltipContent::new(&label.tooltip_label, &label.tooltip_description, &label.tooltip_shortcut))
	}
}

pub(crate) fn paint(ui: &Ui, name: &str, rect: Rect, tint: Color32, disabled: bool) {
	paint_classed(ui, name, rect, tint, disabled, true);
}

pub(crate) fn paint_classed(ui: &Ui, name: &str, rect: Rect, tint: Color32, disabled: bool, classes: bool) {
	let Some(icon) = icons::icon(name) else {
		tracing::warn!("Icon \"{name}\" does not exist.");
		return;
	};
	let size = icon.size as f32;
	let icon_rect = Rect::from_center_size(rect.center(), vec2(size, size));
	let (fill, color) = fill(icon, tint, disabled, classes);
	paint_sized(ui.painter(), icon.svg, icon_rect, fill, color, 0);
}

pub(crate) fn fill(icon: IconData, tint: Color32, disabled: bool, classes: bool) -> (IconFill, Color32) {
	match (classes, disabled && icon.fully_classed) {
		_ if icon.own_fill => (IconFill::Tintable, Color32::WHITE),
		(true, true) => (IconFill::Classes(Color32::WHITE), Color32::WHITE.gamma_multiply(0.5)),
		(true, false) => (IconFill::Classes(tint.to_opaque()), Color32::from_white_alpha(tint.a())),
		(false, _) => (IconFill::Tintable, tint),
	}
}

pub(crate) fn paint_sized(painter: &Painter, svg: &'static [u8], rect: Rect, fill: IconFill, color: Color32, quarter_turns: usize) {
	let pixels_per_point = painter.pixels_per_point();
	let pixels = (rect.size() * pixels_per_point).round().max(Vec2::splat(1.));
	let Some(texture) = painter.ctx().plugin_or_default::<UiIcons>().lock().texture(painter.ctx(), svg, pixels.x as u32, pixels.y as u32, fill) else {
		return;
	};

	let rect = Rect::from_min_size(rect.min.round_to_pixels(pixels_per_point), pixels / pixels_per_point);

	let uvs = [pos2(0., 0.), pos2(1., 0.), pos2(1., 1.), pos2(0., 1.)];
	let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
	let mut mesh = Mesh::with_texture(texture);
	for (index, pos) in corners.into_iter().enumerate() {
		let uv = uvs[(index + 4 - quarter_turns % 4) % 4];
		mesh.vertices.push(Vertex { pos, uv, color });
	}
	mesh.indices.extend([0, 1, 2, 0, 2, 3]);
	painter.add(Shape::mesh(mesh));
}

pub(crate) fn paint_expand_arrow(painter: &Painter, rect: Rect, enabled: bool, hovered: bool, expanded: bool) {
	let svg = if !enabled {
		ICON_EXPAND_COLLAPSE_ARROW_DISABLED
	} else if hovered {
		ICON_EXPAND_COLLAPSE_ARROW_HOVER
	} else {
		ICON_EXPAND_COLLAPSE_ARROW
	};
	paint_sized(painter, svg, rect, IconFill::Own, Color32::WHITE, usize::from(expanded));
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_disabled_icon_fades_only_when_fully_classed() {
		let icon = |fully_classed| IconData {
			svg: b"",
			size: 16,
			fully_classed,
			own_fill: false,
		};
		assert_eq!(fill(icon(true), COLOR_8_UPPERGRAY, true, true).1, Color32::WHITE.gamma_multiply(0.5));
		assert_eq!(fill(icon(false), COLOR_8_UPPERGRAY, true, true).1, Color32::WHITE);
	}
}
