//! Path flows, the runs of segments a path is drawn as, each running from one end to the other, and turning them around.
//!
//! A flow the layer's Path node draws itself is reversed where it's stored, keeping its segments. One reaching into the incoming
//! geometry is rebuilt instead, removing its segments and adding them again turned around with new IDs, stored after the other paths.

use glam::DVec2;
use graphene_std::vector::misc::{HandleId, HandleType, point_to_dvec2};
use graphene_std::vector::{PointId, SegmentId, VectorGeometry, VectorModificationType};
use kurbo::PathSeg;
use std::collections::{HashMap, HashSet};

/// One segment of a path flow, as it's stored.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowSegment {
	pub id: SegmentId,
	pub start: PointId,
	pub end: PointId,
	pub segment: PathSeg,
}

/// A path flow: its segments in order, each setting out where the one before it ends.
#[derive(Clone, Debug, PartialEq)]
pub struct PathFlow {
	pub segments: Vec<FlowSegment>,
}

impl PathFlow {
	pub fn start(&self) -> Option<PointId> {
		self.segments.first().map(|segment| segment.start)
	}

	pub fn end(&self) -> Option<PointId> {
		self.segments.last().map(|segment| segment.end)
	}

	/// Whether the flow arrives back where it set out.
	pub fn is_closed(&self) -> bool {
		self.start().is_some() && self.start() == self.end()
	}

	/// The flow's segments, in order.
	pub fn segment_ids(&self) -> Vec<SegmentId> {
		self.segments.iter().map(|segment| segment.id).collect()
	}
}

/// The path flows of a vector, in the order they're stored.
pub fn path_flows(vector: &VectorGeometry) -> Vec<PathFlow> {
	let beginnings = vector.path_beginnings();

	let mut flows: Vec<PathFlow> = Vec::new();
	for (id, segment, start, end) in vector.segment_iter() {
		let segment = FlowSegment { id, start, end, segment };
		match flows.last_mut() {
			Some(flow) if !beginnings.contains(&id) && flow.end() == Some(start) => flow.segments.push(segment),
			_ => flows.push(PathFlow { segments: vec![segment] }),
		}
	}

	flows
}

/// The handles to give `InsertSegment` for a segment, each relative to the anchor it belongs to.
pub fn relative_handles(segment: &PathSeg) -> [Option<DVec2>; 2] {
	match *segment {
		PathSeg::Line(_) => [None, None],
		PathSeg::Quad(quad) => [Some(point_to_dvec2(quad.p1) - point_to_dvec2(quad.p0)), None],
		PathSeg::Cubic(cubic) => [Some(point_to_dvec2(cubic.p1) - point_to_dvec2(cubic.p0)), Some(point_to_dvec2(cubic.p2) - point_to_dvec2(cubic.p3))],
	}
}

/// What rebuilding flows turned around gives: the modifications to apply, and how the old segments map onto the new ones.
#[derive(Clone, Debug, Default)]
pub struct RebuiltFlows {
	pub modifications: Vec<VectorModificationType>,
	/// The new ID each old segment ends up with.
	pub new_ids: HashMap<SegmentId, SegmentId>,
	/// The old segments whose two handle points swap ends, being cubics. A quadratic's one handle stays its primary.
	pub swapped_handles: HashSet<SegmentId>,
}

impl RebuiltFlows {
	/// The handle point that a handle point of an old segment becomes, as a selection follows it.
	pub fn new_handle(&self, handle: HandleId) -> HandleId {
		let Some(&segment) = self.new_ids.get(&handle.segment) else { return handle };
		let ty = match (handle.ty, self.swapped_handles.contains(&handle.segment)) {
			(HandleType::Primary, true) => HandleType::End,
			(HandleType::End, true) => HandleType::Primary,
			(ty, false) => ty,
		};
		HandleId { ty, segment }
	}
}

/// The modifications that store each flow again turned around, removing its segments and adding them back with new IDs, each
/// flow beginning a path of its own. Smooth pairs touching these segments carry over, each handle on the other side of its segment.
pub fn rebuild_reversed(vector: &VectorGeometry, flows: &[&PathFlow]) -> RebuiltFlows {
	let mut rebuilt = RebuiltFlows::default();

	for flow in flows {
		for segment in &flow.segments {
			rebuilt.modifications.push(VectorModificationType::RemoveSegment { id: segment.id });
		}
	}

	for flow in flows {
		let mut first = None;
		for segment in flow.segments.iter().rev() {
			let id = SegmentId::generate();
			first.get_or_insert(id);
			rebuilt.new_ids.insert(segment.id, id);
			if matches!(segment.segment, PathSeg::Cubic(_)) {
				rebuilt.swapped_handles.insert(segment.id);
			}

			rebuilt.modifications.push(VectorModificationType::InsertSegment {
				id,
				points: [segment.end, segment.start],
				handles: relative_handles(&segment.segment.reverse()),
			});
		}

		if let Some(first) = first {
			rebuilt.modifications.push(VectorModificationType::SetPathBreak { segment: first, breaks: true });
		}
	}

	// A smooth pair names a handle by the side of its segment, which swaps for every segment turned around, whatever its curve type
	let pairs: Vec<[HandleId; 2]> = vector
		.smooth_pairs()
		.into_iter()
		.filter(|pair| pair.iter().any(|handle| rebuilt.new_ids.contains_key(&handle.segment)))
		.map(|pair| {
			pair.map(|handle| match rebuilt.new_ids.get(&handle.segment) {
				Some(&segment) => HandleId { segment, ..handle.opposite() },
				None => handle,
			})
		})
		.collect();
	for handles in pairs {
		rebuilt.modifications.push(VectorModificationType::SetSmoothPair { handles, smooth: true });
	}

	rebuilt
}
