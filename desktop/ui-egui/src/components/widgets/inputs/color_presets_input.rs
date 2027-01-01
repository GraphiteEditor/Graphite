use crate::components::editor::{self, TooltipExt};
use crate::components::layout::flex::FlexItem;
use crate::components::layout::place;
use crate::components::widgets::buttons::icon_button;
use crate::components::widgets::labels::separator;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, disabled_hover_opacity, ease};
use crate::utility_functions::colors::paint_color_none;
use egui::class::{Classes, HasClasses};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Color32, CornerRadius, Id, Painter, Rangef, Rect, Response, Role, Sense, Ui, Widget, WidgetInfo, pos2, vec2};
use graphene_std::color::SRGBA8;
use graphene_std::vector::style::FillChoice;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::IconButton;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{ColorPresetsInput as Props, ColorPresetsInputUpdate};

const HEIGHT: f32 = 24.;
const DISABLED_DESCRIPTION: &str = "Disabled (read-only).";

const DISABLED: &str = "disabled";
const NONE: &str = "none";

#[derive(Clone, Copy, PartialEq)]
enum PresetColor {
	Black,
	White,
	Red,
	Yellow,
	Green,
	Cyan,
	Blue,
	Magenta,
}

impl PresetColor {
	fn name(self) -> &'static str {
		match self {
			Self::Black => "Black",
			Self::White => "White",
			Self::Red => "Red",
			Self::Yellow => "Yellow",
			Self::Green => "Green",
			Self::Cyan => "Cyan",
			Self::Blue => "Blue",
			Self::Magenta => "Magenta",
		}
	}

	fn pure_color(self) -> [u8; 3] {
		match self {
			Self::Black => [0, 0, 0],
			Self::White => [255, 255, 255],
			Self::Red => [255, 0, 0],
			Self::Yellow => [255, 255, 0],
			Self::Green => [0, 255, 0],
			Self::Cyan => [0, 255, 255],
			Self::Blue => [0, 0, 255],
			Self::Magenta => [255, 0, 255],
		}
	}
}

const PURE_COLORS_GRAYABLE: [(PresetColor, Color32); 6] = [
	(PresetColor::Red, Color32::from_rgb(0x4c, 0x4c, 0x4c)),
	(PresetColor::Yellow, Color32::from_rgb(0xe3, 0xe3, 0xe3)),
	(PresetColor::Green, Color32::from_rgb(0x96, 0x96, 0x96)),
	(PresetColor::Cyan, Color32::from_rgb(0xb2, 0xb2, 0xb2)),
	(PresetColor::Blue, Color32::from_rgb(0x1c, 0x1c, 0x1c)),
	(PresetColor::Magenta, Color32::from_rgb(0x69, 0x69, 0x69)),
];

#[derive(Clone, Debug)]
pub(crate) struct ColorPresetsInputStyle {
	pub height: f32,
	pub gap: f32,
	pub radius: u8,
	pub black: Color32,
	pub white: Color32,
	pub none_image_height: f32,
	pub pure_width: f32,
	pub eyedropper_size: f32,
	pub pure_revealed: bool,
	pub pure_transition: f32,
}

impl WidgetStyle for ColorPresetsInputStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> ColorPresetsInputStyle {
	ColorPresetsInputStyle {
		height: HEIGHT,
		gap: separator::RELATED,
		radius: 2,
		black: Color32::BLACK,
		white: Color32::WHITE,
		none_image_height: 24.,
		pure_width: 24.,
		eyedropper_size: 24.,
		pure_revealed: args.state == WidgetState::Hovered && !args.classes.has_class(DISABLED),
		pure_transition: 0.1,
	}
}

fn classes(props: &Props) -> Classes {
	Classes::default().with_class_if(DISABLED, props.disabled)
}

fn wide_cells(row: Rangef, count: usize, pure_width: f32, gap: f32) -> impl Iterator<Item = Rangef> {
	let wide_width = (row.span() - pure_width - gap * count as f32) / count as f32;
	(0..count).map(move |index| {
		let x = row.min + index as f32 * (wide_width + gap);
		Rangef::new(x.round(), (x + wide_width).round())
	})
}

pub(crate) fn flex(_ui: &Ui, _props: &Props) -> FlexItem {
	FlexItem::grow(0.)
}

pub(crate) fn height(ui: &Ui, props: &Props) -> f32 {
	theme::style::<ColorPresetsInputStyle>(ui, &classes(props), WidgetState::Inactive).height
}

pub(crate) struct ColorPresetsInputOutput {
	pub response: Response,
	pub update: Option<ColorPresetsInputUpdate>,
}

pub(crate) struct ColorPresetsInput<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> ColorPresetsInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}

	pub(crate) fn show(self, ui: &mut Ui) -> ColorPresetsInputOutput {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let response = ui.interact(rect, id, Sense::hover());
		let mut picked = None;

		let style = theme::style::<ColorPresetsInputStyle>(ui, &classes(props), WidgetState::Inactive);
		let (presets, eyedropper) = rect.split_left_right_at_x(rect.max.x - style.eyedropper_size);
		let presets = presets.with_max_x(presets.max.x - style.gap);
		let wide_count = if props.show_none_option { 3 } else { 2 };
		let mut cells = wide_cells(presets.x_range(), wide_count, style.pure_width, style.gap).map(|cell| Rect::from_x_y_ranges(cell, Rangef::new(rect.min.y, rect.min.y + style.height)));

		if props.show_none_option
			&& let Some(cell) = cells.next()
		{
			let paint = |painter: &Painter, cell: Rect| paint_color_none(painter, cell, style.none_image_height, style.radius);
			if preset_button(ui, id.with(NONE), cell, props.disabled, "Set to No Color", paint) {
				pick_preset(&mut picked, None);
			}
		}
		let colors = [(PresetColor::Black, style.black, "Set to Black"), (PresetColor::White, style.white, "Set to White")];
		for ((preset, color, label), cell) in colors.into_iter().zip(cells) {
			if preset_button(ui, id.with(preset.name()), cell, props.disabled, label, |painter, cell| {
				painter.rect_filled(cell, style.radius, color);
			}) {
				pick_preset(&mut picked, Some(preset));
			}
		}

		let pure = Rect::from_min_size(pos2(presets.max.x - style.pure_width, presets.min.y), vec2(style.pure_width, style.height));
		show_pure_colors(ui, &mut picked, id, pure, props);
		let mut update = picked.map(ColorPresetsInputUpdate::Preset);

		let button = IconButton::new("Eyedropper", style.eyedropper_size as u32)
			.disabled(props.disabled)
			.tooltip_label("Eyedropper")
			.tooltip_description("Sample a pixel color from the document.");
		if place(ui, eyedropper.with_max_y(eyedropper.min.y + style.height), |ui| {
			ui.add(icon_button::IconButton::new(id.with("eyedropper"), &button))
		})
		.clicked()
		{
			update = Some(ColorPresetsInputUpdate::ToggleEyedropper);
		}

		response.widget_info(|| WidgetInfo {
			enabled: !props.disabled,
			..WidgetInfo::new(Role::Group)
		});
		ColorPresetsInputOutput { response, update }
	}
}

impl Widget for ColorPresetsInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

fn preset_button(ui: &Ui, id: Id, cell: Rect, disabled: bool, label: &str, paint: impl FnOnce(&Painter, Rect)) -> bool {
	let response = ui.interact(cell, id, if disabled { Sense::hover() } else { Sense::click() });

	let mut painter = ui.painter().clone();
	painter.set_opacity(disabled_hover_opacity(ui.ctx(), id.with("hover"), disabled && response.hovered()));
	paint(&painter, cell);

	let response = response.on_hover_tooltip(|| TooltipContent::new(label, if disabled { DISABLED_DESCRIPTION } else { "" }, &None));
	response.clicked()
}

fn show_pure_colors(ui: &Ui, picked: &mut Option<FillChoice<SRGBA8>>, id: Id, pure: Rect, props: &Props) {
	let disabled = props.disabled;
	let sense = if disabled { Sense::hover() } else { Sense::click() };
	let description = if disabled { DISABLED_DESCRIPTION } else { "" };
	let tile_size = vec2(pure.width() / 3., pure.height() / 2.);

	let responses: Vec<_> = PURE_COLORS_GRAYABLE
		.iter()
		.enumerate()
		.map(|(index, (preset, _))| {
			let tile = Rect::from_min_size(pure.min + vec2((index % 3) as f32 * tile_size.x, (index / 3) as f32 * tile_size.y), tile_size);
			(ui.interact(tile, id.with(preset.name()), sense), tile)
		})
		.collect();

	let hovered = responses.iter().any(|(response, _)| response.hovered());
	let state = if hovered { WidgetState::Hovered } else { WidgetState::Inactive };
	let style = theme::style::<ColorPresetsInputStyle>(ui, &classes(props), state);
	let reveal = ui.ctx().animate_bool_with_time_and_easing(id.with("pure_hover"), style.pure_revealed, style.pure_transition, ease);
	let opacity = disabled_hover_opacity(ui.ctx(), id.with("pure_disabled_hover"), hovered && disabled);

	let mut painter = ui.painter().clone();
	painter.set_opacity(opacity);
	for (index, ((preset, gray), (response, tile))) in PURE_COLORS_GRAYABLE.iter().zip(&responses).enumerate() {
		let [red, green, blue] = preset.pure_color();
		let color = gray.lerp_to_gamma(Color32::from_rgb(red, green, blue), reveal);
		let corners = CornerRadius {
			nw: if index == 0 { style.radius } else { 0 },
			ne: if index == 2 { style.radius } else { 0 },
			sw: if index == 3 { style.radius } else { 0 },
			se: if index == 5 { style.radius } else { 0 },
		};
		painter.rect_filled(*tile, corners, color);

		if response.hovered() {
			editor::offer_tooltip(ui.ctx(), TooltipContent::new(&format!("Set to {}", preset.name()), description, &None));
		}
		if response.clicked() {
			pick_preset(picked, Some(*preset));
		}
	}
}

fn pick_preset(picked: &mut Option<FillChoice<SRGBA8>>, preset: Option<PresetColor>) {
	let value = preset.map_or(FillChoice::None, |preset| {
		let [red, green, blue] = preset.pure_color();
		FillChoice::Solid(SRGBA8::new(red, green, blue, 255))
	});
	*picked = Some(value);
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn wide_presets_fill_the_row_in_whole_pixels() {
		let widths = |row: Rangef, count| wide_cells(row, count, 24., 4.).map(Rangef::span).collect::<Vec<_>>();
		assert_eq!(widths(Rangef::new(0., 200.), 3), [55., 54., 55.]);
		assert_eq!(widths(Rangef::new(350., 550.), 3), [55., 54., 55.]);
		assert_eq!(widths(Rangef::new(350., 550.), 2), [84., 84.]);
	}
}
