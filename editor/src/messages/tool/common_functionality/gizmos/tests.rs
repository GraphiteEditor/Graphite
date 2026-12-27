use crate::consts::{GIZMO_INSET, HEART_ANGLE_HANDLE_DISTANCE, HEART_SLIDER_DRAG_DISTANCE};
use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::utility_types::network_interface::InputConnector;
use crate::messages::tool::common_functionality::graph_modification_utils::{self, get_arc_id};
use crate::messages::tool::common_functionality::shapes::Line;
use crate::messages::tool::common_functionality::shapes::shape_utility::{
	ShapeType, arc_end_points_ignore_layer, extract_arc_parameters, extract_circle_radius, extract_heart_parameters, extract_polygon_parameters, extract_spiral_parameters, extract_star_parameters,
	grid_parameters,
};
use crate::messages::tool::common_functionality::snap_session::Kind;
use crate::messages::tool::tool_messages::shape_tool::ShapeOptionsUpdate;
use crate::messages::tool::tool_messages::shape_tool::test_shape_tool::{assert_bounds, draw_shape};
use crate::test_utils::test_prelude::*;
use glam::DAffine2;
use graph_craft::document::NodeInput;
use graph_craft::document::value::TaggedValue;
use graphene_std::vector::algorithms::shapes::{SpiralCurve, heart_bezpath};
use graphene_std::vector::generator_nodes::arc;
use graphene_std::vector::misc::{SpiralType, point_to_dvec2};
use kurbo::{Affine, CubicBez, ParamCurve, PathSeg};
use std::f64::consts::{PI, TAU};

/// Where an arc's start and end are in the viewport.
fn arc_end_points(layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler) -> Option<(DVec2, DVec2)> {
	let (radius, start_angle, sweep_angle, _) = extract_arc_parameters(layer, document)?;
	arc_end_points_ignore_layer(radius, start_angle, sweep_angle, Some(document.metadata().transform_to_viewport(layer?)))
}

/// Where a vertex of a star is, where the inner ones have the odd indices.
fn star_vertex_position(to_viewport: DAffine2, vertex: i32, sides: u32, radius1: f64, radius2: f64) -> DVec2 {
	let angle = vertex as f64 * PI / sides as f64;
	let radius = if vertex % 2 == 0 { radius1 } else { radius2 };
	to_viewport.transform_point2(DVec2::new(angle.sin(), -angle.cos()) * radius)
}

/// Where a spiral is after each of its turns has gone by an angle, so 0 is its start and TAU its end.
fn calculate_spiral_endpoints(layer: LayerNodeIdentifier, document: &DocumentMessageHandler, to_viewport: DAffine2, theta: f64) -> Option<DVec2> {
	let (spiral_type, start_angle, inner_radius, outer_radius, turns, _) = extract_spiral_parameters(layer, document)?;
	let spiral = SpiralCurve::new(spiral_type, inner_radius, outer_radius, turns, start_angle.to_radians());
	Some(to_viewport.transform_point2(spiral.point(turns * theta)))
}

/// Takes hold of a gizmo's handle at a viewport position with the Select tool, and drags it along a path without letting go.
async fn drag_gizmo_handle(editor: &mut EditorTestUtils, handle: DVec2, path: &[DVec2]) {
	editor.select_tool(ToolType::Select).await;
	editor.move_mouse(handle.x, handle.y, ModifierKeys::empty(), MouseKeys::empty()).await;
	editor.handle_message(SelectToolMessage::Overlays { context: OverlayContext::default() }).await;
	editor.left_mousedown(handle.x, handle.y, ModifierKeys::empty()).await;
	for position in path {
		editor.move_mouse(position.x, position.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
	}
}

fn engaged_kinds(editor: &EditorTestUtils) -> Vec<Kind> {
	let session = &editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session;
	let shown = session.shown().expect("the gizmo should have tried to snap");
	shown.outcome.engaged_candidates().map(|candidate| candidate.key.kind).collect()
}

#[tokio::test]
async fn an_arc_with_its_end_dragged_to_a_few_degrees_from_a_right_angle_sweeps_a_right_angle() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Arc, DVec2::new(300., 300.), DVec2::new(400., 400.)).await;

	// The end of the arc, which sweeps 270° from its start, is carried around the center by way of 180° to 93°
	let document = editor.active_document();
	let (_, end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");
	let center = document.metadata().transform_to_viewport(layer).transform_point2(DVec2::ZERO);
	let at_sweep = |degrees: f64| center + DVec2::from_angle(degrees.to_radians()) * end.distance(center);
	drag_gizmo_handle(&mut editor, end, &[at_sweep(180.), at_sweep(93.)]).await;

	let (_, _, sweep, _) = extract_arc_parameters(Some(layer), editor.active_document()).expect("the arc should have its parameters");
	assert!((sweep - 90.).abs() < 1e-9, "the arc sweeps {sweep}°");
	assert_eq!(engaged_kinds(&editor), vec![Kind::RightAngle]);

	editor.left_mouseup(at_sweep(93.).x, at_sweep(93.).y, ModifierKeys::empty()).await;
}

#[tokio::test]
async fn a_star_with_its_inner_radius_dragged_near_the_one_giving_right_angled_tips_lands_on_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Star, DVec2::new(300., 300.), DVec2::new(400., 400.)).await;

	let document = editor.active_document();
	let (sides, outer_radius, inner_radius) = extract_star_parameters(Some(layer), document).expect("the star should have its parameters");
	let to_viewport = document.metadata().transform_to_viewport(layer);
	let handle = star_vertex_position(to_viewport, 1, sides, outer_radius, inner_radius);

	// A tip is right-angled where the inner vertices on either side lie at right angles from it, which takes this inner radius
	let half_point = PI / sides as f64;
	let right_angled = outer_radius / (half_point.sin() + half_point.cos());

	// The inner vertex is drawn out along its spoke to a radius one and a half short of that
	let spoke = star_vertex_position(DAffine2::IDENTITY, 1, sides, 1., 1.);
	let pointer = to_viewport.transform_point2(spoke * (right_angled - 1.5));
	drag_gizmo_handle(&mut editor, handle, &[pointer]).await;

	let (_, _, dragged) = extract_star_parameters(Some(layer), editor.active_document()).expect("the star should have its parameters");
	assert!((dragged - right_angled).abs() < 1e-9, "the inner radius is {dragged} rather than {right_angled}");
	assert_eq!(engaged_kinds(&editor), vec![Kind::RightAngle]);

	editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
}

#[tokio::test]
async fn a_circle_with_its_radius_dragged_near_that_of_another_circle_comes_to_the_same_radius() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let other = draw_shape(&mut editor, ShapeType::Circle, DVec2::new(100., 100.), DVec2::new(180., 180.)).await;
	let layer = draw_shape(&mut editor, ShapeType::Circle, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;

	// The rim of the smaller circle is taken hold of on its bottom right and drawn out to one and a half short of the other's radius
	let document = editor.active_document();
	let radius_of = |layer: LayerNodeIdentifier, document: &DocumentMessageHandler| extract_circle_radius(layer, document).expect("the circle should have a radius");
	let (radius, other_radius) = (radius_of(layer, document), radius_of(other, document));
	let to_viewport = document.metadata().transform_to_viewport(layer);
	let spoke = DVec2::ONE.normalize();
	let (rim, pointer) = (to_viewport.transform_point2(spoke * radius), to_viewport.transform_point2(spoke * (other_radius - 1.5)));
	drag_gizmo_handle(&mut editor, rim, &[pointer]).await;

	let dragged = radius_of(layer, editor.active_document());
	assert!((dragged - other_radius).abs() < 1e-9, "the radius is {dragged} rather than {other_radius}");
	assert_eq!(engaged_kinds(&editor), vec![Kind::EqualRadius]);

	editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
}

#[tokio::test]
async fn a_spiral_with_its_end_turned_to_just_short_of_a_whole_number_of_turns_lands_on_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Spiral, DVec2::new(240., 240.), DVec2::new(360., 360.)).await;

	let document = editor.active_document();
	let turns_of = |document: &DocumentMessageHandler| extract_spiral_parameters(layer, document).expect("the spiral should have its parameters").4;
	let turns = turns_of(document);
	let whole = turns.floor() + 1.;
	let to_viewport = document.metadata().transform_to_viewport(layer);
	let end = calculate_spiral_endpoints(layer, document, to_viewport, TAU).expect("the spiral should have an end");
	let center = to_viewport.transform_point2(DVec2::ZERO);

	// The end is carried around the center in four steps to a hundredth of a turn short of the next whole number of turns
	let step = (whole - 0.01 - turns) * 360. / 4.;
	let path: Vec<DVec2> = (1..=4).map(|i| center + DVec2::from_angle(-(step * i as f64).to_radians()).rotate(end - center)).collect();
	drag_gizmo_handle(&mut editor, end, &path).await;

	let dragged = turns_of(editor.active_document());
	assert!((dragged - whole).abs() < 1e-9, "the spiral has {dragged} turns rather than {whole}");
	assert_eq!(engaged_kinds(&editor), vec![Kind::WholeValue]);

	let last = path.last().copied().unwrap_or(end);
	editor.left_mouseup(last.x, last.y, ModifierKeys::empty()).await;
}

/// Takes hold of a spiral's start and draws the pointer out to 100 pixels from the center, then around it by a number of turns, which the start takes away.
/// Returns where the pointer ends up, still pressed.
async fn turn_spiral_start(editor: &mut EditorTestUtils, layer: LayerNodeIdentifier, turns_taken_away: f64) -> DVec2 {
	let document = editor.active_document();
	let to_viewport = document.metadata().transform_to_viewport(layer);
	let start = calculate_spiral_endpoints(layer, document, to_viewport, 0.).expect("the spiral should have a start");
	let center = to_viewport.transform_point2(DVec2::ZERO);
	let out = center + (start - center).normalize_or(DVec2::X) * 100.;

	let step = turns_taken_away * 360. / 4.;
	let mut path = vec![out];
	path.extend((1..=4).map(|i| center + DVec2::from_angle(-(step * i as f64).to_radians()).rotate(out - center)));
	drag_gizmo_handle(editor, start, &path).await;

	path.last().copied().unwrap_or(out)
}

#[tokio::test]
async fn a_spiral_with_its_start_turned_well_short_of_a_half_turn_keeps_the_turns_it_was_turned_to() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Spiral, DVec2::new(240., 240.), DVec2::new(360., 360.)).await;
	let turns_of = |document: &DocumentMessageHandler| extract_spiral_parameters(layer, document).expect("the spiral should have its parameters").4;
	let turns = turns_of(editor.active_document());

	// A fifth of a turn from the nearest half turn is far beyond reach for a pointer circling 100 pixels out
	let free = turns.floor() - 0.3;
	let last = turn_spiral_start(&mut editor, layer, turns - free).await;

	let dragged = turns_of(editor.active_document());
	assert!((dragged - free).abs() < 1e-6, "the spiral has {dragged} turns rather than {free}");
	assert!(engaged_kinds(&editor).is_empty());

	editor.left_mouseup(last.x, last.y, ModifierKeys::empty()).await;
}

#[tokio::test]
async fn a_spiral_with_its_start_turned_to_just_past_a_whole_number_of_turns_lands_on_it_and_marks_the_start_where_it_went() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Spiral, DVec2::new(240., 240.), DVec2::new(360., 360.)).await;
	let turns_of = |document: &DocumentMessageHandler| extract_spiral_parameters(layer, document).expect("the spiral should have its parameters").4;
	let turns = turns_of(editor.active_document());

	let whole = turns.ceil() - 1.;
	let last = turn_spiral_start(&mut editor, layer, turns - (whole + 0.01)).await;

	let document = editor.active_document();
	let dragged = turns_of(document);
	assert!((dragged - whole).abs() < 1e-9, "the spiral has {dragged} turns rather than {whole}");
	assert_eq!(engaged_kinds(&editor), vec![Kind::WholeValue]);

	let to_viewport = document.metadata().transform_to_viewport(layer);
	let start = calculate_spiral_endpoints(layer, document, to_viewport, 0.).expect("the spiral should have a start");
	let session = &editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session;
	let marked = document.metadata().document_to_viewport.transform_point2(session.shown_position().expect("the snap should be shown"));
	assert!(marked.distance(start) < 1e-6, "the snap is marked at {marked} rather than at the start, {start}");

	editor.left_mouseup(last.x, last.y, ModifierKeys::empty()).await;
}

#[tokio::test]
async fn on_a_flipped_canvas_an_arc_end_dragged_near_a_half_turn_sweeps_one_and_is_marked_where_it_went() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Arc, DVec2::new(300., 300.), DVec2::new(400., 400.)).await;
	editor.handle_message(NavigationMessage::CanvasFlip).await;

	// The end is carried around the arc in its own space, which the flip mirrors on screen
	let document = editor.active_document();
	let (radius, start_angle, _, _) = extract_arc_parameters(Some(layer), document).expect("the arc should have its parameters");
	let to_viewport = document.metadata().transform_to_viewport(layer);
	let at_sweep = |degrees: f64| to_viewport.transform_point2(DVec2::from_angle((start_angle + degrees).to_radians()) * radius);
	let (_, end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");
	drag_gizmo_handle(&mut editor, end, &[at_sweep(225.), at_sweep(183.)]).await;

	// A half turn is no right angle
	let document = editor.active_document();
	let (_, _, sweep, _) = extract_arc_parameters(Some(layer), document).expect("the arc should have its parameters");
	assert!((sweep - 180.).abs() < 1e-9, "the arc sweeps {sweep}°");
	assert_eq!(engaged_kinds(&editor), vec![Kind::AngleStep]);

	let (_, end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");
	let session = &editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session;
	let marked = document.metadata().document_to_viewport.transform_point2(session.shown_position().expect("the snap should be shown"));
	assert!(marked.distance(end) < 1e-6, "the snap is marked at {marked} rather than at the end, {end}");

	editor.left_mouseup(at_sweep(183.).x, at_sweep(183.).y, ModifierKeys::empty()).await;
}

#[tokio::test]
async fn a_circle_with_its_radius_dragged_near_the_rim_of_a_stretched_arc_meets_that_rim_in_the_direction_it_is_pulled() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	// Drawn twice as wide as it is tall, the arc reaches a different distance from its center in each direction
	let arc = draw_shape(&mut editor, ShapeType::Arc, DVec2::new(100., 100.), DVec2::new(300., 200.)).await;

	// With the arc left selected, the Shape tool would go on drawing arcs
	editor.handle_message(DocumentMessage::DeselectAllLayers).await;
	let layer = draw_shape(&mut editor, ShapeType::Circle, DVec2::new(400., 400.), DVec2::new(460., 460.)).await;

	let document = editor.active_document();
	let (arc_radius, ..) = extract_arc_parameters(Some(arc), document).expect("the arc should have its parameters");
	let arc_to_document = document.metadata().transform_to_document(arc);
	let spoke = DVec2::ONE.normalize();
	let arc_rim = arc_radius / arc_to_document.inverse().transform_vector2(spoke).length();

	// The circle's rim is taken hold of on its bottom right and drawn out to one and a half short of how far the arc reaches that way
	let radius = extract_circle_radius(layer, document).expect("the circle should have a radius");
	let to_viewport = document.metadata().transform_to_viewport(layer);
	let (rim, pointer) = (to_viewport.transform_point2(spoke * radius), to_viewport.transform_point2(spoke * (arc_rim - 1.5)));
	drag_gizmo_handle(&mut editor, rim, &[pointer]).await;

	let dragged = extract_circle_radius(layer, editor.active_document()).expect("the circle should have a radius");
	assert!((dragged - arc_rim).abs() < 1e-9, "the radius is {dragged} rather than {arc_rim}");
	assert_eq!(engaged_kinds(&editor), vec![Kind::EqualRadius]);

	editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
}

#[tokio::test]
async fn a_stretched_arc_with_its_end_dragged_a_few_degrees_from_a_half_turn_where_it_crosses_the_screen_slowest_sweeps_one() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Arc, DVec2::new(300., 300.), DVec2::new(500., 400.)).await;

	let document = editor.active_document();
	let (radius, start_angle, _, _) = extract_arc_parameters(Some(layer), document).expect("the arc should have its parameters");
	let to_viewport = document.metadata().transform_to_viewport(layer);
	let at_sweep = |degrees: f64| to_viewport.transform_point2(DVec2::from_angle((start_angle + degrees).to_radians()) * radius);
	let (_, end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");

	// Seven degrees short of a half turn, the end lies a hundred pixels from the center but only six pixels from where a half turn takes it
	drag_gizmo_handle(&mut editor, end, &[at_sweep(200.), at_sweep(173.)]).await;

	let (_, _, sweep, _) = extract_arc_parameters(Some(layer), editor.active_document()).expect("the arc should have its parameters");
	assert!((sweep - 180.).abs() < 1e-9, "the arc sweeps {sweep}°");
	assert_eq!(engaged_kinds(&editor), vec![Kind::AngleStep]);

	editor.left_mouseup(at_sweep(173.).x, at_sweep(173.).y, ModifierKeys::empty()).await;
}

#[tokio::test]
async fn an_arc_with_its_start_dragged_to_just_inside_a_larger_snap_angle_grows_to_it_and_keeps_its_far_end() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Arc, DVec2::new(300., 300.), DVec2::new(400., 400.)).await;

	// The arc sweeps two degrees short of a three-quarter turn
	let node_id = get_arc_id(layer, &editor.active_document().network_interface).expect("the arc should have its node");
	editor
		.handle_message(NodeGraphMessage::SetInput {
			input_connector: InputConnector::node(node_id, arc::SweepAngleInput),
			input: NodeInput::value(TaggedValue::Number(268.), false),
		})
		.await;
	editor.handle_message(NodeGraphMessage::RunDocumentGraph).await;

	let document = editor.active_document();
	let (radius, start_angle, _, _) = extract_arc_parameters(Some(layer), document).expect("the arc should have its parameters");
	let (start, end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");
	let to_viewport = document.metadata().transform_to_viewport(layer);
	let at_angle = |degrees: f64| to_viewport.transform_point2(DVec2::from_angle((start_angle + degrees).to_radians()) * radius);

	// The start is carried along the arc and back to two degrees on, which shrinks the sweep to four short of the three-quarter turn
	drag_gizmo_handle(&mut editor, start, &[at_angle(30.), at_angle(2.)]).await;

	let document = editor.active_document();
	let (_, _, sweep, _) = extract_arc_parameters(Some(layer), document).expect("the arc should have its parameters");
	assert!((sweep - 270.).abs() < 1e-9, "the arc sweeps {sweep}°");
	assert_eq!(engaged_kinds(&editor), vec![Kind::RightAngle]);

	let (_, dragged_end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");
	assert!(dragged_end.distance(end) < 1e-6, "the far end moved from {end} to {dragged_end}");

	editor.left_mouseup(at_angle(2.).x, at_angle(2.).y, ModifierKeys::empty()).await;
}

#[tokio::test]
async fn a_logarithmic_spiral_with_a_turn_taken_off_its_start_winds_as_tightly_as_before() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.select_tool(ToolType::Shape).await;
	editor
		.handle_message(ShapeToolMessage::UpdateOptions {
			options: ShapeOptionsUpdate::SpiralType(SpiralType::Logarithmic),
		})
		.await;
	let layer = draw_shape(&mut editor, ShapeType::Spiral, DVec2::new(240., 240.), DVec2::new(360., 360.)).await;

	let turns_and_growth_factor_of = |document: &DocumentMessageHandler| {
		let (spiral_type, start_angle, inner_radius, outer_radius, turns, _) = extract_spiral_parameters(layer, document).expect("the spiral should have its parameters");
		(turns, SpiralCurve::new(spiral_type, inner_radius, outer_radius, turns, start_angle.to_radians()).growth_factor)
	};
	let end_of = |document: &DocumentMessageHandler| {
		let to_viewport = document.metadata().transform_to_viewport(layer);
		calculate_spiral_endpoints(layer, document, to_viewport, TAU).expect("the spiral should have an end")
	};
	let (turns, growth_factor) = turns_and_growth_factor_of(editor.active_document());
	let end = end_of(editor.active_document());

	// The start lands on a whole turn fewer, and the inner radius grows so the rest of the spiral stays where it was
	let whole = turns.ceil() - 1.;
	let last = turn_spiral_start(&mut editor, layer, turns - (whole + 0.01)).await;

	let (dragged, dragged_growth_factor) = turns_and_growth_factor_of(editor.active_document());
	assert!((dragged - whole).abs() < 1e-9, "the spiral has {dragged} turns rather than {whole}");
	assert!(
		(dragged_growth_factor - growth_factor).abs() < 1e-9,
		"the growth factor is {dragged_growth_factor} rather than {growth_factor}"
	);

	let dragged_end = end_of(editor.active_document());
	assert!(dragged_end.distance(end) < 1e-6, "the far end moved from {end} to {dragged_end}");

	editor.left_mouseup(last.x, last.y, ModifierKeys::empty()).await;
}

/// A heart's segments in the viewport, clockwise from the cleft: the right lobe, the right side, the left side, and the left lobe.
fn heart_segments(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> Vec<CubicBez> {
	let document = editor.active_document();
	let proportions = extract_heart_parameters(layer, document).expect("the heart should have its parameters");
	let to_viewport = Affine::new(document.metadata().transform_to_viewport(layer).to_cols_array());

	heart_bezpath(&proportions)
		.segments()
		.map(|segment| match segment {
			PathSeg::Cubic(cubic) => to_viewport * cubic,
			_ => panic!("every heart segment should be a cubic"),
		})
		.collect()
}

/// Draws a heart filling a 100 pixel box in a new document.
async fn draw_heart(editor: &mut EditorTestUtils) -> LayerNodeIdentifier {
	editor.new_document().await;
	draw_shape(editor, ShapeType::Heart, DVec2::new(300., 300.), DVec2::new(400., 400.)).await
}

async fn drag_gizmo_handle_and_let_go(editor: &mut EditorTestUtils, handle: DVec2, pointer: DVec2) {
	drag_gizmo_handle(editor, handle, &[pointer]).await;
	editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
}

#[tokio::test]
async fn a_hearts_cleft_dragged_down_follows_the_pointer() {
	let mut editor = EditorTestUtils::create();
	let layer = draw_heart(&mut editor).await;

	let cleft = point_to_dvec2(heart_segments(&editor, layer)[0].p0);
	let pointer = cleft + DVec2::new(0., 10.);
	drag_gizmo_handle_and_let_go(&mut editor, cleft, pointer).await;

	let dragged = point_to_dvec2(heart_segments(&editor, layer)[0].p0);
	assert!(dragged.distance(pointer) < 1e-6, "the cleft is at {dragged} rather than {pointer}");
}

#[tokio::test]
async fn a_hearts_left_widest_point_dragged_up_raises_both_to_the_pointer() {
	let mut editor = EditorTestUtils::create();
	let layer = draw_heart(&mut editor).await;

	let widest = point_to_dvec2(heart_segments(&editor, layer)[3].p0);
	let pointer = widest - DVec2::new(0., 5.);
	drag_gizmo_handle_and_let_go(&mut editor, widest, pointer).await;

	let segments = heart_segments(&editor, layer);
	for dragged in [segments[0].p3, segments[3].p0] {
		assert!((dragged.y - pointer.y).abs() < 1e-6, "a widest point is at a height of {} rather than {}", dragged.y, pointer.y);
	}
}

#[tokio::test]
async fn a_hearts_tip_tangent_turned_to_45_degrees_opens_the_tip_to_a_right_angle() {
	let mut editor = EditorTestUtils::create();
	let layer = draw_heart(&mut editor).await;

	let side = heart_segments(&editor, layer)[1];
	let tip = point_to_dvec2(side.p3);
	let tangent = (point_to_dvec2(side.p2) - tip).normalize();
	let handle = tangent * HEART_ANGLE_HANDLE_DISTANCE;
	let turn = tangent.angle_to(DVec2::new(1., -1.));
	drag_gizmo_handle_and_let_go(&mut editor, tip + handle, tip + DVec2::from_angle(turn).rotate(handle)).await;

	let tip_angle = extract_heart_parameters(layer, editor.active_document()).expect("the heart should have its parameters").tip_angle;
	assert!((tip_angle.to_degrees() - 90.).abs() < 1e-9, "the tip opens to {}°", tip_angle.to_degrees());
}

#[tokio::test]
async fn a_hearts_cleft_tangent_turned_points_where_it_was_turned_to() {
	let mut editor = EditorTestUtils::create();
	let layer = draw_heart(&mut editor).await;

	// The cleft's tangent is turned 10° flatter
	let elevation_of = |lobe: CubicBez| (-(lobe.p1.y - lobe.p0.y)).atan2(lobe.p1.x - lobe.p0.x);
	let lobe = heart_segments(&editor, layer)[0];
	let (cleft, elevation) = (point_to_dvec2(lobe.p0), elevation_of(lobe));
	let along = |elevation: f64| {
		let tangent = DVec2::new(elevation.cos(), -elevation.sin());
		cleft + tangent * HEART_ANGLE_HANDLE_DISTANCE
	};
	let turned = elevation - 10_f64.to_radians();
	drag_gizmo_handle_and_let_go(&mut editor, along(elevation), along(turned)).await;

	let dragged = elevation_of(heart_segments(&editor, layer)[0]);
	assert!(
		(dragged - turned).abs() < 1e-6,
		"the cleft's tangent rises {}° rather than {}°",
		dragged.to_degrees(),
		turned.to_degrees()
	);
}

#[tokio::test]
async fn a_hearts_left_lobe_dragged_outward_leans_both_lobes_out_at_the_set_rate() {
	let mut editor = EditorTestUtils::create();
	let layer = draw_heart(&mut editor).await;

	let lobe = heart_segments(&editor, layer)[3];
	let top = (0..=1000)
		.map(|i| point_to_dvec2(lobe.eval(i as f64 / 1000.)))
		.min_by(|a, b| a.y.total_cmp(&b.y))
		.expect("the lobe should have points");
	drag_gizmo_handle_and_let_go(&mut editor, top, top - DVec2::new(50., 0.)).await;

	// Lobe Lean spans from -100% to 100%
	let lobe_lean = extract_heart_parameters(layer, editor.active_document()).expect("the heart should have its parameters").lobe_lean;
	let expected = 50. / HEART_SLIDER_DRAG_DISTANCE * 2.;
	assert!((lobe_lean - expected).abs() < 1e-9, "the lobes lean {lobe_lean} rather than {expected}");
}

#[tokio::test]
async fn a_hearts_side_dragged_away_from_its_chord_fills_out_at_the_set_rate() {
	let mut editor = EditorTestUtils::create();
	let layer = draw_heart(&mut editor).await;

	let side = heart_segments(&editor, layer)[1];
	let (middle, chord) = (point_to_dvec2(side.eval(0.5)), point_to_dvec2(side.p3) - point_to_dvec2(side.p0));
	let outward = DVec2::new(chord.y, -chord.x).normalize();
	drag_gizmo_handle_and_let_go(&mut editor, middle, middle + outward * 40.).await;

	let side_fullness = extract_heart_parameters(layer, editor.active_document()).expect("the heart should have its parameters").side_fullness;
	let expected = 0.5 + 40. / HEART_SLIDER_DRAG_DISTANCE;
	assert!((side_fullness - expected).abs() < 1e-9, "the side fullness is {side_fullness} rather than {expected}");
}

#[tokio::test]
async fn a_dot_inside_a_corner_of_a_rectangle_rounds_every_corner_or_with_alt_only_that_one() {
	let rounding = |editor: &EditorTestUtils, layer: LayerNodeIdentifier| {
		let network_interface = &editor.active_document().network_interface;
		let parameters = graph_modification_utils::NodeGraphLayer::new(layer, network_interface);
		let parameters = parameters.find_node_parameters(graphene_std::vector::generator_nodes::rectangle::IDENTIFIER).unwrap();
		parameters.value(graphene_std::vector::generator_nodes::rectangle::CornersInput).cloned()
	};

	// The dot of the sharp bottom right corner is 10 pixels in from both sides, and reaches the largest radius's center 60 in from them
	let dot = DVec2::new(290., 210.);
	let rate = 1. - 10. / 60.;
	for (modifier_keys, expected) in [(ModifierKeys::empty(), vec![19. / rate]), (ModifierKeys::ALT, vec![0., 0., 19. / rate, 0.])] {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(100., 100., 300., 220.).await;
		let layer = editor.get_selected_layer().await.unwrap();

		drag_gizmo_handle(&mut editor, dot, &[dot - DVec2::splat(10.)]).await;
		editor.move_mouse(271., 191., modifier_keys, MouseKeys::LEFT).await;
		editor.left_mouseup(271., 191., modifier_keys).await;

		let Some(TaggedValue::BoxCorners(radii)) = rounding(&editor, layer) else {
			panic!("the radii should be set")
		};
		assert_eq!(radii.len(), expected.len());
		assert!(
			radii.iter().zip(&expected).all(|(radius, expected)| (radius - expected).abs() < 1e-6),
			"{radii:?} rather than {expected:?}"
		);
		assert_bounds(&editor, layer, [DVec2::new(100., 100.), DVec2::new(300., 220.)]);

		// The dot stays under the pointer, where it's taken hold of again and brought back past the corner
		drag_gizmo_handle(&mut editor, DVec2::new(271., 191.), &[DVec2::new(320., 240.)]).await;
		editor.left_mouseup(320., 240., ModifierKeys::empty()).await;
		let Some(TaggedValue::BoxCorners(radii)) = rounding(&editor, layer) else {
			panic!("the radii should be set")
		};
		assert!(radii.iter().all(|&radius| radius == 0.), "{radii:?}");
	}
}

#[tokio::test]
async fn a_radius_past_half_of_a_rectangle_or_too_large_to_fit_is_dragged_from_how_it_is_drawn() {
	use graphene_std::vector::generator_nodes::rectangle;
	use graphene_std::vector::misc::BoxCorners;

	// The radii as set, clockwise from the top left, and how large the bottom right one is drawn
	let rate = 1. - 10. / 60.;
	for (set, drawn) in [([0., 0., 100., 0.], 100.), ([0., 0., 300., 100.], 120.)] {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(100., 100., 300., 220.).await;
		let layer = editor.get_selected_layer().await.unwrap();
		let node = graph_modification_utils::NodeGraphLayer::new(layer, &editor.active_document().network_interface)
			.upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(rectangle::IDENTIFIER))
			.unwrap();
		let input = NodeInput::value(TaggedValue::BoxCorners(set.to_vec()), false);
		let input_connector = InputConnector::node(node, rectangle::CornersInput);
		editor.handle_message(NodeGraphMessage::SetInput { input_connector, input }).await;

		let dot = DVec2::new(300., 220.) - (10. + drawn * rate);
		drag_gizmo_handle_and_let_go(&mut editor, dot, dot + 5.).await;
		let parameters = graph_modification_utils::NodeGraphLayer::new(layer, &editor.active_document().network_interface);
		let Some(TaggedValue::BoxCorners(radii)) = parameters.find_node_parameters(rectangle::IDENTIFIER).unwrap().value(rectangle::CornersInput).cloned() else {
			panic!("the radii should be set")
		};
		let dragged = BoxCorners::from(radii).to_corner_values()[2];
		assert!((dragged - (drawn - 5. / rate)).abs() < 1e-6, "a radius drawn as {drawn} became {dragged}");
	}
}

#[tokio::test]
async fn the_view_pans_as_the_end_of_a_line_is_dragged_past_its_edge() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.set_viewport_size(DVec2::ZERO, DVec2::new(800., 600.)).await;
	editor.drag_tool(ToolType::Line, 100., 100., 200., 160., ModifierKeys::empty()).await;
	editor.animation_frame(1000).await;
	let shown_at = |editor: &EditorTestUtils| editor.active_document().metadata().document_to_viewport.translation;

	drag_gizmo_handle(&mut editor, DVec2::new(100., 100.), &[DVec2::new(-50., 100.)]).await;
	let before = shown_at(&editor);
	editor.animation_frame(1016).await;
	assert_ne!(shown_at(&editor), before);
}

#[tokio::test]
async fn a_handle_dragged_while_the_canvas_zooms_goes_by_the_new_view_before_that_renders() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.active_document_mut().snapping_state.snapping_enabled = false;
	let circle = draw_shape(&mut editor, ShapeType::Circle, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;
	editor.drag_tool(ToolType::Line, 100., 100., 200., 160., ModifierKeys::empty()).await;
	let line = editor.get_selected_layer().await.unwrap();
	let to_document = |editor: &EditorTestUtils, position: DVec2| editor.active_document().metadata().document_to_viewport.inverse().transform_point2(position);

	for (layer, handle) in [(circle, DVec2::splat(330.) + DVec2::ONE.normalize() * 30.), (line, DVec2::new(200., 160.))] {
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		let radius = extract_circle_radius(circle, editor.active_document()).unwrap();
		let start = to_document(&editor, handle);
		drag_gizmo_handle(&mut editor, handle, &[]).await;

		editor.dispatch(NavigationMessage::CanvasZoomSet { zoom_factor: 2. });
		let pointer = handle + DVec2::ONE.normalize() * 20.;
		editor.dispatch(InputPreprocessorMessage::PointerMove {
			editor_mouse_state: EditorPointerState {
				editor_position: pointer,
				mouse_keys: MouseKeys::LEFT,
				..Default::default()
			},
			modifier_keys: ModifierKeys::empty(),
			earlier: Vec::new(),
		});
		let pulled_to = to_document(&editor, pointer);
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;

		if layer == circle {
			let grown = extract_circle_radius(circle, editor.active_document()).unwrap() - radius;
			let expected = (pulled_to - start).dot(DVec2::ONE.normalize());
			assert!((grown - expected).abs() < 1e-6, "grown by {grown} rather than {expected}");
		} else {
			let ends = Line::ends_in_document(line, editor.active_document()).unwrap();
			assert!(ends[1].distance(pulled_to) < 1e-6, "{} rather than {pulled_to}", ends[1]);
		}
		editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor: 1. }).await;
	}

	// The line's other end hasn't moved
	let ends = Line::ends_in_document(line, editor.active_document()).unwrap();
	editor.handle_message(DocumentMessage::Undo).await;
	assert!(ends[0].distance(Line::ends_in_document(line, editor.active_document()).unwrap()[0]) < 1e-6);
}

#[tokio::test]
async fn a_handle_lets_go_of_a_shape_that_is_deselected_partway() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.active_document_mut().snapping_state.snapping_enabled = false;
	let layer = draw_shape(&mut editor, ShapeType::Circle, DVec2::new(300., 300.), DVec2::new(400., 400.)).await;
	let radius = |editor: &EditorTestUtils| extract_circle_radius(layer, editor.active_document()).unwrap();

	let outward = DVec2::ONE.normalize();
	let rim = DVec2::splat(350.) + outward * 50.;
	drag_gizmo_handle(&mut editor, rim, &[rim + outward * 10.]).await;
	let dragged = radius(&editor);
	assert!((dragged - 60.).abs() < 1e-6, "{dragged}");

	// Selected again before the pointer moves on, it's still let go of
	editor.handle_message(DocumentMessage::DeselectAllLayers).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
	let pointer = rim + outward * 40.;
	editor.move_mouse(pointer.x, pointer.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
	editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
	assert_eq!(radius(&editor), dragged);

	editor.handle_message(DocumentMessage::Undo).await;
	assert!((radius(&editor) - 50.).abs() < 1e-6);
}

#[tokio::test]
async fn a_handle_let_go_with_the_shape_as_it_was_leaves_no_step_of_history() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.active_document_mut().snapping_state.snapping_enabled = false;
	let layer = draw_shape(&mut editor, ShapeType::Circle, DVec2::new(240., 240.), DVec2::new(360., 360.)).await;
	let layer_count = |editor: &EditorTestUtils| editor.active_document().metadata().all_layers().count();

	// Brought back to where it was taken hold of in several views, which rounding error leaves only nearly there
	for angle_radians in [0.1, 0.4, 0.7, 1.1, 1.3] {
		editor.handle_message(NavigationMessage::CanvasTiltSet { angle_radians }).await;
		let to_viewport = editor.active_document().metadata().transform_to_viewport(layer);
		let rim = to_viewport.transform_point2(DVec2::ONE.normalize() * extract_circle_radius(layer, editor.active_document()).unwrap());
		drag_gizmo_handle(&mut editor, rim, &[rim + DVec2::new(17.3, 41.9), rim]).await;
		editor.left_mouseup(rim.x, rim.y, ModifierKeys::empty()).await;
	}

	assert_eq!(layer_count(&editor), 1);
	editor.handle_message(DocumentMessage::Undo).await;
	assert_eq!(layer_count(&editor), 0);
}

/// The grid's number of columns and the distance between them.
fn grid_columns_and_spacing(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> (u32, f64) {
	let nodes = graph_modification_utils::NodeGraphLayer::new(layer, &editor.active_document().network_interface);
	let parameters = nodes.find_node_parameters(graphene_std::vector::generator_nodes::grid::IDENTIFIER).expect("the layer should be a grid");
	let (_, spacing, columns, ..) = grid_parameters(&parameters).unwrap();
	(columns, spacing.x)
}

#[tokio::test]
async fn a_handle_inside_a_side_of_a_grid_adds_columns() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Grid, DVec2::new(200., 200.), DVec2::new(400., 400.)).await;
	let columns_and_spacing = |editor: &EditorTestUtils| grid_columns_and_spacing(editor, layer);
	let (columns, spacing) = columns_and_spacing(&editor);

	let handle = DVec2::new(400. - GIZMO_INSET, 300.);
	let pointer = handle + DVec2::new(spacing * 2.5, 0.);
	drag_gizmo_handle_and_let_go(&mut editor, handle, pointer).await;
	assert_eq!(columns_and_spacing(&editor).0, columns + 2);
}

#[tokio::test]
async fn the_handle_on_the_end_of_a_line_moves_only_that_end_and_undoes_in_one_step() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.drag_tool(ToolType::Line, 100., 100., 200., 160., ModifierKeys::empty()).await;
	let layer = editor.get_selected_layer().await.unwrap();
	let ends = |editor: &EditorTestUtils| {
		let to_viewport = editor.active_document().metadata().document_to_viewport;
		Line::ends_in_document(layer, editor.active_document()).map(|ends| ends.map(|end| to_viewport.transform_point2(end)))
	};
	let assert_ends = |editor: &EditorTestUtils, expected: [DVec2; 2]| {
		let ends = ends(editor).expect("it should still be a line");
		assert!(ends.iter().zip(expected).all(|(end, expected)| end.distance(expected) < 1e-6), "{ends:?} rather than {expected:?}");
	};

	// Held a little beside each end, which stays that far from the pointer
	drag_gizmo_handle(&mut editor, DVec2::new(203., 160.), &[DVec2::new(240., 100.), DVec2::new(253., 190.)]).await;
	editor.left_mouseup(253., 190., ModifierKeys::empty()).await;
	assert_ends(&editor, [DVec2::new(100., 100.), DVec2::new(250., 190.)]);

	drag_gizmo_handle_and_let_go(&mut editor, DVec2::new(100., 97.), DVec2::new(60., 137.)).await;
	assert_ends(&editor, [DVec2::new(60., 140.), DVec2::new(250., 190.)]);

	editor.handle_message(DocumentMessage::Undo).await;
	assert_ends(&editor, [DVec2::new(100., 100.), DVec2::new(250., 190.)]);

	// Escape puts it back
	drag_gizmo_handle(&mut editor, DVec2::new(250., 190.), &[DVec2::new(300., 300.)]).await;
	editor.press(Key::Escape, ModifierKeys::empty()).await;
	assert_ends(&editor, [DVec2::new(100., 100.), DVec2::new(250., 190.)]);
}

#[tokio::test]
async fn of_the_handles_of_several_shapes_the_one_nearest_the_pointer_is_taken_hold_of() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.active_document_mut().snapping_state.snapping_enabled = false;
	let boxes = [[DVec2::new(100., 100.), DVec2::new(200., 160.)], [DVec2::new(205., 160.), DVec2::new(300., 80.)]];
	for [start, end] in boxes {
		editor.drag_tool(ToolType::Line, start.x, start.y, end.x, end.y, ModifierKeys::empty()).await;
	}
	editor.handle_message(DocumentMessage::SelectAllLayers).await;
	let [upper, lower] = editor.active_document().metadata().all_layers().collect::<Vec<_>>()[..] else {
		panic!("there should be two lines")
	};
	let ends_of = |editor: &EditorTestUtils, layer| Line::ends_in_document(layer, editor.active_document()).unwrap();
	let before = [upper, lower].map(|layer| ends_of(&editor, layer));

	for (layer, handle) in [(lower, boxes[0][1]), (upper, boxes[1][0])] {
		drag_gizmo_handle(&mut editor, handle, &[DVec2::new(217., 311.)]).await;
		let moved = [upper, lower].map(|layer| ends_of(&editor, layer));
		let expected = [upper, lower].map(|other| other == layer);
		assert_eq!([moved[0] != before[0], moved[1] != before[1]], expected);
		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.left_mouseup(217., 311., ModifierKeys::empty()).await;
	}
}

#[tokio::test]
async fn where_the_ends_of_an_arc_meet_the_one_hovered_is_drawn_over_the_other() {
	use crate::messages::portfolio::document::overlays::utility_types::RenderedLayers;
	use crate::messages::tool::common_functionality::gizmos::gizmo_manager::GizmoManager;

	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.set_viewport_size(DVec2::ZERO, DVec2::splat(600.)).await;
	let layer = draw_shape(&mut editor, ShapeType::Arc, DVec2::splat(200.), DVec2::splat(400.)).await;
	let arc_node = get_arc_id(layer, &editor.active_document().network_interface).unwrap();
	let input_connector = InputConnector::node(arc_node, arc::SweepAngleInput);
	let input = NodeInput::value(TaggedValue::Number(360.), false);
	editor.handle_message(NodeGraphMessage::SetInput { input_connector, input }).await;
	editor.select_tool(ToolType::Select).await;

	let document = editor.active_document();
	let (start, _) = arc_end_points(Some(layer), document).unwrap();
	let mut manager = GizmoManager::default();
	manager.hover(start, document);
	let mut contexts = [OverlayContext::default(), OverlayContext::default()];
	for context in &mut contexts {
		context.viewport = *editor.viewport();
	}
	let [mut drawn, mut expected] = contexts;
	manager.draw(document, &InputPreprocessorMessageHandler::default(), &mut drawn);

	for is_held in [false, true] {
		expected.manipulator_handle(start, is_held, None);
	}
	let [drawn, expected] = [drawn, expected].map(|context| format!("{:?}", context.render(&RenderedLayers::default()).scene));
	assert!(drawn == expected);
}

#[tokio::test]
async fn a_shape_squashed_flat_has_no_handles_but_a_lines_ends_which_make_it_a_line_again() {
	use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;

	for tool in [ToolType::Line, ToolType::Ellipse] {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = if tool == ToolType::Line {
			editor.drag_tool(tool, 100., 100., 200., 160., ModifierKeys::empty()).await;
			editor.get_selected_layer().await.unwrap()
		} else {
			draw_shape(&mut editor, ShapeType::Star, DVec2::splat(100.), DVec2::splat(200.)).await
		};
		let transform = DAffine2::from_scale_angle_translation(DVec2::new(1., 0.), 0., DVec2::new(150., 150.));
		let transform_in = TransformIn::Local;
		let squash = GraphOperationMessage::TransformSet {
			layer,
			transform,
			transform_in,
			skip_rerender: false,
		};
		editor.handle_message(squash).await;

		if tool != ToolType::Line {
			// Every one of its tips lies along the flat line it's now drawn as
			let before = extract_star_parameters(Some(layer), editor.active_document());
			for x in [110., 125., 175., 190.] {
				drag_gizmo_handle(&mut editor, DVec2::new(x, 150.), &[DVec2::new(x, 200.)]).await;
				assert_eq!(extract_star_parameters(Some(layer), editor.active_document()), before);
				editor.press(Key::Escape, ModifierKeys::empty()).await;
				editor.left_mouseup(x, 200., ModifierKeys::empty()).await;
			}
			continue;
		}

		drag_gizmo_handle_and_let_go(&mut editor, DVec2::new(250., 150.), DVec2::new(270., 220.)).await;
		let ends = Line::ends_in_document(layer, editor.active_document()).expect("it should be a line again");
		assert!(ends[0].distance(DVec2::new(150., 150.)) < 1e-6 && ends[1].distance(DVec2::new(270., 220.)) < 1e-6, "{ends:?}");
	}
}

#[tokio::test]
async fn an_arc_end_dragged_past_the_start_or_a_full_turn_becomes_the_start() {
	for (degrees, expected_start, expected_sweep) in [(vec![180., 60., -22.], -22., 22.), (vec![330., 382.], 22., 338.)] {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_shape(&mut editor, ShapeType::Arc, DVec2::new(300., 300.), DVec2::new(400., 400.)).await;

		let document = editor.active_document();
		let (radius, start_angle, _, _) = extract_arc_parameters(Some(layer), document).expect("the arc should have its parameters");
		let to_viewport = document.metadata().transform_to_viewport(layer);
		let (_, end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");
		let path: Vec<DVec2> = degrees
			.iter()
			.map(|degrees: &f64| to_viewport.transform_point2(DVec2::from_angle((start_angle + degrees).to_radians()) * radius))
			.collect();
		drag_gizmo_handle(&mut editor, end, &path).await;

		let (_, start, sweep, _) = extract_arc_parameters(Some(layer), editor.active_document()).expect("the arc should have its parameters");
		assert!(
			(start - start_angle - expected_start).abs() < 1e-6 && (sweep - expected_sweep).abs() < 1e-6,
			"the arc starts at {start}° and sweeps {sweep}°"
		);
	}
}

#[tokio::test]
async fn a_side_of_a_grid_dragged_away_and_back_leaves_no_step_or_transform_node() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	draw_shape(&mut editor, ShapeType::Grid, DVec2::new(300., 200.), DVec2::new(500., 400.)).await;
	let node_count = |editor: &EditorTestUtils| editor.active_document().network_interface.document_network().nodes.len();
	let before = node_count(&editor);

	let handle = DVec2::new(300. + GIZMO_INSET, 300.);
	drag_gizmo_handle(&mut editor, handle, &[handle - DVec2::X * 150., handle]).await;
	editor.left_mouseup(handle.x, handle.y, ModifierKeys::empty()).await;
	assert_eq!(node_count(&editor), before);
}

#[tokio::test]
async fn a_side_of_a_grid_dragged_past_the_opposite_one_goes_on_from_there_and_comes_back() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Grid, DVec2::new(300., 200.), DVec2::new(500., 400.)).await;
	let columns_and_spacing = |editor: &EditorTestUtils| grid_columns_and_spacing(editor, layer);
	let (columns, spacing) = columns_and_spacing(&editor);

	for (handle, outward, fixed) in [(DVec2::new(500. - GIZMO_INSET, 300.), 1., 300.), (DVec2::new(300. + GIZMO_INSET, 300.), -1., 500.)] {
		let past = handle - DVec2::new(outward * spacing * ((columns - 1) as f64 + 2.5), 0.);
		drag_gizmo_handle(&mut editor, handle, &[past]).await;
		assert_eq!(columns_and_spacing(&editor).0, 3);
		let fixed_and_far = [fixed, fixed - outward * spacing * 2.];
		let [left, right] = [fixed_and_far[0].min(fixed_and_far[1]), fixed_and_far[0].max(fixed_and_far[1])];
		assert_bounds(&editor, layer, [DVec2::new(left, 200.), DVec2::new(right, 400.)]);

		editor.move_mouse(handle.x, handle.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(handle.x, handle.y, ModifierKeys::empty()).await;
		assert_eq!(columns_and_spacing(&editor).0, columns);
		assert_bounds(&editor, layer, [DVec2::new(300., 200.), DVec2::new(500., 400.)]);
	}
}

#[tokio::test]
async fn a_turned_polygons_tip_follows_the_pointer_along_its_spoke() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Polygon, DVec2::new(300., 300.), DVec2::new(400., 400.)).await;
	editor.handle_message(TransformLayerMessage::BeginRotate).await;
	for digit in [9, 0] {
		editor.handle_message(TransformLayerMessage::TypeDigit { digit }).await;
	}
	editor.handle_message(TransformLayerMessage::ApplyTransformOperation { final_transform: true }).await;

	let document = editor.active_document();
	let radius_of = |document: &DocumentMessageHandler| extract_polygon_parameters(Some(layer), document).expect("the polygon should have its parameters").1;
	let radius = radius_of(document);
	let to_viewport = document.metadata().transform_to_viewport(layer);
	let [tip, pointer] = [radius, radius + 20.].map(|radius| to_viewport.transform_point2(DVec2::NEG_Y * radius));
	drag_gizmo_handle_and_let_go(&mut editor, tip, pointer).await;

	let dragged = radius_of(editor.active_document());
	assert!((dragged - radius - 20.).abs() < 1e-6, "the radius went from {radius} to {dragged}");
}

#[tokio::test]
async fn a_grid_flipped_over_its_opposite_side_to_the_same_size_stays_there() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let layer = draw_shape(&mut editor, ShapeType::Grid, DVec2::new(300., 200.), DVec2::new(500., 400.)).await;
	let (columns, spacing) = grid_columns_and_spacing(&editor, layer);

	let handle = DVec2::new(500. - GIZMO_INSET, 300.);
	let pointer = handle - DVec2::new(spacing * (2. * (columns - 1) as f64 + 0.5), 0.);
	drag_gizmo_handle_and_let_go(&mut editor, handle, pointer).await;

	assert_eq!(grid_columns_and_spacing(&editor, layer).0, columns);
	assert_bounds(&editor, layer, [DVec2::new(100., 200.), DVec2::new(300., 400.)]);
}
