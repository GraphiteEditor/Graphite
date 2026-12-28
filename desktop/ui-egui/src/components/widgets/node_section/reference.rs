use super::pointer_events;
use super::style::{NodeSectionStyle, section_style};
use super::wires::{paint_turning_wire, paint_vertical_wire};
use crate::components::editor::Cx;
use crate::components::layout::flex::{self, FlexItem};
use crate::components::layout::place;
use crate::components::widgets::buttons::text_button::{self, TextButtonShape};
use crate::components::widgets::widget_layout::SpanStyle;
use crate::components::widgets::widget_span::{self, WidgetRef};
use egui::widget_style::WidgetState;
use egui::{Id, Rect, Response, StrokeKind, Ui, pos2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutGroup, LayoutTarget, NodeSection, Widget, WidgetInstance};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::TextButton;
use serde_json::json;

#[allow(clippy::too_many_arguments)]
pub(super) fn show_reference(ui: &mut Ui, cx: &mut Cx, section: &NodeSection, style: &NodeSectionStyle, target: LayoutTarget, left: f32, right: f32, top: f32) -> f32 {
	let indent = style.padding_left;

	let mut y = top;
	for group in &section.layout.0 {
		if let LayoutGroup::Row(row) = group {
			show_reference_row(ui, cx, section, style, &row.widgets, left + indent, right, y, target);
			y += style.reference_row_height;
		}
	}

	if section.content_wire.is_some() {
		if section.content_wire_continues {
			paint_vertical_wire(ui, style.content_wire, left + style.wire_center, top - style.gap, y);
		}
		paint_turning_wire(
			ui,
			style.content_wire,
			pos2(left + style.wire_center, (top + y) / 2.),
			pos2(left + indent, y),
			style.content_wire_background,
		);
	}

	y - top
}

#[allow(clippy::too_many_arguments)]
fn show_reference_row(ui: &mut Ui, cx: &mut Cx, section: &NodeSection, look: &NodeSectionStyle, widgets: &[WidgetInstance], left: f32, right: f32, top: f32, target: LayoutTarget) {
	let style = SpanStyle {
		row_height: look.reference_row_height,
		..SpanStyle::default()
	};
	let shape = TextButtonShape {
		padding_left: look.reference_button_padding,
		transparent: true,
		interactive: pointer_events(ui, target),
		..Default::default()
	};
	let items: Vec<FlexItem> = widgets
		.iter()
		.enumerate()
		.map(|(index, instance)| {
			let mut item = match &*instance.widget {
				Widget::TextButton(button) => FlexItem::hug(text_button::natural_width(ui, button, shape)),
				_ => widget_span::flex_item(ui, instance),
			};
			if index > 0 {
				item.margin_left = widget_span::sibling_margin(&widgets[index - 1].widget, &instance.widget, style);
			}
			item
		})
		.collect();
	for (instance, (x, width)) in widgets.iter().zip(flex::place(&items, right - left)) {
		let rect = Rect::from_min_size(pos2(left + x, top), vec2(width, look.reference_row_height));
		match &*instance.widget {
			Widget::TextButton(button) => {
				let response = place(ui, rect, |ui| show_reference_button(ui, section, widget_span::widget_id(target, instance), button, shape));
				if response.clicked() && !button.disabled {
					WidgetRef::new(target, instance).commit_and_update(cx, json!([]), true);
				}
			}
			_ => widget_span::show_in_slot(ui, cx, instance, rect, target, style),
		}
	}
}

fn show_reference_button(ui: &mut Ui, section: &NodeSection, id: Id, button: &TextButton, shape: TextButtonShape) -> Response {
	let output = text_button::TextButton::new(id, button).shape(shape).show(ui);

	let hovered = shape.interactive && output.response.hovered() && !button.disabled;
	let state = if hovered { WidgetState::Hovered } else { WidgetState::Inactive };
	ui.painter()
		.rect_stroke(ui.max_rect(), shape.corner_radius, section_style(ui, section, state).outline, StrokeKind::Inside);
	output.response
}
