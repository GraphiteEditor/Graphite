use super::mover::Mover;
use crate::connections::{Connections, WiresByNode};
use crate::forest::Forest;
use crate::graph::LAYER_BOTTOM_GAP;
use crate::per_node::PerNode;
use crate::{Graph, NodeIndex, Placement};
use glam::IVec2;

pub(super) struct Snapshot {
	pub(super) positions: PerNode<IVec2>,
	/// Where each node is drawn, less the push of a layer every layout fits clear, which a node staying where it was keeps out of where it is stored.
	pub(super) unpushed: PerNode<IVec2>,
	pub(super) owners: PerNode<Option<NodeIndex>>,
	pub(super) shared: PerNode<bool>,
}

/// Where a node is to end up once a drag step has moved the nodes it moves.
#[derive(Clone, Copy, Debug)]
pub(super) enum Want {
	/// At this position, where the step moved it.
	At(IVec2),
	/// As far from where it was drawn as this dragged node carrying it moved.
	WithCarrier(NodeIndex),
	/// As far from where it was drawn as its owner moved if that owner is kept, or else where it was drawn.
	WithOwnerIfKept,
	/// Where it was drawn, unless it is a layer and the layer above it pushes it down.
	WhereItWas,
	/// As far from where it was drawn as the first of its readers that moved.
	WithReaders,
}

pub(super) struct Settling<'a> {
	pub(super) before: &'a Snapshot,
	pub(super) wants: PerNode<Option<Want>>,
	pub(super) kept: &'a PerNode<bool>,
}

impl Mover {
	pub(super) fn snapshot(&mut self) -> Snapshot {
		let (graph, _, layout) = self.parts();
		let unpushed = PerNode::from_fn(graph, |node| {
			let push = if graph[node].always_fitted_clear() { layout.elongations[node] } else { IVec2::ZERO };
			layout.positions[node] - push
		});
		Snapshot {
			unpushed,
			positions: layout.positions.clone(),
			owners: layout.owners.clone(),
			shared: layout.shared.clone(),
		}
	}

	/// Places each node where it wants to be, readers before the nodes they feed.
	pub(super) fn settle(&mut self, settling: &Settling) {
		// Nodes on a loop are ranked last, with no reader to place them from
		let ranks = self.readers_first_ranks();
		let looping = ranks.iter().any(|rank| *rank == u32::MAX);

		let clearing = self.graph.nodes.iter().any(|node| node.clears_above.is_some());
		if looping || clearing {
			self.settle_in_rounds(settling, &ranks);
		} else {
			self.settle_in_one_pass(settling, &ranks);
		}
	}

	/// With no layer clearing what is above it, every node is drawn where it is stored, so the forest places each node as it grows, once its readers are where they end up.
	/// The `ranks` order every node of a graph without loops. O(n + w) for n nodes and w wires.
	fn settle_in_one_pass(&mut self, settling: &Settling, ranks: &PerNode<u32>) {
		let mut readers_first = vec![NodeIndex::default(); self.graph.nodes.len()];
		for node in self.graph.node_indices() {
			readers_first[ranks[node] as usize] = node;
		}

		let connections = Connections::new(&self.graph);
		let (graph, readers) = (&self.graph, &self.readers);
		let mut placements = Vec::new();
		Forest::reach_storing_in(graph, &connections, readers_first, |reached| {
			let node = reached.node;
			let want = settling.wants[node]?;
			let target = settling.target(graph, readers, node, want, |other| reached.positions[other]);
			if reached.stored_at(graph[node].placement) == target {
				return None;
			}

			let placement = placement_at(graph, readers, node, reached.owner, reached.anchor, target);
			if placement == graph[node].placement {
				return None;
			}
			placements.push((node, placement));
			Some(reached.stored_at(placement))
		});

		for (node, placement) in placements {
			self.set_placement(node, placement);
		}
	}

	/// Each round places, against one layout, the nodes with no reader moved this round, leaving the rest for the next, since a move can change
	/// how far a layer clearing what is above it is pushed. Costs one layout per round, usually for one or two rounds.
	fn settle_in_rounds(&mut self, settling: &Settling, ranks: &PerNode<u32>) {
		let wants = &settling.wants;
		let mut in_order: Vec<NodeIndex> = self.graph.node_indices().collect();
		in_order.sort_by_key(|node| ranks[*node]);

		let mut pending = PerNode::from_fn(&self.graph, |node| wants[node].is_some());
		for _ in 0..=self.graph.nodes.len() {
			let mut moved_or_waiting = PerNode::filled(&self.graph, false);
			let mut placements = Vec::new();

			let (graph, readers, layout) = self.parts();
			for &node in &in_order {
				if readers.of(graph, node).any(|wire| moved_or_waiting[wire.target]) {
					moved_or_waiting[node] = true;
					continue;
				}
				let Some(want) = wants[node].filter(|_| pending[node]) else { continue };
				pending[node] = false;

				let target = settling.target(graph, readers, node, want, |other| layout.positions[other]);
				if layout.positions[node] == target {
					continue;
				}

				let placement = placement_at(graph, readers, node, layout.owners[node], layout.anchors[node], target);
				if placement != graph[node].placement {
					placements.push((node, placement));
					moved_or_waiting[node] = true;
				}
			}

			if placements.is_empty() && !pending.iter().any(|pending| *pending) {
				return;
			}
			for (node, placement) in placements {
				self.set_placement(node, placement);
			}
		}
	}
}

impl Settling<'_> {
	/// Where `node` wants to be, given where the nodes it follows are drawn now.
	fn target(&self, graph: &Graph, readers: &WiresByNode, node: NodeIndex, want: Want, position_of: impl Fn(NodeIndex) -> IVec2) -> IVec2 {
		let before = &self.before.positions;
		let displacement_of = |other: NodeIndex| position_of(other) - before[other];
		match want {
			Want::At(target) => target,
			Want::WithCarrier(carrier) => before[node] + displacement_of(carrier),
			Want::WithOwnerIfKept => before[node] + self.before.owners[node].filter(|owner| self.kept[*owner]).map_or(IVec2::ZERO, displacement_of),
			Want::WhereItWas => self.before.unpushed[node],
			Want::WithReaders => before[node] + readers.of(graph, node).map(|wire| displacement_of(wire.target)).find(|shift| *shift != IVec2::ZERO).unwrap_or_default(),
		}
	}
}

/// The placement drawing `node` at `target` from the anchor its offset is taken from, unless that would put a stacked layer over the layer above it.
fn placement_at(graph: &Graph, readers: &WiresByNode, node: NodeIndex, owner: Option<NodeIndex>, anchor: IVec2, target: IVec2) -> Placement {
	match graph[node].placement {
		Placement::Absolute(_) => Placement::Absolute(target),
		Placement::Relative(_) => clear_of_the_layer_above(graph, readers, node, owner, Placement::Relative(target - anchor)),
	}
}

/// Keeps a layer stacked below the layer owning it from being placed over that layer, pushing it down instead.
/// A layer every layout fits clear of it is placed where it wants to be instead.
fn clear_of_the_layer_above(graph: &Graph, readers: &WiresByNode, node: NodeIndex, owner: Option<NodeIndex>, placement: Placement) -> Placement {
	let Placement::Relative(offset) = placement else { return placement };
	if graph[node].always_fitted_clear() {
		return placement;
	}
	let layer_above = readers.of(graph, node).find(|wire| graph.feeds_stack(wire) && Some(wire.target) == owner).map(|wire| wire.target);
	let Some(layer_above) = layer_above.filter(|_| offset.x == 0 && graph[node].is_layer()) else {
		return placement;
	};

	let lowest_free_row = graph[layer_above].size.y + LAYER_BOTTOM_GAP;
	Placement::Relative(IVec2::new(0, offset.y.max(lowest_free_row)))
}
