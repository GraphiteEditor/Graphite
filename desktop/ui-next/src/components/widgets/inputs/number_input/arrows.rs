use super::style::NumberInputStyle;
use super::{IncrementDirection, Instance, NumberInputEvent};
use crate::components::layout::atoms;
use crate::managers::input::{PRESS_REPEAT_DELAY, PRESS_REPEAT_INTERVAL};
use crate::utility_functions::decimal::{parse_decimal, step_digit};
use egui::{Atom, ContainerAtom, Id, IdSalt, Key, Modifiers, PointerButton, Rect, Sense, TextWrapMode, Ui, vec2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::NumberInputIncrementBehavior;
use std::time::Duration;

const TRIANGLE: &str = "triangle";

fn arrow<'a>(style: &NumberInputStyle, height: f32) -> ContainerAtom<'a> {
	ContainerAtom::new(Atom::custom(IdSalt::new(TRIANGLE), style.triangle_size))
		.gap(0.)
		.frame(style.arrow)
		.min_size(vec2(0., height))
		.align2(style.arrow_align)
		.wrap_mode(TextWrapMode::Extend)
}

impl Instance<'_> {
	fn increment_action(&mut self, direction: IncrementDirection) {
		let increase = direction == IncrementDirection::Increase;
		match self.props.increment_behavior {
			NumberInputIncrementBehavior::Add => {
				if self.exact.is_some()
					&& let Some(decimal) = parse_decimal(&self.state.text)
				{
					let digit = self.state.stepping_digit.unwrap_or(self.digit());
					self.update_exact(step_digit(&decimal, digit, if increase { 1 } else { -1 }), None);
					return;
				}

				let direction_addend = if increase { self.props.step } else { -self.props.step };
				self.update_value(self.current_value().map(|value| value + direction_addend));
			}
			NumberInputIncrementBehavior::Multiply => {
				let direction_multiplier = if increase { self.props.step } else { 1. / self.props.step };
				self.update_value(self.current_value().map(|value| value * direction_multiplier));
			}
			NumberInputIncrementBehavior::Callback => self.events.push(NumberInputEvent::IncrementCallback(direction)),
			NumberInputIncrementBehavior::None => {}
		}
	}

	fn on_increment_pointer_down(&mut self, direction: IncrementDirection, time: f64) {
		if !self.present() {
			return;
		}

		self.state.pressing_arrow = Some(direction);
		self.state.changed_value = None;
		self.state.initial_value_before_dragging = self.props.value;
		self.state.initial_exact_before_dragging = self.exact.map(|exact| exact.text.to_string());
		if self.exact.is_some() {
			self.state.stepping_digit = Some(self.use_shown_digit());
		}

		if self.exact.is_none() && matches!(self.props.increment_behavior, NumberInputIncrementBehavior::Add | NumberInputIncrementBehavior::Multiply) {
			self.events.push(NumberInputEvent::StartHistoryTransaction);
			self.state.transaction_in_progress = true;
		}

		self.increment_action(direction);
		self.state.repeat_at = time + PRESS_REPEAT_DELAY;
	}

	fn on_increment_pointer_up(&mut self) {
		self.state.pressing_arrow = None;
		self.state.stepping_digit = None;
		self.state.changed_value = None;
		self.commit_transaction_if_in_progress();
	}

	fn increment_press_abort(&mut self) {
		self.restore_initial_value();
		self.on_increment_pointer_up();
	}

	pub(super) fn arrow_interactions(&mut self, ui: &Ui, rect: Rect, id: Id, field_hovered: bool) -> Option<IncrementDirection> {
		let time = ui.input(|input| input.time);

		if let Some(direction) = self.state.pressing_arrow {
			let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
			let right_click = ui.input(|input| input.pointer.button_pressed(PointerButton::Secondary));
			let area = arrow_rect(ui, rect, &self.arrow_style(ui, direction, false));
			let pointer_inside = ui.input(|input| input.pointer.latest_pos()).is_some_and(|position| area.contains(position));
			let released = ui.input(|input| input.pointer.primary_released() || !input.pointer.primary_down());

			if escape || right_click {
				self.increment_press_abort();
			} else if released || !pointer_inside {
				self.on_increment_pointer_up();
			} else if time >= self.state.repeat_at {
				self.increment_action(direction);
				self.state.repeat_at = time + PRESS_REPEAT_INTERVAL;
			}

			if self.state.pressing_arrow.is_some() {
				ui.ctx().request_repaint_after(Duration::from_secs_f64((self.state.repeat_at - time).max(0.)));
			}
		}

		if !self.arrows_shown(field_hovered) {
			return None;
		}

		let mut hovered = None;
		for direction in [IncrementDirection::Decrease, IncrementDirection::Increase] {
			let area = arrow_rect(ui, rect, &self.arrow_style(ui, direction, false));
			let response = ui.interact(area, id.with(("arrow", direction)), Sense::click());
			if response.hovered() {
				hovered = Some(direction);
				if ui.input(|input| input.pointer.primary_pressed()) {
					self.on_increment_pointer_down(direction, time);
					ui.ctx().request_repaint_after(Duration::from_secs_f64(PRESS_REPEAT_DELAY));
				}
			}
		}
		hovered
	}
}

pub(super) fn arrow_rect(ui: &Ui, rect: Rect, style: &NumberInputStyle) -> Rect {
	style.arrow_align.align_size_within_rect(atoms::natural_size(ui, arrow(style, rect.height())), rect)
}
