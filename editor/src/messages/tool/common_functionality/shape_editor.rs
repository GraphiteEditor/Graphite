use super::graph_modification_utils::merge_layers;
use super::path_flows::{PathFlow, RebuiltFlows, path_flows, rebuild_reversed};
use super::utility_functions::calculate_segment_angle;
use crate::consts::HANDLE_LENGTH_FACTOR;
use crate::messages::portfolio::document::overlays::utility_functions::selected_segments_for_layer;
use crate::messages::portfolio::document::utility_types::document_metadata::{DocumentMetadata, LayerNodeIdentifier};
use crate::messages::portfolio::document::utility_types::network_interface::NodeNetworkInterface;
use crate::messages::preferences::SelectionMode;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::utility_functions::is_visible_point;
use crate::messages::tool::tool_messages::path_tool::{PathOverlayMode, PointSelectState};
use glam::{DAffine2, DVec2};
use graph_craft::document::NodeId;
use graphene_std::vector::algorithms::bezpath_algorithms::pathseg_compute_lookup_table;
use graphene_std::vector::algorithms::shapes::polyline_bezpath;
use graphene_std::vector::misc::{
	BezierHandles, HandleId, HandleType, ManipulatorPointId, PathSegPoints, bezpath_from_manipulator_groups, dvec2_to_point, pathseg_points, point_to_dvec2, segment_to_handles,
};
use graphene_std::vector::{HandleExt, PointId, SegmentId, VectorGeometry, VectorModificationType};
use kurbo::{Affine, DEFAULT_ACCURACY, Line, ParamCurve, ParamCurveNearest, PathSeg, Rect, Shape};
use std::f64::consts::TAU;
use std::sync::Arc;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum SelectionChange {
	Clear,
	Extend,
	Shrink,
}

#[derive(Clone, Copy, Debug)]
pub enum SelectionShape<'a> {
	Box(Rect),
	Lasso(&'a Vec<DVec2>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SelectionShapeType {
	Box,
	Lasso,
}

/// How an anchor's two handles move in relation to each other.
#[derive(Debug, PartialEq, Eq, Copy, Clone, Default)]
pub enum HandleSmoothness {
	/// The handles stay 180° apart, each keeping its own length.
	Smooth,
	/// The handles stay 180° apart and equal in length.
	#[default]
	Symmetric,
	/// The handles move independently of each other.
	Sharp,
}

#[derive(Clone, Debug, Default)]
pub struct SelectedLayerState {
	selected_points: HashSet<ManipulatorPointId>,
	selected_segments: HashSet<SegmentId>,
	/// Keeps track of the current state; helps avoid unnecessary computation when called by [`ShapeState`].
	ignore_handles: bool,
	ignore_anchors: bool,
	/// Points that are selected but ignored (when their overlays are disabled) are stored here.
	ignored_handle_points: HashSet<ManipulatorPointId>,
	ignored_anchor_points: HashSet<ManipulatorPointId>,
}

impl SelectedLayerState {
	pub fn is_empty(&self) -> bool {
		self.selected_points.is_empty() && self.selected_segments.is_empty()
	}

	pub fn selected_points(&self) -> impl Iterator<Item = ManipulatorPointId> + '_ {
		self.selected_points.iter().copied()
	}

	pub fn selected_segments(&self) -> impl Iterator<Item = SegmentId> + '_ {
		self.selected_segments.iter().copied()
	}

	pub fn selected_points_count(&self) -> usize {
		self.selected_points.len()
	}

	pub fn selected_segments_count(&self) -> usize {
		self.selected_segments.len()
	}

	pub fn is_segment_selected(&self, segment: SegmentId) -> bool {
		self.selected_segments.contains(&segment)
	}

	pub fn is_point_selected(&self, point: ManipulatorPointId) -> bool {
		self.selected_points.contains(&point)
	}

	pub fn select_point(&mut self, point: ManipulatorPointId) {
		self.selected_points.insert(point);
	}

	pub fn select_segment(&mut self, segment: SegmentId) {
		self.selected_segments.insert(segment);
	}

	pub fn deselect_point(&mut self, point: ManipulatorPointId) {
		self.selected_points.remove(&point);
	}

	pub fn deselect_segment(&mut self, segment: SegmentId) {
		self.selected_segments.remove(&segment);
	}

	pub fn deselect_all_points_in_layer(&mut self) {
		self.selected_points.clear();
	}

	pub fn deselect_all_segments_in_layer(&mut self) {
		self.selected_segments.clear();
	}

	pub fn clear_points(&mut self) {
		self.selected_points.clear();
	}

	pub fn clear_segments(&mut self) {
		self.selected_segments.clear();
	}

	pub fn ignore_handles(&mut self, status: bool) {
		if self.ignore_handles != status {
			return;
		}

		self.ignore_handles = !status;

		if self.ignore_handles {
			self.ignored_handle_points.extend(self.selected_points.iter().copied().filter(|point| point.as_handle().is_some()));
			self.selected_points.retain(|point| !self.ignored_handle_points.contains(point));
		} else {
			self.selected_points.extend(self.ignored_handle_points.iter().copied());
			self.ignored_handle_points.clear();
		}
	}

	pub fn ignore_anchors(&mut self, status: bool) {
		if self.ignore_anchors != status {
			return;
		}

		self.ignore_anchors = !status;

		if self.ignore_anchors {
			self.ignored_anchor_points.extend(self.selected_points.iter().copied().filter(|point| point.as_anchor().is_some()));
			self.selected_points.retain(|point| !self.ignored_anchor_points.contains(point));
		} else {
			self.selected_points.extend(self.ignored_anchor_points.iter().copied());
			self.ignored_anchor_points.clear();
		}
	}
}

pub type SelectedShapeState = HashMap<LayerNodeIdentifier, SelectedLayerState>;

#[derive(Debug, Default)]
pub struct ShapeState {
	/// The layers we can select and edit manipulators (anchors and handles) from.
	pub selected_shape_state: SelectedShapeState,
	ignore_handles: bool,
	ignore_anchors: bool,
}

#[derive(Debug)]
pub struct SelectedPointsInfo {
	pub points: Vec<ManipulatorPointInfo>,
	pub offset: DVec2,
	pub vector: Arc<VectorGeometry>,
}

#[derive(Debug)]
pub struct SelectedSegmentsInfo {
	pub segments: Vec<SegmentId>,
	pub vector: VectorGeometry,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ManipulatorPointInfo {
	pub layer: LayerNodeIdentifier,
	pub point_id: ManipulatorPointId,
}

pub type OpposingHandleLengths = HashMap<LayerNodeIdentifier, HashMap<HandleId, f64>>;

/// The handle across an end of a segment being molded from that segment's own handle, as it was before molding.
#[derive(Clone, Copy, Debug)]
pub struct MoldingPartner {
	pub handle: HandleId,
	/// Its position relative to the anchor, in layer space.
	pub began_at: DVec2,
	/// Whether it was smooth with the segment's handle.
	pub smooth: bool,
}

#[derive(Clone)]
pub struct ClosestSegment {
	layer: LayerNodeIdentifier,
	segment: SegmentId,
	bezier: PathSeg,
	points: [PointId; 2],
	other_smooth_handles: [Option<HandleId>; 2],
	begins_path: bool,
	t: f64,
	bezier_point_to_viewport: DVec2,
}

impl ClosestSegment {
	pub fn layer(&self) -> LayerNodeIdentifier {
		self.layer
	}

	pub fn segment(&self) -> SegmentId {
		self.segment
	}

	pub fn points(&self) -> [PointId; 2] {
		self.points
	}

	pub fn pathseg(&self) -> PathSeg {
		self.bezier
	}

	pub fn closest_point_document(&self) -> DVec2 {
		point_to_dvec2(self.bezier.eval(self.t))
	}

	pub fn closest_point_to_viewport(&self) -> DVec2 {
		self.bezier_point_to_viewport
	}

	pub fn closest_point(&self, document_metadata: &DocumentMetadata, network_interface: &NodeNetworkInterface) -> DVec2 {
		let transform = document_metadata.transform_to_viewport_if_feeds(self.layer, network_interface);
		let bezier_point = point_to_dvec2(self.bezier.eval(self.t));
		transform.transform_point2(bezier_point)
	}

	/// Updates this [`ClosestSegment`] with the viewport-space location of the closest point on the segment to the given mouse position.
	pub fn update_closest_point(&mut self, document_metadata: &DocumentMetadata, network_interface: &NodeNetworkInterface, mouse_position: DVec2) {
		let transform = document_metadata.transform_to_viewport_if_feeds(self.layer, network_interface);
		let layer_mouse_pos = transform.inverse().transform_point2(mouse_position);

		let t = self.bezier.nearest(dvec2_to_point(layer_mouse_pos), DEFAULT_ACCURACY).t.clamp(0., 1.);
		self.t = t;

		let bezier_point = point_to_dvec2(self.bezier.eval(t));
		let bezier_point = transform.transform_point2(bezier_point);
		self.bezier_point_to_viewport = bezier_point;
	}

	pub fn distance_squared(&self, mouse_position: DVec2) -> f64 {
		self.bezier_point_to_viewport.distance_squared(mouse_position)
	}

	pub fn too_far(&self, mouse_position: DVec2, tolerance: f64) -> bool {
		tolerance.powi(2) < self.distance_squared(mouse_position)
	}

	pub fn handle_positions(&self, document_metadata: &DocumentMetadata, network_interface: &NodeNetworkInterface) -> (Option<DVec2>, Option<DVec2>) {
		// Transform to viewport space
		let transform = document_metadata.transform_to_viewport_if_feeds(self.layer, network_interface);

		// Split the segment at the parameter `t`
		let first = self.bezier.subsegment(0_f64..self.t);
		let second = self.bezier.subsegment(self.t..1.);

		// Transform the handle positions to viewport space
		let first_handle = pathseg_points(first).p2.map(|handle| transform.transform_point2(handle));
		let second_handle = pathseg_points(second).p1.map(|handle| transform.transform_point2(handle));

		(first_handle, second_handle)
	}

	pub fn adjusted_insert(&self, responses: &mut VecDeque<Message>) -> (PointId, [SegmentId; 2]) {
		let layer = self.layer;
		let first = pathseg_points(self.bezier.subsegment(0_f64..self.t));
		let second = pathseg_points(self.bezier.subsegment(self.t..1.));

		// Point
		let midpoint = PointId::generate();
		let modification_type = VectorModificationType::InsertPoint { id: midpoint, position: first.p3 };
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		// First segment
		let segment_ids = [SegmentId::generate(), SegmentId::generate()];
		let modification_type = VectorModificationType::InsertSegment {
			id: segment_ids[0],
			points: [self.points[0], midpoint],
			handles: [first.p1.map(|handle| handle - first.p0), first.p2.map(|handle| handle - first.p3)],
		};
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		// The first half takes over as the beginning of the path that the split segment began
		if self.begins_path {
			let modification_type = VectorModificationType::SetPathBreak {
				segment: segment_ids[0],
				breaks: true,
			};
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		}

		// Last segment
		let modification_type = VectorModificationType::InsertSegment {
			id: segment_ids[1],
			points: [midpoint, self.points[1]],
			handles: [second.p1.map(|handle| handle - second.p0), second.p2.map(|handle| handle - second.p3)],
		};
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		// The new anchor splitting a curve keeps it smooth
		if pathseg_points(self.bezier).p2.is_some() {
			let handles = [HandleId::end(segment_ids[0]), HandleId::primary(segment_ids[1])];
			let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: true };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		}

		// Remove old segment
		let modification_type = VectorModificationType::RemoveSegment { id: self.segment };
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		// Keep the end handles smooth with their neighbors
		for (handle, other) in self.other_smooth_handles.into_iter().zip([HandleId::primary(segment_ids[0]), HandleId::end(segment_ids[1])]) {
			let Some(handle) = handle else { continue };
			let handles = [handle, other];
			let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: true };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		}

		(midpoint, segment_ids)
	}

	pub fn adjusted_insert_and_select(&self, shape_editor: &mut ShapeState, responses: &mut VecDeque<Message>, extend_selection: bool, point_mode: bool, is_segment_selected: bool) {
		let (id, segments) = self.adjusted_insert(responses);
		if point_mode || is_segment_selected {
			shape_editor.select_anchor_point_by_id(self.layer, id, extend_selection);
		}

		if is_segment_selected {
			let Some(state) = shape_editor.selected_shape_state.get_mut(&self.layer) else { return };
			segments.iter().for_each(|segment| state.select_segment(*segment));
		}
	}

	pub fn calculate_perp(&self, document: &DocumentMessageHandler) -> DVec2 {
		let tangent = if let (Some(handle1), Some(handle2)) = self.handle_positions(document.metadata(), &document.network_interface) {
			(handle1 - handle2).try_normalize()
		} else {
			let [first_point, last_point] = self.points();
			if let Some(vector) = document.network_interface.compute_modified_vector(self.layer()) {
				if let (Some(pos1), Some(pos2)) = (vector.position_of(ManipulatorPointId::Anchor(first_point)), vector.position_of(ManipulatorPointId::Anchor(last_point))) {
					(pos1 - pos2).try_normalize()
				} else {
					None
				}
			} else {
				None
			}
		}
		.unwrap_or(DVec2::ZERO);
		tangent.perp()
	}

	/// The handles across this segment's two ends from its own handles, as they are before it's molded.
	pub fn molding_partners(&self, document: &DocumentMessageHandler) -> [Option<MoldingPartner>; 2] {
		let Some(vector) = document.network_interface.compute_modified_vector(self.layer) else {
			return [None; 2];
		};
		let [start, end] = [self.bezier.start(), self.bezier.end()].map(point_to_dvec2);

		[(HandleId::primary(self.segment), start), (HandleId::end(self.segment), end)].map(|(handle, anchor)| {
			let partner = vector.handle_pair_of(handle.to_manipulator_point())?.into_iter().find(|&other| other != handle)?;
			let began_at = vector.position_of(partner.to_manipulator_point())? - anchor;
			let smooth = vector.other_smooth_handle(handle) == Some(partner);
			Some(MoldingPartner { handle: partner, began_at, smooth })
		})
	}

	/// Molds the curve through the pointer by moving the segment's handles from where they began, `(c1, c2)`.
	/// Each of the `molding_partners` mirrors the molded handle beside it while held symmetric, turns to stay in line with it while joined, and otherwise keeps where it began.
	/// A tap sets whether both ends are `joined`, which until then is whether each began smooth.
	pub fn mold_handle_positions(
		&self,
		document: &DocumentMessageHandler,
		responses: &mut VecDeque<Message>,
		(c1, c2): (DVec2, DVec2),
		new_b: DVec2,
		(partners, joined, symmetric): ([Option<MoldingPartner>; 2], Option<bool>, bool),
	) {
		let transform = document.metadata().transform_to_viewport_if_feeds(self.layer, &document.network_interface);

		let start = point_to_dvec2(self.bezier.start());
		let end = point_to_dvec2(self.bezier.end());

		// Apply the drag delta to the segment's handles
		let b = self.bezier_point_to_viewport;
		let delta = transform.inverse().transform_vector2(new_b - b);
		let (nc1, nc2) = (c1 + delta, c2 + delta);

		let handle1 = HandleId::primary(self.segment);
		let handle2 = HandleId::end(self.segment);
		let layer = self.layer;

		let modification_type = handle1.set_relative_position(nc1 - start);
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		let modification_type = handle2.set_relative_position(nc2 - end);
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		let ends = [(handle1, nc1, start), (handle2, nc2, end)];
		for ((handle, molded, anchor), partner) in ends.into_iter().zip(partners) {
			let Some(MoldingPartner { handle: partner, began_at, smooth }) = partner else { continue };

			let (relative_position, joined) = if symmetric {
				(anchor - molded, true)
			} else if joined.unwrap_or(smooth) {
				// A retracted partner has no length of its own to keep, so it takes the molded handle's, and a retracted molded handle leaves it where it began
				let length = if began_at.length_squared() > f64::EPSILON { began_at.length() } else { molded.distance(anchor) };
				let relative_position = (anchor - molded).try_normalize().map_or(began_at, |direction| direction * length);
				(relative_position, true)
			} else {
				(began_at, false)
			};

			let modification_type = partner.set_relative_position(relative_position);
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
			let modification_type = VectorModificationType::SetSmoothPair {
				handles: [handle, partner],
				smooth: joined,
			};
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		}
	}
}

// TODO Consider keeping a list of selected manipulators to minimize traversals of the layers
impl ShapeState {
	/// The flows among a layer's that hold its selection: a selected segment, a selected handle, or a selected anchor, though not an
	/// anchor selected only as an end of a selected segment, as segment mode selects them. O(segments + selection).
	fn flows_holding_selection<'a>(&self, layer: LayerNodeIdentifier, flows: &'a [PathFlow]) -> Vec<&'a PathFlow> {
		let Some(state) = self.selected_shape_state.get(&layer) else { return Vec::new() };

		let selected_segments: HashSet<SegmentId> = state.selected_segments().collect();
		let handle_segments: HashSet<SegmentId> = state.selected_points().filter_map(|point| point.as_handle()).map(|handle| handle.segment).collect();

		// Otherwise selecting one segment at a junction would take in every flow meeting there
		let ends_of_selected_segments: HashSet<PointId> = flows
			.iter()
			.flat_map(|flow| &flow.segments)
			.filter(|segment| selected_segments.contains(&segment.id))
			.flat_map(|segment| [segment.start, segment.end])
			.collect();
		let anchors: HashSet<PointId> = state
			.selected_points()
			.filter_map(|point| point.as_anchor())
			.filter(|anchor| !ends_of_selected_segments.contains(anchor))
			.collect();

		flows
			.iter()
			.filter(|flow| {
				flow.segments
					.iter()
					.any(|segment| selected_segments.contains(&segment.id) || handle_segments.contains(&segment.id) || anchors.contains(&segment.start) || anchors.contains(&segment.end))
			})
			.collect()
	}

	/// Whether turning a flow around lasts, which a closed one doesn't where the layer fills by faces, since the Path node rewinds every loop for that.
	fn reverses_lastingly(flow: &PathFlow, fills_by_face: bool) -> bool {
		!(fills_by_face && flow.is_closed())
	}

	/// Whether some layer's selection is in a path flow that can be turned around.
	pub fn can_reverse_path_flows(&self, network_interface: &NodeNetworkInterface) -> bool {
		self.selected_shape_state.iter().any(|(&layer, state)| {
			if state.is_empty() {
				return false;
			}
			let Some(vector) = network_interface.compute_modified_vector(layer) else { return false };

			let fills_by_face = vector.vector.use_face_fill(&vector.paths);
			let flows = path_flows(&vector);
			self.flows_holding_selection(layer, &flows).into_iter().any(|flow| Self::reverses_lastingly(flow, fills_by_face))
		})
	}

	/// Turns around each path flow holding a selection, so it runs from its other end, keeping the same anchors and handles selected.
	/// A flow the layer's Path node draws is turned where it's stored. One reaching into the incoming geometry is rebuilt instead.
	pub fn reverse_selected_path_flows(&mut self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let network_interface = &document.network_interface;

		// Layers sharing one Path node turn its flows once, for the selections in all of them
		let mut groups: Vec<(Option<NodeId>, Vec<LayerNodeIdentifier>)> = Vec::new();
		for &layer in self.selected_shape_state.keys() {
			let path_node = network_interface.layer_path_node(layer).map(|(node, _)| node);
			match groups.iter_mut().find(|(node, _)| node.is_some() && *node == path_node) {
				Some((_, layers)) => layers.push(layer),
				None => groups.push((path_node, vec![layer])),
			}
		}

		let mut transaction_started = false;
		for (_, layers) in groups {
			let layer = layers[0];
			let modification = network_interface.layer_path_node(layer).and_then(|(_, modification)| modification);

			let Some(vector) = network_interface.compute_modified_vector(layer) else { continue };
			let fills_by_face = vector.vector.use_face_fill(&vector.paths);
			let flows = path_flows(&vector);

			let held: HashSet<SegmentId> = layers
				.iter()
				.flat_map(|&layer| self.flows_holding_selection(layer, &flows))
				.filter_map(|flow| flow.segments.first())
				.map(|segment| segment.id)
				.collect();
			let reversing: Vec<&PathFlow> = flows
				.iter()
				.filter(|flow| flow.segments.first().is_some_and(|segment| held.contains(&segment.id)) && Self::reverses_lastingly(flow, fills_by_face))
				.collect();
			if reversing.is_empty() {
				continue;
			}

			if !transaction_started {
				responses.add(DocumentMessage::AddTransaction);
				transaction_started = true;
			}

			// The other drawn flows are marked as beginning where they do, so the weave doesn't join one onto a flow turned around beside it
			if let Some(modification) = modification {
				let added: HashSet<SegmentId> = modification.added_segments().collect();
				let reversing_starts: HashSet<SegmentId> = reversing.iter().filter_map(|flow| flow.segments.first()).map(|segment| segment.id).collect();

				for first in flows.iter().filter_map(|flow| flow.segments.first()).map(|segment| segment.id) {
					if added.contains(&first) && !reversing_starts.contains(&first) && !modification.begins_path(first) {
						let modification_type = VectorModificationType::SetPathBreak { segment: first, breaks: true };
						responses.add(GraphOperationMessage::Vector { layer, modification_type });
					}
				}
			}

			let mut turned_cubics = HashSet::new();
			let mut rebuilding = Vec::new();
			for flow in reversing {
				let segments = flow.segment_ids();
				if modification.is_some_and(|modification| modification.can_reverse_path_flow(&segments)) {
					turned_cubics.extend(flow.segments.iter().filter(|segment| matches!(segment.segment, PathSeg::Cubic(_))).map(|segment| segment.id));
					responses.add(GraphOperationMessage::Vector {
						layer,
						modification_type: VectorModificationType::ReversePathFlow { segments },
					});
				} else {
					rebuilding.push(flow);
				}
			}
			for &layer in &layers {
				self.follow_turned_handles(layer, &turned_cubics);
			}

			if !rebuilding.is_empty() {
				let rebuilt = rebuild_reversed(&vector, &rebuilding);
				for &layer in &layers {
					self.follow_rebuilt_segments(layer, &rebuilt);
				}
				for modification_type in rebuilt.modifications {
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}
			}
		}

		if transaction_started {
			responses.add(PathToolMessage::SelectedPointUpdated);
			responses.add(OverlaysMessage::Draw);
		}
	}

	/// Keeps the same handle points selected in a layer after their cubics turn around, which swaps the sides each handle is named by.
	fn follow_turned_handles(&mut self, layer: LayerNodeIdentifier, turned_cubics: &HashSet<SegmentId>) {
		if turned_cubics.is_empty() {
			return;
		}
		let Some(state) = self.selected_shape_state.get_mut(&layer) else { return };

		let follow = |point: &ManipulatorPointId| match *point {
			ManipulatorPointId::PrimaryHandle(segment) if turned_cubics.contains(&segment) => ManipulatorPointId::EndHandle(segment),
			ManipulatorPointId::EndHandle(segment) if turned_cubics.contains(&segment) => ManipulatorPointId::PrimaryHandle(segment),
			point => point,
		};
		state.selected_points = state.selected_points.iter().map(follow).collect();
		state.ignored_handle_points = state.ignored_handle_points.iter().map(follow).collect();
	}

	/// Moves the selection of segments and handles in a layer onto the segments that replaced them, each handle point staying where it was.
	fn follow_rebuilt_segments(&mut self, layer: LayerNodeIdentifier, rebuilt: &RebuiltFlows) {
		let Some(state) = self.selected_shape_state.get_mut(&layer) else { return };

		let follow = |point: &ManipulatorPointId| match *point {
			ManipulatorPointId::Anchor(_) => *point,
			ManipulatorPointId::PrimaryHandle(segment) => rebuilt.new_handle(HandleId::primary(segment)).to_manipulator_point(),
			ManipulatorPointId::EndHandle(segment) => rebuilt.new_handle(HandleId::end(segment)).to_manipulator_point(),
		};
		state.selected_segments = state.selected_segments.iter().map(|segment| rebuilt.new_ids.get(segment).copied().unwrap_or(*segment)).collect();
		state.selected_points = state.selected_points.iter().map(follow).collect();
		state.ignored_handle_points = state.ignored_handle_points.iter().map(follow).collect();
	}

	pub fn is_selected_layer(&self, layer: LayerNodeIdentifier) -> bool {
		self.selected_shape_state.contains_key(&layer)
	}

	pub fn is_point_ignored(&self, point: &ManipulatorPointId) -> bool {
		(point.as_handle().is_some() && self.ignore_handles) || (point.as_anchor().is_some() && self.ignore_anchors)
	}

	/// Applies a dummy vector modification to the layer. In the case where a group containing some vector data is selected, this triggers the creation of a Combine Paths node.
	fn add_dummy_modification_to_trigger_graph_reorganization(layer: LayerNodeIdentifier, start_point: PointId, _end_point: PointId, responses: &mut VecDeque<Message>) {
		// Apply a zero-delta to one of the points to trigger reorganization
		let dummy_modification = VectorModificationType::ApplyPointDelta {
			point: start_point,
			delta: DVec2::ZERO,
		};
		responses.add(GraphOperationMessage::Vector {
			layer,
			modification_type: dummy_modification,
		});
		responses.add(NodeGraphMessage::RunDocumentGraph);
	}

	fn defer_connect_points_by_position(
		document: &DocumentMessageHandler,
		layer1: LayerNodeIdentifier,
		start_point: PointId,
		layer2: LayerNodeIdentifier,
		end_point: PointId,
		target_layer: LayerNodeIdentifier,
		responses: &mut VecDeque<Message>,
	) {
		// Get the local positions of the selected points
		let start_local_pos = document.network_interface.compute_modified_vector(layer1).and_then(|v| v.position_from_id(start_point));
		let end_local_pos = document.network_interface.compute_modified_vector(layer2).and_then(|v| v.position_from_id(end_point));

		// Transform to document/world space
		let start_transform = document.metadata().transform_to_document(layer1);
		let end_transform = document.metadata().transform_to_document(layer2);

		let (Some(start_local), Some(end_local)) = (start_local_pos, end_local_pos) else {
			warn!("Unable to resolve point ids for joining");
			return;
		};
		// Transform positions to document/world space
		// These positions are stable (won't change during reorganization)
		let start_pos = start_transform.transform_point2(start_local);
		let end_pos = end_transform.transform_point2(end_local);

		// Defer position-based connection to run after reorganization completes
		// By then, PointIds will be stable with their new remapped values
		responses.add(DeferMessage::AfterGraphRun {
			messages: vec![
				ToolMessage::Path(PathToolMessage::ConnectPointsByPosition {
					layer: target_layer,
					start_position: start_pos,
					end_position: end_pos,
				})
				.into(),
			],
		});
	}

	fn handle_grouped_transform_close_path(document: &DocumentMessageHandler, layer: LayerNodeIdentifier, start_point: PointId, end_point: PointId, responses: &mut VecDeque<Message>) {
		// This zero-delta modification triggers point domain reorganization
		Self::add_dummy_modification_to_trigger_graph_reorganization(layer, start_point, end_point, responses);

		// Use the helper to defer the connection until after reorganization
		Self::defer_connect_points_by_position(document, layer, start_point, layer, end_point, layer, responses);
	}

	pub fn close_selected_path(&self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		// First collect all selected anchor points across all layers
		let all_selected_points: Vec<(LayerNodeIdentifier, PointId)> = self
			.selected_shape_state
			.iter()
			.flat_map(|(&layer, state)| {
				if document.network_interface.compute_modified_vector(layer).is_none() {
					return Vec::new().into_iter();
				};

				// Collect selected anchor points from this layer
				state
					.selected_points
					.iter()
					.filter_map(|&point| if let ManipulatorPointId::Anchor(id) = point { Some((layer, id)) } else { None })
					.collect::<Vec<_>>()
					.into_iter()
			})
			.collect();

		// If exactly two points are selected (regardless of layer), connect them
		if all_selected_points.len() == 2 {
			let (layer1, start_point) = all_selected_points[0];
			let (layer2, end_point) = all_selected_points[1];

			if layer1 == layer2 {
				// Same layer case
				if start_point == end_point {
					return;
				}

				// Check if this layer has multiple children (is a merged/grouped layer created with Cmd+G)
				let num_children = layer1.children(document.metadata()).count();
				let is_grouped = num_children > 1;

				if is_grouped {
					// Grouped/merged layer: use helper function to handle reorganization
					Self::handle_grouped_transform_close_path(document, layer1, start_point, end_point, responses);
				} else {
					// Single segment: PointIDs are stable, use immediate insertion
					let segment_id = SegmentId::generate();
					let modification_type = VectorModificationType::InsertSegment {
						id: segment_id,
						points: [end_point, start_point],
						handles: [None, None],
					};
					responses.add(GraphOperationMessage::Vector { layer: layer1, modification_type });
				}
			} else {
				// Different layers: merge first, then create segment
				merge_layers(document, layer1, layer2, responses);

				// Use the helper to defer the connection until after reorganization
				Self::defer_connect_points_by_position(document, layer1, start_point, layer2, end_point, layer1, responses);
			}
			return;
		}

		// If no points are selected, try to find a single continuous subpath in each layer to connect the endpoints of
		for &layer in self.selected_shape_state.keys() {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };

			let endpoints: Vec<PointId> = vector.anchor_endpoints().collect();

			if endpoints.len() == 2 {
				let start_point = endpoints[0];
				let end_point = endpoints[1];

				let segment_id = SegmentId::generate();
				let modification_type = VectorModificationType::InsertSegment {
					id: segment_id,
					points: [end_point, start_point],
					handles: [None, None],
				};
				responses.add(GraphOperationMessage::Vector { layer, modification_type });
			}
		}
	}

	/// Select/deselect the first point within the selection threshold.
	/// Returns a tuple of the points if found and the offset, or `None` otherwise.
	pub fn change_point_selection(
		&mut self,
		network_interface: &NodeNetworkInterface,
		mouse_position: DVec2,
		select_threshold: f64,
		extend_selection: bool,
		path_overlay_mode: PathOverlayMode,
		frontier_handles_info: Option<&HashMap<LayerNodeIdentifier, HashMap<SegmentId, Vec<PointId>>>>,
	) -> Option<Option<SelectedPointsInfo>> {
		if self.selected_shape_state.is_empty() {
			return None;
		}

		if let Some((layer, manipulator_point_id)) = self.find_nearest_visible_point_indices(network_interface, mouse_position, select_threshold, path_overlay_mode, frontier_handles_info) {
			let vector = network_interface.compute_modified_vector(layer)?;
			let point_position = vector.position_of(manipulator_point_id)?;

			let selected_shape_state = self.selected_shape_state.get(&layer)?;
			let already_selected = selected_shape_state.is_point_selected(manipulator_point_id);

			// Offset to snap the selected point to the cursor
			let offset = mouse_position
				- network_interface
					.document_metadata()
					.transform_to_viewport_if_feeds(layer, network_interface)
					.transform_point2(point_position);

			// This is selecting the manipulator only for now, next to generalize to points

			let retain_existing_selection = extend_selection || already_selected;
			if !retain_existing_selection {
				self.deselect_all_points();
				self.deselect_all_segments();
			}

			// Add to the selected points (deselect is managed in DraggingState, DragStop)
			let selected_shape_state = self.selected_shape_state.get_mut(&layer)?;
			selected_shape_state.select_point(manipulator_point_id);

			let points = self
				.selected_shape_state
				.iter()
				.flat_map(|(layer, state)| state.selected_points.iter().map(|&point_id| ManipulatorPointInfo { layer: *layer, point_id }))
				.collect();

			return Some(Some(SelectedPointsInfo { points, offset, vector }));
		}
		None
	}

	pub fn get_point_selection_state(
		&mut self,
		network_interface: &NodeNetworkInterface,
		mouse_position: DVec2,
		select_threshold: f64,
		path_overlay_mode: PathOverlayMode,
		frontier_handles_info: Option<&HashMap<LayerNodeIdentifier, HashMap<SegmentId, Vec<PointId>>>>,
		point_editing_mode: bool,
	) -> Option<(bool, Option<SelectedPointsInfo>)> {
		if self.selected_shape_state.is_empty() {
			return None;
		}

		if let Some((layer, manipulator_point_id)) = self.find_nearest_point_indices(network_interface, mouse_position, select_threshold) {
			// If not point editing mode then only handles are allowed to be dragged
			if !point_editing_mode && matches!(manipulator_point_id, ManipulatorPointId::Anchor(_)) {
				return None;
			}
			let vector = network_interface.compute_modified_vector(layer)?;
			let point_position = vector.position_of(manipulator_point_id)?;
			let selected_shape_state = self.selected_shape_state.get(&layer)?;
			// Check if point is visible under current overlay mode or not
			let selected_segments_for_layer = selected_segments_for_layer(&vector, selected_shape_state);
			let selected_points = self.selected_points().cloned().collect::<HashSet<_>>();
			let frontier_handles_for_layer = frontier_handles_info.and_then(|frontier_handles| frontier_handles.get(&layer));
			if !is_visible_point(
				manipulator_point_id,
				&vector,
				path_overlay_mode,
				frontier_handles_for_layer,
				&selected_segments_for_layer,
				&selected_points,
			) {
				return None;
			}

			let already_selected = selected_shape_state.is_point_selected(manipulator_point_id);

			// Offset to snap the selected point to the cursor
			let offset = mouse_position
				- network_interface
					.document_metadata()
					.transform_to_viewport_if_feeds(layer, network_interface)
					.transform_point2(point_position);

			// Gather current selection information
			let points = self
				.selected_shape_state
				.iter()
				.flat_map(|(layer, state)| state.selected_points.iter().map(|&point_id| ManipulatorPointInfo { layer: *layer, point_id }))
				.collect();

			let selection_info = SelectedPointsInfo { points, offset, vector };

			// Return the current selection state and info
			return Some((already_selected, Some(selection_info)));
		}

		None
	}

	pub fn select_anchor_point_by_id(&mut self, layer: LayerNodeIdentifier, id: PointId, extend_selection: bool) {
		if !extend_selection {
			self.deselect_all_points();
		}
		let point = ManipulatorPointId::Anchor(id);
		let Some(selected_state) = self.selected_shape_state.get_mut(&layer) else { return };
		selected_state.select_point(point);
	}

	/// Selects all anchors connected to the selected subpath, and deselects all handles, for the given layer.
	pub fn select_connected(&mut self, document: &DocumentMessageHandler, layer: LayerNodeIdentifier, mouse: DVec2, points: bool, segments: bool) {
		let Some(vector) = document.network_interface.compute_modified_vector(layer) else { return };
		let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
		let layer_mouse = to_viewport.inverse().transform_point2(mouse);
		let state = self.selected_shape_state.entry(layer).or_default();

		let mut selected_stack = Vec::new();
		// Find all subpaths that have been clicked
		for (groups, closed) in vector.stroke_manipulator_groups() {
			if bezpath_from_manipulator_groups(&groups, closed).contains(dvec2_to_point(layer_mouse))
				&& let Some(first) = groups.first()
			{
				selected_stack.push(first.id);
			}
		}
		state.clear_points();

		if selected_stack.is_empty() {
			// Fall back on just selecting all points/segments in the layer
			if points {
				for point in vector.anchor_points() {
					state.select_point(ManipulatorPointId::Anchor(point));
				}
			}
			if segments {
				for segment in vector.segment_ids() {
					state.select_segment(segment);
				}
			}
			return;
		}

		let mut connected_points = HashSet::new();

		while let Some(point) = selected_stack.pop() {
			if !connected_points.contains(&point) {
				connected_points.insert(point);
				selected_stack.extend(vector.connected_points(point));
			}
		}

		if points {
			connected_points.iter().for_each(|point| state.select_point(ManipulatorPointId::Anchor(*point)));
		}

		if segments {
			for (id, _, start, end) in vector.segment_iter() {
				if connected_points.contains(&start) || connected_points.contains(&end) {
					state.select_segment(id);
				}
			}
		}
	}

	/// Selects all anchors, and deselects all handles, for the given layer.
	pub fn select_all_anchors_in_layer(&mut self, document: &DocumentMessageHandler, layer: LayerNodeIdentifier) {
		let state = self.selected_shape_state.entry(layer).or_default();
		Self::select_all_anchors_in_layer_with_state(document, layer, state);
	}

	/// Selects all anchors, and deselects all handles, for the selected layers.
	pub fn select_all_anchors_in_selected_layers(&mut self, document: &DocumentMessageHandler) {
		for (&layer, state) in self.selected_shape_state.iter_mut() {
			Self::select_all_anchors_in_layer_with_state(document, layer, state);
		}
	}

	/// Selects all segments for the selected layers.
	pub fn select_all_segments_in_selected_layers(&mut self, document: &DocumentMessageHandler) {
		for (&layer, state) in self.selected_shape_state.iter_mut() {
			Self::select_all_segments_in_layer_with_state(document, layer, state);
		}
	}

	/// Grows the selection one step along each selected layer's topology, like Blender's Select More.
	/// Anchors sharing a segment with a selected anchor join it, as do segments sharing an endpoint with a selected segment.
	pub fn grow_selection_along_topology(&mut self, document: &DocumentMessageHandler) {
		for (&layer, state) in self.selected_shape_state.iter_mut() {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };

			let selected_anchors: Vec<PointId> = state.selected_points().filter_map(ManipulatorPointId::as_anchor).collect();
			for anchor in selected_anchors {
				for neighbor in vector.connected_points(anchor) {
					state.select_point(ManipulatorPointId::Anchor(neighbor));
				}
			}

			let selected_segment_ends: HashSet<PointId> = vector
				.segment_iter()
				.filter(|&(segment, ..)| state.is_segment_selected(segment))
				.flat_map(|(_, _, start, end)| [start, end])
				.collect();
			for (segment, _, start, end) in vector.segment_iter() {
				if selected_segment_ends.contains(&start) || selected_segment_ends.contains(&end) {
					state.select_segment(segment);
				}
			}
		}
	}

	/// Shrinks the selection one step along each selected layer's topology, like Blender's Select Less.
	/// Selected anchors sharing a segment with an unselected anchor leave it, as do selected segments sharing an endpoint with an unselected segment.
	pub fn shrink_selection_along_topology(&mut self, document: &DocumentMessageHandler) {
		for (&layer, state) in self.selected_shape_state.iter_mut() {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };

			let selected_anchors: HashSet<PointId> = state.selected_points().filter_map(ManipulatorPointId::as_anchor).collect();
			for &anchor in &selected_anchors {
				if vector.connected_points(anchor).any(|neighbor| !selected_anchors.contains(&neighbor)) {
					state.deselect_point(ManipulatorPointId::Anchor(anchor));
				}
			}

			let unselected_segment_ends: HashSet<PointId> = vector
				.segment_iter()
				.filter(|&(segment, ..)| !state.is_segment_selected(segment))
				.flat_map(|(_, _, start, end)| [start, end])
				.collect();
			for (segment, _, start, end) in vector.segment_iter() {
				if unselected_segment_ends.contains(&start) || unselected_segment_ends.contains(&end) {
					state.deselect_segment(segment);
				}
			}
		}
	}

	/// Internal helper function that selects all anchors, and deselects all handles, for a layer given its [`LayerNodeIdentifier`] and [`SelectedLayerState`].
	fn select_all_anchors_in_layer_with_state(document: &DocumentMessageHandler, layer: LayerNodeIdentifier, state: &mut SelectedLayerState) {
		let Some(vector) = document.network_interface.compute_modified_vector(layer) else { return };

		state.clear_points();

		for point in vector.anchor_points() {
			state.select_point(ManipulatorPointId::Anchor(point))
		}
	}

	/// Internal helper function that selects all segments, for a layer given its [`LayerNodeIdentifier`] and [`SelectedLayerState`].
	fn select_all_segments_in_layer_with_state(document: &DocumentMessageHandler, layer: LayerNodeIdentifier, state: &mut SelectedLayerState) {
		let Some(vector) = document.network_interface.compute_modified_vector(layer) else { return };

		for segment in vector.segment_ids() {
			state.select_segment(segment);
		}
	}

	/// Deselects all points (anchors and handles) across every selected layer.
	pub fn deselect_all_points(&mut self) {
		for state in self.selected_shape_state.values_mut() {
			state.selected_points.clear()
		}
	}

	/// Deselects all segments across every selected layer
	pub fn deselect_all_segments(&mut self) {
		for state in self.selected_shape_state.values_mut() {
			state.selected_segments.clear()
		}
	}

	pub fn update_selected_anchors_status(&mut self, status: bool) {
		for state in self.selected_shape_state.values_mut() {
			self.ignore_anchors = !status;
			state.ignore_anchors(status);
		}
	}

	pub fn update_selected_handles_status(&mut self, status: bool) {
		for state in self.selected_shape_state.values_mut() {
			self.ignore_handles = !status;
			state.ignore_handles(status);
		}
	}

	/// Deselects all the anchors across every selected layer.
	pub fn deselect_all_anchors(&mut self) {
		for state in self.selected_shape_state.values_mut() {
			let selected_anchor_points: Vec<ManipulatorPointId> = state.selected_points.iter().filter(|selected_point| selected_point.as_anchor().is_some()).cloned().collect();

			for point in selected_anchor_points {
				state.deselect_point(point);
			}
		}
	}

	/// Deselects all the handles across every selected layer.
	pub fn deselect_all_handles(&mut self) {
		for state in self.selected_shape_state.values_mut() {
			let selected_handle_points: Vec<ManipulatorPointId> = state.selected_points.iter().filter(|selected_point| selected_point.as_handle().is_some()).cloned().collect();

			for point in selected_handle_points {
				state.deselect_point(point);
			}
		}
	}

	/// Set the shapes we consider for selection, we will choose draggable manipulators from these shapes.
	pub fn set_selected_layers(&mut self, target_layers: Vec<LayerNodeIdentifier>) {
		self.selected_shape_state.retain(|layer_path, _| target_layers.contains(layer_path));
		for layer in target_layers {
			self.selected_shape_state.entry(layer).or_default();
		}
	}

	/// Returns an iterator over the currently selected layers to get their [`LayerNodeIdentifier`]s.
	pub fn selected_layers(&self) -> impl Iterator<Item = &LayerNodeIdentifier> {
		self.selected_shape_state.keys()
	}

	/// iterate over all selected layers in order from top to bottom
	/// # WARN
	/// iterate over all layers of the document
	pub fn sorted_selected_layers<'a>(&'a self, document_metadata: &'a DocumentMetadata) -> impl Iterator<Item = LayerNodeIdentifier> + 'a {
		document_metadata.all_layers().filter(|layer| self.selected_shape_state.contains_key(layer))
	}

	pub fn has_selected_layers(&self) -> bool {
		!self.selected_shape_state.is_empty()
	}

	/// Provide the currently selected points by reference.
	pub fn selected_points(&self) -> impl Iterator<Item = &'_ ManipulatorPointId> {
		self.selected_shape_state.values().flat_map(|state| &state.selected_points)
	}

	pub fn selected_segments(&self) -> impl Iterator<Item = &'_ SegmentId> {
		self.selected_shape_state.values().flat_map(|state| &state.selected_segments)
	}

	pub fn selected_points_in_layer(&self, layer: LayerNodeIdentifier) -> Option<&HashSet<ManipulatorPointId>> {
		self.selected_shape_state.get(&layer).map(|state| &state.selected_points)
	}

	pub fn selected_segments_in_layer(&self, layer: LayerNodeIdentifier) -> Option<&HashSet<SegmentId>> {
		self.selected_shape_state.get(&layer).map(|state| &state.selected_segments)
	}

	pub fn move_anchor(&self, point: PointId, vector: &VectorGeometry, delta: DVec2, layer: LayerNodeIdentifier, selected: Option<&SelectedLayerState>, responses: &mut VecDeque<Message>) {
		// Move anchor
		responses.add(GraphOperationMessage::Vector {
			layer,
			modification_type: VectorModificationType::ApplyPointDelta { point, delta },
		});

		// Move the other handle for a quadratic bezier
		for segment in vector.end_connected(point) {
			let Some((start, _end, path_segment)) = vector.segment_points_from_id(segment) else { continue };

			if let BezierHandles::Quadratic { handle } = segment_to_handles(&path_segment) {
				if selected.is_some_and(|selected| selected.is_point_selected(ManipulatorPointId::Anchor(start))) {
					continue;
				}

				let relative_position = handle - point_to_dvec2(path_segment.start()) + delta;
				let modification_type = VectorModificationType::SetHandlePosition {
					handle: HandleId::primary(segment),
					relative_position,
				};

				responses.add(GraphOperationMessage::Vector { layer, modification_type });
			}
		}
	}

	/// Moves a control point to a `new_position` in document space.
	/// Returns `Some(())` if successful and `None` otherwise.
	pub fn reposition_control_point(
		&self,
		point: &ManipulatorPointId,
		network_interface: &NodeNetworkInterface,
		new_position: DVec2,
		layer: LayerNodeIdentifier,
		responses: &mut VecDeque<Message>,
	) -> Option<()> {
		if self.is_point_ignored(point) {
			return None;
		}

		let vector = network_interface.compute_modified_vector(layer)?;
		let transform = network_interface.document_metadata().transform_to_document_if_feeds(layer, network_interface).inverse();
		let position = transform.transform_point2(new_position);
		let current_position = vector.position_of(*point)?;

		match *point {
			ManipulatorPointId::Anchor(anchor) => self.move_anchor(anchor, &vector, position - current_position, layer, None, responses),
			ManipulatorPointId::PrimaryHandle(_) | ManipulatorPointId::EndHandle(_) => {
				let handle = point.as_handle()?;

				// Set by its offset from the anchor, since a delta has no stored offset to add onto until the Path node edits this handle
				let relative_position = position - vector.anchor_position_of(*point)?;
				responses.add(GraphOperationMessage::Vector {
					layer,
					modification_type: handle.set_relative_position(relative_position),
				});

				if let Some(handles) = vector.smooth_pair_containing(handle) {
					let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}
			}
		}

		Some(())
	}

	/// Iterates over the selected manipulator groups excluding endpoints, returning whether their handles are all smooth or all sharp.
	/// Returns `None` if they're mixed or no points are selected. Symmetry isn't stored, so symmetric handles count as smooth.
	pub fn selected_handle_smoothness(&self, network_interface: &NodeNetworkInterface) -> Option<HandleSmoothness> {
		// This iterator contains a bool indicating whether or not selected points' manipulator groups have smooth handles.
		let mut points_smooth_status = self
			.selected_shape_state
			.iter()
			.map(|(&layer, selection_state)| (network_interface.compute_modified_vector(layer), selection_state))
			.flat_map(|(data, selection_state)| {
				selection_state.selected_points.iter().filter_map(move |&point| {
					let Some(data) = &data else { return None };
					let _ = data.handle_pair_of(point)?; // ignores the endpoints.
					Some(data.is_smooth(point))
				})
			});

		let first_is_smooth = points_smooth_status.next()?;
		if points_smooth_status.any(|point| first_is_smooth != point) {
			return None;
		}
		Some(if first_is_smooth { HandleSmoothness::Smooth } else { HandleSmoothness::Sharp })
	}

	pub fn convert_manipulator_handles_to_smooth(&self, vector: &VectorGeometry, point_id: PointId, responses: &mut VecDeque<Message>, layer: LayerNodeIdentifier) {
		let Some(anchor_position) = vector.position_of(ManipulatorPointId::Anchor(point_id)) else {
			return;
		};
		let handles = vector.all_connected(point_id).take(2).collect::<Vec<_>>();
		let non_zero_handles = handles.iter().filter(|handle| vector.handle_length(**handle) > 1e-6).count();
		let handle_segments = handles.iter().map(|handles| handles.segment).collect::<Vec<_>>();

		// Check if the anchor is connected to linear segments and has no handles
		let linear_segments = vector.connected_linear_segments(point_id) != 0;

		// Grab the next and previous manipulator groups, leaving out any on top of this anchor since its segment has no direction to smooth along
		let points = handles.iter().map(|handle| vector.other_point(handle.segment, point_id));
		let anchor_positions = points
			.map(|point| point.and_then(|point| vector.position_of(ManipulatorPointId::Anchor(point))))
			.map(|position| position.filter(|position| !position.abs_diff_eq(anchor_position, 1e-6)))
			.collect::<Vec<_>>();
		if !anchor_positions.is_empty() && anchor_positions.iter().all(Option::is_none) {
			return;
		}

		let mut segment_angle = 0.;
		let mut segment_count = 0.;

		for (segment, _) in handle_segments.iter().zip(&anchor_positions).filter(|(_, other_anchor)| other_anchor.is_some()) {
			let Some(angle) = calculate_segment_angle(point_id, *segment, vector, false) else {
				continue;
			};
			segment_angle += angle;
			segment_count += 1.;
		}

		// For a non-endpoint anchor, handles are perpendicular to the average tangent of adjacent segments.(Refer:https://github.com/GraphiteEditor/Graphite/pull/2620#issuecomment-2881501494)
		let mut handle_direction = if segment_count > 1. {
			segment_angle /= segment_count;
			segment_angle += std::f64::consts::FRAC_PI_2;
			DVec2::new(segment_angle.cos(), segment_angle.sin())
		} else {
			DVec2::new(segment_angle.cos(), segment_angle.sin())
		};

		// Make the handles smooth
		if let (Some(a), Some(b)) = (handles.first(), handles.get(1)) {
			let handles = [*a, *b];
			let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: true };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		}

		// Flip the vector if it is not facing towards the same direction as the anchor
		let [first, second] = [anchor_positions.first().copied().flatten(), anchor_positions.get(1).copied().flatten()];
		if first.is_some_and(|group| (group - anchor_position).normalize_or_zero().dot(handle_direction) < 0.)
			|| second.is_some_and(|group| (group - anchor_position).normalize_or_zero().dot(handle_direction) > 0.)
		{
			handle_direction *= -1.;
		}

		if non_zero_handles != 0 && !linear_segments {
			let [a, b] = handles.as_slice() else { return };
			let (non_zero_handle, zero_handle) = if vector.handle_length(*a) > 1e-6 { (a, b) } else { (b, a) };
			let Some(direction) = vector
				.position_of(non_zero_handle.to_manipulator_point())
				.and_then(|position| (position - anchor_position).try_normalize())
			else {
				return;
			};
			let new_position = -direction * vector.handle_length(*non_zero_handle);
			let modification_type = zero_handle.set_relative_position(new_position);
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		} else {
			// Push both in and out handles into the correct position
			for ((handle, sign), other_anchor) in handles.iter().zip([1., -1.]).zip(&anchor_positions) {
				let Some(anchor_vector) = other_anchor.map(|position| position - anchor_position) else {
					continue;
				};

				let Some(unit_vector) = anchor_vector.try_normalize() else {
					continue;
				};

				let projection = anchor_vector.length() * HANDLE_LENGTH_FACTOR * handle_direction.dot(unit_vector).abs();

				let new_position = handle_direction * projection * sign;
				let modification_type = handle.set_relative_position(new_position);
				responses.add(GraphOperationMessage::Vector { layer, modification_type });

				// Create the opposite handle if it doesn't exist (if it is not a cubic segment)
				if vector.position_of(handle.opposite().to_manipulator_point()).is_none() {
					let modification_type = handle.opposite().set_relative_position(DVec2::ZERO);
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}
			}
		}
	}

	/// Makes all selected points smooth while moving the handles to ensure their 180° angle separation.
	/// If only one handle is selected, the other handle will be moved to match the angle of the selected handle.
	/// If both or neither handles are selected, the angle of both handles will be averaged from their current angles, weighted by their lengths.
	/// Assumes all selected manipulators have handles that are still sharp.
	///
	/// For vector meshes, the unpaired handle which is nearest in the direction of 180° angle separation becomes smooth with the current handle.
	/// If there is no such handle, nothing happens.
	pub fn convert_selected_manipulators_to_smooth_handles(&self, responses: &mut VecDeque<Message>, document: &DocumentMessageHandler) {
		let mut skip_set = HashSet::new();

		for (&layer, layer_state) in self.selected_shape_state.iter() {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };
			let transform = document.metadata().transform_to_document_if_feeds(layer, &document.network_interface);

			for &point in layer_state.selected_points.iter() {
				// Skip a point which has more than 2 segments connected (vector meshes)
				if let ManipulatorPointId::Anchor(anchor) = point
					&& vector.all_connected(anchor).count() > 2
				{
					continue;
				}

				// Here we take handles as the current handle and the most opposite unpaired handle

				let is_handle_smooth = |handle: HandleId| -> bool { vector.is_smooth(handle.to_manipulator_point()) };

				let other_handles = if matches!(point, ManipulatorPointId::Anchor(_)) {
					vector.handle_pair_of(point)
				} else {
					let Some(anchor) = vector.anchor_position_of(point) else { continue };
					let Some(orig_handle_pos) = vector.position_of(point) else { continue };
					let Some(v_orig) = (orig_handle_pos - anchor).try_normalize() else { continue };

					vector.all_connected_handles_of(point).and_then(|handles| {
						let mut unpaired_handles = handles.iter().filter(|&handle| !is_handle_smooth(*handle)).clone().collect::<Vec<_>>();

						// Skip handles with no position or with the same position as the anchor
						unpaired_handles.retain(|&handle| {
							let Some(handle) = vector.position_of(handle.to_manipulator_point()) else { return false };
							(handle - anchor).is_non_zero()
						});

						// Find the most opposite handle (maximum absolute angle from the original)
						let most_opposite = unpaired_handles.into_iter().max_by(|&handle_a, &handle_b| {
							let [Some(angle_a), Some(angle_b)] = [handle_a, handle_b].map(|handle| vector.position_of(handle.to_manipulator_point()).and_then(|pos| v_orig.try_angle_to(pos - anchor)))
							else {
								error!("invalid handles (e.g. no handle or zero length) should be filtered above");
								return core::cmp::Ordering::Equal;
							};
							angle_a.abs().total_cmp(&angle_b.abs())
						});

						let current = match point {
							ManipulatorPointId::EndHandle(segment) => HandleId::end(segment),
							ManipulatorPointId::PrimaryHandle(segment) => HandleId::primary(segment),
							ManipulatorPointId::Anchor(_) => unreachable!(),
						};

						most_opposite.map(|&other| [current, other])
					})
				};

				let Some(handles) = other_handles else { continue };

				if skip_set.contains(&handles) || skip_set.contains(&[handles[1], handles[0]]) {
					continue;
				};

				skip_set.insert(handles);

				let [selected0, selected1] = handles.map(|handle| layer_state.selected_points.contains(&handle.to_manipulator_point()));
				let handle_positions = handles.map(|handle| vector.position_of(handle.to_manipulator_point()));

				let Some(anchor_id) = vector.anchor_of(point) else { continue };
				let Some(anchor) = vector.position_from_id(anchor_id) else { continue };

				let anchor_points = handles.map(|handle| vector.other_point(handle.segment, anchor_id));
				let anchor_positions = anchor_points.map(|point| point.and_then(|point| vector.position_from_id(point)));

				// If one handle is selected (but both exist), only move the other handle
				if let (true, [Some(pos0), Some(pos1)]) = ((selected0 ^ selected1), handle_positions) {
					let [(_selected_handle, selected_position), (unselected_handle, unselected_position)] = if selected0 {
						[(handles[0], pos0), (handles[1], pos1)]
					} else {
						[(handles[1], pos1), (handles[0], pos0)]
					};
					let direction = transform
						.transform_vector2(anchor - selected_position)
						.try_normalize()
						.unwrap_or_else(|| transform.transform_vector2(unselected_position - anchor).normalize_or_zero());

					let length = transform.transform_vector2(unselected_position - anchor).length();
					let position = transform.inverse().transform_vector2(direction * length);
					let modification_type = unselected_handle.set_relative_position(position);
					if (anchor - selected_position).length() > 1e-6 {
						responses.add(GraphOperationMessage::Vector { layer, modification_type });
					}
				}
				// If both handles are selected, average the angles of the handles
				else {
					// We could normalize these directions?
					let mut handle_directions = handle_positions.map(|handle| handle.map(|handle| handle - anchor));

					let mut normalized = handle_directions[0].and_then(|a| handle_directions[1].and_then(|b| (a - b).try_normalize()));

					if normalized.is_none() || handle_directions.iter().any(|&d| d.is_some_and(|d| d.length_squared() < f64::EPSILON * 1e5)) {
						handle_directions = anchor_positions.map(|relative_anchor| relative_anchor.map(|relative_anchor| (relative_anchor - anchor) / 3.));
						normalized = handle_directions[0].and_then(|a| handle_directions[1].and_then(|b| (a - b).try_normalize()))
					}
					let Some(normalized) = normalized else { continue };

					// Push both in and out handles into the correct position
					for (index, sign) in [(0, 1.), (1, -1.)] {
						let Some(direction) = handle_directions[index] else { continue };
						let new_position = direction.length() * normalized * sign;
						let modification_type = handles[index].set_relative_position(new_position);
						responses.add(GraphOperationMessage::Vector { layer, modification_type });

						// Create the opposite handle if it doesn't exist (if it is not a cubic segment)
						if vector.position_of(handles[index].opposite().to_manipulator_point()).is_none() {
							let modification_type = handles[index].opposite().set_relative_position(DVec2::ZERO);
							responses.add(GraphOperationMessage::Vector { layer, modification_type });
						}
					}
				}
				let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: true };
				responses.add(GraphOperationMessage::Vector { layer, modification_type });
			}
		}
	}

	/// Move the selected points and segments by dragging the mouse.
	#[allow(clippy::too_many_arguments)]
	pub fn move_selected_points_and_segments(
		&self,
		handle_lengths: Option<OpposingHandleLengths>,
		document: &DocumentMessageHandler,
		delta: DVec2,
		symmetric: bool,
		in_viewport_space: bool,
		was_alt_dragging: bool,
		opposite_handle_position: Option<DVec2>,
		skip_opposite_handle: bool,
		responses: &mut VecDeque<Message>,
	) {
		for (&layer, state) in &self.selected_shape_state {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };

			let opposing_handles = handle_lengths.as_ref().and_then(|handle_lengths| handle_lengths.get(&layer));

			let transform_to_viewport_space = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
			let transform_to_document_space = document.metadata().transform_to_document_if_feeds(layer, &document.network_interface);
			let delta_transform = if in_viewport_space {
				transform_to_viewport_space
			} else {
				DAffine2::from_angle(document.document_ptz.tilt()) * transform_to_document_space
			};
			let delta = delta_transform.inverse().transform_vector2(delta);

			// Make a new set of anchor points which needs to be moved
			let mut affected_points = state.selected_points.clone();

			for (segment_id, _, start, end) in vector.segment_iter() {
				if state.is_segment_selected(segment_id) {
					affected_points.insert(ManipulatorPointId::Anchor(start));
					affected_points.insert(ManipulatorPointId::Anchor(end));
				}
			}

			for &point in affected_points.iter() {
				if self.is_point_ignored(&point) {
					continue;
				}

				let handle = match point {
					ManipulatorPointId::Anchor(point) => {
						self.move_anchor(point, &vector, delta, layer, Some(state), responses);
						continue;
					}
					ManipulatorPointId::PrimaryHandle(segment) => HandleId::primary(segment),
					ManipulatorPointId::EndHandle(segment) => HandleId::end(segment),
				};

				let Some(anchor_id) = vector.anchor_of(point) else { continue };
				if state.is_point_selected(ManipulatorPointId::Anchor(anchor_id)) {
					continue;
				}

				let Some(anchor_position) = vector.position_from_id(anchor_id) else { continue };

				let Some(handle_position) = vector.position_of(point) else { continue };
				let handle_position = handle_position + delta;

				let modification_type = handle.set_relative_position(handle_position - anchor_position);

				responses.add(GraphOperationMessage::Vector { layer, modification_type });

				let Some(other) = vector.other_smooth_handle(handle) else { continue };

				if skip_opposite_handle {
					continue;
				}

				if state.is_point_selected(other.to_manipulator_point()) {
					// Dragging both smooth handles without their anchor has to break them
					let handles = [handle, other];
					let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
					continue;
				}

				let new_relative = if symmetric {
					-(handle_position - anchor_position)
				}
				// If the handle is very close to the anchor, return the original position
				else if (handle_position - anchor_position).length_squared() < f64::EPSILON * 1e5 {
					let Some(opposite_handle_position) = opposite_handle_position else { continue };
					opposite_handle_position - anchor_position
				} else {
					// TODO: Is this equivalent to `transform_to_document_space`? If changed, the before and after should be tested.
					let transform = document.metadata().document_to_viewport.inverse() * transform_to_viewport_space;
					let Some(other_position) = vector.position_of(other.to_manipulator_point()) else {
						continue;
					};
					let direction = transform.transform_vector2(handle_position - anchor_position).try_normalize();
					let opposing_handle = opposing_handles.and_then(|handles| handles.get(&other));
					let length = opposing_handle.copied().unwrap_or_else(|| transform.transform_vector2(other_position - anchor_position).length());
					direction.map_or(other_position - anchor_position, |direction| transform.inverse().transform_vector2(-direction * length))
				};

				if !was_alt_dragging {
					let modification_type = other.set_relative_position(new_relative);
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}
			}
		}
	}

	/// The opposing handle lengths.
	pub fn opposing_handle_lengths(&self, document: &DocumentMessageHandler) -> OpposingHandleLengths {
		self.selected_shape_state
			.iter()
			.filter_map(|(&layer, state)| {
				let vector = document.network_interface.compute_modified_vector(layer)?;
				let transform = document.metadata().transform_to_document_if_feeds(layer, &document.network_interface);
				let opposing_handle_lengths = vector
					.smooth_pairs()
					.into_iter()
					.filter_map(|handles| {
						// We will keep track of the opposing handle length when:
						// i) Exactly one handle is selected.
						// ii) The anchor is not selected.

						let anchor = vector.anchor_of(handles[0].to_manipulator_point())?;
						let anchor_selected = state.is_point_selected(ManipulatorPointId::Anchor(anchor));
						if anchor_selected {
							return None;
						}

						let handles_selected = handles.map(|handle| state.is_point_selected(handle.to_manipulator_point()));

						let other = match handles_selected {
							[true, false] => handles[1],
							[false, true] => handles[0],
							_ => return None,
						};

						let opposing_handle_position = vector.position_of(other.to_manipulator_point())?;
						let anchor_position = vector.position_from_id(anchor)?;

						let opposing_handle_length = transform.transform_vector2(opposing_handle_position - anchor_position).length();
						Some((other, opposing_handle_length))
					})
					.collect::<HashMap<_, _>>();
				Some((layer, opposing_handle_lengths))
			})
			.collect::<HashMap<_, _>>()
	}

	pub fn dissolve_segment(&self, responses: &mut VecDeque<Message>, layer: LayerNodeIdentifier, vector: &VectorGeometry, segment: SegmentId, points: [PointId; 2]) {
		// Checking which point is terminal point
		let is_point1_terminal = vector.connected_count(points[0]) == 1;
		let is_point2_terminal = vector.connected_count(points[1]) == 1;

		// Delete the segment and terminal points
		let modification_type = VectorModificationType::RemoveSegment { id: segment };
		responses.add(GraphOperationMessage::Vector { layer, modification_type });
		for handles in vector.smooth_pairs().into_iter().filter(|handles| handles.iter().any(|handle| handle.segment == segment)) {
			let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		}

		if is_point1_terminal {
			let modification_type = VectorModificationType::RemovePoint { id: points[0] };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		}
		if is_point2_terminal {
			let modification_type = VectorModificationType::RemovePoint { id: points[1] };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		}
	}

	fn dissolve_anchor(anchor: PointId, responses: &mut VecDeque<Message>, layer: LayerNodeIdentifier, vector: &VectorGeometry) -> Option<[(HandleId, PointId); 2]> {
		// Delete point
		let modification_type = VectorModificationType::RemovePoint { id: anchor };
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		// Delete connected segments
		let smooth_pairs = vector.smooth_pairs();
		for HandleId { segment, .. } in vector.all_connected(anchor) {
			let modification_type = VectorModificationType::RemoveSegment { id: segment };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
			for handles in smooth_pairs.iter().copied().filter(|handles| handles.iter().any(|handle| handle.segment == segment)) {
				let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
				responses.add(GraphOperationMessage::Vector { layer, modification_type });
			}
		}

		// Add in new segment if possible, running on from the segment that arrives at the anchor into the one that leaves it
		let mut handles = vector.handle_pair_of(ManipulatorPointId::Anchor(anchor))?;
		if handles[0].ty != HandleType::End || handles[1].ty != HandleType::Primary {
			handles.reverse();
		}
		let opposites = handles.map(|handle| handle.opposite());

		let [Some(start), Some(end)] = opposites.map(|opposite| vector.anchor_of(opposite.to_manipulator_point())) else {
			return None;
		};
		Some([(handles[0], start), (handles[1], end)])
	}

	/// Places a handle on top of its anchor, which breaks its smooth pair with the opposite handle.
	fn retract_handle(handle: HandleId, layer: LayerNodeIdentifier, smooth_pairs: &[[HandleId; 2]], responses: &mut VecDeque<Message>) {
		let modification_type = handle.set_relative_position(DVec2::ZERO);
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		for &handles in smooth_pairs.iter().filter(|handles| handles.contains(&handle)) {
			let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		}
	}

	/// Dissolve the selected points.
	pub fn delete_selected_points(&mut self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>, start_transaction: bool) {
		let mut transaction_started = false;

		for (&layer, state) in &mut self.selected_shape_state {
			let mut missing_anchors = HashMap::new();
			let mut deleted_anchors = HashSet::new();
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };
			let smooth_pairs = vector.smooth_pairs();
			let path_beginnings = vector.path_beginnings();

			let selected_segments = &state.selected_segments;

			for point in std::mem::take(&mut state.selected_points) {
				if !transaction_started && start_transaction {
					responses.add(DocumentMessage::AddTransaction);
					transaction_started = true;
				}

				match point {
					ManipulatorPointId::Anchor(anchor) => {
						if let Some(handles) = Self::dissolve_anchor(anchor, responses, layer, &vector)
							&& !vector.all_connected(anchor).any(|a| selected_segments.contains(&a.segment))
							&& vector.all_connected(anchor).count() <= 2
						{
							missing_anchors.insert(anchor, handles);
						}
						deleted_anchors.insert(anchor);
					}
					ManipulatorPointId::PrimaryHandle(_) | ManipulatorPointId::EndHandle(_) => {
						let Some(handle) = point.as_handle() else { continue };
						Self::retract_segment_handle(&vector, handle, layer, &smooth_pairs, responses);
					}
				}
			}

			let mut visited = Vec::new();
			while let Some((anchor, handles)) = missing_anchors.keys().next().copied().and_then(|id| missing_anchors.remove_entry(&id)) {
				visited.push(anchor);

				// If the adjacent point is just this point then skip
				let mut handles = handles.map(|handle| (handle.1 != anchor).then_some(handle));

				// If the adjacent points are themselves being deleted, then repeatedly visit the newest adjacent points.
				for handle in &mut handles {
					while let Some((point, connected)) = (*handle).and_then(|(_, point)| missing_anchors.remove_entry(&point)) {
						visited.push(point);

						*handle = connected.into_iter().find(|(_, point)| !visited.contains(point));
					}
				}

				let [Some(start), Some(end)] = handles else { continue };

				// Avoid reconnecting to points that are being deleted (this can happen if a whole loop is deleted)
				if deleted_anchors.contains(&start.1) || deleted_anchors.contains(&end.1) {
					continue;
				}

				// Avoid reconnecting to points which have adjacent segments selected

				// Grab the handles from the opposite side of the segment(s) being deleted and make it relative to the anchor
				let [handle_start, handle_end] = [start, end].map(|(handle, _)| {
					let handle = handle.opposite();
					let handle_position = vector.position_of(handle.to_manipulator_point());
					let relative_position = vector.anchor_of(handle.to_manipulator_point()).and_then(|anchor| vector.position_from_id(anchor));
					handle_position.and_then(|handle| relative_position.map(|relative| handle - relative)).unwrap_or_default()
				});

				// Without a handle on either side, the joined segment is a straight line
				let straight = handle_start == DVec2::ZERO && handle_end == DVec2::ZERO;
				let handles = if straight { [None; 2] } else { [Some(handle_start), Some(handle_end)] };

				let segment = start.0.segment;

				let modification_type = VectorModificationType::InsertSegment {
					id: segment,
					points: [start.1, end.1],
					handles,
				};

				responses.add(GraphOperationMessage::Vector { layer, modification_type });

				// Removing the segment dropped its mark as the beginning of a path, which the reconnection takes over
				if path_beginnings.contains(&segment) {
					let modification_type = VectorModificationType::SetPathBreak { segment, breaks: true };
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}

				for &handles in &smooth_pairs {
					if !handles.iter().any(|&handle| handle == start.0.opposite() || handle == end.0.opposite()) {
						continue;
					}

					let Some(anchor) = vector.anchor_of(handles[0].to_manipulator_point()) else { continue };
					let Some(other) = handles.iter().find(|&&handle| handle != start.0.opposite() && handle != end.0.opposite()) else {
						continue;
					};

					let handle_ty = if anchor == start.1 {
						HandleId::primary(segment)
					} else if anchor == end.1 {
						HandleId::end(segment)
					} else {
						continue;
					};
					let handles = [*other, handle_ty];
					let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: true };

					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}
			}
		}
	}

	pub fn delete_selected_segments(&mut self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>, start_transaction: bool) -> bool {
		let mut transaction_started = false;

		for (&layer, state) in &self.selected_shape_state {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };

			for (segment, _, start, end) in vector.segment_iter() {
				if state.selected_segments.contains(&segment) {
					if start_transaction && !transaction_started {
						responses.add(DocumentMessage::AddTransaction);
						transaction_started = true;
					}
					self.dissolve_segment(responses, layer, &vector, segment, [start, end]);
				}
			}
		}

		transaction_started
	}

	pub fn delete_hanging_selected_anchors(&mut self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>, start_transaction: bool) {
		let mut transaction_started = false;

		for (&layer, state) in &self.selected_shape_state {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };

			for point in &state.selected_points {
				if let ManipulatorPointId::Anchor(anchor) = point
					&& vector.all_connected(*anchor).all(|segment| state.is_segment_selected(segment.segment))
				{
					if !transaction_started && start_transaction {
						responses.add(DocumentMessage::AddTransaction);
						transaction_started = true
					}
					let modification_type = VectorModificationType::RemovePoint { id: *anchor };
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}
			}
		}
	}

	/// Cut the path at each selected anchor, giving every segment there its own anchor. Selected handles are ignored.
	/// Note: this also adds a history transaction if there is some change in state.
	pub fn break_path_at_selected_point(&self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let mut transaction_started = false;

		for (&layer, state) in &self.selected_shape_state {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };
			let smooth_pairs = vector.smooth_pairs();

			for point in state.selected_points.iter().filter_map(|point| point.as_anchor()) {
				let Some(pos) = vector.position_from_id(point) else { continue };

				let mut used_initial_point = false;
				for handle in vector.all_connected(point) {
					// Break the smooth handles
					for &handles in &smooth_pairs {
						if !transaction_started {
							responses.add(DocumentMessage::AddTransaction);
							transaction_started = true;
						}

						if handles.contains(&handle) {
							let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
							responses.add(GraphOperationMessage::Vector { layer, modification_type });
						}
					}

					// Keep the existing point for the first segment
					if !used_initial_point {
						used_initial_point = true;
						continue;
					}

					if !transaction_started {
						responses.add(DocumentMessage::AddTransaction);
						transaction_started = true;
					}

					// Create new point
					let id = PointId::generate();
					let modification_type = VectorModificationType::InsertPoint { id, position: pos };

					responses.add(GraphOperationMessage::Vector { layer, modification_type });

					// Update segment
					let modification_type = VectorModificationType::SetEndpoint { handle, id };

					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}
			}
		}
	}

	/// Delete the selected anchors and their adjacent segments, without joining their neighbors, and retract the selected handles as [`Self::delete_selected_points`] does.
	/// Note: this also adds a history transaction if there is some change in state, and true is returned if so.
	pub fn delete_point_and_break_path(&mut self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) -> bool {
		let mut transaction_started = false;

		for (&layer, state) in &mut self.selected_shape_state {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };
			let smooth_pairs = vector.smooth_pairs();

			let selected_points = std::mem::take(&mut state.selected_points);
			let deleted_anchors = selected_points.iter().filter_map(|point| point.as_anchor()).collect::<HashSet<_>>();

			// A handle has no anchor of its own to delete, so it's only retracted, unless a deleted anchor takes its segment with it
			let segment_survives = |segment: SegmentId| {
				vector
					.segment_points_from_id(segment)
					.is_some_and(|(start, end, _)| !deleted_anchors.contains(&start) && !deleted_anchors.contains(&end))
			};

			for point in selected_points {
				if point.as_handle().is_some_and(|handle| !segment_survives(handle.segment)) {
					continue;
				}

				if !transaction_started {
					responses.add(DocumentMessage::AddTransaction);
					transaction_started = true;
				}

				match point {
					ManipulatorPointId::Anchor(anchor) => {
						let modification_type = VectorModificationType::RemovePoint { id: anchor };
						responses.add(GraphOperationMessage::Vector { layer, modification_type });

						for HandleId { segment, .. } in vector.all_connected(anchor) {
							let modification_type = VectorModificationType::RemoveSegment { id: segment };
							responses.add(GraphOperationMessage::Vector { layer, modification_type });
						}
					}
					ManipulatorPointId::PrimaryHandle(_) | ManipulatorPointId::EndHandle(_) => {
						let Some(handle) = point.as_handle() else { continue };
						Self::retract_segment_handle(&vector, handle, layer, &smooth_pairs, responses);
					}
				}
			}
		}

		transaction_started
	}

	/// Breaks the smooth handles of the selected anchors and handles.
	pub fn break_selected_smooth_handles(&self, network_interface: &NodeNetworkInterface, responses: &mut VecDeque<Message>) {
		for (&layer, state) in &self.selected_shape_state {
			let Some(vector) = network_interface.compute_modified_vector(layer) else { continue };
			let smooth_pairs = vector.smooth_pairs();

			for &point in &state.selected_points {
				if let ManipulatorPointId::Anchor(point) = point {
					for connected in vector.all_connected(point) {
						if let Some(&handles) = smooth_pairs.iter().find(|pair| pair.contains(&connected)) {
							let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
							responses.add(GraphOperationMessage::Vector { layer, modification_type });
						}
					}
				} else if let Some(handle) = point.as_handle()
					&& let Some(handles) = vector.smooth_pair_containing(handle)
				{
					let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}
			}
		}
	}

	/// Find a [ManipulatorPoint] that is within the selection threshold and return the layer path, an index to the [ManipulatorGroup], and an enum index for [ManipulatorPoint].
	pub fn find_nearest_point_indices(&mut self, network_interface: &NodeNetworkInterface, mouse_position: DVec2, select_threshold: f64) -> Option<(LayerNodeIdentifier, ManipulatorPointId)> {
		if self.selected_shape_state.is_empty() {
			return None;
		}

		let select_threshold_squared = select_threshold * select_threshold;

		// Find the closest control point among all elements of shapes_to_modify
		for &layer in self.selected_shape_state.keys() {
			if let Some((manipulator_point_id, distance_squared)) = Self::closest_point_in_layer(network_interface, layer, mouse_position) {
				// Choose the first point under the threshold
				if distance_squared < select_threshold_squared {
					trace!("Selecting... manipulator point: {manipulator_point_id:?}");
					return Some((layer, manipulator_point_id));
				}
			}
		}

		None
	}

	pub fn find_nearest_visible_point_indices(
		&mut self,
		network_interface: &NodeNetworkInterface,
		mouse_position: DVec2,
		select_threshold: f64,
		path_overlay_mode: PathOverlayMode,
		frontier_handles_info: Option<&HashMap<LayerNodeIdentifier, HashMap<SegmentId, Vec<PointId>>>>,
	) -> Option<(LayerNodeIdentifier, ManipulatorPointId)> {
		if self.selected_shape_state.is_empty() {
			return None;
		}

		let select_threshold_squared = select_threshold.powi(2);

		// Find the closest control point among all elements of shapes_to_modify
		for &layer in self.selected_shape_state.keys() {
			if let Some((manipulator_point_id, distance_squared)) = Self::closest_point_in_layer(network_interface, layer, mouse_position) {
				// Choose the first point under the threshold
				if distance_squared < select_threshold_squared {
					// Check if point is visible in current PathOverlayMode
					let vector = network_interface.compute_modified_vector(layer)?;
					let Some(state) = self.selected_shape_state.get(&layer) else { continue };
					let selected_segments = selected_segments_for_layer(&vector, state);
					let selected_points = self.selected_points().cloned().collect::<HashSet<_>>();
					let frontier_handles_for_layer = frontier_handles_info.and_then(|handles_info| handles_info.get(&layer));
					if !is_visible_point(manipulator_point_id, &vector, path_overlay_mode, frontier_handles_for_layer, &selected_segments, &selected_points) {
						return None;
					}

					return Some((layer, manipulator_point_id));
				}
			}
		}

		None
	}

	// TODO Use quadtree or some equivalent spatial acceleration structure to improve this to O(log(n))
	/// Find the closest manipulator, manipulator point, and distance so we can select path elements.
	/// Brute force comparison to determine which manipulator (handle or anchor) we want to select taking O(n) time.
	/// Return value is an `Option` of the tuple representing `(ManipulatorPointId, distance squared)`.
	fn closest_point_in_layer(network_interface: &NodeNetworkInterface, layer: LayerNodeIdentifier, pos: glam::DVec2) -> Option<(ManipulatorPointId, f64)> {
		let mut closest_distance_squared: f64 = f64::MAX;
		let mut manipulator_point = None;

		let vector = network_interface.compute_modified_vector(layer)?;
		let viewspace = network_interface.document_metadata().transform_to_viewport_if_feeds(layer, network_interface);

		// Handles
		for (segment_id, segment, _, _) in vector.segment_iter() {
			let segment = Affine::new(viewspace.to_cols_array()) * segment;
			let handles = segment_to_handles(&segment);
			let segment_start = point_to_dvec2(segment.start());
			let segment_end = point_to_dvec2(segment.end());
			let valid = |handle: DVec2, control: DVec2| handle.distance_squared(control) > crate::consts::HIDE_HANDLE_DISTANCE.powi(2);

			if let Some(primary_handle) = handles.start()
				&& valid(primary_handle, segment_start)
				&& (handles.end().is_some() || valid(primary_handle, segment_end))
				&& primary_handle.distance_squared(pos) <= closest_distance_squared
			{
				closest_distance_squared = primary_handle.distance_squared(pos);
				manipulator_point = Some(ManipulatorPointId::PrimaryHandle(segment_id));
			}
			if let Some(end_handle) = handles.end()
				&& valid(end_handle, segment_end)
				&& end_handle.distance_squared(pos) <= closest_distance_squared
			{
				closest_distance_squared = end_handle.distance_squared(pos);
				manipulator_point = Some(ManipulatorPointId::EndHandle(segment_id));
			}
		}

		// Anchors
		for (id, point) in vector.anchors() {
			let point = viewspace.transform_point2(point);

			if point.distance_squared(pos) <= closest_distance_squared {
				closest_distance_squared = point.distance_squared(pos);
				manipulator_point = Some(ManipulatorPointId::Anchor(id));
			}
		}

		manipulator_point.map(|id| (id, closest_distance_squared))
	}

	/// Find the `t` value along the path segment we have clicked upon, together with that segment ID.
	fn closest_segment(&self, network_interface: &NodeNetworkInterface, layer: LayerNodeIdentifier, position: glam::DVec2, tolerance: f64) -> Option<ClosestSegment> {
		let transform = network_interface.document_metadata().transform_to_viewport_if_feeds(layer, network_interface);
		let layer_pos = (transform.matrix2.determinant().abs() >= f64::EPSILON).then(|| transform.inverse().transform_point2(position))?;

		let tolerance = tolerance + 0.5;

		let mut closest = None;
		let mut closest_distance_squared: f64 = tolerance * tolerance;

		let vector = network_interface.compute_modified_vector(layer)?;
		let smooth_pairs = vector.smooth_pairs();

		for (segment_id, mut segment, start, end) in vector.segment_iter() {
			// Convert to linear if handles are on top of control points (should be done before calculating t)
			let PathSegPoints { p0: _, p1, p2, p3: _ } = pathseg_points(segment);
			if let (Some(p1), Some(p2)) = (p1, p2) {
				let segment_points = pathseg_points(segment);
				if p1.abs_diff_eq(segment_points.p0, f64::EPSILON * 100.) && p2.abs_diff_eq(segment_points.p3, f64::EPSILON * 100.) {
					segment = PathSeg::Line(Line::new(segment.start(), segment.end()));
				}
			}

			let t = segment.nearest(dvec2_to_point(layer_pos), DEFAULT_ACCURACY).t;
			let layerspace = point_to_dvec2(segment.eval(t));

			let screenspace = transform.transform_point2(layerspace);
			let distance_squared = screenspace.distance_squared(position);

			if distance_squared < closest_distance_squared {
				closest_distance_squared = distance_squared;

				let primary_handle = smooth_pairs.iter().copied().find(|handles| handles.contains(&HandleId::primary(segment_id)));
				let end_handle = smooth_pairs.iter().copied().find(|handles| handles.contains(&HandleId::end(segment_id)));
				let primary_handle = primary_handle.and_then(|handles| handles.into_iter().find(|handle| handle.segment != segment_id));
				let end_handle = end_handle.and_then(|handles| handles.into_iter().find(|handle| handle.segment != segment_id));

				closest = Some(ClosestSegment {
					segment: segment_id,
					bezier: segment,
					points: [start, end],
					other_smooth_handles: [primary_handle, end_handle],
					begins_path: false,
					t,
					bezier_point_to_viewport: screenspace,
					layer,
				});
			}
		}

		if let Some(closest) = &mut closest {
			closest.begins_path = vector.path_beginnings().contains(&closest.segment);
		}

		closest
	}

	/// find closest to the position segment on selected layers. If there is more than one layers with close enough segment it return upper from them
	pub fn upper_closest_segment(&self, network_interface: &NodeNetworkInterface, position: glam::DVec2, tolerance: f64) -> Option<ClosestSegment> {
		let closest_seg = |layer| self.closest_segment(network_interface, layer, position, tolerance);
		match self.selected_shape_state.len() {
			0 => None,
			1 => self.selected_layers().next().copied().and_then(closest_seg),
			_ => self.sorted_selected_layers(network_interface.document_metadata()).find_map(closest_seg),
		}
	}

	pub fn get_dragging_state(&self, network_interface: &NodeNetworkInterface) -> PointSelectState {
		for &layer in self.selected_shape_state.keys() {
			let Some(vector) = network_interface.compute_modified_vector(layer) else { continue };

			for point in self.selected_points() {
				if point.as_anchor().is_some() {
					return PointSelectState::Anchor;
				}
				if vector.handle_pair_of(*point).is_some() {
					return PointSelectState::HandleWithPair;
				}
			}
		}
		PointSelectState::HandleNoPair
	}

	/// Returns true if at least one handle with pair is selected
	pub fn handle_with_pair_selected(&mut self, network_interface: &NodeNetworkInterface) -> bool {
		for &layer in self.selected_shape_state.keys() {
			let Some(vector) = network_interface.compute_modified_vector(layer) else { continue };

			for point in self.selected_points() {
				if point.as_anchor().is_some() {
					return false;
				}
				if vector.handle_pair_of(*point).is_some() {
					return true;
				}
			}
		}

		false
	}

	/// Moves the selection from each selected handle to the next handle around its anchor.
	pub fn alternate_selected_handles(&mut self, network_interface: &NodeNetworkInterface) {
		let mut handles_to_update = Vec::new();

		for &layer in self.selected_shape_state.keys() {
			let Some(vector) = network_interface.compute_modified_vector(layer) else { continue };

			for point in self.selected_points() {
				if point.as_anchor().is_some() {
					continue;
				}

				if let Some(other_handles) = vector.all_connected_handles_of(*point) {
					let Some(anchor) = vector.anchor_position_of(*point) else { continue };
					let Some(orig_handle_pos) = vector.position_of(*point) else { continue };
					let Some(v_orig) = (orig_handle_pos - anchor).try_normalize() else { continue };

					// Find the next closest handle in the clockwise sense
					let mut candidates = other_handles.clone();

					// Skip handles with no position or with the same position as the anchor
					candidates.retain(|&handle| {
						let Some(handle) = vector.position_of(handle.to_manipulator_point()) else { return false };
						(handle - anchor).is_non_zero()
					});

					// Find the next handle
					let next_handle = candidates.into_iter().min_by(|&handle_a, &handle_b| {
						let [Some(angle_a), Some(angle_b)] = [handle_a, handle_b].map(|handle| vector.position_of(handle.to_manipulator_point()).and_then(|pos| v_orig.try_angle_to(pos - anchor)))
						else {
							error!("invalid handles (e.g. no handle or zero length) should be filtered above");
							return core::cmp::Ordering::Equal;
						};
						// Map from [-π, π] tο [0, 2π]
						let [remapped_angle_a, remapped_angle_b] = [angle_a, angle_b].map(|angle| (angle + TAU) % TAU);

						remapped_angle_a.total_cmp(&remapped_angle_b)
					});

					if let Some(next_handle) = next_handle {
						handles_to_update.push((layer, *point, next_handle.to_manipulator_point()));
					}
				}
			}
		}

		for (layer, handle_to_deselect, handle_to_select) in handles_to_update {
			if let Some(state) = self.selected_shape_state.get_mut(&layer) {
				let points = &state.selected_points;
				let both_selected = points.contains(&handle_to_deselect) && points.contains(&handle_to_select);
				if both_selected {
					continue;
				}

				state.deselect_point(handle_to_deselect);
				state.select_point(handle_to_select);
			}
		}
	}

	/// Selects handles and anchor connected to current handle
	pub fn select_handles_and_anchor_connected_to_current_handle(&mut self, network_interface: &NodeNetworkInterface) {
		let mut points_to_select: Vec<(LayerNodeIdentifier, Option<PointId>, Option<ManipulatorPointId>)> = Vec::new();

		for &layer in self.selected_shape_state.keys() {
			let Some(vector) = network_interface.compute_modified_vector(layer) else { continue };

			for point in self.selected_points().filter(|point| point.as_handle().is_some()) {
				let anchor = vector.anchor_of(*point);
				match vector.handle_pair_of(*point) {
					Some(handles) => {
						points_to_select.push((layer, anchor, Some(handles[1].to_manipulator_point())));
					}
					_ => {
						points_to_select.push((layer, anchor, None));
					}
				}
			}
		}

		for (layer, anchor, handle) in points_to_select {
			if let Some(state) = self.selected_shape_state.get_mut(&layer) {
				if let Some(anchor) = anchor {
					state.select_point(ManipulatorPointId::Anchor(anchor));
				}
				if let Some(handle) = handle {
					state.select_point(handle);
				}
			}
		}
	}

	pub fn select_anchor_and_connected_handles(&mut self, network_interface: &NodeNetworkInterface) {
		let mut non_empty_layers = self.selected_shape_state.iter_mut().filter(|(_, state)| !state.is_empty());

		let Some((layer, state)) = non_empty_layers.next() else { return };
		if non_empty_layers.next().is_some() {
			return;
		}
		let Some(vector) = network_interface.compute_modified_vector(*layer) else { return };

		// Get the current point and its connected handles
		let selected_points = state.selected_points.clone();
		if let Some(point) = selected_points.iter().next() {
			if let Some(anchor) = vector.anchor_of(*point) {
				state.select_point(ManipulatorPointId::Anchor(anchor));
			}
			if let Some(handles) = vector.handle_pair_of(*point) {
				state.select_point(handles[0].to_manipulator_point());
				state.select_point(handles[1].to_manipulator_point());
			}
		}
	}

	pub fn select_points_by_layer_and_id(&mut self, points: &HashMap<LayerNodeIdentifier, Vec<ManipulatorPointId>>) {
		for (layer, points) in points {
			if let Some(state) = self.selected_shape_state.get_mut(layer) {
				points.iter().for_each(|point| state.select_point(*point));
			}
		}
	}

	pub fn select_point_by_layer_and_id(&mut self, point: ManipulatorPointId, layer: LayerNodeIdentifier) {
		if let Some(state) = self.selected_shape_state.get_mut(&layer) {
			state.select_point(point);
		}
	}

	/// Retracts each selected anchor's handles, or spreads them apart if any are already retracted or it joins a straight segment.
	/// Double-clicking an anchor with the Path tool does this.
	pub fn retract_or_spread_selected_handles(&self, network_interface: &NodeNetworkInterface, responses: &mut VecDeque<Message>) {
		let mut process_layer = |layer: LayerNodeIdentifier, selected_points: &HashSet<ManipulatorPointId>| {
			let vector = network_interface.compute_modified_vector(layer)?;

			// Check by comparing the handle positions to the anchor if this manipulator group is a point
			for point in selected_points {
				let Some(point_id) = point.as_anchor() else { continue };
				let anchor = vector.position_of(*point)?;
				let handles = vector.all_connected(point_id);

				// TODO: Check if this method of finding anchors with retracted handles is really required
				let positions = handles
					.filter_map(|handle| vector.position_of(handle.to_manipulator_point()))
					.filter(|&handle| anchor.abs_diff_eq(handle, 1e-5))
					.count();

				// Check if the anchor is connected to linear segments.
				let one_or_more_segment_linear = vector.connected_linear_segments(point_id) != 0;

				if positions != 0 || one_or_more_segment_linear {
					self.convert_manipulator_handles_to_smooth(&vector, point_id, responses, layer);
				} else {
					let smooth_pairs = vector.smooth_pairs();
					for handle in vector.all_connected(point_id) {
						Self::retract_segment_handle(&vector, handle, layer, &smooth_pairs, responses);
					}
				};
			}

			Some(true)
		};

		self.selected_shape_state.iter().for_each(|(layer, state)| {
			let selected_points = &state.selected_points;
			process_layer(*layer, selected_points);
		});
	}

	/// Retracts the handles of the selected anchors and segments, and the selected handles, onto their anchors.
	pub fn retract_selected_handles(&self, network_interface: &NodeNetworkInterface, responses: &mut VecDeque<Message>) {
		for (&layer, state) in &self.selected_shape_state {
			let Some(vector) = network_interface.compute_modified_vector(layer) else { continue };
			let smooth_pairs = vector.smooth_pairs();

			let anchor_handles = state.selected_points().filter_map(|point| point.as_anchor()).flat_map(|anchor| vector.all_connected(anchor));
			let segment_handles = state.selected_segments().flat_map(|segment| [HandleId::primary(segment), HandleId::end(segment)]);
			let selected_handles = state.selected_points().filter_map(|point| point.as_handle());
			let handles: HashSet<HandleId> = anchor_handles.chain(segment_handles).chain(selected_handles).collect();

			for handle in handles {
				Self::retract_segment_handle(&vector, handle, layer, &smooth_pairs, responses);
			}
		}
	}

	/// Spreads the handles of the selected anchors out of them, smooth and following their segments.
	pub fn spread_selected_handles(&self, network_interface: &NodeNetworkInterface, responses: &mut VecDeque<Message>) {
		for (&layer, state) in &self.selected_shape_state {
			let Some(vector) = network_interface.compute_modified_vector(layer) else { continue };

			for anchor in state.selected_points().filter_map(|point| point.as_anchor()) {
				self.convert_manipulator_handles_to_smooth(&vector, anchor, responses, layer);
			}
		}
	}

	/// Retracts a handle onto its anchor. A quadratic segment's one handle serves both its ends, so that segment is made straight instead.
	fn retract_segment_handle(vector: &VectorGeometry, handle: HandleId, layer: LayerNodeIdentifier, smooth_pairs: &[[HandleId; 2]], responses: &mut VecDeque<Message>) {
		let Some(path_segment) = vector.segment_from_id(handle.segment) else { return };

		match segment_to_handles(&path_segment) {
			BezierHandles::Linear => {}
			BezierHandles::Quadratic { .. } => {
				let segment = handle.segment;
				let modification_type = VectorModificationType::SetHandles { segment, handles: [None; 2] };
				responses.add(GraphOperationMessage::Vector { layer, modification_type });

				for &handles in smooth_pairs.iter().filter(|handles| handles.contains(&HandleId::primary(segment))) {
					let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}
			}
			BezierHandles::Cubic { .. } => Self::retract_handle(handle, layer, smooth_pairs, responses),
		}
	}

	#[allow(clippy::too_many_arguments)]
	pub fn select_all_in_shape(
		&mut self,
		network_interface: &NodeNetworkInterface,
		selection_shape: SelectionShape,
		selection_change: SelectionChange,
		path_overlay_mode: PathOverlayMode,
		frontier_handles_info: Option<&HashMap<LayerNodeIdentifier, HashMap<SegmentId, Vec<PointId>>>>,
		select_segments: bool,
		select_points: bool,
		// Here, "selection mode" represents touched or enclosed, not to be confused with editing modes
		selection_mode: SelectionMode,
	) {
		let (points_inside, segments_inside) = self.get_inside_points_and_segments(
			network_interface,
			selection_shape,
			path_overlay_mode,
			frontier_handles_info,
			select_segments,
			select_points,
			selection_mode,
		);

		if selection_change == SelectionChange::Clear {
			self.deselect_all_points();
			self.deselect_all_segments();
		}

		for (layer, points) in points_inside {
			let Some(state) = self.selected_shape_state.get_mut(&layer) else { continue };
			let Some(vector) = network_interface.compute_modified_vector(layer) else { continue };

			for point in points {
				match (point, selection_change) {
					(_, SelectionChange::Shrink) => state.deselect_point(point),
					(ManipulatorPointId::EndHandle(_) | ManipulatorPointId::PrimaryHandle(_), _) => {
						let handle = point.as_handle().expect("Handle cannot be converted");
						if vector.handle_length(handle) > 0. {
							state.select_point(point);
						}
					}
					(_, _) => state.select_point(point),
				}
			}
		}

		for (layer, segments) in segments_inside {
			let Some(state) = self.selected_shape_state.get_mut(&layer) else { continue };
			match selection_change {
				SelectionChange::Shrink => segments.iter().for_each(|segment| state.deselect_segment(*segment)),
				_ => segments.iter().for_each(|segment| state.select_segment(*segment)),
			}

			// Also select/deselect the endpoints of respective segments
			let Some(vector) = network_interface.compute_modified_vector(layer) else { continue };
			if !select_points && select_segments {
				vector
					.segment_iter()
					.filter(|(segment, _, _, _)| segments.contains(segment))
					.for_each(|(_, _, start, end)| match selection_change {
						SelectionChange::Shrink => {
							state.deselect_point(ManipulatorPointId::Anchor(start));
							state.deselect_point(ManipulatorPointId::Anchor(end));
						}
						_ => {
							state.select_point(ManipulatorPointId::Anchor(start));
							state.select_point(ManipulatorPointId::Anchor(end));
						}
					});
			}
		}
	}

	#[allow(clippy::too_many_arguments)]
	pub fn get_inside_points_and_segments(
		&mut self,
		network_interface: &NodeNetworkInterface,
		selection_shape: SelectionShape,
		path_overlay_mode: PathOverlayMode,
		frontier_handles_info: Option<&HashMap<LayerNodeIdentifier, HashMap<SegmentId, Vec<PointId>>>>,
		select_segments: bool,
		select_points: bool,
		// Represents if the box/lasso selection touches or encloses the targets (not to be confused with editing modes).
		selection_mode: SelectionMode,
	) -> (HashMap<LayerNodeIdentifier, HashSet<ManipulatorPointId>>, HashMap<LayerNodeIdentifier, HashSet<SegmentId>>) {
		let selected_points = self.selected_points().cloned().collect::<HashSet<_>>();

		let mut points_inside: HashMap<LayerNodeIdentifier, HashSet<ManipulatorPointId>> = HashMap::new();
		let mut segments_inside: HashMap<LayerNodeIdentifier, HashSet<SegmentId>> = HashMap::new();

		for &layer in self.selected_shape_state.keys() {
			let vector = network_interface.compute_modified_vector(layer);
			let Some(vector) = vector else { continue };
			let transform = network_interface.document_metadata().transform_to_viewport_if_feeds(layer, network_interface);

			let polygon_bezpath = if let SelectionShape::Lasso(polygon) = selection_shape {
				if polygon.len() < 2 {
					return (points_inside, segments_inside);
				}
				Some(polyline_bezpath(polygon.iter().copied(), true))
			} else {
				None
			};

			// Selection segments
			for (id, segment, _, _) in vector.segment_iter() {
				if select_segments {
					// Select segments if they lie inside the bounding box or lasso polygon
					let transformed_segment = Affine::new(transform.to_cols_array()) * segment;
					let segment_bbox = transformed_segment.bounding_box();

					let select = match selection_shape {
						SelectionShape::Box(rect) => {
							let enclosed = rect.contains_rect(segment_bbox);
							match selection_mode {
								SelectionMode::Enclosed => enclosed,
								_ => {
									// Check for intersection with the segment
									enclosed
										|| rect
											.path_segments(DEFAULT_ACCURACY)
											.map(|seg| seg.as_line().unwrap())
											.any(|line| !transformed_segment.intersect_line(line).is_empty())
								}
							}
						}
						SelectionShape::Lasso(_) => {
							let polygon = polygon_bezpath.as_ref().expect("If `selection_shape` is a polygon then its path is constructed beforehand.");

							// Sample 10 points on the bezier and check if all or some lie inside the polygon
							let points = pathseg_compute_lookup_table(segment, Some(10), false);
							match selection_mode {
								SelectionMode::Enclosed => points.map(|p| transform.transform_point2(p)).all(|p| polygon.contains(dvec2_to_point(p))),
								_ => points.map(|p| transform.transform_point2(p)).any(|p| polygon.contains(dvec2_to_point(p))),
							}
						}
					};

					if select {
						segments_inside.entry(layer).or_default().insert(id);
					}
				}

				let segment_points = pathseg_points(segment);

				// Selecting handles
				for (position, id) in [(segment_points.p1, ManipulatorPointId::PrimaryHandle(id)), (segment_points.p2, ManipulatorPointId::EndHandle(id))] {
					let Some(position) = position else { continue };
					let transformed_position = transform.transform_point2(position);

					let select = match selection_shape {
						SelectionShape::Box(rect) => rect.contains(dvec2_to_point(transformed_position)),
						SelectionShape::Lasso(_) => polygon_bezpath
							.as_ref()
							.expect("If `selection_shape` is a polygon then its path is constructed beforehand.")
							.contains(dvec2_to_point(transformed_position)),
					};

					if select && select_points {
						let frontier_handles_for_layer = frontier_handles_info.and_then(|frontier_handles| frontier_handles.get(&layer));
						let state = self.selected_shape_state.get(&layer).expect("Cannot find state for layer");
						let selected_segments_for_layer = selected_segments_for_layer(&vector, state);
						let is_visible_handle = is_visible_point(id, &vector, path_overlay_mode, frontier_handles_for_layer, &selected_segments_for_layer, &selected_points);

						if is_visible_handle {
							points_inside.entry(layer).or_default().insert(id);
						}
					}
				}
			}

			// Checking for selection of anchor points
			for (id, position) in vector.anchors() {
				let transformed_position = transform.transform_point2(position);

				let select = match selection_shape {
					SelectionShape::Box(rect) => rect.contains(dvec2_to_point(transformed_position)),
					SelectionShape::Lasso(_) => polygon_bezpath
						.as_ref()
						.expect("If `selection_shape` is a polygon then its path is constructed beforehand.")
						.contains(dvec2_to_point(transformed_position)),
				};

				if select && select_points {
					points_inside.entry(layer).or_default().insert(ManipulatorPointId::Anchor(id));
				}
			}
		}

		(points_inside, segments_inside)
	}
}
