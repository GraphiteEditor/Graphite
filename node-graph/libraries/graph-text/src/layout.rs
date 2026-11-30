//! The default placement of a graph's nodes, relative to the nodes they feed.

/// How far apart, in grid units, a node is placed from the node it feeds.
const COLUMN_WIDTH: i32 = 7;

/// A node's wires and its written placement, as the layout reads them.
pub struct LayoutNode {
	/// The node feeding the primary input.
	pub primary: Option<usize>,
	/// The nodes feeding the other inputs, in the order they're written.
	pub secondaries: Vec<usize>,
	/// The absolute position from `.at(x, y)`, which replaces the default one.
	pub at: Option<(i32, i32)>,
	/// The nudge from `.offset(x, y)`, added to the default position.
	pub offset: (i32, i32),
}

/// Places each node in the column left of the first node it feeds. A node feeding a primary input shares that node's row,
/// and one feeding another input goes in a new row below everything placed so far. Each export's node starts a new row.
pub fn layout(nodes: &[LayoutNode], roots: &[usize]) -> Vec<(i32, i32)> {
	let mut placement = Placement {
		nodes,
		positions: vec![None; nodes.len()],
		bottom: None,
	};

	for &root in roots {
		let row = placement.next_row();
		placement.place(root, 0, row);
	}
	for node in 0..nodes.len() {
		let row = placement.next_row();
		placement.place(node, 0, row);
	}

	placement.positions.into_iter().map(Option::unwrap_or_default).collect()
}

struct Placement<'a> {
	nodes: &'a [LayoutNode],
	positions: Vec<Option<(i32, i32)>>,
	/// The lowest row used so far.
	bottom: Option<i32>,
}

impl Placement<'_> {
	fn next_row(&self) -> i32 {
		self.bottom.map_or(0, |bottom| bottom + 1)
	}

	fn place(&mut self, node: usize, x: i32, y: i32) {
		if self.positions[node].is_some() {
			return;
		}

		let LayoutNode { primary, secondaries, at, offset } = &self.nodes[node];
		let (x, y) = at.unwrap_or((x + offset.0, y + offset.1));
		self.positions[node] = Some((x, y));
		self.bottom = Some(self.bottom.map_or(y, |bottom| bottom.max(y)));

		if let Some(primary) = primary {
			self.place(*primary, x - COLUMN_WIDTH, y);
		}
		for &secondary in secondaries {
			let row = self.next_row();
			self.place(secondary, x - COLUMN_WIDTH, row);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn node(primary: Option<usize>, secondaries: Vec<usize>) -> LayoutNode {
		LayoutNode {
			primary,
			secondaries,
			at: None,
			offset: (0, 0),
		}
	}

	#[test]
	fn chains_run_left_and_side_inputs_go_below() {
		// Merge: `base >> as_graphic() >> extend(new = content >> into_group())`
		let nodes = [node(None, vec![]), node(None, vec![]), node(Some(0), vec![1])];
		assert_eq!(layout(&nodes, &[2]), [(-7, 0), (-7, 1), (0, 0)]);
	}

	#[test]
	fn written_placement_moves_a_node_and_its_upstream() {
		let mut offset = node(None, vec![]);
		offset.offset = (0, 2);
		let mut at = node(Some(0), vec![]);
		at.at = Some((10, -4));

		assert_eq!(layout(&[offset, at], &[1]), [(3, -2), (10, -4)]);
	}

	#[test]
	fn each_export_and_unexported_node_starts_a_new_row() {
		let nodes = [node(None, vec![]), node(None, vec![]), node(None, vec![])];
		assert_eq!(layout(&nodes, &[0, 1]), [(0, 0), (0, 1), (0, 2)]);
	}
}
