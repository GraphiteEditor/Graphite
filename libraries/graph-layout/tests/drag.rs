mod common;

use common::{CHAINED, LAYER_HEIGHT, at, layer, node, stacked, tall_node, wire};
use glam::IVec2;
use graph_layout::{Drag, Graph, Layout, OnContact, Placement, with_room_made_below};

const BOTH_CONTACTS: [OnContact; 2] = [OnContact::Push, OnContact::Stop];

fn closed_up_stack() -> Graph {
	Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(0)), layer(stacked(0))],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0)],
	}
}

fn drawn(graph: &Graph, layout: &Layout) -> Vec<IVec2> {
	let node_count = u32::try_from(graph.nodes.len()).unwrap();
	(0..node_count).map(|index| layout.node(at(index)).position).collect()
}

fn drawn_after_dragging(graph: &Graph, dragged: &[u32], offset: IVec2, on_contact: OnContact) -> Vec<IVec2> {
	let (_, layout) = Drag::new(graph.clone(), Layout::new(graph), dragged.iter().copied().map(at).collect(), on_contact).moved(offset);
	drawn(graph, &layout)
}

/// The graph as inserting a layer into the stack of `grown` would leave it, with layer `pushed` stored past that stack's content, which it must have needed.
fn room_made_below(graph: Graph, grown: u32, pushed: u32) -> Graph {
	let made = with_room_made_below(&graph, &[at(grown)]);
	assert_ne!(made.nodes[pushed as usize].placement, graph.nodes[pushed as usize].placement, "fixture is wrong");
	made
}

fn moved_by_dragging(graph: &Graph, dragged: &[u32], offset: IVec2, on_contact: OnContact) -> Vec<u32> {
	let before = drawn(graph, &Layout::new(graph));
	let after = drawn_after_dragging(graph, dragged, offset, on_contact);
	(0..).zip(before.iter().zip(&after)).filter(|(_, (before, after))| before != after).map(|(index, _)| index).collect()
}

#[test]
fn a_drag_back_to_where_it_started_leaves_everything_where_it_was_drawn() {
	let start = closed_up_stack();
	for on_contact in BOTH_CONTACTS {
		assert_eq!(drawn_after_dragging(&start, &[2], IVec2::ZERO, on_contact), drawn(&start, &Layout::new(&start)));
	}
}

#[test]
fn a_layer_dragged_up_against_the_layer_above_pushes_it_up() {
	let before = drawn(&closed_up_stack(), &Layout::new(&closed_up_stack()));
	let after = drawn_after_dragging(&closed_up_stack(), &[2], IVec2::new(0, -2), OnContact::Push);

	assert_eq!(after[2], before[2] + IVec2::new(0, -2));
	assert_eq!(after[1], before[1] + IVec2::new(0, -2));
}

#[test]
fn a_drag_below_its_start_leaves_the_layers_above_in_place() {
	assert_eq!(moved_by_dragging(&closed_up_stack(), &[2], IVec2::new(0, 1), OnContact::Push), vec![2]);
}

#[test]
fn the_layers_a_drag_pushes_up_return_as_it_comes_back_down() {
	let start = closed_up_stack();
	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(2)], OnContact::Push);

	let _ = drag.moved(IVec2::new(0, -4));
	let (returned, _) = drag.moved(IVec2::ZERO);

	assert_eq!(
		returned.nodes.iter().map(|node| node.placement).collect::<Vec<_>>(),
		start.nodes.iter().map(|node| node.placement).collect::<Vec<_>>()
	);
}

#[test]
fn a_layer_dragged_up_only_pushes_the_layer_above_once_it_meets_it() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(0)), layer(stacked(2))],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0)],
	};

	let before = drawn(&start, &Layout::new(&start));

	let meeting = drawn_after_dragging(&start, &[2], IVec2::new(0, -2), OnContact::Push);
	assert_eq!(meeting, vec![before[0], before[1], before[2] + IVec2::new(0, -2)]);

	let pushing = drawn_after_dragging(&start, &[2], IVec2::new(0, -3), OnContact::Push);
	assert_eq!(pushing, vec![before[0] + IVec2::new(0, -1), before[1] + IVec2::new(0, -1), before[2] + IVec2::new(0, -3)]);
}

#[test]
fn a_layer_dragged_down_leaves_the_layer_below_until_it_meets_it_then_pushes_it() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(2)), layer(stacked(0))],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));

	let after = drawn_after_dragging(&start, &[0], IVec2::new(0, 2), OnContact::Push);
	assert_eq!((after[1], after[2]), (before[1], before[2]));

	let after = drawn_after_dragging(&start, &[0], IVec2::new(0, 5), OnContact::Push);
	assert_eq!((after[1], after[2]), (before[1] + IVec2::new(0, 3), before[2] + IVec2::new(0, 3)));
}

#[test]
fn a_layer_dragged_down_pushes_the_layer_below_once_its_content_meets_that_layer() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-8, 3))),
			layer(stacked(0)),
			layer(stacked(8)),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 0, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));
	let room = before[3].y - (before[2].y + LAYER_HEIGHT + 1);

	let after = drawn_after_dragging(&start, &[0], IVec2::new(0, room), OnContact::Push);
	assert_eq!(after[3], before[3]);

	let after = drawn_after_dragging(&start, &[0], IVec2::new(0, room + 2), OnContact::Push);
	assert_eq!(after[3], before[3] + IVec2::new(0, 2));
}

#[test]
fn a_node_hanging_off_a_layers_chain_pushes_the_layer_below_once_it_meets_that_layer() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			node(CHAINED),
			tall_node(Placement::Relative(IVec2::new(0, 3)), 3),
			layer(stacked(8)),
			node(CHAINED),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 1), wire(3, 0, 0), wire(4, 3, 1)],
	};
	let before = drawn(&start, &Layout::new(&start));
	let room = before[3].y - (before[2].y + start.nodes[2].size.y);

	let after = drawn_after_dragging(&start, &[0], IVec2::new(0, room), OnContact::Push);
	assert_eq!(after[3], before[3]);

	let after = drawn_after_dragging(&start, &[0], IVec2::new(0, room + 2), OnContact::Push);
	assert_eq!(after[2], before[2] + IVec2::new(0, room + 2));
	assert_eq!(after[3], before[3] + IVec2::new(0, 2));
}

#[test]
fn a_layer_dragged_up_into_a_node_hanging_off_the_chain_above_pushes_that_layer() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			node(CHAINED),
			tall_node(Placement::Relative(IVec2::new(0, 3)), 3),
			layer(stacked(0)),
			node(CHAINED),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 1), wire(3, 0, 0), wire(4, 3, 1)],
	};
	let start = room_made_below(start, 0, 3);
	let before = drawn(&start, &Layout::new(&start));

	let offset = IVec2::new(0, -1);
	let after = drawn_after_dragging(&start, &[3], offset, OnContact::Push);
	assert_eq!(after, before.iter().map(|position| *position + offset).collect::<Vec<_>>());
}

#[test]
fn a_layer_pushed_down_leaves_the_shared_nodes_it_owns_and_brings_the_rest() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			node(Placement::Relative(IVec2::new(0, 3))),
			layer(stacked(4)),
			node(Placement::Relative(IVec2::new(-10, 0))),
			node(Placement::Absolute(IVec2::new(10, 40))),
			node(Placement::Relative(IVec2::new(-10, 3))),
		],
		wires: vec![wire(1, 0, 1), wire(2, 0, 0), wire(3, 2, 1), wire(3, 4, 0), wire(5, 2, 2)],
	};
	let before = drawn(&start, &Layout::new(&start));
	let room = before[2].y - (before[1].y + start.nodes[1].size.y);
	let offset = IVec2::new(0, room + 2);

	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(0)], OnContact::Push);
	let (_, dragging) = drag.moved(offset);
	let pushed = IVec2::new(0, 2);
	assert_eq!(
		drawn(&start, &dragging),
		[before[0] + offset, before[1] + offset, before[2] + pushed, before[3], before[4], before[5] + pushed]
	);

	let released = Layout::new(&drag.released(offset));
	assert_eq!(drawn(&start, &released), drawn(&start, &dragging));
}

#[test]
fn a_layer_dragged_without_pushing_stops_against_the_layers_above_and_below_it() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(1)), layer(stacked(2)), layer(stacked(0))],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0), wire(3, 2, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));

	let after = drawn_after_dragging(&start, &[2], IVec2::new(0, -5), OnContact::Stop);
	assert_eq!(after, [before[0], before[1], before[2] + IVec2::new(0, -2), before[3]]);

	let after = drawn_after_dragging(&start, &[1], IVec2::new(0, -5), OnContact::Stop);
	assert_eq!(after, [before[0], before[1] + IVec2::new(0, -1), before[2], before[3]]);

	let after = drawn_after_dragging(&start, &[1], IVec2::new(0, 5), OnContact::Stop);
	assert_eq!(after, [before[0], before[1] + IVec2::new(0, 2), before[2], before[3]]);
}

#[test]
fn a_dragged_layer_carries_its_chain_and_leaves_its_stack() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			node(CHAINED),
			node(Placement::Relative(IVec2::new(-8, 0))),
			layer(stacked(0)),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 0, 0)],
	};

	let before = drawn(&start, &Layout::new(&start));
	let offset = IVec2::new(0, -4);

	let pushing = drawn_after_dragging(&start, &[0], offset, OnContact::Push);
	assert_eq!(pushing, vec![before[0] + offset, before[1] + offset, before[2] + offset, before[3]]);

	let by_its_grip = drawn_after_dragging(&start, &[0], offset, OnContact::Stop);
	assert_eq!(by_its_grip, vec![before[0] + offset, before[1] + offset, before[2], before[3]]);
}

#[test]
fn a_layer_dragged_sideways_by_its_grip_leaves_a_plain_node_feeding_its_bottom() {
	for bottom in [node(Placement::Absolute(IVec2::new(10, 30))), node(Placement::Relative(IVec2::new(0, 3)))] {
		let start = Graph {
			nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), bottom],
			wires: vec![wire(1, 0, 0)],
		};
		assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(5, 0), OnContact::Stop), vec![0], "{:?}", bottom.placement);
	}
}

#[test]
fn a_layer_dragged_by_its_grip_keeps_its_chain_whole_where_a_link_also_feeds_a_branch() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			node(CHAINED),
			node(CHAINED),
			node(Placement::Relative(IVec2::new(0, 3))),
		],
		wires: vec![
			wire(1, 0, 1),
			wire(2, 1, 0),
			graph_layout::Wire {
				source: at(2),
				output: 1,
				target: at(3),
				input: 0,
			},
			wire(3, 1, 1),
		],
	};
	assert_eq!(common::chain_layers(&start, &Layout::new(&start))[..3], [None, Some(0), Some(0)], "fixture is wrong");

	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(0, -3), OnContact::Stop), vec![0, 1, 2]);
}

#[test]
fn a_layer_dragged_by_its_grip_brings_its_chain_and_stack_but_leaves_the_rest_feeding_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			node(CHAINED),
			layer(Placement::Relative(IVec2::new(-20, 0))),
			node(Placement::Relative(IVec2::new(-10, 0))),
			layer(stacked(4)),
			node(Placement::Relative(IVec2::new(-10, 3))),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 2, 1), wire(4, 0, 0), wire(5, 4, 1)],
	};

	for offset in [IVec2::new(0, -3), IVec2::new(0, 3), IVec2::new(-30, 0), IVec2::new(30, -3)] {
		let moved_alone = if offset.x == 0 { vec![0, 1] } else { vec![0, 1, 4] };
		assert_eq!(moved_by_dragging(&start, &[0], offset, OnContact::Stop), moved_alone, "by its grip {offset}");
	}
	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(0, -3), OnContact::Push), vec![0, 1, 2, 3]);
	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(-30, 0), OnContact::Push), vec![0, 1, 2, 3, 4, 5]);
}

#[test]
fn a_dragged_node_leaves_the_nodes_feeding_it_where_they_are_drawn() {
	let start = Graph {
		nodes: vec![
			node(Placement::Absolute(IVec2::new(30, 10))),
			node(Placement::Relative(IVec2::new(-10, 0))),
			node(Placement::Relative(IVec2::new(-10, 4))),
			node(Placement::Relative(IVec2::new(-10, 0))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 0, 1), wire(3, 1, 0)],
	};

	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(3, 5), OnContact::Push), vec![0]);
	assert_eq!(moved_by_dragging(&start, &[1], IVec2::new(3, 5), OnContact::Push), vec![1]);
}

#[test]
fn a_dragged_layer_leaves_the_nodes_it_shares_with_others_where_they_are_drawn() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			node(CHAINED),
			node(Placement::Relative(IVec2::new(-10, 0))),
			node(Placement::Absolute(IVec2::new(30, 30))),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 1), wire(2, 3, 0)],
	};

	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(4, 4), OnContact::Push), vec![0, 1]);
}

fn stack_of_layers_with_chains() -> Graph {
	let layers = [layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(0)), layer(stacked(0))];
	let chains = [node(CHAINED), node(CHAINED), node(CHAINED)];
	let stack_wires = [wire(1, 0, 0), wire(2, 1, 0)];
	let chain_wires = [wire(3, 0, 1), wire(4, 1, 1), wire(5, 2, 1)];
	Graph {
		nodes: layers.into_iter().chain(chains).collect(),
		wires: stack_wires.into_iter().chain(chain_wires).collect(),
	}
}

#[test]
fn a_layer_in_the_middle_of_a_stack_dragged_sideways_moves_its_whole_stack() {
	for on_contact in BOTH_CONTACTS {
		assert_eq!(moved_by_dragging(&stack_of_layers_with_chains(), &[1], IVec2::new(10, 0), on_contact), vec![0, 1, 2, 3, 4, 5]);
	}
}

#[test]
fn a_dragged_chain_node_moves_alone() {
	assert_eq!(moved_by_dragging(&stack_of_layers_with_chains(), &[4], IVec2::new(0, 10), OnContact::Push), vec![4]);
}

#[test]
fn a_layer_pushed_up_carries_the_closed_up_layers_above_with_their_chains() {
	let mut stack_with_one_more_below = stack_of_layers_with_chains();
	stack_with_one_more_below.nodes.push(layer(stacked(0)));
	stack_with_one_more_below.wires.push(wire(6, 2, 0));

	assert_eq!(moved_by_dragging(&stack_with_one_more_below, &[2], IVec2::new(0, -1), OnContact::Push), vec![0, 1, 2, 3, 4, 5]);
}

#[test]
fn layers_of_one_stack_dragged_down_together_carry_their_chains() {
	for on_contact in BOTH_CONTACTS {
		assert_eq!(moved_by_dragging(&stack_of_layers_with_chains(), &[1, 2], IVec2::new(0, 4), on_contact), vec![1, 2, 4, 5]);
	}
}

#[test]
fn a_node_dragged_with_the_node_it_starts_a_tree_for_moves_once() {
	let start = Graph {
		nodes: vec![node(Placement::Absolute(IVec2::new(30, 10))), node(Placement::Absolute(IVec2::new(10, 20)))],
		wires: vec![wire(1, 0, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));
	let offset = IVec2::new(4, 3);

	for dragged in [[0, 1], [1, 0]] {
		let after = drawn_after_dragging(&start, &dragged, offset, OnContact::Push);
		assert_eq!(after, [before[0] + offset, before[1] + offset], "dragging {dragged:?}");
	}
}

fn artboard_holding_a_stack_of_layers_with_chains() -> Graph {
	let artboard = layer(Placement::Absolute(IVec2::new(30, 10)));
	let layers = [layer(Placement::Relative(IVec2::new(-8, 3))), layer(stacked(0)), layer(stacked(0)), layer(stacked(0))];
	let chains = (0..4).flat_map(|_| [node(CHAINED), node(CHAINED), node(CHAINED)]);
	let stack_wires = [wire(1, 0, 1), wire(2, 1, 0), wire(3, 2, 0), wire(4, 3, 0)];
	let chain_wires = (0..4).flat_map(|layer| {
		let first = 5 + layer * 3;
		[wire(first, layer + 1, 1), wire(first + 1, first, 0), wire(first + 2, first + 1, 0)]
	});
	Graph {
		nodes: [artboard].into_iter().chain(layers).chain(chains).collect(),
		wires: stack_wires.into_iter().chain(chain_wires).collect(),
	}
}

fn artboard_holding_a_layer_with_a_chain_reading_a_tree_of_its_own() -> Graph {
	Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-8, 3))),
			layer(stacked(0)),
			node(CHAINED),
			node(Placement::Absolute(IVec2::new(0, 30))),
			node(CHAINED),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 2, 1), wire(4, 3, 0), wire(5, 4, 0)],
	}
}

#[test]
fn releasing_a_drag_draws_every_node_where_the_drag_drew_it() {
	let stack = artboard_holding_a_stack_of_layers_with_chains();
	let reading_a_tree = artboard_holding_a_layer_with_a_chain_reading_a_tree_of_its_own();
	let drags = [
		(&stack, vec![1, 2], IVec2::new(5, 0)),
		(&stack, vec![2], IVec2::new(5, 0)),
		(&stack, vec![3], IVec2::new(0, -2)),
		(&stack, vec![1], IVec2::new(0, -2)),
		(&stack, vec![1], IVec2::new(-10, -5)),
		(&stack, vec![3], IVec2::new(0, 3)),
		(&stack, vec![2], IVec2::new(0, 4)),
		(&stack, vec![7], IVec2::new(3, 6)),
		(&reading_a_tree, vec![2], IVec2::new(0, 3)),
		(&reading_a_tree, vec![2], IVec2::new(5, 0)),
	];
	for (start, dragged, offset) in drags {
		for on_contact in BOTH_CONTACTS {
			let mut drag = Drag::new(start.clone(), Layout::new(start), dragged.iter().copied().map(at).collect(), on_contact);
			let (_, dragging) = drag.moved(offset);
			let released = Layout::new(&drag.released(offset));
			assert_eq!(drawn(start, &released), drawn(start, &dragging), "dragging {dragged:?} by {offset} with {on_contact:?}");
		}
	}
}

#[test]
fn layers_closed_up_under_the_layer_holding_them_are_pushed_up_over_it() {
	let start = artboard_holding_a_stack_of_layers_with_chains();
	let pushed_with_their_chains = vec![1, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13];
	assert_eq!(moved_by_dragging(&start, &[3], IVec2::new(0, -2), OnContact::Push), pushed_with_their_chains);
	assert_eq!(moved_by_dragging(&start, &[3], IVec2::new(0, -2), OnContact::Stop), Vec::<u32>::new());
}

#[test]
fn the_top_layer_of_a_stack_moves_up_over_the_layer_holding_it() {
	let start = artboard_holding_a_stack_of_layers_with_chains();
	let before = drawn(&start, &Layout::new(&start));
	for on_contact in BOTH_CONTACTS {
		assert_eq!(moved_by_dragging(&start, &[1], IVec2::new(0, -2), on_contact), vec![1, 5, 6, 7], "{on_contact:?}");

		// Around the side of it and above, as a sideways drag moves the whole stack while only the dragged layer rises
		let offset = IVec2::new(-10, -5);
		let after = drawn_after_dragging(&start, &[1], offset, on_contact);
		assert_eq!([after[0], after[1], after[2]], [before[0], before[1] + offset, before[2] + IVec2::new(-10, 0)], "{on_contact:?}");
	}
}

#[test]
fn a_dragged_layer_carries_the_trees_its_chain_reads() {
	let graph = artboard_holding_a_layer_with_a_chain_reading_a_tree_of_its_own();

	assert_eq!(moved_by_dragging(&graph, &[2], IVec2::new(0, 3), OnContact::Push), vec![2, 3, 4, 5]);
	assert_eq!(moved_by_dragging(&graph, &[2], IVec2::new(5, 0), OnContact::Push), vec![1, 2, 3, 4, 5]);
}

#[test]
fn dragged_nodes_with_an_undragged_node_between_them_all_move() {
	let run = Graph {
		nodes: vec![
			node(Placement::Absolute(IVec2::new(30, 10))),
			node(Placement::Relative(IVec2::new(-10, 0))),
			node(Placement::Relative(IVec2::new(-10, 0))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0)],
	};
	for dragged in [[0, 2], [2, 0]] {
		assert_eq!(moved_by_dragging(&run, &dragged, IVec2::new(3, 4), OnContact::Push), vec![0, 2], "dragging {dragged:?}");
	}

	let stack = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(0)), layer(stacked(5)), layer(stacked(0))],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0), wire(3, 2, 0)],
	};
	let before = drawn(&stack, &Layout::new(&stack));
	let after = drawn_after_dragging(&stack, &[1, 3], IVec2::new(0, 4), OnContact::Push);
	assert_eq!(after, [before[0], before[1] + IVec2::new(0, 4), before[2], before[3] + IVec2::new(0, 4)]);
}

#[test]
fn a_layer_pushed_below_content_stays_put_while_the_layer_above_moves_away() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-8, 3))),
			layer(stacked(0)),
			layer(stacked(0)),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 0, 0)],
	};
	let start = room_made_below(start, 0, 3);
	let before = drawn(&start, &Layout::new(&start));

	let after = drawn_after_dragging(&start, &[0], IVec2::new(0, -2), OnContact::Push);
	assert_eq!(after[3], before[3]);
}

#[test]
fn a_layer_stacked_below_is_drawn_where_stored_until_room_is_made_below_content_stored_lower_than_it() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(Placement::Relative(IVec2::new(-6, 4))), layer(stacked(0))],
		wires: vec![wire(1, 0, 1), wire(2, 0, 0)],
	};
	assert_eq!(Layout::new(&start).node(at(2)).position, IVec2::new(30, 10 + LAYER_HEIGHT + 1));

	let layout = Layout::new(&with_room_made_below(&start, &[at(0)]));
	assert_eq!(layout.node(at(1)).position, IVec2::new(24, 14));
	assert_eq!(layout.node(at(2)).position, IVec2::new(30, 14 + LAYER_HEIGHT + 1));
}

#[test]
fn a_push_down_stops_at_the_first_layer_with_room_below_it() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(2)), layer(stacked(10))],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));

	let after = drawn_after_dragging(&start, &[0], IVec2::new(0, 3), OnContact::Push);
	assert_eq!(after, [before[0] + IVec2::new(0, 3), before[1] + IVec2::new(0, 1), before[2]]);
}

#[test]
fn releasing_a_node_dragged_onto_the_layer_it_feeds_from_below_leaves_it_where_it_was_drawn() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), node(Placement::Relative(IVec2::new(0, 5)))],
		wires: vec![wire(1, 0, 0)],
	};
	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(1)], OnContact::Push);
	let (_, dragging) = drag.moved(IVec2::new(0, -4));
	let released = Layout::new(&drag.released(IVec2::new(0, -4)));

	assert_eq!(drawn(&start, &released), drawn(&start, &dragging));
}

fn stack(placements: &[Placement]) -> Graph {
	let count = u32::try_from(placements.len()).unwrap();
	Graph {
		nodes: placements.iter().map(|placement| layer(*placement)).collect(),
		wires: (1..count).map(|index| wire(index, index - 1, 0)).collect(),
	}
}

#[test]
fn layers_far_below_a_dragged_layer_stay_where_they_are() {
	let start = stack(&[Placement::Absolute(IVec2::new(30, 10)), stacked(0), stacked(0), stacked(0), stacked(0), stacked(0)]);
	for on_contact in BOTH_CONTACTS {
		assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(0, -3), on_contact), vec![0], "{on_contact:?}");
	}
}

#[test]
fn layers_below_a_selection_with_gaps_stay_where_they_are() {
	let start = stack(&[Placement::Absolute(IVec2::new(30, 10)), stacked(0), stacked(5), stacked(0), stacked(1), stacked(1)]);
	assert_eq!(moved_by_dragging(&start, &[1, 3], IVec2::new(0, 1), OnContact::Push), vec![1, 3]);
}

#[test]
fn a_selection_pushing_up_through_a_layer_between_its_layers_moves_it_too() {
	let start = stack(&[Placement::Absolute(IVec2::new(30, 10)), stacked(0), stacked(0), stacked(0)]);
	let before = drawn(&start, &Layout::new(&start));
	for rows in [1, 3] {
		let after = drawn_after_dragging(&start, &[1, 3], IVec2::new(0, -rows), OnContact::Push);
		assert_eq!(after, before.iter().map(|position| *position - IVec2::new(0, rows)).collect::<Vec<_>>(), "pushing {rows} rows");
	}
}

#[test]
fn a_pushed_layer_brings_its_content_along_whole() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(stacked(0)),
			layer(Placement::Relative(IVec2::new(-8, 3))),
			layer(stacked(1)),
		],
		wires: vec![wire(1, 0, 0), wire(2, 1, 1), wire(3, 2, 0)],
	};
	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(0, 1), OnContact::Push), vec![0, 1, 2, 3]);
}

#[test]
fn releasing_a_chain_node_dragged_out_leaves_its_layer_where_the_drag_drew_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			node(CHAINED),
			layer(Placement::Relative(IVec2::new(-8, 3))),
			layer(stacked(0)),
			node(CHAINED),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 1), wire(3, 0, 0), wire(4, 3, 1)],
	};
	let start = room_made_below(start, 0, 3);

	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(4)], OnContact::Push);
	let (_, dragging) = drag.moved(IVec2::new(0, 1));
	let released = Layout::new(&drag.released(IVec2::new(0, 1)));
	assert_eq!(drawn(&start, &released), drawn(&start, &dragging));
}

#[test]
fn a_dragged_shared_node_moves_with_its_dragged_reader_though_another_reader_stays() {
	let start = Graph {
		nodes: vec![
			node(Placement::Absolute(IVec2::new(30, 10))),
			node(Placement::Absolute(IVec2::new(20, 20))),
			node(Placement::Relative(IVec2::new(-10, 0))),
		],
		wires: vec![wire(2, 0, 0), wire(2, 1, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));
	let after = drawn_after_dragging(&start, &[0, 2], IVec2::new(3, 0), OnContact::Push);
	assert_eq!(after, [before[0] + IVec2::new(3, 0), before[1], before[2] + IVec2::new(3, 0)]);
}

#[test]
fn starting_a_drag_of_layers_below_content_moves_nothing_whatever_the_selection_order() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-8, 3))),
			layer(stacked(0)),
			layer(stacked(0)),
		],
		wires: vec![wire(1, 0, 1), wire(2, 0, 0), wire(3, 2, 0)],
	};
	let start = room_made_below(start, 0, 2);

	for dragged in [[2, 3], [3, 2]] {
		let mut drag = Drag::new(start.clone(), Layout::new(&start), dragged.iter().copied().map(at).collect(), OnContact::Push);
		assert_eq!(drawn(&start, &drag.moved(IVec2::ZERO).1), drawn(&start, &Layout::new(&start)), "dragging {dragged:?}");

		let released = drag.released(IVec2::ZERO);
		let placements = |graph: &Graph| graph.nodes.iter().map(|node| node.placement).collect::<Vec<_>>();
		assert_eq!(placements(&released), placements(&start), "releasing {dragged:?}");
	}
}

#[test]
fn a_dragged_layer_stopping_against_the_layer_above_holds_back_the_rest_of_the_selection() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(0)), layer(Placement::Absolute(IVec2::new(60, 10)))],
		wires: vec![wire(1, 0, 0)],
	};
	assert_eq!(moved_by_dragging(&start, &[1, 2], IVec2::new(0, -1), OnContact::Stop), Vec::<u32>::new());
	assert_eq!(moved_by_dragging(&start, &[1, 2], IVec2::new(0, -1), OnContact::Push), vec![0, 1, 2]);
}

#[test]
fn a_dragged_shared_node_moves_with_its_dragged_reader_as_it_passes_another_reader() {
	let start = Graph {
		nodes: vec![
			node(Placement::Absolute(IVec2::new(30, 10))),
			node(Placement::Absolute(IVec2::new(20, 20))),
			node(Placement::Relative(IVec2::new(-10, 0))),
		],
		wires: vec![wire(2, 0, 0), wire(2, 1, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));
	let offset = IVec2::new(0, 15);
	let after = drawn_after_dragging(&start, &[0, 2], offset, OnContact::Push);
	assert_eq!(after, [before[0] + offset, before[1], before[2] + offset]);
}

#[test]
fn pushing_up_leaves_nodes_shared_with_a_stationary_reader_where_they_are() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(stacked(0)),
			node(CHAINED),
			node(Placement::Relative(IVec2::new(-10, 0))),
			node(Placement::Absolute(IVec2::new(10, 40))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 1, 1), wire(3, 2, 1), wire(3, 4, 0)],
	};
	assert_eq!(moved_by_dragging(&start, &[1], IVec2::new(0, -2), OnContact::Push), vec![0, 1, 2]);
}

#[test]
fn a_plain_node_on_the_bottom_input_of_a_pushed_layer_stays_where_it_is() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(0)), node(Placement::Relative(IVec2::new(0, 6)))],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0)],
	};
	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(0, 2), OnContact::Push), vec![0, 1]);
}

#[test]
fn a_dragged_layer_moves_once_when_another_dragged_reader_becomes_its_owner() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Absolute(IVec2::new(60, 10))),
			layer(Placement::Relative(IVec2::new(-8, 3))),
		],
		wires: vec![wire(2, 0, 1), wire(2, 1, 1)],
	};
	let before = drawn(&start, &Layout::new(&start));
	let offset = IVec2::new(0, -1);
	for on_contact in BOTH_CONTACTS {
		let after = drawn_after_dragging(&start, &[2, 1], offset, on_contact);
		assert_eq!(after, [before[0], before[1] + offset, before[2] + offset], "{on_contact:?}");
	}
}

#[test]
fn a_layer_pushed_down_leaves_a_node_it_shares_with_a_layer_below_it_that_has_room() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			node(Placement::Relative(IVec2::new(0, 3))),
			layer(stacked(4)),
			layer(stacked(6)),
			node(Placement::Relative(IVec2::new(-10, 0))),
		],
		wires: vec![wire(1, 0, 1), wire(2, 0, 0), wire(3, 2, 0), wire(4, 2, 1), wire(4, 3, 1)],
	};
	let before = drawn(&start, &Layout::new(&start));
	let room = before[2].y - (before[1].y + start.nodes[1].size.y);
	let offset = IVec2::new(0, room + 2);

	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(0)], OnContact::Push);
	let (_, dragging) = drag.moved(offset);
	assert_eq!(drawn(&start, &dragging), [before[0] + offset, before[1] + offset, before[2] + IVec2::new(0, 2), before[3], before[4]]);

	let released = Layout::new(&drag.released(offset));
	assert_eq!(drawn(&start, &released), drawn(&start, &dragging));
}

#[test]
fn a_dragged_node_feeding_a_shared_node_a_push_leaves_behind_moves_with_the_drag() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(stacked(0)),
			node(Placement::Relative(IVec2::new(-10, 0))),
			node(Placement::Absolute(IVec2::new(10, 40))),
			node(Placement::Relative(IVec2::new(-10, 0))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 0, 1), wire(2, 3, 0), wire(4, 2, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));

	let offset = IVec2::new(0, -1);
	let after = drawn_after_dragging(&start, &[1, 4], offset, OnContact::Push);
	assert_eq!(after, [before[0] + offset, before[1] + offset, before[2], before[3], before[4] + offset]);
}

#[test]
fn a_node_feeding_a_shared_node_a_push_leaves_behind_stays_with_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(stacked(0)),
			node(Placement::Relative(IVec2::new(-10, 0))),
			node(Placement::Absolute(IVec2::new(100, 40))),
			node(Placement::Relative(IVec2::new(-10, 0))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 0, 1), wire(2, 3, 0), wire(4, 2, 0), wire(4, 1, 1)],
	};
	let offset = IVec2::new(0, -2);
	assert_eq!(moved_by_dragging(&start, &[1], offset, OnContact::Push), vec![0, 1]);

	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(1)], OnContact::Push);
	let (_, dragging) = drag.moved(offset);
	assert_eq!(drawn(&start, &Layout::new(&drag.released(offset))), drawn(&start, &dragging));
}

#[test]
fn a_layer_stacked_in_content_a_push_brings_up_keeps_its_place_in_that_stack() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(stacked(0)),
			layer(stacked(0)),
			layer(Placement::Relative(IVec2::new(-30, 0))),
			layer(stacked(0)),
			node(Placement::Absolute(IVec2::new(100, 60))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0), wire(3, 1, 1), wire(4, 3, 0), wire(4, 2, 1), wire(4, 5, 0)],
	};
	assert_eq!(moved_by_dragging(&start, &[2], IVec2::new(0, -2), OnContact::Push), vec![0, 1, 2, 3, 4]);
}

#[test]
fn a_dragged_group_leaves_a_plain_node_ending_a_stack_in_its_content_that_another_reader_shares() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-20, 0))),
			node(Placement::Relative(IVec2::new(20, 6))),
			layer(stacked(3)),
			node(Placement::Absolute(IVec2::new(60, 40))),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 0, 0), wire(2, 4, 0)],
	};
	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(0, -1), OnContact::Push), vec![0, 1]);
	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(1, 0), OnContact::Push), vec![0, 1, 3]);
}

#[test]
fn a_plain_node_ending_the_stacks_of_two_layers_dragged_sideways_moves_with_them() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-20, 0))),
			node(Placement::Relative(IVec2::new(20, 6))),
			layer(stacked(3)),
			layer(Placement::Absolute(IVec2::new(60, 40))),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 0, 0), wire(2, 4, 0)],
	};
	assert_eq!(moved_by_dragging(&start, &[1, 4], IVec2::new(1, 0), OnContact::Push), vec![1, 2, 4]);
}

#[test]
fn a_node_shared_with_content_going_back_after_a_push_stays_too() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(stacked(0)),
			layer(stacked(0)),
			layer(Placement::Relative(IVec2::new(-10, 0))),
			node(Placement::Absolute(IVec2::new(10, 40))),
			layer(Placement::Relative(IVec2::new(-10, 0))),
			layer(Placement::Relative(IVec2::new(-10, 0))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0), wire(3, 1, 1), wire(3, 4, 0), wire(5, 3, 1), wire(6, 0, 1), wire(6, 5, 1)],
	};
	assert_eq!(moved_by_dragging(&start, &[2], IVec2::new(0, -1), OnContact::Push), vec![0, 1, 2]);

	// Pushed up on its own by a layer stacked below it, that content brings the node it shares with the other pushed layer
	let mut start = start;
	start.nodes.push(layer(stacked(0)));
	start.wires.push(wire(7, 5, 0));
	assert_eq!(moved_by_dragging(&start, &[2, 7], IVec2::new(0, -1), OnContact::Push), vec![0, 1, 2, 5, 6, 7]);
}

#[test]
fn a_dragged_group_leaves_a_plain_node_ending_a_stack_in_its_content_shared_along_with_the_layer_above_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-20, 0))),
			layer(stacked(0)),
			node(Placement::Relative(IVec2::new(20, 3))),
			layer(stacked(3)),
			node(Placement::Absolute(IVec2::new(60, 40))),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 0), wire(3, 2, 0), wire(4, 0, 0), wire(3, 5, 0), wire(2, 5, 1)],
	};
	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(0, -1), OnContact::Push), vec![0, 1, 2]);
}

#[test]
fn a_plain_node_ending_a_stack_two_layers_down_pushes_neither_layer_it_stays_put_under() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(0, 10))),
			layer(stacked(0)),
			node(Placement::Relative(IVec2::new(-20, 14))),
			node(Placement::Relative(IVec2::new(-20, 3))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0), wire(3, 0, 1), wire(4, 2, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));
	assert_eq!(before[4].y, before[3].y + 2, "fixture is wrong");

	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(0, 1), OnContact::Push), vec![0, 3]);
}

#[test]
fn a_layer_overlapping_content_of_the_layer_above_moves_up_through_its_room_without_meeting_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			node(CHAINED),
			tall_node(Placement::Relative(IVec2::new(0, 6)), 3),
			layer(stacked(2)),
			node(CHAINED),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 1), wire(3, 0, 0), wire(4, 3, 1)],
	};
	for on_contact in BOTH_CONTACTS {
		assert_eq!(moved_by_dragging(&start, &[3], IVec2::new(0, -1), on_contact), vec![3, 4], "{on_contact:?}");
	}
}

#[test]
fn a_layer_moving_up_leaves_out_the_stack_below_it_from_its_room() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			node(CHAINED),
			tall_node(Placement::Relative(IVec2::new(0, 3)), 6),
			layer(stacked(4)),
			layer(stacked(0)),
			node(CHAINED),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 1), wire(3, 0, 0), wire(4, 3, 0), wire(5, 4, 1)],
	};
	for on_contact in BOTH_CONTACTS {
		assert_eq!(moved_by_dragging(&start, &[3], IVec2::new(0, -1), on_contact), vec![3], "{on_contact:?}");
	}
}

#[test]
fn a_node_ending_the_stack_below_takes_no_room_from_the_layer_it_feeds() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(0, 10))),
			node(Placement::Relative(IVec2::new(-20, 11))),
			node(Placement::Relative(IVec2::new(-20, 3))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 0, 1), wire(3, 1, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));
	assert_eq!(before[3].y, before[2].y + 2, "fixture is wrong");

	let offset = IVec2::new(0, 1);
	let after = drawn_after_dragging(&start, &[0], offset, OnContact::Push);
	assert_eq!(after, [before[0] + offset, before[1], before[2] + offset, before[3]]);
}

#[test]
fn a_layer_pushed_up_leaves_the_shared_nodes_it_owns_where_they_are() {
	for shared in [node(Placement::Relative(IVec2::new(-10, 0))), layer(Placement::Relative(IVec2::new(-10, 0)))] {
		let start = Graph {
			nodes: vec![
				layer(Placement::Absolute(IVec2::new(30, 10))),
				layer(stacked(0)),
				layer(stacked(0)),
				shared,
				node(Placement::Absolute(IVec2::new(10, 40))),
			],
			wires: vec![wire(1, 0, 0), wire(2, 1, 0), wire(3, 1, 1), wire(3, 4, 0)],
		};
		assert_eq!(moved_by_dragging(&start, &[2], IVec2::new(0, -1), OnContact::Push), vec![0, 1, 2], "{:?}", shared.kind);
	}
}

#[test]
fn a_node_feeding_only_pushed_layers_moves_up_with_them() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(stacked(0)),
			layer(stacked(0)),
			layer(stacked(0)),
			node(CHAINED),
			node(CHAINED),
			node(Placement::Relative(IVec2::new(-10, 0))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0), wire(3, 2, 0), wire(4, 0, 1), wire(5, 2, 1), wire(6, 4, 1), wire(6, 5, 1)],
	};
	assert_eq!(moved_by_dragging(&start, &[1, 3], IVec2::new(0, -1), OnContact::Push), vec![0, 1, 2, 3, 4, 5, 6]);
}

#[test]
fn releasing_a_layer_pushed_up_under_shared_content_leaves_it_where_the_drag_drew_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-8, 3))),
			node(Placement::Absolute(IVec2::new(50, 30))),
			layer(stacked(0)),
		],
		wires: vec![wire(1, 0, 1), wire(1, 2, 0), wire(3, 0, 0)],
	};

	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(3)], OnContact::Push);
	let (_, dragging) = drag.moved(IVec2::new(0, -1));
	let released = Layout::new(&drag.released(IVec2::new(0, -1)));
	assert_eq!(drawn(&start, &released), drawn(&start, &dragging));
}

#[test]
fn releasing_a_layer_pushed_up_under_shared_content_it_reads_leaves_it_where_the_drag_drew_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-8, 3))),
			node(Placement::Absolute(IVec2::new(50, 30))),
			layer(stacked(0)),
		],
		wires: vec![wire(1, 0, 1), wire(1, 2, 0), wire(2, 3, 0), wire(3, 0, 0)],
	};

	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(3)], OnContact::Push);
	let (_, dragging) = drag.moved(IVec2::new(0, -1));
	let released = Layout::new(&drag.released(IVec2::new(0, -1)));
	assert_eq!(drawn(&start, &released), drawn(&start, &dragging));
}

#[test]
fn releasing_a_layer_pushed_up_under_shared_content_stacked_into_it_leaves_it_where_the_drag_drew_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(-8, 3))),
			layer(Placement::Absolute(IVec2::new(50, 30))),
			layer(stacked(0)),
		],
		wires: vec![wire(1, 0, 1), wire(1, 2, 0), wire(2, 3, 0), wire(3, 0, 0)],
	};

	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(3)], OnContact::Push);
	let (_, dragging) = drag.moved(IVec2::new(0, -1));
	let released = Layout::new(&drag.released(IVec2::new(0, -1)));
	assert_eq!(drawn(&start, &released), drawn(&start, &dragging));
}

#[test]
fn releasing_a_layer_pushed_up_under_shared_content_owned_through_a_shared_node_leaves_it_where_the_drag_drew_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(0, 3))),
			node(Placement::Absolute(IVec2::new(50, 30))),
			layer(stacked(0)),
			node(Placement::Relative(IVec2::new(-8, 0))),
			node(Placement::Absolute(IVec2::new(60, 40))),
		],
		wires: vec![wire(4, 0, 1), wire(4, 5, 0), wire(1, 4, 0), wire(1, 2, 0), wire(2, 3, 0), wire(3, 0, 0)],
	};

	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(3)], OnContact::Push);
	let (_, dragging) = drag.moved(IVec2::new(0, -1));
	let released = Layout::new(&drag.released(IVec2::new(0, -1)));
	assert_eq!(drawn(&start, &released), drawn(&start, &dragging));
}

#[test]
fn a_kept_layer_is_only_pushed_by_the_layer_owning_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(stacked(0)),
			layer(Placement::Relative(IVec2::new(0, 10))),
			layer(Placement::Absolute(IVec2::new(30, 60))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 1, 1), wire(2, 3, 0)],
	};
	assert_eq!(moved_by_dragging(&start, &[1], IVec2::new(0, 8), OnContact::Push), vec![1]);
}

#[test]
fn a_layer_the_pushed_layer_above_takes_over_keeps_its_room() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(stacked(2)),
			layer(stacked(10)),
			node(Placement::Relative(IVec2::new(20, 4))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0), wire(3, 0, 1), wire(2, 3, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));

	let after = drawn_after_dragging(&start, &[0], IVec2::new(0, 3), OnContact::Push);
	assert_eq!(after[2], before[2]);
}

#[test]
fn releasing_a_layer_pushed_up_under_shared_content_read_beside_a_cycle_leaves_it_where_the_drag_drew_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(0, 3))),
			node(Placement::Absolute(IVec2::new(50, 30))),
			layer(stacked(0)),
			node(Placement::Relative(IVec2::new(-8, 0))),
			node(Placement::Absolute(IVec2::new(60, 40))),
		],
		wires: vec![wire(4, 0, 1), wire(4, 5, 0), wire(1, 4, 0), wire(1, 2, 0), wire(2, 3, 0), wire(3, 0, 0), wire(5, 5, 0)],
	};
	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(3)], OnContact::Push);
	let (_, dragging) = drag.moved(IVec2::new(0, -1));
	let released = Layout::new(&drag.released(IVec2::new(0, -1)));
	assert_eq!(drawn(&start, &released), drawn(&start, &dragging));
}

#[test]
fn layers_dragged_through_a_stack_they_feed_leave_its_layers_where_they_are() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(stacked(1)),
			layer(stacked(4)),
			layer(Placement::Relative(IVec2::new(-20, 1))),
			layer(Placement::Relative(IVec2::new(-20, 16))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0), wire(3, 1, 1), wire(4, 0, 1), wire(4, 2, 1)],
	};
	for on_contact in BOTH_CONTACTS {
		for rows in 1..=16 {
			let offset = IVec2::new(20, -rows);
			assert_eq!(
				moved_by_dragging(&start, &[4], offset, on_contact),
				vec![4],
				"dragging the shared layer by {offset} with {on_contact:?}"
			);
		}
		for rows in 1..=10 {
			let offset = IVec2::new(20, rows);
			assert_eq!(moved_by_dragging(&start, &[3], offset, on_contact), vec![3], "dragging the content by {offset} with {on_contact:?}");
		}
	}
}

#[test]
fn a_layer_in_the_gap_above_the_content_of_the_layer_it_is_stacked_below_stays_as_that_layer_is_dragged() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(Placement::Relative(IVec2::new(-8, 6))), layer(stacked(0))],
		wires: vec![wire(1, 0, 1), wire(2, 0, 0)],
	};
	for (on_contact, moved) in [(OnContact::Push, vec![0, 1]), (OnContact::Stop, vec![0])] {
		for rows in 1..=3 {
			assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(0, -rows), on_contact), moved, "dragging up {rows} with {on_contact:?}");
		}
	}
}

#[test]
fn a_layer_in_the_gap_above_the_content_of_the_layer_it_is_stacked_below_is_pushed_once_that_layer_comes_down_onto_it() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(Placement::Relative(IVec2::new(-8, 6))), layer(stacked(0))],
		wires: vec![wire(1, 0, 1), wire(2, 0, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));
	for rows in 1..=3 {
		let after = drawn_after_dragging(&start, &[0], IVec2::new(0, rows), OnContact::Push);
		assert_eq!(after[2], before[2] + IVec2::new(0, rows), "dragging down {rows}");
	}
}

#[test]
fn a_layer_in_the_gap_above_the_content_of_the_layer_it_is_stacked_below_waits_for_that_layer_to_come_down_onto_it() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(Placement::Relative(IVec2::new(0, 12))), layer(stacked(3))],
		wires: vec![wire(1, 0, 1), wire(2, 0, 0)],
	};
	for (on_contact, moved) in [(OnContact::Push, vec![0, 1]), (OnContact::Stop, vec![0])] {
		assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(0, 1), on_contact), moved, "{on_contact:?}");
	}
}

#[test]
fn nested_groups_dragged_down_together_push_the_layer_below_the_outer_one_as_their_content_comes_onto_it() {
	let start = Graph {
		nodes: vec![
			layer(Placement::Absolute(IVec2::new(30, 10))),
			layer(Placement::Relative(IVec2::new(0, 3))),
			layer(Placement::Relative(IVec2::new(0, 3))),
			layer(stacked(0)),
			layer(stacked(6)),
		],
		wires: vec![wire(1, 0, 1), wire(2, 1, 1), wire(3, 1, 0), wire(4, 0, 0)],
	};
	let before = drawn(&start, &Layout::new(&start));
	let after = drawn_after_dragging(&start, &[0, 1], IVec2::new(0, 3), OnContact::Push);

	assert_eq!(after[4], before[4] + IVec2::new(0, 3));
	assert!(after[4].y > after[2].y + LAYER_HEIGHT, "The layer below the outer group should clear the inner group's content");
}

#[test]
fn a_layer_with_content_above_it_waits_for_the_layer_it_is_stacked_below_to_come_down_onto_it() {
	let start = Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(9)), layer(Placement::Relative(IVec2::new(0, -6)))],
		wires: vec![wire(1, 0, 0), wire(2, 1, 1)],
	};
	assert_eq!(moved_by_dragging(&start, &[0], IVec2::new(0, 1), OnContact::Push), vec![0]);
}
