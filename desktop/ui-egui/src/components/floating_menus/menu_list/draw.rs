use super::Menu;
use super::row::{Found, paint_row, rows_width};
use super::style::{ACTIVE, DISABLED, FONT_PREVIEW, HOVERED, MONOSPACE, MenuListStyle, OPEN};
use crate::components::editor::{self, TooltipExt};
use crate::components::layout::floating_menu::{FloatingMenu, MenuType};
use crate::components::layout::place;
use crate::components::layout::scrollbar::{Look, Scrollbar};
use crate::components::widgets::inputs::field_input::{self, FieldInputProps};
use crate::managers::font_previews;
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

fn shown_items(sections: &[Vec<MenuListEntry>]) -> Vec<Item<'_>> {
	let mut items = Vec::new();
	for section in sections {
		if !items.is_empty() && !section.is_empty() {
			items.push(Item::Separator);
		}
		items.extend(section.iter().map(Item::Row));
	}
	items
}

impl<'a> Menu<'a> {
	pub(super) fn draw(&mut self, ui: &Ui, index: usize, submenu: Option<(Rect, MenuDirection)>) {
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
			Some((anchor, direction)) => FloatingMenu::new(level_id, anchor, MenuType::Dropdown, direction).submenu(),
			None => {
				let menu_type = if self.props.popover { MenuType::Popover } else { MenuType::Dropdown };
				FloatingMenu::new(level_id, self.spawner, menu_type, self.props.direction.clone()).slides_to_fit(self.props.slides_to_fit)
			}
		};
		let menu = if index == 0 && !self.props.kept_open { menu.hover_transfer(self.id) } else { menu.kept_open() }
			.padding(0.)
			.escape_closes(false)
			.window_edge_margin(self.props.window_edge_margin);

		ui.ctx().move_to_top(LayerId::new(Order::Foreground, level_id));
		let mut open = true;
		menu.show_placed(ui, &mut open, |ui, placement| {
			let submenu = self.draw_level(ui, index, level_id, min_width, placement.room);
			let direction = if placement.opens_left { MenuDirection::TopLeft } else { MenuDirection::TopRight };
			self.draw(ui, index + 1, submenu.map(|anchor| (anchor, direction)));
		});
		self.open &= open;

		self.level(index).content = editor::frame(ui.ctx(), |frame| frame.floating_menus.last().copied());
	}

	fn draw_level(&mut self, ui: &mut Ui, index: usize, level_id: Id, min_width: f32, room: f32) -> Option<Rect> {
		let props = self.props;
		let virtual_scrolling = index == 0 && props.virtual_scrolling;
		let style = theme::style::<MenuListStyle>(ui, &Classes::default().with_class_if(MONOSPACE, props.monospace), WidgetState::Inactive);
		let (padding, entry_height) = (style.padding, style.row.min_size.y);
		let search = self.state.levels[index].search.clone();
		let search_box = self.shows_search_box(index);
		let search_field_height = if self.spawner.height() > 0. { self.spawner.height() } else { style.search_height };
		let search_height = if search_box { search_field_height + style.search_margin.sum().y } else { 0. };
		let breadcrumbs = self.results(index).map(|results| results.breadcrumbs.as_slice());
		let breadcrumb = |row: usize| breadcrumbs.and_then(|breadcrumbs| breadcrumbs.get(row)).filter(|breadcrumb| !breadcrumb.is_empty()).map(String::as_str);
		let label_matches = self.results(index).map(|results| results.label_matches.as_slice());
		let keywords = self.results(index).map(|results| results.keywords.as_slice());
		let keyword_matches = self.results(index).map(|results| results.keyword_matches.as_slice());
		let found = |row: usize| Found {
			breadcrumb: breadcrumb(row),
			label_matches: label_matches.and_then(|matches| matches.get(row)).map_or(&[], Vec::as_slice),
			keyword: keywords.and_then(|keywords| keywords.get(row)?.as_deref()),
			keyword_matches: keyword_matches.and_then(|matches| matches.get(row)).map_or(&[], Vec::as_slice),
		};

		let items = shown_items(self.shown_sections(index));
		let rows: Vec<&MenuListEntry> = items
			.iter()
			.filter_map(|item| match item {
				Item::Row(entry) => Some(*entry),
				Item::Separator => None,
			})
			.collect();
		let separator_height = style.separator_margin.sum().y + style.separator.width;
		let item_height = |item: &Item| if matches!(item, Item::Row(_)) { entry_height } else { separator_height };

		let room = if virtual_scrolling { f32::INFINITY } else { room };
		let max_height = if props.scrollable_y {
			props.max_height.map_or(room, |height| height.min(room))
		} else {
			f32::INFINITY
		};
		let total = if virtual_scrolling {
			rows.len() as f32 * entry_height
		} else {
			items.iter().map(item_height).sum()
		};
		let scrolling_height = total.min((max_height - search_height).max(0.));
		let scroll_range = total - scrolling_height;
		let height = padding.sum().y + search_height + scrolling_height;
		let scrollbar_width = if scroll_range > 0. { Look::SCROLLABLE.thickness(ui) } else { 0. };

		let window = |scroll: f32| {
			if !virtual_scrolling {
				return 0..rows.len();
			}
			let start = ((scroll.max(0.) / entry_height).floor() as usize).min(rows.len());
			start..(start + 1 + VIRTUAL_SCROLLING_ROWS).min(rows.len())
		};

		let shown_rows = window(self.state.levels[index].scroll).map(|row| (rows[row], found(row)));
		let mut width = (rows_width(ui, shown_rows, props.draw_icon, &style) + scrollbar_width).max(min_width);
		if search_box {
			width = width.max(style.search_min_width + style.search_margin.sum().x);
		}
		if virtual_scrolling || (index == 0 && props.width_only_grows) {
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
			let top = if virtual_scrolling {
				rows.iter().position(|entry| entry.value == highlighted).map(|row| row as f32 * entry_height)
			} else {
				let item = items.iter().position(|item| matches!(item, Item::Row(entry) if entry.value == highlighted));
				item.map(|item| items[..item].iter().map(item_height).sum())
			};
			if let Some(top) = top {
				level.scroll = level.scroll.min(top).max(top + entry_height - scrolling_height);
			}
		}
		level.scroll = level.scroll.clamp(0., level.scroll_range);
		let viewport = Rect::from_min_size(rect.min + vec2(0., padding.topf() + search_height), vec2(width, scrolling_height));
		let scrollbar_id = level_id.with("scrollbar");
		let scrollbar = |scroll: f32| Scrollbar::vertical(Look::SCROLLABLE, viewport, viewport.height() + scroll_range, scroll);
		if let Some(scrollbar) = scrollbar(level.scroll) {
			scrollbar.interact(ui, scrollbar_id, &mut level.scroll);
		}
		let scroll = level.scroll;

		let outer_clip = ui.clip_rect();

		if search_box {
			let search_top = rect.min.y + padding.topf() + style.search_margin.topf();
			let search_width = width - style.search_margin.sum().x;
			let search_rect = Rect::from_min_size(pos2(rect.min.x + style.search_margin.leftf(), search_top), vec2(search_width, search_field_height));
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
		let mut wide_preview = 0_f32;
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
			let preview = entry.font.as_deref().and_then(|stylesheet| font_previews::family(ui.ctx(), stylesheet));
			let classes = Classes::default()
				.with_class_if(HOVERED, row_hovered)
				.with_class_if(OPEN, is_open)
				.with_class_if(ACTIVE, active)
				.with_class_if(DISABLED, entry.disabled)
				.with_class_if(MONOSPACE, props.monospace)
				.with_class_if(FONT_PREVIEW, entry.font.is_some() && preview.is_none());
			let mut row_style = theme::style::<MenuListStyle>(ui, &classes, WidgetState::Inactive);
			if let Some(preview) = preview {
				row_style.row.text_style.font_id.family = preview.clone();
				row_style.search_match.font_id.family = preview;
				row_style.synthesize_bold = true;

				// The menu widens for a typeface that's wider than the one it was measured with
				let preview_width = rows_width(ui, [(entry, found(row))], props.draw_icon, &row_style) + scrollbar_width;
				wide_preview = wide_preview.max(preview_width);
			}
			paint_row(ui, row_rect, entry, found(row), props.draw_icon, &row_style);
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

		if virtual_scrolling && wide_preview > width {
			self.level(index).max_width = wide_preview;
			ui.ctx().request_repaint();
		}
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
		let pointer_down = ui.input(|input| input.pointer.any_down());
		let level = self.level(index);
		let focus = level.focus_search && !pointer_down;
		let unfocus = std::mem::take(&mut level.blur_search);

		let output = place(ui, rect, |ui| {
			field_input::FieldInput::new(
				level_id.with("search"),
				FieldInputProps {
					value: search,
					placeholder: Some("Search…"),
					focus,
					unfocus,
					set_text: focus.then_some(search),
					..Default::default()
				},
			)
			.show(ui)
		});

		let level = self.level(index);
		if output.editing {
			level.focus_search = false;
		} else if focus {
			ui.ctx().request_repaint();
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
	use crate::components::floating_menus::menu_list::{self, MenuListProps};
	use egui::{Event, Pos2, Role, Vec2};
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;
	use graphite_editor::messages::layout::utility_types::layout_widget::WidgetId;
	use std::cell::Cell;

	fn labels<'e>(items: &[Item<'e>]) -> Vec<&'e str> {
		items
			.iter()
			.map(|item| match item {
				Item::Separator => "-",
				Item::Row(entry) => entry.label.as_str(),
			})
			.collect()
	}

	fn numbered(count: usize) -> Vec<MenuListEntry> {
		(1..=count).map(|number| MenuListEntry::new(number.to_string()).label(format!("Entry {number}"))).collect()
	}

	fn shown<'a>(window: Vec2, spawner: Pos2, props: impl Fn() -> MenuListProps<'a> + 'a) -> Harness<'a, bool> {
		shown_from(window, Rect::from_min_size(spawner, Vec2::ZERO), props)
	}

	fn shown_from<'a>(window: Vec2, spawner: Rect, props: impl Fn() -> MenuListProps<'a> + 'a) -> Harness<'a, bool> {
		let mut harness = Harness::builder()
			.with_size(window)
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				move |ui, open: &mut bool| {
					menu_list::show(ui, Id::unique("menu"), spawner, props(), open);
				},
				true,
			);
		harness.run();
		harness
	}

	fn menus(harness: &Harness<bool>) -> Vec<Rect> {
		editor::frame(&harness.ctx, |frame| frame.floating_menus.clone())
	}

	fn tails(harness: &Harness<bool>) -> Vec<Rect> {
		editor::frame(&harness.ctx, |frame| frame.floating_menu_tails.clone())
	}

	#[test]
	fn a_separator_goes_only_between_sections_that_both_show_rows() {
		let sections: Vec<Vec<MenuListEntry>> = [&["Apple"][..], &[], &["Banana"], &["Avocado", "Cherry"]]
			.iter()
			.map(|section| section.iter().map(|label| MenuListEntry::new(*label).label(*label)).collect())
			.collect();
		assert_eq!(labels(&shown_items(&sections)), ["Apple", "-", "Banana", "-", "Avocado", "Cherry"]);
	}

	#[test]
	fn a_menu_with_a_max_height_and_room_takes_the_smaller() {
		let entries = vec![numbered(40)];
		let height = |max_height: f32| {
			let harness = shown(vec2(600., 300.), pos2(100., 50.), || MenuListProps {
				entries: &entries,
				max_height: Some(max_height),
				scrollable_y: true,
				..Default::default()
			});
			menus(&harness)[0].height()
		};
		assert_eq!(height(100.), 110., "the max height, below the room, caps the entries");
		assert_eq!(height(1000.), 260., "the room of 250 down to the window, below the max height, caps the entries");
	}

	#[test]
	fn a_virtual_scrolling_menu_ignores_the_room() {
		let entries = vec![numbered(40)];
		let harness = shown(vec2(600., 300.), pos2(100., 50.), || MenuListProps {
			entries: &entries,
			max_height: Some(400.),
			scrollable_y: true,
			virtual_scrolling: true,
			..Default::default()
		});
		assert_eq!(menus(&harness)[0].height(), 410., "its max height caps the entries, past the room of 250");
	}

	#[test]
	fn a_menu_whose_width_only_grows_keeps_its_width_over_narrower_entries() {
		let wide = vec![vec![MenuListEntry::new("wide").label("An entry with a rather long label")]];
		let narrow = vec![numbered(1)];
		let narrowed = Cell::new(false);
		let mut harness = shown(vec2(600., 300.), pos2(100., 50.), || MenuListProps {
			entries: if narrowed.get() { &narrow } else { &wide },
			width_only_grows: true,
			..Default::default()
		});
		let before = menus(&harness)[0].width();
		narrowed.set(true);
		harness.run();
		assert_eq!(menus(&harness)[0].width(), before);
	}

	#[test]
	fn a_nested_submenu_opens_left_because_its_parent_did() {
		let child = MenuListEntry::new("child").label("Child").children(vec![numbered(3)]);
		let entries = vec![vec![MenuListEntry::new("parent").label("Parent").children(vec![vec![child]])]];
		let mut harness = shown(vec2(800., 300.), pos2(500., 50.), || MenuListProps {
			entries: &entries,
			min_width: 200.,
			..Default::default()
		});
		harness.hover_at(menus(&harness)[0].left_top() + vec2(20., 15.));
		harness.run();
		harness.hover_at(menus(&harness)[0].left_top() + vec2(20., 15.));
		harness.run();
		let [nested, parent, _] = menus(&harness)[..] else { panic!("three menus are open") };
		assert!(nested.center().x < parent.center().x, "it opens left of {parent:?}, where it fits, at {nested:?}");
	}

	#[test]
	fn submenus_keep_the_menu_window_edge_margin() {
		let entries = vec![vec![MenuListEntry::new("parent").label("Parent").children(vec![numbered(4)])]];
		let mut harness = shown(vec2(400., 200.), pos2(100., 150.), || MenuListProps {
			entries: &entries,
			window_edge_margin: 32.,
			..Default::default()
		});
		harness.hover_at(menus(&harness)[0].left_top() + vec2(20., 15.));
		harness.run();
		assert_eq!(menus(&harness)[0].bottom(), 168., "the submenu slides up to end at the 32 px margin, not at the window's edge");
	}

	#[test]
	fn a_menu_kept_open_stays_open_when_the_pointer_strays() {
		let entries = vec![numbered(3)];
		let mut harness = shown(vec2(600., 400.), pos2(100., 50.), || MenuListProps {
			entries: &entries,
			kept_open: true,
			..Default::default()
		});
		let menu = menus(&harness)[0];
		harness.hover_at(menu.right_top() + vec2(20., 0.));
		harness.run();
		harness.hover_at(menu.right_top() + vec2(150., 0.));
		harness.run();
		assert!(*harness.state());
	}

	#[test]
	fn the_search_field_has_its_spawner_height_or_the_default_under_a_point() {
		let entries = vec![numbered(3)];
		let search_field_height = |spawner_height: f32| {
			let mut harness = shown_from(vec2(600., 400.), Rect::from_min_size(pos2(100., 50.), vec2(0., spawner_height)), || MenuListProps {
				entries: &entries,
				widget_id: Some(WidgetId(0)),
				..Default::default()
			});
			harness.event(Event::Text("e".into()));
			harness.run();
			harness.get_by_role(Role::TextInput).rect().height()
		};
		assert_eq!(search_field_height(28.), 28., "a menu bar menu's");
		assert_eq!(search_field_height(0.), 24., "a context menu's, opened at a point");
	}

	#[test]
	fn a_menu_with_no_widget_opens_no_search_box() {
		let entries = vec![numbered(3)];
		let mut harness = shown(vec2(600., 300.), pos2(100., 50.), || MenuListProps {
			entries: &entries,
			..Default::default()
		});
		harness.event(Event::Text("e".into()));
		harness.run();
		assert_eq!(menus(&harness).len(), 1, "the menu is open");
		assert!(harness.query_by_role(Role::TextInput).is_none());
	}

	#[test]
	fn a_popover_menu_list_opens_centered_with_a_tail_toward_its_spawner() {
		let entries = vec![numbered(3)];
		let point = pos2(400., 300.);
		let harness = shown(vec2(800., 600.), point, || MenuListProps {
			entries: &entries,
			popover: true,
			..Default::default()
		});
		let menu = menus(&harness)[0];
		assert!((menu.center().x - point.x).abs() <= 1., "centered on the point, not {menu:?}");
		assert_eq!(menu.top(), point.y + 10., "below its tail, not {menu:?}");
		assert_eq!(tails(&harness).first().map(Rect::center_top), Some(point + vec2(0., 2.)), "its tail points at the point");
	}

	#[test]
	fn a_popover_menu_lists_submenus_open_as_dropdowns() {
		let entries = vec![vec![MenuListEntry::new("parent").label("Parent").children(vec![numbered(3)])]];
		let mut harness = shown(vec2(800., 600.), pos2(400., 100.), || MenuListProps {
			entries: &entries,
			popover: true,
			..Default::default()
		});
		harness.hover_at(menus(&harness)[0].left_top() + vec2(20., 15.));
		harness.run();
		assert_eq!(menus(&harness).len(), 2, "the submenu is open");
		assert_eq!(tails(&harness).len(), 1, "only the popover has a tail");
	}
}
