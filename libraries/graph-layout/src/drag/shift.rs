use super::OnContact;
use super::followers::{Settling, Want};
use super::kept::{Upstream, sole_dependents};
use super::mover::Mover;
use crate::NodeIndex;
use crate::per_node::PerNode;
use glam::IVec2;
use std::{iter, mem};

impl Mover {
	pub(super) fn shift_step(&mut self, dragged: &[NodeIndex], shift: IVec2, upstream: &Upstream, on_contact: OnContact) {
		let mut is_dragged = PerNode::filled(&self.graph, false);
		for node in dragged {
			is_dragged[*node] = true;
		}

		let before = self.snapshot();
		let (on_their_own, carried_by) = self.carriers_of_dragged(dragged, &is_dragged, &upstream.kept);
		let Some(StepMoves { targets, blocked, moving_along }) = self.shift_nodes(&on_their_own, &is_dragged, shift, on_contact) else {
			return;
		};

		let kept = PerNode::from_fn(&self.graph, |node| upstream.kept[node] && !moving_along[node]);

		// What every node is to end up as, settled together so each node is placed after the nodes it is placed relative to
		// A layer in a stack stays in place below the layer above it, unless that is a dragged layer, which leaves its stack
		let stacked_below = upstream.stacked_below(&self.graph, &self.inputs, &before.owners);
		let in_stack_of_owner =
			|node: NodeIndex| self.graph[node].is_layer() && self.readers.of(&self.graph, node).any(|wire| self.graph.feeds_stack(wire) && before.owners[node] == Some(wire.target));
		let mut wants = PerNode::filled(&self.graph, None);
		for node in kept.indices().filter(|node| kept[*node]) {
			wants[node] = if stacked_below[node] {
				Some(Want::WhereItWas)
			} else if in_stack_of_owner(node) {
				None
			} else {
				Some(Want::WithOwnerIfKept)
			};
		}
		for node in upstream.carried.indices().filter(|node| upstream.carried[*node]) {
			wants[node] = Some(Want::WithReaders);
		}
		for (node, carrier) in carried_by {
			wants[node] = Some(Want::WithCarrier(carrier));
		}
		for (node, target) in targets {
			wants[node] = Some(Want::At(target));
		}
		for node in blocked {
			wants[node] = Some(Want::At(before.positions[node]));
		}

		let wanted = wants.clone();
		self.settle(&Settling { before: &before, wants, kept: &kept });
		let step = Settling {
			before: &before,
			wants: wanted,
			kept: &kept,
		};
		self.hold_shared_nodes(&step, &is_dragged, shift.x != 0);
	}

	/// Puts the shared nodes a layer moved by the step brought along back where they were, unless they feed nothing but what moved,
	/// keeping each node the step placed where it put it. A step `moving_stacks` sideways brings the stacks below what it moves.
	fn hold_shared_nodes(&mut self, step: &Settling, is_dragged: &PerNode<bool>, moving_stacks: bool) {
		let Settling { before, wants: wanted, kept } = step;
		let ranks = self.readers_first_ranks();
		let (graph, _, layout) = self.parts();
		let positions = layout.positions.clone();
		let displaced = PerNode::from_fn(graph, |node| positions[node] != before.positions[node]);
		let following_its_owner = PerNode::from_fn(graph, |node| !is_dragged[node] && matches!(wanted[node], None | Some(Want::WithOwnerIfKept)));
		let holdable = PerNode::from_fn(graph, |node| following_its_owner[node] && before.shared[node] && displaced[node]);
		if !holdable.iter().any(|holdable| *holdable) {
			return;
		}

		// What moved is the dragged nodes and the other layers the step moved, apart from those only following a shared node that may go back.
		// Owners are readers, so readers-first order judges each node after its owner. O(n log n).
		let mut owners_first: Vec<NodeIndex> = graph.node_indices().collect();
		owners_first.sort_by_key(|node| ranks[*node]);
		let mut going_back = PerNode::filled(graph, false);
		for node in owners_first {
			let owner_going_back = before.owners[node].is_some_and(|owner| going_back[owner]);
			going_back[node] = holdable[node] || (following_its_owner[node] && owner_going_back);
		}
		let moved_layers = PerNode::from_fn(graph, |node| displaced[node] && !is_dragged[node] && !going_back[node] && graph[node].is_layer());
		let moving_along = self.moving_along_with(&moved_layers, is_dragged, moving_stacks);
		let held = PerNode::from_fn(&self.graph, |node| holdable[node] && !moving_along[node]);
		if !held.iter().any(|held| *held) {
			return;
		}

		let wants = PerNode::from_fn(&self.graph, |node| match wanted[node] {
			_ if held[node] => Some(Want::WhereItWas),
			None => None,
			Some(Want::WithOwnerIfKept) => Some(Want::WithOwnerIfKept),
			Some(_) => Some(Want::At(positions[node])),
		});
		self.settle(&Settling { before, wants, kept });
	}

	/// Splits the dragged nodes into those moving on their own and those carried along by the nearest dragged node owning them,
	/// which is the case when the owners between them all move with it.
	fn carriers_of_dragged(&mut self, dragged: &[NodeIndex], is_dragged: &PerNode<bool>, kept: &PerNode<bool>) -> (Vec<NodeIndex>, Vec<(NodeIndex, NodeIndex)>) {
		let layout = self.layout();
		let mut on_their_own = Vec::new();
		let mut carried_by = Vec::new();
		for node in dragged {
			match layout.owner_chain(*node).take_while(|owner| !kept[*owner]).find(|owner| is_dragged[*owner]) {
				Some(carrier) => carried_by.push((*node, carrier)),
				None => on_their_own.push(*node),
			}
		}
		(on_their_own, carried_by)
	}

	/// Moves the given dragged nodes, or the layers they push, returning where each was put, or `None` when stopping against a layer cancels the step.
	fn shift_nodes(&mut self, nodes: &[NodeIndex], is_dragged: &PerNode<bool>, shift: IVec2, on_contact: OnContact) -> Option<StepMoves> {
		let mut moving = Vec::new();
		let mut is_moving = PerNode::filled(&self.graph, false);
		let mut pushed_through = PerNode::filled(&self.graph, false);
		let mut blocked = Vec::new();
		for node in nodes {
			match self.nodes_moving_for(*node, shift, is_dragged, on_contact) {
				Some(run) => {
					// The undragged layers below the one pushed up carry the dragged layer up with them
					for layer in run.iter().rev().skip(1).filter(|layer| !is_dragged[**layer]) {
						pushed_through[*layer] = true;
					}
					let Some(&moving_node) = run.last() else { continue };
					if !is_moving[moving_node] {
						is_moving[moving_node] = true;
						moving.push(moving_node);
					}
				}
				// A layer stopping against another holds the rest of the selection back too, so the selection keeps its shape
				None if on_contact == OnContact::Stop => return None,
				None => blocked.push(*node),
			}
		}

		let pushed: Vec<NodeIndex> = moving.iter().copied().filter(|node| !is_dragged[*node]).collect();
		let mut pushed_layers = pushed_through;
		if shift == IVec2::NEG_Y {
			for node in &pushed {
				pushed_layers[*node] = true;
			}
		}
		let moving_along = if pushed_layers.iter().any(|pushed| *pushed) {
			self.moving_along_with(&pushed_layers, is_dragged, false)
		} else {
			PerNode::filled(&self.graph, false)
		};
		self.hold(&pushed);

		// Readers go first so a node placed relative to one that moves later isn't carried along twice
		let ranks = self.readers_first_ranks();
		let mut targets: Vec<(NodeIndex, IVec2)> = moving.iter().map(|node| (*node, self.position(*node) + shift)).collect();
		targets.sort_by_key(|(node, _)| ranks[*node]);
		for (node, target) in &targets {
			self.place_at(*node, *target);
		}
		Some(StepMoves { targets, blocked, moving_along })
	}

	/// The layers from `node` up to the one that moves for it, which is `node` itself unless it pushes the layers above it.
	fn nodes_moving_for(&mut self, node: NodeIndex, shift: IVec2, is_dragged: &PerNode<bool>, on_contact: OnContact) -> Option<Vec<NodeIndex>> {
		let (stack, layout) = self.stack_and_layout();
		let meets_the_layer_below = || {
			let mut below = iter::successors(stack.stacked_below(layout, node), |below| stack.stacked_below(layout, *below));
			below.find(|below| !is_dragged[*below]).is_some_and(|below| stack.closed_up(layout, below))
		};
		match (shift, on_contact) {
			(IVec2 { x: 0, y: -1 }, OnContact::Push) => stack.closed_up_run_above(layout, node),
			(IVec2 { x: 0, y: -1 }, OnContact::Stop) => (!stack.closed_up(layout, node)).then(|| vec![node]),
			(IVec2 { x: 0, y: 1 }, OnContact::Stop) => (!meets_the_layer_below()).then(|| vec![node]),
			(IVec2 { x: 0, .. }, _) => Some(vec![node]),
			_ => Some(vec![stack.top(node)]),
		}
	}

	/// The undragged `pushed` layers and the nodes feeding only moving nodes, other than through bottom inputs unless `through_stacks`,
	/// which move along even when upstream of a dragged layer.
	fn moving_along_with(&self, pushed: &PerNode<bool>, is_dragged: &PerNode<bool>, through_stacks: bool) -> PerNode<bool> {
		let mut candidates = PerNode::filled(&self.graph, false);
		let mut to_visit: Vec<NodeIndex> = pushed
			.indices()
			.filter(|layer| pushed[*layer] || (is_dragged[*layer] && self.graph[*layer].is_layer()))
			.flat_map(|layer| {
				self.inputs
					.of(&self.graph, layer)
					.filter(|wire| through_stacks || !self.graph.feeds_stack(wire))
					.map(|wire| wire.source)
			})
			.collect();
		while let Some(node) = to_visit.pop() {
			if !mem::replace(&mut candidates[node], true) {
				to_visit.extend(self.inputs.of(&self.graph, node).map(|wire| wire.source));
			}
		}

		let is_moving = PerNode::from_fn(&self.graph, |node| pushed[node] || is_dragged[node]);
		let sole_dependents = sole_dependents(&self.graph, &self.readers, &self.inputs, &is_moving, candidates);
		PerNode::from_fn(&self.graph, |node| pushed[node] || sole_dependents[node])
	}
}

struct StepMoves {
	targets: Vec<(NodeIndex, IVec2)>,
	/// The dragged nodes stopped by what is above them, which stay where they were.
	blocked: Vec<NodeIndex>,
	/// The pushed layers and the nodes feeding only moving nodes.
	moving_along: PerNode<bool>,
}
