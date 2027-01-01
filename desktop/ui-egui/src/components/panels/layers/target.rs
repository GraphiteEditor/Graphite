use super::bars::Droppable;
use super::chain::ChainSlot;
use super::drag::{DragKind, accepts};
use super::input::DragToggleGroup;
use super::layout::{ChainRowLayout, ListFrame, RowLayout};
use crate::managers::drag_toggle::Member;
use egui::{Pos2, Rect};
use graph_craft::document::NodeId;
use graphite_editor::messages::context_menu::ContextMenuArea;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ChainRowPart {
	Row,
	Visibility,
	Name,
	Icon,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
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

/// The parts of one button or row are a single target to a middle press, so crossing between them doesn't toggle it again.
pub(super) fn middle_drag_toggle_target(target: Target) -> Target {
	match target {
		Target::Layer { row, part: LayerPart::LayerIcon } => Target::Layer { row, part: LayerPart::ChainButton },
		Target::ChainRow { row, node_index, .. } => Target::ChainRow {
			row,
			node_index,
			part: ChainRowPart::Row,
		},
		target => target,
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

	pub(super) fn middle_drag_toggle_member(&self, target: Target) -> Option<(Member<DragToggleGroup>, NodeId)> {
		middle_drag_toggle_member(target, self.row(target.row()?)?)
	}

	/// Where [`Self::middle_drag_toggle_member`] finds something to toggle.
	pub(super) fn middle_press_targets(&self) -> Vec<Rect> {
		let rows = self.rows.iter().flat_map(|row| {
			let nodes = row.chain_items.iter().filter(|item| row.chain_fits && matches!(item.slot, Some(ChainSlot::Node { .. })));
			let chain_rows = row.chain_rows.iter().map(|chain_row| chain_row.rect);
			nodes.map(|item| item.rect).chain([row.chain_button]).chain(chain_rows)
		});
		self.shown_parts(rows)
	}

	/// Where [`Self::drag_toggle_member`] finds something to toggle.
	pub(super) fn drag_toggle_targets(&self) -> Vec<Rect> {
		let buttons = self.rows.iter().flat_map(|row| {
			let chain_rows = row.chain_rows.iter().map(|chain_row| chain_row.visibility);
			[row.visibility].into_iter().chain(row.lock).chain(chain_rows)
		});
		self.shown_parts(buttons)
	}

	fn shown_parts(&self, rects: impl Iterator<Item = Rect>) -> Vec<Rect> {
		rects.map(|rect| rect.intersect(self.list_area)).filter(|rect| rect.is_positive()).collect()
	}

	/// Whether the target is a button, which keeps the default cursor whatever the cursor of the list is.
	pub(super) fn is_button(&self, target: Target) -> bool {
		target.row().and_then(|row| self.row(row)).is_some_and(|row| is_button(target, row))
	}

	pub(super) fn context_menu_area(&self, target: Target) -> Option<ContextMenuArea> {
		context_menu_area(target, target.row().and_then(|row| self.row(row)))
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

/// What a middle press toggles: a node of a layer's chain, anywhere on its icon or row, or the layer itself by its own icon.
fn middle_drag_toggle_member(target: Target, row: &RowLayout) -> Option<(Member<DragToggleGroup>, NodeId)> {
	let entry = row.entry;
	let (state, node_id) = match target {
		Target::Layer {
			part: LayerPart::ChainButton | LayerPart::LayerIcon,
			..
		} => (entry.visible, entry.id),
		Target::Layer { part: LayerPart::ChainItem(item), .. } => match row.chain_items.get(item)?.slot {
			Some(ChainSlot::Node { node, .. }) => (node.visible, node.id),
			_ => return None,
		},
		Target::ChainRow { node_index, .. } => {
			let node = entry.chain_nodes.get(node_index)?;
			(node.visible, node.id)
		}
		_ => return None,
	};
	let group = DragToggleGroup::ChainVisibility;
	Some((Member { group, state }, node_id))
}

fn is_button(target: Target, row: &RowLayout) -> bool {
	match target {
		Target::Layer { part, .. } => match part {
			LayerPart::Visibility | LayerPart::ExpandArrow | LayerPart::Lock | LayerPart::ChainButton | LayerPart::LayerIcon => true,
			LayerPart::ChainItem(item) => row.chain_items.get(item).is_some_and(|item| matches!(item.slot, Some(ChainSlot::Node { .. }))),
			LayerPart::Row | LayerPart::Clipped | LayerPart::Name => false,
		},
		Target::ChainRow { part, .. } => part == ChainRowPart::Visibility,
		_ => false,
	}
}

fn context_menu_area(target: Target, row: Option<&RowLayout>) -> Option<ContextMenuArea> {
	if target == Target::List {
		return Some(ContextMenuArea::LayersPanel);
	}
	let row = row?;
	let layer = row.entry.id;
	match target {
		Target::Layer { part: LayerPart::ChainItem(item), .. } => match row.chain_items.get(item)?.slot {
			Some(ChainSlot::Node { node, .. }) => Some(ContextMenuArea::ChainNode { layer, node: node.id }),
			_ => Some(ContextMenuArea::Layer { id: layer }),
		},
		Target::Layer { .. } => Some(ContextMenuArea::Layer { id: layer }),
		Target::ChainRow { node_index, .. } => Some(ContextMenuArea::ChainNode {
			layer,
			node: row.entry.chain_nodes.get(node_index)?.id,
		}),
		_ => None,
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
	use super::super::chain::chain_slots;
	use super::super::layout::ChainItem;
	use super::*;
	use graphite_editor::messages::portfolio::document::utility_types::nodes::{LayerPanelChainInsertion, LayerPanelChainNode, LayerPanelEntry};

	fn node(id: u64) -> LayerPanelChainNode {
		LayerPanelChainNode {
			id: NodeId(id),
			icon: String::new(),
			name: String::new(),
			implementation_name: String::new(),
			selected: false,
			reorderable: true,
			visible: true,
			description: String::new(),
			tool_target: false,
			edit_in_progress: false,
		}
	}

	fn entry(chain_nodes: Vec<LayerPanelChainNode>, tool_target_insertion: Option<LayerPanelChainInsertion>) -> LayerPanelEntry {
		LayerPanelEntry {
			id: NodeId(1),
			implementation_name: String::new(),
			icon_name: String::new(),
			chain_nodes,
			chain_expanded: false,
			description: String::new(),
			tool_target: false,
			edit_in_progress: false,
			tool_target_insertion,
			alias: String::new(),
			in_selected_network: true,
			children_allowed: false,
			visible: true,
			unlocked: true,
			selected: false,
			descendant_of_selected: false,
			clipped: false,
			clippable: false,
		}
	}

	fn row(entry: &LayerPanelEntry) -> RowLayout<'_> {
		let slots = chain_slots(entry).into_iter().map(Some).chain([None]);
		RowLayout {
			index: 0,
			entry,
			selected: false,
			rect: Rect::NOTHING,
			visibility: Rect::NOTHING,
			expand_arrow: None,
			clipped: None,
			thumbnail: Rect::NOTHING,
			name: Rect::NOTHING,
			lock: None,
			lock_placeholder: false,
			chain: Rect::NOTHING,
			chain_fits: true,
			chain_items: slots.map(|slot| ChainItem { rect: Rect::NOTHING, slot }).collect(),
			ellipsis: None,
			chain_button: Rect::NOTHING,
			chain_arrow: None,
			layer_icon: Rect::NOTHING,
			chain_rows: Vec::new(),
		}
	}

	#[test]
	fn each_list_target_maps_to_its_context_menu_area() {
		let entry = entry(vec![node(10), node(11)], None);
		let row = row(&entry);
		let area = |target: Target| context_menu_area(target, target.row().map(|_| &row));
		let layer = |part| Target::Layer { row: 0, part };
		let chain_row = |node_index| Target::ChainRow {
			row: 0,
			node_index,
			part: ChainRowPart::Icon,
		};
		assert_eq!(area(Target::List), Some(ContextMenuArea::LayersPanel));
		assert_eq!(area(layer(LayerPart::Name)), Some(ContextMenuArea::Layer { id: NodeId(1) }));
		assert_eq!(area(layer(LayerPart::LayerIcon)), Some(ContextMenuArea::Layer { id: NodeId(1) }));
		assert_eq!(area(layer(LayerPart::ChainItem(1))), Some(ContextMenuArea::ChainNode { layer: NodeId(1), node: NodeId(11) }));
		assert_eq!(area(chain_row(0)), Some(ContextMenuArea::ChainNode { layer: NodeId(1), node: NodeId(10) }));
		for target in [Target::Outside, Target::ListArea, Target::Scrollbar] {
			assert_eq!(area(target), None, "{target:?}");
		}
	}

	#[test]
	fn a_middle_press_toggles_the_chain_node_or_layer_whose_icon_or_row_it_is_on() {
		let entry = entry(vec![node(10), LayerPanelChainNode { visible: false, ..node(11) }], None);
		let row = row(&entry);
		let toggled = |target| middle_drag_toggle_member(target, &row).map(|(member, node_id)| (node_id.0, member.state));
		let layer = |part| Target::Layer { row: 0, part };
		let chain_row = |node_index, part| Target::ChainRow { row: 0, node_index, part };

		assert_eq!(toggled(layer(LayerPart::LayerIcon)), Some((1, true)));
		assert_eq!(toggled(layer(LayerPart::ChainButton)), Some((1, true)));
		assert_eq!(toggled(layer(LayerPart::ChainItem(1))), Some((11, false)));
		assert_eq!(toggled(chain_row(0, ChainRowPart::Name)), Some((10, true)));
		assert_eq!(toggled(chain_row(0, ChainRowPart::Visibility)), Some((10, true)));
		assert_eq!(toggled(layer(LayerPart::ChainItem(2))), None, "the ellipsis");
		assert_eq!(toggled(layer(LayerPart::Name)), None);

		assert_eq!(middle_drag_toggle_target(chain_row(0, ChainRowPart::Name)), middle_drag_toggle_target(chain_row(0, ChainRowPart::Icon)));
		assert_eq!(middle_drag_toggle_target(layer(LayerPart::LayerIcon)), layer(LayerPart::ChainButton));
	}

	#[test]
	fn the_toggles_arrows_and_chain_icons_of_a_layer_are_its_buttons() {
		let entry = entry(vec![node(10)], None);
		let row = row(&entry);
		let button = |part| is_button(Target::Layer { row: 0, part }, &row);

		for part in [LayerPart::Visibility, LayerPart::ExpandArrow, LayerPart::Lock, LayerPart::ChainItem(0), LayerPart::LayerIcon] {
			assert!(button(part), "{part:?}");
		}
		for part in [LayerPart::Row, LayerPart::Name, LayerPart::Clipped, LayerPart::ChainItem(1)] {
			assert!(!button(part), "{part:?}");
		}
	}

	#[test]
	fn an_insertion_slot_or_the_ellipsis_in_a_chain_belongs_to_its_layer() {
		let insertion = LayerPanelChainInsertion {
			index: 0,
			icon: String::new(),
			name: String::new(),
			description: String::new(),
		};
		let entry = entry(vec![node(10)], Some(insertion));
		let row = row(&entry);
		let area = |item| {
			context_menu_area(
				Target::Layer {
					row: 0,
					part: LayerPart::ChainItem(item),
				},
				Some(&row),
			)
		};
		assert_eq!(area(0), Some(ContextMenuArea::Layer { id: NodeId(1) }), "the insertion slot");
		assert_eq!(area(1), Some(ContextMenuArea::ChainNode { layer: NodeId(1), node: NodeId(10) }));
		assert_eq!(area(2), Some(ContextMenuArea::Layer { id: NodeId(1) }), "the ellipsis");
	}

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
