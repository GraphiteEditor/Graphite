mod followers;
mod kept;
mod mover;
mod shift;
mod stack;

use crate::{Graph, Layout, NodeIndex, Placement};
use glam::IVec2;
use kept::UpstreamOfDragged;
use mover::Mover;

/// What dragged layers do on meeting the layers above or below them in their stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnContact {
	/// Push them along, letting them return toward where they were as the drag comes back.
	Push,
	/// Stop against them, as dragging by a layer's grip does, which also brings only the dragged layers' chains and not the rest feeding them.
	Stop,
}

/// How a drag treats the layers it meets and the nodes feeding what it drags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DragStyle {
	pub on_contact: OnContact,
	/// Whether dragged nodes that aren't layers bring along the nodes feeding only them, as dragged layers do, rather than moving alone.
	pub nodes_bring_upstream: bool,
}

impl From<OnContact> for DragStyle {
	fn from(on_contact: OnContact) -> Self {
		Self {
			on_contact,
			nodes_bring_upstream: false,
		}
	}
}

/// Nodes dragged from where they are drawn, computing the graph for any offset from the start alone.
/// Dragged layers move one row at a time, so pushes build up row by row, and each row is kept for a drag going on or coming back.
#[derive(Clone, Debug)]
pub struct Drag {
	dragged: Vec<NodeIndex>,
	on_contact: OnContact,
	upstream: UpstreamOfDragged,
	/// The start graph with the dragged nodes held.
	held: Graph,
	/// The held start graph with the layers stacked below the dragged ones marked to be pushed once a drag down comes onto them.
	held_pushing_down: Graph,
	/// Whether any dragged node is a layer, which can push or stop against the layers of its stack.
	drags_layers: bool,
	rows_up: Rows,
	rows_down: Rows,
}

/// The placements differing from the held start graph once the drag has moved each number of rows in one direction.
#[derive(Clone, Debug)]
struct Rows {
	changes: Vec<Vec<(NodeIndex, Placement)>>,
	/// Whether a row came out the same as the one before it, so every further row is the last one kept.
	stopped: bool,
}

impl Default for Rows {
	fn default() -> Self {
		Self {
			changes: vec![Vec::new()],
			stopped: false,
		}
	}
}

impl Drag {
	/// Holds the `dragged` nodes of `start`. A dragged layer brings along the nodes feeding only it, and so does a dragged node if `style` says so.
	#[must_use]
	pub fn new(start: Graph, start_layout: Layout, dragged: Vec<NodeIndex>, style: impl Into<DragStyle>) -> Self {
		let style = style.into();
		let on_contact = style.on_contact;
		let upstream = UpstreamOfDragged::new(&start, &start_layout, &dragged, style);
		let drags_layers = dragged.iter().any(|node| start[*node].is_layer());
		let mut mover = Mover::new(start, Some(start_layout));
		mover.hold(&dragged);
		let held = mover.graph.clone();

		// The layers below are pushed only by a pushing drag coming down onto them, not passed by content moving up or stopped against
		if on_contact == OnContact::Push {
			mover.clear_below(&dragged);
		}
		let held_pushing_down = mover.into_graph();

		Self {
			dragged,
			on_contact,
			upstream,
			held,
			held_pushing_down,
			drags_layers,
			rows_up: Rows::default(),
			rows_down: Rows::default(),
		}
	}

	/// The graph to store once the drag ends `offset` grid cells from its start, with every node stored where the drag draws it.
	pub fn released(&mut self, offset: IVec2) -> Graph {
		let (mut graph, dragging) = self.moved(offset);

		// A layer the start graph fits stays fitted, so a push it took lasts only while what pushed it is there.
		// Any other layer the drag pushed down is stored where the drag drew it, since nothing clears what is above it once released.
		for (node, stored) in graph.node_indices().zip(&mut graph.nodes) {
			let fitted = self.held[node].clears_above;
			if fitted.is_none() {
				stored.placement = stored.placement.shifted(dragging.elongations[node]);
			}
			stored.held = false;
			stored.clears_above = fitted;
		}
		graph
	}

	/// The graph as stored and its layout once the dragged nodes are moved `offset` grid cells.
	pub fn moved(&mut self, offset: IVec2) -> (Graph, Layout) {
		// Without layers to push or stop against, a whole move goes in one step
		let mut mover = if self.drags_layers {
			Mover::new(self.rows_moved(offset.y), None)
		} else {
			let mut mover = Mover::new(self.held.clone(), None);
			let shift = IVec2::new(0, offset.y);
			if shift != IVec2::ZERO {
				mover.shift_step(&self.dragged, shift, self.upstream.moving_by(shift), self.on_contact);
			}
			mover
		};

		if offset.x != 0 {
			let shift = IVec2::new(offset.x, 0);
			mover.shift_step(&self.dragged, shift, self.upstream.moving_by(shift), self.on_contact);
		}
		mover.into_graph_and_layout()
	}

	/// The graph once the dragged nodes are moved `rows` rows down, or up when negative, built up one row at a time.
	fn rows_moved(&mut self, rows: i32) -> Graph {
		let step = IVec2::new(0, rows.signum());
		let count = rows.unsigned_abs() as usize;
		let (rows_so_far, start) = if rows <= 0 {
			(&mut self.rows_up, &self.held)
		} else {
			(&mut self.rows_down, &self.held_pushing_down)
		};
		let with_changes = |changes: &[(NodeIndex, Placement)]| {
			let mut graph = start.clone();
			for (node, placement) in changes {
				graph[*node].placement = *placement;
			}
			graph
		};

		while !rows_so_far.stopped && rows_so_far.changes.len() <= count {
			let mut mover = Mover::new(with_changes(rows_so_far.changes.last().map_or(&[], Vec::as_slice)), None);
			mover.shift_step(&self.dragged, step, self.upstream.moving_by(step), self.on_contact);
			let one_row_further = mover.into_graph();
			let changes: Vec<(NodeIndex, Placement)> = one_row_further
				.node_indices()
				.filter(|node| one_row_further[*node].placement != self.held[*node].placement)
				.map(|node| (node, one_row_further[node].placement))
				.collect();

			if rows_so_far.changes.last() == Some(&changes) {
				rows_so_far.stopped = true;
			} else {
				rows_so_far.changes.push(changes);
			}
		}
		with_changes(&rows_so_far.changes[count.min(rows_so_far.changes.len() - 1)])
	}
}
