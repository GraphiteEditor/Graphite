use super::ENTRY_HEIGHT;
use crate::components::widgets::labels::text_label;
use crate::theme::*;
use egui::class::HasClasses;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetStyle};
use egui::{Align2, Color32, FontId, Frame, Margin, Stroke, vec2};

const PADDING_Y: f32 = 4.;
const ROW_MARGIN_X: f32 = 4.;
const SEPARATOR_MARGIN_Y: f32 = 4.;
const SEPARATOR_MARGIN_X: f32 = 4.;
const ENTRY_ICON_SIZE: f32 = 16.;
const ENTRY_ICON_MARGIN: f32 = 4.;
const ENTRY_LABEL_MARGIN: f32 = 4.;
const SHORTCUT_MARGIN_LEFT: f32 = 12.;
const ANNOTATION_MARGIN_RIGHT: f32 = 4.;
const BREADCRUMB_MARGIN_LEFT: f32 = 4.;
const SUBMENU_ARROW_SIZE: f32 = 12.;

const SEARCH_HEIGHT: f32 = 24.;
const SEARCH_MARGIN: f32 = 4.;
const SEARCH_MIN_WIDTH: f32 = 54.;

pub(super) const HOVERED: &str = "hovered";
pub(super) const OPEN: &str = "open";
pub(super) const ACTIVE: &str = "active";
pub(super) const DISABLED: &str = "disabled";
pub(super) const MONOSPACE: &str = "monospace";
pub(super) const FONT_PREVIEW: &str = "font-preview";

#[derive(Clone, Debug)]
pub(crate) struct MenuListStyle {
	pub padding: Margin,
	pub search_height: f32,
	pub search_margin: Margin,
	pub search_min_width: f32,
	pub separator_margin: Margin,
	pub separator: Stroke,
	pub row_margin: Margin,
	pub row: AtomLayoutStyle,
	pub icon_size: f32,
	pub icon_margin: Margin,
	pub breadcrumb: TextVisuals,
	pub breadcrumb_margin: Margin,
	pub label_margin: Margin,
	pub search_match: TextVisuals,
	/// Whether matched letters are thickened, for lack of a bold weight to show them in.
	pub synthesize_bold: bool,
	pub keyword_match: FontId,
	pub shortcut_margin: Margin,
	pub annotation_margin: Margin,
	pub annotation: TextVisuals,
	pub arrow_size: f32,
}

impl WidgetStyle for MenuListStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> MenuListStyle {
	let has = |class: &str| args.classes.has_class(class);
	let (background, color) = colors(has);
	let label_color = if has(FONT_PREVIEW) { color.gamma_multiply(0.5) } else { color };
	MenuListStyle {
		padding: Margin::symmetric(0, PADDING_Y as i8),
		search_height: SEARCH_HEIGHT,
		search_margin: Margin {
			top: 0,
			..Margin::same(SEARCH_MARGIN as i8)
		},
		search_min_width: SEARCH_MIN_WIDTH,
		separator_margin: Margin::symmetric(SEPARATOR_MARGIN_X as i8, SEPARATOR_MARGIN_Y as i8),
		separator: Stroke::new(1., COLOR_3_DARKGRAY),
		row_margin: Margin::symmetric(ROW_MARGIN_X as i8, 0),
		row: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			min_size: vec2(0., ENTRY_HEIGHT),
			gap: 0.,
			frame: Frame::new().fill(background.unwrap_or(Color32::TRANSPARENT)).corner_radius(2),
			text_style: TextVisuals {
				font_id: if has(MONOSPACE) { text_label::MONOSPACE_FONT } else { FONT },
				color: label_color,
			},
			image_tint: color,
		},
		icon_size: ENTRY_ICON_SIZE,
		icon_margin: Margin::symmetric(ENTRY_ICON_MARGIN as i8, 0),
		breadcrumb: TextVisuals {
			font_id: FONT,
			color: if has(ACTIVE) { COLOR_5_DULLGRAY } else { COLOR_8_UPPERGRAY },
		},
		breadcrumb_margin: Margin {
			left: BREADCRUMB_MARGIN_LEFT as i8,
			..Margin::ZERO
		},
		label_margin: Margin::symmetric(ENTRY_LABEL_MARGIN as i8, 0),
		search_match: TextVisuals {
			font_id: if has(MONOSPACE) {
				text_label::MONOSPACE_FONT
			} else {
				FontId::new(FONT_SIZE, family(true, false))
			},
			color: label_color,
		},
		synthesize_bold: false,
		keyword_match: FontId::new(FONT_SIZE, family(true, false)),
		shortcut_margin: Margin {
			left: SHORTCUT_MARGIN_LEFT as i8,
			..Margin::ZERO
		},
		annotation_margin: Margin {
			left: SHORTCUT_MARGIN_LEFT as i8,
			right: ANNOTATION_MARGIN_RIGHT as i8,
			..Margin::ZERO
		},
		annotation: TextVisuals {
			font_id: FONT,
			color: if has(ACTIVE) { COLOR_5_DULLGRAY } else { COLOR_8_UPPERGRAY },
		},
		arrow_size: SUBMENU_ARROW_SIZE,
	}
}

fn colors(has: impl Fn(&str) -> bool) -> (Option<Color32>, Color32) {
	let background = if has(ACTIVE) {
		Some(COLOR_E_NEARWHITE)
	} else if has(HOVERED) || has(OPEN) {
		Some(COLOR_4_DIMGRAY)
	} else {
		None
	};
	let color = if has(DISABLED) {
		COLOR_8_UPPERGRAY
	} else if has(ACTIVE) {
		COLOR_2_MILDBLACK
	} else {
		COLOR_E_NEARWHITE
	};
	(background, color)
}

#[cfg(test)]
mod tests {
	use super::super::tests::themed;
	use super::*;
	use crate::theme;
	use egui::class::Classes;
	use egui::widget_style::WidgetState;

	#[test]
	fn row_colors_follow_the_cascade() {
		let classed = |classes: &[&str]| colors(|class| classes.contains(&class));
		assert_eq!(classed(&[]), (None, COLOR_E_NEARWHITE));
		assert_eq!(classed(&[HOVERED]), (Some(COLOR_4_DIMGRAY), COLOR_E_NEARWHITE));
		assert_eq!(classed(&[OPEN]), (Some(COLOR_4_DIMGRAY), COLOR_E_NEARWHITE));
		assert_eq!(classed(&[HOVERED, ACTIVE]), (Some(COLOR_E_NEARWHITE), COLOR_2_MILDBLACK), "`.active` comes after `.hovered`");
		assert_eq!(classed(&[ACTIVE, DISABLED]), (Some(COLOR_E_NEARWHITE), COLOR_8_UPPERGRAY), "`.disabled` comes after `.active`");
		assert_eq!(classed(&[HOVERED, DISABLED]), (Some(COLOR_4_DIMGRAY), COLOR_8_UPPERGRAY));
	}

	#[test]
	fn an_active_rows_annotation_is_dull_gray() {
		themed(|ui| {
			let annotation = |classes: Classes| theme::style::<MenuListStyle>(ui, &classes, WidgetState::Inactive).annotation.color;
			assert_eq!(annotation(Classes::default()), COLOR_8_UPPERGRAY);
			assert_eq!(annotation(Classes::default().with_class(ACTIVE)), COLOR_5_DULLGRAY);
		});
	}

	#[test]
	fn a_keywords_matched_letters_are_bold_in_a_monospace_menu_too() {
		themed(|ui| {
			let style = theme::style::<MenuListStyle>(ui, &Classes::default().with_class(MONOSPACE), WidgetState::Inactive);
			assert_eq!(style.keyword_match, FontId::new(style.annotation.font_id.size, family(true, false)));
		});
	}
}
