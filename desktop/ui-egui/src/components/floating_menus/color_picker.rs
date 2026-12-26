use crate::components::editor::{self, Cx, Unmount, keep_mounted, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex::{self, FlexItem};
use crate::components::layout::floating_menu::{FloatingMenu, MenuType};
use crate::components::widgets::inputs::{field_input, visual_color_pickers_input};
use crate::components::widgets::labels::text_label;
use crate::components::widgets::widget_layout::{self, SpanClass, SpanStyle};
use crate::components::widgets::widget_span;
use crate::stores::color_picker::ColorPickerEvent;
use crate::theme;
use egui::class::Classes;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, ContainerAtom, Direction, Id, IdSalt, Key, Modifiers, Rect, Sense, TextWrapMode, Ui, Vec2, pos2, vec2};
use graphene_std::color::SRGBA8;
use graphene_std::vector::style::FillChoice;
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutTarget, Widget, WidgetInstance};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;
use graphite_wasm_wrapper::EditorCommand;
use graphite_wasm_wrapper::editor_commands::FillChoiceSRGBA8;

const DETAILS_MARGIN: f32 = 16.;
const DETAILS_WIDTH: f32 = 200.;
const DETAILS_ROW_MARGIN: f32 = 8.;
const SLIDER_ROW_MARGIN: f32 = 8.;
const SLIDER_NUMBER_INPUT_MARGIN_TOP: f32 = 8.;
const SLIDER_NUMBER_INPUT_MARGIN: f32 = 8.;
const SLIDER_NUMBER_INPUT_WIDTH: f32 = 24. + 8. + 24.;
const LABEL_WIDTH: f32 = 34.;
const PICKERS_AND_GRADIENT: LayoutTarget = LayoutTarget::ColorPickerPickersAndGradient;
const DETAILS: LayoutTarget = LayoutTarget::ColorPickerDetails;
const AWAIT_LAYOUTS_TIMEOUT: f64 = 0.05;
const STYLE: SpanStyle = SpanStyle {
	row_height: 24.,
	widget_height: 24.,
	class: SpanClass::Default,
};

#[derive(Clone, Debug)]
pub(crate) struct ColorPickerStyle {
	pub span: SpanStyle,
	pub pickers_and_gradient_width: f32,
	pub slider_row_margin: f32,
	pub slider_number_input_margin_top: f32,
	pub slider_number_input_margin: f32,
	pub slider_number_input_width: f32,
	pub details_margin: f32,
	pub details_width: f32,
	pub details_row_margin: f32,
	pub label_width: f32,
}

impl WidgetStyle for ColorPickerStyle {}

pub(crate) fn style(_: &StyleArgs<'_>) -> ColorPickerStyle {
	ColorPickerStyle {
		span: STYLE,
		pickers_and_gradient_width: visual_color_pickers_input::WIDTH,
		slider_row_margin: SLIDER_ROW_MARGIN,
		slider_number_input_margin_top: SLIDER_NUMBER_INPUT_MARGIN_TOP,
		slider_number_input_margin: SLIDER_NUMBER_INPUT_MARGIN,
		slider_number_input_width: SLIDER_NUMBER_INPUT_WIDTH,
		details_margin: DETAILS_MARGIN,
		details_width: DETAILS_WIDTH,
		details_row_margin: DETAILS_ROW_MARGIN,
		label_width: LABEL_WIDTH,
	}
}

pub(crate) struct ColorPickerProps<'a> {
	pub color_or_gradient: &'a FillChoice<SRGBA8>,
	pub allow_none: bool,
	pub disabled: bool,
	pub direction: MenuDirection,
}

fn menu_id(id: Id) -> Id {
	id.with("color_picker")
}

pub(crate) fn content_size(ui: &Ui, id: Id) -> Vec2 {
	FloatingMenu::content_size(ui.ctx(), menu_id(id))
}

pub(crate) fn show(ui: &Ui, cx: &mut Cx, id: Id, spawner: Rect, props: &ColorPickerProps, open: &mut bool) -> Vec<ColorPickerEvent> {
	handle_open_change(ui, cx, id, props, *open);

	// Another picker may have opened, which takes over from this one
	if cx.stores.color_picker.owner != Some(id) {
		if *open {
			*open = false;
			handle_open_change(ui, cx, id, props, false);
		}
		return Vec::new();
	}
	keep_mounted(ui, id, Mount);
	let store = &mut cx.stores.color_picker;
	let events = std::mem::take(&mut store.events);

	let time = ui.input(|input| input.time);
	if let Some(since) = store.awaiting_layouts_since {
		let remaining = since + AWAIT_LAYOUTS_TIMEOUT - time;
		if remaining > 0. {
			editor::frame(ui.ctx(), |frame| frame.open_floating_menus += 1);
			ui.ctx().request_repaint_after_secs(remaining as f32);
			return events;
		}
		store.awaiting_layouts_since = None;
	}

	let eyedropper_active = store.eyedropper_active;
	if eyedropper_active && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
		cx.send(EditorCommand::CancelColorPickerEyedropper {});
	}

	let escape_closes = !cx.stores.color_picker.is_dragging && !eyedropper_active;
	let stray_closes = escape_closes && !cx.stores.color_picker.awaiting_pointer_return;
	FloatingMenu::new(menu_id(id), spawner, MenuType::Popover, props.direction.clone())
		.stray_closes(stray_closes)
		.escape_closes(escape_closes)
		.canvas_press_closes(!eyedropper_active)
		.hover_transfer(id)
		.show(ui, open, |ui| show_contents(ui, cx));
	follow_eyedropper_pointer(ui, cx);

	handle_open_change(ui, cx, id, props, *open);
	events
}

fn follow_eyedropper_pointer(ui: &Ui, cx: &mut Cx) {
	let over_popover = ui.ctx().pointer_hover_pos().is_some_and(|pointer| editor::frame(ui.ctx(), |frame| frame.in_floating_menu(pointer)));
	let store = &mut cx.stores.color_picker;
	if over_popover && !store.eyedropper_active {
		store.awaiting_pointer_return = false;
	}

	// The editor doesn't hear of the pointer while it's over a menu, so the preview would stay where it entered
	let hides_preview = over_popover && store.eyedropper_active;
	if hides_preview && !store.eyedropper_preview_hidden {
		cx.send(EditorCommand::HideColorPickerEyedropperPreview {});
	}
	cx.stores.color_picker.eyedropper_preview_hidden = hides_preview;
}

fn handle_open_change(ui: &Ui, cx: &mut Cx, id: Id, props: &ColorPickerProps, is_open: bool) {
	let last_open_id = id.with("last_open");
	let last_open = take_state(ui, last_open_id).unwrap_or(false);
	keep_state(ui, last_open_id, is_open);
	if is_open == last_open {
		return;
	}

	if is_open {
		let time = ui.input(|input| input.time);
		cx.stores.color_picker.set_callbacks(id, time);
		cx.send(EditorCommand::OpenColorPicker {
			initial_value: FillChoiceSRGBA8(props.color_or_gradient.clone()),
			allow_none: props.allow_none,
			disabled: props.disabled,
		});
	} else {
		cx.stores.color_picker.clear_callbacks(id);
		cx.send(EditorCommand::CloseColorPicker {});
	}
}

#[derive(Clone)]
struct Mount;

impl Unmount for Mount {
	fn unmount(self, _: &Ui, cx: &mut Cx, id: Id) {
		if cx.stores.color_picker.owner != Some(id) {
			return;
		}
		cx.stores.color_picker.clear_callbacks(id);
		cx.send(EditorCommand::CloseColorPicker {});
	}
}

fn show_contents(ui: &mut Ui, cx: &mut Cx) {
	let style = theme::style::<ColorPickerStyle>(ui, &Classes::default(), WidgetState::Noninteractive);
	let store = &cx.stores.color_picker;
	let pickers_and_gradient = atoms::natural_size(ui, pickers_and_gradient(ui, &store.pickers_and_gradient, &style));
	let details = atoms::natural_size(ui, self::details(ui, &store.details, &style));
	let (rect, _) = ui.allocate_exact_size(atoms::natural_size(ui, halves(pickers_and_gradient, details, &style)), Sense::hover());
	let custom = halves(pickers_and_gradient, details, &style).measure(ui, rect.size()).paint_at(ui, rect);

	if let Some(half) = atoms::custom_rect(&custom, IdSalt::new(PICKERS_AND_GRADIENT)) {
		cx.with_layout(
			|stores| &mut stores.color_picker.pickers_and_gradient,
			|cx, layout| show_pickers_and_gradient(ui, cx, layout, half, &style),
		);
	}
	if let Some(half) = atoms::custom_rect(&custom, IdSalt::new(DETAILS)) {
		let stretched = Rect::from_x_y_ranges(half.x_range(), rect.y_range());
		cx.with_layout(|stores| &mut stores.color_picker.details, |cx, layout| show_details(ui, cx, layout, stretched, &style));
	}
}

fn column<'a>(width: f32) -> ContainerAtom<'a> {
	ContainerAtom::new(())
		.direction(Direction::TopDown)
		.gap(0.)
		.align2(Align2::LEFT_TOP)
		.wrap_mode(TextWrapMode::Extend)
		.min_size(vec2(width, 0.))
}

fn halves<'a>(pickers_and_gradient: Vec2, details: Vec2, style: &ColorPickerStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.details_margin).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
	container.push_right(Atom::custom(IdSalt::new(PICKERS_AND_GRADIENT), pickers_and_gradient).atom_align(Align2::LEFT_TOP));
	container.push_right(Atom::custom(IdSalt::new(DETAILS), details).atom_align(Align2::LEFT_TOP));
	container
}

fn has_slider(widgets: &[WidgetInstance]) -> bool {
	widgets.iter().any(|instance| matches!(&*instance.widget, Widget::SliderInput(_)))
}

fn pickers_and_gradient<'a>(ui: &Ui, layout: &Layout, style: &ColorPickerStyle) -> ContainerAtom<'a> {
	let width = style.pickers_and_gradient_width;
	let mut container = column(width);
	for (index, widgets) in widget_layout::spans(layout).enumerate() {
		if has_slider(widgets) {
			container.push_right(Atom::default().atom_size(vec2(0., style.slider_row_margin)));
		}
		let height = row_height(ui, widgets, PICKERS_AND_GRADIENT, width, style.span);
		container.push_right(Atom::custom(IdSalt::new(index), vec2(width, height)).atom_align(Align2::LEFT_TOP));
	}
	container
}

fn details<'a>(ui: &Ui, layout: &Layout, style: &ColorPickerStyle) -> ContainerAtom<'a> {
	let width = style.details_width;
	let mut container = column(width).gap(style.details_row_margin);
	let rows = widget_layout::spans(layout);
	let count = rows.clone().count();
	for (index, widgets) in rows.enumerate() {
		let height = row_height(ui, widgets, DETAILS, width, style.span);
		let row = Atom::custom(IdSalt::new(index), vec2(width, height));
		container.push_right(if index + 1 == count {
			row.atom_grow(true).atom_align(Align2::LEFT_BOTTOM)
		} else {
			row.atom_align(Align2::LEFT_TOP)
		});
	}
	container
}

fn row_height(ui: &Ui, widgets: &[WidgetInstance], target: LayoutTarget, width: f32, span: SpanStyle) -> f32 {
	widgets
		.iter()
		.map(|instance| widget_span::widget_height(ui, instance, target, width, span))
		.fold(span.row_height, f32::max)
}

fn show_pickers_and_gradient(ui: &mut Ui, cx: &mut Cx, layout: &Layout, rect: Rect, style: &ColorPickerStyle) {
	let custom = pickers_and_gradient(ui, layout, style).measure(ui, rect.size()).paint_at(ui, rect);
	for (index, widgets) in widget_layout::spans(layout).enumerate() {
		let Some(row) = atoms::custom_rect(&custom, IdSalt::new(index)) else { continue };
		if !has_slider(widgets) {
			widget_span::show_row_in(ui, cx, widgets, row, PICKERS_AND_GRADIENT, style.span);
			continue;
		}

		let has_number_input = widgets.iter().any(|instance| matches!(&*instance.widget, Widget::NumberInput(_)));
		let number_input_space = if has_number_input {
			style.slider_number_input_margin + style.slider_number_input_width
		} else {
			0.
		};
		for instance in widgets {
			let rect = match &*instance.widget {
				Widget::SliderInput(_) => Rect::from_min_size(row.min, vec2(row.width() - number_input_space, row.height())),
				Widget::NumberInput(_) => Rect::from_min_max(pos2(row.max.x - style.slider_number_input_width, row.min.y + style.slider_number_input_margin_top), row.max),
				_ => continue,
			};
			widget_span::show_widget(ui, cx, instance, rect, PICKERS_AND_GRADIENT, style.span);
		}
	}
}

fn show_details(ui: &mut Ui, cx: &mut Cx, layout: &Layout, rect: Rect, style: &ColorPickerStyle) {
	let custom = details(ui, layout, style).measure(ui, rect.size()).paint_at(ui, rect);
	for (index, widgets) in widget_layout::spans(layout).enumerate() {
		if let Some(row) = atoms::custom_rect(&custom, IdSalt::new(index)) {
			show_details_row(ui, cx, widgets, row, style);
		}
	}
}

fn details_flex_item(ui: &Ui, instance: &WidgetInstance, style: &ColorPickerStyle) -> FlexItem {
	match &*instance.widget {
		Widget::TextLabel(_) => FlexItem::fixed(style.label_width),
		Widget::TextInput(_) | Widget::NumberInput(_) => FlexItem::grow(0.),
		_ => widget_span::flex_item(ui, instance),
	}
}

fn show_details_row(ui: &mut Ui, cx: &mut Cx, widgets: &[WidgetInstance], rect: Rect, style: &ColorPickerStyle) {
	let items: Vec<FlexItem> = widgets.iter().map(|instance| details_flex_item(ui, instance, style)).collect();
	let widths = flex::resolve(&items, rect.width());

	let mut x = rect.min.x;
	for (instance, width) in widgets.iter().zip(widths) {
		let widget_rect = Rect::from_min_max(pos2(x.round(), rect.min.y), pos2((x + width).round(), rect.max.y));
		if matches!(&*instance.widget, Widget::TextInput(input) if !input.disabled) && !ui.is_sizing_pass() && std::mem::take(&mut cx.stores.color_picker.focus_text_input) {
			field_input::focus(ui.ctx(), widget_span::widget_id(DETAILS, instance));
		}
		match &*instance.widget {
			Widget::TextLabel(props) => {
				let natural = text_label::flex(ui, props).basis;
				let rect = Rect::from_min_size(widget_rect.min, vec2(widget_rect.width().max(natural), widget_rect.height()));
				widget_span::show_widget(ui, cx, instance, rect, DETAILS, style.span);
			}
			_ => widget_span::show_widget(ui, cx, instance, widget_rect, DETAILS, style.span),
		}
		x += width;
	}
}
