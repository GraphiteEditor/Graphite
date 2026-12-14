use crate::connections::WiresByNode;
use crate::per_node::PerNode;
use crate::{Graph, Layout, NodeIndex, Placement};
use std::{iter, mem};

pub(super) struct Stack<'a> {
	pub(super) graph: &'a Graph,
	pub(super) readers: &'a WiresByNode,
	pub(super) inputs: &'a WiresByNode,
}

impl Stack<'_> {
	pub(super) fn top(&self, node: NodeIndex) -> NodeIndex {
		self.climb(node, |layer| self.layer_above(layer))
	}

	/// The layers from `node` up to the layer to move up so `node` moves up a row, pushing the layers closed up above it,
	/// or `None` when those loop back around without one free to move.
	pub(super) fn closed_up_run_above(&self, layout: &Layout, node: NodeIndex) -> Option<Vec<NodeIndex>> {
		let mut run = vec![node];
		let mut visited = PerNode::filled(self.graph, false);
		visited[node] = true;
		while let Some(&layer) = run.last()
			&& self.closed_up(layout, layer)
			&& let Some(above) = self.layer_above(layer)
			&& !mem::replace(&mut visited[above], true)
		{
			run.push(above);
		}

		let top_of_closed_up_run = *run.last()?;
		(!self.closed_up(layout, top_of_closed_up_run)).then_some(run)
	}

	/// Whether a stacked layer and what it brings along have no room to move up before meeting what is above it.
	/// The top layer of a stack is never closed up, since it moves up over what holds it rather than pushing or stopping.
	pub(super) fn closed_up(&self, layout: &Layout, node: NodeIndex) -> bool {
		self.graph[node].is_layer() && layout.rooms_above[node] == 0 && self.layer_above(node).is_some()
	}

	/// The layer stacked below a layer, which feeds its bottom input.
	pub(super) fn stacked_below(&self, layout: &Layout, layer: NodeIndex) -> Option<NodeIndex> {
		let wire = self.inputs.of(self.graph, layer).find(|wire| self.graph.feeds_stack(wire))?;
		(self.graph[wire.source].is_layer() && layout.owners[wire.source] == Some(layer)).then_some(wire.source)
	}

	fn climb(&self, start: NodeIndex, step: impl Fn(NodeIndex) -> Option<NodeIndex>) -> NodeIndex {
		let mut visited = PerNode::filled(self.graph, false);
		let mut last = start;
		iter::successors(Some(start), |layer| step(*layer))
			.find(|layer| {
				last = *layer;
				mem::replace(&mut visited[*layer], true)
			})
			.unwrap_or(last)
	}

	fn layer_above(&self, node: NodeIndex) -> Option<NodeIndex> {
		let stored = &self.graph[node];
		let placed_in_a_stack = matches!(stored.placement, Placement::Relative(offset) if offset.x == 0);
		if !stored.is_layer() || !placed_in_a_stack {
			return None;
		}

		let mut primary_readers = self.readers.of(self.graph, node).filter(|wire| wire.is_primary());
		let (Some(reader), None) = (primary_readers.next(), primary_readers.next()) else {
			return None;
		};
		self.graph.feeds_stack(reader).then_some(reader.target)
	}
}
