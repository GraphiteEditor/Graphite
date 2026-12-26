use super::{Instance, MathExpressionInputEvent};

impl Instance<'_> {
	fn return_focus(&mut self) {
		if self.state.focused {
			return;
		}

		self.focus_editor();
		if let Some(selection) = self.state.held_selection.take() {
			self.place_selection(selection);
		}
	}

	pub(super) fn focus_editor(&mut self) {
		self.ctx.memory_mut(|memory| memory.request_focus(self.edit_id));
		if !self.state.focused {
			self.state.focused = true;
			self.on_focus();
		}
	}

	fn blur(&mut self) {
		self.ctx.memory_mut(|memory| memory.surrender_focus(self.edit_id));
		if self.state.focused {
			self.state.focused = false;
			self.on_blur(false);
		}
	}

	fn on_focus(&mut self) {
		if !self.state.pressing {
			self.state.adjusting = false;
		}
		if !self.state.editing {
			self.state.editing = true;
			self.state.undo_stack.clear();
			self.state.redo_stack.clear();
			self.state.typing_end = None;
		}
		self.state.last_interaction = self.now;
	}

	fn on_blur(&mut self, to_popover: bool) {
		if self.state.adjusting {
			self.state.held_selection = Some(self.state.pending.take().unwrap_or(self.state.selection));
			if !to_popover {
				self.return_focus();
			}
			return;
		}

		self.finish_editing();
	}

	/// Commits the text when the window loses focus, and goes on editing it once the window has the focus again.
	pub(super) fn on_window_focused(&mut self, focused: bool) {
		if focused {
			self.on_focus();
		} else if !self.state.adjusting {
			self.finish_editing();
		}
	}

	fn finish_editing(&mut self) {
		if self.state.editing {
			self.apply_held_events();
		}

		self.close_completions();
		self.close_signature();
		self.close_constant();
		self.state.pending = None;
		self.state.held_events.clear();
		self.state.held_since = None;
		if !self.state.editing {
			return;
		}
		self.state.editing = false;
		if self.state.text != self.props.value {
			self.outgoing.push(MathExpressionInputEvent::CommitText(self.state.text.clone()));
		}
	}

	pub(super) fn commit(&mut self) {
		self.blur();
	}

	pub(super) fn cancel(&mut self) {
		self.state.editing = false;
		self.state.pending = None;
		self.state.text = self.props.value.clone();
		self.blur();
	}

	pub(super) fn sync_focus(&mut self) {
		let focused = self.ctx.memory(|memory| memory.has_focus(self.edit_id));
		let field_focused = self.popover_field_focused();
		if self.state.focused && !focused {
			self.state.focused = false;
			self.on_blur(field_focused);
		} else if !self.state.focused && focused {
			self.state.focused = true;
			self.on_focus();
		}

		if self.state.popover_field_focused && !field_focused && !self.state.focused {
			if self.state.adjusting {
				self.return_focus();
			} else {
				self.finish_editing();
			}
		}
		self.state.popover_field_focused = self.popover_field_focused();
	}
}
