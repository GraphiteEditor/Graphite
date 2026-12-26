use crate::components::floating_menus::{color_picker, dialog, eyedropper_preview, menu_list, tooltip};
use crate::components::layout::{floating_menu, scrollbar};
use crate::components::panels::{collaboration, data, document, history, inspector, layers, welcome};
use crate::components::views::{graph, remote_cursor};
use crate::components::widgets::buttons::{breadcrumb_trail_buttons, icon_button, image_button, parameter_chain_toggle, parameter_expose_button, popover_button, ribbon_button, text_button};
use crate::components::widgets::inputs::{
	checkbox_input, color_comparison_input, color_input, color_presets_input, corner_radius_input, dropdown_input, field_input, math_expression_input, number_input, radio_input,
	reference_point_input, ruler_input, scrollbar_input, slider_input, transfer_curve_input, visual_color_pickers_input, working_colors_input,
};
use crate::components::widgets::labels::{icon_label, image_label, progress_bar, separator, shortcut_label, text_label};
use crate::components::widgets::{node_section, widget_table};
use crate::components::window::{main_window, panel, panel_subdivision, status_bar, title_bar};
use egui::class::Classes;
use egui::theme::StyleProvider;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Context, Id, Ui};
use epaint::{Color32, FontFamily, FontId};
use graphite_editor::messages::portfolio::document::node_graph::utility_types::FrontendGraphDataType;

pub(crate) const COLOR_0_BLACK: Color32 = Color32::from_gray(0x00);
pub(crate) const COLOR_1_NEARBLACK: Color32 = Color32::from_gray(0x11);
pub(crate) const COLOR_2_MILDBLACK: Color32 = Color32::from_gray(0x22);
pub(crate) const COLOR_3_DARKGRAY: Color32 = Color32::from_gray(0x33);
pub(crate) const COLOR_4_DIMGRAY: Color32 = Color32::from_gray(0x44);
pub(crate) const COLOR_5_DULLGRAY: Color32 = Color32::from_gray(0x55);
pub(crate) const COLOR_6_LOWERGRAY: Color32 = Color32::from_gray(0x66);
pub(crate) const COLOR_8_UPPERGRAY: Color32 = Color32::from_gray(0x88);
pub(crate) const COLOR_A_SOFTGRAY: Color32 = Color32::from_gray(0xaa);
pub(crate) const COLOR_B_LIGHTGRAY: Color32 = Color32::from_gray(0xbb);
pub(crate) const COLOR_C_BRIGHTGRAY: Color32 = Color32::from_gray(0xcc);
pub(crate) const COLOR_E_NEARWHITE: Color32 = Color32::from_gray(0xee);
pub(crate) const COLOR_F_WHITE: Color32 = Color32::from_gray(0xff);
pub(crate) const COLOR_ERROR_RED: Color32 = Color32::from_rgb(0xd6, 0x53, 0x6e);
pub(crate) const COLOR_WARNING_YELLOW: Color32 = Color32::from_rgb(0xd5, 0xaa, 0x43);
pub(crate) const COLOR_SESSION_GREEN: Color32 = Color32::from_rgb(0x4f, 0x9a, 0x60);
pub(crate) const COLOR_OVERLAY_BLUE: Color32 = Color32::from_rgb(0x00, 0xa8, 0xff);

pub(crate) fn data_colors(data_type: FrontendGraphDataType) -> (Color32, Color32) {
	match data_type {
		FrontendGraphDataType::General => (Color32::from_rgb(0xcf, 0xcf, 0xcf), Color32::from_rgb(0x8a, 0x8a, 0x8a)),
		FrontendGraphDataType::Number => (Color32::from_rgb(0xc9, 0xa6, 0x99), Color32::from_rgb(0x88, 0x6b, 0x60)),
		FrontendGraphDataType::Artboard => (Color32::from_rgb(0xfb, 0xf9, 0xeb), Color32::from_rgb(0xb9, 0xb9, 0xa9)),
		FrontendGraphDataType::Graphic => (Color32::from_rgb(0xe4, 0xbb, 0x72), Color32::from_rgb(0x9a, 0x7b, 0x43)),
		FrontendGraphDataType::Vector => (Color32::from_rgb(0x65, 0xbb, 0xe5), Color32::from_rgb(0x41, 0x78, 0x92)),
		FrontendGraphDataType::Sampler => (Color32::from_rgb(0xaf, 0x81, 0xeb), Color32::from_rgb(0x6c, 0x48, 0x9b)),
		FrontendGraphDataType::Typography => (Color32::from_rgb(0xee, 0xa7, 0xa7), Color32::from_rgb(0x95, 0x52, 0x52)),
		FrontendGraphDataType::Invalid => (Color32::from_rgb(0xd6, 0x53, 0x6e), Color32::from_rgb(0xa7, 0x32, 0x4a)),
	}
}

struct Css<S>(fn(&StyleArgs<'_>) -> S);

impl<S> StyleProvider<S> for Css<S> {
	fn style(&mut self, args: &StyleArgs<'_>) -> S {
		(self.0)(args)
	}
}

pub(crate) fn register(ctx: &Context) {
	ctx.replace_widget_theme(Css(text_button::style));
	ctx.add_widget_theme(Css(ruler_input::style));
	ctx.add_widget_theme(Css(slider_input::style));
	ctx.add_widget_theme(Css(transfer_curve_input::style));
	ctx.add_widget_theme(Css(math_expression_input::style));
	ctx.add_widget_theme(Css(floating_menu::style));
	ctx.add_widget_theme(Css(menu_list::style));
	ctx.add_widget_theme(Css(color_input::style));
	ctx.add_widget_theme(Css(color_presets_input::style));
	ctx.add_widget_theme(Css(corner_radius_input::style));
	ctx.add_widget_theme(Css(color_comparison_input::style));
	ctx.add_widget_theme(Css(working_colors_input::style));
	ctx.add_widget_theme(Css(visual_color_pickers_input::style));
	ctx.add_widget_theme(Css(icon_button::style));
	ctx.add_widget_theme(Css(popover_button::style));
	ctx.add_widget_theme(Css(ribbon_button::style));
	ctx.add_widget_theme(Css(parameter_expose_button::style));
	ctx.add_widget_theme(Css(parameter_chain_toggle::style));
	ctx.add_widget_theme(Css(image_button::style));
	ctx.add_widget_theme(Css(breadcrumb_trail_buttons::style));
	ctx.add_widget_theme(Css(separator::style));
	ctx.add_widget_theme(Css(icon_label::style));
	ctx.add_widget_theme(Css(image_label::style));
	ctx.add_widget_theme(Css(progress_bar::style));
	ctx.add_widget_theme(Css(shortcut_label::style));
	ctx.add_widget_theme(Css(text_label::style));
	ctx.add_widget_theme(Css(field_input::style));
	ctx.add_widget_theme(Css(tooltip::style));
	ctx.add_widget_theme(Css(dialog::style));
	ctx.add_widget_theme(Css(color_picker::style));
	ctx.add_widget_theme(Css(eyedropper_preview::style));
	ctx.add_widget_theme(Css(status_bar::style));
	ctx.add_widget_theme(Css(title_bar::style));
	ctx.add_widget_theme(Css(title_bar::window_button_style));
	ctx.add_widget_theme(Css(main_window::style));
	ctx.add_widget_theme(Css(main_window::release_candidate_expiry::style));
	ctx.add_widget_theme(Css(welcome::style));
	ctx.add_widget_theme(Css(scrollbar::style));
	ctx.add_widget_theme(Css(layers::style));
	ctx.add_widget_theme(Css(layers::row_style));
	ctx.add_widget_theme(Css(layers::button_style));
	ctx.add_widget_theme(Css(number_input::style));
	ctx.add_widget_theme(Css(scrollbar_input::style));
	ctx.add_widget_theme(Css(node_section::style));
	ctx.add_widget_theme(Css(widget_table::style));
	ctx.add_widget_theme(Css(checkbox_input::style));
	ctx.add_widget_theme(Css(radio_input::style));
	ctx.add_widget_theme(Css(dropdown_input::style));
	ctx.add_widget_theme(Css(reference_point_input::style));
	ctx.add_widget_theme(Css(panel::style));
	ctx.add_widget_theme(Css(panel::tab_bar_style));
	ctx.add_widget_theme(Css(panel::tab_style));
	ctx.add_widget_theme(Css(panel::session_button_style));
	ctx.add_widget_theme(Css(panel_subdivision::style));
	ctx.add_widget_theme(Css(document::style));
	ctx.add_widget_theme(Css(document::loading_overlay_style));
	ctx.add_widget_theme(Css(document::render_status_style));
	ctx.add_widget_theme(Css(graph::style));
	ctx.add_widget_theme(Css(graph::name_input_style));
	ctx.add_widget_theme(Css(remote_cursor::style));
	ctx.add_widget_theme(Css(inspector::style));
	ctx.add_widget_theme(Css(history::style));
	ctx.add_widget_theme(Css(history::row_style));
	ctx.add_widget_theme(Css(history::expand_style));
	ctx.add_widget_theme(Css(history::chip_style));
	ctx.add_widget_theme(Css(data::style));
	ctx.add_widget_theme(Css(collaboration::style));
}

pub(crate) fn style<S: WidgetStyle>(ui: &Ui, classes: &Classes, state: WidgetState) -> S {
	ui.ctx().get_widget_style(&StyleArgs {
		classes,
		state,
		stack: ui.stack(),
		style: ui.style(),
		ctx: ui.ctx(),
	})
}

pub(crate) fn with_alpha(color: Color32, alpha: f32) -> Color32 {
	let [r, g, b, _] = color.to_srgba_unmultiplied();
	Color32::from_rgba_unmultiplied(r, g, b, (alpha * 255.).round() as u8)
}

pub(crate) fn ease(progress: f32) -> f32 {
	let bezier = |t: f32, first: f32, second: f32| 3. * (1. - t) * (1. - t) * t * first + 3. * (1. - t) * t * t * second + t * t * t;
	let (mut low, mut high) = (0_f32, 1_f32);
	for _ in 0..f32::MANTISSA_DIGITS {
		let middle = (low + high) / 2.;
		if bezier(middle, 0.25, 0.25) < progress {
			low = middle;
		} else {
			high = middle;
		}
	}
	bezier((low + high) / 2., 0.1, 1.)
}

pub(crate) fn disabled_hover_opacity(ctx: &Context, id: Id, hovered: bool) -> f32 {
	const OPACITY: f32 = 0.5;
	const TRANSITION: f32 = 0.1;
	egui::lerp(1.0..=OPACITY, ctx.animate_bool_with_time_and_easing(id, hovered, TRANSITION, ease))
}

pub(crate) const FONT_SIZE: f32 = 14.;
pub(crate) const FONT: FontId = FontId::proportional(FONT_SIZE);

const FAMILY_BOLD: &str = "SourceSansPro-Bold";
const FAMILY_ITALIC: &str = "SourceSansPro-Italic";
const FAMILY_BOLD_ITALIC: &str = "SourceSansPro-BoldItalic";
pub(crate) const FAMILY_MATH: &str = "STIXTwoMath-Regular";
const REGULAR: &str = "SourceSansPro-Regular";
const CODE: &str = "SourceCodePro-Regular";

pub(crate) fn family(bold: bool, italic: bool) -> FontFamily {
	match (bold, italic) {
		(true, true) => FontFamily::Name(FAMILY_BOLD_ITALIC.into()),
		(true, false) => FontFamily::Name(FAMILY_BOLD.into()),
		(false, true) => FontFamily::Name(FAMILY_ITALIC.into()),
		(false, false) => FontFamily::Proportional,
	}
}

macro_rules! font {
	($path:literal) => {
		include_bytes!(concat!("../assets/", $path))
	};
}

/// The font of plain text, for a family to fall back on.
pub(crate) fn regular_font() -> epaint::text::FontInsert {
	let data = epaint::text::FontData::from_static(font!("TTF/SourceSansPro-Regular.ttf"));
	epaint::text::FontInsert::new(REGULAR, data, Vec::new())
}

pub(crate) fn font_definitions() -> epaint::text::FontDefinitions {
	use crate::utility_functions::woff;
	use epaint::text::{FontData, FontDefinitions};
	use std::sync::Arc;

	let math = woff::decode(font!("files/stix-two-math-latin-400-normal.woff")).expect("the STIX Two Math package holds a WOFF font");
	let mut definitions = FontDefinitions::empty();
	for (name, data) in [
		(REGULAR, regular_font().data),
		(FAMILY_ITALIC, FontData::from_static(font!("TTF/SourceSansPro-It.ttf"))),
		(FAMILY_BOLD, FontData::from_static(font!("TTF/SourceSansPro-Bold.ttf"))),
		(FAMILY_BOLD_ITALIC, FontData::from_static(font!("TTF/SourceSansPro-BoldIt.ttf"))),
		(CODE, FontData::from_static(font!("TTF/SourceCodePro-Regular.ttf"))),
		(FAMILY_MATH, FontData::from_owned(math)),
	] {
		definitions.font_data.insert(name.into(), Arc::new(data));
	}

	let families: [(FontFamily, &[&str]); 6] = [
		// The math font has symbols the others lack, such as the History panel's "↳"
		(FontFamily::Proportional, &[REGULAR, CODE, FAMILY_MATH]),
		(FontFamily::Monospace, &[CODE]),
		(FontFamily::Name(FAMILY_BOLD.into()), &[FAMILY_BOLD, REGULAR]),
		(FontFamily::Name(FAMILY_ITALIC.into()), &[FAMILY_ITALIC, REGULAR]),
		(FontFamily::Name(FAMILY_BOLD_ITALIC.into()), &[FAMILY_BOLD_ITALIC, FAMILY_BOLD, REGULAR]),
		(FontFamily::Name(FAMILY_MATH.into()), &[FAMILY_MATH, REGULAR]),
	];
	for (family, names) in families {
		definitions.families.insert(family, names.iter().map(|&name| name.into()).collect());
	}
	definitions
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::epaint::text::{Fonts, TextOptions};

	#[test]
	fn the_interfaces_own_symbols_have_glyphs() {
		let mut fonts = Fonts::new(TextOptions::default(), font_definitions());
		let mut fonts = fonts.with_pixels_per_point(1.);
		for symbol in ['↳', '×', '…', '→', '∞', '°'] {
			assert!(fonts.has_glyph(&egui::FontId::proportional(14.), symbol), "{symbol}");
		}
	}

	#[test]
	fn ease_is_the_css_curve() {
		for (progress, eased) in [(0., 0.), (0.1, 0.094_796), (0.25, 0.408_511), (0.5, 0.802_403), (0.75, 0.960_459), (1., 1.)] {
			assert!((ease(progress) - eased).abs() < 1e-5, "ease({progress}) = {}", ease(progress));
		}
	}
}
