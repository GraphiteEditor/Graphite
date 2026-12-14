use super::bars::Droppable;
use super::drag::{DragKind, accepts};
use super::input::DragToggleGroup;
use super::layout::{ChainRowLayout, ListFrame, RowLayout};
use crate::managers::drag_toggle::Member;
use egui::{Pos2, Rect};
use graph_craft::document::NodeId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LayerPart {
	Row,
	Visibility,
	ExpandArrow,
	Clipped,
	Name,
	Lock,
	ChainItem(usize),
	ChainButton,
	LayerIcon,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChainRowPart {
	Row,
	Visibility,
	Name,
	Icon,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Target {
	#[default]
	Outside,
	ListArea,
	Scrollbar,
	List,
	Layer {
		row: usize,
		part: LayerPart,
	},
	ChainRow {
		row: usize,
		node_index: usize,
		part: ChainRowPart,
	},
}

impl Target {
	pub(super) fn row(self) -> Option<usize> {
		match self {
			Self::Layer { row, .. } | Self::ChainRow { row, .. } => Some(row),
			_ => None,
		}
	}
}

pub(super) fn common_ancestor(a: Target, b: Target) -> Target {
	match (a, b) {
		_ if a == b => a,
		(Target::Outside | Target::ListArea | Target::Scrollbar, _) | (_, Target::Outside | Target::ListArea | Target::Scrollbar) => Target::Outside,
		(Target::Layer { row: a_row, part: a_part }, Target::Layer { row: b_row, part: b_part }) if a_row == b_row => match (a_part, b_part) {
			(LayerPart::ChainButton, LayerPart::LayerIcon) | (LayerPart::LayerIcon, LayerPart::ChainButton) => Target::Layer {
				row: a_row,
				part: LayerPart::ChainButton,
			},
			_ => Target::Layer { row: a_row, part: LayerPart::Row },
		},
		(Target::ChainRow { row: a_row, node_index: a_index, .. }, Target::ChainRow { row: b_row, node_index: b_index, .. }) if a_row == b_row && a_index == b_index => Target::ChainRow {
			row: a_row,
			node_index: a_index,
			part: ChainRowPart::Row,
		},
		_ => Target::List,
	}
}

pub(super) fn contains(rect: Rect, position: Pos2) -> bool {
	position.x >= rect.min.x && position.x < rect.max.x && position.y >= rect.min.y && position.y < rect.max.y
}

impl ListFrame<'_> {
	pub(super) fn row(&self, index: usize) -> Option<&RowLayout<'_>> {
		self.rows.binary_search_by_key(&index, |row| row.index).ok().map(|position| &self.rows[position])
	}

	pub(super) fn target_at(&self, position: Pos2) -> Target {
		if !contains(self.list_area, position) || self.ctx.layer_id_at(position) != Some(self.layer_id) {
			return Target::Outside;
		}
		if self.scrollbar.is_some() && position.x >= self.client.max.x {
			return Target::Scrollbar;
		}
		for row in &self.rows {
			if contains(row.rect, position) {
				return Target::Layer {
					row: row.index,
					part: row.part_at(position),
				};
			}
			for chain_row in &row.chain_rows {
				if contains(chain_row.rect, position) {
					return Target::ChainRow {
						row: row.index,
						node_index: chain_row.node_index,
						part: chain_row.part_at(position),
					};
				}
			}
		}
		if position.y >= self.list_top { Target::List } else { Target::ListArea }
	}

	pub(super) fn drag_toggle_member(&self, target: Target) -> Option<(Member<DragToggleGroup>, NodeId)> {
		let (group, state, node_id) = match target {
			Target::Layer { row, part: LayerPart::Visibility } => {
				let entry = self.row(row)?.entry;
				(DragToggleGroup::LayerVisibility, entry.visible, entry.id)
			}
			Target::Layer { row, part: LayerPart::Lock } => {
				let entry = self.row(row)?.entry;
				(DragToggleGroup::LayerLock, entry.unlocked, entry.id)
			}
			Target::ChainRow {
				row,
				node_index,
				part: ChainRowPart::Visibility,
			} => {
				let node = self.row(row)?.entry.chain_nodes.get(node_index)?;
				(DragToggleGroup::LayerVisibility, node.visible, node.id)
			}
			_ => return None,
		};
		Some((Member { group, state }, node_id))
	}

	pub(super) fn droppable_at(&self, position: Pos2, kind: DragKind) -> Option<Droppable> {
		if !self.over_bottom_bar(position) {
			return None;
		}
		self.bottom_bar
			.droppable
			.iter()
			.find(|droppable| accepts(droppable.kinds, kind) && contains(droppable.rect, position))
			.copied()
	}

	pub(super) fn drop_target_bounds(&self, kind: DragKind) -> Option<Rect> {
		self.bottom_bar
			.droppable
			.iter()
			.filter(|droppable| accepts(droppable.kinds, kind))
			.map(|droppable| droppable.rect)
			.reduce(|bounds, rect| bounds.union(rect))
	}

	pub(super) fn over_bottom_bar(&self, position: Pos2) -> bool {
		contains(self.bottom_bar.rect, position)
	}
}

impl RowLayout<'_> {
	fn part_at(&self, position: Pos2) -> LayerPart {
		if contains(self.visibility, position) {
			return LayerPart::Visibility;
		}
		if self.expand_arrow.is_some_and(|rect| contains(rect, position)) {
			return LayerPart::ExpandArrow;
		}
		if self.clipped.is_some_and(|rect| contains(rect, position)) {
			return LayerPart::Clipped;
		}
		if self.lock.is_some_and(|rect| contains(rect, position)) {
			return LayerPart::Lock;
		}
		if self.chain_fits && contains(self.chain, position) {
			if let Some(item) = self.chain_items.iter().position(|item| contains(item.rect, position)) {
				return LayerPart::ChainItem(item);
			}
			if contains(self.layer_icon, position) {
				return LayerPart::LayerIcon;
			}
			if contains(self.chain_button, position) {
				return LayerPart::ChainButton;
			}
		}
		if contains(self.name, position) {
			return LayerPart::Name;
		}
		LayerPart::Row
	}
}

impl ChainRowLayout<'_> {
	fn part_at(&self, position: Pos2) -> ChainRowPart {
		if contains(self.visibility, position) {
			ChainRowPart::Visibility
		} else if contains(self.name, position) {
			ChainRowPart::Name
		} else if contains(self.icon, position) {
			ChainRowPart::Icon
		} else {
			ChainRowPart::Row
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_click_goes_to_the_closest_element_containing_press_and_release() {
		let layer = |row, part| Target::Layer { row, part };
		let chain_row = |node_index, part| Target::ChainRow { row: 0, node_index, part };
		assert_eq!(common_ancestor(layer(0, LayerPart::Lock), layer(0, LayerPart::Lock)), layer(0, LayerPart::Lock));
		assert_eq!(common_ancestor(layer(0, LayerPart::LayerIcon), layer(0, LayerPart::ChainButton)), layer(0, LayerPart::ChainButton));
		assert_eq!(common_ancestor(layer(0, LayerPart::Name), layer(0, LayerPart::ChainItem(1))), layer(0, LayerPart::Row));
		assert_eq!(
			common_ancestor(chain_row(2, ChainRowPart::Visibility), chain_row(2, ChainRowPart::Icon)),
			chain_row(2, ChainRowPart::Row)
		);
		assert_eq!(common_ancestor(layer(0, LayerPart::Row), chain_row(2, ChainRowPart::Row)), Target::List);
		assert_eq!(common_ancestor(layer(0, LayerPart::Row), layer(1, LayerPart::Row)), Target::List);
		assert_eq!(common_ancestor(Target::List, Target::Scrollbar), Target::Outside);
	}
}
