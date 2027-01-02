mod arrows;
mod drag;
mod mark;
mod paint;
mod slider;
mod state;
mod style;
mod text;
mod value;

pub(crate) use style::style;

use super::field_input::{self, FieldInputProps};
use crate::components::editor::{self, TooltipExt, keep_mounted, take_state};
use crate::components::layout::flex::FlexItem;
use crate::components::layout::place;
use crate::stores::tooltip::TooltipContent;
use crate::utility_functions::decimal::Digit;
use egui::{Event, Id, Key, Rect, Response, Sense, Ui, Widget, WidgetInfo};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{NumberInput as Props, NumberInputIncrementBehavior, NumberInputMode};
use state::{DragPress, RangeSliderClickDragState, State};
use text::display_text;
use value::within_limits;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NumberInputEvent {
	Value(f64),
	ExactValue(String),
	Digit(Digit),
	CommitText(String),
	StartHistoryTransaction,
	CommitHistoryTransaction,
	IncrementCallback(IncrementDirection),
	PointerLock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum IncrementDirection {
	Decrease,
	Increase,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Exact<'a> {
	pub text: &'a str,
	pub digit: Digit,
}

pub(crate) fn flex(ui: &Ui, props: &Props) -> FlexItem {
	let text = display_text(props, props.value.map(|value| within_limits(props, value)));
	let label = (!props.label.is_empty()).then_some(props.label.as_str());
	let width = field_input::natural_width(
		ui,
		&FieldInputProps {
			value: &text,
			label,
			..Default::default()
		},
	);
	FlexItem::grow(width).with_sizing(&props.sizing)
}

pub(crate) struct NumberInputOutput {
	pub response: Response,
	pub events: Vec<NumberInputEvent>,
}

pub(crate) struct NumberInput<'a> {
	id: Id,
	props: &'a Props,
	exact: Option<Exact<'a>>,
	inset: (f32, f32),
	leaves_transaction_open: bool,
}

impl<'a> NumberInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self {
			id,
			props,
			exact: None,
			inset: (0., 0.),
			leaves_transaction_open: false,
		}
	}

	pub(crate) fn exact(self, exact: Exact<'a>) -> Self {
		Self { exact: Some(exact), ..self }
	}

	pub(crate) fn inset(self, inset: (f32, f32)) -> Self {
		Self { inset, ..self }
	}

	/// Whether a transaction that it's part of outlasts it, rather than being ended if it goes away partway through a change.
	pub(crate) fn leaves_transaction_open(self, leaves_transaction_open: bool) -> Self {
		Self { leaves_transaction_open, ..self }
	}

	pub(crate) fn show(self, ui: &mut Ui) -> NumberInputOutput {
		let Self {
			id,
			props,
			exact,
			inset,
			leaves_transaction_open,
		} = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let state_id = id.with("number_state");
		let mut instance = Instance {
			props,
			exact,
			inset,
			state: State::default(),
			events: Vec::new(),
		};
		match take_state(ui, state_id) {
			Some(state) => instance.state = state,
			None => instance.create(),
		}
		instance.state.leaves_transaction_open = leaves_transaction_open;
		let response = instance.show(ui, id, rect);

		if !instance.events.is_empty() {
			ui.ctx().request_repaint();
		}

		let Instance { state, events, .. } = instance;
		keep_mounted(ui, state_id, state);
		NumberInputOutput { response, events }
	}
}

impl Widget for NumberInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

/// Consumes a press of Escape along with any modifiers, which may be held to change how a number is dragged.
fn consume_escape(ui: &Ui) -> bool {
	ui.input_mut(|input| {
		let count = input.events.len();
		input.events.retain(|event| !matches!(event, Event::Key { key: Key::Escape, pressed: true, .. }));
		input.events.len() < count
	})
}

struct Instance<'a> {
	props: &'a Props,
	exact: Option<Exact<'a>>,
	inset: (f32, f32),
	state: State,
	events: Vec<NumberInputEvent>,
}

impl Instance<'_> {
	fn create(&mut self) {
		let value = self.props.value.unwrap_or(0.);
		self.state.range_slider_value = value;
		self.state.range_slider_value_as_rendered = value;
		self.state.watched_value = self.props.value;
		self.state.watched_unit = self.props.unit.clone();
		self.watch_value();
	}

	fn present(&self) -> bool {
		self.exact.is_some() || self.props.value.is_some()
	}

	fn arrows_shown(&self, field_hovered: bool) -> bool {
		self.props.mode == NumberInputMode::Increment
			&& self.props.increment_behavior != NumberInputIncrementBehavior::None
			&& self.present()
			&& !self.state.editing
			&& !self.props.disabled
			&& field_hovered
	}

	fn mark_active(&self) -> bool {
		self.state.mark_hovered || self.state.mark_drag_digit.is_some()
	}

	fn digit(&self) -> Digit {
		self.exact.map_or_else(Digit::default, |exact| exact.digit)
	}

	fn commit_transaction_if_in_progress(&mut self) {
		if self.state.transaction_in_progress {
			self.events.push(NumberInputEvent::CommitHistoryTransaction);
			self.state.transaction_in_progress = false;
		}
	}

	fn current_value(&self) -> Option<f64> {
		self.state.changed_value.or(self.props.value)
	}

	fn show(&mut self, ui: &mut Ui, id: Id, rect: Rect) -> Response {
		let rect = field_input::field_rect(ui, rect, self.props.narrow);

		if self.props.value != self.state.watched_value || self.props.unit != self.state.watched_unit {
			self.state.watched_value = self.props.value;
			self.state.watched_unit = self.props.unit.clone();
			self.watch_value();
		}
		if let Some(exact) = self.exact
			&& !self.state.editing
		{
			self.state.text = exact.text.to_string();
		}

		let text_when_focused = self.text_when_focused();
		let label = (!self.props.label.is_empty()).then_some(self.props.label.as_str());
		let focus = std::mem::take(&mut self.state.focus_requested);
		let style = self.style(ui, false);
		let output = place(ui, rect, |ui| {
			field_input::FieldInput::new(
				id,
				FieldInputProps {
					value: &self.state.text,
					label,
					disabled: self.props.disabled,
					narrow: self.props.narrow,
					inset: self.inset,
					centered: true,
					keeps_press: true,
					editing_value: Some(&text_when_focused),
					text_color: style.text,
					focus,
					select_all: true,
					set_text: (self.state.edit_ended && !focus).then_some(self.state.text.as_str()),
					tooltip: TooltipContent::new(&self.props.tooltip_label, &self.props.tooltip_description, &self.props.tooltip_shortcut),
					..Default::default()
				},
			)
			.show(ui)
		});
		self.after_field(&output);

		self.mark_interactions(ui, rect, id);
		let arrow_hovered = self.arrow_interactions(ui, rect, id, output.response.contains_pointer());
		let slider_hovered = self.slider_interactions(ui, rect, id);
		self.drag_interactions(ui, &output, arrow_hovered.is_some());

		let pointer_locked = self.state.drag_press == DragPress::Dragging;
		let sliding = matches!(self.state.range_slider_click_drag_state, RangeSliderClickDragState::Deciding | RangeSliderClickDragState::Dragging);
		let escape_cancels_press = sliding || self.state.pressing_arrow.is_some();
		if pointer_locked || escape_cancels_press {
			editor::frame(ui.ctx(), |frame| {
				frame.pointer_locked |= pointer_locked;
				frame.escape_cancels_press |= escape_cancels_press;
			});
		}

		ui.painter()
			.set(output.underlay, self.underlay_shape(ui, rect, output.response.contains_pointer(), arrow_hovered, slider_hovered));
		self.paint_mark(ui, rect);

		let hover = ui.interact(rect, id.with("hover"), Sense::hover());
		hover.widget_info(|| WidgetInfo {
			label: [self.props.label.as_str(), self.props.tooltip_label.as_str()]
				.into_iter()
				.find(|name| !name.is_empty())
				.map(str::to_string),
			..WidgetInfo::drag_value(!self.props.disabled, self.exact.map_or(self.current_value(), |exact| exact.text.parse().ok()).unwrap_or_default())
		});
		hover.on_hover_tooltip(|| TooltipContent::new(&self.props.tooltip_label, &self.props.tooltip_description, &self.props.tooltip_shortcut))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	pub(super) fn instance(props: &Props) -> Instance<'_> {
		let mut instance = Instance {
			props,
			exact: None,
			inset: (0., 0.),
			state: State::default(),
			events: Vec::new(),
		};
		instance.create();
		instance
	}
}
