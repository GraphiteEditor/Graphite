use super::SECTION_GAP;
use super::wires::wire_size;
use crate::components::widgets::labels::text_label;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Color32, CornerRadius, Frame, Margin, Stroke, Ui, Vec2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{NodeSection, SectionWire};

const WIRE_CENTER: f32 = 1. + 4. + 16. / 2.;
const MARGIN_X: f32 = 4.;
const CORNER_RADIUS: u8 = 4;
const BOTTOM_CORNERS: CornerRadius = CornerRadius {
	nw: 0,
	ne: 0,
	sw: CORNER_RADIUS,
	se: CORNER_RADIUS,
};
const HEADER_HEIGHT: f32 = 24.;
const ICON_SLOT: f32 = 24.;
const DRAG_GRIP_WIDTH: f32 = 4. + 8. + 4.;
const BODY_PADDING_X: f32 = 7.;
const CHAIN_SECTION_INDENT: f32 = 8.;
const CONTENT_WIRE_INDENT: f32 = 20.;
const WIRE_CORNER_RADIUS: f32 = 4.;
const NAME_FADE: f32 = 12.;
const REFERENCE_PADDING_LEFT: f32 = WIRE_CENTER - 16. / 2.;
const REFERENCE_ROW_HEIGHT: f32 = 24.;

const CHAIN_WIRE: &str = "chain-wire";
const CHAIN_WIRE_LIST: &str = "chain-wire-list";
const OUTPUT_WIRE_LIST: &str = "output-wire-list";
const CONTENT_WIRE: &str = "content-wire";
const CONTENT_WIRE_LIST: &str = "content-wire-list";
const CONTENT_WIRE_CONTINUES: &str = "content-wire-continues";

#[derive(Clone, Copy, Debug)]
pub(crate) struct WireStyle {
	pub width: f32,
	pub line: f32,
	pub double: bool,
	pub corner_radius: f32,
	pub color: Color32,
}

#[derive(Clone, Debug)]
pub(crate) struct NodeSectionStyle {
	pub margin: Margin,
	pub gap: f32,
	pub padding_left: f32,
	pub corner_radius: CornerRadius,
	pub outline: Stroke,
	pub wire_center: f32,
	pub header_height: f32,
	pub icon_slot: Vec2,
	pub icon_tint: Color32,
	pub expand_arrow: Vec2,
	pub name_margin: f32,
	pub name_height: f32,
	pub progress_margin: f32,
	pub drag_grip: Vec2,
	pub drag_grip_dots_offset: Vec2,
	pub drag_grip_dots_size: Vec2,
	pub body: Frame,
	pub first_row_margin: f32,
	pub last_row_margin: f32,
	pub parameter_name_fade: f32,
	pub chain_sections: Frame,
	pub chain_wire: WireStyle,
	pub output_wire: WireStyle,
	pub content_wire: WireStyle,
	pub content_wire_background: Option<Color32>,
	pub reference_row_height: f32,
	pub reference_button_padding: f32,
}

impl WidgetStyle for NodeSectionStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> NodeSectionStyle {
	cascade(|class| args.classes.has_class(class), args.state == WidgetState::Hovered)
}

fn cascade(has: impl Fn(&str) -> bool, hovered: bool) -> NodeSectionStyle {
	let wire = |list: bool| {
		let (width, line) = wire_size(list);
		WireStyle {
			width,
			line,
			double: list,
			corner_radius: WIRE_CORNER_RADIUS,
			color: Color32::TRANSPARENT,
		}
	};
	let chain_wire = has(CHAIN_WIRE);
	let chain_padding = CHAIN_SECTION_INDENT as i8 - 1;
	NodeSectionStyle {
		margin: Margin::symmetric(MARGIN_X as i8, 0),
		gap: SECTION_GAP,
		padding_left: if has(CONTENT_WIRE) { CONTENT_WIRE_INDENT } else { 0. },
		corner_radius: CornerRadius::same(CORNER_RADIUS),
		outline: Stroke::new(1., if hovered { COLOR_4_DIMGRAY } else { COLOR_2_MILDBLACK }),
		wire_center: WIRE_CENTER,
		header_height: HEADER_HEIGHT,
		icon_slot: Vec2::splat(ICON_SLOT),
		icon_tint: COLOR_E_NEARWHITE,
		expand_arrow: Vec2::splat(8.),
		name_margin: 4.,
		name_height: text_label::LINE_HEIGHT,
		progress_margin: 16.,
		drag_grip: vec2(DRAG_GRIP_WIDTH, HEADER_HEIGHT),
		drag_grip_dots_offset: vec2(6., 8.),
		drag_grip_dots_size: vec2(8., 24.),
		body: Frame::new()
			.fill(COLOR_3_DARKGRAY)
			.corner_radius(if chain_wire { CornerRadius::ZERO } else { BOTTOM_CORNERS })
			.inner_margin(Margin::symmetric(BODY_PADDING_X as i8, 0))
			.outer_margin(Margin {
				left: 1,
				right: 1,
				top: 0,
				bottom: if chain_wire { 0 } else { 1 },
			}),
		first_row_margin: 4.,
		last_row_margin: 4. - 1.,
		parameter_name_fade: NAME_FADE,
		chain_sections: Frame::new()
			.fill(COLOR_3_DARKGRAY)
			.corner_radius(BOTTOM_CORNERS)
			.inner_margin(Margin {
				left: chain_padding,
				right: 0,
				top: 0,
				bottom: chain_padding,
			})
			.outer_margin(Margin { left: 1, right: 1, top: 0, bottom: 1 }),
		chain_wire: wire(has(CHAIN_WIRE_LIST)),
		output_wire: wire(has(OUTPUT_WIRE_LIST)),
		content_wire: wire(has(CONTENT_WIRE_LIST)),
		content_wire_background: has(CONTENT_WIRE_CONTINUES).then_some(COLOR_3_DARKGRAY),
		reference_row_height: REFERENCE_ROW_HEIGHT,
		reference_button_padding: REFERENCE_PADDING_LEFT,
	}
}

pub(super) fn section_style(ui: &Ui, section: &NodeSection, state: WidgetState) -> NodeSectionStyle {
	let list = |wire: Option<SectionWire>| wire.is_some_and(|wire| wire.is_list);
	let classes = Classes::default()
		.with_class_if(CHAIN_WIRE, section.chain_wire.is_some())
		.with_class_if(CHAIN_WIRE_LIST, list(section.chain_wire))
		.with_class_if(OUTPUT_WIRE_LIST, list(section.output_wire))
		.with_class_if(CONTENT_WIRE, section.content_wire.is_some())
		.with_class_if(CONTENT_WIRE_LIST, list(section.content_wire))
		.with_class_if(CONTENT_WIRE_CONTINUES, section.content_wire_continues);
	let mut style = theme::style::<NodeSectionStyle>(ui, &classes, state);
	for (wire, look) in [
		(section.chain_wire, &mut style.chain_wire),
		(section.output_wire, &mut style.output_wire),
		(section.content_wire, &mut style.content_wire),
	] {
		if let Some(wire) = wire {
			look.color = data_colors(wire.data_type).1;
		}
	}
	style
}

#[cfg(test)]
mod tests {
	use super::*;

	fn classed(classes: &[&str]) -> NodeSectionStyle {
		cascade(|class| classes.contains(&class), false)
	}

	#[test]
	fn a_body_above_a_chain_runs_into_the_chains_frame() {
		let body = classed(&[CHAIN_WIRE]).body;
		assert_eq!((body.corner_radius, body.outer_margin.bottom), (CornerRadius::ZERO, 0));
		let body = classed(&[]).body;
		assert_eq!((body.corner_radius, body.outer_margin.bottom), (BOTTOM_CORNERS, 1));
	}

	#[test]
	fn each_wire_is_doubled_by_its_own_list_class() {
		let size = |wire: WireStyle| (wire.width, wire.line, wire.double);
		let style = classed(&[CHAIN_WIRE, CHAIN_WIRE_LIST]);
		assert_eq!(size(style.chain_wire), (4., 1., true));
		assert_eq!(size(style.output_wire), (2., 2., false));
		assert_eq!(size(style.content_wire), (2., 2., false));
	}
}
