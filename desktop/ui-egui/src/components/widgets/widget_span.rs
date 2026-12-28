use super::buttons::text_button::{self, TextButtonShape};
use super::buttons::{self, icon_button};
use super::inputs;
use super::inputs::corner_radius_input::CornerRadiusInputEvent;
use super::inputs::dropdown_input::DropdownInputEvent;
use super::inputs::math_expression_input::MathExpressionInputEvent;
use super::inputs::number_input::{IncrementDirection, NumberInputEvent};
use super::inputs::slider_input::SliderInputEvent;
use super::inputs::transfer_curve_input::TransferCurveInputEvent;
use super::inputs::visual_color_pickers_input::VisualColorPickersInputEvent;
use super::inputs::working_colors_input::WorkingColorsInputEvent;
use super::labels::{icon_label, image_label, progress_bar, separator, shortcut_label, text_label};
use super::widget_layout::{self, SpanClass, SpanStyle};
use crate::components::editor::{self, Cx};
use crate::components::floating_menus::color_picker;
use crate::components::floating_menus::menu_list::MenuSearch;
use crate::components::layout::flex::{self, FlexItem};
use crate::components::layout::place;
use crate::managers::file_drop::DropTarget;
use crate::stores::color_picker::{ColorPickerEvent, EYEDROPPER_CONFIRMATION_TIMEOUT};
use crate::utility_functions::{drag_out, widget_click};
use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutTarget, Widget, WidgetId, WidgetInstance};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::ColorInput;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{self, ColorPresetsInputUpdate};
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::SeparatorDirection;
use graphite_wasm_wrapper::EditorCommand;
use serde_json::{Value, json};

const NARROW_HEIGHT: f32 = 20.;
const STATUS_BAR_PROGRESS_WIDTH: f32 = 80.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Direction {
	Row,
	Column,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WidgetRef {
	pub target: LayoutTarget,
	pub id: WidgetId,
}

impl WidgetRef {
	pub(crate) fn new(target: LayoutTarget, instance: &WidgetInstance) -> Self {
		Self { target, id: instance.widget_id }
	}

	pub(crate) fn commit(&self, cx: &mut Cx, value: Value) {
		cx.send(EditorCommand::WidgetValueCommit {
			layout_target: self.target,
			widget_id: self.id.0,
			value: any(value),
		});
	}

	pub(crate) fn update(&self, cx: &mut Cx, value: Value, resend_widget: bool) {
		cx.send(self.update_command(value, resend_widget));
	}

	pub(crate) fn update_command(&self, value: Value, resend_widget: bool) -> EditorCommand {
		EditorCommand::WidgetValueUpdate {
			layout_target: self.target,
			widget_id: self.id.0,
			value: any(value),
			resend_widget,
		}
	}

	pub(crate) fn commit_and_update(&self, cx: &mut Cx, value: Value, resend_widget: bool) {
		cx.send(self.commit_and_update_command(value, resend_widget));
	}

	pub(crate) fn commit_and_update_command(&self, value: Value, resend_widget: bool) -> EditorCommand {
		EditorCommand::WidgetValueCommitAndUpdate {
			layout_target: self.target,
			widget_id: self.id.0,
			value: any(value),
			resend_widget,
		}
	}

	/// Ends the step of history that the widget began.
	pub(crate) fn end_transaction(&self, cx: &mut Cx) {
		if !self.is_in_color_picker() {
			cx.send(EditorCommand::EndTransaction {});
		}
	}

	/// Whether the widget's changes are part of the color picker's own step, which goes on until that closes.
	fn is_in_color_picker(&self) -> bool {
		matches!(self.target, LayoutTarget::ColorPickerPickersAndGradient | LayoutTarget::ColorPickerDetails)
	}

	pub(crate) fn search(&self, cx: &mut Cx, search: MenuSearch) {
		cx.send(EditorCommand::SearchMenu {
			layout_target: self.target,
			widget_id: self.id.0,
			value_path: search.value_path,
			search: search.search,
		});
	}
}

fn any(value: Value) -> graphite_wasm_wrapper::editor_commands::Any {
	serde_json::from_value(value).expect("`Any` takes any JSON value")
}

pub(crate) fn flex_item(ui: &Ui, instance: &WidgetInstance) -> FlexItem {
	match &*instance.widget {
		Widget::BreadcrumbTrailButtons(widget) => buttons::breadcrumb_trail_buttons::flex(ui, widget),
		Widget::CheckboxInput(widget) => inputs::checkbox_input::flex(ui, widget),
		Widget::ColorComparisonInput(widget) => inputs::color_comparison_input::flex(ui, widget),
		Widget::ColorInput(widget) => inputs::color_input::flex(ui, widget),
		Widget::ColorPresetsInput(widget) => inputs::color_presets_input::flex(ui, widget),
		Widget::CornerRadiusInput(widget) => inputs::corner_radius_input::flex(ui, widget),
		Widget::TransferCurveInput(widget) => inputs::transfer_curve_input::flex(ui, widget),
		Widget::DropdownInput(widget) => inputs::dropdown_input::flex(ui, instance.widget_id, widget),
		Widget::IconButton(widget) => icon_button::flex(ui, widget),
		Widget::IconLabel(widget) => icon_label::flex(ui, widget),
		Widget::ImageButton(widget) => buttons::image_button::flex(ui, widget),
		Widget::ImageLabel(widget) => image_label::flex(ui, widget),
		Widget::MathExpressionInput(widget) => inputs::math_expression_input::flex(ui, widget),
		Widget::ShortcutLabel(widget) => shortcut_label::flex(ui, widget),
		Widget::NumberInput(widget) => inputs::number_input::flex(ui, widget),
		Widget::ParameterChainToggle(widget) => buttons::parameter_chain_toggle::flex(ui, widget),
		Widget::ParameterExposeButton(widget) => buttons::parameter_expose_button::flex(ui, widget),
		Widget::ReferencePointInput(widget) => inputs::reference_point_input::flex(ui, widget),
		Widget::PopoverButton(widget) => buttons::popover_button::flex(ui, widget),
		Widget::ProgressBar(_) => progress_bar::flex(),
		Widget::RadioInput(widget) => inputs::radio_input::flex(ui, widget),
		Widget::RibbonButton(widget) => buttons::ribbon_button::flex(ui, widget),
		Widget::Separator(widget) => separator::flex(ui, widget),
		Widget::SliderInput(widget) => inputs::slider_input::flex(ui, widget),
		Widget::TextAreaInput(widget) => inputs::text_area_input::flex(ui, widget),
		Widget::TextButton(widget) => text_button::flex(ui, widget),
		Widget::TextInput(widget) => inputs::text_input::flex(ui, widget),
		Widget::TextLabel(widget) => text_label::flex(ui, widget),
		Widget::VisualColorPickersInput(widget) => inputs::visual_color_pickers_input::flex(ui, widget),
		Widget::WorkingColorsInput(widget) => inputs::working_colors_input::flex(ui, widget),
	}
}

pub(crate) fn sibling_margin(previous: &Widget, widget: &Widget, style: SpanStyle) -> f32 {
	match style.class {
		SpanClass::StatusBarHints => match (previous, widget) {
			(Widget::TextLabel(label), Widget::ShortcutLabel(_)) if !label.bold => 12.,
			(Widget::TextLabel(_) | Widget::ShortcutLabel(_), Widget::TextLabel(_) | Widget::ShortcutLabel(_)) => 4.,
			_ => 0.,
		},
		SpanClass::StatusBarInfo => match (previous, widget) {
			(Widget::TextLabel(_), Widget::TextLabel(_)) => 4.,
			(Widget::TextLabel(_), Widget::ProgressBar(_)) => 8.,
			_ => 0.,
		},
		_ => match (previous, widget) {
			(Widget::CheckboxInput(_), Widget::TextLabel(_)) => 8.,
			(Widget::ImageButton(_), Widget::ImageButton(_)) | (Widget::ImageLabel(_), Widget::ImageLabel(_)) => 8.,
			_ => text_button_margin(previous, widget),
		},
	}
}

pub(crate) fn text_button_margin(previous: &Widget, widget: &Widget) -> f32 {
	match (previous, widget) {
		(Widget::TextButton(previous), Widget::TextButton(button)) if previous.menu_list_children.is_empty() && button.menu_list_children.is_empty() => text_button::SIBLING_MARGIN,
		_ => 0.,
	}
}

fn bold_hint_padding(widget: &Widget, style: SpanStyle) -> f32 {
	match (widget, style.class) {
		(Widget::TextLabel(label), SpanClass::StatusBarHints) if label.bold => 4.,
		_ => 0.,
	}
}

fn class_min_width(widget: &Widget, style: SpanStyle) -> f32 {
	match (widget, style.class) {
		(Widget::TextButton(button), SpanClass::DialogButtons) if button.sizing.min_width.is_none() => 96.,
		(Widget::NumberInput(input), SpanClass::Popover | SpanClass::ControlBar) if input.sizing.min_width.is_none() => 80.,
		(Widget::TextInput(input), SpanClass::Popover | SpanClass::ControlBar) if input.sizing.min_width.is_none() => 80.,
		(Widget::TextAreaInput(_), SpanClass::Popover | SpanClass::ControlBar) => 80.,
		_ => 0.,
	}
}

fn text_button_shape(style: SpanStyle) -> TextButtonShape {
	TextButtonShape {
		start_aligned: style.class == SpanClass::DialogColumn2,
		faded: style.class == SpanClass::StatusBarInfo,
		..Default::default()
	}
}

fn flex_item_in(ui: &Ui, instance: &WidgetInstance, style: SpanStyle) -> FlexItem {
	match (&*instance.widget, style.class) {
		(Widget::ProgressBar(_), SpanClass::StatusBarInfo) => FlexItem::fixed(STATUS_BAR_PROGRESS_WIDTH),
		_ => flex_item(ui, instance),
	}
}

pub(crate) fn flex_items(ui: &Ui, widgets: &[WidgetInstance], style: SpanStyle) -> Vec<FlexItem> {
	let mut items = Vec::with_capacity(widgets.len());
	for (index, instance) in widgets.iter().enumerate() {
		let mut item = flex_item_in(ui, instance, style);
		if index > 0 {
			item.margin_left += sibling_margin(&widgets[index - 1].widget, &instance.widget, style);
		}
		let padding = bold_hint_padding(&instance.widget, style);
		item.basis += 2. * padding;
		item.min = (item.min + 2. * padding).max(class_min_width(&instance.widget, style));
		items.push(item);
	}
	items
}

pub(crate) fn natural_width(ui: &Ui, widgets: &[WidgetInstance], style: SpanStyle) -> f32 {
	natural_and_least_widths(ui, widgets, style).0
}

pub(crate) fn natural_and_least_widths(ui: &Ui, widgets: &[WidgetInstance], style: SpanStyle) -> (f32, f32) {
	let items = flex_items(ui, widgets, style);
	widgets.iter().zip(&items).fold((0., 0.), |(natural, least), (instance, item)| {
		let wraps = matches!(&*instance.widget, Widget::TextLabel(label) if label.multiline);
		let width = item.natural();
		(natural + item.margin_left + width, least + item.margin_left + if wraps { item.min } else { width })
	})
}

pub(crate) fn widget_height(ui: &Ui, instance: &WidgetInstance, target: LayoutTarget, width: f32, style: SpanStyle) -> f32 {
	match &*instance.widget {
		Widget::MathExpressionInput(input) => inputs::math_expression_input::height(ui, widget_id(target, instance), input, width),
		Widget::TextLabel(label) => text_label::height(ui, label, width, style.widget_height),
		Widget::TextAreaInput(_) => inputs::text_area_input::height(ui, widget_id(target, instance)),
		Widget::SliderInput(input) => inputs::slider_input::height(ui, input, style.widget_height),
		Widget::TransferCurveInput(_) => inputs::transfer_curve_input::height(ui, width),
		Widget::VisualColorPickersInput(input) => inputs::visual_color_pickers_input::height(ui, input),
		Widget::WorkingColorsInput(input) => inputs::working_colors_input::height(ui, input),
		Widget::ColorPresetsInput(input) => inputs::color_presets_input::height(ui, input),
		Widget::ColorComparisonInput(input) => inputs::color_comparison_input::height(ui, input),
		Widget::CornerRadiusInput(_) => inputs::corner_radius_input::height(ui, style.widget_height, style.class == SpanClass::CornersInTwoRows),
		Widget::ImageLabel(label) => image_label::height(ui, label, width),
		Widget::ImageButton(button) => buttons::image_button::height(ui, button),
		Widget::IconLabel(label) => icon_label::height(ui, label, style.widget_height),
		Widget::Separator(separator) => separator::height(ui, separator, style.widget_height),
		_ => style.widget_height,
	}
}

pub(crate) fn narrow_rect(rect: Rect, narrow: bool) -> Rect {
	if narrow { Rect::from_center_size(rect.center(), vec2(rect.width(), NARROW_HEIGHT)) } else { rect }
}

pub(crate) fn height_in_row(ui: &Ui, instance: &WidgetInstance, target: LayoutTarget, width: f32, style: SpanStyle) -> f32 {
	let height = widget_height(ui, instance, target, width, style);
	let height = match &*instance.widget {
		Widget::TextLabel(label) if label.multiline => (height - 2. * text_label::MULTILINE_MARGIN).max(style.widget_height),
		_ => height,
	};
	height + 2. * style.margin()
}

pub(crate) fn row_height(ui: &Ui, widgets: &[WidgetInstance], widths: &[f32], target: LayoutTarget, style: SpanStyle) -> f32 {
	widgets
		.iter()
		.zip(widths)
		.map(|(instance, width)| height_in_row(ui, instance, target, *width, style))
		.fold(style.row_height, f32::max)
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, widgets: &[WidgetInstance], direction: Direction, target: LayoutTarget, style: SpanStyle) {
	let available = ui.available_width();
	match direction {
		Direction::Row => {
			let placed = flex::place(&flex_items(ui, widgets, style), available);
			let height = row_height(ui, widgets, &flex::widths(&placed), target, style);
			let (rect, _) = ui.allocate_exact_size(vec2(available, height), Sense::hover());
			show_items(ui, cx, widgets, &placed, rect, target, style);
		}
		Direction::Column => {
			for (index, instance) in widgets.iter().enumerate() {
				if index > 0 {
					ui.add_space(text_button_margin(&widgets[index - 1].widget, &instance.widget));
				}
				let height = widget_height(ui, instance, target, available, style);
				let (rect, _) = ui.allocate_exact_size(vec2(available, height), Sense::hover());
				show_widget(ui, cx, instance, rect, target, style);
			}
		}
	}
}

pub(crate) fn show_row_in(ui: &mut Ui, cx: &mut Cx, widgets: &[WidgetInstance], rect: Rect, target: LayoutTarget, style: SpanStyle) {
	let placed = flex::place(&flex_items(ui, widgets, style), rect.width());
	show_items(ui, cx, widgets, &placed, rect, target, style);
}

pub(crate) fn show_items(ui: &mut Ui, cx: &mut Cx, widgets: &[WidgetInstance], placed: &[(f32, f32)], rect: Rect, target: LayoutTarget, style: SpanStyle) {
	let mut left = rect.min.x;
	if style.class == SpanClass::Centered
		&& let Some((x, width)) = placed.last()
	{
		left += ((rect.width() - (x + width)) / 2.).max(0.);
	}
	for (instance, (x, width)) in widgets.iter().zip(placed) {
		show_in_slot(ui, cx, instance, Rect::from_min_size(pos2(left + x, rect.min.y), vec2(*width, rect.height())), target, style);
	}
}

pub(crate) fn show_in_slot(ui: &mut Ui, cx: &mut Cx, instance: &WidgetInstance, slot: Rect, target: LayoutTarget, style: SpanStyle) {
	let padding = bold_hint_padding(&instance.widget, style);
	let width = slot.width() - 2. * padding;
	let height = match &*instance.widget {
		// Its line has its own margins within the row
		Widget::Separator(separator) if separator.direction == SeparatorDirection::Horizontal => style.row_height,
		_ => widget_height(ui, instance, target, width, style),
	};
	let top = match &*instance.widget {
		Widget::TextLabel(label) if label.multiline => slot.min.y + style.margin() - text_label::MULTILINE_MARGIN,
		Widget::Separator(separator) if separator.direction == SeparatorDirection::Horizontal => slot.min.y,
		_ => slot.min.y + ((style.row_height - height) / 2.).max(style.margin()),
	};
	show_widget(ui, cx, instance, Rect::from_min_size(pos2(slot.min.x + padding, top), vec2(width, height)), target, style);
}

pub(crate) fn widget_id(target: LayoutTarget, instance: &WidgetInstance) -> Id {
	Id::unique(("widget", target, instance.widget_id.0))
}

pub(crate) fn show_widget(ui: &mut Ui, cx: &mut Cx, instance: &WidgetInstance, rect: Rect, target: LayoutTarget, style: SpanStyle) {
	let id = widget_id(target, instance);
	let widget = WidgetRef::new(target, instance);

	match &*instance.widget {
		Widget::CheckboxInput(props) => {
			if place(ui, rect, |ui| ui.add(inputs::checkbox_input::CheckboxInput::new(id, props))).changed() {
				focus_if_in_dialog(ui, target, id);
				widget.commit_and_update(cx, json!(props.mixed || !props.checked), true);
			}
		}
		Widget::ColorComparisonInput(props) => {
			if place(ui, rect, |ui| ui.add(inputs::color_comparison_input::ColorComparisonInput::new(id, props))).changed() {
				widget.commit_and_update(cx, Value::Null, true);
			}
		}
		Widget::ColorInput(props) => {
			let events = place(ui, rect, |ui| {
				inputs::color_input::ColorInput::new(id, props).show(ui, |ui, spawner, picker, open| color_picker::show(ui, cx, id, spawner, picker, open))
			})
			.inner;
			send_color_input(cx, widget, props, events);
		}
		Widget::ColorPresetsInput(props) => {
			if let Some(update) = place(ui, rect, |ui| inputs::color_presets_input::ColorPresetsInput::new(id, props).show(ui)).update {
				let value = serde_json::to_value(&update).unwrap_or(Value::Null);
				match update {
					ColorPresetsInputUpdate::Preset(_) => widget.commit_and_update(cx, value, true),
					ColorPresetsInputUpdate::ToggleEyedropper => {
						if !cx.stores.color_picker.eyedropper_active {
							cx.stores.color_picker.eyedropper_clicked_at = Some(ui.input(|input| input.time));
							ui.ctx().request_repaint_after_secs(EYEDROPPER_CONFIRMATION_TIMEOUT);
						}
						widget.update(cx, value, true);
					}
				}
			}
		}
		Widget::CornerRadiusInput(props) => {
			let output = place(ui, rect, |ui| {
				inputs::corner_radius_input::CornerRadiusInput::new(id, props)
					.two_rows(style.class == SpanClass::CornersInTwoRows)
					.show(ui)
			});
			send_corner_radius_input(cx, widget, output.events);
		}
		Widget::DropdownInput(props) => {
			let output = place(ui, rect, |ui| {
				inputs::dropdown_input::DropdownInput::new(id, instance.widget_id, props)
					.search_reply(cx.stores.menu_search.reply.as_ref())
					.show(ui)
			});
			if output.file_dragged_over {
				let target = DropTarget::Widget {
					layout_target: widget.target,
					widget_id: widget.id,
				};
				editor::frame(ui.ctx(), |frame| frame.claimed_drop = Some(target));
			}
			send_dropdown_input(cx, widget, output.events);
		}
		Widget::ParameterChainToggle(props) => {
			if place(ui, rect, |ui| ui.add(buttons::parameter_chain_toggle::ParameterChainToggle::new(id, props))).clicked() {
				widget.commit_and_update(cx, Value::Null, true);
			}
		}
		Widget::ParameterExposeButton(props) => {
			if place(ui, rect, |ui| ui.add(buttons::parameter_expose_button::ParameterExposeButton::new(id, props))).clicked() {
				widget.commit_and_update(cx, Value::Null, true);
			}
		}
		Widget::IconButton(props) => {
			let response = place(ui, rect, |ui| ui.add(icon_button::IconButton::new(id, props).min_height(style.widget_height)));
			let dragged_out = props.drags_out && !props.disabled && drag_out::offer(ui, &response, || widget.commit_and_update_command(Value::Null, true));
			if response.clicked() && !dragged_out {
				widget.commit_and_update(cx, Value::Null, true);
			}
		}
		Widget::IconLabel(props) => {
			place(ui, rect, |ui| ui.add(icon_label::IconLabel::new(id, props)));
		}
		Widget::ShortcutLabel(props) => {
			place(ui, rect, |ui| ui.add(shortcut_label::ShortcutLabel::new(props)));
		}
		Widget::ProgressBar(props) => {
			place(ui, rect, |ui| progress_bar::ProgressBar::new(id, props.fraction).show(ui, props));
		}
		Widget::ImageLabel(props) => {
			place(ui, rect, |ui| ui.add(image_label::ImageLabel::new(id, props, cx.stores.layout_generation)));
		}
		Widget::ImageButton(props) => {
			if place(ui, rect, |ui| ui.add(buttons::image_button::ImageButton::new(id, props))).clicked() {
				widget.commit_and_update(cx, Value::Null, true);
			}
		}
		Widget::MathExpressionInput(props) => {
			let output = place(ui, rect, |ui| {
				inputs::math_expression_input::MathExpressionInput::new(id, props, widget.id, &cx.stores.math_expression).show(ui)
			});
			send_math_expression_input(cx, widget, props, output.events);
		}
		Widget::NumberInput(props) => {
			let output = place(ui, rect, |ui| {
				inputs::number_input::NumberInput::new(id, props).leaves_transaction_open(widget.is_in_color_picker()).show(ui)
			});
			send_number_input(cx, widget, props, output.events);
		}
		Widget::ReferencePointInput(props) => {
			let mut value = props.value;
			if place(ui, rect, |ui| ui.add(inputs::reference_point_input::ReferencePointInput::new(id, props, &mut value))).changed() {
				widget.commit_and_update(cx, json!(value), true);
			}
		}
		Widget::TransferCurveInput(props) => {
			for event in place(ui, rect, |ui| inputs::transfer_curve_input::TransferCurveInput::new(id, props).show(ui)).events {
				match event {
					TransferCurveInputEvent::Commit => widget.commit(cx, Value::Null),
					TransferCurveInputEvent::Update(update) => widget.update(cx, serde_json::to_value(update).unwrap_or(Value::Null), false),
				}
			}
		}
		Widget::SliderInput(props) => {
			let output = place(ui, rect, |ui| inputs::slider_input::SliderInput::new(id, props).show(ui));
			send_slider_input(cx, widget, output.events);
		}
		Widget::VisualColorPickersInput(props) => {
			let input = inputs::visual_color_pickers_input::VisualColorPickersInput::new(id, props).shift_click_shortcut(&cx.stores.tooltip.shift_click_shortcut);
			let output = place(ui, rect, |ui| input.show(ui));
			send_visual_color_pickers_input(cx, widget, output.events);
		}
		Widget::PopoverButton(props) => {
			let context_menu_shown = cx.stores.context_menu.shown_for(id);
			let output = place(ui, rect, |ui| {
				buttons::popover_button::PopoverButton::new(id, props)
					.context_menu_shown(context_menu_shown)
					.show(ui, |ui| widget_layout::show(ui, cx, &props.popover_layout, target, buttons::popover_button::CONTENTS_STYLE))
			});
			if let Some(anchor) = output.context_menu_anchor {
				cx.stores.context_menu.request(anchor);
				widget.update(cx, Value::Null, false);
			}
		}
		Widget::RadioInput(props) => {
			let mut selected_index = props.selected_index;
			if place(ui, rect, |ui| ui.add(inputs::radio_input::RadioInput::new(id, props, &mut selected_index))).changed()
				&& let Some(index) = selected_index
			{
				widget.commit_and_update(cx, json!(index), true);
			}
		}
		Widget::RibbonButton(props) => {
			let start = |value: &str| widget.update_command(json!(value), false);
			if let Some(value) = place(ui, rect, |ui| buttons::ribbon_button::RibbonButton::new(id, props).show(ui, &start)).picked {
				widget.update(cx, json!(value), false);
			}
		}
		Widget::Separator(props) => {
			place(ui, rect, |ui| ui.add(separator::Separator::new(props)));
		}
		Widget::WorkingColorsInput(props) => {
			let output = place(ui, rect, |ui| {
				inputs::working_colors_input::WorkingColorsInput::new(id, props).show(ui, |ui, id, spawner, picker, open| color_picker::show(ui, cx, id, spawner, picker, open))
			});
			send_working_colors_input(cx, output.inner);
		}
		Widget::TextAreaInput(props) => {
			let mut text = props.value.clone();
			let input = inputs::text_area_input::TextAreaInput::new(id, props, &mut text).fills_panel(target == LayoutTarget::DataPanel);
			if place(ui, rect, |ui| ui.add(input)).changed() {
				widget.commit_and_update(cx, json!(text), false);
			}
		}
		Widget::TextButton(props) => {
			let shape = text_button_shape(style);
			let output = place(ui, rect, |ui| {
				text_button::TextButton::new(id, props)
					.shape(shape)
					.searchable(instance.widget_id, cx.stores.menu_search.reply.as_ref())
					.show(ui)
			});
			let clicked = widget_click::clicked(ui, &output.response, true);
			let dragged_out = props.drags_out && !props.disabled && drag_out::offer(ui, &output.response, || widget.commit_and_update_command(json!([]), true));
			if clicked && props.menu_list_children.is_empty() && !dragged_out {
				focus_if_in_dialog(ui, target, id);
				widget.commit_and_update(cx, json!([]), true);
			}
			if let Some(path) = output.selected_entry_value_path {
				widget.commit_and_update(cx, json!(path), false);
			}
			if let Some(search) = output.search {
				widget.search(cx, search);
			}
		}
		Widget::BreadcrumbTrailButtons(props) => {
			let output = place(ui, rect, |ui| buttons::breadcrumb_trail_buttons::BreadcrumbTrailButtons::new(id, props).show(ui));
			if let Some(index) = output.clicked_index {
				widget.commit_and_update(cx, json!(index), true);
			}
		}
		Widget::TextInput(props) => {
			let mut text = props.value.clone();
			if place(ui, rect, |ui| ui.add(inputs::text_input::TextInput::new(id, props, &mut text))).changed() {
				widget.commit_and_update(cx, json!(text), true);
			}
		}
		Widget::TextLabel(props) => {
			// The paragraphs of a dialog can be copied
			let selectable = props.multiline && matches!(target, LayoutTarget::DialogColumn1 | LayoutTarget::DialogColumn2);
			let ellipsis = matches!(style.class, SpanClass::Ellipsis | SpanClass::StatusBarInfo);
			let label = text_label::TextLabel::new(id, props).ellipsis(ellipsis).also_selectable(selectable);
			place(ui, rect, |ui| ui.add(label));
		}
	}
}

/// Gives what was clicked in a dialog the focus, as browsers do, so the keyboard can press it again. Elsewhere, keys go to the editor.
fn focus_if_in_dialog(ui: &Ui, target: LayoutTarget, id: Id) {
	if matches!(target, LayoutTarget::DialogColumn1 | LayoutTarget::DialogColumn2 | LayoutTarget::DialogButtons) {
		ui.memory_mut(|memory| memory.request_focus(id));
	}
}

fn send_color_input(cx: &mut Cx, widget: WidgetRef, props: &ColorInput, events: Vec<ColorPickerEvent>) {
	for event in events {
		match event {
			ColorPickerEvent::ColorChanged(detail) => widget.update(cx, serde_json::to_value(&detail).unwrap_or(Value::Null), false),
			ColorPickerEvent::StartHistoryTransaction => widget.commit(cx, json!(props.value)),
			ColorPickerEvent::CommitHistoryTransaction => {}
		}
	}
}

fn send_visual_color_pickers_input(cx: &mut Cx, widget: WidgetRef, events: Vec<VisualColorPickersInputEvent>) {
	for event in events {
		match event {
			VisualColorPickersInputEvent::StartHistoryTransaction | VisualColorPickersInputEvent::CommitHistoryTransaction => widget.commit(cx, Value::Null),
			VisualColorPickersInputEvent::Update(update) => widget.update(cx, serde_json::to_value(update).unwrap_or(Value::Null), false),
			VisualColorPickersInputEvent::Dragging(dragging) => cx.stores.color_picker.is_dragging = dragging,
		}
	}
}

fn send_corner_radius_input(cx: &mut Cx, widget: WidgetRef, events: Vec<CornerRadiusInputEvent>) {
	for event in events {
		match event {
			CornerRadiusInputEvent::Update(update) => widget.update(cx, serde_json::to_value(update).unwrap_or(Value::Null), true),
			CornerRadiusInputEvent::StartHistoryTransaction => widget.commit(cx, Value::Null),
			CornerRadiusInputEvent::CommitHistoryTransaction => widget.end_transaction(cx),
			CornerRadiusInputEvent::PointerLock => cx.send(EditorCommand::AppWindowPointerLock {}),
		}
	}
}

fn send_dropdown_input(cx: &mut Cx, widget: WidgetRef, events: Vec<DropdownInputEvent>) {
	for event in events {
		match event {
			DropdownInputEvent::Preview(index) | DropdownInputEvent::Revert(index) => widget.update(cx, json!(index), false),
			DropdownInputEvent::Commit(index) => widget.commit_and_update(cx, json!(index), true),
			DropdownInputEvent::Search(search) => widget.search(cx, search),
		}
	}
}

fn send_math_expression_input(cx: &mut Cx, widget: WidgetRef, props: &input_widgets::MathExpressionInput, events: Vec<MathExpressionInputEvent>) {
	for event in events {
		match event {
			MathExpressionInputEvent::Analyze { source, caret, asked } => {
				if caret.is_some() {
					cx.stores.math_expression.analyses.remove(&widget.id.0);
				}
				cx.send(EditorCommand::AnalyzeMathExpression {
					layout_target: widget.target,
					widget_id: widget.id.0,
					source,
					caret: caret.map(|caret| caret as u32),
					asked,
				})
			}
			MathExpressionInputEvent::Evaluate(source) => cx.send(EditorCommand::EvaluateMathExpression { widget_id: widget.id.0, source }),
			MathExpressionInputEvent::CommitText(text) => widget.commit_and_update(cx, json!(text), true),
			MathExpressionInputEvent::UpdateText(text) => widget.update(cx, json!(text), true),
			MathExpressionInputEvent::StartHistoryTransaction => widget.commit(cx, json!(props.value)),
			MathExpressionInputEvent::CommitHistoryTransaction => widget.end_transaction(cx),
			MathExpressionInputEvent::PointerLock => cx.send(EditorCommand::AppWindowPointerLock {}),
		}
	}
}

fn send_working_colors_input(cx: &mut Cx, events: Vec<WorkingColorsInputEvent>) {
	for event in events {
		match event {
			WorkingColorsInputEvent::PrimaryColorChanged(color) => cx.send(EditorCommand::UpdatePrimaryColor { color }),
			WorkingColorsInputEvent::SecondaryColorChanged(color) => cx.send(EditorCommand::UpdateSecondaryColor { color }),
		}
	}
}

fn send_number_input(cx: &mut Cx, widget: WidgetRef, props: &input_widgets::NumberInput, events: Vec<NumberInputEvent>) {
	for event in events {
		match event {
			NumberInputEvent::Value(value) => widget.update(cx, json!(value), true),
			NumberInputEvent::CommitText(text) => widget.update(cx, json!(text), true),
			NumberInputEvent::StartHistoryTransaction => widget.commit(cx, json!(props.value)),
			NumberInputEvent::CommitHistoryTransaction => widget.end_transaction(cx),
			NumberInputEvent::IncrementCallback(IncrementDirection::Increase) => widget.commit_and_update(cx, json!({ "increment": "Increase" }), false),
			NumberInputEvent::IncrementCallback(IncrementDirection::Decrease) => widget.commit_and_update(cx, json!({ "increment": "Decrease" }), false),
			NumberInputEvent::PointerLock => cx.send(EditorCommand::AppWindowPointerLock {}),
			NumberInputEvent::ExactValue(_) | NumberInputEvent::Digit(_) => {}
		}
	}
}

fn send_slider_input(cx: &mut Cx, widget: WidgetRef, events: Vec<SliderInputEvent>) {
	for event in events {
		match event {
			SliderInputEvent::StartHistoryTransaction => widget.commit(cx, Value::Null),
			SliderInputEvent::Update(intent) => widget.update(cx, serde_json::to_value(intent).unwrap_or(Value::Null), false),
			SliderInputEvent::Dragging(dragging) => cx.stores.color_picker.is_dragging = dragging,
		}
	}
}

#[cfg(test)]
mod tests;
