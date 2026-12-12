mod common;

use common::{at, node, wire};
use glam::IVec2;
use graph_layout::{Graph, Layout, Placement, with_nodes_stored_at};

/// A root reading a node that reads another, each placed one chain width left of its reader.
fn three_in_a_row() -> Graph {
	Graph {
		nodes: vec![
			node(Placement::Absolute(IVec2::new(20, 0))),
			node(Placement::Relative(IVec2::new(-7, 0))),
			node(Placement::Relative(IVec2::new(-7, 0))),
		],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0)],
	}
}

fn drawn(graph: &Graph) -> Vec<IVec2> {
	let layout = Layout::new(graph);
	(0..u32::try_from(graph.nodes.len()).unwrap_or_default()).map(|index| layout.node(at(index)).position).collect()
}

#[test]
fn storing_a_node_carries_what_is_placed_relative_to_it() {
	let stored = with_nodes_stored_at(&three_in_a_row(), &[(at(1), IVec2::new(10, 5))]);

	assert_eq!(drawn(&stored), vec![IVec2::new(20, 0), IVec2::new(10, 5), IVec2::new(3, 5)]);
	assert_eq!(stored.nodes[2].placement, Placement::Relative(IVec2::new(-7, 0)));
}

#[test]
fn each_node_is_stored_against_where_its_readers_end_up_in_any_order() {
	let targets = [(at(2), IVec2::new(0, 9)), (at(1), IVec2::new(10, 5))];

	let stored = with_nodes_stored_at(&three_in_a_row(), &targets);

	assert_eq!(drawn(&stored), vec![IVec2::new(20, 0), IVec2::new(10, 5), IVec2::new(0, 9)]);
}

#[test]
fn a_node_stored_above_another_reader_owns_what_both_read() {
	// Node 3 is read by nodes 1 and 2 and owned by node 2, the higher of them, until node 1 is stored above it
	let start = Graph {
		nodes: vec![
			node(Placement::Absolute(IVec2::new(30, 0))),
			node(Placement::Relative(IVec2::new(-7, 10))),
			node(Placement::Absolute(IVec2::new(23, 4))),
			node(Placement::Relative(IVec2::new(-7, 0))),
		],
		wires: vec![wire(1, 0, 0), wire(3, 1, 0), wire(3, 2, 0)],
	};
	let before = Layout::new(&start);
	assert_eq!(before.node(at(3)).owner, Some(at(2)));

	let stored = with_nodes_stored_at(&start, &[(at(1), IVec2::new(23, -5)), (at(3), before.node(at(3)).position)]);
	let after = Layout::new(&stored);

	assert_eq!(after.node(at(3)).owner, Some(at(1)));
	assert_eq!(after.node(at(1)).position, IVec2::new(23, -5));
	assert_eq!(after.node(at(3)).position, before.node(at(3)).position);
}

#[test]
fn a_node_nothing_reads_is_stored_where_it_is_put() {
	let start = Graph {
		nodes: vec![node(Placement::Relative(IVec2::new(5, 5)))],
		wires: Vec::new(),
	};

	let stored = with_nodes_stored_at(&start, &[(at(0), IVec2::new(1, 2))]);

	assert_eq!(stored.nodes[0].placement, Placement::Absolute(IVec2::new(1, 2)));
}

#[test]
fn an_absolute_node_with_a_reader_is_stored_relative_to_it() {
	let start = Graph {
		nodes: vec![node(Placement::Absolute(IVec2::new(20, 0))), node(Placement::Absolute(IVec2::new(3, 3)))],
		wires: vec![wire(1, 0, 0)],
	};

	let stored = with_nodes_stored_at(&start, &[(at(1), IVec2::new(13, 0))]);

	assert_eq!(stored.nodes[1].placement, Placement::Relative(IVec2::new(-7, 0)));
	assert_eq!(drawn(&stored)[1], IVec2::new(13, 0));
}
