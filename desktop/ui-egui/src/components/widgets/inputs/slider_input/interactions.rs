use super::frame::Hit;
use super::{Instance, SliderInputEvent};
use egui::{Key, Modifiers, PointerButton, Pos2, Response, Ui};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::SliderInputUpdate;

impl Instance<'_> {
	pub(super) fn interactions(&mut self, ui: &Ui, response: &Response) -> (Option<Pos2>, Option<Hit>) {
		let props = self.frame.props;
		let (pointer, primary_pressed, secondary_pressed, any_down, alt, double_clicked) = ui.input(|input| {
			(
				input.pointer.latest_pos(),
				input.pointer.button_pressed(PointerButton::Primary),
				input.pointer.button_pressed(PointerButton::Secondary),
				input.pointer.any_down(),
				input.modifiers.alt,
				input.pointer.button_double_clicked(PointerButton::Primary),
			)
		});

		let hit = pointer
			.filter(|_| response.hovered() || self.state.listening)
			.and_then(|pointer| self.frame.hit_test(pointer, &self.state));
		self.state.hover_run = match hit {
			Some(Hit::Marker(_)) if props.allow_select => None,
			Some(hit) => self.frame.hit_run(hit),
			None => None,
		};

		if !self.state.listening
			&& !props.disabled
			&& response.hovered()
			&& let Some(pointer) = pointer
			&& let Some(hit) = hit
		{
			if primary_pressed {
				self.primary_pointer_down(hit, pointer, alt);
				self.state.last_pointer = Some(pointer);
			} else if secondary_pressed
				&& let Hit::Marker(index) = hit
				&& props.allow_delete
			{
				self.emit(SliderInputUpdate::DeleteMarker { index: index as u32 });
			}
		}

		if self.state.listening {
			if secondary_pressed || ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
				self.abort_drag();
			} else {
				let duplicate = alt && props.allow_insert && !self.state.drag_is_midpoint && !self.state.drag_inserted_marker;
				if alt != self.state.last_alt && duplicate != self.state.duplicate_requested {
					self.state.duplicate_requested = duplicate;
					if self.reconcile_duplicate() {
						self.state.skip_next_move = true;
					}
				}

				if !any_down && self.state.released_at.is_none() {
					self.state.released_at = pointer;
				}
				let pointer = self.state.released_at.or(pointer);
				if let Some(pointer) = pointer
					&& self.state.last_pointer != Some(pointer)
					&& self.on_pointer_move(ui.ctx(), pointer)
				{
					self.state.last_pointer = Some(pointer);
				}

				if !any_down && (pointer.is_none() || pointer == self.state.last_pointer) {
					self.end_drag();
				}
			}
		}
		self.state.last_alt = alt;

		if double_clicked && response.hovered() && !props.disabled && !self.state.drag_moved {
			if let Some(Hit::Midpoint(index)) = hit {
				self.emit(SliderInputUpdate::ResetMidpoint { index: index as u32 });
			} else if let Some((first, last)) = hit.and_then(|hit| self.frame.hit_run(hit)) {
				self.reset_run(first, last);
			}
		}

		if !props.disabled && ui.input(|input| input.key_pressed(Key::Delete) || input.key_pressed(Key::Backspace)) && !ui.memory(|memory| memory.focused().is_some()) {
			self.delete_shortcut();
		}

		(pointer, hit)
	}

	pub(super) fn emit(&mut self, intent: SliderInputUpdate) {
		self.emit_all([intent]);
	}

	fn emit_all(&mut self, intents: impl IntoIterator<Item = SliderInputUpdate>) {
		for intent in intents {
			let selection = matches!(intent, SliderInputUpdate::ActiveMarker { .. });
			if !selection && !self.state.history_step_started {
				self.state.history_step_started = true;
				self.outgoing.push(SliderInputEvent::StartHistoryTransaction);
			}

			self.outgoing.push(SliderInputEvent::Update(intent));

			if !selection && self.state.listening {
				self.state.awaiting_reply = Some((self.frame.markers.to_vec(), self.frame.time));
			}
		}

		if !self.state.listening {
			self.state.history_step_started = false;
		}
	}

	pub(super) fn set_active(&mut self, index: Option<u32>, is_midpoint: bool) {
		self.state.drag_index = index.map(|index| index as usize);
		self.state.drag_is_midpoint = is_midpoint;
		if !self.frame.props.allow_select {
			return;
		}

		self.state.active_marker_index = index;
		self.state.active_marker_is_midpoint = is_midpoint;
		self.emit(SliderInputUpdate::ActiveMarker {
			active_marker_index: index,
			active_marker_is_midpoint: is_midpoint,
		});
	}

	fn reset_run(&mut self, first: usize, last: usize) {
		self.emit_all((first..=last).map(|index| SliderInputUpdate::ResetMarker { index: index as u32 }));
	}

	fn delete_shortcut(&mut self) {
		let Some(active_marker_index) = self.state.active_marker_index else { return };

		self.stop_drag();
		if self.state.active_marker_is_midpoint {
			self.emit(SliderInputUpdate::ResetMidpoint { index: active_marker_index });
		} else if self.frame.props.allow_delete {
			self.emit(SliderInputUpdate::DeleteMarker { index: active_marker_index });
		}
	}
}
