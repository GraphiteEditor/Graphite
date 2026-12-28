use super::markers::midpoint_position;
use super::state::DragRun;
use super::{Instance, SliderInputEvent};
use egui::{Context, Pos2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::SliderInputUpdate;

const DUPLICATE_POSITION_EPSILON: f64 = 1e-6;
/// How far a position may drift by being turned into the editor's value and back.
const ROUND_TRIP_EPSILON: f64 = 1e-9;
const REPLY_TIMEOUT: f64 = 0.1;

impl Instance<'_> {
	fn find_duplicate_anchor_index(&self) -> Option<usize> {
		let start_position = self.state.drag_restore_position?;

		let mut best = None;
		let mut best_distance = DUPLICATE_POSITION_EPSILON;

		for (index, marker) in self.frame.markers.iter().enumerate() {
			if Some(index) == self.state.drag_index {
				continue;
			}

			let distance = (marker.position - start_position).abs();
			if distance < best_distance {
				best_distance = distance;
				best = Some(index);
			}
		}

		best
	}

	pub(super) fn reconcile_duplicate(&mut self) -> bool {
		let Some(drag_index) = self.state.drag_index else { return false };
		if !self.frame.props.allow_insert || self.state.drag_is_midpoint {
			return false;
		}

		match (self.state.duplicate_requested, self.state.duplicate_active) {
			(true, false) => {
				let Some(position) = self.state.drag_restore_position else { return false };
				self.emit(SliderInputUpdate::InsertDuplicate { index: drag_index as u32, position });
			}
			(false, true) => {
				let Some(anchor) = self.find_duplicate_anchor_index() else { return false };
				self.emit(SliderInputUpdate::RemoveDuplicate { index: anchor as u32 });
			}
			_ => return false,
		}
		self.state.duplicate_active = self.state.duplicate_requested;
		true
	}

	fn reply_outstanding(&mut self, ctx: &Context) -> bool {
		let Some((markers, since)) = &self.state.awaiting_reply else { return false };
		let remaining = since + REPLY_TIMEOUT - self.frame.time;
		if markers != self.frame.markers || remaining <= 0. {
			self.state.awaiting_reply = None;
			return false;
		}
		ctx.request_repaint_after_secs(remaining as f32);
		true
	}

	pub(super) fn on_pointer_move(&mut self, ctx: &Context, pointer: Pos2) -> bool {
		if self.state.drag_is_midpoint {
			self.move_active_midpoint(pointer);
			return true;
		}
		if self.reply_outstanding(ctx) {
			return false;
		}
		if self.state.drag_run.is_some() {
			self.move_run(pointer);
		} else {
			self.move_active_marker(pointer);
		}
		true
	}

	pub(super) fn move_active_marker(&mut self, pointer: Pos2) {
		let Some(drag_index) = self.state.drag_index else { return };
		if self.frame.props.disabled {
			return;
		}

		if self.state.duplicate_requested != self.state.duplicate_active {
			self.reconcile_duplicate();
			return;
		}

		if self.state.skip_next_move {
			self.state.skip_next_move = false;
			return;
		}

		let position = self.frame.pointer_position(pointer, true);
		let position = self
			.frame
			.hold_between_neighbors(drag_index, drag_index, self.state.drag_restore_position.unwrap_or(position), 0., position, false);

		self.state.drag_moved = true;
		if !self.state.drag_inserted_marker {
			self.outgoing.push(SliderInputEvent::Dragging(true));
		}
		self.emit_move(drag_index, position);
	}

	fn emit_move(&mut self, index: usize, position: f64) {
		// The editor doesn't reply to a position it already has, so sending it would only hold up the moves after it
		if self.frame.markers.get(index).is_none_or(|marker| (marker.position - position).abs() > ROUND_TRIP_EPSILON) {
			self.emit(SliderInputUpdate::MoveMarker { index: index as u32, position });
		}
	}

	pub(super) fn move_run(&mut self, pointer: Pos2) {
		let Some(restore_position) = self.state.drag_restore_position else { return };
		let Some(DragRun {
			first, last, offset, spacings, wrap, ..
		}) = self.state.drag_run.clone()
		else {
			return;
		};
		if self.frame.props.disabled {
			return;
		}

		let pointer = self.frame.pointer_position(pointer, !wrap);
		let span = spacings.last().copied().unwrap_or(0.);
		let start = self.frame.hold_between_neighbors(first, last, restore_position, span, pointer + offset, wrap);

		self.state.drag_moved = true;
		self.outgoing.push(SliderInputEvent::Dragging(true));
		for (i, spacing) in spacings.iter().enumerate() {
			let position = start + spacing;
			let position = if wrap { position - position.floor() } else { position };
			self.emit_move(first + i, position);
		}
	}

	fn move_active_midpoint(&mut self, pointer: Pos2) {
		let Some(drag_index) = self.state.drag_index else { return };
		if self.frame.props.disabled {
			return;
		}

		let is_wrapped_interval = self.frame.props.track_cyclic && drag_index + 1 == self.frame.markers.len();
		let absolute = self.frame.pointer_position(pointer, !is_wrapped_interval);
		let Some(position) = midpoint_position(self.frame.markers, drag_index, is_wrapped_interval, absolute) else {
			return;
		};

		self.state.drag_moved = true;
		self.outgoing.push(SliderInputEvent::Dragging(true));
		self.emit(SliderInputUpdate::MoveMidpoint { index: drag_index as u32, position });
	}

	pub(super) fn abort_drag(&mut self) {
		let Some(dragged) = self.state.drag_index else { return };
		if self.frame.props.disabled {
			return;
		}

		if self.state.history_step_started {
			let index = dragged as u32;
			if self.state.drag_inserted_marker || (self.state.duplicate_active && self.find_duplicate_anchor_index().is_some()) {
				self.emit(SliderInputUpdate::DeleteMarker { index });
			} else if let Some(DragRun { first, restore, .. }) = self.state.drag_run.take() {
				for (i, position) in restore.into_iter().enumerate() {
					self.emit(SliderInputUpdate::MoveMarker { index: (first + i) as u32, position });
				}
			} else if let Some(position) = self.state.drag_restore_position {
				let intent = if self.state.drag_is_midpoint {
					SliderInputUpdate::MoveMidpoint { index, position }
				} else {
					SliderInputUpdate::MoveMarker { index, position }
				};
				self.emit(intent);
			}
		}

		self.set_active(self.state.active_marker_index_restore, self.state.active_marker_is_midpoint_restore);
		self.stop_drag();
	}

	pub(super) fn end_drag(&mut self) {
		if !self.state.duplicate_requested && self.state.duplicate_active {
			self.reconcile_duplicate();
		}
		self.stop_drag();
	}

	pub(super) fn stop_drag(&mut self) {
		self.state.listening = false;
		self.state.history_step_started = false;
		self.state.awaiting_reply = None;
		self.state.drag_restore_position = None;
		self.state.drag_inserted_marker = false;
		self.state.active_marker_index_restore = None;
		self.state.active_marker_is_midpoint_restore = false;
		self.state.duplicate_requested = false;
		self.state.duplicate_active = false;
		self.state.skip_next_move = false;
		self.state.released_at = None;
		self.state.drag_run = None;
		if !self.frame.props.allow_select {
			self.state.drag_index = None;
			self.state.drag_is_midpoint = false;
		}
		self.outgoing.push(SliderInputEvent::Dragging(false));
	}
}

#[cfg(test)]
mod tests {
	use super::super::frame::Frame;
	use super::super::state::State;
	use super::super::style::layout_style;
	use super::super::tests::marker;
	use super::*;
	use egui::Rect;
	use graphite_editor::messages::layout::utility_types::widgets::input_widgets::SliderInput as Props;

	#[test]
	fn a_marker_is_moved_unless_it_is_already_there_up_to_rounding() {
		let props = Props::default();
		let markers = [marker(0.1 + 0.2)];
		let mut instance = Instance {
			frame: Frame {
				props: &props,
				style: &layout_style(&props),
				markers: &markers,
				rect: Rect::NOTHING,
				strip: Rect::NOTHING,
				lane: Rect::NOTHING,
				strips: Vec::new(),
				dashes: Vec::new(),
				midpoints: Vec::new(),
				time: 0.,
			},
			state: State::default(),
			outgoing: Vec::new(),
		};
		instance.emit_move(0, 0.3);
		assert!(instance.outgoing.is_empty());

		instance.emit_move(0, 0.301);
		assert!(matches!(
			instance.outgoing[..],
			[SliderInputEvent::StartHistoryTransaction, SliderInputEvent::Update(SliderInputUpdate::MoveMarker { index: 0, .. })]
		));
	}
}
