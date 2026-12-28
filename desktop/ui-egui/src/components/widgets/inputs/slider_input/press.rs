use super::Instance;
use super::frame::Hit;
use super::markers::{MarkerShape, marker_shape};
use super::state::DragRun;
use egui::Pos2;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::SliderInputUpdate;

impl Instance<'_> {
	pub(super) fn primary_pointer_down(&mut self, hit: Hit, pointer: Pos2, alt: bool) {
		match hit {
			Hit::Marker(index) => self.marker_pointer_down(index, pointer, alt),
			Hit::Midpoint(index) => self.midpoint_pointer_down(index),
			Hit::Strip(_) | Hit::Dash(_) => {
				if let Some((first, last)) = self.frame.hit_run(hit) {
					self.begin_run_drag(first, last, true, self.frame.props.allow_wrap, pointer);
				}
			}
			Hit::Lane | Hit::Track => self.track_pointer_down(pointer),
		}
	}

	fn begin_drag(&mut self, restore_position: Option<f64>) {
		self.state.active_marker_index_restore = self.state.active_marker_index;
		self.state.active_marker_is_midpoint_restore = self.state.active_marker_is_midpoint;
		self.state.drag_restore_position = restore_position;
		self.state.drag_inserted_marker = false;
		self.state.drag_moved = false;
		self.state.duplicate_requested = false;
		self.state.duplicate_active = false;
		self.state.listening = true;
	}

	fn marker_pointer_down(&mut self, index: usize, pointer: Pos2, alt: bool) {
		if marker_shape(self.frame.markers, index) == MarkerShape::Joined {
			if !alt {
				self.begin_run_drag(index, index + 1, true, false, pointer);
				return;
			}

			let half = if self.frame.pointer_position(pointer, false) >= self.frame.markers[index].position {
				index + 1
			} else {
				index
			};
			self.begin_marker_drag(half, alt);
			return;
		}

		self.begin_marker_drag(index, alt);
	}

	fn begin_marker_drag(&mut self, index: usize, alt: bool) {
		self.begin_drag(Some(self.frame.markers[index].position));
		self.state.duplicate_requested = self.frame.props.allow_insert && alt;
		self.set_active(Some(index as u32), false);
	}

	fn begin_run_drag(&mut self, first: usize, last: usize, grabbed: bool, wrap: bool, pointer: Pos2) {
		let pointer = self.frame.pointer_position(pointer, !wrap);
		let start = self.frame.markers[first].position;

		let mut spacings = Vec::new();
		let mut restore = Vec::new();
		for marker in &self.frame.markers[first..=last] {
			let position = marker.position;
			spacings.push(if self.frame.props.allow_wrap && position < start {
				position + 1. - start
			} else {
				position - start
			});
			restore.push(position);
		}

		self.begin_drag(Some(start));
		self.state.drag_run = Some(DragRun {
			first,
			last,
			offset: if grabbed { start - pointer } else { 0. },
			spacings,
			restore,
			wrap,
		});
		self.set_active(Some(first as u32), false);
	}

	fn pick_up_marker(&mut self, index: usize, pointer: Pos2) {
		if marker_shape(self.frame.markers, index) == MarkerShape::Joined {
			self.begin_run_drag(index, index + 1, false, false, pointer);
			self.move_run(pointer);
		} else {
			self.begin_marker_drag(index, false);
			self.move_active_marker(pointer);
		}
	}

	fn midpoint_pointer_down(&mut self, index: usize) {
		self.begin_drag(self.frame.markers.get(index).map(|marker| marker.midpoint));
		self.set_active(Some(index as u32), true);
	}

	fn track_pointer_down(&mut self, pointer: Pos2) {
		let position = self.frame.pointer_position(pointer, true);

		if !self.frame.props.allow_insert {
			if let Some(index) = self.frame.nearest_marker_index(position) {
				self.pick_up_marker(index, pointer);
			}
			return;
		}

		let insert_index = self.frame.markers.iter().position(|marker| marker.position > position).unwrap_or(self.frame.markers.len());

		self.begin_drag(Some(position));
		self.state.drag_inserted_marker = true;
		self.state.drag_index = Some(insert_index);
		self.state.drag_is_midpoint = false;
		self.state.active_marker_index = Some(insert_index as u32);
		self.state.active_marker_is_midpoint = false;

		self.emit(SliderInputUpdate::InsertMarker { position });
	}
}
