//! Graphs whose layers are all fitted clear of what is above them every time they are laid out, as the editor lays them out.

mod common;

use common::{CHAINED, at, layer, node, stacked, tall_node, wire};
use glam::IVec2;
use graph_layout::{Clearing, Drag, DragStyle, Graph, Layout, NodeKind, OnContact, Placement};

fn fitted(mut graph: Graph) -> Graph {
	for node in &mut graph.nodes {
		if node.kind == NodeKind::Layer {
			node.clears_above = Some(Clearing::OnContact(0));
		}
	}
	graph
}

fn unfitted(mut graph: Graph) -> Graph {
	for node in &mut graph.nodes {
		node.clears_above = None;
	}
	graph
}

fn drawn(graph: &Graph) -> Vec<IVec2> {
	let layout = Layout::new(graph);
	(0..graph.nodes.len() as u32).map(|index| layout.node(at(index)).position).collect()
}

/// A layer whose chain holds a node `rows` tall, with a layer stacked right below it that has a chain of its own.
fn tall_content_above_a_stacked_layer(rows: i32) -> Graph {
	fitted(Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), tall_node(CHAINED, rows), layer(stacked(0)), node(CHAINED)],
		wires: vec![wire(1, 0, 1), wire(2, 0, 0), wire(3, 2, 1)],
	})
}

fn closed_up_stack() -> Graph {
	fitted(Graph {
		nodes: vec![layer(Placement::Absolute(IVec2::new(30, 10))), layer(stacked(0)), layer(stacked(0))],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0)],
	})
}

#[test]
fn a_stacked_layer_is_drawn_clear_of_the_content_above_it_without_storing_a_push() {
	let graph = tall_content_above_a_stacked_layer(8);
	let content_bottom = drawn(&graph)[1].y + graph.nodes[1].size.y;

	assert!(drawn(&graph)[2].y >= content_bottom, "the stacked layer should be drawn below the content");
	assert!(drawn(&unfitted(graph.clone()))[2].y < content_bottom, "fixture is wrong: the stacked layer should overlap as stored");
}

#[test]
fn a_stacked_layer_rises_back_once_the_content_above_it_shrinks() {
	let tall = drawn(&tall_content_above_a_stacked_layer(8));
	let short = drawn(&tall_content_above_a_stacked_layer(1));

	assert!(short[2].y < tall[2].y);
}

#[test]
fn releasing_a_drag_that_pushed_a_layer_stores_where_it_was_rather_than_the_push() {
	let start = closed_up_stack();
	let mut drag = Drag::new(start.clone(), Layout::new(&start), vec![at(1)], OnContact::Push);
	let (_, dragging_layout) = drag.moved(IVec2::new(0, 2));
	let released = drag.released(IVec2::new(0, 2));

	let drawn_while_dragging: Vec<IVec2> = (0..3).map(|index| dragging_layout.node(at(index)).position).collect();
	assert_eq!(drawn(&released), drawn_while_dragging, "releasing should draw everything where the drag did");
	assert!(drawn_while_dragging[2].y > drawn(&start)[2].y, "fixture is wrong: the layer below should be pushed");

	assert_eq!(released.nodes[2].clears_above, Some(Clearing::OnContact(0)), "the pushed layer should stay fitted");
	assert_eq!(drawn(&unfitted(released))[2], drawn(&start)[2], "the pushed layer should be stored where it was before the push");
}

#[test]
fn a_dragged_node_brings_the_nodes_feeding_only_it_when_asked() {
	let start = Graph {
		nodes: vec![node(Placement::Absolute(IVec2::new(30, 10))), node(CHAINED), node(CHAINED)],
		wires: vec![wire(1, 0, 0), wire(2, 1, 0)],
	};
	let shift = IVec2::new(4, 3);
	let dragged_by = |nodes_bring_upstream: bool| {
		let style = DragStyle {
			on_contact: OnContact::Push,
			nodes_bring_upstream,
		};
		drawn(&Drag::new(start.clone(), Layout::new(&start), vec![at(0)], style).released(shift))
	};

	let before = drawn(&start);
	assert_eq!(dragged_by(true), before.iter().map(|position| *position + shift).collect::<Vec<_>>());
	assert_eq!(&dragged_by(false)[1..], &before[1..]);
}
