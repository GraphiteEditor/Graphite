use super::stack::Stack;
use super::{DragStyle, OnContact};
use crate::connections::WiresByNode;
use crate::per_node::PerNode;
use crate::{Graph, Layout, NodeIndex, Placement, Wire};
use glam::IVec2;
use std::mem;

/// What the nodes upstream of the dragged ones do, depending on the direction the drag moves them.
#[derive(Clone, Debug)]
pub(super) struct UpstreamOfDragged {
	moving_up_or_down: Upstream,
	moving_sideways: Upstream,
}

#[derive(Clone, Debug)]
pub(super) struct Upstream {
	/// Nodes that stay where they are drawn while what reads them moves.
	pub(super) kept: PerNode<bool>,
	/// Nodes starting a tree of their own that move along with what they feed.
	pub(super) carried: PerNode<bool>,
	/// The layers that move, which push the layers stacked below them only once out of room.
	moving_layers: Vec<NodeIndex>,
}

impl UpstreamOfDragged {
	/// A dragged node moves alone, unless the style has it bring the nodes feeding only it. A dragged layer brings those, or only its chain when dragged
	/// by its grip (stopping on contact), and leaves the layers stacked below it unless moving sideways, which moves its whole stack.
	pub(super) fn new(graph: &Graph, start_layout: &Layout, dragged: &[NodeIndex], style: DragStyle) -> Self {
		let DragStyle { on_contact, nodes_bring_upstream } = style;
		let inputs = WiresByNode::inputs(graph);
		let readers = WiresByNode::readers(graph);
		let stack = Stack {
			graph,
			readers: &readers,
			inputs: &inputs,
		};

		let stack_tops: Vec<NodeIndex> = dragged.iter().map(|node| stack.top(*node)).collect();
		let only_chains = (on_contact == OnContact::Stop).then_some(&start_layout.chain_layers);
		Self {
			moving_up_or_down: Upstream::new(graph, &inputs, &readers, dragged, |wire| !graph.feeds_stack(wire), nodes_bring_upstream, only_chains),
			moving_sideways: Upstream::new(graph, &inputs, &readers, &stack_tops, |_| true, nodes_bring_upstream, only_chains),
		}
	}

	pub(super) fn moving_by(&self, shift: IVec2) -> &Upstream {
		if shift.x == 0 { &self.moving_up_or_down } else { &self.moving_sideways }
	}
}

impl Upstream {
	/// `brought_through` picks the wires into a moving layer, or any moving node with `nodes_bring_upstream`, that bring along the nodes feeding them.
	/// With `only_chains`, the layer whose chain each node is drawn in, they bring only the layers stacked below them and the chains of all those layers.
	fn new(
		graph: &Graph,
		inputs: &WiresByNode,
		readers: &WiresByNode,
		moving: &[NodeIndex],
		brought_through: impl Fn(&Wire) -> bool,
		nodes_bring_upstream: bool,
		only_chains: Option<&PerNode<Option<NodeIndex>>>,
	) -> Self {
		let mut is_moving = PerNode::filled(graph, false);
		for node in moving {
			is_moving[*node] = true;
		}

		let mut upstream = PerNode::filled(graph, false);
		let mut brought = PerNode::filled(graph, false);
		for node in moving {
			for wire in inputs.of(graph, *node) {
				mark_upstream(graph, inputs, wire.source, &mut upstream);
				if (graph[*node].is_layer() || nodes_bring_upstream) && brought_through(wire) {
					mark_upstream(graph, inputs, wire.source, &mut brought);
				}
			}
		}

		// Those layers and their chains move outright, however else they are read, and nothing else feeding them comes along
		if let Some(chain_layers) = only_chains {
			let stacked_in_place = |wire: &&Wire| graph.feeds_stack(wire) && brought_through(wire) && graph[wire.source].is_layer() && matches!(graph[wire.source].placement, Placement::Relative(_));
			for node in moving {
				let mut above = *node;
				while let Some(wire) = inputs.of(graph, above).find(stacked_in_place)
					&& !mem::replace(&mut is_moving[wire.source], true)
				{
					above = wire.source;
				}
			}
			let bringing_chains = is_moving.clone();
			for node in graph.node_indices() {
				is_moving[node] |= chain_layers[node].is_some_and(|layer| bringing_chains[layer]);
			}
			brought = PerNode::filled(graph, false);
		}

		let sole_dependents = sole_dependents(graph, readers, inputs, &is_moving, brought);
		let kept = PerNode::from_fn(graph, |node| upstream[node] && !is_moving[node] && !sole_dependents[node]);
		Self {
			carried: PerNode::from_fn(graph, |node| sole_dependents[node] && !is_moving[node] && matches!(graph[node].placement, Placement::Absolute(_))),
			kept,
			moving_layers: moving.iter().copied().filter(|node| graph[*node].is_layer()).collect(),
		}
	}

	/// The layers stacked below a moving layer as `owners` lay them out, directly or through other such layers, which use up their own room before being pushed,
	/// and any node that isn't a layer ending such a stack, which stays where it is.
	pub(super) fn stacked_below(&self, graph: &Graph, inputs: &WiresByNode, owners: &PerNode<Option<NodeIndex>>) -> PerNode<bool> {
		let source_below = |layer: NodeIndex| inputs.of(graph, layer).find(|wire| graph.feeds_stack(wire)).map(|wire| wire.source);

		let mut stacked_below = PerNode::filled(graph, false);
		for node in &self.moving_layers {
			let mut layer = *node;
			while let Some(below) = source_below(layer).filter(|below| owners[*below] == Some(layer)) {
				// A node that isn't a layer ends the stack, staying where it is without being pushed
				if mem::replace(&mut stacked_below[below], true) || !graph[below].is_layer() {
					break;
				}
				layer = below;
			}
		}
		stacked_below
	}
}

/// Narrows `candidates` to the nodes feeding nothing but moving nodes and each other. O(n + w), since dropping a node that isn't moving makes every candidate feeding it feed elsewhere too.
pub(super) fn sole_dependents(graph: &Graph, readers: &WiresByNode, inputs: &WiresByNode, is_moving: &PerNode<bool>, mut candidates: PerNode<bool>) -> PerNode<bool> {
	let mut feeding_elsewhere: Vec<NodeIndex> = candidates
		.indices()
		.filter(|node| candidates[*node] && readers.of(graph, *node).any(|wire| !is_moving[wire.target] && !candidates[wire.target]))
		.collect();
	while let Some(node) = feeding_elsewhere.pop() {
		if mem::replace(&mut candidates[node], false) && !is_moving[node] {
			feeding_elsewhere.extend(inputs.of(graph, node).map(|wire| wire.source).filter(|source| candidates[*source]));
		}
	}
	candidates
}

fn mark_upstream(graph: &Graph, inputs: &WiresByNode, node: NodeIndex, upstream: &mut PerNode<bool>) {
	let mut to_visit = vec![node];
	while let Some(node) = to_visit.pop() {
		if !mem::replace(&mut upstream[node], true) {
			to_visit.extend(inputs.of(graph, node).map(|wire| wire.source));
		}
	}
}
