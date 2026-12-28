use super::{ENTRY_HEIGHT, Menu, MenuLevel, has_children};
use crate::components::editor;
use crate::stores::dropdown_menus;
use egui::{Context, Event, Key, Modifiers};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;

#[derive(Clone, Copy, Debug, PartialEq)]
enum KeyOutcome {
	Handled,
	Unhandled,
	CloseSubmenu,
	NextMenu,
	PreviousMenu,
}

enum KeyInput<'a> {
	Key(Key, Modifiers),
	Text(&'a str, Modifiers),
}

impl<'a> Menu<'a> {
	pub(super) fn key_input(&mut self, ctx: &Context) {
		editor::frame(ctx, |frame| frame.menu_takes_keys = true);

		let (any_keys, modifiers) = ctx.input(|input| (input.events.iter().any(|event| matches!(event, Event::Key { pressed: true, .. } | Event::Text(_))), input.modifiers));
		if !any_keys {
			return;
		}

		let events = ctx.input_mut(|input| std::mem::take(&mut input.events));
		let mut kept = Vec::with_capacity(events.len());
		for event in events {
			let input = match &event {
				Event::Key { key, pressed: true, modifiers, .. } if self.open && *key != Key::Space => Some(KeyInput::Key(*key, *modifiers)),
				Event::Text(text) if self.open => Some(KeyInput::Text(text, modifiers)),
				_ => None,
			};
			let routed = input.is_some();
			let outcome = input.map_or(KeyOutcome::Unhandled, |input| self.keydown(input, ctx));
			if outcome == KeyOutcome::Unhandled {
				self.left_for_search_box |= routed && (0..self.state.levels.len()).any(|index| self.search_focused(index));
				kept.push(event);
			}
		}
		ctx.input_mut(|input| input.events = kept);
	}

	fn keydown(&mut self, input: KeyInput, ctx: &Context) -> KeyOutcome {
		self.state.wheel_hover_pending = false;

		let outcome = self.route_key(0, &input);
		if self.props.arrow_keys_open_neighbor_menus {
			if outcome != KeyOutcome::Unhandled {
				dropdown_menus::with(ctx, |store| store.menu_bar_keyboard_leads = true);
			}
			match outcome {
				KeyOutcome::NextMenu => self.open_neighbor_menu(ctx, 1),
				KeyOutcome::PreviousMenu => self.open_neighbor_menu(ctx, -1),
				_ => {}
			}
		}
		outcome
	}

	fn route_key(&mut self, index: usize, input: &KeyInput) -> KeyOutcome {
		self.level(index).aim = None;

		if self.state.levels.get(index + 1).is_some_and(MenuLevel::has_position) {
			let outcome = self.route_key(index + 1, input);
			if outcome != KeyOutcome::CloseSubmenu {
				return outcome;
			}

			let entry = self.open_child_entry(index);
			self.set_open_child(index, None);
			self.highlight_from_keys(index, entry);
			self.focus_search(index);
			return KeyOutcome::Handled;
		}

		self.handle_key(index, input)
	}

	fn keyboard_start(&self, index: usize) -> Option<&'a MenuListEntry> {
		let level = &self.state.levels[index];
		if level.pointer_led
			&& let Some(hovered) = &level.hovered
		{
			return self.find(index, hovered);
		}
		let value = level.highlighted.as_ref().or(level.hovered.as_ref());
		match value {
			Some(value) => self.find(index, value),
			None => self.open_child_entry(index),
		}
	}

	fn handle_key(&mut self, index: usize, input: &KeyInput) -> KeyOutcome {
		let submenu = index > 0;
		let search_box_focused = self.search_focused(index);
		// An empty search box leaves the keys that would move or edit within its text to the menu
		let search_focused = search_box_focused && !self.state.levels[index].search.is_empty();
		let start = self.keyboard_start(index);
		let start_opening_submenu = start.filter(|entry| !entry.disabled && has_children(entry));

		let (key, modifiers) = match input {
			KeyInput::Key(key, modifiers) => (*key, *modifiers),
			KeyInput::Text(" ", modifiers) if !search_focused && !modifiers.alt => return self.confirm(index, start, start_opening_submenu),
			KeyInput::Text(text, modifiers) => return self.type_into_search(index, text, *modifiers, search_box_focused),
		};

		if modifiers.ctrl || modifiers.command || modifiers.mac_cmd || modifiers.alt {
			return KeyOutcome::Unhandled;
		}

		match key {
			Key::ArrowDown => self.move_highlight(index, 1, true),
			Key::ArrowUp => self.move_highlight(index, -1, true),
			Key::Tab => self.move_highlight(index, if modifiers.shift { -1 } else { 1 }, true),
			Key::PageDown => self.move_highlight(index, self.page_entry_count(index), false),
			Key::PageUp => self.move_highlight(index, -self.page_entry_count(index), false),
			Key::End if !search_focused => self.move_highlight(index, isize::MAX, false),
			Key::Home if !search_focused => self.move_highlight(index, isize::MIN, false),
			Key::ArrowRight => {
				if let Some(entry) = start_opening_submenu {
					self.enter_submenu(index, entry);
					KeyOutcome::Handled
				} else if search_focused {
					KeyOutcome::Unhandled
				} else {
					KeyOutcome::NextMenu
				}
			}
			Key::ArrowLeft => {
				if search_focused {
					KeyOutcome::Unhandled
				} else if submenu {
					KeyOutcome::CloseSubmenu
				} else {
					KeyOutcome::PreviousMenu
				}
			}
			Key::Escape => {
				if submenu {
					return KeyOutcome::CloseSubmenu;
				}

				if self.props.holds_value {
					let opened_with = self.state.value_when_opened.clone();
					self.level(0).highlighted = opened_with;
				}
				self.open = false;
				KeyOutcome::Handled
			}
			Key::Enter => self.confirm(index, start, start_opening_submenu),
			Key::Backspace if !self.state.levels[index].search.is_empty() && !search_focused => {
				self.level(index).search.pop();
				self.focus_search(index);
				KeyOutcome::Handled
			}
			_ => KeyOutcome::Unhandled,
		}
	}

	fn confirm(&mut self, index: usize, start: Option<&'a MenuListEntry>, start_opening_submenu: Option<&'a MenuListEntry>) -> KeyOutcome {
		let level = &self.state.levels[index];
		if self.left_for_search_box || (self.props.widget_id.is_some() && !level.search.trim().is_empty() && level.search != level.shown_search) {
			return KeyOutcome::Handled;
		}

		if let Some(entry) = start_opening_submenu {
			self.enter_submenu(index, entry);
			return KeyOutcome::Handled;
		}

		match start.filter(|entry| !entry.disabled) {
			Some(entry) => self.pick(index, entry),
			None if index == 0 && self.props.holds_value => self.open = false,
			None => {}
		}
		KeyOutcome::Handled
	}

	fn move_highlight(&mut self, index: usize, step: isize, wrapping: bool) -> KeyOutcome {
		let choices = self.selectable_entries(index);
		if choices.is_empty() {
			return KeyOutcome::Handled;
		}
		let count = choices.len() as isize;

		let current = self.keyboard_start(index);
		let current_index = current.and_then(|current| choices.iter().position(|entry| entry.value == current.value));
		let holds_value = index == 0 && self.props.holds_value;

		let new_index = if step == isize::MAX {
			count - 1
		} else if step == isize::MIN {
			0
		} else {
			match current_index {
				None if step > 0 => 0,
				None => count - 1,
				Some(current) if wrapping && !holds_value => (current as isize + step).rem_euclid(count),
				Some(current) => (current as isize + step).clamp(0, count - 1),
			}
		};

		self.highlight_from_keys(index, Some(choices[new_index as usize]));
		KeyOutcome::Handled
	}

	fn page_entry_count(&self, index: usize) -> isize {
		((self.state.levels[index].scrolling_height / ENTRY_HEIGHT).floor() as isize - 1).max(1)
	}

	fn highlight_from_keys(&mut self, index: usize, entry: Option<&MenuListEntry>) {
		self.level(index).pointer_led = false;

		let open_child = self.state.levels[index].open_child_value.as_deref();
		if open_child.is_some() && open_child != entry.map(|entry| entry.value.as_str()) {
			self.set_open_child(index, None);
		}

		let level = self.level(index);
		level.highlighted = entry.map(|entry| entry.value.clone());
		level.reveal = true;
	}

	fn enter_submenu(&mut self, index: usize, entry: &'a MenuListEntry) {
		self.set_open_child(index, Some(entry.value.clone()));
		self.highlight_from_keys(index, Some(entry));
		let level = self.level(index);
		level.blur_search = level.search_focused;

		let first = self.selectable_entries(index + 1).first().copied();
		self.highlight_from_keys(index + 1, first);
	}

	fn type_into_search(&mut self, index: usize, text: &str, modifiers: Modifiers, search_focused: bool) -> KeyOutcome {
		if text.chars().any(char::is_control) || (text == " " && self.state.levels[index].search.is_empty()) {
			return KeyOutcome::Unhandled;
		}
		if self.props.widget_id.is_none() {
			return KeyOutcome::Unhandled;
		}

		if modifiers.ctrl || modifiers.command || modifiers.mac_cmd || modifiers.alt {
			return KeyOutcome::Unhandled;
		}

		if search_focused {
			return KeyOutcome::Unhandled;
		}

		let level = self.level(index);
		level.pointer_led = false;
		level.search.push_str(text);
		self.focus_search(index);
		KeyOutcome::Handled
	}

	fn focus_search(&mut self, index: usize) {
		if self.shows_search_box(index) {
			self.level(index).focus_search = true;
		}
	}

	fn search_focused(&self, index: usize) -> bool {
		self.shows_search_box(index) && self.state.levels[index].search_focused
	}

	fn open_neighbor_menu(&mut self, ctx: &Context, step: isize) {
		let id = self.id;
		let neighbors = editor::last_frame(ctx, |last| dropdown_menus::neighbors(&last.spawners, id));
		let count = neighbors.len() as isize;
		let Some(position) = neighbors.iter().position(|spawner| spawner.id == id) else { return };
		let neighbor = neighbors[(position as isize + step).rem_euclid(count) as usize];
		if neighbor.id == id {
			return;
		}

		self.open = false;
		dropdown_menus::with(ctx, |store| {
			store.menu_opened_by_arrow_keys = true;
			store.clicked_spawner = Some(neighbor.id);
		});
		if editor::frame(ctx, |frame| frame.spawners.iter().any(|spawner| spawner.id == neighbor.id)) {
			ctx.request_discard("A menu handed over to a neighbor drawn before it");
		}
		ctx.request_repaint();
	}
}

impl MenuLevel {
	fn has_position(&self) -> bool {
		self.highlighted.is_some() || self.hovered.is_some() || !self.search.is_empty()
	}
}
