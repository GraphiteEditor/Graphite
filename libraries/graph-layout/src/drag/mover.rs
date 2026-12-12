use super::stack::Stack;
use crate::connections::WiresByNode;
use crate::per_node::PerNode;
use crate::{Clearing, Graph, Layout, NodeIndex, Placement};
use glam::IVec2;

pub(super) struct Mover {
	pub(super) graph: Graph,
	pub(super) readers: WiresByNode,
	pub(super) inputs: WiresByNode,
	layout: Option<Layout>,
}

impl Mover {
	pub(super) fn new(graph: Graph, layout: Option<Layout>) -> Self {
		let readers = WiresByNode::readers(&graph);
		let inputs = WiresByNode::inputs(&graph);
		Self { graph, readers, inputs, layout }
	}

	pub(super) fn into_graph(self) -> Graph {
		self.graph
	}

	pub(super) fn into_graph_and_layout(self) -> (Graph, Layout) {
		let layout = self.layout.unwrap_or_else(|| Layout::new(&self.graph));
		(self.graph, layout)
	}

	pub(super) fn layout(&mut self) -> &Layout {
		self.layout.get_or_insert_with(|| Layout::new(&self.graph))
	}

	pub(super) fn parts(&mut self) -> (&Graph, &WiresByNode, &Layout) {
		let layout = self.layout.get_or_insert_with(|| Layout::new(&self.graph));
		(&self.graph, &self.readers, layout)
	}

	pub(super) fn stack_and_layout(&mut self) -> (Stack<'_>, &Layout) {
		let layout = self.layout.get_or_insert_with(|| Layout::new(&self.graph));
		let stack = Stack {
			graph: &self.graph,
			readers: &self.readers,
			inputs: &self.inputs,
		};
		(stack, layout)
	}

	pub(super) fn position(&mut self, node: NodeIndex) -> IVec2 {
		self.layout().positions[node]
	}

	pub(super) fn set_placement(&mut self, node: NodeIndex, placement: Placement) {
		if self.graph[node].placement != placement {
			self.graph[node].placement = placement;
			self.layout = None;
		}
	}

	/// Marks `nodes` as held, keeping everything drawn where it was although held nodes and the nodes carrying them stop being fitted.
	pub(super) fn hold(&mut self, nodes: &[NodeIndex]) {
		let newly_held: Vec<NodeIndex> = nodes.iter().copied().filter(|node| !self.graph[*node].held).collect();
		if newly_held.is_empty() {
			return;
		}

		// Each owner up from a held node carries it, and is visited once however many held nodes it carries, so this is O(n)
		let ranks = self.readers_first_ranks();
		let mut is_carrier_or_held = PerNode::filled(&self.graph, false);
		let layout = self.layout();
		for node in &newly_held {
			is_carrier_or_held[*node] = true;
		}
		let mut carriers = Vec::new();
		for node in &newly_held {
			for owner in layout.owner_chain(*node) {
				if std::mem::replace(&mut is_carrier_or_held[owner], true) {
					break;
				}
				carriers.push(owner);
			}
		}
		// Readers are placed back first, so a node placed relative to one placed later isn't moved again
		let mut affected: Vec<NodeIndex> = carriers.into_iter().chain(newly_held.iter().copied()).collect();
		affected.sort_by_key(|node| ranks[*node]);
		let drawn_before: Vec<(NodeIndex, IVec2)> = affected.iter().map(|node| (*node, layout.positions[*node])).collect();
		let holding_moves_something = affected.iter().any(|node| layout.elongations[*node] != IVec2::ZERO);

		for node in &newly_held {
			self.graph[*node].held = true;
		}
		if holding_moves_something {
			self.layout = None;
			for (node, position) in drawn_before {
				self.keep_drawn_at(node, position);
			}
		}
	}

	/// Marks the layers stacked below `layers`, directly or through other such layers, to be pushed down once the layers above come down onto them.
	/// A layer already overlapping what is above it keeps that overlap, pushed only by what comes down further. A layer the graph already fits is left as it is.
	pub(super) fn clear_below(&mut self, layers: &[NodeIndex]) {
		let (stack, layout) = self.stack_and_layout();
		let mut marked = PerNode::filled(stack.graph, false);
		let mut stacked_below = Vec::new();
		for layer in layers {
			let mut above = *layer;
			while let Some(below) = stack.stacked_below(layout, above)
				&& !std::mem::replace(&mut marked[below], true)
			{
				if stack.graph[below].clears_above.is_none() {
					stacked_below.push(below);
				}
				above = below;
			}
		}
		if stacked_below.is_empty() {
			return;
		}

		// Measured with nothing moving, each layer keeps the overlap it starts the drag with
		for node in &stacked_below {
			self.graph[*node].clears_above = Some(Clearing::OnContact(u32::MAX));
		}
		self.layout = None;
		let overlaps: Vec<u32> = stacked_below.iter().map(|node| self.layout().clearances[*node].unsigned_abs()).collect();
		for (node, overlap) in stacked_below.into_iter().zip(overlaps) {
			self.graph[node].clears_above = Some(Clearing::OnContact(overlap));
		}
		self.layout = None;
	}

	pub(super) fn place_at(&mut self, node: NodeIndex, position: IVec2) {
		if self.readers.count(node) == 0 {
			self.set_placement(node, Placement::Absolute(position));
			return;
		}

		if !matches!(self.graph[node].placement, Placement::Relative(_)) {
			self.set_placement(node, Placement::Relative(IVec2::ZERO));
		}
		let anchor = self.layout().anchors[node];
		self.set_placement(node, Placement::Relative(position - anchor));
	}

	fn keep_drawn_at(&mut self, node: NodeIndex, position: IVec2) {
		if self.position(node) != position {
			self.place_at(node, position);
		}
	}

	/// Ranks the nodes so each comes before the nodes feeding it, with nodes on a cycle last. O(n + w) for n nodes and w wires.
	pub(super) fn readers_first_ranks(&self) -> PerNode<u32> {
		let mut readers_left = PerNode::from_fn(&self.graph, |node| self.readers.count(node));
		let mut ready: Vec<NodeIndex> = self.graph.node_indices().filter(|node| readers_left[*node] == 0).collect();
		let mut ranks = PerNode::filled(&self.graph, u32::MAX);
		let mut next_rank = 0;
		while let Some(node) = ready.pop() {
			ranks[node] = next_rank;
			next_rank += 1;
			for wire in self.inputs.of(&self.graph, node) {
				readers_left[wire.source] -= 1;
				if readers_left[wire.source] == 0 {
					ready.push(wire.source);
				}
			}
		}
		ranks
	}
}
