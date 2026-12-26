use crate::components::editor::{TooltipExt, keep_state, take_state};
use crate::components::floating_menus::color_picker::ColorPickerProps;
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::stores::color_picker::ColorPickerEvent;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use crate::utility_functions::colors::{color32, fill_choice_color, paint_transparent_checkered_circle};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, Color32, ContainerAtom, Direction, Frame, Id, IdSalt, InnerResponse, Margin, Painter, Pos2, Rect, Role, Sense, Stroke, TextWrapMode, Ui, Vec2, WidgetInfo, vec2};
use graphene_std::color::SRGBA8;
use graphene_std::vector::style::FillChoice;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::WorkingColorsInput as Props;

const SWATCH_SIZE: f32 = 28.;
const SWATCH_MARGIN: f32 = 2.;
const PRIMARY_MARGIN_BOTTOM: f32 = -8.;

const OPEN: &str = "open";
const PRIMARY: &str = "primary";
const SECONDARY: &str = "secondary";

#[derive(Clone, Debug)]
pub(crate) struct WorkingColorsInputStyle {
	pub frame: Frame,
	pub gap: f32,
	pub swatch_size: f32,
	pub backdrop: Color32,
	pub backdrop_spread: f32,
	pub color_inset: f32,
	pub ring: Stroke,
	pub menu_reach: f32,
}

impl WidgetStyle for WorkingColorsInputStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> WorkingColorsInputStyle {
	let lit = args.state == WidgetState::Hovered || args.classes.has_class(OPEN);
	WorkingColorsInputStyle {
		frame: Frame::new().inner_margin(Margin::symmetric(SWATCH_MARGIN as i8, 0)),
		gap: PRIMARY_MARGIN_BOTTOM,
		swatch_size: SWATCH_SIZE,
		backdrop: COLOR_3_DARKGRAY,
		backdrop_spread: 2.,
		color_inset: 1.,
		ring: Stroke::new(2., if lit { COLOR_6_LOWERGRAY } else { COLOR_5_DULLGRAY }),
		menu_reach: 2.,
	}
}

fn swatch_style(ui: &Ui, hovered: bool, open: bool) -> WorkingColorsInputStyle {
	let state = if hovered { WidgetState::Hovered } else { WidgetState::Inactive };
	theme::style(ui, &Classes::default().with_class_if(OPEN, open), state)
}

fn container<'a>(style: &WorkingColorsInputStyle) -> ContainerAtom<'a> {
	let swatch = |name: &str| Atom::custom(IdSalt::new(name), Vec2::splat(style.swatch_size));
	let mut container = ContainerAtom::new(())
		.direction(Direction::TopDown)
		.gap(style.gap)
		.frame(style.frame)
		.align2(Align2::CENTER_CENTER)
		.wrap_mode(TextWrapMode::Extend);
	container.push_right(swatch(PRIMARY));
	container.push_right(swatch(SECONDARY));
	container
}

pub(crate) fn flex(ui: &Ui, _props: &Props) -> FlexItem {
	FlexItem::fixed(atoms::natural_size(ui, container(&swatch_style(ui, false, false))).x)
}

pub(crate) fn height(ui: &Ui, _props: &Props) -> f32 {
	atoms::natural_size(ui, container(&swatch_style(ui, false, false))).y
}

pub(crate) enum WorkingColorsInputEvent {
	PrimaryColorChanged(SRGBA8),
	SecondaryColorChanged(SRGBA8),
}

pub(crate) struct WorkingColorsInput<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> WorkingColorsInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}

	pub(crate) fn show(self, ui: &mut Ui, mut show_color_picker: impl FnMut(&Ui, Id, Rect, &ColorPickerProps<'_>, &mut bool) -> Vec<ColorPickerEvent>) -> InnerResponse<Vec<WorkingColorsInputEvent>> {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let style = swatch_style(ui, false, false);
		let custom = container(&style).measure(ui, rect.size()).paint_at(ui, rect);
		let swatch = |name: &str| atoms::custom_rect(&custom, IdSalt::new(name));
		let (Some(primary), Some(secondary)) = (swatch(PRIMARY), swatch(SECONDARY)) else {
			return InnerResponse::new(Vec::new(), ui.interact(rect, id, Sense::hover()));
		};
		let column = primary.union(secondary);

		let primary_id = id.with("primary");
		let secondary_id = id.with("secondary");
		let open_id = id.with("open");
		let (mut primary_open, mut secondary_open) = take_state(ui, open_id).unwrap_or_default();

		let response = ui.interact(column, id, Sense::click());
		let swatch_at = |position: Pos2| {
			if primary.center().distance(position) <= style.swatch_size / 2. {
				Some(true)
			} else if secondary.center().distance(position) <= style.swatch_size / 2. {
				Some(false)
			} else {
				None
			}
		};
		let hovered = response.hover_pos().and_then(swatch_at);
		let response = response.on_hover_tooltip(|| match hovered {
			Some(true) => TooltipContent::new(
				"Primary Color",
				"New shapes are stroked in this color by default, and the Fill, Brush, and Text tools paint with it.",
				&None,
			),
			Some(false) => TooltipContent::new(
				"Secondary Color",
				"New shapes are filled with this color by default, and the Fill tool uses it when Shift is held.",
				&None,
			),
			None => TooltipContent::default(),
		});
		let clicked = response.clicked().then(|| response.interact_pointer_pos().and_then(swatch_at)).flatten();
		if let Some(primary) = clicked {
			primary_open = primary;
			secondary_open = !primary;
		}

		let painter = ui.painter();
		paint_swatch(painter, secondary, props.secondary, &swatch_style(ui, hovered == Some(false), secondary_open));
		paint_swatch(painter, primary, props.primary, &swatch_style(ui, hovered == Some(true), primary_open));

		let spawner = |swatch: Rect| Rect::from_min_max(swatch.min, swatch.max + vec2(style.menu_reach, 0.));

		let mut events = Vec::new();
		let primary_value = FillChoice::Solid(props.primary);
		for event in show_color_picker(ui, primary_id, spawner(primary), &picker_props(&primary_value), &mut primary_open) {
			if let ColorPickerEvent::ColorChanged(detail) = event
				&& let Some(color) = fill_choice_color(&detail)
			{
				events.push(WorkingColorsInputEvent::PrimaryColorChanged(color));
			}
		}

		let secondary_value = FillChoice::Solid(props.secondary);
		for event in show_color_picker(ui, secondary_id, spawner(secondary), &picker_props(&secondary_value), &mut secondary_open) {
			if let ColorPickerEvent::ColorChanged(detail) = event
				&& let Some(color) = fill_choice_color(&detail)
			{
				events.push(WorkingColorsInputEvent::SecondaryColorChanged(color));
			}
		}

		keep_state(ui, open_id, (primary_open, secondary_open));

		response.widget_info(|| WidgetInfo::new(Role::ColorWell));
		InnerResponse::new(events, response)
	}
}

fn picker_props(value: &FillChoice<SRGBA8>) -> ColorPickerProps<'_> {
	ColorPickerProps {
		color_or_gradient: value,
		allow_none: false,
		disabled: false,
		direction: MenuDirection::Right,
	}
}

fn paint_swatch(painter: &Painter, swatch: Rect, color: SRGBA8, style: &WorkingColorsInputStyle) {
	let center = swatch.center();
	let radius = style.swatch_size / 2.;

	painter.circle_filled(center, radius + style.backdrop_spread, style.backdrop);

	let inset = radius - style.color_inset;
	if color.alpha < 255 {
		paint_transparent_checkered_circle(painter, center, inset, swatch.min + Vec2::splat(style.color_inset + 1.));
	}
	painter.circle_filled(center, inset, color32(color));

	painter.circle_stroke(center, radius - style.ring.width, style.ring);
}
