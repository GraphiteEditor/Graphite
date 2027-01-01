use crate::components::widgets::inputs::field_input;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::epaint::MarginF32;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Color32, FontFamily, FontId, Frame, Margin, Stroke, Ui, Vec2};

const FONT_SIZE: f32 = 16.;
const LINE_HEIGHT: f32 = 18.;
const PADDING_TOP: f32 = 4.;
const PADDING_BOTTOM: f32 = 2.;
const MARGIN_X: f32 = 8.;
const MIN_WIDTH: f32 = 80.;
const EDITOR_MIN_WIDTH: f32 = 30.;
const COMPLETIONS_MAX_HEIGHT: f32 = 240.;
const POPOVER_ROW_HEIGHT: f32 = 24.;
const POPOVER_ICON_SIZE: u32 = 24;

const MATH_NUMBER: Color32 = Color32::from_rgb(0xee, 0xee, 0xee);
const MATH_MATRIX: Color32 = Color32::from_rgb(0xa0, 0x95, 0xff);
const MATH_BASIS_I: Color32 = Color32::from_rgb(0xff, 0x63, 0x63);
const MATH_BASIS_J: Color32 = Color32::from_rgb(0x66, 0xc1, 0x4a);
const MATH_BASIS_K: Color32 = Color32::from_rgb(0x76, 0xb6, 0xff);
const MATH_VARIABLE: Color32 = Color32::from_rgb(0xff, 0xf9, 0xa8);
const MATH_FUNCTION: Color32 = Color32::from_rgb(0xc9, 0xc2, 0xff);
const MATH_OPERATOR: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
const MATH_BRACKET: Color32 = Color32::from_rgb(0xf2, 0xb5, 0x32);
const MATH_ERROR: Color32 = Color32::from_rgb(0xff, 0x00, 0x00);
const MATH_MATCHED_BRACKET: Color32 = Color32::from_rgb(0xee, 0xee, 0xee);

const DISABLED: &str = "disabled";

#[derive(Clone, Debug)]
pub(crate) struct MathExpressionInputStyle {
	pub layout: AtomLayoutStyle,
	pub min_width: f32,
	pub editor_min_width: f32,
	pub editor_padding: Margin,
	pub line_height: f32,
	pub tokens: MathTokenColors,
	pub matched_bracket: Color32,
	pub matched_bracket_expansion: f32,
	pub selection: Color32,
	pub caret: Stroke,
	pub squiggle: Stroke,
	pub completions_max_height: f32,
	pub popover_gap: f32,
	pub popover_row_height: f32,
	pub popover_icon_size: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct MathTokenColors {
	pub number: Color32,
	pub matrix: Color32,
	pub basis_i: Color32,
	pub basis_j: Color32,
	pub basis_k: Color32,
	pub variable: Color32,
	pub function: Color32,
	pub operator: Color32,
	pub bracket: Color32,
	pub error: Color32,
}

impl WidgetStyle for MathExpressionInputStyle {}

impl MathExpressionInputStyle {
	pub(super) fn text_inset(&self) -> MarginF32 {
		self.layout.frame.total_margin() + MarginF32::from(self.editor_padding)
	}
}

pub(crate) fn style(args: &StyleArgs<'_>) -> MathExpressionInputStyle {
	let (background, text) = if args.classes.has_class(DISABLED) {
		(COLOR_2_MILDBLACK, COLOR_8_UPPERGRAY)
	} else {
		(COLOR_1_NEARBLACK, COLOR_E_NEARWHITE)
	};
	MathExpressionInputStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			min_size: Vec2::ZERO,
			gap: 0.,
			frame: Frame::new().fill(background).corner_radius(2).inner_margin(Margin::symmetric(MARGIN_X as i8, 0)),
			text_style: TextVisuals {
				font_id: FontId::new(FONT_SIZE, FontFamily::Name(FAMILY_MATH.into())),
				color: text,
			},
			image_tint: text,
		},
		min_width: MIN_WIDTH,
		editor_min_width: EDITOR_MIN_WIDTH,
		editor_padding: Margin {
			left: 0,
			right: 0,
			top: PADDING_TOP as i8,
			bottom: PADDING_BOTTOM as i8,
		},
		line_height: LINE_HEIGHT,
		tokens: MathTokenColors {
			number: MATH_NUMBER,
			matrix: MATH_MATRIX,
			basis_i: MATH_BASIS_I,
			basis_j: MATH_BASIS_J,
			basis_k: MATH_BASIS_K,
			variable: MATH_VARIABLE,
			function: MATH_FUNCTION,
			operator: MATH_OPERATOR,
			bracket: MATH_BRACKET,
			error: MATH_ERROR,
		},
		matched_bracket: with_alpha(MATH_MATCHED_BRACKET, 0.33),
		matched_bracket_expansion: 1.,
		selection: COLOR_4_DIMGRAY,
		caret: Stroke::new(field_input::CARET_WIDTH, COLOR_E_NEARWHITE),
		squiggle: Stroke::new(1., MATH_ERROR),
		completions_max_height: COMPLETIONS_MAX_HEIGHT,
		popover_gap: 0.,
		popover_row_height: POPOVER_ROW_HEIGHT,
		popover_icon_size: POPOVER_ICON_SIZE,
	}
}

pub(super) fn look(ui: &Ui, disabled: bool) -> MathExpressionInputStyle {
	theme::style(ui, &Classes::default().with_class_if(DISABLED, disabled), WidgetState::Inactive)
}

#[cfg(test)]
mod tests {
	use super::super::tests::themed;
	use super::*;

	fn assert_values(look: &MathExpressionInputStyle, background: Color32, text: Color32) {
		let rgb = Color32::from_rgb;
		let layout = &look.layout;
		assert_eq!((layout.align2, layout.min_size, layout.gap), (Some(Align2::LEFT_TOP), Vec2::ZERO, 0.));
		assert_eq!(layout.frame, Frame::new().fill(background).corner_radius(2).inner_margin(Margin::symmetric(8, 0)));
		assert_eq!(layout.text_style.font_id, FontId::new(16., FontFamily::Name("STIXTwoMath-Regular".into())));
		assert_eq!(layout.text_style.color, text);
		assert_eq!((look.min_width, look.editor_min_width, look.line_height), (80., 30., 18.));
		assert_eq!(look.editor_padding, Margin { left: 0, right: 0, top: 4, bottom: 2 });
		assert_eq!(
			look.text_inset(),
			MarginF32 {
				left: 8.,
				right: 8.,
				top: 4.,
				bottom: 2.
			}
		);

		let tokens = &look.tokens;
		assert_eq!((tokens.number, tokens.matrix, tokens.variable), (rgb(0xee, 0xee, 0xee), rgb(0xa0, 0x95, 0xff), rgb(0xff, 0xf9, 0xa8)));
		assert_eq!((tokens.basis_i, tokens.basis_j, tokens.basis_k), (rgb(0xff, 0x63, 0x63), rgb(0x66, 0xc1, 0x4a), rgb(0x76, 0xb6, 0xff)));
		assert_eq!(
			(tokens.function, tokens.operator, tokens.bracket),
			(rgb(0xc9, 0xc2, 0xff), rgb(0xff, 0xff, 0xff), rgb(0xf2, 0xb5, 0x32))
		);
		assert_eq!(tokens.error, rgb(0xff, 0x00, 0x00));

		assert_eq!((look.matched_bracket, look.matched_bracket_expansion), (Color32::from_rgba_unmultiplied(0xee, 0xee, 0xee, 84), 1.));
		assert_eq!(look.selection, Color32::from_gray(0x44));
		assert_eq!(look.caret, Stroke::new(1., Color32::from_gray(0xee)));
		assert_eq!(look.squiggle, Stroke::new(1., rgb(0xff, 0x00, 0x00)));
		assert_eq!(look.completions_max_height, 240.);
		assert_eq!((look.popover_gap, look.popover_row_height, look.popover_icon_size), (0., 24., 24));
	}

	#[test]
	fn the_style_holds_the_values_of_the_css() {
		themed(|ui| assert_values(&look(ui, false), Color32::from_gray(0x11), Color32::from_gray(0xee)));
	}

	#[test]
	fn a_disabled_field_changes_only_its_background_and_the_color_its_text_inherits() {
		themed(|ui| assert_values(&look(ui, true), Color32::from_gray(0x22), Color32::from_gray(0x88)));
	}
}
