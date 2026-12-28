use crate::components::editor::TooltipExt;
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::widgets::labels::icon_label;
use crate::icons::{IconFill, svg};
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{AtomLayoutStyle, StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, Color32, ContainerAtom, Id, IdSalt, Response, Role, Sense, TextWrapMode, Ui, Vec2, Widget, WidgetInfo};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::ParameterExposeButton as Props;
use graphite_editor::messages::portfolio::document::node_graph::utility_types::FrontendGraphDataType;

const SIZE: f32 = 8.;

const DISABLED: &str = "disabled";
const BUTTON: &str = "button";

static HIDDEN_INTERIOR: &[u8] = svg!("0 0 8 8", r#"<circle r="3" cx="4" cy="4" />"#);
static HIDDEN_OUTLINE: &[u8] = svg!(
	"0 0 8 8",
	r#"<path d="M4,1C5.656,1 7,2.344 7,4C7,5.656 5.656,7 4,7C2.344,7 1,5.656 1,4C1,2.344 2.344,1 4,1ZM4,2C2.896,2 2,2.896 2,4C2,5.104 2.896,6 4,6C5.104,6 6,5.104 6,4C6,2.896 5.104,2 4,2z" />"#
);
static EXPOSED_INTERIOR: &[u8] = svg!(
	"0 0 8 8",
	r#"<path d="M0,6.306L0,1.694C0,0.228 1.06,-0.41 2.356,0.276L7.028,2.752C8.324,3.438 8.324,4.562 7.028,5.248L2.356,7.723C1.06,8.41 0,7.771 0,6.306z" />"#
);
static EXPOSED_OUTLINE: &[u8] = svg!(
	"0 0 8 8",
	r#"<path d="M1.364,8C0.56,8 0,7.372 0,6.306L0,1.694C0,0.228 1.06,-0.41 2.356,0.276L7.028,2.752C8.324,3.439 8.324,4.561 7.028,5.248L2.356,7.724C2.002,7.911 1.666,8 1.364,8ZM1.364,7.2C1.542,7.2 1.756,7.137 1.981,7.017L6.653,4.541C7.031,4.341 7.2,4.125 7.2,4C7.2,3.875 7.031,3.659 6.653,3.459L1.982,0.983C1.756,0.863 1.542,0.8 1.364,0.8C0.873,0.8 0.8,1.36 0.8,1.694L0.8,6.306C0.8,6.64 0.873,7.2 1.364,7.2z" />"#
);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FillColor {
	Fixed(Color32),
	DataType,
	DataTypeDim,
}

impl FillColor {
	fn resolve(self, data_type: FrontendGraphDataType) -> Color32 {
		let (color, color_dim) = data_colors(data_type);
		match self {
			FillColor::Fixed(fixed) => fixed,
			FillColor::DataType => color,
			FillColor::DataTypeDim => color_dim,
		}
	}
}

#[derive(Clone, Debug)]
pub(crate) struct ParameterExposeButtonStyle {
	pub layout: AtomLayoutStyle,
	pub button_size: Vec2,
	pub interior: FillColor,
	pub outline: Option<FillColor>,
}

impl WidgetStyle for ParameterExposeButtonStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> ParameterExposeButtonStyle {
	let (interior, outline) = fills(args.classes.has_class(DISABLED), args.state == WidgetState::Hovered);
	ParameterExposeButtonStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::CENTER_CENTER),
			..Default::default()
		},
		button_size: Vec2::splat(SIZE),
		interior,
		outline,
	}
}

fn container<'a>(style: &ParameterExposeButtonStyle) -> ContainerAtom<'a> {
	let layout = &style.layout;
	let mut container = ContainerAtom::new(()).gap(layout.gap).frame(layout.frame).min_size(layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	container.push_right(Atom::custom(IdSalt::new(BUTTON), style.button_size));
	container
}

pub(crate) fn flex(_ui: &Ui, _props: &Props) -> FlexItem {
	FlexItem::fixed(SIZE)
}

pub(crate) struct ParameterExposeButton<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> ParameterExposeButton<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}
}

impl Widget for ParameterExposeButton<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let classes = Classes::default().with_class_if(DISABLED, props.disabled);
		let resting = theme::style::<ParameterExposeButtonStyle>(ui, &classes, WidgetState::Inactive);
		let custom = container(&resting).measure(ui, rect.size()).paint_at(ui, rect);
		let Some(button) = atoms::custom_rect(&custom, IdSalt::new(BUTTON)) else {
			return ui.interact(rect, id, Sense::hover());
		};
		let response = ui.interact(button, id, if props.disabled { Sense::hover() } else { Sense::click() });
		let style = if response.hovered() { theme::style(ui, &classes, WidgetState::Hovered) } else { resting };

		let (interior, outline) = if props.exposed { (EXPOSED_INTERIOR, EXPOSED_OUTLINE) } else { (HIDDEN_INTERIOR, HIDDEN_OUTLINE) };
		icon_label::paint_sized(ui.painter(), interior, button, IconFill::Tintable, style.interior.resolve(props.data_type), 0);
		if let Some(fill) = style.outline {
			icon_label::paint_sized(ui.painter(), outline, button, IconFill::Tintable, fill.resolve(props.data_type), 0);
		}

		response.widget_info(|| WidgetInfo::labeled(Role::Button, !props.disabled, &props.tooltip_label));
		response.on_hover_tooltip(|| TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut))
	}
}

fn fills(disabled: bool, hovered: bool) -> (FillColor, Option<FillColor>) {
	if disabled {
		(FillColor::Fixed(COLOR_8_UPPERGRAY), None)
	} else if hovered {
		(FillColor::DataTypeDim, Some(FillColor::DataType))
	} else {
		(FillColor::DataType, None)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn fills_follow_the_cascade() {
		assert_eq!(fills(false, false), (FillColor::DataType, None));
		assert_eq!(fills(false, true), (FillColor::DataTypeDim, Some(FillColor::DataType)));
		assert_eq!(fills(true, true), (FillColor::Fixed(COLOR_8_UPPERGRAY), None));
	}
}
