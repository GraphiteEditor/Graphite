// The envelope warp's pass, drawing the fringe past its square's sides and corners, then each cell of its tessellated patch as two triangles over those before,
// from clear, matching the CPU's `EnvelopeRasterizer`.
// Its square lies in `taps[0..5]`, then from `ENVELOPE_TAPS` its patch's control points in texels, how far its edge fades across its sides and which sides it reaches, and where its parameters read the content (see `envelope_taps`).

// Matching `ENVELOPE_POLISH_STEPS`
const ENVELOPE_POLISH_STEPS: i32 = 2;

// Matching `ENVELOPE_NEAREST_STEPS`
const ENVELOPE_NEAREST_STEPS: i32 = 3;

// Matching `ENVELOPE_MITER_LIMIT`
const ENVELOPE_MITER_LIMIT: f32 = 2.;

// Matching `ENVELOPE_FRINGE_PIXELS`
const ENVELOPE_FRINGE_TEXELS: f32 = 2. * ENVELOPE_MITER_LIMIT;

// Matching `TESSELLATION_TAPS`
const ENVELOPE_TAPS: u32 = 5u;

struct EnvelopeVertex {
	@builtin(position) position: vec4<f32>,
	@location(0) st: vec2<f32>,
	// What the triangle draws (see the CPU's `EnvelopeFragment`): 0 within the square, 1 to 4 past its left, right, top, or bottom side, and 5 to 8 past its top left, top right, bottom left, or bottom right corner
	@location(1) @interpolate(flat) fragment: u32,
}

// The patch's control point in `row` and `column`, in the texels
fn envelope_control(row: u32, column: u32) -> vec2<f32> {
	let index = row * 4u + column;
	let tap = parameters.taps[ENVELOPE_TAPS + index / 2u];
	return select(tap.xy, tap.zw, index % 2u == 1u);
}

// The four cubic Bernstein polynomials at `t` and their slopes, continuing past 0 and 1 along their tangents there, matching the CPU's `extended_bases`
struct EnvelopeBases {
	values: vec4<f32>,
	slopes: vec4<f32>,
}

fn envelope_bases(t: f32) -> EnvelopeBases {
	if t < 0. {
		return EnvelopeBases(vec4<f32>(1. - 3. * t, 3. * t, 0., 0.), vec4<f32>(-3., 3., 0., 0.));
	}
	if t > 1. {
		let past = t - 1.;
		return EnvelopeBases(vec4<f32>(0., 0., -3. * past, 1. + 3. * past), vec4<f32>(0., 0., -3., 3.));
	}
	let rest = 1. - t;
	return EnvelopeBases(
		vec4<f32>(rest * rest * rest, 3. * t * rest * rest, 3. * t * t * rest, t * t * t),
		vec4<f32>(-3. * rest * rest, 3. * rest * rest - 6. * t * rest, 6. * t * rest - 3. * t * t, 3. * t * t),
	);
}

// Where the patch carries the parameters `st` in the texels, and how fast that moves along s and t, matching the CPU's `EnvelopeMesh::point_and_tangents`
struct EnvelopePoint {
	point: vec2<f32>,
	along_s: vec2<f32>,
	along_t: vec2<f32>,
}

fn envelope_point(st: vec2<f32>) -> EnvelopePoint {
	let across = envelope_bases(st.x);
	let down = envelope_bases(st.y);

	var result = EnvelopePoint(vec2<f32>(0.), vec2<f32>(0.), vec2<f32>(0.));
	for (var row = 0u; row < 4u; row++) {
		for (var column = 0u; column < 4u; column++) {
			let control = envelope_control(row, column);
			result.point += control * (down.values[row] * across.values[column]);
			result.along_s += control * (down.values[row] * across.slopes[column]);
			result.along_t += control * (down.slopes[row] * across.values[column]);
		}
	}
	return result;
}

// The point at `t` of the cubic Bezier curve with control points `a` to `d`, and its first and second derivatives there, matching the CPU's `cubic_at`
struct EnvelopeCubic {
	point: vec2<f32>,
	first: vec2<f32>,
	second: vec2<f32>,
}

fn envelope_cubic(a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, d: vec2<f32>, t: f32) -> EnvelopeCubic {
	let rest = 1. - t;
	return EnvelopeCubic(
		a * (rest * rest * rest) + b * (3. * t * rest * rest) + c * (3. * t * t * rest) + d * (t * t * t),
		(b - a) * (3. * rest * rest) + (c - b) * (6. * t * rest) + (d - c) * (3. * t * t),
		(c - b * 2. + a) * (6. * rest) + (d - c * 2. + b) * (6. * t),
	);
}

// Control point `index` of the curve the patch bends `side` (0 to 3, left, right, top, and bottom) into, along it, matching the CPU's `EnvelopeTessellation::side_curves`
fn envelope_side_control(side: u32, index: u32) -> vec2<f32> {
	let row = select(index, select(0u, 3u, side == 3u), side >= 2u);
	let column = select(select(0u, 3u, side == 1u), index, side >= 2u);
	return envelope_control(row, column);
}

// Control point `index` of the cubic of the patch's tangent across `side`, heading into the square
fn envelope_across_control(side: u32, index: u32) -> vec2<f32> {
	let row = select(index, select(1u, 2u, side == 3u), side >= 2u);
	let column = select(select(1u, 2u, side == 1u), index, side >= 2u);
	return 3. * (envelope_control(row, column) - envelope_side_control(side, index));
}

fn envelope_side_curve(side: u32, t: f32) -> EnvelopeCubic {
	return envelope_cubic(envelope_side_control(side, 0u), envelope_side_control(side, 1u), envelope_side_control(side, 2u), envelope_side_control(side, 3u), t);
}

fn envelope_side_across(side: u32, t: f32) -> vec2<f32> {
	return envelope_cubic(envelope_across_control(side, 0u), envelope_across_control(side, 1u), envelope_across_control(side, 2u), envelope_across_control(side, 3u), t).point;
}

// How fast the square's local coordinate measured across `side` changes in the texels
fn envelope_side_gradient_length(side: u32) -> f32 {
	let texels_to_local = frame_parameters().texels_to_local;
	return length(select(vec2<f32>(texels_to_local[0].x, texels_to_local[1].x), vec2<f32>(texels_to_local[0].y, texels_to_local[1].y), side >= 2u));
}

// The unit normal of `side`'s curve where its tangent is `tangent`, facing into the square as the patch carries it, matching the CPU's `EnvelopeTessellation::side_normal`
fn envelope_side_normal(side: u32, tangent: vec2<f32>) -> vec2<f32> {
	let handedness = select(-1., 1., side == 1u || side == 2u);
	return vec2<f32>(-tangent.y, tangent.x) / max(length(tangent), 1e-30) * (handedness * parameters.values.x);
}

// Whether the fringe past `side` is drawn, where the patch reaches it
fn envelope_has_side(side: u32) -> bool {
	return ((u32(parameters.taps[ENVELOPE_TAPS + 8u].z) >> side) & 1u) == 1u;
}

// How far the edge fades each way across `side`, in the texels square to it
fn envelope_fringe(side: u32) -> f32 {
	return select(parameters.taps[ENVELOPE_TAPS + 8u].x, parameters.taps[ENVELOPE_TAPS + 8u].y, side >= 2u);
}

// How far the fringe past `side` reaches from its point at the parameter `along` it, in the texels, matching the CPU's `EnvelopeTessellation::outward`
fn envelope_outward(side: u32, along: f32) -> vec2<f32> {
	return -envelope_side_normal(side, envelope_side_curve(side, along).first) * 2. * envelope_fringe(side);
}

// How far the fringe reaches past the square's corner `corner`, past its left or right side (`xy`) and past its top or bottom one (`zw`), in the texels,
// matching the CPU's `EnvelopeTessellation::corner_outward`
fn envelope_corner_outward(corner: u32) -> vec4<f32> {
	let side_x = corner % 2u;
	let side_y = 2u + corner / 2u;
	let end_x = f32(corner / 2u);
	let end_y = f32(corner % 2u);
	let reach_x = 2. * envelope_fringe(side_x);
	let reach_y = 2. * envelope_fringe(side_y);

	// Each side's normal at the corner, and its tangent heading from the corner along it
	let tangent_x = envelope_side_curve(side_x, end_x).first;
	let tangent_y = envelope_side_curve(side_y, end_y).first;
	let normal_x = envelope_side_normal(side_x, tangent_x);
	let normal_y = envelope_side_normal(side_y, tangent_y);
	let heading_x = tangent_x * (1. - 2. * end_x) / max(length(tangent_x), 1e-30);
	let heading_y = tangent_y * (1. - 2. * end_y) / max(length(tangent_y), 1e-30);
	let sine_x = dot(normal_x, heading_y);
	let sine_y = dot(normal_y, heading_x);

	// The square's own corners, as sharp as its axes are slanted in the texels
	let texels_to_local = frame_parameters().texels_to_local;
	let determinant = texels_to_local[0].x * texels_to_local[1].y - texels_to_local[1].x * texels_to_local[0].y;
	let square_sine = abs(determinant) / (envelope_side_gradient_length(0u) * envelope_side_gradient_length(2u));

	if sine_x * ENVELOPE_MITER_LIMIT >= square_sine && sine_y * ENVELOPE_MITER_LIMIT >= square_sine {
		return vec4<f32>(-heading_y * (reach_x / sine_x), -heading_x * (reach_y / sine_y));
	}
	return vec4<f32>(-normal_x * reach_x, -normal_y * reach_y);
}

// How much of the texel at `texel_center` lies inside the curve the patch bends `side` into, along the side's axis, and the parameter along the side where it's nearest,
// matching the CPU's `EnvelopeTessellation::side_coverage`
struct EnvelopeSideCoverage {
	coverage: f32,
	along: f32,
}

fn envelope_side_coverage(side: u32, seed: f32, texel_center: vec2<f32>) -> EnvelopeSideCoverage {
	var along = clamp(seed, 0., 1.);
	var nearest = EnvelopeCubic(vec2<f32>(0.), vec2<f32>(0.), vec2<f32>(0.));
	var nearest_along = along;
	var nearest_distance = 3.4e38;
	for (var step = 0; step <= ENVELOPE_NEAREST_STEPS; step++) {
		let curve = envelope_side_curve(side, along);
		let offset = curve.point - texel_center;
		if dot(offset, offset) < nearest_distance {
			nearest = curve;
			nearest_along = along;
			nearest_distance = dot(offset, offset);
		}
		if step == ENVELOPE_NEAREST_STEPS {
			break;
		}

		let slope = dot(offset, curve.first);
		let curvature = dot(curve.first, curve.first) + dot(offset, curve.second);
		let change = select(slope / max(dot(curve.first, curve.first), 1.17549435e-38), slope / curvature, curvature > 0.);
		along = clamp(along - change, 0., 1.);
	}

	// Farther from the nearest point found than the fringe reaches past it, the texel lies far within, or the search landed on a far part of the curve facing elsewhere, so it isn't faded
	if nearest_distance > ENVELOPE_FRINGE_TEXELS * ENVELOPE_FRINGE_TEXELS {
		return EnvelopeSideCoverage(1., nearest_along);
	}
	let distance = dot(envelope_side_normal(side, nearest.first), texel_center - nearest.point) * envelope_side_gradient_length(side);
	let half_fade = select(parameters.taps[4].x, parameters.taps[4].y, side >= 2u);
	return EnvelopeSideCoverage(clamp(0.5 + distance / (2. * half_fade), 0., 1.), nearest_along);
}

// Control point `index` of the patch's line through the parameters level with `along` across a side on the square's `down` axis or across it, from its Bernstein `bases` there
fn envelope_line_control(down: bool, index: u32, bases: vec4<f32>) -> vec2<f32> {
	var point = vec2<f32>(0.);
	for (var other = 0u; other < 4u; other++) {
		point += select(envelope_control(other, index), envelope_control(index, other), down) * bases[other];
	}
	return point;
}

// Whether the sheet heads into the square from `side` and runs out to the parameters `st` across it without folding back, matching the CPU's `EnvelopeTessellation::unfolded_from_side`
fn envelope_unfolded_from_side(side: u32, st: vec2<f32>) -> bool {
	let down = side >= 2u;
	let along = clamp(select(st.y, st.x, down), 0., 1.);
	let curve = envelope_side_curve(side, along);
	let across = envelope_side_across(side, along);
	let normal = envelope_side_normal(side, curve.first);
	if dot(across, normal) <= 0. {
		return false;
	}

	// The patch's line through the parameters, across the side
	let rest = 1. - along;
	let bases = vec4<f32>(rest * rest * rest, 3. * along * rest * rest, 3. * along * along * rest, along * along * along);
	let line = array<vec2<f32>, 4>(envelope_line_control(down, 0u, bases), envelope_line_control(down, 1u, bases), envelope_line_control(down, 2u, bases), envelope_line_control(down, 3u, bases));

	// Its speed away from the side's curve from the side to the parameters, heading into the square
	let start = select(0., 1., side % 2u == 1u);
	let end = clamp(select(st.x, st.y, down), 0., 1.);
	let heading = select(1., -1., side % 2u == 1u);
	let at_start = envelope_cubic(line[0], line[1], line[2], line[3], start);
	let at_end = envelope_cubic(line[0], line[1], line[2], line[3], end);
	let start_speed = heading * dot(normal, at_start.first);
	let end_speed = heading * dot(normal, at_end.first);
	let middle = start_speed + (end - start) / 2. * heading * dot(normal, at_start.second);
	return start_speed > 0. && end_speed > 0. && (middle > 0. || start_speed * end_speed > middle * middle);
}

// Where the parameters (s, t) read the content, in the texels
fn envelope_source_to_texels() -> mat3x2<f32> {
	return mat3x2<f32>(parameters.taps[ENVELOPE_TAPS + 9u].xy, parameters.taps[ENVELOPE_TAPS + 9u].zw, parameters.taps[ENVELOPE_TAPS + 10u].xy);
}

// The nearer side to the parameters `st` on the square's `axis` (0 across, 1 down)
fn envelope_nearer_side(axis: u32, st: vec2<f32>) -> u32 {
	let local = transform_point(frame_parameters().texels_to_local, transform_point(envelope_source_to_texels(), st));
	return 2u * axis + select(0u, 1u, select(local.x, local.y, axis == 1u) > 0.);
}

// How much of the texel at `texel_center` the sheet beside `side` covers along its axis, where the fringe there is drawn, from the parameter `along` the side
fn envelope_from_side(side: u32, along: f32, texel_center: vec2<f32>) -> f32 {
	if !envelope_has_side(side) {
		return 1.;
	}
	return envelope_side_coverage(side, along, texel_center).coverage;
}

// How much of the texel at `texel_center` a fragment within the square covers along `axis`, from its polished parameters `st`
fn envelope_within_coverage(axis: u32, st: vec2<f32>, texel_center: vec2<f32>) -> f32 {
	let side = envelope_nearer_side(axis, st);
	if !envelope_has_side(side) {
		return 1.;
	}

	// Far past the side's curve, the sheet covers the texel along its axis, as it does where it folds back over the side from deeper within the square
	let a = envelope_side_control(side, 0u);
	let b = envelope_side_control(side, 1u);
	let c = envelope_side_control(side, 2u);
	let d = envelope_side_control(side, 3u);
	let reach = envelope_fringe(side);
	let far = any(texel_center < min(min(a, b), min(c, d)) - reach) || any(texel_center > max(max(a, b), max(c, d)) + reach);
	if far || !envelope_unfolded_from_side(side, st) {
		return 1.;
	}
	return envelope_side_coverage(side, select(st.y, st.x, axis == 1u), texel_center).coverage;
}

// What a fragment of the triangles shows at the texel at `texel_center`, from the parameters `st` it interpolates there (polished within the square), matching the CPU's `EnvelopeTessellation::shade`
struct EnvelopeShade {
	coverage: f32,
	read: vec2<f32>,
}

fn envelope_shade(fragment: u32, st: vec2<f32>, texel_center: vec2<f32>) -> EnvelopeShade {
	if fragment == 0u {
		return EnvelopeShade(envelope_within_coverage(0u, st, texel_center) * envelope_within_coverage(1u, st, texel_center), st);
	}
	if fragment <= 4u {
		let side = fragment - 1u;
		let down = side >= 2u;
		let nearest = envelope_side_coverage(side, select(st.y, st.x, down), texel_center);
		let position = f32(side % 2u);
		let read = select(vec2<f32>(position, nearest.along), vec2<f32>(nearest.along, position), down);
		let other_axis = select(1u, 0u, down);
		return EnvelopeShade(nearest.coverage * envelope_from_side(envelope_nearer_side(other_axis, read), position, texel_center), read);
	}
	let corner = fragment - 5u;
	let read = vec2<f32>(f32(corner % 2u), f32(corner / 2u));
	return EnvelopeShade(envelope_from_side(corner % 2u, read.y, texel_center) * envelope_from_side(2u + corner / 2u, read.x, texel_center), read);
}

// The parameters of the grid's corner `index` (its column and row)
fn envelope_grid_parameters(index: vec2<u32>) -> vec2<f32> {
	return vec2<f32>(index) / parameters.taps[ENVELOPE_TAPS + 10u].zw;
}

// The corner (0 to 3) of a fringe's quad that the vertex `index` among its six takes, as its two triangles take its corners 0, 1, 2, then 0, 2, 3
fn envelope_quad_corner(index: u32) -> u32 {
	return select(select(index, 0u, index == 3u), select(2u, 3u, index == 5u), index >= 4u);
}

// The grid's index of corner `corner` (0 to 5) of the `cell`, as its two triangles take its top left, top right, and bottom right corners, then its top left, bottom right, and bottom left
fn envelope_cell_corner(cell: vec2<u32>, corner: u32) -> vec2<u32> {
	return cell + vec2<u32>(select(0u, 1u, corner == 1u || corner == 2u || corner == 4u), select(0u, 1u, corner == 2u || corner == 4u || corner == 5u));
}

// The fringe's quads along the left, right, top, and bottom sides, then past the corners where both sides meet, then each cell's two triangles, cell by cell across each row and row by row down,
// matching the CPU's `EnvelopeRasterizer`. The first instance draws the fringe and the triangles wound as the square is (`values.x` its orientation's sign), and the second draws those turned over, on top.
@vertex
fn envelope_vertex(@builtin(vertex_index) index: u32, @builtin(instance_index) instance: u32) -> EnvelopeVertex {
	let cells = vec2<u32>(parameters.taps[ENVELOPE_TAPS + 10u].zw);
	let fringe_vertices = 12u * (cells.x + cells.y);
	let corner_vertices = 24u;

	var grid_index = vec2<u32>(0u);
	var offset = vec2<f32>(0.);
	var fragment = 0u;
	var shown = true;
	if index < fringe_vertices {
		// A side's quad, with its inner edge on the side and its outer edge past it
		let left_and_right = 6u * cells.y;
		var side = 0u;
		var within = index;
		if within >= 2u * left_and_right {
			within -= 2u * left_and_right;
			side = 2u + within / (6u * cells.x);
			within = within % (6u * cells.x);
		} else {
			side = within / left_and_right;
			within = within % left_and_right;
		}
		let quad_corner = envelope_quad_corner(within % 6u);
		let along = within / 6u + select(0u, 1u, quad_corner == 1u || quad_corner == 2u);
		let position = select(0u, select(cells.x, cells.y, side >= 2u), side % 2u == 1u);
		grid_index = select(vec2<u32>(position, along), vec2<u32>(along, position), side >= 2u);
		if quad_corner >= 2u {
			// At a corner where the other side's fringe meets it, it reaches as far as the corner's quad does
			let last = select(cells.y, cells.x, side >= 2u);
			let end = select(0u, 1u, along == last);
			let other = select(2u + end, end, side >= 2u);
			if (along == 0u || along == last) && envelope_has_side(other) {
				let reach = envelope_corner_outward(select(side + 2u * end, end + 2u * (side % 2u), side >= 2u));
				offset = select(reach.xy, reach.zw, side >= 2u);
			} else {
				let parameters_along = envelope_grid_parameters(grid_index);
				offset = envelope_outward(side, select(parameters_along.y, parameters_along.x, side >= 2u));
			}
		}
		fragment = 1u + side;
		shown = envelope_has_side(side) && instance == 0u;
	} else if index < fringe_vertices + corner_vertices {
		// A corner's quad, reaching past it as far as the fringes of its sides
		let within = index - fringe_vertices;
		let corner = within / 6u;
		let quad_corner = envelope_quad_corner(within % 6u);
		grid_index = vec2<u32>((corner % 2u) * cells.x, (corner / 2u) * cells.y);
		let reach = envelope_corner_outward(corner);
		if quad_corner == 1u || quad_corner == 2u {
			offset += reach.xy;
		}
		if quad_corner >= 2u {
			offset += reach.zw;
		}
		fragment = 5u + corner;
		shown = envelope_has_side(corner % 2u) && envelope_has_side(2u + corner / 2u) && instance == 0u;
	} else {
		// A cell's corner, drawn in the instance for its triangle's winding
		let within = index - fringe_vertices - corner_vertices;
		let cell = vec2<u32>((within / 6u) % cells.x, (within / 6u) / cells.x);
		let corner = within % 6u;
		let first = corner - corner % 3u;
		let a = envelope_point(envelope_grid_parameters(envelope_cell_corner(cell, first))).point;
		let b = envelope_point(envelope_grid_parameters(envelope_cell_corner(cell, first + 1u))).point;
		let c = envelope_point(envelope_grid_parameters(envelope_cell_corner(cell, first + 2u))).point;
		let reversed = ((b - a).x * (c - a).y - (b - a).y * (c - a).x) * parameters.values.x < 0.;
		grid_index = envelope_cell_corner(cell, corner);
		shown = reversed == (instance == 1u);
	}

	let st = envelope_grid_parameters(grid_index);
	if !shown {
		return EnvelopeVertex(vec4<f32>(-2., -2., 0., 1.), st, fragment);
	}
	let texel = envelope_point(st).point + offset;
	return EnvelopeVertex(vec4<f32>(texel * parameters.target_to_uv * vec2<f32>(2., -2.) + vec2<f32>(-1., 1.), 0., 1.), st, fragment);
}

// The parameters the patch carries onto the texel center `goal`, polished by Newton's method from the `seed` its triangle interpolates, matching the CPU's `EnvelopeTessellation::polished`
fn envelope_polished(seed: vec2<f32>, goal: vec2<f32>) -> vec2<f32> {
	let cell = 1. / parameters.taps[ENVELOPE_TAPS + 10u].zw;

	var st = seed;
	var seed_distance = 0.;
	for (var polish = 0; polish < ENVELOPE_POLISH_STEPS; polish++) {
		let at = envelope_point(st);
		let residual = at.point - goal;
		if polish == 0 {
			seed_distance = length(residual);
		}

		let determinant = at.along_s.x * at.along_t.y - at.along_s.y * at.along_t.x;
		if abs(determinant) <= 1e-6 * length(at.along_s) * length(at.along_t) {
			break;
		}
		let step = vec2<f32>(residual.x * at.along_t.y - residual.y * at.along_t.x, at.along_s.x * residual.y - at.along_s.y * residual.x) / determinant;
		if any(abs(step) > cell) {
			return seed;
		}
		st -= step;
	}

	let distance = length(envelope_point(st).point - goal);
	if distance <= 0.5 && distance <= seed_distance {
		return st;
	}
	return seed;
}

// Each texel of a triangle shows the content its fragment reads (polished onto the patch within the square), faded by how much of the texel the warped square covers, which blending paints over what's beneath
@fragment
fn envelope_warp(vertex: EnvelopeVertex) -> @location(0) vec4<f32> {
	var st = vertex.st;
	if vertex.fragment == 0u {
		st = envelope_polished(vertex.st, vertex.position.xy);
	}
	let shade = envelope_shade(vertex.fragment, st, vertex.position.xy);
	if shade.coverage <= 0. {
		return vec4<f32>(0.);
	}
	return sample_bilinear_within(frame_parameters(), transform_point(envelope_source_to_texels(), shade.read), parameters.taps[4].zw) * shade.coverage;
}
