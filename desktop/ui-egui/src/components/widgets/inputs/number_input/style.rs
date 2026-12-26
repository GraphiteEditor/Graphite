use super::state::RangeSliderClickDragState;
use super::{IncrementDirection, Instance};
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Color32, CornerRadius, Frame, Margin, Stroke, Ui, Vec2, vec2};

const ARROW_RADIUS: f32 = 3.;
const ARROW_INSET: i8 = 6;
const ARROW_INNER_PADDING: i8 = 7;
const ARROW_BACKGROUND: Color32 = Color32::from_rgb(0x19, 0x19, 0x19);
const ARROW_BACKGROUND_HOVER: Color32 = Color32::from_rgb(0x50, 0x50, 0x50);
const ARROW_TRIANGLE: Color32 = Color32::from_rgb(0xef, 0xef, 0xef);
const ARROW_TRIANGLE_DIMMED: Color32 = Color32::from_rgb(0x90, 0x90, 0x90);

const SLIDER_THUMB_WIDTH: f32 = 4.;

const DISABLED: &str = "disabled";
const MARK_ACTIVE: &str = "mark-active";
const LEFT: &str = "left";
const RIGHT: &str = "right";
const DECIDING: &str = "deciding";

#[derive(Clone, Debug)]
pub(crate) struct NumberInputStyle {
	pub text: Option<Color32>,
	pub marked_digit: Option<Color32>,
	pub underline: Stroke,
	pub underline_offset: f32,
	pub arrow: Frame,
	pub arrow_align: Align2,
	pub triangle_size: Vec2,
	pub triangle_fill: Color32,
	pub thumb: Frame,
	pub thumb_width: f32,
	pub progress: Frame,
}

impl WidgetStyle for NumberInputStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> NumberInputStyle {
	cascade(|class| args.classes.has_class(class), args.state == WidgetState::Hovered)
}

fn cascade(has: impl Fn(&str) -> bool, hovered: bool) -> NumberInputStyle {
	let mark_active = has(MARK_ACTIVE);
	let (underline, underline_offset) = if mark_active {
		(Stroke::new(3., COLOR_E_NEARWHITE), 1.)
	} else {
		(Stroke::new(1., COLOR_8_UPPERGRAY), 2.)
	};
	let (arrow_fill, triangle_fill) = if hovered {
		(ARROW_BACKGROUND_HOVER, COLOR_F_WHITE)
	} else if mark_active {
		(ARROW_BACKGROUND, ARROW_TRIANGLE_DIMMED)
	} else {
		(ARROW_BACKGROUND, ARROW_TRIANGLE)
	};
	let (left, right, arrow_align) = if has(RIGHT) {
		(ARROW_INNER_PADDING, ARROW_INSET, Align2::RIGHT_CENTER)
	} else {
		(ARROW_INSET, ARROW_INNER_PADDING, Align2::LEFT_CENTER)
	};
	let thumb_fill = if has(DECIDING) {
		COLOR_6_LOWERGRAY
	} else if has(DISABLED) {
		COLOR_4_DIMGRAY
	} else if hovered {
		COLOR_6_LOWERGRAY
	} else {
		COLOR_5_DULLGRAY
	};
	let progress_fill = if hovered { COLOR_3_DARKGRAY } else { COLOR_2_MILDBLACK };
	NumberInputStyle {
		text: mark_active.then_some(COLOR_8_UPPERGRAY),
		marked_digit: mark_active.then_some(COLOR_E_NEARWHITE),
		underline,
		underline_offset,
		arrow: Frame::new().fill(arrow_fill).corner_radius(2).inner_margin(Margin { left, right, top: 0, bottom: 0 }),
		arrow_align,
		triangle_size: vec2(ARROW_RADIUS, 2. * ARROW_RADIUS),
		triangle_fill,
		thumb: Frame::new().fill(thumb_fill).corner_radius(2).outer_margin(Margin::symmetric(0, 1)),
		thumb_width: SLIDER_THUMB_WIDTH,
		progress: Frame::new()
			.fill(progress_fill)
			.corner_radius(CornerRadius { nw: 1, sw: 1, ne: 0, se: 0 })
			.outer_margin(Margin::same(2)),
	}
}

impl Instance<'_> {
	fn classes(&self) -> Classes {
		Classes::default()
			.with_class_if(DISABLED, self.props.disabled)
			.with_class_if(MARK_ACTIVE, self.mark_active())
			.with_class_if(DECIDING, self.state.range_slider_click_drag_state == RangeSliderClickDragState::Deciding)
	}

	pub(super) fn style(&self, ui: &Ui, hovered: bool) -> NumberInputStyle {
		theme::style(ui, &self.classes(), if hovered { WidgetState::Hovered } else { WidgetState::Inactive })
	}

	pub(super) fn arrow_style(&self, ui: &Ui, direction: IncrementDirection, hovered: bool) -> NumberInputStyle {
		let side = match direction {
			IncrementDirection::Decrease => LEFT,
			IncrementDirection::Increase => RIGHT,
		};
		theme::style(ui, &self.classes().with_class(side), if hovered { WidgetState::Hovered } else { WidgetState::Inactive })
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn classed(classes: &[&str], hovered: bool) -> NumberInputStyle {
		cascade(|class| classes.contains(&class), hovered)
	}

	#[test]
	fn a_hovered_arrow_is_not_dimmed_with_the_field() {
		let arrow = |classes: &[&str], hovered: bool| {
			let style = classed(classes, hovered);
			(style.arrow.fill, style.triangle_fill)
		};
		assert_eq!(arrow(&[], false), (ARROW_BACKGROUND, ARROW_TRIANGLE));
		assert_eq!(arrow(&[MARK_ACTIVE], false), (ARROW_BACKGROUND, ARROW_TRIANGLE_DIMMED));
		assert_eq!(arrow(&[MARK_ACTIVE], true), (ARROW_BACKGROUND_HOVER, COLOR_F_WHITE));
	}

	#[test]
	fn the_slider_thumb_lights_up_unless_disabled() {
		let slider = |classes: &[&str], hovered: bool| {
			let style = classed(classes, hovered);
			(style.thumb.fill, style.progress.fill)
		};
		assert_eq!(slider(&[], false), (COLOR_5_DULLGRAY, COLOR_2_MILDBLACK));
		assert_eq!(slider(&[], true), (COLOR_6_LOWERGRAY, COLOR_3_DARKGRAY));
		assert_eq!(slider(&[DISABLED], false), (COLOR_4_DIMGRAY, COLOR_2_MILDBLACK));
		assert_eq!(slider(&[DISABLED], true).0, COLOR_4_DIMGRAY);
		assert_eq!(slider(&[DECIDING], false).0, COLOR_6_LOWERGRAY);
	}
}
