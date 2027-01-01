use super::{Menu, RESULT_VALUE_SEPARATOR, has_children, parents_value_path, resolve_path};
use crate::components::layout::scroll_latch;
use crate::stores::dropdown_menus;
use egui::{Context, Event, Pos2, Rect, Vec2, pos2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;
use std::collections::HashMap;

const SUBMENU_AIM_DELAY: f64 = 0.3;
const SUBMENU_AIM_TOLERANCE: f32 = 20.;
const POINTER_TRAIL_LENGTH: usize = 4;

#[derive(Clone, Copy, Default)]
struct PointerTarget {
	level: Option<usize>,
	row: Option<usize>,
}

fn heading_into(bounds: Rect, from: Pos2, to: Pos2) -> bool {
	let edge = if to.x < bounds.left() {
		bounds.left()
	} else if to.x > bounds.right() {
		bounds.right()
	} else {
		return false;
	};
	if (edge - to.x).abs() >= (edge - from.x).abs() {
		return false;
	}

	let top = pos2(edge, bounds.top() - SUBMENU_AIM_TOLERANCE);
	let bottom = pos2(edge, bounds.bottom() + SUBMENU_AIM_TOLERANCE);
	let side = |a: Pos2, b: Pos2| (b.x - a.x) * (to.y - a.y) - (b.y - a.y) * (to.x - a.x);
	let sides = [side(from, top), side(top, bottom), side(bottom, from)];
	sides.iter().all(|value| *value >= 0.) || sides.iter().all(|value| *value <= 0.)
}

impl<'a> Menu<'a> {
	fn target_at(&self, position: Pos2) -> PointerTarget {
		for (index, level) in self.state.levels.iter().enumerate().rev() {
			if level.content.is_some_and(|content| content.contains(position)) {
				let row = level.rows.iter().find(|(_, rect)| rect.contains(position)).map(|(row, _)| *row);
				return PointerTarget { level: Some(index), row };
			}
		}
		PointerTarget::default()
	}

	pub(super) fn pointer_input(&mut self, ctx: &Context) {
		let moves: Vec<Pos2> = ctx.input(|input| {
			input
				.events
				.iter()
				.filter_map(|event| match event {
					Event::PointerMoved(position) => Some(*position),
					_ => None,
				})
				.collect()
		});
		for position in moves {
			let moved = self.state.pointer_trail.last() != Some(&position);
			self.state.pointer_trail.push(position);
			let excess = self.state.pointer_trail.len().saturating_sub(POINTER_TRAIL_LENGTH);
			self.state.pointer_trail.drain(..excess);
			if !moved {
				continue;
			}

			if self.props.arrow_keys_open_neighbor_menus {
				dropdown_menus::with(ctx, |store| store.menu_bar_keyboard_leads = false);
			}
			let from = self.state.pointer_trail[0];
			self.hover_at_pointer(self.target_at(position), from, position);
		}

		if std::mem::take(&mut self.state.wheel_hover_pending)
			&& let Some(position) = self.state.pointer_trail.last().copied()
		{
			self.hover_at_pointer(self.target_at(position), position, position);
		}

		let pointer = ctx.input(|input| input.pointer.latest_pos());
		let hovered = pointer.and_then(|pointer| self.target_at(pointer).level);
		let scrolled = (0..self.state.levels.len()).find_map(|index| {
			// Opening another submenu in the same place shouldn't let it take over the scroll
			let area = self.id.with(("menu-list-scroll", parents_value_path(&self.state.levels, index)));
			let delta = scroll_latch::scroll_delta(ctx, area, hovered == Some(index)).y;
			(delta != 0.).then_some((index, delta))
		});
		if let Some((index, delta)) = scrolled {
			self.state.pointer_trail = pointer.into_iter().collect();
			ctx.input_mut(|input| input.smooth_scroll_delta = Vec2::ZERO);

			let level = self.level(index);
			let scroll = (level.scroll - delta).clamp(0., level.scroll_range);
			if scroll != level.scroll {
				level.scroll = scroll;
				self.state.wheel_hover_pending = true;
				ctx.request_repaint();
			}
		}
	}

	fn hover_at_pointer(&mut self, target: PointerTarget, from: Pos2, to: Pos2) {
		if self.pointer_over(0, target, from, to) && !self.props.holds_value {
			self.clear_highlights();
		}
	}

	fn pointer_over(&mut self, index: usize, target: PointerTarget, from: Pos2, to: Pos2) -> bool {
		let in_this_menu = target.level == Some(index);
		let entry = target.row.filter(|_| in_this_menu).and_then(|row| self.shown(index).get(row).copied());
		let pickable = entry.filter(|entry| !entry.disabled);

		self.level(index).aim = None;

		if !in_this_menu {
			let follows = index == 0 && self.props.highlight_follows_active_entry;
			let active = self.props.active_entry.map(|entry| entry.value.clone());
			let level = self.level(index);
			level.hovered = None;

			if follows && level.highlighted.is_none() {
				level.highlighted = active;
			}
		} else if let Some(pickable) = pickable {
			let open_child = self.state.levels[index].open_child_value.as_ref();
			if open_child.is_some_and(|value| value != &pickable.value) && self.heading_into_submenu(index, from, to) {
				let now = self.now;
				let level = self.level(index);
				level.pointer_led = true;
				level.aim = Some((pickable.value.clone(), now + SUBMENU_AIM_DELAY));
			} else {
				self.hover_entry(index, pickable);
			}
		} else if self.state.levels[index].hovered.is_some() {
			self.level(index).pointer_led = true;
		}

		let moved_here = in_this_menu && self.state.levels[index].hovered.is_some();
		let moved_in_submenu = index + 1 < self.state.levels.len() && self.pointer_over(index + 1, target, from, to);
		moved_here || moved_in_submenu
	}

	fn hover_entry(&mut self, index: usize, entry: &MenuListEntry) {
		let level = self.level(index);
		level.hovered = Some(entry.value.clone());
		level.pointer_led = true;

		self.set_open_child(index, has_children(entry).then(|| entry.value.clone()));
	}

	fn heading_into_submenu(&self, index: usize, from: Pos2, to: Pos2) -> bool {
		self.state.levels.get(index + 1).and_then(|child| child.content).is_some_and(|bounds| heading_into(bounds, from, to))
	}

	pub(super) fn take_over_after_aim(&mut self, ctx: &Context) {
		let mut index = 0;
		while index < self.state.levels.len() {
			if let Some((value, at)) = self.state.levels[index].aim.clone() {
				if self.now >= at {
					self.level(index).aim = None;
					if let Some(entry) = self.find(index, &value) {
						self.hover_entry(index, entry);
					}
				} else {
					ctx.request_repaint_after_secs((at - self.now) as f32);
				}
			}
			index += 1;
		}
	}

	fn clear_highlights(&mut self) {
		for level in &mut self.state.levels {
			level.highlighted = None;
		}
	}

	pub(super) fn on_entry_click(&mut self, index: usize, entry: &'a MenuListEntry) {
		if has_children(entry) {
			self.set_open_child(index, Some(entry.value.clone()));
			return;
		}

		self.pick(index, entry);
	}

	pub(super) fn pick(&mut self, index: usize, shown_entry: &'a MenuListEntry) {
		let result_path: Option<Vec<String>> = self.results(index).map(|_| shown_entry.value.split(RESULT_VALUE_SEPARATOR).map(str::to_string).collect());
		let entry = result_path
			.as_ref()
			.and_then(|value_path| resolve_path(self.entries(index), value_path, &mut HashMap::new()))
			.and_then(|chain| chain.last().copied())
			.unwrap_or(shown_entry);

		if index == 0 {
			if self.props.holds_value {
				self.level(0).highlighted = Some(entry.value.clone());
				self.state.value_when_opened = Some(entry.value.clone());
			}
			self.output.active_entry = Some(entry.clone());
		}

		let mut path = parents_value_path(&self.state.levels, index);
		path.extend(result_path.unwrap_or_else(|| vec![entry.value.clone()]));
		self.output.selected_entry_value_path = Some(path);

		self.open = false;
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_pointer_heads_into_a_submenu_within_the_triangle_to_its_facing_side() {
		let right = Rect::from_min_max(pos2(100., 0.), pos2(200., 100.));
		assert!(heading_into(right, pos2(50., 50.), pos2(60., 50.)));
		assert!(!heading_into(right, pos2(60., 50.), pos2(50., 50.)));
		assert!(!heading_into(right, pos2(50., 50.), pos2(52., 0.)));
		assert!(!heading_into(right, pos2(50., 50.), pos2(150., 50.)));
		assert!(heading_into(right, pos2(90., 50.), pos2(95., 20.)));

		let left = Rect::from_min_max(pos2(0., 0.), pos2(100., 100.));
		assert!(heading_into(left, pos2(160., 50.), pos2(150., 50.)));
	}
}
