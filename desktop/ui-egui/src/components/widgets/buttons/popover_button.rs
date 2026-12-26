use crate::components::editor::{TooltipExt, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::layout::floating_menu::{self, FloatingMenu, MenuType};
use crate::components::widgets::labels::icon_label;
use crate::components::widgets::widget_layout::{self, SpanClass, SpanStyle};
use crate::icons::{self, IconData, IconFill};
use crate::stores::context_menu::Anchor;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{AtomLayoutStyle, StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, Color32, ContainerAtom, Frame, Id, IdSalt, Rect, Response, Role, Sense, TextWrapMode, Ui, UiBuilder, Vec2, WidgetInfo, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutGroup, Widget};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{MenuDirection, PopoverButton as Props};

const WIDTH: f32 = 16.;
const WIDTH_WITH_ICON: f32 = 36.;
const HEIGHT: f32 = 24.;
const DESCRIPTIVE_ICON_SIZE: f32 = 16.;
const TRIMMED_PADDING: f32 = 8.;
pub(crate) const CONTENTS_STYLE: SpanStyle = SpanStyle {
	class: SpanClass::Popover,
	..SpanStyle::DEFAULT
};

const HAS_ICON: &str = "has-icon";
const DIRECTION_TOP: &str = "direction-top";
const DISABLED: &str = "disabled";
const OPEN: &str = "open";
const DROPDOWN_ICON: &str = "dropdown-icon";
const DESCRIPTIVE_ICON: &str = "descriptive-icon";

#[derive(Clone, Debug)]
pub(crate) struct PopoverButtonStyle {
	pub layout: AtomLayoutStyle,
	pub dropdown_icon_size: Vec2,
	pub dropdown_icon_quarter_turns: usize,
	pub descriptive_icon_size: Vec2,
	pub popover_trimmed_padding: f32,
}

impl WidgetStyle for PopoverButtonStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> PopoverButtonStyle {
	let has = |class: &str| args.classes.has_class(class);
	let (background, fill) = colors(has, args.state == WidgetState::Hovered);
	PopoverButtonStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::RIGHT_CENTER),
			min_size: vec2(width(has(HAS_ICON)), HEIGHT),
			frame: Frame::new().fill(background.unwrap_or(Color32::TRANSPARENT)).corner_radius(2),
			image_tint: fill,
			..Default::default()
		},
		dropdown_icon_size: Vec2::splat(WIDTH),
		dropdown_icon_quarter_turns: if has(HAS_ICON) && has(DIRECTION_TOP) { 2 } else { 0 },
		descriptive_icon_size: Vec2::splat(DESCRIPTIVE_ICON_SIZE),
		popover_trimmed_padding: TRIMMED_PADDING,
	}
}

fn button_style(ui: &Ui, props: &Props, direction: &MenuDirection, state: WidgetState, open: bool) -> PopoverButtonStyle {
	let classes = Classes::default()
		.with_class_if(HAS_ICON, props.icon.is_some())
		.with_class_if(DIRECTION_TOP, *direction == MenuDirection::Top)
		.with_class_if(DISABLED, props.disabled)
		.with_class_if(OPEN, open);
	theme::style(ui, &classes, state)
}

fn container<'a>(props: &Props, style: &PopoverButtonStyle) -> ContainerAtom<'a> {
	let layout = &style.layout;
	let mut container = ContainerAtom::new(()).gap(layout.gap).frame(layout.frame).min_size(layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	if props.icon.is_some() {
		container.push_right(Atom::custom(IdSalt::new(DESCRIPTIVE_ICON), style.descriptive_icon_size));
	}
	container.push_right(Atom::custom(IdSalt::new(DROPDOWN_ICON), style.dropdown_icon_size));
	container
}

fn dropdown_icon(props: &Props) -> Option<IconData> {
	icons::icon(props.style.as_deref().unwrap_or("DropdownArrow"))
}

fn width(has_icon: bool) -> f32 {
	if has_icon { WIDTH_WITH_ICON } else { WIDTH }
}

pub(crate) fn flex(_ui: &Ui, props: &Props) -> FlexItem {
	FlexItem::fixed(width(props.icon.is_some()))
}

pub(crate) struct PopoverButtonOutput {
	pub context_menu_anchor: Option<Anchor>,
}

pub(crate) struct PopoverButton<'a> {
	id: Id,
	props: &'a Props,
	context_menu_shown: bool,
}

impl<'a> PopoverButton<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props, context_menu_shown: false }
	}

	pub(crate) fn context_menu_shown(self, context_menu_shown: bool) -> Self {
		Self { context_menu_shown, ..self }
	}

	pub(crate) fn show(self, ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) -> PopoverButtonOutput {
		let Self { id, props, context_menu_shown } = self;
		let direction = props.menu_direction.clone().unwrap_or(MenuDirection::Bottom);
		let natural = atoms::natural_size(ui, container(props, &button_style(ui, props, &direction, WidgetState::Inactive, false)));
		let (_, room) = ui.allocate_space(natural);
		let button = ui.layout().align_size_within_rect(natural, room);
		let open_id = id.with("open");
		let has_popover = !props.popover_layout.0.is_empty();
		let mut open = take_state(ui, open_id).unwrap_or_default() && has_popover;

		let response = show_button(ui, id, button, props, &direction, open || context_menu_shown);
		let opens = (floating_menu::spawner(ui, id, button) || response.clicked()) && !props.disabled;
		if opens && has_popover {
			open = true;
		}
		let context_menu_anchor = (opens && !has_popover).then(|| Anchor { id, direction: direction.clone() });

		let min_width = props.popover_min_width.unwrap_or(1) as f32;
		FloatingMenu::new(id.with("popover"), button, MenuType::Popover, direction)
			.hover_transfer(id)
			.show(ui, &mut open, |ui| show_popover(ui, id, &props.popover_layout, min_width, add_contents));

		keep_state(ui, open_id, open);

		response.widget_info(|| WidgetInfo::labeled(Role::Button, !props.disabled, &props.tooltip_label));
		PopoverButtonOutput { context_menu_anchor }
	}
}

fn show_button(ui: &mut Ui, id: Id, button: Rect, props: &Props, direction: &MenuDirection, open: bool) -> Response {
	let response = ui.interact(button, id, if props.disabled { Sense::hover() } else { Sense::click() });

	let state = if response.hovered() { WidgetState::Hovered } else { WidgetState::Inactive };
	let style = button_style(ui, props, direction, state, open);
	let tint = style.layout.image_tint;
	let custom = container(props, &style).measure(ui, button.size()).paint_at(ui, button);

	if let Some(icon) = dropdown_icon(props)
		&& let Some(slot) = atoms::custom_rect(&custom, IdSalt::new(DROPDOWN_ICON))
	{
		let icon_rect = Rect::from_center_size(slot.center(), Vec2::splat(icon.size as f32));
		icon_label::paint_sized(ui.painter(), icon.svg, icon_rect, IconFill::Tintable, tint, style.dropdown_icon_quarter_turns);
	}

	if let Some(icon) = &props.icon
		&& let Some(slot) = atoms::custom_rect(&custom, IdSalt::new(DESCRIPTIVE_ICON))
	{
		icon_label::paint(ui, icon, slot, tint, props.disabled);
	}

	response.on_hover_tooltip(|| TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut))
}

fn trims_padding(group: &LayoutGroup) -> bool {
	let widgets = match group {
		LayoutGroup::Row(row) => &row.widgets,
		LayoutGroup::Column(column) => &column.widgets,
		_ => return false,
	};
	widgets.iter().all(|widget| matches!(&*widget.widget, Widget::TextLabel(_)))
}

fn show_popover<R>(ui: &mut Ui, id: Id, layout: &Layout, min_width: f32, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
	let width = widget_layout::natural_width(ui, layout, CONTENTS_STYLE).max(min_width);
	let trimmed_padding = theme::style::<PopoverButtonStyle>(ui, &Classes::default(), WidgetState::Inactive).popover_trimmed_padding;
	let trim_top = if layout.0.first().is_some_and(trims_padding) { trimmed_padding } else { 0. };
	let trim_bottom = if layout.0.last().is_some_and(trims_padding) { trimmed_padding } else { 0. };

	let top_left = ui.next_widget_position();
	let area = Rect::from_min_size(top_left - vec2(0., trim_top), vec2(width, f32::INFINITY));
	let mut contents = ui.new_child(UiBuilder::new().id_salt(id.with("popover_contents")).max_rect(area));
	let inner = add_contents(&mut contents);

	let height = (contents.min_rect().height() - trim_top - trim_bottom).max(0.);
	ui.allocate_exact_size(vec2(width, height), Sense::hover());
	inner
}

fn colors(has: impl Fn(&str) -> bool, hovered: bool) -> (Option<Color32>, Color32) {
	if has(DISABLED) {
		(None, COLOR_8_UPPERGRAY)
	} else if hovered || has(OPEN) {
		(Some(COLOR_5_DULLGRAY), COLOR_E_NEARWHITE)
	} else {
		(None, COLOR_E_NEARWHITE)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use graphite_editor::messages::layout::utility_types::widgets::input_widgets::CheckboxInput;
	use graphite_editor::messages::layout::utility_types::widgets::label_widgets::TextLabel;

	#[test]
	fn trims_padding_for_only_text_labels() {
		let label = || TextLabel::new("Label").widget_instance();
		assert!(trims_padding(&LayoutGroup::row(vec![label(), label()])));
		assert!(trims_padding(&LayoutGroup::column(vec![label()])));
		assert!(trims_padding(&LayoutGroup::row(Vec::new())));
		assert!(!trims_padding(&LayoutGroup::row(vec![CheckboxInput::new(true).widget_instance()])));
		assert!(!trims_padding(&LayoutGroup::table(vec![vec![label()]], false)));
	}

	#[test]
	fn colors_follow_the_cascade() {
		let classed = |classes: &[&str], hovered| colors(|class| classes.contains(&class), hovered);
		assert_eq!(classed(&[], false), (None, COLOR_E_NEARWHITE));
		assert_eq!(classed(&[], true), (Some(COLOR_5_DULLGRAY), COLOR_E_NEARWHITE));
		assert_eq!(classed(&[OPEN], false), (Some(COLOR_5_DULLGRAY), COLOR_E_NEARWHITE));
		assert_eq!(classed(&[OPEN, DISABLED], true), (None, COLOR_8_UPPERGRAY));
	}
}
