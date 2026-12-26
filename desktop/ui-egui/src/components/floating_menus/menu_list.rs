mod draw;
mod keys;
mod opening;
mod pointer;
mod row;
mod style;

pub(crate) use style::style;

use crate::components::editor::{keep_state, take_state};
use crate::stores::menu_search::MenuSearchReply;
use crate::theme;
use egui::class::Classes;
use egui::widget_style::WidgetState;
use egui::{Id, Pos2, Rect, Ui};
use graphite_editor::messages::layout::utility_types::layout_widget::WidgetId;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;
use row::{Found, rows_width};
use std::collections::HashMap;
use std::sync::Arc;
use style::MenuListStyle;

const ENTRY_HEIGHT: f32 = 20.;
const RESULT_VALUE_SEPARATOR: &str = "\u{1F}";

#[derive(Default)]
pub(crate) struct MenuListProps<'a> {
	pub entries: &'a [Vec<MenuListEntry>],
	pub entries_hash: u64,
	pub active_entry: Option<&'a MenuListEntry>,
	pub direction: MenuDirection,
	pub min_width: f32,
	pub max_height: Option<f32>,
	pub draw_icon: bool,
	pub monospace: bool,
	pub scrollable_y: bool,
	pub virtual_scrolling: bool,
	pub width_only_grows: bool,
	pub highlight_follows_active_entry: bool,
	pub holds_value: bool,
	pub arrow_keys_open_neighbor_menus: bool,
	pub widget_id: Option<WidgetId>,
	pub search_reply: Option<&'a MenuSearchReply>,
	pub initial_search: Option<&'a str>,
	pub window_edge_margin: f32,
	pub slides_to_fit: bool,
	pub kept_open: bool,
	pub popover: bool,
}

#[derive(Default)]
pub(crate) struct MenuListOutput {
	pub active_entry: Option<MenuListEntry>,
	pub selected_entry_value_path: Option<Vec<String>>,
	pub preview: Option<MenuListEntry>,
	pub search: Option<MenuSearch>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MenuSearch {
	pub value_path: Vec<String>,
	pub search: String,
}

#[derive(Default)]
struct SearchResults {
	entries: Vec<MenuListEntry>,
	breadcrumbs: Vec<String>,
	label_matches: Vec<Vec<u32>>,
	keywords: Vec<Option<String>>,
	keyword_matches: Vec<Vec<u32>>,
}

#[derive(Clone, Default)]
struct MenuLevel {
	open_child_value: Option<String>,
	search: String,
	requested: Option<(String, u64)>,
	shown_search: String,
	results: Arc<SearchResults>,
	spent_reply: Option<u64>,
	watched: Option<(String, u64)>,
	highlighted: Option<String>,
	hovered: Option<String>,
	pointer_led: bool,
	aim: Option<(String, f64)>,
	scroll: f32,
	scroll_range: f32,
	reveal: bool,
	search_focused: bool,
	focus_search: bool,
	blur_search: bool,
	max_width: f32,
	content: Option<Rect>,
	scrolling_height: f32,
	rows: Vec<(usize, Rect)>,
}

#[derive(Clone, Default)]
struct MenuState {
	levels: Vec<MenuLevel>,
	was_open: bool,
	value_when_opened: Option<String>,
	last_previewed_value: Option<String>,
	last_active_entry: (Option<String>, u64),
	pointer_trail: Vec<Pos2>,
	wheel_hover_pending: bool,
}

struct Menu<'a> {
	props: &'a MenuListProps<'a>,
	results: &'a [Arc<SearchResults>],
	state: MenuState,
	open: bool,
	output: MenuListOutput,
	now: f64,
	id: Id,
	spawner: Rect,
	left_for_search_box: bool,
}

fn has_children(entry: &MenuListEntry) -> bool {
	!entry.children.is_empty()
}

fn level_entries<'e>(entries: &'e [Vec<MenuListEntry>], levels: &[MenuLevel], index: usize) -> &'e [Vec<MenuListEntry>] {
	let mut entries = entries;
	for level in &levels[..index] {
		let Some(value) = &level.open_child_value else { return &[] };
		match entries.iter().flatten().find(|entry| &entry.value == value) {
			Some(entry) => entries = &entry.children,
			None => return &[],
		}
	}
	entries
}

type EntryIndex<'p, 'e> = HashMap<&'p [String], HashMap<&'e str, &'e MenuListEntry>>;

fn resolve_path<'p, 'e>(sections: &'e [Vec<MenuListEntry>], value_path: &'p [String], index: &mut EntryIndex<'p, 'e>) -> Option<Vec<&'e MenuListEntry>> {
	let mut sections = sections;
	let mut chain = Vec::with_capacity(value_path.len());
	for (depth, value) in value_path.iter().enumerate() {
		let entries = index
			.entry(&value_path[..depth])
			.or_insert_with(|| sections.iter().flatten().map(|entry| (entry.value.as_str(), entry)).collect());
		let entry = *entries.get(value.as_str())?;
		chain.push(entry);
		sections = &entry.children;
	}
	Some(chain)
}

fn parents_value_path(levels: &[MenuLevel], index: usize) -> Vec<String> {
	levels[..index].iter().filter_map(|level| level.open_child_value.clone()).collect()
}

impl<'a> Menu<'a> {
	fn level(&mut self, index: usize) -> &mut MenuLevel {
		&mut self.state.levels[index]
	}

	fn entries(&self, index: usize) -> &'a [Vec<MenuListEntry>] {
		level_entries(self.props.entries, &self.state.levels, index)
	}

	fn entries_hash(&self, index: usize) -> u64 {
		let Some(parent) = index.checked_sub(1) else { return self.props.entries_hash };
		let value = self.state.levels[parent].open_child_value.as_deref();
		self.entries(parent)
			.iter()
			.flatten()
			.find(|entry| Some(entry.value.as_str()) == value)
			.map_or(0, |entry| entry.children_hash)
	}

	fn results(&self, index: usize) -> Option<&'a SearchResults> {
		let results: &'a [Arc<SearchResults>] = self.results;
		let searching = !self.state.levels[index].shown_search.trim().is_empty();
		results.get(index).filter(|_| searching).map(|results| &**results)
	}

	fn shows_search_box(&self, index: usize) -> bool {
		!self.state.levels[index].search.is_empty() || (index == 0 && self.props.initial_search.is_some())
	}

	fn shown_sections(&self, index: usize) -> &'a [Vec<MenuListEntry>] {
		match self.results(index) {
			Some(results) => std::slice::from_ref(&results.entries),
			None => self.entries(index),
		}
	}

	fn shown(&self, index: usize) -> Vec<&'a MenuListEntry> {
		self.shown_sections(index).iter().flatten().collect()
	}

	fn find(&self, index: usize, value: &str) -> Option<&'a MenuListEntry> {
		self.shown_sections(index).iter().flatten().find(|entry| entry.value == value)
	}

	fn selectable_entries(&self, index: usize) -> Vec<&'a MenuListEntry> {
		self.shown(index).into_iter().filter(|entry| !entry.disabled).collect()
	}

	fn open_child_entry(&self, index: usize) -> Option<&'a MenuListEntry> {
		let value = self.state.levels[index].open_child_value.as_ref()?;
		self.find(index, value)
	}

	fn set_open_child(&mut self, index: usize, value: Option<String>) {
		if self.state.levels[index].open_child_value == value {
			return;
		}
		self.state.levels.truncate(index + 1);
		if value.is_some() {
			self.state.levels.push(MenuLevel::default());
		}
		self.level(index).open_child_value = value;
	}
}

pub(crate) fn show(ui: &mut Ui, id: Id, spawner: Rect, props: MenuListProps, open: &mut bool) -> MenuListOutput {
	let ctx = ui.ctx().clone();

	let state_id = id.with("menu_list");
	let mut state: MenuState = take_state(ui, state_id).unwrap_or_default();
	if !*open && !state.was_open {
		return MenuListOutput::default();
	}

	opening::take_search_reply(&props, &mut state.levels);
	let results: Vec<Arc<SearchResults>> = state.levels.iter().map(|level| level.results.clone()).collect();
	let mut menu = Menu {
		props: &props,
		results: &results,
		state,
		open: *open,
		output: MenuListOutput::default(),
		now: ctx.input(|input| input.time),
		id,
		spawner,
		left_for_search_box: false,
	};

	if menu.open && !menu.state.was_open {
		menu.on_open(&ctx);
	}
	if menu.open {
		menu.watch_active_entry();
		menu.watch_filtered_entries();
		menu.pointer_input(&ctx);
		menu.key_input(&ctx);
		menu.take_over_after_aim(&ctx);
	}
	if menu.open {
		menu.request_search(&ctx);
		menu.watch_filtered_entries();
		menu.watch_previewed_entry();

		menu.draw(ui, 0, None);
	}
	if !menu.open && menu.state.was_open {
		menu.on_close(&ctx);
	}

	*open = menu.open;
	let Menu { state, output, .. } = menu;
	keep_state(ui, state_id, state);
	output
}

pub(crate) fn natural_width(ui: &Ui, entries: &[Vec<MenuListEntry>], draw_icon: bool) -> f32 {
	let style = theme::style::<MenuListStyle>(ui, &Classes::default(), WidgetState::Inactive);
	rows_width(ui, entries.iter().flatten().map(|entry| (entry, Found::default())), draw_icon, &style).round()
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::Context;

	pub(super) fn themed(run: impl FnMut(&mut Ui)) {
		let ctx = Context::default();
		ctx.set_fonts(theme::font_definitions());
		theme::register(&ctx);
		ctx.run_ui(egui::RawInput::default(), run).textures_delta.clear();
	}
}
