use crate::connections::Connections;
use crate::forest::Forest;
use crate::per_node::PerNode;
use crate::stored_at::with_nodes_stored_at;
use crate::{Clearing, Graph, Layout, NodeIndex};
use glam::IVec2;

/// The graph with the stacks below `layers`, and below each layer holding those in its content, stored pushed down past the content above them.
/// Where stacks are drawn as stored rather than fitted, inserting a layer into one calls for this to make room for it.
/// Each stack moves down whole, keeping its gaps and any overlaps within it.
#[must_use]
pub fn with_room_made_below(graph: &Graph, layers: &[NodeIndex]) -> Graph {
	let connections = Connections::new(graph);
	let forest = Forest::grow(graph, &connections);

	// What grew is the given layers and each layer up from them holding their stack in its content, rather than the layers above them in a stack.
	// The walk ends at a shared node, which takes no room in what owns it.
	let mut grown = PerNode::filled(graph, false);
	for layer in layers {
		grown[*layer] = true;
		let mut node = *layer;
		while !forest.shared[node]
			&& let Some(owner) = forest.owner(node)
		{
			if !forest.feeds_stack(graph, node) {
				grown[owner] = true;
			}
			node = owner;
		}
	}

	// The layer stacked right below what grew clears it, carrying the rest of its stack down as it is
	let mut cleared = graph.clone();
	for node in graph.node_indices() {
		if let Some(owner) = forest.owner(node)
			&& graph[node].is_layer()
			&& forest.feeds_stack(graph, node)
		{
			cleared[node].clears_above = grown[owner].then_some(Clearing::PastAll);
		}
	}

	let layout = Layout::new(&cleared);
	for (node, stored) in cleared.node_indices().zip(&mut cleared.nodes) {
		stored.placement = stored.placement.shifted(layout.elongations[node]);
		stored.clears_above = None;
	}

	// A shared node a stack carried down goes back to where it was drawn, along with what it owns, unless only what moved reads it
	let drawn_before = Layout::new(graph);
	let moved = PerNode::from_fn(graph, |node| layout.positions[node] != drawn_before.positions[node]);
	let mut held = PerNode::filled(graph, false);
	let mut going_back = PerNode::filled(graph, false);
	for node in &forest.order {
		let owner_going_back = forest.owner(*node).is_some_and(|owner| going_back[owner]);
		let read_by_what_stays = connections.readers(graph, *node).any(|wire| !moved[wire.target] || going_back[wire.target]);
		held[*node] = !owner_going_back && forest.shared[*node] && moved[*node] && read_by_what_stays;
		going_back[*node] = owner_going_back || held[*node];
	}

	// Each goes back against the stored graph, since storing the push can change which reader owns it
	let going_back: Vec<(NodeIndex, IVec2)> = graph.node_indices().filter(|node| held[*node]).map(|node| (node, drawn_before.positions[node])).collect();
	with_nodes_stored_at(&cleared, &going_back)
}
