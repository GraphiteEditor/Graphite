use super::{Menu, MenuLevel, MenuListProps, MenuSearch, MenuState, RESULT_VALUE_SEPARATOR, SearchResults, level_entries, parents_value_path, resolve_path};
use crate::stores::dropdown_menus;
use egui::Context;
use graphite_editor::messages::layout::utility_types::menu_search::MenuSearchResult;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;
use std::collections::HashMap;
use std::sync::Arc;

impl SearchResults {
	fn resolve(sections: &[Vec<MenuListEntry>], found: &[MenuSearchResult]) -> Self {
		let mut results = Self::default();
		let mut index = HashMap::new();
		for MenuSearchResult {
			value_path,
			keyword,
			label_matches,
			keyword_matches,
		} in found
		{
			let Some(chain) = resolve_path(sections, value_path, &mut index) else { continue };
			let Some((entry, parents)) = chain.split_last() else { continue };
			results.entries.push(MenuListEntry {
				value: value_path.join(RESULT_VALUE_SEPARATOR),
				children: Vec::new(),
				..MenuListEntry::clone(entry)
			});
			results.breadcrumbs.push(parents.iter().map(|parent| format!("{} ›", parent.label)).collect::<Vec<_>>().join(" "));
			results.label_matches.push(label_matches.clone());
			results.keywords.push(keyword.clone().filter(|keyword| !keyword.is_empty()));
			results.keyword_matches.push(keyword_matches.clone());
		}
		results
	}
}

pub(super) fn take_search_reply(props: &MenuListProps, levels: &mut [MenuLevel]) {
	// A search that was cleared shows every entry again before any keys act on what's shown
	for level in levels.iter_mut().filter(|level| level.search.trim().is_empty() && !level.shown_search.is_empty()) {
		level.requested = None;
		level.shown_search.clear();
		level.results = Default::default();
	}

	let Some(reply) = props.search_reply.filter(|reply| Some(reply.widget_id) == props.widget_id) else {
		return;
	};

	for index in 0..levels.len() {
		let level = &levels[index];
		let asked = level.requested.as_ref().is_some_and(|(search, _)| *search == reply.search) && level.search == reply.search;
		if !asked || level.spent_reply == Some(reply.generation) || parents_value_path(levels, index) != reply.value_path {
			continue;
		}
		let results = SearchResults::resolve(level_entries(props.entries, levels, index), &reply.results);
		let level = &mut levels[index];
		level.shown_search.clone_from(&reply.search);
		level.results = Arc::new(results);
		level.spent_reply = Some(reply.generation);
	}
}

impl<'a> Menu<'a> {
	pub(super) fn on_open(&mut self, ctx: &Context) {
		let active = self.props.active_entry.map(|entry| entry.value.clone());
		self.state = MenuState {
			levels: vec![MenuLevel {
				highlighted: active.clone(),
				search: self.props.initial_search.unwrap_or_default().to_string(),
				focus_search: self.props.initial_search.is_some(),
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

	pub(super) fn request_search(&mut self, ctx: &Context) {
		for index in 0..self.state.levels.len() {
			let level = &self.state.levels[index];
			if level.search.trim().is_empty() {
				if level.requested.is_some() || !level.shown_search.is_empty() {
					let level = self.level(index);
					level.requested = None;
					level.shown_search.clear();
					level.results = Default::default();
				}
				continue;
			}

			let requested = (level.search.clone(), self.entries_hash(index));
			if self.props.widget_id.is_some() && level.requested.as_ref() != Some(&requested) {
				if self.output.search.is_some() {
					ctx.request_repaint();
					continue;
				}
				self.output.search = Some(MenuSearch {
					value_path: parents_value_path(&self.state.levels, index),
					search: requested.0.clone(),
				});
				let spent_reply = self.props.search_reply.map(|reply| reply.generation);
				let level = self.level(index);
				level.requested = Some(requested);
				level.spent_reply = spent_reply;
			}
		}
	}

	pub(super) fn watch_filtered_entries(&mut self) {
		let mut index = 0;
		while index < self.state.levels.len() {
			let level = &self.state.levels[index];
			let searching = self.results(index).is_some();
			let watched = if searching {
				(level.shown_search.clone(), level.spent_reply.unwrap_or_default())
			} else {
				(String::new(), self.entries_hash(index))
			};
			if level.watched.as_ref() != Some(&watched) {
				let new_search = level.watched.as_ref().map_or("", |(search, _)| search.as_str()) != watched.0;
				let shown = self.shown(index);
				let is_shown = |value: &Option<String>| value.as_ref().is_some_and(|value| shown.iter().any(|entry| &entry.value == value));
				let first_result = shown.iter().find(|entry| !entry.disabled).map(|entry| entry.value.clone());
				let held = self.props.active_entry.filter(|_| index == 0 && self.props.holds_value).map(|entry| entry.value.clone());

				let level = self.level(index);
				level.watched = Some(watched);
				if new_search {
					level.highlighted = if searching { first_result } else { held };
					level.pointer_led = false;
				} else if searching && !is_shown(&level.highlighted) {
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

#[cfg(test)]
mod tests {
	use super::*;

	fn sections() -> Vec<Vec<MenuListEntry>> {
		let copy = MenuListEntry::new("copy").label("Copy");
		vec![vec![MenuListEntry::new("edit").label("Edit").children(vec![vec![copy]]), MenuListEntry::new("delete").label("Delete")]]
	}

	fn value_paths(paths: &[&[&str]]) -> Vec<MenuSearchResult> {
		paths
			.iter()
			.map(|path| MenuSearchResult {
				value_path: path.iter().map(|value| value.to_string()).collect(),
				..Default::default()
			})
			.collect()
	}

	fn values(results: &SearchResults) -> Vec<&str> {
		results.entries.iter().map(|entry| entry.value.as_str()).collect()
	}

	#[test]
	fn a_result_resolves_through_submenus_with_their_labels_as_breadcrumb() {
		let results = SearchResults::resolve(&sections(), &value_paths(&[&["edit", "copy"], &["edit"]]));
		assert_eq!(values(&results), ["edit\u{1F}copy", "edit"]);
		assert_eq!(results.breadcrumbs, ["Edit ›", ""]);
		assert!(results.entries.iter().all(|entry| entry.children.is_empty()), "a result opens no submenu");
	}

	#[test]
	fn a_result_that_does_not_resolve_is_dropped() {
		let results = SearchResults::resolve(&sections(), &value_paths(&[&["edit", "paste"], &["delete"]]));
		assert_eq!(values(&results), ["delete"]);
		assert_eq!(results.breadcrumbs, [""]);
	}

	#[test]
	fn a_result_carries_the_positions_its_label_matched() {
		let found = [MenuSearchResult {
			value_path: vec!["delete".to_string()],
			label_matches: vec![0, 2],
			..Default::default()
		}];
		let results = SearchResults::resolve(&sections(), &found);
		assert_eq!(results.label_matches, [[0, 2]]);
	}

	#[test]
	fn a_result_found_by_a_keyword_carries_it_with_its_matched_positions() {
		let found = [
			MenuSearchResult {
				value_path: vec!["delete".to_string()],
				keyword: Some("Remove".to_string()),
				keyword_matches: vec![0, 1],
				..Default::default()
			},
			MenuSearchResult {
				value_path: vec!["edit".to_string()],
				keyword: Some(String::new()),
				..Default::default()
			},
		];
		let results = SearchResults::resolve(&sections(), &found);
		assert_eq!(results.keywords, [Some("Remove".to_string()), None]);
		assert_eq!(results.keyword_matches, [vec![0, 1], vec![]]);
	}
}
