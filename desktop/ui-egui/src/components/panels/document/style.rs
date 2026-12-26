use super::{ORIGIN_MOVED, RULERS};
use crate::components::widgets::inputs::field_input;
use crate::components::widgets::inputs::ruler_input;
use crate::components::widgets::inputs::scrollbar_input;
use crate::components::widgets::widget_layout::{SpanClass, SpanStyle};
use crate::components::window::panel;
use crate::theme::*;
use egui::class::HasClasses;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, WidgetStyle};
use egui::{Align2, Color32, CornerRadius, Frame, Margin, Stroke, Vec2};

const CONTROL_BAR_HEIGHT: f32 = 32.;
const CONTROL_BAR_PADDING: f32 = 4.;
const SPACER_MIN_WIDTH: f32 = 40.;
pub(super) const TOOL_SIZE: f32 = 32.;
const SWATCHES_ROW: (f32, f32) = (56., 48.);
const BUTTONS_ROW: (f32, f32) = (16., 16.);
const RULER_BORDER: f32 = 1.;

#[derive(Clone, Debug)]
pub(crate) struct DocumentStyle {
	pub control_bar: Frame,
	pub control_bar_height: f32,
	pub spacer_min_width: f32,
	pub tool_shelf: AtomLayoutStyle,
	pub tool: Vec2,
	pub working_colors: [SpanStyle; 2],
	pub viewport_margin: Margin,
	pub ruler_or_scrollbar: Frame,
	pub bottom_scrollbar: Frame,
	pub ruler_corner: Frame,
	pub ruler_corner_width: f32,
	pub ruler_origin: Frame,
	pub ruler_origin_size: Vec2,
	pub ruler_border: Stroke,
	pub right_scrollbar_margin_top: f32,
	pub canvas: Color32,
	pub text_selection: Color32,
	pub text_caret_width: f32,
}

impl WidgetStyle for DocumentStyle {}

impl DocumentStyle {
	pub(super) fn height_of_elements_below_tools(&self) -> f32 {
		self.working_colors.iter().map(|row| row.row_height).sum()
	}
}

pub(crate) fn style(args: &StyleArgs<'_>) -> DocumentStyle {
	let rulers = args.classes.has_class(RULERS);
	let ruler = if rulers { (ruler_input::THICKNESS + RULER_BORDER) as i8 } else { 0 };
	let scrollbar = scrollbar_input::THICKNESS as i8;
	let working_colors = |(row_height, widget_height)| SpanStyle {
		row_height,
		widget_height,
		class: SpanClass::Centered,
	};
	DocumentStyle {
		control_bar: Frame::new().fill(COLOR_3_DARKGRAY).inner_margin(Margin::symmetric(CONTROL_BAR_PADDING as i8, 0)),
		control_bar_height: CONTROL_BAR_HEIGHT,
		spacer_min_width: SPACER_MIN_WIDTH,
		tool_shelf: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			frame: Frame::new().fill(COLOR_3_DARKGRAY).corner_radius(CornerRadius {
				sw: panel::RADIUS,
				..CornerRadius::ZERO
			}),
			..Default::default()
		},
		tool: Vec2::splat(TOOL_SIZE),
		working_colors: [SWATCHES_ROW, BUTTONS_ROW].map(working_colors),
		viewport_margin: Margin {
			left: ruler,
			right: scrollbar,
			top: ruler,
			bottom: scrollbar,
		},
		ruler_or_scrollbar: Frame::new().fill(COLOR_3_DARKGRAY),
		bottom_scrollbar: Frame::new().fill(COLOR_3_DARKGRAY).corner_radius(CornerRadius {
			se: panel::RADIUS,
			..CornerRadius::ZERO
		}),
		ruler_corner: Frame::new().fill(COLOR_2_MILDBLACK),
		ruler_corner_width: ruler_input::THICKNESS + RULER_BORDER,
		ruler_origin: if args.classes.has_class(ORIGIN_MOVED) {
			Frame::new().fill(COLOR_WARNING_YELLOW)
		} else {
			Frame::new()
		},
		ruler_origin_size: Vec2::splat(ruler_input::THICKNESS),
		ruler_border: Stroke::new(RULER_BORDER, COLOR_5_DULLGRAY),
		right_scrollbar_margin_top: if rulers { -scrollbar_input::THICKNESS } else { 0. },
		canvas: COLOR_2_MILDBLACK,
		text_selection: with_alpha(COLOR_OVERLAY_BLUE, 0.4),
		text_caret_width: field_input::CARET_WIDTH,
	}
}
