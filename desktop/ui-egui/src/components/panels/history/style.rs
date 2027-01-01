use super::{ABANDONED, ANONYMOUS, DELTA, HEAD, MARKER, NAMED, PREVIEWED, TAG, UNDONE};
use crate::components::widgets::inputs::field_input;
use crate::components::widgets::labels::text_label;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Color32, FontId, Frame, Margin, Stroke, Ui, Vec2, vec2};

const PANEL_PADDING_Y: f32 = 4.;
const WIDGET_HEIGHT: f32 = 24.;
const NARROW_WIDGET_HEIGHT: f32 = 20.;

const BANNER_PADDING_TOP: f32 = 4.;
const BANNER_PADDING_X: f32 = 8.;
const BANNER_GAP: f32 = 4.;

const ROW_MIN_HEIGHT: f32 = 32.;
const DELTA_ROW_MIN_HEIGHT: f32 = 24.;
const ROW_PADDING_Y: f32 = 2.;
const ROW_PADDING_LEFT: f32 = 4.;
const ROW_PADDING_RIGHT: f32 = 8.;
const ROW_GAP: f32 = 6.;
const PREVIEWED_SHADOW: f32 = 2.;
const FADED_OPACITY: f32 = 0.6;

const GUTTER: f32 = 16.;
const EXPAND_ARROW: f32 = 8.;
const RAIL: f32 = 12.;
const DOT: f32 = 8.;
const HOLLOW_DOT_BORDER: f32 = 2.;
const TEXT_LINE_HEIGHT: f32 = 16.;
const META_FONT_SIZE: f32 = 11.;
const ACTIONS_GAP: f32 = 2.;
pub(super) const ICON_BUTTON_SIZE: u32 = 16;

const CHIP_LINE_HEIGHT: f32 = 14.;
const CHIP_PADDING_X: f32 = 4.;
const MARKER_FONT_SIZE: f32 = 10.;
const TAG_PADDING_RIGHT: f32 = 2.;
const TAG_GAP: f32 = 2.;
const REMOVE_PADDING_X: f32 = 2.;
const LINE_ITEMS_MARGIN_TOP: f32 = 2.;
pub(super) const LINE_ITEMS_GAP: f32 = 4.;
const TAG_INPUT_MIN_WIDTH: f32 = 30. + 2. * field_input::FIELD_MARGIN;

const MORE_PADDING: f32 = 8.;

#[derive(Clone, Debug)]
pub(crate) struct HistoryStyle {
	pub padding: Margin,
	pub banner: AtomLayoutStyle,
	pub widget_height: f32,
	pub label_height: f32,
	pub more_padding: Margin,
}

impl WidgetStyle for HistoryStyle {}

pub(crate) fn style(_: &StyleArgs<'_>) -> HistoryStyle {
	HistoryStyle {
		padding: Margin::symmetric(0, PANEL_PADDING_Y as i8),
		banner: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			gap: BANNER_GAP,
			frame: Frame::new().inner_margin(Margin {
				left: BANNER_PADDING_X as i8,
				right: BANNER_PADDING_X as i8,
				top: BANNER_PADDING_TOP as i8,
				bottom: 0,
			}),
			..Default::default()
		},
		widget_height: WIDGET_HEIGHT,
		label_height: text_label::LINE_HEIGHT,
		more_padding: Margin::same(MORE_PADDING as i8),
	}
}

#[derive(Clone, Debug)]
pub(crate) struct HistoryRowStyle {
	pub layout: AtomLayoutStyle,
	pub shadow: Stroke,
	pub opacity: f32,
	pub gutter: Vec2,
	pub rail: f32,
	pub dot: f32,
	pub hollow_dot_border: f32,
	pub line_height: f32,
	pub meta: TextVisuals,
	pub author: FontId,
	pub field_height: f32,
	pub tag_field: Vec2,
	pub line_items_margin_top: f32,
	pub line_items_gap: f32,
	pub actions: AtomLayoutStyle,
	pub icon_button: Vec2,
}

impl WidgetStyle for HistoryRowStyle {}

pub(crate) fn row_style(args: &StyleArgs<'_>) -> HistoryRowStyle {
	let has = |class: &str| args.classes.has_class(class);
	let delta = has(DELTA);
	let previewed = has(PREVIEWED);
	let background = row_background(has(HEAD), args.state == WidgetState::Hovered, previewed);
	let min_height = if delta { DELTA_ROW_MIN_HEIGHT } else { ROW_MIN_HEIGHT };
	HistoryRowStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			min_size: vec2(0., min_height + 2. * ROW_PADDING_Y),
			gap: ROW_GAP,
			frame: Frame::new().fill(background.unwrap_or(Color32::TRANSPARENT)).inner_margin(Margin {
				left: ROW_PADDING_LEFT as i8,
				right: ROW_PADDING_RIGHT as i8,
				top: ROW_PADDING_Y as i8,
				bottom: ROW_PADDING_Y as i8,
			}),
			text_style: TextVisuals {
				font_id: if delta { meta_font() } else { FontId::new(FONT_SIZE, family(has(NAMED), false)) },
				color: COLOR_E_NEARWHITE,
			},
			image_tint: COLOR_E_NEARWHITE,
		},
		shadow: if previewed { Stroke::new(PREVIEWED_SHADOW, COLOR_E_NEARWHITE) } else { Stroke::NONE },
		opacity: if has(UNDONE) || has(ABANDONED) { FADED_OPACITY } else { 1. },
		gutter: Vec2::splat(GUTTER),
		rail: RAIL,
		dot: DOT,
		hollow_dot_border: HOLLOW_DOT_BORDER,
		line_height: TEXT_LINE_HEIGHT,
		meta: TextVisuals {
			font_id: meta_font(),
			color: COLOR_A_SOFTGRAY,
		},
		author: author_font(has(ANONYMOUS)),
		field_height: WIDGET_HEIGHT,
		tag_field: vec2(TAG_INPUT_MIN_WIDTH, NARROW_WIDGET_HEIGHT),
		line_items_margin_top: LINE_ITEMS_MARGIN_TOP,
		line_items_gap: LINE_ITEMS_GAP,
		actions: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			gap: ACTIONS_GAP,
			..Default::default()
		},
		icon_button: Vec2::splat(ICON_BUTTON_SIZE as f32),
	}
}

fn row_background(head: bool, hovered: bool, previewed: bool) -> Option<Color32> {
	if hovered {
		Some(COLOR_4_DIMGRAY)
	} else if previewed {
		Some(COLOR_5_DULLGRAY)
	} else if head {
		Some(COLOR_3_DARKGRAY)
	} else {
		None
	}
}

#[derive(Clone, Debug)]
pub(crate) struct HistoryExpandStyle {
	pub frame: Frame,
	pub arrow: Vec2,
}

impl WidgetStyle for HistoryExpandStyle {}

pub(crate) fn expand_style(args: &StyleArgs<'_>) -> HistoryExpandStyle {
	let fill = if args.state == WidgetState::Hovered { COLOR_5_DULLGRAY } else { Color32::TRANSPARENT };
	HistoryExpandStyle {
		frame: Frame::new().fill(fill).corner_radius(2),
		arrow: Vec2::splat(EXPAND_ARROW),
	}
}

#[derive(Clone, Debug)]
pub(crate) struct HistoryChipStyle {
	pub frame: Frame,
	pub text: TextVisuals,
	pub line_height: f32,
	pub gap: f32,
	pub remove: TextVisuals,
	pub remove_padding: Margin,
}

impl WidgetStyle for HistoryChipStyle {}

pub(crate) fn chip_style(args: &StyleArgs<'_>) -> HistoryChipStyle {
	let has = |class: &str| args.classes.has_class(class);
	let (background, color) = chip_colors(has, args.state == WidgetState::Hovered);
	let tag = has(TAG);
	HistoryChipStyle {
		frame: Frame::new().fill(background.unwrap_or(Color32::TRANSPARENT)).corner_radius(2).inner_margin(Margin {
			left: CHIP_PADDING_X as i8,
			right: if tag { TAG_PADDING_RIGHT } else { CHIP_PADDING_X } as i8,
			top: 0,
			bottom: 0,
		}),
		text: TextVisuals {
			font_id: if has(MARKER) { FontId::proportional(MARKER_FONT_SIZE) } else { meta_font() },
			color,
		},
		line_height: CHIP_LINE_HEIGHT,
		gap: if tag { TAG_GAP } else { 0. },
		remove: TextVisuals { font_id: FONT, color },
		remove_padding: Margin::symmetric(REMOVE_PADDING_X as i8, 0),
	}
}

fn chip_colors(has: impl Fn(&str) -> bool, hovered: bool) -> (Option<Color32>, Color32) {
	if has(MARKER) {
		(Some(COLOR_5_DULLGRAY), COLOR_E_NEARWHITE)
	} else if has(TAG) {
		(None, COLOR_F_WHITE)
	} else if hovered {
		(Some(COLOR_5_DULLGRAY), COLOR_E_NEARWHITE)
	} else {
		(Some(COLOR_4_DIMGRAY), COLOR_C_BRIGHTGRAY)
	}
}

pub(super) fn hover_state(hovered: bool) -> WidgetState {
	if hovered { WidgetState::Hovered } else { WidgetState::Inactive }
}

pub(super) fn chip_look(ui: &Ui, class: Option<&'static str>, hovered: bool) -> HistoryChipStyle {
	let classes = class.map_or_else(Classes::default, |class| Classes::default().with_class(class));
	theme::style(ui, &classes, hover_state(hovered))
}

fn meta_font() -> FontId {
	FontId::proportional(META_FONT_SIZE)
}

fn author_font(anonymous: bool) -> FontId {
	FontId::new(META_FONT_SIZE, family(false, anonymous))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_hovered_step_shows_its_hover_background_over_its_preview() {
		assert_eq!(row_background(true, false, false), Some(COLOR_3_DARKGRAY));
		assert_eq!(row_background(true, false, true), Some(COLOR_5_DULLGRAY));
		assert_eq!(row_background(false, true, true), Some(COLOR_4_DIMGRAY));
		assert_eq!(row_background(false, false, false), None);
	}
}
