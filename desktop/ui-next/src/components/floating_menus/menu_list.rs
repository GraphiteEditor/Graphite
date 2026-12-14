mod draw;
mod keys;
mod opening;
mod pointer;
mod row;
mod style;

pub(crate) use style::style;

use crate::components::editor::{keep_state, take_state};
use crate::theme;
use egui::class::Classes;
use egui::widget_style::WidgetState;
use egui::{Id, Pos2, Rect, Ui};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;
use row::rows_width;
use style::MenuListStyle;

const ENTRY_HEIGHT: f32 = 20.;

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
	pub highlight_follows_active_entry: bool,
	pub holds_value: bool,
	pub arrow_keys_open_neighbor_menus: bool,
}

#[derive(Default)]
pub(crate) struct MenuListOutput {
	pub active_entry: Option<MenuListEntry>,
	pub selected_entry_value_path: Option<Vec<String>>,
	pub preview: Option<MenuListEntry>,
}

#[derive(Clone, Default)]
struct MenuLevel {
	open_child_value: Option<String>,
	search: String,
	highlighted: Option<String>,
	hovered: Option<String>,
	pointer_led: bool,
	aim: Option<(String, f64)>,
	scroll: f32,
	scroll_range: f32,
	reveal: bool,
	filtered: Option<(String, u64)>,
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
	state: MenuState,
	open: bool,
	output: MenuListOutput,
	now: f64,
	id: Id,
	spawner: Rect,
}

fn in_search(search: &str, entry: &MenuListEntry) -> bool {
	search.is_empty() || entry.label.to_lowercase().contains(&search.to_lowercase())
}

fn has_children(entry: &MenuListEntry) -> bool {
	!entry.children.is_empty()
}

impl<'a> Menu<'a> {
	fn level(&mut self, index: usize) -> &mut MenuLevel {
		&mut self.state.levels[index]
	}

	fn entries(&self, index: usize) -> &'a [Vec<MenuListEntry>] {
		let mut entries: &'a [Vec<MenuListEntry>] = self.props.entries;
		for level in &self.state.levels[..index] {
			let Some(value) = &level.open_child_value else { return &[] };
			match entries.iter().flatten().find(|entry| &entry.value == value && in_search(&level.search, entry)) {
				Some(entry) => entries = &entry.children,
				None => return &[],
			}
		}
		entries
	}

	fn shown(&self, index: usize) -> Vec<&'a MenuListEntry> {
		let search = &self.state.levels[index].search;
		self.entries(index).iter().flatten().filter(|entry| in_search(search, entry)).collect()
	}

	fn find(&self, index: usize, value: &str) -> Option<&'a MenuListEntry> {
		let search = &self.state.levels[index].search;
		self.entries(index).iter().flatten().find(|entry| entry.value == value && in_search(search, entry))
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
	let state: MenuState = take_state(ui, state_id).unwrap_or_default();
	if !*open && !state.was_open {
		return MenuListOutput::default();
	}

	let mut menu = Menu {
		props: &props,
		state,
		open: *open,
		output: MenuListOutput::default(),
		now: ctx.input(|input| input.time),
		id,
		spawner,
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
	rows_width(ui, entries.iter().flatten(), draw_icon, &style).round()
}
