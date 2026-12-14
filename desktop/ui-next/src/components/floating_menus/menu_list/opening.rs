use super::{Menu, MenuLevel, MenuState};
use crate::stores::dropdown_menus;
use egui::Context;

impl<'a> Menu<'a> {
	pub(super) fn on_open(&mut self, ctx: &Context) {
		let active = self.props.active_entry.map(|entry| entry.value.clone());
		self.state = MenuState {
			levels: vec![MenuLevel {
				highlighted: active.clone(),
				..Default::default()
			}],
			was_open: true,
			value_when_opened: active.clone(),
			last_previewed_value: active.clone(),
			last_active_entry: (active, self.props.entries_hash),
			..Default::default()
		};

		let by_arrow_keys = dropdown_menus::with(ctx, |store| {
			if self.props.arrow_keys_open_neighbor_menus {
				store.menu_bar_keyboard_leads = false;
			}
			let by_arrow_keys = store.menu_opened_by_arrow_keys;
			if by_arrow_keys {
				store.menu_opened_by_arrow_keys = false;
				store.menu_bar_keyboard_leads = true;
			}
			by_arrow_keys
		});

		if by_arrow_keys {
			let first = self.selectable_entries(0).first().map(|entry| entry.value.clone());
			self.level(0).highlighted = first;
		}
	}

	pub(super) fn on_close(&mut self, ctx: &Context) {
		if self.props.holds_value
			&& let Some(highlighted) = self.state.levels.first().and_then(|level| level.highlighted.as_deref())
			&& Some(highlighted) != self.state.value_when_opened.as_deref()
			&& let Some(entry) = self.props.entries.iter().flatten().find(|entry| entry.value == highlighted)
		{
			self.output.active_entry = Some(entry.clone());
		}

		if self.props.arrow_keys_open_neighbor_menus {
			dropdown_menus::with(ctx, |store| {
				if !store.menu_opened_by_arrow_keys {
					store.menu_bar_keyboard_leads = false;
				}
			});
		}

		self.state = MenuState::default();
	}

	pub(super) fn watch_filtered_entries(&mut self) {
		let mut index = 0;
		while index < self.state.levels.len() {
			let hash = if index == 0 {
				self.props.entries_hash
			} else {
				self.open_child_entry(index - 1).map_or(0, |entry| entry.children_hash)
			};
			let filtered = (self.state.levels[index].search.clone(), hash);
			if self.state.levels[index].filtered.as_ref() != Some(&filtered) {
				let shown = self.shown(index);
				let is_shown = |value: &Option<String>| value.as_ref().is_some_and(|value| shown.iter().any(|entry| &entry.value == value));
				let first_result = shown.iter().find(|entry| !entry.disabled).map(|entry| entry.value.clone());

				let level = self.level(index);
				level.filtered = Some(filtered);
				if !level.search.is_empty() && !is_shown(&level.highlighted) {
					level.highlighted = first_result;
				}
				if !is_shown(&level.hovered) {
					level.hovered = None;
				}
				if level.highlighted.is_some() {
					level.reveal = true;
				}
				if !is_shown(&level.open_child_value) {
					self.set_open_child(index, None);
				}
			}
			index += 1;
		}
	}

	pub(super) fn watch_active_entry(&mut self) {
		let given = (self.props.active_entry.map(|entry| entry.value.clone()), self.props.entries_hash);
		let repeated = given == self.state.last_active_entry;
		self.state.last_active_entry = given.clone();
		if !self.props.highlight_follows_active_entry || repeated {
			return;
		}
		let (Some(active), _) = given else { return };

		let level = self.level(0);
		level.highlighted = Some(active);
		level.pointer_led = false;
		level.reveal = true;
	}

	pub(super) fn watch_previewed_entry(&mut self) {
		if !self.props.holds_value {
			return;
		}
		let level = &self.state.levels[0];
		let value = level.hovered.as_ref().filter(|_| level.pointer_led).or(level.highlighted.as_ref()).cloned();
		if let Some(value) = value
			&& Some(&value) != self.state.last_previewed_value.as_ref()
		{
			self.output.preview = self.find(0, &value).cloned();
			self.state.last_previewed_value = Some(value);
		}
	}
}
