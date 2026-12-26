use super::Instance;
use crate::components::widgets::inputs::field_input;
use egui::{Event, Key, Modifiers};
use std::time::Duration;

/// How many seconds a key waits at most for the editor to analyze the text it was pressed in.
const MAX_WAIT: f64 = 1.;

fn is_typed(event: &Event) -> bool {
	matches!(event, Event::Key { pressed: true, .. } | Event::Text(_) | Event::Paste(_) | Event::Copy | Event::Cut | Event::Ime(_))
}

/// Whether the event is a key that the text editor moves the caret by.
fn moves_caret(event: &Event) -> bool {
	let Event::Key { key, pressed: true, modifiers, .. } = event else { return false };
	match key {
		Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End => true,
		Key::A => modifiers.command,
		_ => false,
	}
}

impl Instance<'_> {
	/// Whether the event acts on what the editor has yet to tell about the text, which is where its characters are and which names complete it.
	fn awaits_analysis(&self, event: &Event) -> bool {
		let list_awaited = self.state.completion_asked.is_some();
		let any_awaited = list_awaited || !self.up_to_date();
		match event {
			Event::Key {
				key: Key::Enter | Key::Escape,
				pressed: true,
				..
			} => list_awaited,
			Event::Key { key: Key::Tab, pressed: true, .. } => any_awaited,
			event => moves_caret(event) && any_awaited,
		}
	}

	pub(super) fn key_input(&mut self) -> Vec<Event> {
		let new_events = self.ctx.input_mut(|input| std::mem::take(&mut input.events));
		let held_events = std::mem::take(&mut self.state.held_events);
		let held_since = self.state.held_since.take().unwrap_or(self.now);
		let overdue = self.now - held_since >= MAX_WAIT;
		if overdue {
			self.state.completion_asked = None;
		}

		let mut kept = Vec::with_capacity(new_events.len());
		let mut menu_events = Vec::new();
		let (mut caret_moved, mut picked, mut awaits_analysis) = (false, false, false);
		for event in held_events.into_iter().chain(new_events) {
			if !self.state.focused {
				kept.push(event);
				continue;
			}

			if is_typed(&event) {
				// The text editor and the list of completions only take what they're given after all of these are handled
				let after_caret_move = caret_moved && !moves_caret(&event);
				let after_list = picked || (!menu_events.is_empty() && !self.is_for_completions(&event));
				if self.state.held_events.is_empty() && !overdue {
					awaits_analysis = self.awaits_analysis(&event);
				}
				if !self.state.held_events.is_empty() || after_caret_move || after_list || awaits_analysis {
					self.state.held_events.push(event);
					continue;
				}
				picked = self.is_for_completions(&event)
					&& !matches!(
						event,
						Event::Key {
							key: Key::ArrowUp | Key::ArrowDown,
							..
						}
					);
			}

			if !self.handle_event(&event, &mut menu_events) {
				caret_moved |= moves_caret(&event);
				kept.push(event);
			}
		}
		self.ctx.input_mut(|input| input.events = kept);

		if !self.state.held_events.is_empty() {
			self.state.held_since = Some(if overdue { self.now } else { held_since });
			// The analysis repaints as it arrives
			let delay = if awaits_analysis { MAX_WAIT } else { 0. };
			self.ctx.request_repaint_after(Duration::from_secs_f64(delay));
		}
		menu_events
	}

	fn handle_event(&mut self, event: &Event, menu_events: &mut Vec<Event>) -> bool {
		match event {
			Event::Key { key, pressed: true, modifiers, .. } => self.key_down(*key, *modifiers, event, menu_events),
			Event::Text(text) => {
				self.insert(text, true);
				true
			}
			Event::Paste(text) => {
				self.insert(text, false);
				true
			}
			Event::Ime(egui::ImeEvent::Commit(text)) if !text.is_empty() => {
				self.insert(text, false);
				true
			}
			Event::Copy => true,
			Event::Cut => {
				let selection = self.current_selection();
				if !selection.collapsed() {
					self.replace(selection, "", None, false);
				}
				true
			}
			Event::WindowFocused(focused) => {
				self.on_window_focused(*focused);
				false
			}
			// Includes the empty text that ends a composition without typing anything
			Event::Ime(_) | Event::MiddleClickPaste { .. } => true,
			_ => false,
		}
	}

	/// Makes the edits that are still waiting, as the field is being left. Without the analysis, there are no suggestions or brackets to act on.
	pub(super) fn apply_held_events(&mut self) {
		let held_events = std::mem::take(&mut self.state.held_events);
		if held_events.is_empty() {
			return;
		}

		let mut popup_open = self.state.completion_open || self.state.constant.is_some() || self.state.signature.is_some();
		self.close_completions();
		let focused = std::mem::replace(&mut self.state.focused, true);
		for event in held_events {
			match &event {
				Event::Key { key, modifiers, .. } if moves_caret(&event) => {
					let selection = self.moved_by_key(*key, *modifiers);
					self.place_selection(selection);
				}
				Event::Key { key: Key::Escape, pressed: true, .. } => {
					// Closing what's open comes ahead of canceling the edit
					if !std::mem::take(&mut popup_open) {
						self.state.text = self.props.value.clone();
						break;
					}
				}
				Event::Key { key: Key::Tab | Key::Escape, .. } => {}
				Event::Key { key: Key::Enter, modifiers, .. } if !modifiers.shift => break,
				_ => {
					self.handle_event(&event, &mut Vec::new());
				}
			}
			// Nothing is analyzed in time to be offered
			self.close_completions();
		}
		self.state.focused = focused;
	}

	/// Whether the open list of completions takes the key.
	fn is_for_completions(&self, event: &Event) -> bool {
		let Event::Key { key, pressed: true, modifiers, .. } = event else { return false };
		let list_key = match key {
			Key::ArrowUp | Key::ArrowDown => true,
			Key::Enter | Key::Tab => !modifiers.shift,
			_ => false,
		};
		self.state.completion_open && list_key
	}

	fn key_down(&mut self, key: Key, modifiers: Modifiers, event: &Event, menu_events: &mut Vec<Event>) -> bool {
		let accel = modifiers.command;

		if self.state.completion_open {
			if self.is_for_completions(event) {
				if matches!(key, Key::ArrowUp | Key::ArrowDown) {
					menu_events.push(event.clone());
					return true;
				}
				menu_events.push(Event::Key {
					key: Key::Enter,
					physical_key: None,
					pressed: true,
					repeat: false,
					modifiers: Modifiers::NONE,
				});
				return true;
			}
			if key == Key::Escape {
				self.close_completions();
				return true;
			}
			if matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End | Key::PageUp | Key::PageDown) {
				self.close_completions();
			}
		}

		let asks_for_completions = (modifiers.ctrl && key == Key::Space) || (cfg!(target_os = "macos") && modifiers.alt && key == Key::Escape);
		if asks_for_completions {
			self.suggest();
			return true;
		}

		match key {
			Key::Tab => {
				if self.step_through_brackets(modifiers.shift) {
					self.state.signature_open = true;
				} else if !(modifiers.ctrl || modifiers.mac_cmd || modifiers.alt) {
					field_input::move_tab_focus(&self.ctx, self.edit_id, modifiers.shift);
				}
				true
			}
			Key::Escape if self.state.dragging => false,
			Key::Escape if self.state.constant.is_some() => {
				self.close_constant();
				true
			}
			Key::Escape if self.state.signature.is_some() => {
				self.close_signature();
				true
			}
			Key::Enter => {
				if modifiers.shift {
					let selection = self.current_selection();
					self.replace(selection, "\n", None, false);
				} else {
					self.commit();
				}
				true
			}
			Key::Escape => {
				self.cancel();
				true
			}
			Key::Z if accel => {
				self.restore(modifiers.shift);
				true
			}
			Key::Y if accel => {
				self.restore(true);
				true
			}
			Key::Backspace | Key::Delete => {
				self.delete(key == Key::Backspace, modifiers);
				true
			}
			Key::H | Key::K | Key::U | Key::W if modifiers.ctrl => true,
			_ => false,
		}
	}
}
