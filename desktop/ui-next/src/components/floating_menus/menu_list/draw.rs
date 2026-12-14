use super::row::{paint_row, rows_width};
use super::style::{ACTIVE, DISABLED, FONT_PREVIEW, HOVERED, MONOSPACE, MenuListStyle, OPEN};
use super::{Menu, in_search};
use crate::components::editor::{self, TooltipExt};
use crate::components::layout::floating_menu::{FloatingMenu, MenuType};
use crate::components::layout::place;
use crate::components::layout::scrollbar::{Look, Scrollbar};
use crate::components::widgets::inputs::field_input::{self, FieldInputProps};
use crate::stores::tooltip::TooltipContent;
use crate::theme;
use egui::class::{Classes, HasClasses};
use egui::widget_style::WidgetState;
use egui::{Id, LayerId, Order, Rect, Sense, Ui, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;

const VIRTUAL_SCROLLING_ROWS: usize = 20;

enum Item<'e> {
	Separator,
	Row(&'e MenuListEntry),
}

fn shown_items<'e>(entries: &'e [Vec<MenuListEntry>], search: &str) -> Vec<Item<'e>> {
	let mut items = Vec::new();
	for section in entries {
		let mut shown = section.iter().filter(|entry| in_search(search, entry)).peekable();
		if !items.is_empty() && shown.peek().is_some() {
			items.push(Item::Separator);
		}
		items.extend(shown.map(Item::Row));
	}
	items
}

impl<'a> Menu<'a> {
	pub(super) fn draw(&mut self, ui: &Ui, index: usize, submenu: Option<Rect>) {
		if index >= self.state.levels.len() {
			return;
		}
		let level_id = self.id.with(("menu_list_level", index));
		let min_width = if index == 0 && matches!(self.props.direction, MenuDirection::Top | MenuDirection::Bottom) {
			self.props.min_width.max(self.spawner.width())
		} else {
			self.props.min_width
		};

		let menu = match submenu {
			Some(anchor) => FloatingMenu::new(level_id, anchor, MenuType::Dropdown, MenuDirection::TopRight),
			None => FloatingMenu::new(level_id, self.spawner, MenuType::Dropdown, self.props.direction.clone()),
		};
		let menu = if index == 0 { menu.hover_transfer(self.id) } else { menu.kept_open() }
			.padding(0.)
			.escape_closes(false)
			.window_edge_margin(0.);

		ui.ctx().move_to_top(LayerId::new(Order::Foreground, level_id));
		let mut open = true;
		menu.show(ui, &mut open, |ui| {
			let submenu = self.draw_level(ui, index, level_id, min_width);
			self.draw(ui, index + 1, submenu);
		});
		self.open &= open;

		self.level(index).content = editor::frame(ui.ctx(), |frame| frame.floating_menus.last().copied());
	}

	fn draw_level(&mut self, ui: &mut Ui, index: usize, level_id: Id, min_width: f32) -> Option<Rect> {
		let props = self.props;
		let entries = self.entries(index);
		let virtual_scrolling = index == 0 && props.virtual_scrolling;
		let style = theme::style::<MenuListStyle>(ui, &Classes::default().with_class_if(MONOSPACE, props.monospace), WidgetState::Inactive);
		let (padding, entry_height) = (style.padding, style.row.min_size.y);
		let search = self.state.levels[index].search.clone();
		let search_height = if search.is_empty() { 0. } else { self.spawner.height() + style.search_margin.sum().y };

		let items = shown_items(entries, &search);
		let rows: Vec<&MenuListEntry> = items
			.iter()
			.filter_map(|item| match item {
				Item::Row(entry) => Some(*entry),
				Item::Separator => None,
			})
			.collect();
		let separator_height = style.separator_margin.sum().y + style.separator.width;
		let item_height = |item: &Item| if matches!(item, Item::Row(_)) { entry_height } else { separator_height };

		let max_height = props.max_height.filter(|_| props.scrollable_y).unwrap_or(f32::INFINITY);
		let (height, scrolling_height, scroll_range) = if virtual_scrolling {
			let total = rows.len() as f32 * entry_height;
			let scroller = total.min((max_height - search_height).max(0.));
			(padding.sum().y + search_height + scroller, scroller, total - scroller)
		} else {
			let content: f32 = search_height + items.iter().map(item_height).sum::<f32>();
			let visible = content.min(max_height);
			(padding.sum().y + visible, padding.sum().y + visible, content - visible)
		};
		let scrollbar_width = if scroll_range > 0. { Look::SCROLLABLE.thickness(ui) } else { 0. };

		let window = |scroll: f32| {
			if !virtual_scrolling {
				return 0..rows.len();
			}
			let start = ((scroll.max(0.) / entry_height).floor() as usize).min(rows.len());
			start..(start + 1 + VIRTUAL_SCROLLING_ROWS).min(rows.len())
		};

		let shown_rows = rows[window(self.state.levels[index].scroll)].iter().copied();
		let mut width = (rows_width(ui, shown_rows, props.draw_icon, &style) + scrollbar_width).max(min_width);
		if !search.is_empty() {
			width = width.max(style.search_min_width + style.search_margin.sum().x);
		}
		if virtual_scrolling {
			let level = self.level(index);
			level.max_width = level.max_width.max(width);
			width = level.max_width;
		}

		let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());

		let level = self.level(index);
		level.scrolling_height = scrolling_height;
		level.scroll_range = scroll_range.max(0.);
		if std::mem::take(&mut level.reveal)
			&& let Some(highlighted) = level.highlighted.clone()
		{
			if virtual_scrolling {
				if let Some(row) = rows.iter().position(|entry| entry.value == highlighted) {
					let top = row as f32 * entry_height;
					level.scroll = level.scroll.min(top).max(top + entry_height - scrolling_height);
				}
			} else {
				let mut top = padding.topf() + search_height;
				for item in &items {
					if matches!(item, Item::Row(entry) if entry.value == highlighted) {
						level.scroll = level.scroll.min(top - padding.topf()).max(top + entry_height + padding.bottomf() - scrolling_height);
						break;
					}
					top += item_height(item);
				}
			}
		}
		level.scroll = level.scroll.clamp(0., level.scroll_range);
		let viewport = if virtual_scrolling {
			Rect::from_min_size(rect.min + vec2(0., padding.topf() + search_height), vec2(width, scrolling_height))
		} else {
			rect
		};
		let scrollbar_id = level_id.with("scrollbar");
		let scrollbar = |scroll: f32| Scrollbar::vertical(Look::SCROLLABLE, viewport, viewport.height() + scroll_range, scroll);
		if let Some(scrollbar) = scrollbar(level.scroll) {
			scrollbar.interact(ui, scrollbar_id, &mut level.scroll);
		}
		let scroll = level.scroll;

		let outer_clip = ui.clip_rect();

		if !search.is_empty() {
			let search_top = rect.min.y + padding.topf() + style.search_margin.topf() - if virtual_scrolling { 0. } else { scroll };
			let search_width = width - style.search_margin.sum().x - if virtual_scrolling { 0. } else { scrollbar_width };
			let search_rect = Rect::from_min_size(pos2(rect.min.x + style.search_margin.leftf(), search_top), vec2(search_width, self.spawner.height()));
			ui.set_clip_rect(rect.intersect(outer_clip));
			self.draw_search(ui, index, level_id, search_rect, &search);
		}

		ui.set_clip_rect(viewport.intersect(outer_clip));
		let open_child = self.state.levels[index].open_child_value.clone();
		let (highlighted, hovered, pointer_led) = {
			let level = &self.state.levels[index];
			(level.highlighted.clone(), level.hovered.clone(), level.pointer_led)
		};
		let left = rect.min.x + style.row_margin.leftf();
		let row_width_available = width - style.row_margin.sum().x - scrollbar_width;
		let mut hit_rows = Vec::new();
		let mut clicked = None;
		let mut submenu = None;
		let mut draw_row = |ui: &mut Ui, row: usize, entry: &'a MenuListEntry, top: f32| {
			let row_rect = Rect::from_min_size(pos2(left, top), vec2(row_width_available, entry_height));
			let is_open = open_child.as_ref() == Some(&entry.value);
			let target_rect = if is_open {
				Rect::from_min_max(row_rect.min, row_rect.max + vec2(style.row_margin.rightf(), 0.))
			} else {
				row_rect
			};
			if is_open {
				submenu = Some(target_rect);
			}
			if !row_rect.intersects(viewport) {
				return;
			}

			hit_rows.push((row, target_rect.intersect(viewport)));

			let response = ui.interact(row_rect, level_id.with(("row", row)), if entry.disabled { Sense::hover() } else { Sense::click() });
			let response = response.on_hover_tooltip(|| TooltipContent {
				code: entry.tooltip_code.clone(),
				..TooltipContent::new(&entry.tooltip_label, &entry.tooltip_description, &entry.tooltip_shortcut)
			});
			if response.clicked() {
				clicked = Some(entry);
			}

			let row_hovered = pointer_led && hovered.as_ref() == Some(&entry.value);
			let active = highlighted.as_ref() == Some(&entry.value) && !is_open;
			let classes = Classes::default()
				.with_class_if(HOVERED, row_hovered)
				.with_class_if(OPEN, is_open)
				.with_class_if(ACTIVE, active)
				.with_class_if(DISABLED, entry.disabled)
				.with_class_if(MONOSPACE, props.monospace)
				.with_class_if(FONT_PREVIEW, entry.font.is_some());
			let row_style = theme::style::<MenuListStyle>(ui, &classes, WidgetState::Inactive);
			paint_row(ui, row_rect, entry, props.draw_icon, &row_style);
		};

		if virtual_scrolling {
			for row in window(scroll) {
				draw_row(ui, row, rows[row], viewport.min.y - scroll + row as f32 * entry_height);
			}
		} else {
			let mut top = rect.min.y + padding.topf() + search_height - scroll;
			let mut row = 0;
			for item in &items {
				match item {
					Item::Separator => {
						if top < viewport.max.y && top + separator_height > viewport.min.y {
							let margin = style.separator_margin;
							let line = Rect::from_min_size(
								pos2(rect.min.x + margin.leftf(), top + margin.topf()),
								vec2(width - margin.sum().x - scrollbar_width, style.separator.width),
							);
							ui.painter().rect_filled(line, 0, style.separator.color);
						}
					}
					Item::Row(entry) => {
						draw_row(ui, row, entry, top);
						row += 1;
					}
				}
				top += item_height(item);
			}
		}
		ui.set_clip_rect(outer_clip);

		if let Some(scrollbar) = scrollbar(scroll) {
			scrollbar.paint(ui, scrollbar_id);
		}

		self.level(index).rows = hit_rows;
		if let Some(entry) = clicked {
			self.on_entry_click(index, entry);
		}

		submenu
	}

	fn draw_search(&mut self, ui: &mut Ui, index: usize, level_id: Id, rect: Rect, search: &str) {
		let level = self.level(index);
		let focus = level.focus_search;
		let unfocus = std::mem::take(&mut level.blur_search);

		let output = place(ui, rect, |ui| {
			field_input::FieldInput::new(
				level_id.with("search"),
				FieldInputProps {
					value: search,
					focus,
					unfocus,
					set_text: focus.then_some(search),
					..Default::default()
				},
			)
			.show(ui)
		});

		let level = self.level(index);
		if focus && !output.editing {
			ui.ctx().request_repaint();
		} else {
			level.focus_search = false;
		}
		level.search_focused = output.editing;
		if output.editing && output.text != level.search {
			level.search = output.text;
			ui.ctx().request_repaint();
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn labels<'e>(items: &[Item<'e>]) -> Vec<&'e str> {
		items
			.iter()
			.map(|item| match item {
				Item::Separator => "-",
				Item::Row(entry) => entry.label.as_str(),
			})
			.collect()
	}

	#[test]
	fn a_separator_goes_only_between_sections_that_both_show_rows() {
		let sections: Vec<Vec<MenuListEntry>> = [&["Apple"][..], &["Banana"], &["Avocado", "Cherry"]]
			.iter()
			.map(|section| section.iter().map(|label| MenuListEntry::new(*label).label(*label)).collect())
			.collect();
		assert_eq!(labels(&shown_items(&sections, "")), ["Apple", "-", "Banana", "-", "Avocado", "Cherry"]);
		assert_eq!(labels(&shown_items(&sections, "an")), ["Banana"]);
		assert_eq!(labels(&shown_items(&sections, "e")), ["Apple", "-", "Cherry"]);
		assert_eq!(labels(&shown_items(&sections, "ch")), ["Cherry"]);
	}
}
