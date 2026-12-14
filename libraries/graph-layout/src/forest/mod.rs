mod readers_first;

use crate::connections::Connections;
use crate::groups::Groups;
use crate::per_node::PerNode;
use crate::{Graph, NodeIndex, Placement, Wire};
use glam::IVec2;
use readers_first::ReadersFirst;
use std::iter;

pub(crate) struct Forest {
	pub(crate) order: Vec<NodeIndex>,
	pub(crate) owners: PerNode<Option<NodeIndex>>,
	pub(crate) owner_inputs: PerNode<u32>,
	pub(crate) offsets: PerNode<IVec2>,
	/// Whether each node in a layer's content has a path out of that content, so it takes no room there and stays put when the layer is pushed.
	pub(crate) shared: PerNode<bool>,
	pub(crate) children_from_the_top: Groups<NodeIndex>,
	ranks: PerNode<u32>,
}

/// A node the forest has reached as it grows, once the nodes it is placed from are stored where they end up.
#[derive(Clone, Copy)]
pub(crate) struct Reached<'a> {
	pub(crate) node: NodeIndex,
	pub(crate) owner: Option<NodeIndex>,
	/// Where the node's offset is taken from, or zero without an owner.
	pub(crate) anchor: IVec2,
	/// Where each node reached so far is stored.
	pub(crate) positions: &'a PerNode<IVec2>,
}

impl Reached<'_> {
	/// Where `placement` stores the node.
	pub(crate) fn stored_at(&self, placement: Placement) -> IVec2 {
		match self.owner {
			Some(_) => self.anchor + placement.stored_offset(),
			None => placement.root_position(),
		}
	}
}

impl Forest {
	pub(crate) fn grow(graph: &Graph, connections: &Connections) -> Self {
		let mut forest = Self::grow_owners(graph, connections, ReadersFirst::new(graph, connections), |_| None);
		forest.shared = forest.find_shared(graph, connections);
		forest.children_from_the_top = forest.children_from_the_top(graph);
		forest
	}

	/// Reaches each node in the order the forest grows, with `store_at` able to store it somewhere other than its placement gives.
	/// O(n + w) for n nodes and w wires, without the rest of what a layout needs.
	pub(crate) fn reach_storing(graph: &Graph, connections: &Connections, store_at: impl FnMut(Reached) -> Option<IVec2>) {
		Self::grow_owners(graph, connections, ReadersFirst::new(graph, connections), store_at);
	}

	/// Like `reach_storing`, in an `order` reaching every node after its readers, even absolute ones the forest reaches first as roots, so `store_at`
	/// can follow where their readers end up. On a graph without loops, the same stored positions grow the same forest.
	pub(crate) fn reach_storing_in(graph: &Graph, connections: &Connections, order: impl IntoIterator<Item = NodeIndex>, store_at: impl FnMut(Reached) -> Option<IVec2>) {
		Self::grow_owners(graph, connections, order, store_at);
	}

	fn grow_owners(graph: &Graph, connections: &Connections, order: impl IntoIterator<Item = NodeIndex>, mut store_at: impl FnMut(Reached) -> Option<IVec2>) -> Self {
		let mut forest = Self {
			order: Vec::with_capacity(graph.nodes.len()),
			owners: PerNode::filled(graph, None),
			owner_inputs: PerNode::filled(graph, 0),
			offsets: PerNode::filled(graph, IVec2::ZERO),
			shared: PerNode::filled(graph, false),
			children_from_the_top: Groups::new(graph, std::iter::empty(), |node| *node),
			ranks: PerNode::filled(graph, u32::MAX),
		};
		let mut stored_positions = PerNode::filled(graph, IVec2::ZERO);
		for node in order {
			forest.add(graph, connections, node, &mut stored_positions, &mut store_at);
		}
		forest
	}

	pub(crate) fn owner(&self, node: NodeIndex) -> Option<NodeIndex> {
		self.owners[node]
	}

	pub(crate) fn feeds_stack(&self, graph: &Graph, node: NodeIndex) -> bool {
		self.owner(node).is_some_and(|owner| graph[owner].is_layer() && self.owner_inputs[node] == 0)
	}

	pub(crate) fn anchor(&self, graph: &Graph, connections: &Connections, node: NodeIndex, position_of: impl Fn(NodeIndex) -> IVec2) -> IVec2 {
		let Some(owner) = self.owner(node) else { return IVec2::ZERO };
		let left = self
			.anchoring_wires(graph, connections, node)
			.map(|wire| position_of(wire.target).x)
			.min()
			.unwrap_or(position_of(owner).x);
		IVec2::new(left, position_of(owner).y)
	}

	fn add(&mut self, graph: &Graph, connections: &Connections, node: NodeIndex, stored_positions: &mut PerNode<IVec2>, store_at: &mut impl FnMut(Reached) -> Option<IVec2>) {
		self.ranks[node] = u32::try_from(self.order.len()).unwrap_or(u32::MAX);
		self.order.push(node);

		let owner_wire = self.highest_reader(graph, connections, node, stored_positions).filter(|_| !connections.is_root(graph, node));
		if let Some(wire) = owner_wire {
			self.owners[node] = Some(wire.target);
			self.owner_inputs[node] = wire.input;
		}

		let reached = Reached {
			node,
			owner: self.owners[node],
			anchor: self.anchor(graph, connections, node, |reader| stored_positions[reader]),
			positions: stored_positions,
		};
		let stored_position = store_at(reached).unwrap_or_else(|| reached.stored_at(graph[node].placement));

		if let Some(owner) = self.owners[node] {
			self.offsets[node] = stored_position - stored_positions[owner];
		}
		stored_positions[node] = stored_position;
	}

	fn highest_reader(&self, graph: &Graph, connections: &Connections, node: NodeIndex, positions: &PerNode<IVec2>) -> Option<Wire> {
		self.anchoring_wires(graph, connections, node).copied().min_by_key(|wire| {
			let position = positions[wire.target];
			(position.y, position.x, graph.drawing_order(wire))
		})
	}

	fn anchoring_wires<'a>(&'a self, graph: &'a Graph, connections: &'a Connections, node: NodeIndex) -> impl Iterator<Item = &'a Wire> {
		connections.readers(graph, node).filter(move |wire| self.ranks[wire.target] < self.ranks[node])
	}

	/// Finds the nodes in a layer's content with a path out of it, where a stack below the layer is outside, apart from the layers of a stack.
	/// O(w × d²) for w wires and content nested d deep.
	fn find_shared(&self, graph: &Graph, connections: &Connections) -> PerNode<bool> {
		// The layer whose content each node is in through its owners, how deeply that is nested, and the innermost such content all the node's paths stay within
		let mut content_of: PerNode<Option<NodeIndex>> = PerNode::filled(graph, None);
		let mut depths = PerNode::filled(graph, 0_u32);
		let mut within: PerNode<Option<NodeIndex>> = PerNode::filled(graph, None);
		let depth_of = |depths: &PerNode<u32>, content: Option<NodeIndex>| content.map_or(0, |layer| depths[layer] + 1);
		let reads_content = |wire: &Wire| graph[wire.target].is_layer() && wire.input != 0;

		// Whether every path from `node` stays within `content`, one of the contents it is in, as paths leaving a layer's content go on from that layer
		let stays_within = |within: &PerNode<Option<NodeIndex>>, depths: &PerNode<u32>, node: NodeIndex, content: Option<NodeIndex>| {
			let mut reached = within[node];
			while depth_of(depths, reached) > depth_of(depths, content)
				&& let Some(layer) = reached
			{
				reached = within[layer];
			}
			reached == content
		};

		let mut shared = PerNode::filled(graph, false);
		for node in &self.order {
			let Some(owner) = self.owner(*node) else { continue };
			let Some(owner_wire) = connections.readers(graph, *node).find(|wire| wire.target == owner && wire.input == self.owner_inputs[*node]) else {
				continue;
			};
			let content = if reads_content(owner_wire) { Some(owner) } else { content_of[owner] };
			content_of[*node] = content;
			depths[*node] = depth_of(&depths, content);

			// A path through a reader ends in the content it reads through or goes on from that reader, and one reached only through a loop leaves every content
			let path_stays_within = |wire: &Wire, candidate: Option<NodeIndex>| {
				if self.ranks[wire.target] > self.ranks[*node] {
					return candidate.is_none();
				}
				(reads_content(wire) && candidate == Some(wire.target)) || stays_within(&within, &depths, wire.target, candidate)
			};
			let mut candidates = iter::successors(Some(content), |candidate| candidate.map(|layer| content_of[layer]));
			let innermost = candidates.find(|candidate| connections.readers(graph, *node).all(|wire| path_stays_within(wire, *candidate))).flatten();

			within[*node] = innermost;
			shared[*node] = innermost != content && !(graph.feeds_stack(owner_wire) && graph[*node].is_layer());
		}
		shared
	}

	fn children_from_the_top(&self, graph: &Graph) -> Groups<NodeIndex> {
		let owned_in_order = self.order.iter().copied().filter(|node| self.owners[*node].is_some());
		let mut children = Groups::new(graph, owned_in_order, |node| self.owner(*node).unwrap_or_default());
		children.sort_each_by_key(|node| {
			let offset = self.offsets[*node];
			(offset.y, offset.x)
		});
		children
	}
}
