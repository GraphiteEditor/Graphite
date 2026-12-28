use crate::components::editor::{self, TooltipExt};
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::widgets::labels::icon_label;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::emath::GuiRounding;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Atom, Color32, ContainerAtom, Frame, Id, IdSalt, Key, PointerButton, Rect, Response, Role, Sense, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, vec2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{CheckboxId, CheckboxInput as Props};

const CHECKBOX_SIZE: f32 = 16.;

const CHECKED: &str = "checked";
const MIXED: &str = "mixed";
const DISABLED: &str = "disabled";
const ICON: &str = "icon";

#[derive(Clone, Debug)]
pub(crate) struct CheckboxInputStyle {
	pub align: Align2,
	pub layout: AtomLayoutStyle,
	pub mixed_mark: Frame,
	pub mixed_mark_size: Vec2,
}

impl WidgetStyle for CheckboxInputStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> CheckboxInputStyle {
	let (background, icon) = colors(|class| args.classes.has_class(class), args.state == WidgetState::Hovered);
	CheckboxInputStyle {
		align: Align2::LEFT_CENTER,
		layout: AtomLayoutStyle {
			align2: Some(Align2::CENTER_CENTER),
			min_size: Vec2::splat(CHECKBOX_SIZE),
			gap: 0.,
			frame: Frame::new().fill(background).corner_radius(2),
			text_style: TextVisuals { font_id: FONT, color: icon },
			image_tint: icon,
		},
		mixed_mark: Frame::new().fill(COLOR_8_UPPERGRAY).corner_radius(1),
		mixed_mark_size: vec2(8., 2.),
	}
}

fn colors(has: impl Fn(&str) -> bool, hovered: bool) -> (Color32, Color32) {
	let disabled = has(DISABLED);
	if has(MIXED) {
		(COLOR_5_DULLGRAY, COLOR_8_UPPERGRAY)
	} else if has(CHECKED) {
		let background = if disabled {
			COLOR_8_UPPERGRAY
		} else if hovered {
			COLOR_F_WHITE
		} else {
			COLOR_E_NEARWHITE
		};
		(background, COLOR_2_MILDBLACK)
	} else {
		let background = if disabled {
			COLOR_4_DIMGRAY
		} else if hovered {
			COLOR_6_LOWERGRAY
		} else {
			COLOR_5_DULLGRAY
		};
		(background, COLOR_8_UPPERGRAY)
	}
}

fn display_icon(props: &Props) -> &str {
	let default_icon = props.icon.as_deref().is_none_or(|icon| icon == "Checkmark");
	if !props.checked && default_icon {
		"Empty12px"
	} else {
		props.icon.as_deref().unwrap_or("Checkmark")
	}
}

fn container<'a>(props: &Props, style: &CheckboxInputStyle) -> ContainerAtom<'a> {
	let layout = &style.layout;
	let mut container = ContainerAtom::new(()).gap(layout.gap).frame(layout.frame).min_size(layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	if props.mixed {
		container.push_right(Atom::container(ContainerAtom::new(()).frame(style.mixed_mark).min_size(style.mixed_mark_size)));
	} else {
		container.push_right(Atom::custom(IdSalt::new(ICON), Vec2::splat(icon_label::icon_size(display_icon(props)))));
	}
	container
}

#[derive(Clone, Copy, Default)]
pub(crate) struct LabelState {
	hovered: bool,
	clicked: bool,
}

fn classes(props: &Props) -> Classes {
	Classes::default()
		.with_class_if(CHECKED, props.checked)
		.with_class_if(MIXED, props.mixed)
		.with_class_if(DISABLED, props.disabled)
}

pub(crate) fn flex(ui: &Ui, props: &Props) -> FlexItem {
	let style = theme::style::<CheckboxInputStyle>(ui, &classes(props), WidgetState::Inactive);
	FlexItem::fixed(style.layout.min_size.x)
}

pub(crate) struct CheckboxInput<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> CheckboxInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}
}

impl Widget for CheckboxInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let pixels_per_point = ui.pixels_per_point();
		let classes = classes(props);
		let resting = theme::style::<CheckboxInputStyle>(ui, &classes, WidgetState::Inactive);
		let checkbox = resting
			.align
			.align_size_within_rect(resting.layout.min_size, rect.round_to_pixels(pixels_per_point))
			.round_to_pixels(pixels_per_point);
		let mut response = ui.interact(checkbox, id, if props.disabled { Sense::hover() } else { Sense::click() });

		editor::frame(ui.ctx(), |frame| frame.checkboxes.push(props.for_label));
		let label = editor::last_frame(ui.ctx(), |last| last.checkbox_labels.get(&props.for_label).copied().unwrap_or_default());

		let state = if response.hovered() || label.hovered { WidgetState::Hovered } else { WidgetState::Inactive };
		let style = theme::style::<CheckboxInputStyle>(ui, &classes, state);
		let custom = container(props, &style).measure(ui, checkbox.size()).paint_at(ui, checkbox);
		if let Some(icon) = atoms::custom_rect(&custom, IdSalt::new(ICON)) {
			icon_label::paint(ui, display_icon(props), icon, style.layout.text_style.color, props.disabled);
		}

		// Browsers press a focused button with Space or Enter, but a checkbox with only Space
		let entered = response.has_focus() && ui.input(|input| input.key_pressed(Key::Enter));
		let clicked = response.clicked_by(PointerButton::Primary) || (response.clicked() && !entered);
		if !props.disabled && (clicked || label.clicked) {
			response.mark_changed();
		}
		response.widget_info(|| WidgetInfo::selected(Role::CheckBox, !props.disabled, props.checked, &props.tooltip_label));
		response.on_hover_tooltip(|| TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut))
	}
}

pub(crate) fn label_for_checkbox(ui: &Ui, id: Id, rect: Rect, for_checkbox: CheckboxId) -> Option<Response> {
	if !editor::last_frame(ui.ctx(), |last| last.checkboxes.contains(&for_checkbox)) {
		return None;
	}

	let response = ui.interact(rect, id.with("for_checkbox"), Sense::click());
	editor::frame(ui.ctx(), |frame| {
		let label = frame.checkbox_labels.entry(for_checkbox).or_default();
		label.hovered |= response.hovered();
		label.clicked |= response.clicked();
	});

	Some(response)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn classed(classes: &[&str], hovered: bool) -> (Color32, Color32) {
		colors(|class| classes.contains(&class), hovered)
	}

	#[test]
	fn colors_follow_the_cascade() {
		assert_eq!(classed(&[], true), (COLOR_6_LOWERGRAY, COLOR_8_UPPERGRAY));
		assert_eq!(classed(&[CHECKED], true), (COLOR_F_WHITE, COLOR_2_MILDBLACK));
		assert_eq!(classed(&[DISABLED], true), (COLOR_4_DIMGRAY, COLOR_8_UPPERGRAY));
		assert_eq!(classed(&[CHECKED, DISABLED], true), (COLOR_8_UPPERGRAY, COLOR_2_MILDBLACK));
		assert_eq!(classed(&[CHECKED, MIXED], true), (COLOR_5_DULLGRAY, COLOR_8_UPPERGRAY));
	}
}
