use super::Instance;
use crate::components::widgets::inputs::field_input;
use egui::{Event, Key, Modifiers};

impl Instance<'_> {
	pub(super) fn key_input(&mut self) -> Vec<Event> {
		let events = self.ctx.input_mut(|input| std::mem::take(&mut input.events));
		let mut kept = Vec::with_capacity(events.len());
		let mut menu_events = Vec::new();
		for event in events {
			if !self.state.focused {
				kept.push(event);
				continue;
			}
			let taken = match &event {
				Event::Key { key, pressed: true, modifiers, .. } => self.key_down(*key, *modifiers, &event, &mut menu_events),
				Event::Text(text) => {
					self.insert(text, true);
					true
				}
				Event::Paste(text) | Event::Ime(egui::ImeEvent::Commit(text)) => {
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
				Event::Ime(_) | Event::MiddleClickPaste { .. } => true,
				_ => false,
			};
			if !taken {
				kept.push(event);
			}
		}
		self.ctx.input_mut(|input| input.events = kept);
		menu_events
	}

	fn key_down(&mut self, key: Key, modifiers: Modifiers, event: &Event, menu_events: &mut Vec<Event>) -> bool {
		let accel = modifiers.command;

		if self.state.completion_open {
			if matches!(key, Key::ArrowUp | Key::ArrowDown) {
				menu_events.push(event.clone());
				return true;
			}
			if matches!(key, Key::Enter | Key::Tab) && !modifiers.shift {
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
