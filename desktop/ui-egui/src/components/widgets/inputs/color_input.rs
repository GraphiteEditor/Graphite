use crate::components::editor::{TooltipExt, keep_state, take_state};
use crate::components::floating_menus::color_picker::ColorPickerProps;
use crate::components::layout::flex::FlexItem;
use crate::components::layout::floating_menu;
use crate::components::widgets::widget_span;
use crate::stores::color_picker::ColorPickerEvent;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use crate::utility_functions::colors::{
	GradientStop, contrasting_outline_factor, fill_choice_color, fill_choice_gradient, gradient_stops, paint_color_none, paint_gradient_stops, paint_transparent_checkered,
};
use egui::class::{Classes, HasClasses};
use egui::emath::GuiRounding;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, Color32, ContainerAtom, Frame, Id, InnerResponse, Rect, Role, Sense, Stroke, StrokeKind, TextWrapMode, Ui, Vec2, WidgetInfo, vec2};
use graphene_std::color::SRGBA8;
use graphene_std::vector::style::FillChoice;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::ColorInput as Props;

const MIN_WIDTH: f32 = 80.;
/// The solid colors that a gradient starts and ends on are shown across this much of either end.
const END_CAP_WIDTH: f32 = 4.;

const DISABLED: &str = "disabled";
const NONE: &str = "none";
const MIXED: &str = "mixed";

#[derive(Clone, Debug)]
pub(crate) struct ColorInputStyle {
	pub min_width: f32,
	pub radius: u8,
	pub background: Color32,
	pub backdrop: Color32,
	pub outline: Stroke,
	pub none_image_height: f32,
	pub end_cap_width: f32,
	pub veil: Color32,
	pub dash: Frame,
	pub dash_size: Vec2,
}

impl WidgetStyle for ColorInputStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> ColorInputStyle {
	let mixed = args.classes.has_class(MIXED);
	let veiled = args.classes.has_class(DISABLED) && args.classes.has_class(NONE);
	ColorInputStyle {
		min_width: MIN_WIDTH,
		radius: 2,
		background: if mixed { COLOR_E_NEARWHITE } else { Color32::TRANSPARENT },
		backdrop: COLOR_3_DARKGRAY,
		outline: Stroke::new(1., COLOR_5_DULLGRAY),
		none_image_height: 24.,
		end_cap_width: END_CAP_WIDTH,
		veil: if veiled { with_alpha(COLOR_4_DIMGRAY, 0.5) } else { Color32::TRANSPARENT },
		dash: Frame::new().fill(COLOR_8_UPPERGRAY).corner_radius(1),
		dash_size: vec2(8., 2.),
	}
}

fn classes(props: &Props, none: bool) -> Classes {
	Classes::default().with_class_if(MIXED, props.mixed).with_class_if(NONE, none).with_class_if(DISABLED, props.disabled)
}

fn frame(style: &ColorInputStyle) -> Frame {
	Frame::new().fill(style.background).corner_radius(style.radius)
}

fn container<'a>(props: &Props, style: &ColorInputStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(())
		.gap(0.)
		.frame(frame(style))
		.min_size(vec2(style.min_width, 0.))
		.align2(Align2::CENTER_CENTER)
		.wrap_mode(TextWrapMode::Extend);
	if props.mixed {
		container.push_right(Atom::container(ContainerAtom::new(()).frame(style.dash).min_size(style.dash_size)));
	}
	container
}

/// The stops as positioned along the whole swatch, when their gradient only spans what's between its end caps.
fn between_end_caps(stops: Vec<GradientStop>, width: f32, end_cap_width: f32) -> Vec<GradientStop> {
	let position = |stop: &GradientStop| (end_cap_width + stop.position * (width - 2. * end_cap_width)) / width;
	stops.into_iter().map(|stop| GradientStop { position: position(&stop), ..stop }).collect()
}

pub(crate) fn flex(ui: &Ui, props: &Props) -> FlexItem {
	let style = theme::style::<ColorInputStyle>(ui, &classes(props, false), WidgetState::Inactive);
	FlexItem {
		grow: 1.,
		min: style.min_width,
		..Default::default()
	}
	.with_sizing(&props.sizing)
}

pub(crate) struct ColorInput<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> ColorInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}

	pub(crate) fn show(self, ui: &mut Ui, show_picker: impl FnOnce(&mut Ui, Rect, &ColorPickerProps, &mut bool) -> Vec<ColorPickerEvent>) -> InnerResponse<Vec<ColorPickerEvent>> {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let rect = widget_span::narrow_rect(rect, props.narrow).round_to_pixels(ui.ctx().pixels_per_point());

		let open_id = id.with("open");
		let mut open = take_state(ui, open_id).unwrap_or_default();

		let value_id = id.with("value");
		let (mut value, sent_value) = take_state::<(FillChoice<SRGBA8>, FillChoice<SRGBA8>)>(ui, value_id)
			.filter(|(_, sent_value)| *sent_value == props.value)
			.unwrap_or_else(|| (props.value.clone(), props.value.clone()));

		let response = ui.interact(rect, id, Sense::click());
		if floating_menu::spawner(ui, id, rect) || response.clicked() {
			open = true;
		}

		let state = if response.hovered() { WidgetState::Hovered } else { WidgetState::Inactive };
		paint(ui, rect, props, &value, state);

		let response = response.on_hover_tooltip(|| TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut));

		let picker = ColorPickerProps {
			color_or_gradient: &value,
			allow_none: props.allow_none,
			disabled: props.disabled,
			direction: props.menu_direction.clone().unwrap_or_default(),
		};
		let events = show_picker(ui, rect, &picker, &mut open);
		for event in &events {
			if let ColorPickerEvent::ColorChanged(detail) = event {
				value = detail.clone();
			}
		}

		keep_state(ui, open_id, open);
		keep_state(ui, value_id, (value, sent_value));

		response.widget_info(|| WidgetInfo::labeled(Role::ColorWell, !props.disabled, &props.tooltip_label));
		InnerResponse::new(events, response)
	}
}

fn paint(ui: &Ui, rect: Rect, props: &Props, value: &FillChoice<SRGBA8>, state: WidgetState) {
	let none = *value == FillChoice::None;
	let style = theme::style::<ColorInputStyle>(ui, &classes(props, none), state);
	container(props, &style).measure(ui, rect.size()).paint_at(ui, rect);
	if props.mixed {
		return;
	}
	let swatch = rect - frame(&style).total_margin();
	let painter = ui.painter();

	let outline_factor = contrasting_outline_factor(value, style.backdrop, 0.01);
	let outlined = outline_factor > 0.0001;
	let transparency = if let Some(gradient) = fill_choice_gradient(value) {
		gradient.color.iter().any(|color| color.alpha < 255)
	} else {
		fill_choice_color(value).is_some_and(|color| color.alpha < 255)
	};

	if none {
		paint_color_none(painter, swatch, style.none_image_height, style.radius);
	} else if transparency {
		paint_transparent_checkered(painter, swatch, style.radius);
	}

	if !props.swatch_samples.is_empty() {
		let stops = between_end_caps(gradient_stops(&props.swatch_samples), swatch.width(), style.end_cap_width);
		paint_gradient_stops(painter, swatch, style.radius, &stops);
	}

	if outlined {
		let outline = Stroke::new(style.outline.width, with_alpha(style.outline.color, outline_factor));
		painter.rect_stroke(swatch, style.radius, outline, StrokeKind::Inside);
	}

	if style.veil != Color32::TRANSPARENT {
		painter.rect_filled(swatch, style.radius, style.veil);
	}
}
