use super::{Instance, NumberInputEvent};
use crate::components::widgets::inputs::field_input;
use crate::utility_functions::decimal::{Digit, clamped_digit, digit_at, digit_index, written_digits};
use egui::emath::GuiRounding;
use egui::{CursorIcon, Id, Mesh, Rect, Sense, Shape, Ui, pos2, vec2};

impl Instance<'_> {
	fn marked_digit(&self) -> Option<usize> {
		self.exact?;
		if self.state.editing || written_digits(&self.state.text).len() <= 1 {
			return None;
		}
		let digit = self
			.state
			.mark_drag_digit
			.or(self.state.stepping_digit)
			.unwrap_or_else(|| clamped_digit(&self.state.text, self.digit()));
		digit_index(&self.state.text, digit)
	}

	fn mark_strip(&self, ui: &Ui, rect: Rect, index: usize) -> Rect {
		let (galley, origin) = field_input::centered_text_origin(ui, rect, &self.state.text);
		let (left, right) = field_input::character_span(&galley, index);
		Rect::from_min_max(pos2(origin.x + left, rect.center().y + 1.), pos2(origin.x + right, rect.max.y)).intersect(rect.shrink2(vec2(field_input::FIELD_MARGIN, 0.)))
	}

	pub(super) fn mark_interactions(&mut self, ui: &Ui, rect: Rect, id: Id) {
		self.state.mark_hovered = false;
		let Some(index) = self.marked_digit() else {
			self.state.mark_drag_digit = None;
			return;
		};
		if self.props.disabled {
			return;
		}

		let response = ui.interact(self.mark_strip(ui, rect, index), id.with("mark"), Sense::click_and_drag());
		let (primary_pressed, primary_down, primary_released, pointer, shift) = ui.input(|input| {
			(
				input.pointer.primary_pressed(),
				input.pointer.primary_down(),
				input.pointer.primary_released(),
				input.pointer.latest_pos(),
				input.modifiers.shift,
			)
		});
		self.state.mark_hovered = response.hovered();

		if primary_pressed && response.hovered() && self.state.mark_drag_digit.is_none() {
			self.state.mark_drag_digit = Some(clamped_digit(&self.state.text, self.digit()));
			self.state.mark_drag_start_x = pointer.map_or(0., |pointer| pointer.x);
			self.state.mark_drag_moved = false;
		}

		if self.state.mark_drag_digit.is_some() {
			if let Some(pointer) = pointer {
				self.state.mark_drag_moved |= (pointer.x - self.state.mark_drag_start_x).abs() > 3.;
				if self.state.mark_drag_moved
					&& let Some(nearest) = self.digit_nearest(ui, rect, pointer.x)
				{
					self.state.mark_drag_digit = Some(nearest);
				}
			}

			if primary_released {
				self.on_mark_pointer_up(true, shift);
			} else if !primary_down {
				self.on_mark_pointer_up(false, false);
			}
		}

		if self.state.mark_drag_digit.is_some() {
			ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
		} else if response.hovered() {
			ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
		}
	}

	fn on_mark_pointer_up(&mut self, released: bool, backward: bool) {
		let Some(mark_drag_digit) = self.state.mark_drag_digit else { return };

		let chosen = if released && !self.state.mark_drag_moved {
			self.next_digit(mark_drag_digit, backward)
		} else {
			mark_drag_digit
		};
		if chosen != self.digit() {
			self.events.push(NumberInputEvent::Digit(chosen));
		}
		self.state.mark_drag_digit = None;
	}

	fn next_digit(&self, from: Digit, backward: bool) -> Digit {
		let digits = written_digits(&self.state.text);
		let current = digits.iter().position(|written| *written == from);
		if backward {
			let before = current.and_then(|current| current.checked_sub(1)).and_then(|index| digits.get(index));
			return before.or(digits.last()).copied().unwrap_or(from);
		}
		let after = current.map_or(0, |current| current + 1);
		digits.get(after).or(digits.first()).copied().unwrap_or(from)
	}

	fn digit_nearest(&self, ui: &Ui, rect: Rect, x: f32) -> Option<Digit> {
		let (galley, origin) = field_input::centered_text_origin(ui, rect, &self.state.text);
		let mut nearest: Option<(Digit, f32)> = None;
		for index in 0..self.state.text.len() {
			let Some(written) = digit_at(&self.state.text, index) else { continue };
			let (left, right) = field_input::character_span(&galley, index);
			let distance = (origin.x + (left + right) / 2. - x).abs();
			if nearest.is_none_or(|(_, nearest)| distance < nearest) {
				nearest = Some((written, distance));
			}
		}
		nearest.map(|(digit, _)| digit)
	}

	pub(super) fn paint_mark(&self, ui: &Ui, rect: Rect) {
		let Some(index) = self.marked_digit() else { return };
		let style = self.style(ui, false);

		let (galley, origin) = field_input::centered_text_origin(ui, rect, &self.state.text);
		let (left, right) = field_input::character_span(&galley, index);
		let row = &galley.rows[0];
		let baseline = origin.y + row.pos.y + row.glyphs[index].pos.y;

		let painter = ui.painter().with_clip_rect(rect.shrink2(vec2(field_input::FIELD_MARGIN, 0.)));
		let (x_min, x_max) = (origin.x + left, origin.x + right);
		let top = baseline + style.underline_offset;
		let mut mesh = Mesh::default();
		mesh.add_colored_rect(
			Rect::from_min_max(pos2(x_min, top), pos2(x_max, top + style.underline.width)).round_to_pixels(ui.pixels_per_point()),
			style.underline.color,
		);
		painter.add(Shape::mesh(mesh));
		if let Some(color) = style.marked_digit {
			let digit = &self.state.text[index..index + 1];
			let (digit_galley, _) = field_input::centered_text_origin(ui, rect, digit);
			painter.galley_with_override_text_color(pos2(x_min, origin.y), digit_galley, color);
		}
	}
}
