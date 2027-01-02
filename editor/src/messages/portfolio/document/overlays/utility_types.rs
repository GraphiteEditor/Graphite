use crate::consts::{
	ARC_SWEEP_GIZMO_RADIUS, COLOR_OVERLAY_BLACK, COLOR_OVERLAY_BLUE, COLOR_OVERLAY_BLUE_50, COLOR_OVERLAY_GREEN, COLOR_OVERLAY_RED, COLOR_OVERLAY_WHITE, COLOR_OVERLAY_WHITE_05, COLOR_OVERLAY_YELLOW,
	COLOR_OVERLAY_YELLOW_DULL, COMPASS_ROSE_ARROW_SIZE, COMPASS_ROSE_HOVER_RING_DIAMETER, COMPASS_ROSE_MAIN_RING_DIAMETER, COMPASS_ROSE_RING_INNER_DIAMETER, CURVATURE_COMB_DEFAULT_SCALE,
	DOWEL_PIN_RADIUS, GRADIENT_MIDPOINT_DIAMOND_RADIUS, MANIPULATOR_GROUP_MARKER_SIZE, PIVOT_CROSSHAIR_LENGTH, PIVOT_CROSSHAIR_THICKNESS, PIVOT_DIAMETER, RESIZE_HANDLE_SIZE, SKEW_TRIANGLE_OFFSET,
	SKEW_TRIANGLE_SIZE,
};
use crate::messages::portfolio::document::overlays::utility_functions::hex_to_rgba_u8;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::fonts::FALLBACK_FONT_RESOURCE;
use crate::messages::prelude::Message;
use crate::messages::prelude::ViewportMessageHandler;
use crate::messages::tool::common_functionality::shapes::shape_utility::format_rounded;
use crate::messages::viewport::ToPhysical;
use core::borrow::Borrow;
use core::f64::consts::{FRAC_PI_2, PI, TAU};
use glam::{DAffine2, DVec2};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeNetwork};
use graphene_std::list::{Item, List};
use graphene_std::math::quad::Quad;
use graphene_std::renderer::RenderMetadata;
use graphene_std::renderer::vello_scene_builder::VelloSceneBuilder;
use graphene_std::text::{TextAlign, TextContext, TypesettingConfig};
use graphene_std::vector::click_target::{ClickTarget, ClickTargetType};
use graphene_std::vector::misc::point_to_dvec2;
use graphene_std::vector::{PointId, SegmentId, Vector, VectorGeometry, no_paths, path, paths_from_list_row_attributes};
use graphene_std::{ATTR_TRANSFORM, NodeParameter};
use kurbo::{self, BezPath, ParamCurve};
use kurbo::{Affine, PathSeg};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use vello_gpu::peniko;

pub type OverlayProvider = fn(OverlayContext) -> Message;

pub fn empty_provider() -> OverlayProvider {
	|_| Message::NoOp
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GizmoEmphasis {
	Regular,
	Hovered,
	Active,
}

/// Types of overlays used by DocumentMessage to enable/disable the selected set of viewport overlays.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum OverlaysType {
	ArtboardName,
	CompassRose,
	QuickMeasurement,
	TransformMeasurement,
	TransformCage,
	HoverOutline,
	SelectionOutline,
	LayerOriginCross,
	Pivot,
	Origin,
	Path,
	Anchors,
	Handles,
	PointIndex,
	PathEnds,
	PathIndex,
	PathDirection,
	CurvatureComb,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Copy, Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OverlaysVisibilitySettings {
	pub all: bool,
	pub artboard_name: bool,
	pub compass_rose: bool,
	pub quick_measurement: bool,
	pub transform_measurement: bool,
	pub transform_cage: bool,
	pub hover_outline: bool,
	pub selection_outline: bool,
	pub layer_origin_cross: bool,
	pub pivot: bool,
	pub origin: bool,
	pub path: bool,
	pub anchors: bool,
	pub handles: bool,
	pub point_index: bool,
	pub path_ends: bool,
	pub path_index: bool,
	pub path_direction: bool,
	pub curvature_comb: bool,
	/// How far the curvature comb's teeth reach, as the curvature times this scale in square document pixels.
	pub curvature_comb_scale: f64,
}

impl Default for OverlaysVisibilitySettings {
	fn default() -> Self {
		Self {
			all: true,
			artboard_name: true,
			compass_rose: true,
			quick_measurement: true,
			transform_measurement: true,
			transform_cage: true,
			hover_outline: true,
			selection_outline: true,
			layer_origin_cross: true,
			pivot: true,
			origin: true,
			path: true,
			anchors: true,
			handles: true,
			point_index: false,
			path_ends: true,
			path_index: false,
			path_direction: false,
			curvature_comb: false,
			curvature_comb_scale: CURVATURE_COMB_DEFAULT_SCALE,
		}
	}
}

impl OverlaysVisibilitySettings {
	pub fn all(&self) -> bool {
		self.all
	}

	pub fn artboard_name(&self) -> bool {
		self.all && self.artboard_name
	}

	pub fn compass_rose(&self) -> bool {
		self.all && self.compass_rose
	}

	pub fn quick_measurement(&self) -> bool {
		self.all && self.quick_measurement
	}

	pub fn transform_measurement(&self) -> bool {
		self.all && self.transform_measurement
	}

	pub fn transform_cage(&self) -> bool {
		self.all && self.transform_cage
	}

	pub fn hover_outline(&self) -> bool {
		self.all && self.hover_outline
	}

	pub fn selection_outline(&self) -> bool {
		self.all && self.selection_outline
	}

	pub fn layer_origin_cross(&self) -> bool {
		self.all && self.layer_origin_cross
	}

	pub fn pivot(&self) -> bool {
		self.all && self.pivot
	}

	pub fn origin(&self) -> bool {
		self.all && self.origin
	}

	pub fn path(&self) -> bool {
		self.all && self.path
	}

	pub fn anchors(&self) -> bool {
		self.all && self.anchors
	}

	pub fn handles(&self) -> bool {
		self.all && self.anchors && self.handles
	}

	pub fn point_index(&self) -> bool {
		self.all && self.anchors && self.point_index
	}

	pub fn path_ends(&self) -> bool {
		self.all && self.anchors && self.path_ends
	}

	pub fn path_index(&self) -> bool {
		self.all && self.anchors && self.path_index
	}

	pub fn path_direction(&self) -> bool {
		self.all && self.anchors && self.path_direction
	}

	pub fn curvature_comb(&self) -> bool {
		self.all && self.anchors && self.curvature_comb
	}
}

/// Records overlay draw commands, which the graph runtime replays over each new frame of artwork.
/// Commands can look up layers in that frame's render, so the overlays stay aligned with the artwork.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct OverlayContext {
	// Serde functionality isn't used but is required by the message system macros
	#[serde(skip)]
	commands: Arc<Mutex<Vec<OverlayCommand>>>,
	pub viewport: ViewportMessageHandler,
	pub visibility_settings: OverlaysVisibilitySettings,
}

type OverlayCommand = Box<dyn Fn(&mut OverlayContextInternal, &RenderedLayers) + Send>;

// Manual implementations since the commands are closures
impl PartialEq for OverlayContext {
	fn eq(&self, other: &Self) -> bool {
		self.viewport == other.viewport && self.visibility_settings == other.visibility_settings
	}
}

impl std::fmt::Debug for OverlayContext {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("OverlayContext")
			.field("viewport", &self.viewport)
			.field("visibility_settings", &self.visibility_settings)
			.finish_non_exhaustive()
	}
}

// Message hashing isn't used but is required by the message system macros
impl core::hash::Hash for OverlayContext {
	fn hash<H: std::hash::Hasher>(&self, _state: &mut H) {}
}

/// Layer geometry and transforms from one render, used to place overlays over its artwork.
#[derive(Debug, Default)]
pub struct RenderedLayers {
	/// The footprint transform of each rendered layer, from document space to the viewport.
	footprints: HashMap<NodeId, DAffine2>,
	local_transforms: HashMap<NodeId, DAffine2>,
	/// The outline targets of each layer, or its click targets if it has no outlines.
	/// A group's targets exclude those of its descendants.
	targets: HashMap<NodeId, Vec<Arc<ClickTarget>>>,
	/// The output of each Path node, computed by applying its modification to the input the render recorded.
	path_vectors: HashMap<NodeId, VectorGeometry>,
	layer_vectors: HashMap<NodeId, Arc<Item<Vector>>>,
	/// The box of each text layer, as a transform of the unit square into the layer's space.
	text_frames: HashMap<NodeId, DAffine2>,
}

/// An anchor in the viewport, marked by a square that's turned as its layer is.
#[derive(Clone, Copy, Debug)]
pub struct TurnedAnchor {
	pub position: DVec2,
	pub angle: f64,
}

impl TurnedAnchor {
	/// Places anchors from the layer's own space.
	pub fn placed_by(layer_to_viewport: DAffine2) -> impl Fn(DVec2) -> Self {
		let angle = layer_to_viewport.transform_vector2(DVec2::X).to_angle();
		move |position| Self {
			position: layer_to_viewport.transform_point2(position),
			angle,
		}
	}

	/// The turn about the center of its square, by the angle past the last quarter turn, which looks the same.
	/// It's left upright when that's next to nothing, so its edges stay crisp.
	fn turn_about(self, center: kurbo::Point) -> Affine {
		let angle = self.angle.rem_euclid(FRAC_PI_2);
		let is_upright = angle.min(FRAC_PI_2 - angle) < 1e-4;
		if is_upright { Affine::IDENTITY } else { Affine::rotate_about(angle, center) }
	}
}

/// Identifies where a layer's editable vector and its transform come from, matching `compute_modified_vector` and `transform_to_viewport_if_feeds`.
#[derive(Clone, Copy, Debug)]
pub struct LayerVectorSource {
	pub layer: LayerNodeIdentifier,
	/// The visible upstream Path node. Its rendered output is the vector if the render recorded it.
	pub path_node: Option<NodeId>,
	pub local_transform_feeds: bool,
	/// The editor's transform from the editable vector to the viewport, for when the render lacks the layer.
	pub layer_to_viewport: DAffine2,
}

impl RenderedLayers {
	/// Collects the layers from the render metadata and computes each Path node's output from its recorded input and its modification in `network`.
	pub fn new(metadata: &RenderMetadata, path_inputs: &HashMap<NodeId, VectorGeometry>, network: Option<&NodeNetwork>) -> Self {
		let mut targets = metadata.click_targets.clone();
		targets.extend(metadata.outlines.iter().map(|(node, outlines)| (*node, outlines.clone())));

		let path_vectors = path_inputs
			.iter()
			.map(|(&path_node, input)| {
				let mut vector = input.clone();
				let modification = network
					.and_then(|network| network.nodes.get(&path_node))
					.and_then(|node| node.inputs.get(path::ModificationInput::INDEX))
					.and_then(|input| input.as_value());
				if let Some(TaggedValue::VectorModification(modification)) = modification {
					modification.apply(&mut vector.vector, &mut vector.paths);
				}
				(path_node, vector)
			})
			.collect();

		Self {
			footprints: metadata.upstream_footprints.iter().map(|(node, footprint)| (*node, footprint.transform)).collect(),
			local_transforms: metadata.local_transforms.clone(),
			targets,
			path_vectors,
			layer_vectors: metadata.vector_data.clone(),
			text_frames: metadata.text_frames.clone(),
		}
	}

	/// The layer's transform to the viewport, if the render has the layer.
	fn transform_to_viewport(&self, layer: LayerNodeIdentifier, include_local: bool) -> Option<DAffine2> {
		let node = layer.to_node();
		let local_transform = include_local.then(|| self.local_transforms.get(&node).copied()).flatten().unwrap_or_default();
		self.footprints.get(&node).map(|footprint| *footprint * local_transform)
	}

	/// The layer's transform to the viewport and its own targets, if the render has the layer.
	pub fn layer(&self, layer: LayerNodeIdentifier) -> Option<(DAffine2, &[Arc<ClickTarget>])> {
		let transform = self.transform_to_viewport(layer, true)?;
		Some((transform, self.targets.get(&layer.to_node()).map(Vec::as_slice).unwrap_or_default()))
	}

	/// The viewport-space movement of the layer from `layer_to_viewport`, its transform when the overlays were made, to its transform in this render.
	/// Returns the identity if the render lacks the layer or `layer_to_viewport` isn't invertible.
	pub fn movement(&self, layer: LayerNodeIdentifier, layer_to_viewport: DAffine2) -> DAffine2 {
		match self.transform_to_viewport(layer, true) {
			Some(rendered) if layer_to_viewport.matrix2.determinant() != 0. => rendered * layer_to_viewport.inverse(),
			_ => DAffine2::IDENTITY,
		}
	}

	/// The layer's transform to the viewport and the box of its text in the layer's space, if the render has them.
	pub fn text_box(&self, layer: LayerNodeIdentifier) -> Option<(DAffine2, Quad)> {
		let frame = *self.text_frames.get(&layer.to_node())?;
		Some((self.transform_to_viewport(layer, true)?, frame * Quad::from_box([DVec2::ZERO, DVec2::ONE])))
	}

	/// The layer's editable vector and its transform to the viewport, if the render has them.
	pub fn vector(&self, source: LayerVectorSource) -> Option<(Cow<'_, VectorGeometry>, DAffine2)> {
		let transform = self.transform_to_viewport(source.layer, source.local_transform_feeds)?;

		let vector = match source.path_node.and_then(|path_node| self.path_vectors.get(&path_node)) {
			Some(vector) => Cow::Borrowed(vector),
			None => Cow::Owned(VectorGeometry::from_item(self.layer_vectors.get(&source.layer.to_node())?)),
		};

		Some((vector, transform))
	}
}

fn owned(color: Option<&str>) -> Option<String> {
	color.map(str::to_owned)
}

impl OverlayContext {
	pub(super) fn new(viewport: ViewportMessageHandler, visibility_settings: OverlaysVisibilitySettings) -> Self {
		Self {
			commands: Arc::default(),
			viewport,
			visibility_settings,
		}
	}

	/// Draws the recorded overlays, resolving layers against `rendered`.
	pub fn render(&self, rendered: &RenderedLayers) -> OverlayScenes {
		let mut overlays = OverlayContextInternal::new(self.viewport);
		for command in self.commands().iter() {
			command(&mut overlays, rendered);
		}

		OverlayScenes {
			scene: overlays.scene,
			contrasting_scene: overlays.contrasting_scene,
		}
	}

	fn commands(&'_ self) -> MutexGuard<'_, Vec<OverlayCommand>> {
		self.commands.lock().expect("Failed to lock the overlay commands")
	}

	fn record(&self, command: impl Fn(&mut OverlayContextInternal) + Send + 'static) {
		self.record_resolved(move |overlays, _| command(overlays));
	}

	fn record_resolved(&self, command: impl Fn(&mut OverlayContextInternal, &RenderedLayers) + Send + 'static) {
		self.commands().push(Box::new(command));
	}

	/// Defers `draw` until render time and passes it the movement of `layer` since `layer_to_viewport` (see [`RenderedLayers::movement`]).
	/// Used for overlays placed by a layer's transform, such as its transform cage.
	pub fn follow_layer(&mut self, layer: LayerNodeIdentifier, layer_to_viewport: DAffine2, draw: impl Fn(&mut OverlayContext, DAffine2) + Send + 'static) {
		self.with_rendered_layers(move |overlay_context, rendered| draw(overlay_context, rendered.movement(layer, layer_to_viewport)));
	}

	/// Defers `draw` until render time and passes it the layers of the render the overlays are shown over.
	pub fn with_rendered_layers(&mut self, draw: impl Fn(&mut OverlayContext, &RenderedLayers) + Send + 'static) {
		let (viewport, visibility_settings) = (self.viewport, self.visibility_settings);
		self.record_resolved(move |overlays, rendered| {
			let overlay_context = &mut OverlayContext::new(viewport, visibility_settings);
			draw(overlay_context, rendered);

			for command in overlay_context.commands().iter() {
				command(overlays, rendered);
			}
		});
	}

	pub fn quad(&mut self, quad: Quad, stroke_color: Option<&str>, color_fill: Option<&str>) {
		let (stroke_color, color_fill) = (owned(stroke_color), owned(color_fill));
		self.record(move |overlays| overlays.quad(quad, stroke_color.as_deref(), color_fill.as_deref()));
	}

	pub fn draw_triangle(&mut self, base: DVec2, direction: DVec2, size: f64, color_fill: Option<&str>, color_stroke: Option<&str>) {
		let (color_fill, color_stroke) = (owned(color_fill), owned(color_stroke));
		self.record(move |overlays| overlays.draw_triangle(base, direction, size, color_fill.as_deref(), color_stroke.as_deref()));
	}

	pub fn dashed_quad(&mut self, quad: Quad, stroke_color: Option<&str>, color_fill: Option<&str>, dash_width: Option<f64>, dash_gap_width: Option<f64>, dash_offset: Option<f64>) {
		let (stroke_color, color_fill) = (owned(stroke_color), owned(color_fill));
		self.record(move |overlays| overlays.dashed_quad(quad, stroke_color.as_deref(), color_fill.as_deref(), dash_width, dash_gap_width, dash_offset));
	}

	pub fn polygon(&mut self, polygon: &[DVec2], stroke_color: Option<&str>, color_fill: Option<&str>) {
		let (polygon, stroke_color, color_fill) = (polygon.to_vec(), owned(stroke_color), owned(color_fill));
		self.record(move |overlays| overlays.polygon(&polygon, stroke_color.as_deref(), color_fill.as_deref()));
	}

	pub fn dashed_polygon(&mut self, polygon: &[DVec2], stroke_color: Option<&str>, color_fill: Option<&str>, dash_width: Option<f64>, dash_gap_width: Option<f64>, dash_offset: Option<f64>) {
		let (polygon, stroke_color, color_fill) = (polygon.to_vec(), owned(stroke_color), owned(color_fill));
		self.record(move |overlays| overlays.dashed_polygon(&polygon, stroke_color.as_deref(), color_fill.as_deref(), dash_width, dash_gap_width, dash_offset));
	}

	pub fn line(&mut self, start: DVec2, end: DVec2, color: Option<&str>, thickness: Option<f64>) {
		let color = owned(color);
		self.record(move |overlays| overlays.line(start, end, color.as_deref(), thickness));
	}

	#[allow(clippy::too_many_arguments)]
	pub fn dashed_line(&mut self, start: DVec2, end: DVec2, color: Option<&str>, thickness: Option<f64>, dash_width: Option<f64>, dash_gap_width: Option<f64>, dash_offset: Option<f64>) {
		let color = owned(color);
		self.record(move |overlays| overlays.dashed_line(start, end, color.as_deref(), thickness, dash_width, dash_gap_width, dash_offset));
	}

	/// Draws one side of a polygon thicker over its [dashed outline](Self::dashed_polygon), with the same dashes. The first side is from its first point to its second.
	pub fn dashed_polygon_side(&mut self, polygon: &[DVec2], side: usize, color: &str, thickness: f64, dash_width: f64, dash_gap_width: f64) {
		let (polygon, color) = (polygon.to_vec(), color.to_owned());
		self.record(move |overlays| overlays.dashed_polygon_side(&polygon, side, &color, thickness, dash_width, dash_gap_width));
	}

	pub fn hover_manipulator_handle(&mut self, position: DVec2, selected: bool) {
		self.record(move |overlays| overlays.hover_manipulator_handle(position, selected));
	}

	pub fn hover_manipulator_anchor(&mut self, position: DVec2, selected: bool) {
		self.record(move |overlays| overlays.hover_manipulator_anchor(position, selected));
	}

	pub fn manipulator_handle(&mut self, position: DVec2, selected: bool, color: Option<&str>) {
		let color = owned(color);
		self.record(move |overlays| overlays.manipulator_handle(position, selected, color.as_deref()));
	}

	pub fn manipulator_anchor(&mut self, position: DVec2, selected: bool, color: Option<&str>) {
		let color = owned(color);
		self.record(move |overlays| overlays.manipulator_anchor(position, selected, color.as_deref()));
	}

	pub fn gradient_color_stop(&mut self, position: DVec2, emphasis: GizmoEmphasis, color: &str, small: bool) {
		let color = color.to_owned();
		self.record(move |overlays| overlays.gradient_color_stop(position, emphasis, &color, small));
	}

	pub fn gradient_midpoint(&mut self, position: DVec2, emphasis: GizmoEmphasis, angle: f64) {
		self.record(move |overlays| overlays.gradient_midpoint(position, emphasis, angle));
	}

	pub fn resize_handle(&mut self, position: DVec2, rotation: f64) {
		self.record(move |overlays| overlays.resize_handle(position, rotation));
	}

	pub fn skew_handles(&mut self, edge_start: DVec2, edge_end: DVec2) {
		self.record(move |overlays| overlays.skew_handles(edge_start, edge_end));
	}

	pub fn square(&mut self, position: DVec2, size: Option<f64>, color_fill: Option<&str>, color_stroke: Option<&str>) {
		let (color_fill, color_stroke) = (owned(color_fill), owned(color_stroke));
		self.record(move |overlays| overlays.square(position, size, color_fill.as_deref(), color_stroke.as_deref()));
	}

	/// Draws what `draw` does in the colors contrasting with the artwork beneath, whatever color it's drawn in here.
	/// It's faded to the `opacity` as a whole, so it's no stronger where its parts overlap.
	pub fn contrasting(&mut self, opacity: f32, draw: impl FnOnce(&mut Self)) {
		self.record(move |overlays| {
			overlays.swap_contrasting_scene();
			overlays.scene.push_viewport_layer(peniko::Mix::Normal, opacity);
		});
		draw(self);
		self.record(|overlays| {
			overlays.scene.pop_layer();
			overlays.swap_contrasting_scene();
		});
	}

	/// Draws what `draw` does cut away inside a square at each anchor, each outlined but left unfilled, for use within [`Self::contrasting`].
	pub fn around_hollow_anchors(&mut self, anchors: Vec<TurnedAnchor>, draw: impl FnOnce(&mut Self)) {
		self.record(|overlays| overlays.scene.push_viewport_layer(peniko::Mix::Normal, 1.));
		draw(self);
		self.record(move |overlays| {
			overlays.end_layer_around_anchors(&anchors, MANIPULATOR_GROUP_MARKER_SIZE + 1.);

			let squares = overlays.squares_around(&anchors, MANIPULATOR_GROUP_MARKER_SIZE);
			let (transform, color) = (overlays.get_transform(), OverlayContextInternal::parse_color(COLOR_OVERLAY_WHITE));
			overlays.scene.stroke(&kurbo::Stroke::new(1.), transform, color, None, &squares);
		});
	}

	/// Fills a square dot about `size` pixels across at each position, all in one fill, with their edges on whole physical pixels so they stay crisp.
	pub fn dots(&mut self, positions: &[DVec2], size: f64, color: &str) {
		let (positions, color) = (positions.to_vec(), color.to_owned());
		self.record(move |overlays| overlays.dots(&positions, size, &color));
	}

	pub fn circle(&mut self, position: DVec2, radius: f64, color_fill: Option<&str>, color_stroke: Option<&str>) {
		let (color_fill, color_stroke) = (owned(color_fill), owned(color_stroke));
		self.record(move |overlays| overlays.circle(position, radius, color_fill.as_deref(), color_stroke.as_deref()));
	}

	#[allow(clippy::too_many_arguments)]
	pub fn dashed_ellipse(
		&mut self,
		center: DVec2,
		radius_x: f64,
		radius_y: f64,
		rotation: Option<f64>,
		start_angle: Option<f64>,
		end_angle: Option<f64>,
		counterclockwise: Option<bool>,
		color_fill: Option<&str>,
		color_stroke: Option<&str>,
		dash_width: Option<f64>,
		dash_gap_width: Option<f64>,
		dash_offset: Option<f64>,
	) {
		let (color_fill, color_stroke) = (owned(color_fill), owned(color_stroke));
		self.record(move |overlays| {
			overlays.dashed_ellipse(
				center,
				radius_x,
				radius_y,
				rotation,
				start_angle,
				end_angle,
				counterclockwise,
				color_fill.as_deref(),
				color_stroke.as_deref(),
				dash_width,
				dash_gap_width,
				dash_offset,
			)
		});
	}

	pub fn draw_arc(&mut self, center: DVec2, radius: f64, start_from: f64, end_at: f64) {
		self.record(move |overlays| overlays.draw_arc(center, radius, start_from, end_at));
	}

	pub fn draw_arc_gizmo_angle(&mut self, pivot: DVec2, bold_radius: f64, arc_radius: f64, offset_angle: f64, angle: f64) {
		self.record(move |overlays| overlays.draw_arc_gizmo_angle(pivot, bold_radius, arc_radius, offset_angle, angle));
	}

	pub fn draw_angle(&mut self, pivot: DVec2, radius: f64, arc_radius: f64, offset_angle: f64, angle: f64) {
		self.record(move |overlays| overlays.draw_angle(pivot, radius, arc_radius, offset_angle, angle));
	}

	pub fn draw_scale(&mut self, start: DVec2, scale: f64, radius: f64, text: &str) {
		let text = text.to_owned();
		self.record(move |overlays| overlays.draw_scale(start, scale, radius, &text));
	}

	pub fn compass_rose(&mut self, compass_center: DVec2, angle: f64, show_compass_with_hover_ring: Option<bool>) {
		self.record(move |overlays| overlays.compass_rose(compass_center, angle, show_compass_with_hover_ring));
	}

	pub fn pivot(&mut self, position: DVec2, angle: f64) {
		self.record(move |overlays| overlays.pivot(position, angle));
	}

	pub fn dowel_pin(&mut self, position: DVec2, angle: f64, color: Option<&str>) {
		let color = owned(color);
		self.record(move |overlays| overlays.dowel_pin(position, angle, color.as_deref()));
	}

	#[allow(clippy::too_many_arguments)]
	pub fn arc_sweep_angle(&mut self, offset_angle: f64, angle: f64, end_point_position: DVec2, bold_radius: f64, pivot: DVec2, text: &str, transform: DAffine2) {
		let text = text.to_owned();
		self.record(move |overlays| overlays.arc_sweep_angle(offset_angle, angle, end_point_position, bold_radius, pivot, &text, transform));
	}

	/// Used by the Pen and Path tools to outline the path of the shape.
	pub fn outline_vector(&mut self, vector: &VectorGeometry, transform: DAffine2) {
		let vector = vector.clone();
		self.record(move |overlays| overlays.outline_vector(&vector, transform));
	}

	/// Used by the Pen tool in order to show how the bezier curve would look like.
	pub fn outline_bezier(&mut self, bezier: PathSeg, transform: DAffine2) {
		self.record(move |overlays| overlays.outline_bezier(bezier, transform));
	}

	/// Used by the path tool segment mode in order to show the selected segments.
	pub fn outline_select_bezier(&mut self, bezier: PathSeg, transform: DAffine2) {
		self.record(move |overlays| overlays.outline_select_bezier(bezier, transform));
	}

	pub fn outline_overlay_bezier(&mut self, bezier: PathSeg, transform: DAffine2) {
		self.record(move |overlays| overlays.outline_overlay_bezier(bezier, transform));
	}

	/// Outlines paths, and marks free points as anchors.
	pub fn outline(&mut self, target_types: impl Iterator<Item = impl Borrow<ClickTargetType>>, transform: DAffine2, color: Option<&str>) {
		let (target_types, color) = (target_types.map(|target_type| target_type.borrow().clone()).collect::<Vec<_>>(), owned(color));
		self.record(move |overlays| overlays.outline(target_types.iter(), transform, color.as_deref()));
	}

	/// Strokes the path with a 1px line, leaving any open subpaths open.
	pub fn stroke_path(&mut self, bezpath: &BezPath, transform: DAffine2, color: &str) {
		let (bezpath, color) = (bezpath.clone(), color.to_owned());
		self.record(move |overlays| overlays.stroke_path(&bezpath, transform, &color));
	}

	/// Fills the area inside the path. Assumes `color` is in gamma space.
	/// Used by the Pen tool to show the path being closed.
	pub fn fill_path(&mut self, bezpath: &BezPath, transform: DAffine2, color: &str) {
		let (bezpath, color) = (bezpath.clone(), color.to_owned());
		self.record(move |overlays| overlays.fill_path(&bezpath, transform, &color));
	}

	/// Fills the area inside the path like the artwork would, without moving its points onto whole pixels.
	/// Used by the Text tool to draw the letters being edited.
	pub fn fill_path_unsnapped(&mut self, bezpath: &BezPath, transform: DAffine2, color: &str) {
		let (bezpath, color) = (bezpath.clone(), color.to_owned());
		self.record(move |overlays| overlays.fill_path_unsnapped(&bezpath, transform, &color));
	}

	/// Fills the area inside the path with a pattern. Assumes `color` is an sRGB hex string.
	/// Used by the fill tool to show the area to be filled.
	pub fn fill_path_pattern(&mut self, bezpath: &BezPath, transform: DAffine2, color: &str) {
		let (bezpath, color) = (bezpath.clone(), color.to_owned());
		self.record(move |overlays| overlays.fill_path_pattern(&bezpath, transform, &color));
	}

	pub fn text(&self, text: &str, font_color: &str, background_color: Option<&str>, transform: DAffine2, padding: f64, pivot: [Pivot; 2]) {
		let (text, font_color, background_color) = (text.to_owned(), font_color.to_owned(), owned(background_color));
		self.record(move |overlays| overlays.text(&text, &font_color, background_color.as_deref(), transform, padding, pivot));
	}

	pub fn translation_box(&mut self, translation: DVec2, quad: Quad, typed_string: Option<String>) {
		self.record(move |overlays| overlays.translation_box(translation, quad, typed_string.clone()));
	}
}

#[derive(Clone, Copy)]
pub enum Pivot {
	Start,
	Middle,
	End,
}

pub enum DrawHandles {
	All,
	SelectedAnchors(HashMap<LayerNodeIdentifier, Vec<SegmentId>>),
	FrontierHandles(HashMap<LayerNodeIdentifier, HashMap<SegmentId, Vec<PointId>>>),
	None,
}

/// The overlays of one frame, as scenes the size of the viewport in physical pixels.
pub struct OverlayScenes {
	/// The overlays drawn over the artwork.
	pub scene: VelloSceneBuilder<'static>,
	/// The marks drawn beneath those in the colors contrasting with the artwork, if any, given by their coverage.
	pub contrasting_scene: Option<VelloSceneBuilder<'static>>,
}

struct OverlayContextInternal {
	scene: VelloSceneBuilder<'static>,
	contrasting_scene: Option<VelloSceneBuilder<'static>>,
	viewport: ViewportMessageHandler,
}

/// An empty scene covering the viewport's physical pixels, matching the resolution the viewport renders at.
fn overlay_scene(viewport: &ViewportMessageHandler) -> VelloSceneBuilder<'static> {
	// The smallest texture size limit WebGL2 guarantees, which only matters for the overlays' tiny pattern images
	const MAX_TEXTURE_SIZE: u32 = 2048;

	let size = viewport.size().to_physical().into_dvec2().round().max(DVec2::ONE).min(DVec2::splat(u16::MAX as f64));
	VelloSceneBuilder::new(size.x as u16, size.y as u16, Affine::IDENTITY, MAX_TEXTURE_SIZE)
}

/// How closely the segments that [`pieces_in_view`] walks follow an overlay's curves, in logical pixels.
const OVERLAY_SHAPE_TOLERANCE: f64 = 0.1;

/// Whether `outer` contains all of `inner`.
fn rect_contains(outer: kurbo::Rect, inner: kurbo::Rect) -> bool {
	inner.x0 >= outer.x0 && inner.y0 >= outer.y0 && inner.x1 <= outer.x1 && inner.y1 <= outer.y1
}

/// The parts of `path` that may show within `visible`, each with how far along its subpath it starts.
/// A segment crossing the edge of `visible` is split in half until each half lies inside or outside it, so one far larger than the viewport costs only the log of its size.
fn pieces_in_view(path: &BezPath, visible: kurbo::Rect) -> Vec<(f64, BezPath)> {
	// Halves this small are kept whole, as are those split this many times
	const SMALLEST_SPLIT: f64 = 1.;
	const MAX_SPLITS: u32 = 64;
	const ARC_LENGTH_ACCURACY: f64 = 1e-3;

	let overlaps = |bounds: kurbo::Rect| bounds.x0 <= visible.x1 && bounds.x1 >= visible.x0 && bounds.y0 <= visible.y1 && bounds.y1 >= visible.y0;

	let mut pieces: Vec<(f64, BezPath)> = Vec::new();
	let (mut previous, mut subpath_start) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
	let mut distance = 0.;
	// Whether the last piece ends where the next kept segment starts, so that segment extends it
	let mut continuing = false;

	for element in path.elements() {
		let segment = match *element {
			kurbo::PathEl::MoveTo(point) => {
				(previous, subpath_start, distance, continuing) = (point, point, 0., false);
				continue;
			}
			kurbo::PathEl::LineTo(point) => PathSeg::Line(kurbo::Line::new(previous, point)),
			kurbo::PathEl::QuadTo(control, point) => PathSeg::Quad(kurbo::QuadBez::new(previous, control, point)),
			kurbo::PathEl::CurveTo(control_start, control_end, point) => PathSeg::Cubic(kurbo::CubicBez::new(previous, control_start, control_end, point)),
			kurbo::PathEl::ClosePath => PathSeg::Line(kurbo::Line::new(previous, subpath_start)),
		};
		previous = segment.end();

		// Halves wait on a stack, the second beneath the first, so they're visited in order along the path
		let mut pending = vec![(segment, 0)];
		while let Some((segment, splits)) = pending.pop() {
			let bounds = kurbo::Shape::bounding_box(&segment);
			let kept = overlaps(bounds);
			if kept && !rect_contains(visible, bounds) && bounds.width().max(bounds.height()) > SMALLEST_SPLIT && splits < MAX_SPLITS {
				let (first, second) = segment.subdivide();
				pending.push((second, splits + 1));
				pending.push((first, splits + 1));
				continue;
			}

			if kept {
				if !continuing {
					let mut piece = BezPath::new();
					piece.move_to(segment.start());
					pieces.push((distance, piece));
				}
				if let Some((_, piece)) = pieces.last_mut() {
					piece.push(segment.as_path_el());
				}
			}
			continuing = kept;
			distance += kurbo::ParamCurveArclen::arclen(&segment, ARC_LENGTH_ACCURACY);
		}
	}

	pieces
}

impl OverlayContextInternal {
	fn new(viewport: ViewportMessageHandler) -> Self {
		Self {
			scene: overlay_scene(&viewport),
			contrasting_scene: None,
			viewport,
		}
	}

	fn parse_color(color: &str) -> peniko::Color {
		let [r, g, b, a] = hex_to_rgba_u8(color);
		peniko::Color::from_rgba8(r, g, b, a)
	}

	fn quad(&mut self, quad: Quad, stroke_color: Option<&str>, color_fill: Option<&str>) {
		self.dashed_polygon(&quad.0, stroke_color, color_fill, None, None, None);
	}

	fn draw_triangle(&mut self, base: DVec2, direction: DVec2, size: f64, color_fill: Option<&str>, color_stroke: Option<&str>) {
		let color_stroke = color_stroke.unwrap_or(COLOR_OVERLAY_BLUE);
		let normal = direction.perp();
		let top = base + direction * size;
		let edge1 = base + normal * size / 2.;
		let edge2 = base - normal * size / 2.;

		let transform = self.get_transform();

		let mut path = BezPath::new();
		path.move_to(kurbo::Point::new(top.x, top.y));
		path.line_to(kurbo::Point::new(edge1.x, edge1.y));
		path.line_to(kurbo::Point::new(edge2.x, edge2.y));
		path.close_path();

		if let Some(color_fill) = color_fill {
			self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(color_fill), None, &path);
		}

		self.scene.stroke(&kurbo::Stroke::new(1.), transform, Self::parse_color(color_stroke), None, &path);
	}

	fn dashed_quad(&mut self, quad: Quad, stroke_color: Option<&str>, color_fill: Option<&str>, dash_width: Option<f64>, dash_gap_width: Option<f64>, dash_offset: Option<f64>) {
		self.dashed_polygon(&quad.0, stroke_color, color_fill, dash_width, dash_gap_width, dash_offset);
	}

	fn polygon(&mut self, polygon: &[DVec2], stroke_color: Option<&str>, color_fill: Option<&str>) {
		self.dashed_polygon(polygon, stroke_color, color_fill, None, None, None);
	}

	fn dashed_polygon(&mut self, polygon: &[DVec2], stroke_color: Option<&str>, color_fill: Option<&str>, dash_width: Option<f64>, dash_gap_width: Option<f64>, dash_offset: Option<f64>) {
		if polygon.len() < 2 {
			return;
		}

		let transform = self.get_transform();
		let physical_thickness = self.physical_stroke_thickness(1.);

		let mut path = BezPath::new();
		if let Some(first) = polygon.last() {
			let p = self.snap_for_physical_stroke(*first, physical_thickness);
			path.move_to(kurbo::Point::new(p.x, p.y));
		}

		for point in polygon {
			let p = self.snap_for_physical_stroke(*point, physical_thickness);
			path.line_to(kurbo::Point::new(p.x, p.y));
		}
		path.close_path();

		if let Some(color_fill) = color_fill {
			self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(color_fill), None, &path);
		}

		let stroke_color = stroke_color.unwrap_or(COLOR_OVERLAY_BLUE);
		let mut stroke = kurbo::Stroke::new(physical_thickness / self.physical_pixel_scale());

		if let Some(dash_width) = dash_width {
			let dash_gap = dash_gap_width.unwrap_or(1.);
			stroke = stroke.with_dashes(dash_offset.unwrap_or(0.), [dash_width, dash_gap]);
		}

		self.stroke_in_view(&stroke, Self::parse_color(stroke_color), &path);
	}

	fn dashed_polygon_side(&mut self, polygon: &[DVec2], side: usize, color: &str, thickness: f64, dash_width: f64, dash_gap_width: f64) {
		// The points of the outline are placed by its own thickness, so its dashes are only met by going by that here too
		let outline_thickness = self.physical_stroke_thickness(1.);
		let points: Vec<_> = polygon.iter().map(|&point| self.snap_for_physical_stroke(point, outline_thickness)).collect();
		let (Some(&last), Some(&start)) = (points.last(), points.get(side)) else { return };
		let end = points[(side + 1) % points.len()];

		// The outline begins at the last point
		let distance = std::iter::once(&last).chain(&points[..=side]).zip(&points[..=side]).map(|(from, to)| from.distance(*to)).sum::<f64>();

		// Being thicker by an even number of physical pixels keeps it crisp while centered on the outline
		let extra_thickness = ((self.physical_stroke_thickness(thickness) - outline_thickness) / 2.).ceil().max(0.) * 2.;

		// The outline's dashes have round ends that reach past them by half its thickness, and so does the outline at its corners
		let reach = outline_thickness / self.physical_pixel_scale() / 2.;
		let overhang = (end - start).normalize_or_zero() * reach;
		let dashes = [dash_width + 2. * reach, (dash_gap_width - 2. * reach).max(0.)];
		let [start, end] = [start - overhang, end + overhang].map(|point| kurbo::Point::new(point.x, point.y));

		let stroke = kurbo::Stroke::new((outline_thickness + extra_thickness) / self.physical_pixel_scale()).with_caps(kurbo::Cap::Butt);
		self.stroke_in_view(
			&stroke.with_dashes(distance.rem_euclid(dash_width + dash_gap_width), dashes),
			Self::parse_color(color),
			&kurbo::Line::new(start, end),
		);
	}

	fn line(&mut self, start: DVec2, end: DVec2, color: Option<&str>, thickness: Option<f64>) {
		self.dashed_line(start, end, color, thickness, None, None, None)
	}

	#[allow(clippy::too_many_arguments)]
	fn dashed_line(&mut self, start: DVec2, end: DVec2, color: Option<&str>, thickness: Option<f64>, dash_width: Option<f64>, dash_gap_width: Option<f64>, dash_offset: Option<f64>) {
		let physical_thickness = self.physical_stroke_thickness(thickness.unwrap_or(1.));
		let start = self.snap_for_physical_stroke(start, physical_thickness);
		let end = self.snap_for_physical_stroke(end, physical_thickness);

		let mut path = BezPath::new();
		path.move_to(kurbo::Point::new(start.x, start.y));
		path.line_to(kurbo::Point::new(end.x, end.y));

		let mut stroke = kurbo::Stroke::new(physical_thickness / self.physical_pixel_scale());

		if let Some(dash_width) = dash_width {
			let dash_gap = dash_gap_width.unwrap_or(1.);
			stroke = stroke.with_dashes(dash_offset.unwrap_or(0.), [dash_width, dash_gap]);
		}

		self.stroke_in_view(&stroke, Self::parse_color(color.unwrap_or(COLOR_OVERLAY_BLUE)), &path);
	}

	fn manipulator_handle(&mut self, position: DVec2, selected: bool, color: Option<&str>) {
		let transform = self.get_transform();
		let position = self.snap_to_physical_pixel_center(position);

		let circle = kurbo::Circle::new((position.x, position.y), MANIPULATOR_GROUP_MARKER_SIZE / 2.);

		let fill = if selected { COLOR_OVERLAY_BLUE } else { COLOR_OVERLAY_WHITE };
		self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(fill), None, &circle);

		self.scene
			.stroke(&kurbo::Stroke::new(1.), transform, Self::parse_color(color.unwrap_or(COLOR_OVERLAY_BLUE)), None, &circle);
	}

	fn hover_manipulator_handle(&mut self, position: DVec2, selected: bool) {
		let transform = self.get_transform();
		let position = self.snap_to_physical_pixel_center(position);

		let circle = kurbo::Circle::new((position.x, position.y), (MANIPULATOR_GROUP_MARKER_SIZE + 2.) / 2.);

		let fill = COLOR_OVERLAY_BLUE_50;
		self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(fill), None, &circle);
		self.scene.stroke(&kurbo::Stroke::new(1.), transform, Self::parse_color(COLOR_OVERLAY_BLUE_50), None, &circle);

		let inner_circle = kurbo::Circle::new((position.x, position.y), MANIPULATOR_GROUP_MARKER_SIZE / 2.);

		let color_fill = if selected { COLOR_OVERLAY_BLUE } else { COLOR_OVERLAY_WHITE };
		self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(color_fill), None, &inner_circle);
		self.scene.stroke(&kurbo::Stroke::new(1.), transform, Self::parse_color(COLOR_OVERLAY_BLUE), None, &inner_circle);
	}

	fn manipulator_anchor(&mut self, position: DVec2, selected: bool, color: Option<&str>) {
		let color_stroke = color.unwrap_or(COLOR_OVERLAY_BLUE);
		let color_fill = if selected { color_stroke } else { COLOR_OVERLAY_WHITE };
		self.square(position, None, Some(color_fill), Some(color_stroke));
	}

	fn hover_manipulator_anchor(&mut self, position: DVec2, selected: bool) {
		self.square(position, Some(MANIPULATOR_GROUP_MARKER_SIZE + 2.), Some(COLOR_OVERLAY_BLUE_50), Some(COLOR_OVERLAY_BLUE_50));
		let color_fill = if selected { COLOR_OVERLAY_BLUE } else { COLOR_OVERLAY_WHITE };
		self.square(position, None, Some(color_fill), Some(COLOR_OVERLAY_BLUE));
	}

	fn gradient_color_stop(&mut self, position: DVec2, emphasis: GizmoEmphasis, color: &str, small: bool) {
		let transform = self.get_transform();
		let position = position.round() - DVec2::splat(0.5);

		let radius_offset = match emphasis {
			GizmoEmphasis::Regular => 0.,
			GizmoEmphasis::Hovered => 0.5,
			GizmoEmphasis::Active => 1.,
		};
		let stroke_width = radius_offset * 2. + 1.;
		let radius = (MANIPULATOR_GROUP_MARKER_SIZE / 1.5 + 1. + radius_offset) * if small { 0.5 } else { 1. };

		let mut draw_circle = |radius: f64, width: Option<f64>, color: &str| {
			let circle = kurbo::Circle::new((position.x, position.y), radius);
			if let Some(width) = width {
				self.scene.stroke(&kurbo::Stroke::new(width), transform, Self::parse_color(color), None, &circle);
			} else {
				self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(color), None, &circle);
			}
		};
		// Fill
		draw_circle(radius, None, color);
		// Stroke (inner)
		draw_circle(radius + stroke_width / 2., Some(1.), COLOR_OVERLAY_BLACK);
		// Stroke (outer)
		draw_circle(radius, Some(stroke_width), COLOR_OVERLAY_WHITE);
	}

	fn gradient_midpoint(&mut self, position: DVec2, emphasis: GizmoEmphasis, angle: f64) {
		let transform = self.get_transform();
		let position = position.round() - DVec2::splat(0.5);

		// Rotate diamond points by the gradient line angle
		let (sin, cos) = angle.sin_cos();
		let rotate = |dx: f64, dy: f64| DVec2::new(dx * cos - dy * sin, dx * sin + dy * cos);

		let top = rotate(0., -GRADIENT_MIDPOINT_DIAMOND_RADIUS);
		let right = rotate(GRADIENT_MIDPOINT_DIAMOND_RADIUS, 0.);
		let bottom = rotate(0., GRADIENT_MIDPOINT_DIAMOND_RADIUS);
		let left = rotate(-GRADIENT_MIDPOINT_DIAMOND_RADIUS, 0.);

		let mut path = BezPath::new();
		path.move_to(kurbo::Point::new(position.x + top.x, position.y + top.y));
		path.line_to(kurbo::Point::new(position.x + right.x, position.y + right.y));
		path.line_to(kurbo::Point::new(position.x + bottom.x, position.y + bottom.y));
		path.line_to(kurbo::Point::new(position.x + left.x, position.y + left.y));
		path.close_path();

		let (fill, stroke_width) = match emphasis {
			GizmoEmphasis::Regular => (COLOR_OVERLAY_WHITE, 1.),
			GizmoEmphasis::Hovered => (COLOR_OVERLAY_WHITE, 2.),
			GizmoEmphasis::Active => (COLOR_OVERLAY_BLUE, 1.),
		};
		self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(fill), None, &path);
		self.scene.stroke(&kurbo::Stroke::new(stroke_width), transform, Self::parse_color(COLOR_OVERLAY_BLUE), None, &path);
	}

	fn resize_handle(&mut self, position: DVec2, rotation: f64) {
		let quad = DAffine2::from_angle_translation(rotation, position) * Quad::from_box([DVec2::splat(-RESIZE_HANDLE_SIZE / 2.), DVec2::splat(RESIZE_HANDLE_SIZE / 2.)]);
		self.quad(quad, None, Some(COLOR_OVERLAY_WHITE));
	}

	fn skew_handles(&mut self, edge_start: DVec2, edge_end: DVec2) {
		let edge_dir = (edge_end - edge_start).normalize();
		let mid = edge_end.midpoint(edge_start);

		for edge in [edge_dir, -edge_dir] {
			self.draw_triangle(mid + edge * (3. + SKEW_TRIANGLE_OFFSET), edge, SKEW_TRIANGLE_SIZE, Some(COLOR_OVERLAY_WHITE), None);
		}
	}

	fn get_transform(&self) -> kurbo::Affine {
		kurbo::Affine::scale(self.viewport.scale())
	}

	/// Strokes `shape`, given in logical pixels, dashing only the parts near the viewport when the stroke is dashed, since a shape reaching far past it
	/// (as deep zoom makes them) would have more dashes than memory holds. Each part keeps the dash phase it has along the whole shape.
	fn stroke_in_view(&mut self, stroke: &kurbo::Stroke, color: peniko::Color, shape: &impl kurbo::Shape) {
		let transform = self.get_transform();

		let margin = stroke.width + 1.;
		let size = self.viewport.size().into_dvec2();
		let visible = kurbo::Rect::new(-margin, -margin, size.x + margin, size.y + margin);

		if stroke.dash_pattern.is_empty() || rect_contains(visible, shape.bounding_box()) {
			self.scene.stroke(stroke, transform, color, None, shape);
			return;
		}

		for (distance, piece) in pieces_in_view(&shape.to_path(OVERLAY_SHAPE_TOLERANCE), visible) {
			let piece_stroke = stroke.clone().with_dashes(stroke.dash_offset + distance, stroke.dash_pattern.iter().copied());
			self.scene.stroke(&piece_stroke, transform, color, None, &piece);
		}
	}

	fn square(&mut self, position: DVec2, size: Option<f64>, color_fill: Option<&str>, color_stroke: Option<&str>) {
		let color_stroke = color_stroke.unwrap_or(COLOR_OVERLAY_BLUE);

		let transform = self.get_transform();
		let rect = self.square_around(position, size.unwrap_or(MANIPULATOR_GROUP_MARKER_SIZE));

		if let Some(color_fill) = color_fill {
			self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(color_fill), None, &rect);
		}

		self.scene.stroke(&kurbo::Stroke::new(1.), transform, Self::parse_color(color_stroke), None, &rect);
	}

	/// The square centered on the position, placed so its one-pixel outline is crisp.
	fn square_around(&self, position: DVec2, size: f64) -> kurbo::Rect {
		let position = self.snap_to_physical_pixel_center(position);
		let corner = position - DVec2::splat(size) / 2.;
		kurbo::Rect::new(corner.x, corner.y, corner.x + size, corner.y + size)
	}

	/// The [`Self::square_around`] each anchor in the viewport, turned about its center, as one path.
	fn squares_around(&self, anchors: &[TurnedAnchor], size: f64) -> BezPath {
		let viewport = self.viewport.size().into_dvec2();
		let shows = |anchor: &&TurnedAnchor| anchor.position.cmpge(DVec2::splat(-size)).all() && anchor.position.cmple(viewport + size).all();

		let mut squares = BezPath::new();
		for anchor in anchors.iter().filter(shows) {
			let square = self.square_around(anchor.position, size);
			let turn = anchor.turn_about(square.center());
			squares.extend(kurbo::Shape::path_elements(&square, 0.).map(|element| turn * element));
		}
		squares
	}

	/// Ends the layer begun for what's drawn around the anchors, erasing it inside each one's square.
	fn end_layer_around_anchors(&mut self, anchors: &[TurnedAnchor], size: f64) {
		let squares = self.squares_around(anchors, size);

		let transform = self.get_transform();
		self.scene.push_viewport_layer(peniko::BlendMode::new(peniko::Mix::Normal, peniko::Compose::DestOut), 1.);
		self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(COLOR_OVERLAY_BLACK), None, &squares);
		self.scene.pop_layer();
		self.scene.pop_layer();
	}

	/// Has drawing go to the scene of contrasting marks rather than the overlays' own, or back again.
	fn swap_contrasting_scene(&mut self) {
		let contrasting_scene = self.contrasting_scene.get_or_insert_with(|| overlay_scene(&self.viewport));
		std::mem::swap(&mut self.scene, contrasting_scene);
	}

	fn dots(&mut self, positions: &[DVec2], size: f64, color: &str) {
		let mut path = BezPath::new();
		for &position in positions {
			let (corner, size) = self.physical_pixel_square(position, size);
			let rect = kurbo::Rect::new(corner.x, corner.y, corner.x + size, corner.y + size);
			path.extend(kurbo::Shape::path_elements(&rect, 0.));
		}

		let transform = self.get_transform();
		self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(color), None, &path);
	}

	fn circle(&mut self, position: DVec2, radius: f64, color_fill: Option<&str>, color_stroke: Option<&str>) {
		let color_stroke = color_stroke.unwrap_or(COLOR_OVERLAY_BLUE);
		let position = self.snap_to_physical_pixel(position);

		let transform = self.get_transform();
		let circle = kurbo::Circle::new((position.x, position.y), radius);

		if let Some(color_fill) = color_fill {
			self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(color_fill), None, &circle);
		}

		self.scene.stroke(&kurbo::Stroke::new(1.), transform, Self::parse_color(color_stroke), None, &circle);
	}

	#[allow(clippy::too_many_arguments)]
	fn dashed_ellipse(
		&mut self,
		center: DVec2,
		radius_x: f64,
		radius_y: f64,
		rotation: Option<f64>,
		start_angle: Option<f64>,
		end_angle: Option<f64>,
		counterclockwise: Option<bool>,
		color_fill: Option<&str>,
		color_stroke: Option<&str>,
		dash_width: Option<f64>,
		dash_gap_width: Option<f64>,
		dash_offset: Option<f64>,
	) {
		let transform = self.get_transform();
		let center = self.snap_to_physical_pixel(center);

		let start_angle = start_angle.unwrap_or_default();
		let end_angle = end_angle.unwrap_or(TAU);
		let sweep_angle = match counterclockwise.unwrap_or_default() {
			false if end_angle - start_angle >= TAU => TAU,
			false => (end_angle - start_angle).rem_euclid(TAU),
			true if start_angle - end_angle >= TAU => -TAU,
			true => -(start_angle - end_angle).rem_euclid(TAU),
		};
		let arc = kurbo::Arc::new((center.x, center.y), (radius_x, radius_y), start_angle, sweep_angle, rotation.unwrap_or_default());

		if let Some(color_fill) = color_fill {
			self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(color_fill), None, &arc);
		}

		let mut stroke = kurbo::Stroke::new(1.);
		if let Some(dash_width) = dash_width {
			stroke = stroke.with_dashes(dash_offset.unwrap_or(0.), [dash_width, dash_gap_width.unwrap_or(1.)]);
		}
		self.stroke_in_view(&stroke, Self::parse_color(color_stroke.unwrap_or(COLOR_OVERLAY_BLUE)), &arc);
	}

	fn draw_arc(&mut self, center: DVec2, radius: f64, start_from: f64, end_at: f64) {
		let segments = ((end_at - start_from).abs() / (std::f64::consts::PI / 4.)).ceil() as usize;
		let step = (end_at - start_from) / segments as f64;
		let half_step = step / 2.;
		let factor = 4. / 3. * half_step.sin() / (1. + half_step.cos());

		let mut path = BezPath::new();

		for i in 0..segments {
			let start_angle = start_from + step * i as f64;
			let end_angle = start_angle + step;
			let start_vec = DVec2::from_angle(start_angle);
			let end_vec = DVec2::from_angle(end_angle);

			let start = center + radius * start_vec;
			let end = center + radius * end_vec;

			let handle_start = start + start_vec.perp() * radius * factor;
			let handle_end = end - end_vec.perp() * radius * factor;

			if i == 0 {
				path.move_to(kurbo::Point::new(start.x, start.y));
			}

			path.curve_to(
				kurbo::Point::new(handle_start.x, handle_start.y),
				kurbo::Point::new(handle_end.x, handle_end.y),
				kurbo::Point::new(end.x, end.y),
			);
		}

		self.scene.stroke(&kurbo::Stroke::new(1.), self.get_transform(), Self::parse_color(COLOR_OVERLAY_BLUE), None, &path);
	}

	fn draw_arc_gizmo_angle(&mut self, pivot: DVec2, bold_radius: f64, arc_radius: f64, offset_angle: f64, angle: f64) {
		let end_point1 = pivot + bold_radius * DVec2::from_angle(angle + offset_angle);
		self.line(pivot, end_point1, None, None);
		self.draw_arc(pivot, arc_radius, offset_angle, (angle) % TAU + offset_angle);
	}

	fn draw_angle(&mut self, pivot: DVec2, radius: f64, arc_radius: f64, offset_angle: f64, angle: f64) {
		let end_point1 = pivot + radius * DVec2::from_angle(angle + offset_angle);
		let end_point2 = pivot + radius * DVec2::from_angle(offset_angle);
		self.line(pivot, end_point1, None, None);
		self.dashed_line(pivot, end_point2, None, None, Some(2.), Some(2.), Some(0.5));
		self.draw_arc(pivot, arc_radius, offset_angle, (angle) % TAU + offset_angle);
	}

	pub fn draw_scale(&mut self, start: DVec2, scale: f64, radius: f64, text: &str) {
		let sign = scale.signum();
		let fill_color = Some(COLOR_OVERLAY_WHITE_05);
		self.line(start + DVec2::X * radius * sign, start + DVec2::X * radius * scale.abs(), None, None);
		self.circle(start, radius, fill_color, None);
		self.circle(start, radius * scale.abs(), fill_color, None);
		self.text(
			text,
			COLOR_OVERLAY_BLUE,
			None,
			DAffine2::from_translation(start + sign * DVec2::X * radius * (1. + scale.abs()) / 2.),
			2.,
			[Pivot::Middle, Pivot::End],
		)
	}

	fn compass_rose(&mut self, compass_center: DVec2, angle: f64, show_compass_with_hover_ring: Option<bool>) {
		let hover_ring_outer_radius: f64 = COMPASS_ROSE_HOVER_RING_DIAMETER / 2.;
		let main_ring_outer_radius: f64 = COMPASS_ROSE_MAIN_RING_DIAMETER / 2.;
		let main_ring_inner_radius: f64 = COMPASS_ROSE_RING_INNER_DIAMETER / 2.;
		let arrow_radius: f64 = COMPASS_ROSE_ARROW_SIZE / 2.;
		let hover_ring_stroke_width: f64 = hover_ring_outer_radius - main_ring_inner_radius;
		let hover_ring_centerline_radius: f64 = (hover_ring_outer_radius + main_ring_inner_radius) / 2.;
		let main_ring_stroke_width: f64 = main_ring_outer_radius - main_ring_inner_radius;
		let main_ring_centerline_radius: f64 = (main_ring_outer_radius + main_ring_inner_radius) / 2.;

		let Some(show_hover_ring) = show_compass_with_hover_ring else { return };

		let transform = self.get_transform();
		let center = self.snap_to_physical_pixel_center(compass_center);

		// Hover ring
		if show_hover_ring {
			let circle = kurbo::Circle::new((center.x, center.y), hover_ring_centerline_radius);
			self.scene
				.stroke(&kurbo::Stroke::new(hover_ring_stroke_width), transform, Self::parse_color(COLOR_OVERLAY_BLUE_50), None, &circle);
		}

		// Arrows
		for i in 0..4 {
			let direction = DVec2::from_angle(i as f64 * FRAC_PI_2 + angle);
			let color = if i % 2 == 0 { COLOR_OVERLAY_RED } else { COLOR_OVERLAY_GREEN };

			let tip = center + direction * hover_ring_outer_radius;
			let base = center + direction * (main_ring_inner_radius + main_ring_outer_radius) / 2.;

			let r = (arrow_radius.powi(2) + main_ring_inner_radius.powi(2)).sqrt();
			let (cos, sin) = (main_ring_inner_radius / r, arrow_radius / r);
			let side1 = center + r * DVec2::new(cos * direction.x - sin * direction.y, sin * direction.x + direction.y * cos);
			let side2 = center + r * DVec2::new(cos * direction.x + sin * direction.y, -sin * direction.x + direction.y * cos);

			let mut path = BezPath::new();
			path.move_to(kurbo::Point::new(tip.x, tip.y));
			path.line_to(kurbo::Point::new(side1.x, side1.y));
			path.line_to(kurbo::Point::new(base.x, base.y));
			path.line_to(kurbo::Point::new(side2.x, side2.y));
			path.close_path();

			let color_parsed = Self::parse_color(color);
			self.scene.fill(peniko::Fill::NonZero, transform, color_parsed, None, &path);
			self.scene.stroke(&kurbo::Stroke::new(0.01), transform, color_parsed, None, &path);
		}

		// Main ring
		let circle = kurbo::Circle::new((center.x, center.y), main_ring_centerline_radius);
		self.scene
			.stroke(&kurbo::Stroke::new(main_ring_stroke_width), transform, Self::parse_color(COLOR_OVERLAY_BLUE), None, &circle);
	}

	fn pivot(&mut self, position: DVec2, angle: f64) {
		let uv = DVec2::from_angle(angle);
		let (x, y) = self.snap_to_physical_pixel_center(position).into();

		let transform = self.get_transform();

		// Circle
		let circle = kurbo::Circle::new((x, y), PIVOT_DIAMETER / 2.);
		self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(COLOR_OVERLAY_YELLOW), None, &circle);

		// Crosshair
		let crosshair_radius: f64 = (PIVOT_CROSSHAIR_LENGTH - PIVOT_CROSSHAIR_THICKNESS) / 2.;

		let mut stroke = kurbo::Stroke::new(PIVOT_CROSSHAIR_THICKNESS);
		stroke = stroke.with_caps(kurbo::Cap::Round);

		// Horizontal line
		let mut path = BezPath::new();
		path.move_to(kurbo::Point::new(x + crosshair_radius * uv.x, y + crosshair_radius * uv.y));
		path.line_to(kurbo::Point::new(x - crosshair_radius * uv.x, y - crosshair_radius * uv.y));

		self.scene.stroke(&stroke, transform, Self::parse_color(COLOR_OVERLAY_YELLOW), None, &path);

		// Vertical line
		let mut path = BezPath::new();
		path.move_to(kurbo::Point::new(x - crosshair_radius * uv.y, y + crosshair_radius * uv.x));
		path.line_to(kurbo::Point::new(x + crosshair_radius * uv.y, y - crosshair_radius * uv.x));

		self.scene.stroke(&stroke, transform, Self::parse_color(COLOR_OVERLAY_YELLOW), None, &path);
	}

	fn dowel_pin(&mut self, position: DVec2, angle: f64, color: Option<&str>) {
		let (x, y) = self.snap_to_physical_pixel_center(position).into();
		let color = color.unwrap_or(COLOR_OVERLAY_YELLOW_DULL);

		let transform = self.get_transform();

		let circle = kurbo::Circle::new((x, y), DOWEL_PIN_RADIUS);
		self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(COLOR_OVERLAY_WHITE), None, &circle);
		self.scene.stroke(&kurbo::Stroke::new(1.), transform, Self::parse_color(color), None, &circle);

		let mut path = BezPath::new();

		let start1 = FRAC_PI_2 + angle;
		let start1_x = x + DOWEL_PIN_RADIUS * start1.cos();
		let start1_y = y + DOWEL_PIN_RADIUS * start1.sin();
		path.move_to(kurbo::Point::new(x, y));
		path.line_to(kurbo::Point::new(start1_x, start1_y));

		let arc1 = kurbo::Arc::new((x, y), (DOWEL_PIN_RADIUS, DOWEL_PIN_RADIUS), start1, FRAC_PI_2, 0.);
		arc1.to_cubic_beziers(0.1, |p1, p2, p| {
			path.curve_to(p1, p2, p);
		});
		path.close_path();

		let start2 = PI + FRAC_PI_2 + angle;
		let start2_x = x + DOWEL_PIN_RADIUS * start2.cos();
		let start2_y = y + DOWEL_PIN_RADIUS * start2.sin();
		path.move_to(kurbo::Point::new(x, y));
		path.line_to(kurbo::Point::new(start2_x, start2_y));

		let arc2 = kurbo::Arc::new((x, y), (DOWEL_PIN_RADIUS, DOWEL_PIN_RADIUS), start2, FRAC_PI_2, 0.);
		arc2.to_cubic_beziers(0.1, |p1, p2, p| {
			path.curve_to(p1, p2, p);
		});
		path.close_path();

		self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(color), None, &path);
	}

	#[allow(clippy::too_many_arguments)]
	fn arc_sweep_angle(&mut self, offset_angle: f64, angle: f64, end_point_position: DVec2, bold_radius: f64, pivot: DVec2, text: &str, transform: DAffine2) {
		self.manipulator_handle(end_point_position, true, None);
		self.draw_arc_gizmo_angle(pivot, bold_radius, ARC_SWEEP_GIZMO_RADIUS, offset_angle, angle.to_radians());
		self.text(text, COLOR_OVERLAY_BLUE, None, transform, 16., [Pivot::Middle, Pivot::Middle]);
	}

	/// Used by the Pen and Path tools to outline the path of the shape.
	fn outline_vector(&mut self, vector: &VectorGeometry, transform: DAffine2) {
		let vello_transform = self.get_transform();
		let mut path = BezPath::new();

		let mut last_point = None;
		for (_, bezier, start_id, end_id) in vector.segment_iter() {
			let move_to = last_point != Some(start_id);
			last_point = Some(end_id);

			self.bezier_to_path(bezier, transform, move_to, &mut path);
		}

		self.scene.stroke(&kurbo::Stroke::new(1.), vello_transform, Self::parse_color(COLOR_OVERLAY_BLUE), None, &path);
	}

	/// Used by the Pen tool in order to show how the bezier curve would look like.
	fn outline_bezier(&mut self, bezier: PathSeg, transform: DAffine2) {
		let vello_transform = self.get_transform();
		let mut path = BezPath::new();
		self.bezier_to_path(bezier, transform, true, &mut path);

		self.scene.stroke(&kurbo::Stroke::new(1.), vello_transform, Self::parse_color(COLOR_OVERLAY_BLUE), None, &path);
	}

	/// Used by the path tool segment mode in order to show the selected segments.
	fn outline_select_bezier(&mut self, bezier: PathSeg, transform: DAffine2) {
		let vello_transform = self.get_transform();
		let mut path = BezPath::new();
		self.bezier_to_path(bezier, transform, true, &mut path);

		self.scene.stroke(&kurbo::Stroke::new(4.), vello_transform, Self::parse_color(COLOR_OVERLAY_BLUE), None, &path);
	}

	fn outline_overlay_bezier(&mut self, bezier: PathSeg, transform: DAffine2) {
		let vello_transform = self.get_transform();
		let mut path = BezPath::new();
		self.bezier_to_path(bezier, transform, true, &mut path);

		self.scene.stroke(&kurbo::Stroke::new(4.), vello_transform, Self::parse_color(COLOR_OVERLAY_BLUE_50), None, &path);
	}

	fn bezier_to_path(&self, bezier: PathSeg, transform: DAffine2, move_to: bool, path: &mut BezPath) {
		let bezier = Affine::new(transform.to_cols_array()) * bezier;
		if move_to {
			path.move_to(bezier.start());
		}
		path.push(bezier.as_path_el());
	}

	fn push_path(&mut self, bezpath: &BezPath, transform: DAffine2) -> BezPath {
		let mut path = BezPath::new();

		let snap_start = |context: &Self, point: kurbo::Point| {
			let snapped = context.snap_to_physical_pixel(transform.transform_point2(point_to_dvec2(point)));
			kurbo::Point::new(snapped.x, snapped.y)
		};
		let snap_center = |context: &Self, point: kurbo::Point| {
			let snapped = context.snap_to_physical_pixel_center(transform.transform_point2(point_to_dvec2(point)));
			kurbo::Point::new(snapped.x, snapped.y)
		};

		for element in bezpath.elements() {
			match *element {
				kurbo::PathEl::MoveTo(point) => path.move_to(snap_start(self, point)),
				kurbo::PathEl::LineTo(point) => path.line_to(snap_center(self, point)),
				kurbo::PathEl::QuadTo(a, b) => path.quad_to(snap_center(self, a), snap_center(self, b)),
				kurbo::PathEl::CurveTo(a, b, c) => path.curve_to(snap_center(self, a), snap_center(self, b), snap_center(self, c)),
				kurbo::PathEl::ClosePath => path.close_path(),
			}
		}

		path
	}

	/// Outlines paths, and marks free points as anchors.
	fn outline(&mut self, target_types: impl Iterator<Item = impl Borrow<ClickTargetType>>, transform: DAffine2, color: Option<&str>) {
		let mut combined = BezPath::new();

		for target_type in target_types {
			match target_type.borrow() {
				ClickTargetType::FreePoint(point) => {
					self.manipulator_anchor(transform.transform_point2(point.position), false, color);
				}
				ClickTargetType::Path(bezpath) => combined.extend(bezpath.elements().iter().copied()),
			}
		}

		if !combined.is_empty() {
			let path = self.push_path(&combined, transform);
			let color = color.unwrap_or(COLOR_OVERLAY_BLUE);

			self.scene.stroke(&kurbo::Stroke::new(1.), self.get_transform(), Self::parse_color(color), None, &path);
		}
	}

	fn stroke_path(&mut self, bezpath: &BezPath, transform: DAffine2, color: &str) {
		let path = self.push_path(bezpath, transform);

		self.scene.stroke(&kurbo::Stroke::new(1.), self.get_transform(), Self::parse_color(color), None, &path);
	}

	/// Fills the area inside the path. Assumes `color` is in gamma space.
	/// Used by the Pen tool to show the path being closed.
	fn fill_path(&mut self, bezpath: &BezPath, transform: DAffine2, color: &str) {
		let path = self.push_path(bezpath, transform);

		self.scene.fill(peniko::Fill::NonZero, self.get_transform(), Self::parse_color(color), None, &path);
	}

	fn fill_path_unsnapped(&mut self, bezpath: &BezPath, transform: DAffine2, color: &str) {
		let transform = self.get_transform() * kurbo::Affine::new(transform.to_cols_array());
		self.scene.fill(peniko::Fill::NonZero, transform, Self::parse_color(color), None, bezpath);
	}

	/// Fills the area inside the path with a pattern. Assumes `color` is an sRGB hex string.
	/// Used by the fill tool to show the area to be filled.
	fn fill_path_pattern(&mut self, bezpath: &BezPath, transform: DAffine2, color: &str) {
		const PATTERN_WIDTH: u32 = 4;
		const PATTERN_HEIGHT: u32 = 4;

		// Create a 4x4 pixel pattern with colored pixels at (0,0) and (2,2)
		// This matches the Canvas2D checkerboard pattern
		let mut data = vec![0u8; (PATTERN_WIDTH * PATTERN_HEIGHT * 4) as usize];
		let rgba = hex_to_rgba_u8(color);

		// ┌▄▄┬──┬──┬──┐
		// ├▀▀┼──┼──┼──┤
		// ├──┼──┼▄▄┼──┤
		// ├──┼──┼▀▀┼──┤
		// └──┴──┴──┴──┘
		// Set pixels at (0,0) and (2,2) to the specified color
		let pixels = [(0, 0), (2, 2)];
		for &(x, y) in &pixels {
			let index = ((y * PATTERN_WIDTH + x) * 4) as usize;
			data[index..index + 4].copy_from_slice(&rgba);
		}

		let image = peniko::ImageBrush {
			image: peniko::ImageData {
				data: data.into(),
				format: peniko::ImageFormat::Rgba8,
				width: PATTERN_WIDTH,
				height: PATTERN_HEIGHT,
				alpha_type: peniko::ImageAlphaType::Alpha,
			},
			sampler: peniko::ImageSampler {
				x_extend: peniko::Extend::Repeat,
				y_extend: peniko::Extend::Repeat,
				quality: peniko::ImageQuality::default(),
				alpha: 1.,
			},
		};

		let path = self.push_path(bezpath, transform);
		let brush = peniko::Brush::Image(image);

		self.scene.fill(peniko::Fill::NonZero, self.get_transform(), &brush, None, &path);
	}

	fn text(&mut self, text: &str, font_color: &str, background_color: Option<&str>, transform: DAffine2, padding: f64, pivot: [Pivot; 2]) {
		// Use the proper text-to-path system for accurate text rendering
		const FONT_SIZE: f64 = 12.;

		// Create typesetting configuration
		let typesetting = TypesettingConfig {
			font_size: FONT_SIZE,
			line_height_ratio: 1.2,
			letter_spacing: 0.,
			letter_tilt: 0.,
			max_width: None,
			max_height: None,
			align: TextAlign::AlignLeft,
		};

		// Lay out the text once, taking its dimensions and vector paths from the same thread-local context pass
		let (text_size, text_list) = TextContext::with_thread_local(|text_context| {
			let text_size = text_context.bounding_box(text, &FALLBACK_FONT_RESOURCE, typesetting, false);
			let text_list = text_context.to_path(text, &FALLBACK_FONT_RESOURCE, typesetting, false).unwrap_or_default();
			(text_size, text_list)
		});
		let text_width = text_size.x;
		let text_height = text_size.y;
		// Create a rect from the size (assuming text starts at origin)
		let text_bounds = kurbo::Rect::new(0., 0., text_width, text_height);

		// Calculate position based on pivot
		let mut position = DVec2::ZERO;
		match pivot[0] {
			Pivot::Start => position.x = padding,
			Pivot::Middle => position.x = -text_width / 2.,
			Pivot::End => position.x = -padding - text_width,
		}
		match pivot[1] {
			Pivot::Start => position.y = padding,
			Pivot::Middle => position.y -= text_height * 0.5,
			Pivot::End => position.y = -padding - text_height,
		}

		let text_transform = transform * DAffine2::from_translation(position);
		let device_transform = self.get_transform();
		let combined_transform = kurbo::Affine::new(text_transform.to_cols_array());
		let vello_transform = device_transform * combined_transform;

		// Draw background if specified
		if let Some(bg_color) = background_color {
			let bg_rect = kurbo::Rect::new(
				text_bounds.min_x() - padding,
				text_bounds.min_y() - padding,
				text_bounds.max_x() + padding,
				text_bounds.max_y() + padding,
			);
			self.scene.fill(peniko::Fill::NonZero, vello_transform, Self::parse_color(bg_color), None, &bg_rect);
		}

		// Render the actual text paths
		self.render_text_paths(&text_list, font_color, vello_transform);
	}

	// Render text paths to the vello scene using existing infrastructure
	fn render_text_paths(&mut self, text_list: &List<Vector>, font_color: &str, base_transform: kurbo::Affine) {
		let color = Self::parse_color(font_color);

		for index in 0..text_list.len() {
			// Use the existing bezier_to_path infrastructure to convert Vector to BezPath
			let mut path = BezPath::new();
			let mut last_point = None;
			let transform: DAffine2 = text_list.attribute_cloned_or_default(ATTR_TRANSFORM, index);

			let Some(element) = text_list.element(index) else { continue };
			let paths = paths_from_list_row_attributes(text_list, index).unwrap_or_else(|| no_paths());
			for (_, bezier, start_id, end_id) in element.segment_iter(paths) {
				let move_to = last_point != Some(start_id);
				last_point = Some(end_id);

				self.bezier_to_path(bezier, transform, move_to, &mut path);
			}

			// Render the path
			self.scene.fill(peniko::Fill::NonZero, base_transform, color, None, &path);
		}
	}

	fn translation_box(&mut self, translation: DVec2, quad: Quad, typed_string: Option<String>) {
		if translation.x.abs() > 1e-3 {
			self.dashed_line(quad.top_left(), quad.top_right(), None, None, Some(2.), Some(2.), Some(0.5));

			let width = match typed_string {
				Some(ref typed_string) => typed_string,
				None => &format_rounded(translation.x, 2),
			};
			let x_transform = DAffine2::from_translation((quad.top_left() + quad.top_right()) / 2.);
			self.text(width, COLOR_OVERLAY_BLUE, None, x_transform, 4., [Pivot::Middle, Pivot::End]);
		}

		if translation.y.abs() > 1e-3 {
			self.dashed_line(quad.top_left(), quad.bottom_left(), None, None, Some(2.), Some(2.), Some(0.5));

			let height = match typed_string {
				Some(ref typed_string) => typed_string,
				None => &format_rounded(translation.y, 2),
			};
			let y_transform = DAffine2::from_translation((quad.top_left() + quad.bottom_left()) / 2.);
			let height_pivot = if translation.x > -1e-3 { Pivot::Start } else { Pivot::End };
			self.text(height, COLOR_OVERLAY_BLUE, None, y_transform, 3., [height_pivot, Pivot::Middle]);
		}

		if translation.x.abs() > 1e-3 && translation.y.abs() > 1e-3 {
			self.line(quad.top_right(), quad.bottom_right(), None, None);
			self.line(quad.bottom_left(), quad.bottom_right(), None, None);
		}
	}

	fn snap_to_physical_pixel(&self, p: DVec2) -> DVec2 {
		let scale = self.physical_pixel_scale();
		(p * scale).round() / scale
	}

	/// Places a point that a one-pixel stroke is drawn around, such as a marker's center, by the same rule as the straight lines beside it.
	fn snap_to_physical_pixel_center(&self, p: DVec2) -> DVec2 {
		self.snap_for_physical_stroke(p, self.physical_stroke_thickness(1.))
	}

	/// How many physical pixels there are per logical pixel, or 1 if the viewport doesn't say.
	fn physical_pixel_scale(&self) -> f64 {
		let scale = self.viewport.scale();
		if scale.is_finite() && scale > 0. { scale } else { 1. }
	}

	/// The whole number of physical pixels, at least one, that a stroke of `thickness` logical pixels is drawn with so it stays crisp.
	fn physical_stroke_thickness(&self, thickness: f64) -> f64 {
		(thickness * self.physical_pixel_scale()).round().max(1.)
	}

	/// Places a point of a straight stroke so it covers the whole physical pixels just before the physical pixel boundary nearest the point, as the marks on the rulers do.
	fn snap_for_physical_stroke(&self, p: DVec2, physical_thickness: f64) -> DVec2 {
		let scale = self.physical_pixel_scale();
		((p * scale).round() - DVec2::splat(physical_thickness / 2.)) / scale
	}

	/// The corner and side of a square about `size` pixels across centered near `position`, with its edges on whole physical pixels.
	fn physical_pixel_square(&self, position: DVec2, size: f64) -> (DVec2, f64) {
		let scale = self.physical_pixel_scale();

		let physical_size = (size * scale).round().max(1.);
		let physical_corner = (position * scale - physical_size / 2.).round();
		(physical_corner / scale, physical_size / scale)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const VISIBLE: kurbo::Rect = kurbo::Rect::new(0., 0., 800., 600.);

	#[test]
	fn a_huge_line_keeps_only_its_part_in_view_at_its_distance_along_the_line() {
		let mut path = BezPath::new();
		path.move_to((-1e12, 300.));
		path.line_to((1e12, 300.));

		let pieces = pieces_in_view(&path, VISIBLE);
		assert_eq!(pieces.len(), 1);

		// The piece starts as far along as its start lies from the line's, so its dashes line up with the whole line's
		let (distance, piece) = &pieces[0];
		let start = piece.elements()[0].end_point().unwrap_or_default();
		assert!((-2.0..=0.).contains(&start.x), "the piece starts at {start:?}");
		assert!((distance - (start.x + 1e12)).abs() < 1e-3, "the piece starts {distance} along the line");
	}

	#[test]
	fn a_huge_circle_through_the_view_keeps_a_few_short_pieces() {
		let radius = 1e12;
		let circle = kurbo::Circle::new((400. - radius, 300.), radius);

		// The circle's path starts at its rightmost point, in view, so the part in view is split between its start and end
		let pieces = pieces_in_view(&kurbo::Shape::to_path(&circle, OVERLAY_SHAPE_TOLERANCE), VISIBLE);
		assert!((1..=2).contains(&pieces.len()), "{} pieces", pieces.len());

		let elements: usize = pieces.iter().map(|(_, piece)| piece.elements().len()).sum();
		assert!(elements < 1000, "{elements} elements");
	}
}
