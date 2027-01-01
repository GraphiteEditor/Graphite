use crate::geometry::{WireEnd, is_thick_wire};
use crate::metrics::GRID_SIZE;
use glam::DVec2;
use graphene_std::vector::misc::dvec2_to_point;
use vello_gpu::kurbo::{BezPath, ParamCurve, Vec2};

pub fn route(ends: [WireEnd; 2]) -> BezPath {
	let [output_position, input_position] = ends.map(|end| end.position);
	let [vertical_out, vertical_in] = ends.map(|end| end.vertical);

	let (output_position, input_position) = if is_thick_wire(ends) {
		if thick_wire_spans_single_cell(output_position, input_position) {
			return BezPath::new();
		}
		let trim = 3. * (input_position.y - output_position.y).signum();
		(output_position + DVec2::new(0., trim), input_position - DVec2::new(0., trim))
	} else {
		(output_position, input_position)
	};

	let horizontal_gap = (output_position.x - input_position.x).abs();
	let vertical_gap = (output_position.y - input_position.y).abs();

	let curve_length = GRID_SIZE;
	let curve_falloff_rate = curve_length * std::f64::consts::TAU;

	let horizontal_curve_amount = -(2_f64.powf((-10. * horizontal_gap) / curve_falloff_rate)) + 1.;
	let vertical_curve_amount = -(2_f64.powf((-10. * vertical_gap) / curve_falloff_rate)) + 1.;
	let horizontal_curve = horizontal_curve_amount * curve_length;
	let vertical_curve = vertical_curve_amount * curve_length;

	let locations = [
		output_position,
		DVec2::new(
			if vertical_out { output_position.x } else { output_position.x + horizontal_curve },
			if vertical_out { output_position.y - vertical_curve } else { output_position.y },
		),
		DVec2::new(
			if vertical_in { input_position.x } else { input_position.x - horizontal_curve },
			if vertical_in { input_position.y + vertical_curve } else { input_position.y },
		),
		DVec2::new(input_position.x, input_position.y),
	];

	let smoothing = 0.5;
	let delta01 = DVec2::new((locations[1].x - locations[0].x) * smoothing, (locations[1].y - locations[0].y) * smoothing);
	let delta23 = DVec2::new((locations[3].x - locations[2].x) * smoothing, (locations[3].y - locations[2].y) * smoothing);

	let mut wire = BezPath::new();
	wire.move_to(dvec2_to_point(locations[0]));
	wire.line_to(dvec2_to_point(locations[1]));
	wire.curve_to(dvec2_to_point(locations[1] + delta01), dvec2_to_point(locations[2] - delta23), dvec2_to_point(locations[2]));
	wire.line_to(dvec2_to_point(locations[3]));
	wire
}

fn thick_wire_spans_single_cell(output_position: DVec2, input_position: DVec2) -> bool {
	(output_position.x - input_position.x).abs() < 1. && (output_position.y - input_position.y).abs() <= GRID_SIZE
}

/// The center line that cleaves a thick layer-stack wire, following its path. Its ends reach past the wire (1.5px toward the
/// output connector and 2px toward the input) so the color runs through the full cleaved connector slots.
pub(crate) fn build_thick_wire_center_line(ends: [WireEnd; 2]) -> BezPath {
	let [output_position, input_position] = ends.map(|end| end.position);
	if thick_wire_spans_single_cell(output_position, input_position) {
		return BezPath::new();
	}

	let wire = route(ends);
	let (Some(start), Some(end)) = (wire.segments().next().map(|segment| segment.start()), wire.segments().last().map(|segment| segment.end())) else {
		return BezPath::new();
	};

	// The 8px wire trims 3px at each end, so the center line reaches further out to trim 1.5px and 1px instead
	let sign = (input_position.y - output_position.y).signum();
	let mut center_line = BezPath::new();
	center_line.move_to(start - Vec2::new(0., 1.5 * sign));
	center_line.line_to(start);
	for element in wire.elements().iter().skip(1) {
		center_line.push(*element);
	}
	center_line.line_to(end + Vec2::new(0., 2. * sign));
	center_line
}
