use crate::connections::Connections;
use crate::forest::Forest;
use crate::per_node::PerNode;
use crate::{Graph, NodeIndex, Placement};
use glam::IVec2;

/// The graph with each of `targets` stored at its position, as drawn while no layer clears what is above it, carrying what is placed relative to it.
/// Readers go first, so each target is placed against where its readers end up. O(n + w + t) for n nodes, w wires and t targets.
#[must_use]
pub fn with_nodes_stored_at(graph: &Graph, targets: &[(NodeIndex, IVec2)]) -> Graph {
	let connections = Connections::new(graph);
	let mut stored = graph.clone();

	// A target left without an owner, as when nothing reads it, is drawn where this puts it
	let mut target_of = PerNode::filled(graph, None);
	for &(node, target) in targets {
		target_of[node] = Some(target);
		stored[node].placement = if connections.readers.count(node) == 0 {
			Placement::Absolute(target)
		} else {
			Placement::Relative(target)
		};
	}

	let mut offsets = Vec::new();
	Forest::reach_storing(&stored, &connections, |reached| {
		let target = target_of[reached.node].filter(|_| reached.owner.is_some())?;
		offsets.push((reached.node, target - reached.anchor));
		Some(target)
	});
	for (node, offset) in offsets {
		stored[node].placement = Placement::Relative(offset);
	}
	stored
}
