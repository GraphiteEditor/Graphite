use crate::components::editor::{TooltipExt, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::widgets::labels::icon_label;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{AtomLayoutStyle, StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, Color32, ContainerAtom, Frame, Id, IdSalt, Response, Role, Sense, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, vec2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::IconButton as Props;

const DISABLED: &str = "disabled";
const EMPHASIZED: &str = "emphasized";
const ICON: &str = "icon";

#[derive(Clone, Debug)]
pub(crate) struct IconButtonStyle {
	pub layout: AtomLayoutStyle,
}

impl WidgetStyle for IconButtonStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> IconButtonStyle {
	let (background, fill) = colors(|class| args.classes.has_class(class), args.state == WidgetState::Hovered);
	IconButtonStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::CENTER_CENTER),
			frame: Frame::new().fill(background.unwrap_or(Color32::TRANSPARENT)).corner_radius(2),
			image_tint: fill,
			..Default::default()
		},
	}
}

fn container<'a>(icon: &str, style: AtomLayoutStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.gap).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
	}
	container.push_right(Atom::custom(IdSalt::new(ICON), Vec2::splat(icon_label::icon_size(icon))));
	container
}

pub(crate) fn flex(_ui: &Ui, button: &Props) -> FlexItem {
	FlexItem::fixed(button.size as f32)
}

pub(crate) struct IconButton<'a> {
	id: Id,
	props: &'a Props,
	min_height: f32,
}

impl<'a> IconButton<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props, min_height: 0. }
	}

	pub(crate) fn min_height(self, min_height: f32) -> Self {
		Self { min_height, ..self }
	}
}

impl Widget for IconButton<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props: button, min_height } = self;
		let size = button.size as f32;
		let size = vec2(size, size.max(min_height));
		let (_, room) = ui.allocate_space(size);
		let rect = ui.layout().align_size_within_rect(size, room);
		let sense = if button.disabled { Sense::hover() } else { Sense::click() };
		let response = ui.interact(rect, id, sense);

		let suppressed_id = id.with("hover_icon_suppressed");
		let mut hover_icon_suppressed = take_state(ui, suppressed_id).unwrap_or_default();
		if response.clicked() {
			hover_icon_suppressed = true;
		} else if !response.contains_pointer() {
			hover_icon_suppressed = false;
		}
		keep_state(ui, suppressed_id, hover_icon_suppressed);

		let hovered = response.hovered() && !button.disabled;
		let state = if response.hovered() { WidgetState::Hovered } else { WidgetState::Inactive };
		let style_classes = Classes::default().with_class_if(DISABLED, button.disabled).with_class_if(EMPHASIZED, button.emphasized);
		let style = theme::style::<IconButtonStyle>(ui, &style_classes, state).layout;
		let tint = style.image_tint;
		let icon = match &button.hover_icon {
			Some(hover_icon) if hovered && !hover_icon_suppressed => hover_icon,
			_ => &button.icon,
		};
		let custom = container(icon, style).measure(ui, rect.size()).paint_at(ui, rect);
		if let Some(icon_rect) = atoms::custom_rect(&custom, IdSalt::new(ICON)) {
			icon_label::paint_classed(ui, icon, icon_rect, tint, button.disabled, !button.emphasized);
		}

		response.widget_info(|| WidgetInfo::labeled(Role::Button, !button.disabled, &button.tooltip_label));
		response.on_hover_tooltip(|| TooltipContent::new(&button.tooltip_label, &button.tooltip_description, &button.tooltip_shortcut))
	}
}

fn colors(has: impl Fn(&str) -> bool, hovered: bool) -> (Option<Color32>, Color32) {
	let (disabled, emphasized) = (has(DISABLED), has(EMPHASIZED));
	let background = if emphasized {
		Some(COLOR_E_NEARWHITE)
	} else if hovered && !disabled {
		Some(COLOR_5_DULLGRAY)
	} else {
		None
	};
	let fill = if disabled {
		COLOR_8_UPPERGRAY
	} else if emphasized {
		COLOR_2_MILDBLACK
	} else {
		COLOR_E_NEARWHITE
	};
	(background, fill)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn classed(classes: &[&str], hovered: bool) -> (Option<Color32>, Color32) {
		colors(|class| classes.contains(&class), hovered)
	}

	#[test]
	fn colors_follow_the_cascade() {
		assert_eq!(classed(&[], false), (None, COLOR_E_NEARWHITE));
		assert_eq!(classed(&[], true), (Some(COLOR_5_DULLGRAY), COLOR_E_NEARWHITE));
		assert_eq!(classed(&[DISABLED], true), (None, COLOR_8_UPPERGRAY));
		assert_eq!(classed(&[EMPHASIZED], true), (Some(COLOR_E_NEARWHITE), COLOR_2_MILDBLACK));
		assert_eq!(classed(&[EMPHASIZED, DISABLED], false), (Some(COLOR_E_NEARWHITE), COLOR_8_UPPERGRAY));
	}
}
