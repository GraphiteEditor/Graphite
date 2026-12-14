use crate::contour::{ColumnPool, Contour};
use crate::forest::Forest;
use crate::per_node::PerNode;
use crate::{CHAIN_WIDTH, Clearing, Graph, NodeIndex, Rect};
use glam::IVec2;
use std::mem;

const GAP: IVec2 = IVec2::new(CHAIN_WIDTH - 5, 0);

/// How far each node is drawn from its owner beyond its stored offset, and how many rows each layer has free above it.
pub(crate) struct Fitting {
	pub(crate) elongations: PerNode<IVec2>,
	pub(crate) rooms_above: PerNode<i32>,
	/// How many rows each layer clearing what is above it needs to move to clear it, before any overlap it keeps.
	pub(crate) clearances: PerNode<i32>,
}

/// Fits each layer marked to clear what is above it under the layer it is stacked below and the content of that layer, other than shared nodes.
/// Other nodes are drawn where they are stored, overlapping or not, and only measure the room each layer has above it.
pub(crate) fn fit(graph: &Graph, forest: &Forest) -> Fitting {
	let mut fitter = Fitter {
		graph,
		forest,
		carries_held: carriers_of_held(graph, forest),
		contours: PerNode::from_fn(graph, |_| Contour::default()),
		contours_without_stacks: PerNode::from_fn(graph, |_| None),
		stack_ends: PerNode::from_fn(graph, |_| None),
		fitting: Fitting {
			elongations: PerNode::filled(graph, IVec2::ZERO),
			rooms_above: PerNode::filled(graph, i32::MAX),
			clearances: PerNode::filled(graph, 0),
		},
		pool: ColumnPool::default(),
	};
	forest.order.iter().rev().for_each(|node| fitter.fit_upstream(*node));
	fitter.fitting
}

fn carriers_of_held(graph: &Graph, forest: &Forest) -> PerNode<bool> {
	let mut carries_held = PerNode::from_fn(graph, |node| graph[node].held);
	forest.order.iter().rev().for_each(|node| {
		if carries_held[*node]
			&& let Some(owner) = forest.owner(*node)
		{
			carries_held[owner] = true;
		}
	});
	carries_held
}

struct Fitter<'a> {
	graph: &'a Graph,
	forest: &'a Forest,
	carries_held: PerNode<bool>,
	contours: PerNode<Contour>,
	/// The contour of each layer with a stack below it, apart from that stack, until its room above is measured.
	contours_without_stacks: PerNode<Option<Contour>>,
	/// The contour of the plain node ending each layer's stack, set aside until that layer has cleared what is above it.
	stack_ends: PerNode<Option<Contour>>,
	fitting: Fitting,
	pool: ColumnPool,
}

impl Fitter<'_> {
	fn stacked_layer(&self, node: NodeIndex) -> bool {
		self.graph[node].is_layer() && self.forest.feeds_stack(self.graph, node)
	}

	fn fit_upstream(&mut self, node: NodeIndex) {
		let (graph, forest) = (self.graph, self.forest);
		let outline = graph[node].outline();

		// The layer stacked below comes last, so it clears everything else feeding this node however their offsets sort
		let children = forest.children_from_the_top.of(node);
		let stacked = |child: &&NodeIndex| forest.feeds_stack(graph, **child);
		let placed = children
			.iter()
			.filter(|child| !stacked(child))
			.fold(Contour::default(), |placed, child| self.fit_child(*child, outline, placed));

		// A layer's room above leaves out its stack below, which stays put as it moves up
		if graph[node].is_layer() && children.iter().any(|child| stacked(&child)) {
			let mut without_stack = placed.clone();
			if let Some(outline) = outline {
				without_stack.cover_rect(outline, &mut self.pool);
			}
			self.contours_without_stacks[node] = Some(without_stack);
		}
		let mut placed = placed;
		for child in children.iter().filter(stacked) {
			if graph[*child].is_layer() {
				placed = self.fit_child(*child, outline, placed);
			} else {
				// A plain node ending the stack stays put as the stack is pushed, so it takes room only in what holds the stack, unless shared
				let stack_end = mem::take(&mut self.contours[*child]);
				if forest.shared[*child] {
					stack_end.release(&mut self.pool);
				} else {
					self.stack_ends[node] = Some(stack_end.moved(forest.offsets[*child]));
				}
			}
		}

		if let Some(outline) = outline {
			placed.cover_rect(outline, &mut self.pool);
		}
		self.contours[node] = placed;
	}

	fn fit_child(&mut self, child: NodeIndex, owner_outline: Option<Rect>, placed: Contour) -> Contour {
		// A shared node stays put as what it feeds moves, so it takes no room there
		let contour = mem::take(&mut self.contours[child]);
		if self.forest.shared[child] {
			contour.release(&mut self.pool);
			return placed;
		}

		let contour = contour.moved(self.forest.offsets[child]);
		let (contour, elongation) = match self.graph[child].clears_above {
			Some(clearing) if self.stacked_layer(child) && !self.carries_held[child] => {
				let (contour, needed, rows) = cleared(contour, &placed, owner_outline, clearing);
				self.fitting.clearances[child] = needed;
				(contour, IVec2::new(0, rows))
			}
			_ => (contour, IVec2::ZERO),
		};
		self.fitting.elongations[child] = elongation;

		// Only a layer's room is needed, to tell whether dragging it up pushes or stops against what is above it
		if self.graph[child].is_layer() {
			let without_stack = self.contours_without_stacks[child].take().map(|own| own.moved(self.forest.offsets[child] + elongation));
			let rising = without_stack.as_ref().unwrap_or(&contour);
			let below_owner = owner_outline.and_then(|outline| rising.room_above_rect(outline, GAP));
			let below_siblings = rising.room_above(&placed, GAP);
			self.fitting.rooms_above[child] = below_owner.into_iter().chain(below_siblings).min().unwrap_or(i32::MAX);
			if let Some(without_stack) = without_stack {
				without_stack.release(&mut self.pool);
			}
		}

		// The plain node ending a stack is set aside up through the stack's layers, then takes room in whatever holds the whole stack
		let contour = match (self.stack_ends[child].take(), self.forest.owner(child)) {
			(Some(stack_end), Some(owner)) if self.stacked_layer(child) => {
				self.stack_ends[owner] = Some(stack_end.moved(self.forest.offsets[child] + elongation));
				contour
			}
			(Some(stack_end), _) => contour.union(stack_end.moved(self.forest.offsets[child] + elongation), &mut self.pool),
			(None, _) => contour,
		};
		placed.union(contour, &mut self.pool)
	}
}

/// The contour moved down clear of what is above it, with the rows clearing it takes and the rows moved, which fall short by any overlap kept.
fn cleared(contour: Contour, placed: &Contour, owner_outline: Option<Rect>, clearing: Clearing) -> (Contour, i32, i32) {
	let past_owner = owner_outline.map_or(0, |outline| contour.clearance_below_rect(outline, GAP));
	let contour = contour.moved(IVec2::new(0, past_owner));

	let (from_siblings, overlap_kept) = match clearing {
		Clearing::PastAll => (contour.clearance_past(placed, GAP), 0),
		Clearing::OnContact(overlap_kept) => (contour.clearance_below(placed, GAP), i32::try_from(overlap_kept).unwrap_or(i32::MAX)),
	};
	let needed = past_owner + from_siblings;
	let rows = (needed - overlap_kept).max(0);
	(contour.moved(IVec2::new(0, rows - past_owner)), needed, rows)
}
