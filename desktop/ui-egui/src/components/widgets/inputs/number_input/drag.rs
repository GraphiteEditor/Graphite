use super::state::DragPress;
use super::{Instance, NumberInputEvent, consume_escape};
use crate::components::widgets::inputs::field_input::FieldInputOutput;
use crate::input::window_lost_focus;
use crate::utility_functions::decimal::{DigitPart, compare_decimal, parse_decimal, round_decimal, step_digit};
use egui::{CursorIcon, Event, Response, Ui, Vec2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::NumberInputMode;
use std::cmp::Ordering;

const CHANGE_PER_DRAG_PX: f64 = 0.1;
const CHANGE_PER_DRAG_PX_SLOW: f64 = CHANGE_PER_DRAG_PX / 10.;

impl Instance<'_> {
	fn begin_drag(&mut self, held: bool) {
		self.state.changed_value = None;
		self.state.initial_value_before_dragging = self.props.value;
		self.state.initial_exact_before_dragging = self.exact.map(|exact| exact.text.to_string());
		if self.exact.is_some() {
			self.state.stepping_digit = Some(self.use_shown_digit());
		}
		self.state.exact_drag_base = None;
		self.state.cumulative_drag_delta = 0.;

		// Exact mode's owner has to know of the drag from the start, to leave Escape to it
		if held && self.exact.is_some() {
			self.start_dragging();
		}

		self.state.ignored_first_movement = false;
	}

	fn drag_update(&mut self, delta: f64, slow: bool, snapping: bool) {
		if let Some(initial_exact) = self.state.initial_exact_before_dragging.clone() {
			self.exact_drag_update(delta, slow, snapping, &initial_exact);
		} else if let Some(initial_value) = self.state.initial_value_before_dragging {
			self.pointer_lock_move_update(delta, slow, snapping, initial_value);
		}
	}

	fn exact_drag_update(&mut self, delta: f64, slow: bool, snapping: bool, initial: &str) {
		let stepping = self.state.stepping_digit.unwrap_or(self.digit());
		let finer = slow && stepping.part == DigitPart::Mantissa;

		if self.state.exact_drag_base.as_ref().is_none_or(|(_, base_finer)| *base_finer != finer) {
			let text = if self.state.exact_drag_base.is_some() { self.state.text.clone() } else { initial.to_string() };
			self.state.exact_drag_base = Some((text, finer));
			self.state.cumulative_drag_delta = 0.;
		}
		let Some(decimal) = self.state.exact_drag_base.as_ref().and_then(|(text, _)| parse_decimal(text)) else {
			return;
		};

		self.state.cumulative_drag_delta += delta;
		let steps = (self.state.cumulative_drag_delta / 10.).trunc() as i64;
		let mut digit = stepping;
		if finer {
			digit.place -= 1;
		}
		let stepped = step_digit(&decimal, digit, steps);

		let wanted = if snapping && stepping.part == DigitPart::Mantissa {
			round_decimal(&stepped, stepping.place)
		} else {
			stepped
		};
		let held = self.update_exact(wanted.clone(), None);
		if compare_decimal(&held, &wanted) != Ordering::Equal {
			self.state.exact_drag_base = Some((self.state.text.clone(), finer));
			self.state.cumulative_drag_delta = 0.;
		}
	}

	fn pointer_lock_move_update(&mut self, delta: f64, slow: bool, snapping: bool, initial_value: f64) {
		let drag_delta = delta * if slow { CHANGE_PER_DRAG_PX_SLOW } else { CHANGE_PER_DRAG_PX };
		self.state.cumulative_drag_delta += drag_delta;

		let combined = initial_value + self.state.cumulative_drag_delta;
		let combine_snapped = if snapping || self.props.is_integer { combined.round() } else { combined };

		let new_value = self.update_value(Some(combine_snapped));

		if let Some(new_value) = new_value {
			self.state.cumulative_drag_delta -= combine_snapped - new_value;
		}
	}

	fn drag_pointer_up(&mut self, moved: bool) {
		if self.state.initial_exact_before_dragging.is_some() {
			self.state.initial_exact_before_dragging = Some(self.state.text.clone());
			self.restore_initial_value();
		} else if !moved {
			// The editor may hold something else than it was sent, such as a negative scale as a half turn
			self.watch_value();
		}

		self.end_drag();
	}

	fn abort_drag(&mut self) {
		if self.state.transaction_in_progress {
			self.restore_initial_value();
		}
		self.end_drag();
	}

	fn end_drag(&mut self) {
		self.state.initial_value_before_dragging = None;
		self.state.initial_exact_before_dragging = None;
		self.state.exact_drag_base = None;
		self.state.stepping_digit = None;
		self.state.cumulative_drag_delta = 0.;
		self.state.changed_value = None;
		self.state.drag_press = DragPress::None;

		self.commit_transaction_if_in_progress();
	}

	pub(super) fn restore_initial_value(&mut self) {
		if let Some(initial_exact) = self.state.initial_exact_before_dragging.take()
			&& let Some(decimal) = parse_decimal(&initial_exact)
		{
			self.update_exact(decimal, Some(&initial_exact));
		} else {
			self.update_value(self.state.initial_value_before_dragging);
		}
	}

	pub(super) fn drag_interactions(&mut self, ui: &Ui, output: &FieldInputOutput, over_arrow: bool) {
		let (primary_pressed, primary_down, primary_released, secondary_down, moved, modifiers) = ui.input(|input| {
			(
				input.pointer.primary_pressed(),
				input.pointer.primary_down(),
				input.pointer.primary_released(),
				input.pointer.secondary_down(),
				input.pointer.delta() != Vec2::ZERO,
				input.modifiers,
			)
		});
		let increment_mode = self.props.mode == NumberInputMode::Increment;
		let hovering_press_area = !over_arrow && output.press.as_ref().is_some_and(Response::hovered);

		if increment_mode && hovering_press_area && !self.props.disabled && !self.state.editing {
			ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
		}

		// Without a value there's nothing to drag, so a press goes straight to typing one
		if hovering_press_area && !self.present() {
			if !increment_mode {
				ui.ctx().set_cursor_icon(CursorIcon::Text);
			}
			if primary_pressed {
				self.state.focus_requested = true;
				ui.ctx().request_repaint();
			}
		}

		let mut just_pressed = false;
		if primary_pressed && hovering_press_area && increment_mode && self.present() && !self.props.disabled && !self.state.editing && self.state.drag_press == DragPress::None {
			self.state.drag_press = DragPress::Waiting;
			just_pressed = true;
		}

		if self.state.drag_press == DragPress::Waiting {
			// Moving starts a drag, even one let go in the same frame
			if moved && !just_pressed {
				self.state.drag_press = DragPress::Dragging;
				if primary_down {
					self.events.push(NumberInputEvent::PointerLock);
				}
				self.begin_drag(primary_down);
			} else if primary_released || !primary_down {
				self.state.drag_press = DragPress::None;
				self.state.focus_requested = true;
				ui.ctx().request_repaint();
				return;
			}
		}

		if self.state.drag_press == DragPress::Dragging {
			// Checked ahead of the movements, since exact mode can't take back a number its owner hasn't been told of yet
			if consume_escape(ui) || secondary_down || ui.input(window_lost_focus) {
				self.abort_drag();
				return;
			}

			let movements: Vec<f32> = ui.input(|input| {
				input
					.events
					.iter()
					.filter_map(|event| if let Event::MouseMoved(delta) = event { Some(delta.x) } else { None })
					.collect()
			});
			let moved = !movements.is_empty();
			for delta in movements {
				// Starting a transaction clears Redo, so it waits until the number is about to change
				if self.state.ignored_first_movement && delta != 0. && !self.state.transaction_in_progress {
					self.start_dragging();
				}
				if self.state.ignored_first_movement && self.state.transaction_in_progress {
					self.drag_update(f64::from(delta), modifiers.shift, modifiers.ctrl);
				}
				self.state.ignored_first_movement = true;
			}

			if primary_released || !primary_down {
				self.drag_pointer_up(moved);
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::super::tests::instance;
	use super::*;
	use graphite_editor::messages::layout::utility_types::widgets::input_widgets::NumberInput as Props;

	#[test]
	fn a_drag_held_at_max_steps_back_from_it() {
		let props = Props {
			value: Some(9.),
			max: Some(10.),
			..Default::default()
		};
		let mut instance = instance(&props);
		instance.pointer_lock_move_update(50., false, false, 9.);
		instance.pointer_lock_move_update(-10., false, false, 9.);
		assert_eq!(instance.events, [NumberInputEvent::Value(10.), NumberInputEvent::Value(9.)]);
	}

	#[test]
	fn a_drag_ends_without_sending_its_value_again_and_shows_what_the_editor_holds() {
		let props = Props {
			value: Some(0.5),
			..Default::default()
		};
		let mut instance = instance(&props);
		instance.state.initial_value_before_dragging = props.value;
		instance.start_dragging();
		instance.drag_update(-10., false, false);
		assert_eq!(instance.state.text, "-0.5");

		instance.drag_pointer_up(false);
		assert_eq!(instance.state.text, "0.5");
		assert_eq!(
			instance.events,
			[NumberInputEvent::StartHistoryTransaction, NumberInputEvent::Value(-0.5), NumberInputEvent::CommitHistoryTransaction]
		);
	}
}
