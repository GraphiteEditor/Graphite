use super::header::show_header;
use super::rows::show_parameter_row;
use super::style::{NodeSectionStyle, section_style};
use super::wires::paint_turning_wire;
use super::{contains_pointer, show_section, takes_hover};
use crate::components::editor::Cx;
use egui::widget_style::WidgetState;
use egui::{Id, Rect, Shape, StrokeKind, Ui, pos2};
use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutGroup, LayoutTarget, NodeSection};

#[allow(clippy::too_many_arguments)]
pub(super) fn show_contents(ui: &mut Ui, cx: &mut Cx, section: &NodeSection, style: &NodeSectionStyle, target: LayoutTarget, id: Id, left: f32, right: f32, top: f32, reorderable: bool) -> f32 {
	let expandable = !section.layout.0.is_empty();
	let expanded = section.expanded && expandable;

	let header = Rect::from_min_max(pos2(left, top), pos2(right, top + style.header_height));
	let mut bottom = header.max.y;
	let mut body = None;
	let mut nested = Vec::new();
	let mut chain = None;
	let mut outline_slot = None;

	if expanded {
		let body_left = left + style.body.outer_margin.leftf();
		let body_right = right - style.body.outer_margin.rightf();
		let content_left = body_left + style.body.inner_margin.leftf();
		let content_right = body_right - style.body.inner_margin.rightf();
		let background = ui.painter().add(Shape::Noop);

		let children: Vec<&LayoutGroup> = section
			.layout
			.0
			.iter()
			.filter(|group| match group {
				LayoutGroup::Row(_) => true,
				LayoutGroup::NodeSection(nested) => nested.output_wire.is_none(),
				_ => false,
			})
			.collect();

		let mut y = bottom;
		let mut last_content_bottom = header.max.y;
		let mut previous_was_section = false;
		let mut chain_input = None;
		for (index, group) in children.iter().enumerate() {
			match group {
				LayoutGroup::Row(row) => {
					if index == 0 {
						y += style.first_row_margin;
					}
					let (height, anchor) = show_parameter_row(ui, cx, &row.widgets, content_left, content_right, y, target, style.parameter_name_fade);
					chain_input = anchor.or(chain_input);
					y += height;
					last_content_bottom = y;
					if index + 1 == children.len() {
						y += style.last_row_margin;
					}
					previous_was_section = false;
				}
				LayoutGroup::NodeSection(nested_section) => {
					if previous_was_section {
						y += style.gap;
					}
					let height = show_section(
						ui,
						cx,
						nested_section,
						target,
						id,
						content_left + style.margin.leftf(),
						content_right - style.margin.rightf(),
						y,
						Some(last_content_bottom),
						true,
					);
					nested.push(Rect::from_min_max(
						pos2(content_left + style.margin.leftf(), y),
						pos2(content_right - style.margin.rightf(), y + height),
					));
					y += height;
					last_content_bottom = y;
					previous_was_section = true;
				}
				_ => {}
			}
		}

		let body_rect = Rect::from_min_max(pos2(body_left, bottom), pos2(body_right, y));
		ui.painter().set(background, Shape::rect_filled(body_rect, style.body.corner_radius, style.body.fill));
		body = Some(body_rect);
		bottom = y + style.body.outer_margin.bottomf();

		let chain_sections: Vec<&NodeSection> = section
			.layout
			.0
			.iter()
			.filter_map(|group| match group {
				LayoutGroup::NodeSection(chain_section) if chain_section.output_wire.is_some() => Some(chain_section),
				_ => None,
			})
			.collect();
		let chain_frame = style.chain_sections;
		let chain_left = left + chain_frame.total_margin().left;
		if !chain_sections.is_empty() {
			let chain_top = bottom;
			let background = ui.painter().add(Shape::Noop);
			outline_slot = Some(ui.painter().add(Shape::Noop));
			let mut y = chain_top;
			let mut above = last_content_bottom;
			for (index, chain_section) in chain_sections.into_iter().enumerate() {
				if index > 0 {
					y += style.gap;
				}
				let height = show_section(ui, cx, chain_section, target, id, chain_left, right, y, Some(above), index > 0);
				y += height;
				above = y;
			}
			y += chain_frame.inner_margin.bottomf();
			let chain_rect = Rect::from_min_max(pos2(left + chain_frame.outer_margin.leftf(), chain_top), pos2(right - chain_frame.outer_margin.rightf(), y));
			ui.painter().set(background, Shape::rect_filled(chain_rect, chain_frame.corner_radius, chain_frame.fill));
			chain = Some(chain_rect);
			bottom = y + chain_frame.outer_margin.bottomf();
		}

		if section.chain_wire.is_some()
			&& let Some(anchor) = chain_input
		{
			paint_turning_wire(ui, style.chain_wire, pos2(chain_left + style.wire_center, anchor.center().y), pos2(anchor.min.x, body_rect.max.y), None);
		}
	}

	let section_rect = Rect::from_min_max(pos2(left, top), pos2(right, bottom));

	let header_hovered = contains_pointer(ui, target, header);
	let own_part_hovered = header_hovered || body.is_some_and(|body| contains_pointer(ui, target, body));
	let nested_hovered = nested.iter().any(|rect| takes_hover(ui, target, *rect));
	let highlighted = own_part_hovered && !nested_hovered;
	let buttons_shown = contains_pointer(ui, target, section_rect) && !chain.is_some_and(|chain| takes_hover(ui, target, chain));

	show_header(
		ui,
		cx,
		section,
		style,
		target,
		id,
		header,
		expandable,
		expanded,
		highlighted,
		header_hovered,
		buttons_shown,
		reorderable,
	);

	let state = if highlighted { WidgetState::Hovered } else { WidgetState::Inactive };
	let outline = Shape::rect_stroke(section_rect, style.corner_radius, section_style(ui, section, state).outline, StrokeKind::Inside);
	match outline_slot {
		Some(slot) => {
			ui.painter().with_clip_rect(Rect::from_min_max(header.left_bottom(), section_rect.max)).set(slot, outline.clone());
			ui.painter().with_clip_rect(header).add(outline);
		}
		None => {
			ui.painter().add(outline);
		}
	}

	bottom - top
}
