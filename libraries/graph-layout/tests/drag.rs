mod common;

use common::{CHAINED, at, layer, node, stacked, wire};
use glam::IVec2;
use graph_layout::{Drag, Graph, Layout, OnContact, Placement};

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
fn a_dragged_layer_carries_the_trees_its_chain_reads() {
	let graph = artboard_holding_a_layer_with_a_chain_reading_a_tree_of_its_own();

	assert_eq!(moved_by_dragging(&graph, &[2], IVec2::new(0, 3), OnContact::Push), vec![2, 3, 4, 5]);
	assert_eq!(moved_by_dragging(&graph, &[2], IVec2::new(5, 0), OnContact::Push), vec![1, 2, 3, 4, 5]);
}
