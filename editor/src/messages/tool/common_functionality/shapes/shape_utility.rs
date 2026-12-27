use crate::consts::{ARC_SWEEP_GIZMO_RADIUS, ARC_SWEEP_GIZMO_TEXT_HEIGHT};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::prelude::DocumentMessageHandler;
use crate::messages::tool::common_functionality::graph_modification_utils::{NodeGraphLayer, ProtoNodeParameters};
use crate::messages::tool::tool_messages::tool_prelude::Key;
use crate::messages::tool::utility_types::*;
use glam::{DAffine2, DVec2};
use graph_craft::document::value::TaggedValue;
use graphene_std::core_types::misc::format_f64;
use graphene_std::math::float_noise::round_away_float_noise;
use graphene_std::vector::algorithms::shapes::HeartProportions;
use graphene_std::vector::misc::{ArcType, GridType, SpiralType};
use std::f64::consts::{FRAC_PI_2, TAU};

/// The most points of a shape being drawn that snap, counted from its first.
const MAX_SNAPPING_SHAPE_POINTS: usize = 16;

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash, Default, serde::Serialize, serde::Deserialize)]
pub enum ShapeType {
	#[default]
	Polygon = 0,
	Star,
	Heart,
	Circle,
	Arc,
	Spiral,
	Grid,
	Arrow,
	Line,      // KEEP THIS AT THE END
	Rectangle, // KEEP THIS AT THE END
	Ellipse,   // KEEP THIS AT THE END
}

impl ShapeType {
	/// Every shape mode, in dropdown order. Used to seed per-mode default maps.
	pub const ALL: &[ShapeType] = &[
		ShapeType::Polygon,
		ShapeType::Star,
		ShapeType::Heart,
		ShapeType::Circle,
		ShapeType::Arc,
		ShapeType::Spiral,
		ShapeType::Grid,
		ShapeType::Arrow,
		ShapeType::Line,      // KEEP THIS AT THE END
		ShapeType::Rectangle, // KEEP THIS AT THE END
		ShapeType::Ellipse,   // KEEP THIS AT THE END
	];

	/// True if this shape mode's fill checkbox is ticked by default when nothing is selected.
	/// Spiral/Grid/Line are open paths and default to fill-off, the closed shapes default to fill-on.
	pub fn defaults_to_fill(&self) -> bool {
		matches!(
			self,
			Self::Polygon | Self::Star | Self::Heart | Self::Circle | Self::Arc | Self::Rectangle | Self::Ellipse | Self::Arrow
		)
	}

	pub fn name(&self) -> String {
		(match self {
			Self::Polygon => "Polygon",
			Self::Star => "Star",
			Self::Heart => "Heart",
			Self::Circle => "Circle",
			Self::Arc => "Arc",
			Self::Spiral => "Spiral",
			Self::Grid => "Grid",
			Self::Arrow => "Arrow",
			Self::Line => "Line",           // KEEP THIS AT THE END
			Self::Rectangle => "Rectangle", // KEEP THIS AT THE END
			Self::Ellipse => "Ellipse",     // KEEP THIS AT THE END
		})
		.into()
	}

	pub fn tooltip_label(&self) -> String {
		(match self {
			Self::Line => "Line Tool",
			Self::Rectangle => "Rectangle Tool",
			Self::Ellipse => "Ellipse Tool",
			_ => "",
		})
		.into()
	}

	pub fn tooltip_description(&self) -> String {
		(match self {
			Self::Polygon => "Draws a regular polygon, with its number of sides set in the control bar.",
			Self::Star => "Draws a star, with its number of points set in the control bar.",
			Self::Heart => "Draws a heart that stretches to fill the dragged area.",
			Self::Circle => "Draws a circle that fits the dragged area, with a radius that stays editable on the canvas and as a node parameter.",
			Self::Arc => "Draws an open arc, a closed chord, or a pie slice of a circle, whose start and sweep angles stay editable.",
			Self::Spiral => "Draws an Archimedean or logarithmic spiral, with its number of turns set in the control bar.",
			Self::Grid => "Draws a grid of lines over the dragged area, rectangular or isometric as chosen in the control bar.",
			Self::Arrow => "Draws an arrow from where the drag starts to where it ends, with the shaft and head sizes set in the control bar.",
			Self::Line => "Draws a straight line between two points, which stays editable as a line with movable endpoints.",
			Self::Rectangle => "Draws a rectangle whose width, height, and corner radius stay editable as node parameters.",
			Self::Ellipse => "Draws an ellipse (oval) whose two radii stay editable as node parameters.",
		})
		.into()
	}

	pub fn icon_name(&self) -> String {
		(match self {
			Self::Line => "VectorLineTool",
			Self::Rectangle => "VectorRectangleTool",
			Self::Ellipse => "VectorEllipseTool",
			_ => "",
		})
		.into()
	}

	pub fn tool_type(&self) -> ToolType {
		match self {
			Self::Line => ToolType::Line,
			Self::Rectangle => ToolType::Rectangle,
			Self::Ellipse => ToolType::Ellipse,
			_ => ToolType::Shape,
		}
	}
}

pub type ShapeToolModifierKey = [Key; 3];

/// Whether an odd-sided polygon or star being drawn is flipped to point down, which it is when dragged upward. It's flipped by negating its radius.
pub fn drawn_flipped(sides: u32, viewport_drag_start: DVec2, pointer: DVec2) -> bool {
	sides % 2 == 1 && pointer.y < viewport_drag_start.y
}

/// The number of sides and the two radii of a Star node.
pub fn star_parameters(parameters: &ProtoNodeParameters) -> Option<(u32, f64, f64)> {
	use graphene_std::vector::generator_nodes::star::*;

	let (Some(&TaggedValue::Integer(sides)), Some(&TaggedValue::Number(radius_1)), Some(&TaggedValue::Number(radius_2))) =
		(parameters.value(SidesInput), parameters.value(Radius1Input), parameters.value(Radius2Input))
	else {
		return None;
	};

	Some((sides.max(0) as u32, radius_1, radius_2))
}

/// Extract the node input values of Star.
/// Returns an option of (sides, radius1, radius2).
pub fn extract_star_parameters(layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler) -> Option<(u32, f64, f64)> {
	star_parameters(&NodeGraphLayer::new(layer?, &document.network_interface).find_node_parameters(graphene_std::vector::generator_nodes::star::IDENTIFIER)?)
}

/// The number of sides and the radius of a Regular Polygon node.
pub fn polygon_parameters(parameters: &ProtoNodeParameters) -> Option<(u32, f64)> {
	use graphene_std::vector::generator_nodes::regular_polygon::*;

	let (Some(&TaggedValue::Integer(sides)), Some(&TaggedValue::Number(radius))) = (parameters.value(SidesInput), parameters.value(RadiusInput)) else {
		return None;
	};

	Some((sides.max(0) as u32, radius))
}

/// Extract the node input values of Polygon.
/// Returns an option of (sides, radius).
pub fn extract_polygon_parameters(layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler) -> Option<(u32, f64)> {
	polygon_parameters(&NodeGraphLayer::new(layer?, &document.network_interface).find_node_parameters(graphene_std::vector::generator_nodes::regular_polygon::IDENTIFIER)?)
}

/// The radius, start angle, sweep angle, and type of an Arc node.
pub fn arc_parameters(parameters: &ProtoNodeParameters) -> Option<(f64, f64, f64, ArcType)> {
	use graphene_std::vector::generator_nodes::arc::*;

	let (Some(&TaggedValue::Number(radius)), Some(&TaggedValue::Number(start_angle)), Some(&TaggedValue::Number(sweep_angle)), Some(&TaggedValue::ArcType(arc_type))) = (
		parameters.value(RadiusInput),
		parameters.value(StartAngleInput),
		parameters.value(SweepAngleInput),
		parameters.value(ArcTypeInput),
	) else {
		return None;
	};

	Some((radius, start_angle, sweep_angle, arc_type))
}

/// Extract the node input values of an arc.
/// Returns an option of (radius, start angle, sweep angle, arc type).
pub fn extract_arc_parameters(layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler) -> Option<(f64, f64, f64, ArcType)> {
	arc_parameters(&NodeGraphLayer::new(layer?, &document.network_interface).find_node_parameters(graphene_std::vector::generator_nodes::arc::IDENTIFIER)?)
}

/// The spiral type, start angle, inner radius, outer radius, turns, and angle resolution of a Spiral node.
pub fn spiral_parameters(parameters: &ProtoNodeParameters) -> Option<(SpiralType, f64, f64, f64, f64, f64)> {
	use graphene_std::vector::generator_nodes::spiral::*;

	let (
		Some(&TaggedValue::SpiralType(spiral_type)),
		Some(&TaggedValue::Number(start_angle)),
		Some(&TaggedValue::Number(inner_radius)),
		Some(&TaggedValue::Number(outer_radius)),
		Some(&TaggedValue::Number(turns)),
		Some(&TaggedValue::Number(angle_resolution)),
	) = (
		parameters.value(SpiralTypeInput),
		parameters.value(StartAngleInput),
		parameters.value(InnerRadiusInput),
		parameters.value(OuterRadiusInput),
		parameters.value(TurnsInput),
		parameters.value(AngularResolutionInput),
	)
	else {
		return None;
	};

	Some((spiral_type, start_angle, inner_radius, outer_radius, turns, angle_resolution))
}

/// Extract the node input values of spiral.
/// Returns an option of (spiral type, start angle, inner radius, outer radius, turns, angle resolution).
pub fn extract_spiral_parameters(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> Option<(SpiralType, f64, f64, f64, f64, f64)> {
	spiral_parameters(&NodeGraphLayer::new(layer, &document.network_interface).find_node_parameters(graphene_std::vector::generator_nodes::spiral::IDENTIFIER)?)
}

/// The proportions that a Heart node shapes it by.
pub fn heart_parameters(parameters: &ProtoNodeParameters) -> Option<HeartProportions> {
	use graphene_std::vector::generator_nodes::heart::*;

	let (
		Some(&TaggedValue::Number(cleft_depth)),
		Some(&TaggedValue::Number(cleft_sharpness)),
		Some(&TaggedValue::Number(lobe_lean)),
		Some(&TaggedValue::Number(widest_point)),
		Some(&TaggedValue::Number(side_fullness)),
		Some(&TaggedValue::Number(tip_angle)),
	) = (
		parameters.value(CleftDepthInput),
		parameters.value(CleftSharpnessInput),
		parameters.value(LobeLeanInput),
		parameters.value(WidestPointInput),
		parameters.value(SideFullnessInput),
		parameters.value(TipAngleInput),
	)
	else {
		return None;
	};

	Some(HeartProportions {
		cleft_depth: cleft_depth / 100.,
		cleft_sharpness: cleft_sharpness / 100.,
		lobe_lean: lobe_lean / 100.,
		widest_point: widest_point / 100.,
		side_fullness: side_fullness / 100.,
		tip_angle: tip_angle.to_radians(),
	})
}

/// Extract the node input values of Heart, as the proportions they shape it by.
pub fn extract_heart_parameters(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> Option<HeartProportions> {
	heart_parameters(&NodeGraphLayer::new(layer, &document.network_interface).find_node_parameters(graphene_std::vector::generator_nodes::heart::IDENTIFIER)?)
}

pub fn arc_end_points_ignore_layer(radius: f64, start_angle: f64, sweep_angle: f64, viewport: Option<DAffine2>) -> Option<(DVec2, DVec2)> {
	let end_angle = start_angle.to_radians() + sweep_angle.to_radians();

	let start_point = radius * DVec2::from_angle(start_angle.to_radians());
	let end_point = radius * DVec2::from_angle(end_angle);

	if let Some(transform) = viewport {
		return Some((transform.transform_point2(start_point), transform.transform_point2(end_point)));
	}

	Some((start_point, end_point))
}

/// How far the pointer must move on screen to turn its angle about a layer's center, in the layer's own space, by a radian.
/// On a layer scaled evenly, that is its distance from the center.
pub fn pointer_travel_per_radian(layer_to_viewport: DAffine2, pointer: DVec2) -> f64 {
	let from_center = pointer - layer_to_viewport.translation;
	let determinant = layer_to_viewport.matrix2.determinant();
	if determinant == 0. {
		return f64::NAN;
	}

	let in_layer = layer_to_viewport.matrix2.inverse() * from_center;
	in_layer.length_squared() * determinant.abs() / from_center.length()
}

/// The radius of a Circle node.
pub fn circle_radius(parameters: &ProtoNodeParameters) -> Option<f64> {
	let Some(&TaggedValue::Number(radius)) = parameters.value(graphene_std::vector::generator_nodes::circle::RadiusInput) else {
		return None;
	};

	Some(radius)
}

/// Extract the node input values of Circle.
/// Returns an option of (radius).
pub fn extract_circle_radius(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> Option<f64> {
	circle_radius(&NodeGraphLayer::new(layer, &document.network_interface).find_node_parameters(graphene_std::vector::generator_nodes::circle::IDENTIFIER)?)
}

/// The vertices of a regular polygon as offsets from its center in units of its radius, placed as [`regular_polygon_bezpath`] places them, up to the most that snap.
pub fn regular_polygon_points(sides: u32) -> Vec<DVec2> {
	let sides = sides.max(3);
	let angle_increment = TAU / (sides as f64);
	(0..sides)
		.take(MAX_SNAPPING_SHAPE_POINTS)
		.map(|i| DVec2::from_angle((i as f64) * angle_increment - FRAC_PI_2))
		.collect()
}

/// The points of a star as offsets from its center in units of its outer radius, placed as [`star_polygon_bezpath`] places them, up to the most that snap.
pub fn star_points(sides: u32, inner_radius: f64) -> Vec<DVec2> {
	let sides = sides.max(2);
	let angle_increment = 0.5 * TAU / (sides as f64);
	let point = |i: u32| {
		let radius = if i.is_multiple_of(2) { 1. } else { inner_radius };
		radius * DVec2::from_angle((i as f64) * angle_increment - FRAC_PI_2)
	};
	(0..sides * 2).take(MAX_SNAPPING_SHAPE_POINTS).map(point).collect()
}

pub fn format_rounded(value: f64, precision: usize) -> String {
	if value.is_infinite() {
		return format_f64(value);
	}

	// Denoised values within floating point noise of zero (including -0) display as unsigned zero, unless the precision is fine enough to display them
	let value = round_away_float_noise(value);
	let value = if value.abs() < f64::min(1e-12, 0.5 * 10_f64.powi(-(precision as i32))) { 0. } else { value };
	let formatted = format!("{value:.precision$}");

	// Trailing zeros are trimmed only when the display is exact, so a truncated value keeps its decimal places (like "0.00" or "3.10") to indicate the truncation
	if formatted.parse::<f64>() == Ok(value) {
		formatted.trim_end_matches('0').trim_end_matches('.').to_string()
	} else {
		formatted
	}
}

pub fn calculate_arc_text_transform(angle: f64, offset_angle: f64, center: DVec2, width: f64) -> DAffine2 {
	let text_angle_on_unit_circle = DVec2::from_angle((angle.to_radians() % TAU) / 2. + offset_angle);
	let text_texture_position = DVec2::new(
		(ARC_SWEEP_GIZMO_RADIUS + 4. + width) * text_angle_on_unit_circle.x,
		(ARC_SWEEP_GIZMO_RADIUS + ARC_SWEEP_GIZMO_TEXT_HEIGHT) * text_angle_on_unit_circle.y,
	);
	DAffine2::from_translation(text_texture_position + center)
}

/// The lattice, spacing, columns, rows, and angles of a Grid node.
pub fn grid_parameters(parameters: &ProtoNodeParameters) -> Option<(GridType, DVec2, u32, u32, DVec2)> {
	use graphene_std::vector::generator_nodes::grid::*;

	let (Some(&TaggedValue::GridType(grid_type)), Some(&TaggedValue::DVec2(spacing)), Some(&TaggedValue::Integer(columns)), Some(&TaggedValue::Integer(rows)), Some(&TaggedValue::DVec2(angles))) = (
		parameters.value(LatticeInput),
		parameters.value(SpacingInput),
		parameters.value(ColumnsInput),
		parameters.value(RowsInput),
		parameters.value(AnglesInput),
	) else {
		return None;
	};

	Some((grid_type, spacing, columns.max(0) as u32, rows.max(0) as u32, angles))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn format_rounded_trims_trailing_zeros_when_exact() {
		assert_eq!(format_rounded(0.25, 2), "0.25");
		assert_eq!(format_rounded(3.1, 2), "3.1");
		assert_eq!(format_rounded(45., 2), "45");
	}

	#[test]
	fn format_rounded_keeps_decimal_places_when_truncated() {
		assert_eq!(format_rounded(0.0003, 2), "0.00");
		assert_eq!(format_rounded(-0.0003, 2), "-0.00");
		assert_eq!(format_rounded(0.0003, 3), "0.000");
		assert_eq!(format_rounded(3.10001, 2), "3.10");
		assert_eq!(format_rounded(45.001, 2), "45.00");
		assert_eq!(format_rounded(std::f64::consts::PI, 2), "3.14");
	}

	#[test]
	fn format_rounded_denoises_before_judging_exactness() {
		assert_eq!(format_rounded(29.999999999999996, 2), "30");
		assert_eq!(format_rounded(45.00000000000001, 2), "45");
	}

	#[test]
	fn format_rounded_spells_infinity_as_the_symbol() {
		assert_eq!(format_rounded(f64::INFINITY, 2), "∞");
		assert_eq!(format_rounded(f64::NEG_INFINITY, 2), "-∞");
	}

	#[test]
	fn format_rounded_shows_true_and_noise_zeros_plainly() {
		assert_eq!(format_rounded(0., 2), "0");
		assert_eq!(format_rounded(-0., 2), "0");
		assert_eq!(format_rounded(1e-15, 2), "0");
		assert_eq!(format_rounded(-1e-15, 2), "0");
	}

	#[test]
	fn format_rounded_keeps_tiny_values_at_displayable_precision() {
		assert_eq!(format_rounded(5e-13, 20), "0.0000000000005");
		assert_eq!(format_rounded(-5e-13, 20), "-0.0000000000005");
		assert_eq!(format_rounded(0., 20), "0");
		assert_eq!(format_rounded(-0., 20), "0");
	}
}
