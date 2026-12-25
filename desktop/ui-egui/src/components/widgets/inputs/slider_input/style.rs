use super::frame::Frame;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Color32, Stroke, Ui};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::SliderInput as Props;

const MARKER_SIZE: f32 = 12.;
const MARKER_HALF_WIDTH: f32 = MARKER_SIZE / 2.;
const MIDPOINT_SIZE: f32 = 8.;
const MIDPOINT_TRACK_HEIGHT: f32 = 8.;
const SPAN_TOP: f32 = 4.;
const SPAN_HEIGHT: f32 = 8.;
const LANE_MARGIN_TOP: f32 = -4.;
const RADIUS: u8 = 2;
const DASH: f32 = 2.;

const DISABLED: &str = "disabled";
const NARROW: &str = "narrow";
const RANGE_SLIDER: &str = "range-slider";
const WITH_MIDPOINTS: &str = "with-midpoints";
const ACTIVE: &str = "active";

#[derive(Clone, Debug)]
pub(crate) struct SliderStyle {
	pub padding_top: f32,
	pub strip_margin_top: f32,
	pub strip_height: f32,
	pub strip_radius: u8,
	pub strip_fill: Option<Color32>,
	pub lane_margin_top: f32,
	pub marker_size: f32,
	pub marker_half_width: f32,
	pub marker_border: Color32,
	pub marker_halo: Option<Color32>,
	pub midpoint_size: f32,
	pub midpoint_track_height: f32,
	pub midpoint_fill: Color32,
	pub midpoint_stroke: Color32,
	pub span_top: f32,
	pub span_height: f32,
	pub pair_strip_opacity: f32,
	pub pair_strip_border: Stroke,
	pub dash: Stroke,
	pub dash_length: f32,
	pub disabled_overlay: Option<Color32>,
}

impl WidgetStyle for SliderStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> SliderStyle {
	cascade(|class| args.classes.has_class(class), args.state == WidgetState::Hovered)
}

pub(super) fn classes(props: &Props) -> Classes {
	Classes::default()
		.with_class_if(DISABLED, props.disabled)
		.with_class_if(NARROW, props.narrow)
		.with_class_if(RANGE_SLIDER, props.range_slider)
		.with_class_if(WITH_MIDPOINTS, props.show_midpoints)
}

pub(super) fn layout_style(props: &Props) -> SliderStyle {
	let classes = classes(props);
	cascade(|class| classes.has_class(class), false)
}

fn cascade(has: impl Fn(&str) -> bool, hovered: bool) -> SliderStyle {
	let (disabled, active) = (has(DISABLED), has(ACTIVE));
	let (strip_margin_top, strip_height) = match (has(RANGE_SLIDER), has(NARROW)) {
		(true, _) => (10., 4.),
		(false, true) => (8., 8.),
		(false, false) => (0., 16.),
	};
	let link = if disabled {
		COLOR_4_DIMGRAY
	} else if active {
		COLOR_E_NEARWHITE
	} else {
		COLOR_5_DULLGRAY
	};
	let pair_strip_border = if disabled {
		COLOR_4_DIMGRAY
	} else if active {
		COLOR_E_NEARWHITE
	} else if hovered {
		COLOR_6_LOWERGRAY
	} else {
		COLOR_5_DULLGRAY
	};
	let marker_border = match (disabled, active, hovered) {
		(true, _, _) => COLOR_4_DIMGRAY,
		(false, true, true) => COLOR_F_WHITE,
		(false, true, false) => COLOR_E_NEARWHITE,
		(false, false, true) => COLOR_6_LOWERGRAY,
		(false, false, false) => COLOR_5_DULLGRAY,
	};
	SliderStyle {
		padding_top: if has(WITH_MIDPOINTS) { MIDPOINT_TRACK_HEIGHT } else { 0. },
		strip_margin_top,
		strip_height,
		strip_radius: RADIUS,
		strip_fill: has(RANGE_SLIDER).then_some(if disabled { COLOR_4_DIMGRAY } else { COLOR_5_DULLGRAY }),
		lane_margin_top: LANE_MARGIN_TOP,
		marker_size: MARKER_SIZE,
		marker_half_width: MARKER_HALF_WIDTH,
		marker_border,
		marker_halo: (active && !disabled).then_some(COLOR_2_MILDBLACK),
		midpoint_size: MIDPOINT_SIZE,
		midpoint_track_height: MIDPOINT_TRACK_HEIGHT,
		midpoint_fill: if active { COLOR_E_NEARWHITE } else { COLOR_2_MILDBLACK },
		midpoint_stroke: if disabled { COLOR_4_DIMGRAY } else { COLOR_E_NEARWHITE },
		span_top: SPAN_TOP,
		span_height: SPAN_HEIGHT,
		pair_strip_opacity: 0.5,
		pair_strip_border: Stroke::new(1., pair_strip_border),
		dash: Stroke::new(1., link),
		dash_length: DASH,
		disabled_overlay: disabled.then_some(with_alpha(COLOR_0_BLACK, 0.5)),
	}
}

impl Frame<'_> {
	pub(super) fn part_style(&self, ui: &Ui, active: bool, hovered: bool) -> SliderStyle {
		let state = if hovered { WidgetState::Hovered } else { WidgetState::Inactive };
		theme::style(ui, &classes(self.props).with_class_if(ACTIVE, active), state)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn classed(classes: &[&str], hovered: bool) -> SliderStyle {
		cascade(|class| classes.contains(&class), hovered)
	}

	#[test]
	fn part_colors_follow_the_cascade() {
		assert_eq!(classed(&[], false).marker_border, COLOR_5_DULLGRAY);
		assert_eq!(classed(&[], true).marker_border, COLOR_6_LOWERGRAY);
		assert_eq!(classed(&[ACTIVE], false).marker_border, COLOR_E_NEARWHITE);
		assert_eq!(classed(&[ACTIVE], true).marker_border, COLOR_F_WHITE);
		assert_eq!(classed(&[ACTIVE], true).marker_halo, Some(COLOR_2_MILDBLACK));
		assert_eq!(classed(&[ACTIVE], true).pair_strip_border.color, COLOR_E_NEARWHITE);
		assert_eq!(classed(&[], true).pair_strip_border.color, COLOR_6_LOWERGRAY);
		assert_eq!(classed(&[], true).dash.color, COLOR_5_DULLGRAY);
		assert_eq!(classed(&[ACTIVE], false).midpoint_fill, COLOR_E_NEARWHITE);
		assert_eq!(classed(&[], false).disabled_overlay, None);

		let disabled = classed(&[DISABLED, ACTIVE], true);
		assert_eq!(disabled.marker_border, COLOR_4_DIMGRAY);
		assert_eq!(disabled.marker_halo, None);
		assert_eq!(disabled.pair_strip_border.color, COLOR_4_DIMGRAY);
		assert_eq!(disabled.dash.color, COLOR_4_DIMGRAY);
		assert_eq!(disabled.midpoint_stroke, COLOR_4_DIMGRAY);
		assert_eq!(disabled.midpoint_fill, COLOR_E_NEARWHITE);
	}

	#[test]
	fn strip_layout_follows_the_modes() {
		let strip = |classes: &[&str]| {
			let style = classed(classes, false);
			(style.padding_top, style.strip_margin_top, style.strip_height, style.strip_fill)
		};
		assert_eq!(strip(&[]), (0., 0., 16., None));
		assert_eq!(strip(&[NARROW]), (0., 8., 8., None));
		assert_eq!(strip(&[NARROW, WITH_MIDPOINTS]), (8., 8., 8., None));
		assert_eq!(strip(&[NARROW, RANGE_SLIDER]), (0., 10., 4., Some(COLOR_5_DULLGRAY)));
		assert_eq!(strip(&[RANGE_SLIDER, DISABLED]), (0., 10., 4., Some(COLOR_4_DIMGRAY)));
	}
}
