use super::layer_origin::LayerFrames;
use super::shape_size::ShapeSize;
use super::snap_session::{BoxFeatures, FeatureMap, Locus, Moving, PointOptions, SnapSession, SnapView};
use super::utility_functions::{name_layer_action, push_nearest_anchors};
use crate::consts::{
	BOUNDS_ROTATE_THRESHOLD, BOUNDS_SELECT_THRESHOLD, MAX_LENGTH_FOR_NO_WIDTH_OR_HEIGHT, MAXIMUM_ALT_SCALE_FACTOR, MIN_LENGTH_FOR_CORNERS_VISIBILITY, MIN_LENGTH_FOR_EDGE_RESIZE_PRIORITY_OVER_CORNERS,
	MIN_LENGTH_FOR_MIDPOINT_VISIBILITY, MIN_LENGTH_FOR_RESIZE_TO_INCLUDE_INTERIOR, MIN_LENGTH_FOR_SKEW_TRIANGLE_VISIBILITY, PIVOT_DIAMETER, RESIZE_HANDLE_SIZE, SKEW_TRIANGLE_OFFSET,
	SKEW_TRIANGLE_SIZE,
};
use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::input_mapper::utility_types::keyboard::Key;
use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
use crate::messages::portfolio::document::overlays::utility_types::{OverlayContext, is_flat};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::NodeNetworkInterface;
use crate::messages::portfolio::document::utility_types::transformation::OriginalTransforms;
use crate::messages::prelude::*;
use crate::messages::tool::utility_types::{HintGroup, HintInfo};
use glam::{DAffine2, DMat2, DVec2};
use graphene_std::renderer::Quad;

/// (top, bottom, left, right)
pub type EdgeBool = (bool, bool, bool, bool);

/// The edges of a box that are being dragged, with the box as it was when the drag began.
#[derive(Clone, Debug)]
pub struct SelectedEdges {
	pub bounds: [DVec2; 2],
	/// From the space of the bounds to document space, which stays right as the canvas moves.
	pub to_document: DAffine2,
	pub top: bool,
	pub bottom: bool,
	pub left: bool,
	pub right: bool,
	/// Anchors of the resized layers, in the same space as the bounds before the resize, which snap along with the box.
	pub anchors: Vec<DVec2>,
	// Aspect ratio in the form of width/height, so x:1 = width:height
	aspect_ratio: f64,
}

/// The different possible configurations for how the transform cage is presently viewed, depending on its per-axis sizes and the level of zoom.
/// See doc comments in each variant for a diagram of the configuration.
#[derive(Clone, Debug, Default, PartialEq)]
enum TransformCageSizeCategory {
	#[default]
	/// - ![Diagram](https://files.keavon.com/-/OrganicHelplessWalleye/capture.png)
	Full,
	/// - ![Diagram](https://files.keavon.com/-/AnyGoldenrodHawk/capture.png)
	ReducedLandscape,
	/// - ![Diagram](https://files.keavon.com/-/DarkslategrayAcidicFirebelliedtoad/capture.png)
	ReducedPortrait,
	/// - ![Diagram](https://files.keavon.com/-/GlisteningComplexSeagull/capture.png)
	ReducedBoth,
	/// - ![Diagram](https://files.keavon.com/-/InconsequentialCharmingLynx/capture.png)
	Narrow,
	/// - ![Diagram](https://files.keavon.com/-/OpenPaleturquoiseArthropods/capture.png)
	Flat,
	/// A single point in space with no width or height.
	Point,
}

impl SelectedEdges {
	pub fn new((top, bottom, left, right): EdgeBool, bounds: [DVec2; 2], to_document: DAffine2) -> Self {
		let size = (bounds[0] - bounds[1]).abs();
		let aspect_ratio = size.x / size.y;
		Self {
			top,
			bottom,
			left,
			right,
			bounds,
			to_document,
			anchors: Vec::new(),
			aspect_ratio,
		}
	}

	/// The middle of the box in document space.
	pub fn middle(&self) -> DVec2 {
		self.to_document.transform_point2((self.bounds[0] + self.bounds[1]) / 2.)
	}

	fn pivot_from_bounds(&self, min: DVec2, max: DVec2) -> DVec2 {
		let x = if self.left {
			max.x
		} else if self.right {
			min.x
		} else {
			(min.x + max.x) / 2.
		};

		let y = if self.top {
			max.y
		} else if self.bottom {
			min.y
		} else {
			(min.y + max.y) / 2.
		};

		DVec2::new(x, y)
	}

	/// Computes the position and size of the box, in the space of its bounds, with the dragged edges brought to the pointer, which snap if there's a session to do that with.
	/// It's stretched about `center_around` in document space, or else away from the opposite edges.
	pub fn new_size(&self, view: SnapView, snap_session: Option<&mut SnapSession>, center_around: Option<DVec2>, constrain: bool) -> (DVec2, DVec2) {
		let from_document = self.to_document.inverse();
		let pointer = view.document.metadata().document_to_viewport.inverse().transform_point2(view.input.mouse.position);
		let mouse = from_document.transform_point2(pointer);

		let mut min = self.bounds[0];
		let mut max = self.bounds[1];

		if self.top {
			min.y = mouse.y;
		} else if self.bottom {
			max.y = mouse.y;
		}
		if self.left {
			min.x = mouse.x;
		} else if self.right {
			max.x = mouse.x;
		}

		let mut pivot = self.pivot_from_bounds(min, max);
		let mut from_center = false;

		// Alt: Scaling around the pivot
		if let Some(center_around) = center_around {
			let center_around = from_document.transform_point2(center_around);

			let calculate_distance = |moving_opposite_to_drag: &mut f64, center: f64, dragging: f64, original_dragging: f64, current_side: bool| {
				if !current_side {
					return true;
				}

				// The motion of the user's cursor by an `x` pixel offset results in `x * scale_factor` pixels of offset on the other side
				let scale_factor = (center - *moving_opposite_to_drag) / (center - original_dragging);
				let new_distance = center - scale_factor * (center - dragging);

				// Ignore the Alt key press and scale the dragged edge normally
				if !new_distance.is_finite() || scale_factor.abs() > MAXIMUM_ALT_SCALE_FACTOR {
					// Don't go on to check the other sides since this side is already invalid, so Alt-dragging is disabled and updating the pivot would be incorrect
					return false;
				}

				*moving_opposite_to_drag = new_distance;

				true
			};

			// Update the value of the first argument through mutation, and if we make it through all of them without
			// encountering a case where the pivot is too near the edge, we also update the pivot so scaling occurs around it
			if calculate_distance(&mut max.y, center_around.y, min.y, self.bounds[0].y, self.top)
				&& calculate_distance(&mut min.y, center_around.y, max.y, self.bounds[1].y, self.bottom)
				&& calculate_distance(&mut max.x, center_around.x, min.x, self.bounds[0].x, self.left)
				&& calculate_distance(&mut min.x, center_around.x, max.x, self.bounds[1].x, self.right)
			{
				pivot = center_around;
				from_center = true;
			}
		}

		// Shift: Aspect ratio constraint
		if constrain {
			let size = max - min;

			// Along an axis with no size left, the pivot is placed as it was in the original box
			let [min_pivot, original_min_pivot] = [(pivot - min) / size, (pivot - self.bounds[0]) / (self.bounds[1] - self.bounds[0])];
			let min_pivot = DVec2::select(min_pivot.is_finite_mask(), min_pivot, original_min_pivot);

			let new_size = match ((self.top || self.bottom), (self.left || self.right)) {
				(true, true) => DVec2::new(size.x, size.x / self.aspect_ratio).abs().max(DVec2::new(size.y * self.aspect_ratio, size.y).abs()) * size.signum(),
				(true, false) => DVec2::new(size.y * self.aspect_ratio, size.y),
				(false, true) => DVec2::new(size.x, size.x / self.aspect_ratio),
				_ => size,
			};
			let delta_size = new_size - size;
			min -= delta_size * min_pivot;
			max = min + new_size;
		}

		if let Some(snap_session) = snap_session {
			[min, max] = self.snap_stretch(view, snap_session, [min, max], pivot, constrain, from_center);
		}

		(min, max - min)
	}

	/// Snaps the original bounds, stretched about a pivot to the unsnapped corners, and returns the snapped corners, all in the cage's space.
	fn snap_stretch(&self, view: SnapView, snap_session: &mut SnapSession, unsnapped: [DVec2; 2], pivot: DVec2, constrain: bool, from_center: bool) -> [DVec2; 2] {
		let [first, second] = self.bounds;
		let [min, max] = unsnapped;

		// A scale is held at 1 along an axis the drag leaves alone (unless Shift carries it along) or where the box has no extent
		let dragged = [self.left || self.right, self.top || self.bottom];
		let has_extent = [0, 1].map(|axis| (second[axis] - first[axis]).abs() > MAX_LENGTH_FOR_NO_WIDTH_OR_HEIGHT);
		let held = [0, 1].map(|axis| !has_extent[axis] || !(dragged[axis] || constrain));
		if held == [true, true] {
			return unsnapped;
		}

		// Each scale is read at the original side further from the pivot, since the other side may lie on it
		let scale = |axis: usize| {
			let from_pivot = [first[axis] - pivot[axis], second[axis] - pivot[axis]];
			let side = usize::from(from_pivot[1].abs() > from_pivot[0].abs());
			([min[axis], max[axis]][side] - pivot[axis]) / from_pivot[side]
		};
		let free = DVec2::from([0, 1].map(|axis| if held[axis] { 1. } else { scale(axis) }));
		if !free.is_finite() {
			return unsnapped;
		}

		let axes = [DVec2::X, DVec2::Y].map(|axis| self.to_document.transform_vector2(axis).try_normalize());
		let [Some(x_axis), Some(y_axis)] = axes else { return unsnapped };
		let axes = [x_axis, y_axis];
		let pivot_in_document = self.to_document.transform_point2(pivot);

		// Built from the original box alone, so the features stay the same from move to move and an engaged snap holds
		let box_points = corners_and_middles(Quad::from_box(self.bounds).0).into_iter().chain([(first + second) / 2.]);
		let stretched = |start: DVec2| stretching_feature(self.to_document.transform_point2(start), pivot_in_document, axes, held);
		let features: Vec<FeatureMap> = box_points.chain(self.anchors.iter().copied()).map(stretched).collect();

		// The pointer carries the dragged corner, or for an edge, its end further from the pivot so the two are never level
		let dragged_second_side = [self.right, self.bottom];
		let on_second_side = [0, 1].map(|axis| {
			if dragged[axis] {
				dragged_second_side[axis]
			} else {
				(second[axis] - pivot[axis]).abs() > (first[axis] - pivot[axis]).abs()
			}
		});
		let lead = match on_second_side {
			[false, false] => 0,
			[true, false] => 1,
			[true, true] => 2,
			[false, true] => 3,
		};

		// An edge drag keeps the scale along the edge at 1, and Shift keeps the scales in proportion
		let required = match held {
			[true, false] => Locus::line(DVec2::new(1., 0.), DVec2::Y),
			[false, true] => Locus::line(DVec2::new(0., 1.), DVec2::X),
			_ if constrain => Locus::line(DVec2::ZERO, free.signum()),
			_ => None,
		};

		// Gaps and sizes are matched only for a cage upright in the document, and only along an axis where just the lead's side moves
		let upright = axes.iter().all(|axis| axis.x.abs() < 1e-9 || axis.y.abs() < 1e-9);
		let lead_position = features[lead].position(free);
		let box_features = upright.then(|| {
			let sides = [0, 1].map(|document_axis| {
				let along = usize::from(y_axis[document_axis].abs() > x_axis[document_axis].abs());
				let mut sides = [None, None];
				if !held[along] && !constrain && !from_center {
					sides[usize::from(lead_position[document_axis] >= pivot_in_document[document_axis])] = Some(lead);
				}
				sides
			});
			BoxFeatures { corners: [0, 1, 2, 3], sides }
		});

		let options = PointOptions {
			required,
			box_features,
			..Default::default()
		};
		let snapped = snap_session.snap_features(view, &features, lead, free, options);

		// The snapped scales stretch the original box about the pivot, while a held axis keeps what it got unsnapped
		let stretch = |bound: DVec2| pivot + (bound - pivot) * snapped;
		let [mut snapped_min, mut snapped_max] = [stretch(first), stretch(second)];
		for axis in (0..2).filter(|&axis| held[axis]) {
			snapped_min[axis] = min[axis];
			snapped_max[axis] = max[axis];
		}
		[snapped_min, snapped_max]
	}

	/// The transformation in document space that resizes the box to the position and size in the space of its bounds.
	fn resize_transform(&self, position: DVec2, size: DVec2) -> DAffine2 {
		let old_size = self.bounds[1] - self.bounds[0];
		let mut enlargement_factor = size / old_size;
		if !enlargement_factor.x.is_finite() || old_size.x.abs() < f64::EPSILON * 1000. {
			enlargement_factor.x = 1.;
		}
		if !enlargement_factor.y.is_finite() || old_size.y.abs() < f64::EPSILON * 1000. {
			enlargement_factor.y = 1.;
		}
		let mut pivot = (self.bounds[0] * enlargement_factor - position) / (enlargement_factor - DVec2::ONE);
		if !pivot.x.is_finite() {
			pivot.x = 0.;
		}
		if !pivot.y.is_finite() {
			pivot.y = 0.;
		}

		let resize = DAffine2::from_translation(pivot) * DAffine2::from_scale(enlargement_factor) * DAffine2::from_translation(-pivot);
		self.to_document * resize * self.to_document.inverse()
	}

	/// The transformation in document space that skews the box so the dragged edge goes with the pointer, while what's level with `center_around` stays put, or else the opposite edge.
	fn skew_transform(&self, pointer: DVec2, center_around: Option<DVec2>, free_movement: bool) -> DAffine2 {
		// Skip if the matrix is singular
		if !self.to_document.matrix2.determinant().recip().is_finite() {
			return DAffine2::IDENTITY;
		}
		let from_document = self.to_document.inverse();

		let center = center_around.map(|center| from_document.transform_point2(center));
		let fixed = center.unwrap_or_else(|| self.pivot_from_bounds(self.bounds[0], self.bounds[1]));
		let dragging_point = self.pivot_from_bounds(self.bounds[1], self.bounds[0]);

		let parallel_to_x = self.top || self.bottom;
		let parallel_to_y = !parallel_to_x && (self.left || self.right);
		let drag = from_document.transform_vector2(pointer - self.to_document.transform_point2(dragging_point));

		// An edge level with what stays put can't be moved by a skew
		let from_fixed = dragging_point - fixed;
		let from_fixed = if parallel_to_x { from_fixed.y } else { from_fixed.x };
		if from_fixed.abs() < 1e-6 {
			return DAffine2::IDENTITY;
		}
		let scaled_drag = drag * from_fixed.recip();

		let skew = DAffine2::from_mat2(DMat2::from_cols_array(&[
			1. + if parallel_to_y && free_movement { scaled_drag.x } else { 0. },
			if parallel_to_y { scaled_drag.y } else { 0. },
			if parallel_to_x { scaled_drag.x } else { 0. },
			1. + if parallel_to_x && free_movement { scaled_drag.y } else { 0. },
		]));

		self.to_document * DAffine2::from_translation(fixed) * skew * DAffine2::from_translation(-fixed) * from_document
	}
}

/// A turn of the cage under way, with what it snaps by built once as it begins so that an engaged snap holds from move to move.
#[derive(Clone, Debug)]
struct Turning {
	/// The direction the cage faced as the turn began, as [`CageGrab::Turn`] gives it.
	facing: f64,
	/// How far it's been turned, in radians as seen in the viewport.
	angle: f64,
	features: Vec<FeatureMap>,
}

/// A skew of the cage under way, with what it snaps by built once as it begins so that an engaged snap holds from move to move.
#[derive(Clone, Debug)]
struct Skewing {
	edges: SelectedEdges,
	/// The middle of the dragged edge, which the pointer carries, in document space.
	lead_start: DVec2,
	/// The direction of the dragged edge in document space.
	edge_direction: DVec2,
	/// The middle of the dragged edge, then the cage's other corners and edge middles and the nearest anchors of the skewed layers, as they follow with the opposite edge staying put.
	features: Vec<FeatureMap>,
	/// The same features as they follow with the center of transformation staying put.
	features_about_center: Vec<FeatureMap>,
}

/// What a press on the cage does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CageGrab {
	Resize(EdgeBool),
	Skew(EdgeBool),
	Turn {
		/// The direction from the cage's center out through the handle it's turned by, as degrees clockwise from pointing right in the viewport.
		facing: f64,
	},
}

#[derive(Clone, Debug)]
enum CageGesture {
	Resize(SelectedEdges),
	Turn(Turning),
	Skew(Skewing),
}

/// The keys held during a drag of the cage, which change what it does.
#[derive(Clone, Copy, Debug)]
pub struct CageDragKeys {
	/// Resizes or skews about the center of transformation, rather than away from the opposite edges.
	pub about_center: bool,
	/// Keeps the proportions while resizing, and turns by steps.
	pub constrain: bool,
	/// Lets a skewed edge go across itself as well as along it.
	pub free_skew: bool,
}

/// A layer that's transformed by a drag of the cage, as it was when the drag began.
#[derive(Clone, Debug)]
struct TransformedLayer {
	layer: LayerNodeIdentifier,
	/// What its Transform node was set to.
	original: DAffine2,
	/// What it gets its size from, if a resize changes that rather than scaling the layer.
	shape_size: Option<ShapeSize>,
}

/// A drag of the cage under way, which transforms the layers in it from how they were as it began.
/// Everything is kept in document space, so the canvas can move meanwhile.
#[derive(Clone, Debug)]
pub struct CageDrag {
	/// Where the pointer took hold.
	grip: DVec2,
	/// What the layers are transformed about.
	center: DVec2,
	/// The layers' own frames, if each is transformed about its own origin rather than all of them about the center.
	individual_frames: Option<LayerFrames>,
	layers: Vec<TransformedLayer>,
	/// Whether any layers were let go of partway, which stay as they were then wherever the pointer goes.
	has_let_go: bool,
	/// How many layers are selected, counting those inside others.
	selected_count: usize,
	gesture: CageGesture,
}

impl CageDrag {
	/// Takes hold of the cage where the pointer is to transform the `selected` layers in it about the center in document space, which snaps the cage and the layers.
	pub fn begin(grab: CageGrab, cage: &CageGeometry, selected: &[LayerNodeIdentifier], center: DVec2, individual_frames: Option<LayerFrames>, view: SnapView, snap_session: &mut SnapSession) -> Self {
		let document = view.document;
		let metadata = document.metadata();
		let grip = metadata.document_to_viewport.inverse().transform_point2(view.input.mouse.position);

		// The cage is measured in the view the latest render was made with, which can lag a zoom or tilt
		let cage_to_document = metadata.rendered_document_to_viewport.inverse() * cage.transform;

		let gesture = match grab {
			CageGrab::Resize(edges) => {
				// The resized layers' anchors nearest the grip snap along with the box, taken from where they are before the resize
				let mut anchors = Vec::new();
				push_nearest_anchors(&mut anchors, document, selected, grip);
				let document_to_cage = cage_to_document.inverse();

				let mut edges = SelectedEdges::new(edges, cage.bounds, cage_to_document);
				edges.anchors = anchors.into_iter().map(|anchor| document_to_cage.transform_point2(anchor)).collect();
				CageGesture::Resize(edges)
			}
			CageGrab::Turn { facing } => {
				let mut starts = SnappingBox::new((cage_to_document * Quad::from_box(cage.bounds)).0, grip).points;
				push_nearest_anchors(&mut starts, document, selected, grip);

				let features = turning_features(&starts, grip, center);
				CageGesture::Turn(Turning { facing, angle: 0., features })
			}
			CageGrab::Skew(edge) => CageGesture::Skew(Skewing::begin(SelectedEdges::new(edge, cage.bounds, cage_to_document), selected, grip, center, document)),
		};

		let mut originals = OriginalTransforms::Layer(HashMap::new());
		originals.take_hold(selected, &document.network_interface, None);
		let original_of = |layer: LayerNodeIdentifier| match &originals {
			OriginalTransforms::Layer(transforms) => transforms.get(&layer).copied(),
			OriginalTransforms::Path(_) => None,
		};
		let resizes = matches!(gesture, CageGesture::Resize(_));
		let transformed = |layer: LayerNodeIdentifier| {
			// A layer squashed flat can only be scaled
			let original = original_of(layer)?;
			let takes_size = resizes && original.matrix2.try_inverse().is_some();
			let shape_size = takes_size.then(|| ShapeSize::of(layer, document)).flatten();
			Some(TransformedLayer { layer, original, shape_size })
		};
		let layers = document.network_interface.shallowest_unique_layers(&[]).filter_map(transformed).collect();

		let moving = Moving {
			layers: selected.to_vec(),
			..Default::default()
		};
		snap_session.begin_gesture(view, moving);

		Self {
			grip,
			center,
			individual_frames,
			layers,
			has_let_go: false,
			selected_count: selected.len(),
			gesture,
		}
	}

	/// Transforms the layers so what's held of the cage goes with the pointer.
	pub fn moved(&mut self, keys: CageDragKeys, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) {
		let document_to_viewport = view.document.metadata().document_to_viewport;
		let pointer = document_to_viewport.inverse().transform_point2(view.input.mouse.position);

		// Layers that are each transformed about their own origins don't go where the cage does, so nothing snaps, nor when turning by steps
		let is_turn = matches!(self.gesture, CageGesture::Turn(_));
		let about_origins = self.individual_frames.is_some() && (keys.about_center || is_turn);
		let snap_session = if about_origins || (is_turn && keys.constrain) {
			snap_session.forget();
			None
		} else {
			Some(snap_session)
		};
		let center = keys.about_center.then_some(self.center);

		let transformation = match &mut self.gesture {
			CageGesture::Resize(edges) => {
				let (position, size) = edges.new_size(view, snap_session, center, keys.constrain);
				edges.resize_transform(position, size)
			}
			CageGesture::Skew(skewing) => {
				let edge_middle = skewing.edge_middle(pointer - self.grip, view, snap_session, keys);
				skewing.edges.skew_transform(edge_middle, center, keys.free_skew)
			}
			CageGesture::Turn(turning) => {
				let [seen_grip, seen_center] = [self.grip, self.center].map(|position| document_to_viewport.transform_point2(position));
				let asked = (seen_grip - seen_center).try_angle_to(view.input.mouse.position - seen_center);

				let angle = if keys.constrain {
					let step = view.document.snapping_state.angle_step_radians();
					asked.map(|angle| (angle / step).round() * step)
				} else {
					let snapped = snap_session.and_then(|snap_session| snap_turn(&turning.features, self.grip, self.center, pointer, view, snap_session));
					snapped.or(asked)
				};
				let Some(angle) = angle else {
					warn!("Unable to rotate bounds due to zero offset");
					return;
				};
				turning.angle = angle;

				let turn = DAffine2::from_translation(seen_center) * DAffine2::from_angle(angle) * DAffine2::from_translation(-seen_center);
				document_to_viewport.inverse() * turn * document_to_viewport
			}
		};
		self.transform_layers(transformation, about_origins, view.document, responses);
	}

	/// Gives the layers the transformation in document space from how they were, either all of them as one or each of them about its own origin.
	fn transform_layers(&mut self, transformation: DAffine2, about_origins: bool, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let metadata = document.metadata();
		let frames = self.individual_frames.as_ref().filter(|_| about_origins);

		for TransformedLayer { layer, original, shape_size } in &mut self.layers {
			let origin = frames.and_then(|frames| frames.origin(*layer));
			let transformation = origin.map_or(transformation, |origin| {
				DAffine2::from_translation(origin) * DAffine2::from_mat2(transformation.matrix2) * DAffine2::from_translation(-origin)
			});
			let Some(document_to_parent) = metadata.document_to_parent(*layer) else { continue };
			let transform = document_to_parent * transformation * metadata.parent_to_document(*layer) * *original;

			// A shape takes on its new size itself where that looks the same as scaling its layer
			if let Some(shape_size) = shape_size {
				shape_size.resize(*layer, *original, transform, responses);
				continue;
			}
			responses.add(GraphOperationMessage::TransformSet {
				layer: *layer,
				transform,
				transform_in: TransformIn::Local,
				skip_rerender: false,
			});
		}
	}

	/// Leaves any of the layers that have been deselected, hidden, or locked as they are from now on.
	pub fn let_go_of_deselected(&mut self, document: &DocumentMessageHandler) {
		let editable = document.network_interface.selected_editable_layers();
		let held_before = self.layers.len();
		self.layers.retain(|held| editable.contains(&held.layer));
		self.has_let_go |= self.layers.len() < held_before;
	}

	/// Whether everything is as it was, with the pointer just where it took hold.
	pub fn is_held_still(&self, view: SnapView) -> bool {
		!self.has_let_go && view.document.metadata().document_to_viewport.inverse().transform_point2(view.input.mouse.position) == self.grip
	}

	/// The cursor facing out through the handle that the cage is turned by, which other drags leave as it was.
	pub fn cursor(&self) -> Option<MouseCursorIcon> {
		let CageGesture::Turn(turning) = &self.gesture else { return None };
		let degrees = (turning.facing + turning.angle.to_degrees()).round() as i32;
		Some(MouseCursorIcon::Rotate { degrees })
	}

	pub fn is_resize(&self) -> bool {
		matches!(self.gesture, CageGesture::Resize(_))
	}

	pub fn is_turn(&self) -> bool {
		matches!(self.gesture, CageGesture::Turn(_))
	}

	/// The edge being skewed, if the drag is a skew.
	pub fn skewed_edge(&self) -> Option<EdgeBool> {
		let CageGesture::Skew(Skewing { edges, .. }) = &self.gesture else { return None };
		Some((edges.top, edges.bottom, edges.left, edges.right))
	}

	/// What the keys do during the drag.
	pub fn hints(&self) -> HintGroup {
		HintGroup(match self.gesture {
			CageGesture::Resize(_) => vec![HintInfo::keys([Key::Alt], "From Pivot"), HintInfo::keys([Key::Shift], "Preserve Aspect Ratio")],
			CageGesture::Turn(_) => vec![HintInfo::keys([Key::Shift], "15° Increments")],
			CageGesture::Skew(_) => vec![HintInfo::keys([Key::Alt], "From Pivot"), HintInfo::keys([Key::Control], "Unlock Slide")],
		})
	}

	/// Names what was done to the layers, for the history.
	pub fn name_action(&self) -> DocumentMessage {
		let verb = match self.gesture {
			CageGesture::Resize(_) => "Resized",
			CageGesture::Turn(_) => "Rotated",
			CageGesture::Skew(_) => "Skewed",
		};
		name_layer_action(verb, self.selected_count)
	}
}

/// The transform to the viewport from the space of the first of the layers that isn't an artboard, which a box around them all is upright in.
pub fn frame_of_layers(layers: impl IntoIterator<Item = LayerNodeIdentifier>, network_interface: &NodeNetworkInterface) -> DAffine2 {
	let first = layers.into_iter().find(|layer| !network_interface.is_artboard(&layer.to_node(), &[]));
	let metadata = network_interface.document_metadata();
	first.map_or(DAffine2::IDENTITY, |layer| metadata.transform_to_viewport_with_first_transform_node_if_group(layer, network_interface))
}

/// A box around layers, upright in a space that's turned and skewed in the viewport as they are.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CageGeometry {
	/// The corners of the box. Transform with the transform to get viewport co-ordinates.
	pub bounds: [DVec2; 2],
	/// The transform to viewport space for the bounds co-ordinates.
	pub transform: DAffine2,
	/// Whether the transform is actually singular but adjusted to not be so.
	pub transform_tampered: bool,
}

impl CageGeometry {
	/// The box around the layers in [`frame_of_layers`], if any of them has been drawn.
	pub fn around_layers(layers: &[LayerNodeIdentifier], network_interface: &NodeNetworkInterface) -> Option<Self> {
		let metadata = network_interface.document_metadata();
		let mut transform = frame_of_layers(layers.iter().copied(), network_interface);

		// Layers squashed flat still get a box, in a space widened just enough to be invertible
		let transform_tampered = is_flat(transform);
		if transform_tampered {
			transform.matrix2 += DMat2::IDENTITY * 1e-4;
		}

		let from_viewport = transform.inverse();
		let boxes = layers
			.iter()
			.filter_map(|&layer| metadata.bounding_box_with_transform(layer, from_viewport * metadata.transform_to_viewport(layer)));
		let bounds = boxes.reduce(Quad::combine_bounds)?;

		Some(Self {
			bounds,
			transform,
			transform_tampered,
		})
	}

	/// The box around the selected layers, as the transform cage has it, that a pivot is placed by.
	/// With only artboards selected, it's around those, and where nothing is drawn, it's a unit square in the space of the layers.
	pub fn around_selection(network_interface: &NodeNetworkInterface) -> Option<Self> {
		let selected_nodes = network_interface.selected_nodes();
		let selected: Vec<_> = selected_nodes.selected_visible_and_unlocked_layers(network_interface).collect();
		if selected.is_empty() {
			return None;
		}
		let artwork: Vec<_> = selected.iter().copied().filter(|layer| !network_interface.is_artboard(&layer.to_node(), &[])).collect();

		let around = Self::around_layers(&artwork, network_interface).or_else(|| Self::around_layers(&selected, network_interface));
		Some(around.unwrap_or_else(|| Self {
			bounds: [DVec2::ZERO, DVec2::ONE],
			transform: frame_of_layers(artwork, network_interface),
			transform_tampered: false,
		}))
	}

	/// The transform to the viewport from a space where the box goes from (0, 0) to (1, 1).
	pub fn box_to_viewport(&self) -> DAffine2 {
		let [min, max] = self.bounds;
		self.transform * DAffine2::from_translation(min) * DAffine2::from_scale(max - min)
	}

	/// Where in the viewport the position is that's given as a fraction of the way across and down the box.
	pub fn position_of(&self, fraction: DVec2) -> DVec2 {
		self.box_to_viewport().transform_point2(fraction)
	}

	/// The box with `movement` applied after its transform.
	pub fn moved_by(self, movement: DAffine2) -> Self {
		Self {
			transform: movement * self.transform,
			..self
		}
	}

	/// The corners of the box in the viewport.
	pub fn quad(&self) -> Quad {
		self.transform * Quad::from_box(self.bounds)
	}

	/// What a press at the cursor would do to the cage, which can only be turned if it's squashed flat.
	pub fn grab_at(&self, cursor: DVec2) -> Option<CageGrab> {
		if !self.transform_tampered
			&& let Some(edges) = self.check_selected_edges(cursor)
		{
			let closest_edge = self.get_closest_edge(edges, cursor);
			let skews = self.check_skew_handle(cursor, closest_edge);
			return Some(if skews { CageGrab::Skew(closest_edge) } else { CageGrab::Resize(edges) });
		}
		self.rotation_facing(cursor).map(|facing| CageGrab::Turn { facing })
	}

	/// Whether the position is out past a corner, beyond both of the sides that meet there. A side with no length has only its ends to be past.
	pub fn is_past_corner(&self, position: DVec2) -> bool {
		let position = self.transform.inverse().transform_point2(position);
		let [min, max] = [self.bounds[0].min(self.bounds[1]), self.bounds[0].max(self.bounds[1])];
		(position.cmple(min + MAX_LENGTH_FOR_NO_WIDTH_OR_HEIGHT) | position.cmpge(max - MAX_LENGTH_FOR_NO_WIDTH_OR_HEIGHT)).all()
	}

	/// The cursor for taking hold of the cage, turned as it is in the viewport.
	pub fn cursor(&self, grab: CageGrab) -> MouseCursorIcon {
		let [across, down] = [DVec2::X, DVec2::Y].map(|axis| self.transform.transform_vector2(axis).normalize_or_zero());

		match grab {
			// An edge is dragged along the axis crossing it, and a corner between the two axes
			CageGrab::Resize((top, bottom, left, right)) => {
				let toward = |negative: bool, positive: bool| if negative { -1. } else { f64::from(positive) };
				MouseCursorIcon::resize_along(across * toward(left, right) + down * toward(top, bottom))
			}
			CageGrab::Skew((top, bottom, ..)) => MouseCursorIcon::shear_along(if top || bottom { across } else { down }),
			CageGrab::Turn { facing } => MouseCursorIcon::Rotate { degrees: facing.round() as i32 },
		}
	}

	/// The edge that shows its skew handles with the cursor near its middle.
	pub fn edge_with_skew_handles(&self, cursor: DVec2) -> Option<EdgeBool> {
		let edge = self.get_closest_edge(self.check_selected_edges(cursor)?, cursor);
		self.over_extended_edge_midpoint(cursor, edge).then_some(edge)
	}
}

/// What a box around dragged or transformed layers snaps by, in document space.
#[derive(Clone, Debug)]
pub struct SnappingBox {
	/// The corners in order around the box, then the middles of its edges and its center.
	pub points: Vec<DVec2>,
	/// Which of the points make up the box.
	pub features: BoxFeatures,
	/// The corner nearest where the pointer took hold.
	pub nearest_corner: usize,
}

impl SnappingBox {
	pub fn new(corners: [DVec2; 4], grip: DVec2) -> Self {
		let mut points = corners_and_middles(corners);
		points.push(corners.iter().sum::<DVec2>() / 4.);

		// Along each document axis, the corner furthest toward either end carries that side of the box
		let side = |axis: usize, toward_high: bool| {
			let along = |&index: &usize| if toward_high { corners[index][axis] } else { -corners[index][axis] };
			(0..4).max_by(|a, b| along(a).total_cmp(&along(b)))
		};
		let features = BoxFeatures {
			corners: [0, 1, 2, 3],
			sides: [0, 1].map(|axis| [side(axis, false), side(axis, true)]),
		};

		let distance_to_grip = |index: &usize| corners[*index].distance_squared(grip);
		let nearest_corner = (0..4).min_by(|a, b| distance_to_grip(a).total_cmp(&distance_to_grip(b))).unwrap_or_default();

		Self { points, features, nearest_corner }
	}
}

/// How far a feature of a turn or skew must move per unit the lead moves to be snapped.
/// Less is rounding error on a feature that stays put, which the solver would divide by.
const MIN_FEATURE_TRAVEL: f64 = 1e-9;

/// What a turn about the pivot snaps by: each of the starts in document space that it moves, then the grip that carries it, which only follows.
pub fn turning_features(starts: &[DVec2], grip: DVec2, pivot: DVec2) -> Vec<FeatureMap> {
	let moves = |start: &DVec2| start.distance(pivot) > MIN_FEATURE_TRAVEL * grip.distance(pivot);
	let turned = |start: DVec2| FeatureMap::turning_about(start, grip, pivot);
	starts.iter().copied().filter(moves).chain([grip]).filter_map(turned).collect()
}

/// Snaps the [`turning_features`] of a turn that brings the grip to `free` in document space, and returns its angle as seen in the viewport.
pub fn snap_turn(features: &[FeatureMap], grip: DVec2, pivot: DVec2, free: DVec2, view: SnapView, snap_session: &mut SnapSession) -> Option<f64> {
	let lead = features.len().checked_sub(1)?;

	// The grip keeps to its circle so the turn does not also scale
	let options = PointOptions {
		required: Locus::circle(pivot, pivot.distance(grip)),
		snapping: Some(lead),
		ignores_grid: true,
		..Default::default()
	};
	let turned = snap_session.snap_features(view, features, lead, free, options);

	// Measured in the viewport, where a flipped canvas mirrors it
	let from_pivot = |point: DVec2| view.document.metadata().document_to_viewport.transform_vector2(point - pivot);
	let angle = from_pivot(grip).try_angle_to(from_pivot(turned))?;

	// Rounding aside, a grip that hasn't moved hasn't turned
	Some(if angle.abs() < 1e-9 { 0. } else { angle })
}

/// How a feature at the start in document space follows a stretch about the pivot by a scale along each of the axes.
/// A scale `held` at 1 gets a direction of its own, so features level with the pivot along that axis can still snap.
pub fn stretching_feature(start: DVec2, pivot: DVec2, axes: [DVec2; 2], held: [bool; 2]) -> FeatureMap {
	let mut feature = FeatureMap::stretching(start, pivot, axes);
	for axis in (0..2).filter(|&axis| held[axis]) {
		let column = feature.matrix.col_mut(axis);
		feature.offset += *column - axes[axis];
		*column = axes[axis];
	}
	feature
}

impl CageGeometry {
	/// Calculates the transformed handle positions based on the bounding box and the transform
	pub fn evaluate_transform_handle_positions(&self) -> [DVec2; 8] {
		let (left, top): (f64, f64) = self.bounds[0].into();
		let (right, bottom): (f64, f64) = self.bounds[1].into();
		[
			DVec2::new(left, top),
			DVec2::new(left, (top + bottom) / 2.),
			DVec2::new(left, bottom),
			DVec2::new((left + right) / 2., top),
			DVec2::new((left + right) / 2., bottom),
			DVec2::new(right, top),
			DVec2::new(right, (top + bottom) / 2.),
			DVec2::new(right, bottom),
		]
	}

	/// Whether any of the handles drawn at the corners and edge centers overlaps a pivot at the position in the viewport.
	pub fn has_handle_over_pivot(&self, pivot: DVec2) -> bool {
		const REACH: f64 = (RESIZE_HANDLE_SIZE + PIVOT_DIAMETER) / 2.;
		let drawn: &[usize] = match self.overlay_display_category() {
			TransformCageSizeCategory::Full => &[0, 1, 2, 3, 4, 5, 6, 7],
			TransformCageSizeCategory::ReducedLandscape => &[0, 1, 2, 5, 6, 7],
			TransformCageSizeCategory::ReducedPortrait => &[0, 2, 3, 4, 5, 7],
			TransformCageSizeCategory::ReducedBoth => &[0, 2, 5, 7],
			TransformCageSizeCategory::Narrow => &[1, 3, 4, 6],
			TransformCageSizeCategory::Flat => &[0, 7],
			TransformCageSizeCategory::Point => &[],
		};
		let handles = self.evaluate_transform_handle_positions();
		drawn.iter().any(|&index| self.transform.transform_point2(handles[index]).distance(pivot) <= REACH)
	}

	pub fn get_closest_edge(&self, edges: EdgeBool, cursor: DVec2) -> EdgeBool {
		if !edges.0 && !edges.1 && !edges.2 && !edges.3 {
			return (false, false, false, false);
		}

		let cursor = self.transform.inverse().transform_point2(cursor);
		let min = self.bounds[0].min(self.bounds[1]);
		let max = self.bounds[0].max(self.bounds[1]);

		let distances = [
			edges.0.then(|| (cursor - DVec2::new(cursor.x, min.y)).length_squared()),
			edges.1.then(|| (cursor - DVec2::new(cursor.x, max.y)).length_squared()),
			edges.2.then(|| (cursor - DVec2::new(min.x, cursor.y)).length_squared()),
			edges.3.then(|| (cursor - DVec2::new(max.x, cursor.y)).length_squared()),
		];

		let min_distance = distances.iter().filter_map(|&x| x).min_by(|a, b| a.partial_cmp(b).unwrap());

		match min_distance {
			Some(min) => (
				edges.0 && distances[0].is_some_and(|d| (d - min).abs() < f64::EPSILON),
				edges.1 && distances[1].is_some_and(|d| (d - min).abs() < f64::EPSILON),
				edges.2 && distances[2].is_some_and(|d| (d - min).abs() < f64::EPSILON),
				edges.3 && distances[3].is_some_and(|d| (d - min).abs() < f64::EPSILON),
			),
			None => (false, false, false, false),
		}
	}

	pub fn check_skew_handle(&self, cursor: DVec2, edge: EdgeBool) -> bool {
		let Some([start, end]) = self.edge_endpoints_vector_from_edge_bool(edge) else { return false };
		if (end - start).length_squared() < MIN_LENGTH_FOR_SKEW_TRIANGLE_VISIBILITY.powi(2) {
			return false;
		};

		let edge_dir = (end - start).normalize();
		let mid = start.midpoint(end);

		for direction in [-edge_dir, edge_dir] {
			let base = mid + direction * (3. + SKEW_TRIANGLE_OFFSET + SKEW_TRIANGLE_SIZE / 2.);
			let extension = cursor - base;
			let along_edge = extension.dot(edge_dir).abs();
			let along_perp = extension.perp_dot(edge_dir).abs();

			if along_edge <= SKEW_TRIANGLE_SIZE / 2. && along_perp <= BOUNDS_SELECT_THRESHOLD {
				return true;
			}
		}
		false
	}

	pub fn edge_endpoints_vector_from_edge_bool(&self, edges: EdgeBool) -> Option<[DVec2; 2]> {
		let quad = self.quad();
		let category = self.overlay_display_category();

		if matches!(
			category,
			TransformCageSizeCategory::Full | TransformCageSizeCategory::Narrow | TransformCageSizeCategory::ReducedLandscape
		) {
			if edges.0 {
				return Some([quad.top_left(), quad.top_right()]);
			}
			if edges.1 {
				return Some([quad.bottom_left(), quad.bottom_right()]);
			}
		}

		if matches!(
			category,
			TransformCageSizeCategory::Full | TransformCageSizeCategory::Narrow | TransformCageSizeCategory::ReducedPortrait
		) {
			if edges.2 {
				return Some([quad.top_left(), quad.bottom_left()]);
			}
			if edges.3 {
				return Some([quad.top_right(), quad.bottom_right()]);
			}
		}
		None
	}

	pub fn render_skew_gizmos(&self, overlay_context: &mut OverlayContext, hover_edge: EdgeBool) {
		let mut draw_edge_triangles = |start: DVec2, end: DVec2| {
			if (end - start).length() < MIN_LENGTH_FOR_SKEW_TRIANGLE_VISIBILITY {
				return;
			}
			overlay_context.skew_handles(start, end);
		};

		if let Some([start, end]) = self.edge_endpoints_vector_from_edge_bool(hover_edge) {
			draw_edge_triangles(start, end);
		}
	}

	pub fn over_extended_edge_midpoint(&self, mouse: DVec2, hover_edge: EdgeBool) -> bool {
		const HALF_WIDTH_OUTER_RECT: f64 = RESIZE_HANDLE_SIZE / 2. + SKEW_TRIANGLE_OFFSET + SKEW_TRIANGLE_SIZE;
		const HALF_WIDTH_INNER_RECT: f64 = SKEW_TRIANGLE_OFFSET + RESIZE_HANDLE_SIZE / 2.;

		const INNER_QUAD_CORNER: DVec2 = DVec2::new(HALF_WIDTH_INNER_RECT, RESIZE_HANDLE_SIZE / 2.);
		const FULL_QUAD_CORNER: DVec2 = DVec2::new(HALF_WIDTH_OUTER_RECT, BOUNDS_SELECT_THRESHOLD);

		let quad = self.quad();

		let Some([start, end]) = self.edge_endpoints_vector_from_edge_bool(hover_edge) else {
			return false;
		};
		if (end - start).length() < MIN_LENGTH_FOR_SKEW_TRIANGLE_VISIBILITY {
			return false;
		}

		let (angle, is_compact) = if hover_edge.0 || hover_edge.1 {
			let angle = (quad.top_left() - quad.top_right()).to_angle();
			(angle, (quad.top_left() - quad.bottom_left()).length_squared() < MIN_LENGTH_FOR_RESIZE_TO_INCLUDE_INTERIOR.powi(2))
		} else if hover_edge.2 || hover_edge.3 {
			let angle = (quad.top_left() - quad.bottom_left()).to_angle();
			(angle, (quad.top_left() - quad.top_right()).length_squared() < MIN_LENGTH_FOR_RESIZE_TO_INCLUDE_INTERIOR.powi(2))
		} else {
			return false;
		};

		let has_triangle_hover = self.check_skew_handle(mouse, hover_edge);
		let point = start.midpoint(end);

		if is_compact {
			let upper_rect = DAffine2::from_angle_translation(angle, point) * Quad::from_box([-FULL_QUAD_CORNER.with_y(0.), FULL_QUAD_CORNER]);
			let inter_triangle_quad = DAffine2::from_angle_translation(angle, point) * Quad::from_box([-INNER_QUAD_CORNER, INNER_QUAD_CORNER]);

			upper_rect.contains(mouse) || has_triangle_hover || inter_triangle_quad.contains(mouse)
		} else {
			let rect = DAffine2::from_angle_translation(angle, point) * Quad::from_box([-FULL_QUAD_CORNER, FULL_QUAD_CORNER]);

			rect.contains(mouse) || has_triangle_hover
		}
	}

	fn render_quad(&self, overlay_context: &mut OverlayContext) {
		let quad = self.quad();

		// Draw the bounding box rectangle
		overlay_context.quad(quad, None, None);
	}

	/// Update the position of the bounding box and transform handles
	pub fn render_overlays(&self, overlay_context: &mut OverlayContext, render_quad: bool) {
		let quad = self.quad();
		let category = self.overlay_display_category();

		let horizontal_edges = [quad.top_right().midpoint(quad.bottom_right()), quad.bottom_left().midpoint(quad.top_left())];
		let vertical_edges = [quad.top_left().midpoint(quad.top_right()), quad.bottom_right().midpoint(quad.bottom_left())];

		if render_quad {
			self.render_quad(overlay_context);
		}

		let horizontal_angle = (quad.top_left() - quad.bottom_left()).to_angle();
		let vertical_angle = (quad.top_left() - quad.top_right()).to_angle();

		// Draw the horizontal midpoint drag handles
		if matches!(
			category,
			TransformCageSizeCategory::Full | TransformCageSizeCategory::Narrow | TransformCageSizeCategory::ReducedLandscape
		) {
			for point in horizontal_edges {
				overlay_context.resize_handle(point, horizontal_angle);
			}
		}

		// Draw the vertical midpoint drag handles
		if matches!(
			category,
			TransformCageSizeCategory::Full | TransformCageSizeCategory::Narrow | TransformCageSizeCategory::ReducedPortrait
		) {
			for point in vertical_edges {
				overlay_context.resize_handle(point, vertical_angle);
			}
		}

		let angle = quad
			.edges()
			.map(|[x, y]| x.distance_squared(y))
			.into_iter()
			.reduce(|horizontal_distance, vertical_distance| if horizontal_distance > vertical_distance { horizontal_angle } else { vertical_angle })
			.unwrap_or_default();

		// Draw the corner drag handles
		if matches!(
			category,
			TransformCageSizeCategory::Full | TransformCageSizeCategory::ReducedBoth | TransformCageSizeCategory::ReducedLandscape | TransformCageSizeCategory::ReducedPortrait
		) {
			for point in quad.0 {
				overlay_context.resize_handle(point, angle);
			}
		}

		// Draw the flat line endpoint drag handles
		if category == TransformCageSizeCategory::Flat {
			overlay_context.resize_handle(self.transform.transform_point2(self.bounds[0]), angle);
			overlay_context.resize_handle(self.transform.transform_point2(self.bounds[1]), angle);
		}
	}

	/// Find the [`TransformCageSizeCategory`] of this bounding box based on size thresholds.
	fn overlay_display_category(&self) -> TransformCageSizeCategory {
		let quad = self.quad();

		// Check if the bounds are essentially the same because the width and height are smaller than MAX_LENGTH_FOR_NO_WIDTH_OR_HEIGHT
		if self.is_bounds_point() {
			return TransformCageSizeCategory::Point;
		}

		// Check if the area is essentially zero because either the width or height is smaller than MAX_LENGTH_FOR_NO_WIDTH_OR_HEIGHT
		if self.is_bounds_flat() {
			return TransformCageSizeCategory::Flat;
		}

		let vertical_length = (quad.top_left() - quad.top_right()).length_squared();
		let horizontal_length = (quad.bottom_left() - quad.top_left()).length_squared();
		let corners_visible = vertical_length >= MIN_LENGTH_FOR_CORNERS_VISIBILITY.powi(2) && horizontal_length >= MIN_LENGTH_FOR_CORNERS_VISIBILITY.powi(2);

		if corners_visible {
			let vertical_edge_visible = vertical_length > MIN_LENGTH_FOR_MIDPOINT_VISIBILITY.powi(2);
			let horizontal_edge_visible = horizontal_length > MIN_LENGTH_FOR_MIDPOINT_VISIBILITY.powi(2);

			return match (vertical_edge_visible, horizontal_edge_visible) {
				(true, true) => TransformCageSizeCategory::Full,
				(true, false) => TransformCageSizeCategory::ReducedPortrait,
				(false, true) => TransformCageSizeCategory::ReducedLandscape,
				(false, false) => TransformCageSizeCategory::ReducedBoth,
			};
		}

		TransformCageSizeCategory::Narrow
	}

	/// Determine if these bounds are flat ([`TransformCageSizeCategory::Flat`]), which means that the width and/or height is essentially zero and the bounds are a line with effectively no area. This can happen on actual lines (axis-aligned, i.e. drawn horizontally or vertically) or when an element is scaled to zero in X or Y. A flat transform cage can still be rotated by a transformation, but its local space remains flat.
	fn is_bounds_flat(&self) -> bool {
		(self.bounds[0] - self.bounds[1]).abs().cmple(DVec2::splat(MAX_LENGTH_FOR_NO_WIDTH_OR_HEIGHT)).any()
	}

	/// Determine if these bounds are point ([`TransformCageSizeCategory::Point`]), which means that the width and height are essentially zero and the bounds are a point with no area. This can happen on points when an element is scaled to zero in both X and Y, or if an element is just a single anchor point. A point transform cage cannot be rotated by a transformation, and its local space remains a point.
	fn is_bounds_point(&self) -> bool {
		(self.bounds[0] - self.bounds[1]).abs().cmple(DVec2::splat(MAX_LENGTH_FOR_NO_WIDTH_OR_HEIGHT)).all()
	}

	/// Determine if the given point in viewport space falls within the bounds of `self`.
	fn is_contained_in_bounds(&self, point: DVec2) -> bool {
		let document_point = self.transform.inverse().transform_point2(point);
		Quad::from_box(self.bounds).contains(document_point)
	}

	/// Compute the threshold in viewport space. This only works with affine transforms as it assumes lines remain parallel.
	fn compute_viewport_threshold(&self, scalar: f64) -> [f64; 2] {
		let inverse = self.transform.inverse();

		let viewport_x = self.transform.transform_vector2(DVec2::X).normalize_or_zero() * scalar;
		let viewport_y = self.transform.transform_vector2(DVec2::Y).normalize_or_zero() * scalar;

		let threshold_x = inverse.transform_vector2(viewport_x).length();
		let threshold_y = inverse.transform_vector2(viewport_y).length();

		[threshold_x, threshold_y]
	}

	/// Check if the user has selected the edge for dragging.
	///
	/// Returns which edge in the order:
	///
	/// `top, bottom, left, right`
	pub fn check_selected_edges(&self, cursor: DVec2) -> Option<EdgeBool> {
		let cursor = self.transform.inverse().transform_point2(cursor);

		let min = self.bounds[0].min(self.bounds[1]);
		let max = self.bounds[0].max(self.bounds[1]);

		let [threshold_x, threshold_y] = self.compute_viewport_threshold(BOUNDS_SELECT_THRESHOLD);
		let [corner_min_x, corner_min_y] = self.compute_viewport_threshold(MIN_LENGTH_FOR_CORNERS_VISIBILITY);
		let [edge_min_x, edge_min_y] = self.compute_viewport_threshold(MIN_LENGTH_FOR_RESIZE_TO_INCLUDE_INTERIOR);
		let [midpoint_threshold_x, midpoint_threshold_y] = self.compute_viewport_threshold(MIN_LENGTH_FOR_EDGE_RESIZE_PRIORITY_OVER_CORNERS);

		if (min.x - cursor.x < threshold_x && min.y - cursor.y < threshold_y) && (cursor.x - max.x < threshold_x && cursor.y - max.y < threshold_y) {
			let mut top = (cursor.y - min.y).abs() < threshold_y;
			let mut bottom = (max.y - cursor.y).abs() < threshold_y;
			let mut left = (cursor.x - min.x).abs() < threshold_x;
			let mut right = (max.x - cursor.x).abs() < threshold_x;

			let width = max.x - min.x;
			let height = max.y - min.y;

			if (left || right) && (top || bottom) {
				let horizontal_midpoint_x = (min.x + max.x) / 2.;
				let vertical_midpoint_y = (min.y + max.y) / 2.;

				if (cursor.x - horizontal_midpoint_x).abs() < midpoint_threshold_x {
					left = false;
					right = false;
				} else if (cursor.y - vertical_midpoint_y).abs() < midpoint_threshold_y {
					top = false;
					bottom = false;
				}
			}

			if width < edge_min_x || height <= edge_min_y {
				if self.transform_tampered {
					return None;
				}

				if min.x < cursor.x && cursor.x < max.x && cursor.y < max.y && cursor.y > min.y {
					return None;
				}

				// Prioritize single axis transformations on very small bounds
				if height < corner_min_y && (left || right) {
					top = false;
					bottom = false;
				}
				if width < corner_min_x && (top || bottom) {
					left = false;
					right = false;
				}

				// On bounds with no width/height, disallow transformation in the relevant axis
				if width < MAX_LENGTH_FOR_NO_WIDTH_OR_HEIGHT {
					left = false;
					right = false;
				}
				if height < MAX_LENGTH_FOR_NO_WIDTH_OR_HEIGHT {
					top = false;
					bottom = false;
				}
			}

			if top || bottom || left || right {
				return Some((top, bottom, left, right));
			}
		}

		None
	}

	/// The direction a turn of the cage from the cursor faces out from the cage's center, through the handle it's near, as degrees clockwise from pointing right in the viewport.
	/// Measured in the viewport, it follows the canvas however it's tilted or flipped.
	pub fn rotation_facing(&self, cursor: DVec2) -> Option<f64> {
		self.handle_facing(self.rotation_handle(cursor)?)
	}

	/// The handle nearest the cursor that a turn of the cage would be held by, as its place among [`Self::evaluate_transform_handle_positions`].
	fn rotation_handle(&self, cursor: DVec2) -> Option<usize> {
		if self.is_contained_in_bounds(cursor) || self.is_bounds_point() {
			return None;
		}
		let [threshold_x, threshold_y] = self.compute_viewport_threshold(BOUNDS_ROTATE_THRESHOLD);
		let local = self.transform.inverse().transform_point2(cursor);
		let handles = self.evaluate_transform_handle_positions();
		let near = |&index: &usize| (handles[index] - local).abs().cmplt(DVec2::new(threshold_x, threshold_y)).all();
		let viewport_distance_squared = |index: usize| self.transform.transform_vector2(handles[index] - local).length_squared();

		// A flat cage is turned only by its ends, the first and last handles
		let candidates: &[usize] = if self.is_bounds_flat() { &[0, 7] } else { &[0, 1, 2, 3, 4, 5, 6, 7] };
		candidates
			.iter()
			.copied()
			.filter(near)
			.min_by(|&a, &b| viewport_distance_squared(a).total_cmp(&viewport_distance_squared(b)))
	}

	/// The direction the handle faces out from the cage's center, as degrees clockwise from pointing right in the viewport.
	fn handle_facing(&self, handle: usize) -> Option<f64> {
		let handle = *self.evaluate_transform_handle_positions().get(handle)?;
		let center = (self.bounds[0] + self.bounds[1]) / 2.;
		let facing = self.transform.transform_point2(handle) - self.transform.transform_point2(center);
		facing.try_normalize().map(|direction| direction.y.atan2(direction.x).to_degrees())
	}
}

impl Skewing {
	fn begin(edges: SelectedEdges, layers: &[LayerNodeIdentifier], grip: DVec2, center: DVec2, document: &DocumentMessageHandler) -> Self {
		let (to_document, from_document) = (edges.to_document, edges.to_document.inverse());
		let dragged = edges.pivot_from_bounds(edges.bounds[1], edges.bounds[0]);
		let opposite = edges.pivot_from_bounds(edges.bounds[0], edges.bounds[1]);
		let (along, across) = if edges.top || edges.bottom { (DVec2::X, DVec2::Y) } else { (DVec2::Y, DVec2::X) };

		let lead_start = to_document.transform_point2(dragged);
		let mut starts = vec![lead_start];
		let others = corners_and_middles(Quad::from_box(edges.bounds).0).into_iter().filter(|point| !point.abs_diff_eq(dragged, 1e-9));
		starts.extend(others.map(|point| to_document.transform_point2(point)));
		push_nearest_anchors(&mut starts, document, layers, grip);

		// Each point follows by the fraction of the way it lies from what stays put to the dragged edge
		let features_with_fixed = |fixed: DVec2| {
			let height = (dragged - fixed).dot(across);
			let following = |&start: &DVec2| {
				let fraction = (from_document.transform_point2(start) - fixed).dot(across) / height;
				(fraction.is_finite() && fraction.abs() > MIN_FEATURE_TRAVEL).then(|| FeatureMap::following(start, lead_start, fraction))
			};
			std::iter::once(FeatureMap::IDENTITY).chain(starts.iter().skip(1).filter_map(following)).collect()
		};

		Self {
			lead_start,
			edge_direction: to_document.transform_vector2(along),
			features: features_with_fixed(opposite),
			features_about_center: features_with_fixed(from_document.transform_point2(center)),
			edges,
		}
	}

	/// Where the middle of the dragged edge goes in document space as the pointer travels, which snaps if there's a session to do that with.
	fn edge_middle(&self, travel: DVec2, view: SnapView, snap_session: Option<&mut SnapSession>, keys: CageDragKeys) -> DVec2 {
		let free = self.lead_start + travel;
		let Some(snap_session) = snap_session else { return free };

		// Unless free movement is on, the edge slides only along itself
		let required = if keys.free_skew { None } else { Locus::line(self.lead_start, self.edge_direction) };
		let options = PointOptions { required, ..Default::default() };
		let features = if keys.about_center { &self.features_about_center } else { &self.features };
		snap_session.snap_features(view, features, 0, free, options)
	}
}

/// The corners of a box, in order around it, then the middles of its edges.
fn corners_and_middles(corners: [DVec2; 4]) -> Vec<DVec2> {
	let middles = [0, 1, 2, 3].map(|i| (corners[i] + corners[(i + 1) % 4]) / 2.);
	corners.into_iter().chain(middles).collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn resize_and_shear_cursors_turn_with_the_cage() {
		let cursor_at = |transform: DAffine2, x: f64, y: f64| {
			let bounds = [DVec2::ZERO, DVec2::new(200., 100.)];
			let cage = CageGeometry {
				bounds,
				transform,
				..Default::default()
			};
			let grab = cage.grab_at(transform.transform_point2(DVec2::new(x, y)));
			cage.cursor(grab.expect("the cage should be under the pointer"))
		};
		let resize = |degrees: i32| MouseCursorIcon::Resize { degrees };
		let shear = |degrees: i32| MouseCursorIcon::Shear { degrees };

		// Resizing is across an edge or diagonal at a corner, and shearing is along an edge, by the triangles beside its middle
		let upright = DAffine2::IDENTITY;
		assert_eq!([cursor_at(upright, 200., 50.), cursor_at(upright, 100., 0.)], [resize(0), resize(90)]);
		assert_eq!([cursor_at(upright, 200., 100.), cursor_at(upright, 200., 0.)], [resize(45), resize(135)]);
		assert_eq!([cursor_at(upright, 110., 0.), cursor_at(upright, 0., 60.)], [shear(0), shear(90)]);

		let turned = DAffine2::from_angle(30_f64.to_radians());
		assert_eq!([cursor_at(turned, 200., 50.), cursor_at(turned, 100., 100.)], [resize(30), resize(120)]);
		assert_eq!([cursor_at(turned, 0., 0.), cursor_at(turned, 0., 100.)], [resize(75), resize(165)]);
		assert_eq!([cursor_at(turned, 90., 100.), cursor_at(turned, 200., 40.)], [shear(30), shear(120)]);

		let mirrored = DAffine2::from_scale(DVec2::new(-1., 1.)) * turned;
		assert_eq!([cursor_at(mirrored, 200., 50.), cursor_at(mirrored, 110., 0.)], [resize(150), shear(150)]);

		// With its sides leaning 60 degrees, the top still slides level, but is resized along the sides
		let leaning = DAffine2::from_mat2(DMat2::from_cols(DVec2::X, DVec2::new(1., 3_f64.sqrt())));
		assert_eq!([cursor_at(leaning, 100., 0.), cursor_at(leaning, 200., 100.)], [resize(60), resize(30)]);
		assert_eq!([cursor_at(leaning, 110., 0.), cursor_at(leaning, 0., 55.)], [shear(0), shear(60)]);
	}

	#[test]
	fn rotate_cursor_faces_out_from_the_nearest_handle_of_a_small_cage() {
		let cage = CageGeometry {
			bounds: [DVec2::ZERO, DVec2::splat(12.)],
			transform: DAffine2::IDENTITY,
			..Default::default()
		};
		let facing_at = |x: f64, y: f64| cage.handle_facing(cage.rotation_handle(DVec2::new(x, y)).expect("a handle should be within reach")).map(f64::round);

		assert_eq!([facing_at(18., 18.), facing_at(18., 6.), facing_at(18., -6.)], [Some(45.), Some(0.), Some(-45.)]);
		assert_eq!([facing_at(-6., -6.), facing_at(-6., 18.), facing_at(6., 18.)], [Some(-135.), Some(135.), Some(90.)]);
	}

	#[test]
	fn only_the_handles_that_are_drawn_count_as_over_the_pivot() {
		let over_pivot = |size: DVec2, pivot: DVec2| {
			let cage = CageGeometry {
				bounds: [DVec2::ZERO, size],
				transform: DAffine2::IDENTITY,
				..Default::default()
			};
			cage.has_handle_over_pivot(pivot)
		};
		let (top_left, top) = (DVec2::ZERO, DVec2::new(100., 0.));

		let [full, flat, point] = [DVec2::new(200., 100.), DVec2::new(200., 0.), DVec2::ZERO];
		assert_eq!([over_pivot(full, top_left), over_pivot(full, top)], [true, true]);
		assert_eq!([over_pivot(flat, top_left), over_pivot(flat, top)], [true, false]);
		assert!(!over_pivot(point, top_left));
	}

	/// Each edge of a box alone, with the transform of the box to the document.
	fn each_edge(to_document: DAffine2) -> [SelectedEdges; 4] {
		let edges = [(true, false, false, false), (false, true, false, false), (false, false, true, false), (false, false, false, true)];
		edges.map(|edge| SelectedEdges::new(edge, [DVec2::NEG_ONE, DVec2::ONE], to_document))
	}

	#[test]
	fn skew_transform_singular() {
		// The determinant is 0.
		for edge in each_edge(DAffine2::from_cols_array(&[2.; 6])) {
			// This shouldn't panic. We don't really care about the behavior in this test.
			let _ = edge.skew_transform(DVec2::new(1.5, 1.5), None, false);
		}
	}

	#[test]
	fn skew_transform_correct() {
		// Random transform with det != 0.
		let to_document = DAffine2::from_cols_array(&[2., 1., 0., 1., 2., 3.]);
		for edge in each_edge(to_document) {
			// Random pointer position.
			let pointer = DVec2::new(1.5, 1.5);
			let final_transform = edge.skew_transform(pointer, None, false);

			// This is the current handle that goes under the pointer.
			let opposite = edge.pivot_from_bounds(edge.bounds[0], edge.bounds[1]);
			let dragging_point = edge.pivot_from_bounds(edge.bounds[1], edge.bounds[0]);

			let parallel_to_x = edge.top || edge.bottom;
			let parallel_to_y = !parallel_to_x && (edge.left || edge.right);
			let drag = to_document.inverse().transform_vector2(pointer - to_document.transform_point2(dragging_point));

			let sign = if edge.top || edge.left { -1. } else { 1. };
			let scale_factor = (edge.bounds[1] - edge.bounds[0])[parallel_to_x as usize].abs().recip() * sign;
			let scaled_drag = drag * scale_factor;

			let skew = DAffine2::from_mat2(DMat2::from_cols_array(&[
				1.,
				if parallel_to_y { scaled_drag.y } else { 0. },
				if parallel_to_x { scaled_drag.x } else { 0. },
				1.,
			]));

			let constructed_transform = to_document * DAffine2::from_translation(opposite) * skew * DAffine2::from_translation(-opposite) * to_document.inverse();

			assert_eq!(constructed_transform, final_transform);
		}
	}
}
