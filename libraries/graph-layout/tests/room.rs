mod common;

use common::{LAYER_HEIGHT, at, layer, stacked, wire};
use glam::IVec2;
use graph_layout::{Graph, Layout, Placement, with_room_made_below};

/// A group holding a stack of two layers in its content, and a layer stacked below the group drawn over that content as stored.
fn group_with_a_stack_below_drawn_over_its_content() -> Graph {
	Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-8, 3))),
			layer(stacked(0)),
			layer(stacked(0)),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 0, 0)],
	}
}

fn placements(graph: &Graph) -> Vec<Placement> {
	graph.nodes.iter().map(|node| node.placement).collect()
}

#[test]
fn making_room_below_a_group_stores_the_stack_below_it_past_its_content() {
	let start = group_with_a_stack_below_drawn_over_its_content();
	assert_eq!(Layout::new(&start).node(at(3)).position, IVec2::new(30, 10 + LAYER_HEIGHT + 1));

	let made = with_room_made_below(&start, &[at(0)]);
	let layout = Layout::new(&made);

	let bottom_of_content = layout.node(at(2)).position.y + LAYER_HEIGHT + 1;
	assert_eq!(layout.node(at(3)).position, IVec2::new(30, bottom_of_content));
	assert_eq!(layout.node(at(3)).elongation, IVec2::ZERO);
	assert_eq!(placements(&made)[..3], placements(&start)[..3]);
}

#[test]
fn making_room_below_a_layer_in_a_groups_content_makes_room_below_the_group_too() {
	let start = group_with_a_stack_below_drawn_over_its_content();

	let made = with_room_made_below(&start, &[at(2)]);

	assert_eq!(placements(&made), placements(&with_room_made_below(&start, &[at(0)])));
}

#[test]
fn making_room_below_a_layer_leaves_the_layers_above_it_in_its_stack_as_they_are() {
	let mut start = group_with_a_stack_below_drawn_over_its_content();
	start.nodes.push(layer(stacked(4)));
	start.wires.push(wire(4, 3, 0));

	let made = with_room_made_below(&start, &[at(4)]);

	assert_eq!(placements(&made), placements(&start));
}

#[test]
fn making_room_again_changes_nothing() {
	let once = with_room_made_below(&group_with_a_stack_below_drawn_over_its_content(), &[at(0)]);

	assert_eq!(placements(&with_room_made_below(&once, &[at(0)])), placements(&once));
}

#[test]
fn making_room_moves_the_stack_below_down_whole_keeping_overlaps_within_it() {
	let mut start = group_with_a_stack_below_drawn_over_its_content();
	start.nodes.extend([layer(Placement::Relative(IVec2::new(-8, 3))), layer(stacked(0))]);
	start.wires.extend([wire(4, 3, 1), wire(5, 3, 0)]);
	let before = Layout::new(&start);

	let made = with_room_made_below(&start, &[at(0)]);
	let after = Layout::new(&made);

	let pushed = after.node(at(3)).position - before.node(at(3)).position;
	assert_ne!(pushed, IVec2::ZERO);
	assert_eq!(placements(&made)[4..], placements(&start)[4..]);
	for index in 4..6 {
		assert_eq!(after.node(at(index)).position, before.node(at(index)).position + pushed, "layer {index}");
	}
}

#[test]
fn making_room_below_a_layer_two_layers_read_leaves_the_stacks_below_both_as_they_are() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(0)), layer(Placement::Relative(IVec2::new(-8, 3)))],
		wires: vec![wire(1, 0, 0), wire(2, 0, 1), wire(2, 1, 1)],
	};

	assert_eq!(placements(&with_room_made_below(&start, &[at(2)])), placements(&start));
}

/// A layer with a tall node hanging below its chain, over the chain of the layer stacked below it.
fn layer_with_a_node_hanging_over_the_chain_below() -> Graph {
	Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			common::node(common::CHAINED),
			common::tall_node(Placement::Relative(IVec2::new(0, 3)), 3),
			layer(stacked(0)),
			common::node(common::CHAINED),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 1), wire(3, 0, 0), wire(4, 3, 1)],
	}
}

#[test]
fn making_room_below_a_layer_stores_the_stack_below_it_past_a_plain_node_feeding_it() {
	let start = layer_with_a_node_hanging_over_the_chain_below();

	let layout = Layout::new(&with_room_made_below(&start, &[at(0)]));

	let bottom_of_hanging_node = layout.node(at(2)).position.y + start.nodes[2].size.y;
	assert_eq!(layout.node(at(3)).position, IVec2::new(30, bottom_of_hanging_node));
}

#[test]
fn making_room_below_a_layer_passes_over_a_node_it_shares_with_the_layer_below() {
	let mut start = layer_with_a_node_hanging_over_the_chain_below();
	start.wires.push(wire(2, 4, 1));

	assert_eq!(placements(&with_room_made_below(&start, &[at(0)])), placements(&start));
}

#[test]
fn making_room_below_a_layer_counts_a_node_also_read_by_a_layer_in_its_content() {
	let mut start = layer_with_a_node_hanging_over_the_chain_below();
	start.nodes[2].placement = Placement::Relative(IVec2::new(30, 3));
	start.nodes.push(layer(Placement::Relative(IVec2::new(-30, 3))));
	start.wires.extend([wire(5, 1, 2), wire(2, 5, 1)]);

	let layout = Layout::new(&with_room_made_below(&start, &[at(0)]));

	let hanging_node = layout.node(at(2)).position;
	assert_eq!(hanging_node, IVec2::new(23, 13), "fixture is wrong");
	assert_eq!(layout.node(at(3)).position, IVec2::new(30, hanging_node.y + start.nodes[2].size.y));
}

#[test]
fn making_room_below_a_layer_counts_a_node_read_by_two_of_its_chain_nodes() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			common::node(common::CHAINED),
			common::node(common::CHAINED),
			common::tall_node(Placement::Relative(IVec2::new(14, 3)), 3),
			layer(stacked(0)),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 1, 1), wire(3, 2, 1), wire(4, 0, 0)],
	};

	let layout = Layout::new(&with_room_made_below(&start, &[at(0)]));

	assert_eq!(layout.node(at(3)).position, IVec2::new(30, 13), "fixture is wrong");
	assert_eq!(layout.node(at(4)).position, IVec2::new(30, 13 + start.nodes[3].size.y));
}

#[test]
fn making_room_below_a_layer_passes_over_a_node_with_a_path_out_of_its_content_through_another() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			common::node(common::CHAINED),
			common::tall_node(Placement::Relative(IVec2::new(14, 3)), 3),
			common::node(Placement::Relative(IVec2::new(-7, 6))),
			common::node(Placement::Absolute(IVec2::new(60, 40))),
			layer(stacked(0)),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 1), wire(2, 3, 0), wire(3, 1, 2), wire(3, 4, 0), wire(5, 0, 0)],
	};
	assert_eq!(Layout::new(&start).node(at(2)).position, IVec2::new(30, 13), "fixture is wrong");

	assert_eq!(placements(&with_room_made_below(&start, &[at(0)])), placements(&start));
}

#[test]
fn making_room_leaves_a_node_the_stack_below_shares_with_a_reader_that_stays() {
	let mut start = group_with_a_stack_below_drawn_over_its_content();
	start
		.nodes
		.extend([common::node(Placement::Relative(IVec2::new(-10, 0))), common::node(Placement::Absolute(IVec2::new(60, 40)))]);
	start.wires.extend([wire(4, 3, 1), wire(4, 5, 0)]);
	let before = Layout::new(&start);

	let after = Layout::new(&with_room_made_below(&start, &[at(0)]));

	assert_ne!(after.node(at(3)).position, before.node(at(3)).position);
	assert_eq!(after.node(at(4)).position, before.node(at(4)).position);
}

#[test]
fn making_room_leaves_a_shared_node_where_it_was_drawn_when_storing_the_push_changes_its_owner() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			common::node(common::CHAINED),
			common::node(Placement::Relative(IVec2::new(0, 4))),
			layer(stacked(0)),
			common::node(common::CHAINED),
			common::node(Placement::Relative(IVec2::new(-10, 0))),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 1), wire(3, 0, 0), wire(4, 3, 1), wire(5, 4, 1), wire(5, 2, 0)],
	};
	let before = Layout::new(&start);

	let after = Layout::new(&with_room_made_below(&start, &[at(0)]));

	assert_ne!(after.node(at(3)).position, before.node(at(3)).position);
	assert_eq!(after.node(at(5)).position, before.node(at(5)).position);
}

#[test]
fn making_room_below_a_group_counts_a_node_feeding_one_its_layers_share() {
	let group_with_layers_sharing_a_node = |hanging_node_feeds_shared_node: bool| {
		let mut wires = vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 2, 0), wire(4, 2, 1), wire(4, 3, 1), wire(5, 1, 1), wire(6, 0, 0), wire(7, 6, 1)];
		if hanging_node_feeds_shared_node {
			wires.push(wire(5, 4, 0));
		}
		// Both place the hanging node at the same drawn spot, from the left of its readers
		let hanging = if hanging_node_feeds_shared_node { IVec2::new(30, 12) } else { IVec2::new(0, 12) };
		Graph {
			nodes: vec![
				layer(Placement::Absolute(IVec2::new(60, 10))),
				common::node(common::CHAINED),
				layer(Placement::Relative(IVec2::new(-20, 3))),
				layer(stacked(0)),
				common::node(Placement::Relative(IVec2::new(-10, 0))),
				common::tall_node(Placement::Relative(hanging), 5),
				layer(stacked(8)),
				common::node(common::CHAINED),
			],
			wires,
		}
	};
	let only_read_by_the_chain = group_with_layers_sharing_a_node(false);
	let also_feeding_the_shared_node = group_with_layers_sharing_a_node(true);
	assert_eq!(
		Layout::new(&also_feeding_the_shared_node).node(at(5)).position,
		Layout::new(&only_read_by_the_chain).node(at(5)).position,
		"fixture is wrong"
	);

	let made = with_room_made_below(&also_feeding_the_shared_node, &[at(0)]);
	assert_ne!(made.nodes[6].placement, also_feeding_the_shared_node.nodes[6].placement);
	assert_eq!(made.nodes[6].placement, with_room_made_below(&only_read_by_the_chain, &[at(0)]).nodes[6].placement);
}

#[test]
fn making_room_below_a_group_counts_a_plain_node_ending_a_stack_in_its_content() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-20, 0))),
			common::node(Placement::Relative(IVec2::new(20, 6))),
			layer(stacked(3)),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 0, 0)],
	};
	let before = Layout::new(&start);
	assert_eq!(before.node(at(2)).position, before.node(at(3)).position, "fixture is wrong");

	let after = Layout::new(&with_room_made_below(&start, &[at(0)]));
	assert_eq!(after.node(at(3)).position.y, after.node(at(2)).position.y + start.nodes[2].size.y);

	// Also read from outside the group, the node takes no room in it
	let mut shared = start;
	shared.nodes.push(common::node(Placement::Absolute(IVec2::new(60, 40))));
	shared.wires.push(wire(2, 4, 0));
	assert_eq!(placements(&with_room_made_below(&shared, &[at(0)])), placements(&shared));
}

#[test]
fn making_room_below_a_layer_wired_twice_into_one_node_makes_room_below_the_layer_holding_that_node() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(stacked(0)),
			common::node(common::CHAINED),
			layer(Placement::Relative(IVec2::new(0, 3))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 0, 1), wire(3, 2, 1), wire(3, 2, 2)],
	};

	let made = with_room_made_below(&start, &[at(3)]);
	let layout = Layout::new(&made);

	let bottom_of_content = layout.node(at(3)).position.y + LAYER_HEIGHT + 1;
	assert_eq!(layout.node(at(1)).position, IVec2::new(30, bottom_of_content));
}
