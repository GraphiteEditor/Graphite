use super::style::LayerChainStyle;
use graphite_editor::messages::portfolio::document::utility_types::nodes::{LayerPanelChainInsertion, LayerPanelChainNode, LayerPanelEntry};

#[derive(Clone, Copy)]
pub(super) enum ChainSlot<'a> {
	Node {
		node: &'a LayerPanelChainNode,
		node_index: usize,
		reorderable_position: Option<usize>,
	},
	Insertion {
		insertion: &'a LayerPanelChainInsertion,
	},
}

pub(super) struct ChainEllipsis<'a> {
	pub(super) start: usize,
	pub(super) end: usize,
	pub(super) nodes: Vec<&'a LayerPanelChainNode>,
	pub(super) gap_before: Option<usize>,
	pub(super) gap_after: Option<usize>,
}

pub(super) fn chain_slots(entry: &LayerPanelEntry) -> Vec<ChainSlot<'_>> {
	let insertion = entry.tool_target_insertion.as_ref();
	let mut slots = Vec::with_capacity(entry.chain_nodes.len() + 1);

	let mut reorderable_count = 0;
	for (node_index, node) in entry.chain_nodes.iter().enumerate() {
		if let Some(insertion) = insertion.filter(|insertion| insertion.index as usize == node_index) {
			slots.push(ChainSlot::Insertion { insertion });
		}
		let reorderable_position = node.reorderable.then_some(reorderable_count);
		reorderable_count += usize::from(node.reorderable);
		slots.push(ChainSlot::Node {
			node,
			node_index,
			reorderable_position,
		});
	}
	if let Some(insertion) = insertion.filter(|insertion| insertion.index as usize == entry.chain_nodes.len()) {
		slots.push(ChainSlot::Insertion { insertion });
	}

	slots
}

pub(super) fn chain_full_width(style: &LayerChainStyle, slot_count: usize, with_arrow: bool) -> f32 {
	slot_count as f32 * style.slot.x + if with_arrow { style.arrow_width } else { 0. } + style.icon_width
}

pub(super) fn chain_fits(style: &LayerChainStyle, slot_count: usize, with_arrow: bool, width: f32) -> bool {
	width >= chain_full_width(style, slot_count.min(1), with_arrow)
}

pub(super) fn nonempty(text: &Option<String>) -> bool {
	text.as_deref().is_some_and(|text| !text.is_empty())
}

pub(super) fn chain_ellipsis<'a>(style: &LayerChainStyle, slots: &[ChainSlot<'a>], width: f32) -> Option<ChainEllipsis<'a>> {
	let fitting_count = ((width - style.arrow_width - style.icon_width) / style.slot.x).floor().max(0.) as usize;
	if fitting_count >= slots.len() {
		return None;
	}
	let shown_count = fitting_count.saturating_sub(1);
	let hidden_count = slots.len() - shown_count;

	let middle = shown_count.div_ceil(2);
	let mut start = middle;

	let pinned = slots.iter().position(|slot| match slot {
		ChainSlot::Insertion { .. } => true,
		ChainSlot::Node { node, .. } => nonempty(&node.tool_target_description) || node.edit_in_progress,
	});
	if let Some(pinned) = pinned.filter(|pinned| (start..start + hidden_count).contains(pinned))
		&& let Some(best) = [Some(pinned + 1), pinned.checked_sub(hidden_count)]
			.into_iter()
			.flatten()
			.filter(|candidate| *candidate >= 1 && candidate + hidden_count < slots.len())
			.min_by_key(|candidate| candidate.abs_diff(middle))
	{
		start = best;
	}
	let end = start + hidden_count;

	let mut nodes = Vec::new();
	let mut reorderable_positions = Vec::new();
	for slot in &slots[start..end] {
		if let ChainSlot::Node { node, reorderable_position, .. } = slot {
			nodes.push(*node);
			reorderable_positions.extend(*reorderable_position);
		}
	}

	Some(ChainEllipsis {
		start,
		end,
		nodes,
		gap_before: reorderable_positions.first().copied(),
		gap_after: reorderable_positions.last().map(|position| position + 1),
	})
}

#[cfg(test)]
mod tests {
	use super::super::style::{CHAIN_EXPAND_ARROW_WIDTH, CHAIN_SLOT_WIDTH, LAYER_ICON_WIDTH, classed_row};
	use super::*;
	use graph_craft::document::NodeId;

	fn node(index: u64, tool_target: bool) -> LayerPanelChainNode {
		LayerPanelChainNode {
			id: NodeId(index),
			icon: String::new(),
			name: String::new(),
			implementation_name: String::new(),
			selected: false,
			reorderable: true,
			visible: true,
			tool_target_description: tool_target.then(|| "Edits it".to_string()),
			edit_in_progress: false,
		}
	}

	fn hidden_run(nodes: &[LayerPanelChainNode], fitting_slots: usize) -> Option<(usize, usize)> {
		let slots: Vec<ChainSlot> = nodes
			.iter()
			.enumerate()
			.map(|(node_index, node)| ChainSlot::Node {
				node,
				node_index,
				reorderable_position: Some(node_index),
			})
			.collect();
		let width = CHAIN_EXPAND_ARROW_WIDTH + LAYER_ICON_WIDTH + fitting_slots as f32 * CHAIN_SLOT_WIDTH;
		chain_ellipsis(&classed_row(|_| false).chain, &slots, width).map(|ellipsis| (ellipsis.start, ellipsis.end))
	}

	#[test]
	fn the_ellipsis_hides_the_middle_and_slides_off_the_tool_target() {
		let chain = |pinned: Option<u64>| (0..8).map(|index| node(index, Some(index) == pinned)).collect::<Vec<_>>();
		assert_eq!(hidden_run(&chain(None)[..5], 5), None);
		assert_eq!(hidden_run(&chain(None), 6), Some((3, 6)));
		assert_eq!(hidden_run(&chain(None), 0), Some((0, 8)));
		assert_eq!(hidden_run(&chain(Some(3)), 6), Some((4, 7)));
		assert_eq!(hidden_run(&chain(Some(4)), 6), Some((1, 4)));
		assert_eq!(hidden_run(&chain(Some(5)), 6), Some((2, 5)));
	}
}
