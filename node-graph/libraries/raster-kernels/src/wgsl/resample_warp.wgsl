// Matching `WARP_POLISH_STEPS` and `WARP_NEAREST_STEPS`, with more steps since each texel's search starts from the middle of a cell rather than from where a triangle interpolates it
const WARP_SOLVE_STEPS: u32 = 8u;
const WARP_NEAREST_STEPS: u32 = 4u;

// The patch's control point in texels at `row` and `column`
fn patch_point(row: u32, column: u32) -> vec2<f32> {
	return textureLoad(controls_texture, vec2<i32>(i32(row * 4u + column), 0), 0).xy;
}

// The four cubic Bernstein polynomials at `t`
fn bernstein(t: f32) -> vec4<f32> {
	let rest = 1. - t;
	return vec4<f32>(rest * rest * rest, 3. * t * rest * rest, 3. * t * t * rest, t * t * t);
}

// Their slopes at `t`
fn bernstein_slopes(t: f32) -> vec4<f32> {
	let rest = 1. - t;
	return vec4<f32>(-3. * rest * rest, 3. * rest * rest - 6. * t * rest, 6. * t * rest - 3. * t * t, 3. * t * t);
}

struct PatchPoint {
	point: vec2<f32>,
	along_s: vec2<f32>,
	along_t: vec2<f32>,
}

// Where the patch carries the parameters `st` in the texels, and how fast that moves along each parameter, matching `WarpMesh::point_and_tangents` within the unit square
fn patch_at(st: vec2<f32>) -> PatchPoint {
	let across = bernstein(st.x);
	let across_slopes = bernstein_slopes(st.x);
	let down = bernstein(st.y);
	let down_slopes = bernstein_slopes(st.y);

	var result = PatchPoint(vec2<f32>(0.), vec2<f32>(0.), vec2<f32>(0.));
	for (var row = 0u; row < 4u; row++) {
		for (var column = 0u; column < 4u; column++) {
			let point = patch_point(row, column);
			result.point += point * (down[row] * across[column]);
			result.along_s += point * (down[row] * across_slopes[column]);
			result.along_t += point * (down_slopes[row] * across[column]);
		}
	}
	return result;
}

// The control point `index` of the curve the patch bends `side` into (0 left, 1 right, 2 top, 3 bottom)
fn side_point(side: u32, index: u32) -> vec2<f32> {
	switch side {
		case 0u: {
			return patch_point(index, 0u);
		}
		case 1u: {
			return patch_point(index, 3u);
		}
		case 2u: {
			return patch_point(0u, index);
		}
		default: {
			return patch_point(3u, index);
		}
	}
}

// How far the texel centered at `texel_center` lies inside the curve of `side`, in texels along the curve's normal facing into the square where it lies nearest, searched from `seed` along it, and the parameter there.
// Matching `WarpTessellation::side_coverage`, a texel farther than the fringe reaches from the nearest point found lies far within.
fn side_distance(side: u32, seed: f32, texel_center: vec2<f32>) -> vec2<f32> {
	let points = array<vec2<f32>, 4>(side_point(side, 0u), side_point(side, 1u), side_point(side, 2u), side_point(side, 3u));

	var along = clamp(seed, 0., 1.);
	var nearest_squared = 1e30;
	var nearest_along = along;
	var nearest_point = vec2<f32>(0.);
	var nearest_tangent = vec2<f32>(0.);
	for (var iteration = 0u; iteration <= WARP_NEAREST_STEPS; iteration++) {
		let rest = 1. - along;
		let point = points[0] * (rest * rest * rest) + points[1] * (3. * along * rest * rest) + points[2] * (3. * along * along * rest) + points[3] * (along * along * along);
		let first = (points[1] - points[0]) * (3. * rest * rest) + (points[2] - points[1]) * (6. * along * rest) + (points[3] - points[2]) * (3. * along * along);
		let second = (points[2] - points[1] * 2. + points[0]) * (6. * rest) + (points[3] - points[2] * 2. + points[1]) * (6. * along);
		let offset = point - texel_center;
		if dot(offset, offset) < nearest_squared {
			nearest_squared = dot(offset, offset);
			nearest_along = along;
			nearest_point = point;
			nearest_tangent = first;
		}
		if iteration == WARP_NEAREST_STEPS {
			break;
		}

		let slope = dot(offset, first);
		let curvature = dot(first, first) + dot(offset, second);
		let change = select(slope / max(dot(first, first), 1e-12), slope / curvature, curvature > 0.);
		along = clamp(along - change, 0., 1.);
	}

	if nearest_squared > 16. {
		return vec2<f32>(1e30, nearest_along);
	}
	let handedness = select(-1., 1., side == 1u || side == 2u);
	let tangent_length = length(nearest_tangent);
	if tangent_length <= 0. {
		return vec2<f32>(1e30, nearest_along);
	}
	let normal = vec2<f32>(-nearest_tangent.y, nearest_tangent.x) / tangent_length * handedness * params().orientation;
	return vec2<f32>(dot(normal, texel_center - nearest_point), nearest_along);
}

// How much of the texel a side's curve leaves inside it, fading across a texel about the curve
fn side_coverage(distance: f32) -> f32 {
	return clamp(0.5 + distance, 0., 1.);
}

// The content within the warp's square carried through its patch (`controls`, its control points in texels over the square's parameters (s, t)), clearing all else, matching the Warp of `WarpTessellation`.
// Each texel finds the parameters the patch carries onto it by Newton's method from the middle of each of the `cells` whose bounds (in `bounds`) hold it, preferring where the patch turns over, then the last found.
// Its edge fades across a texel past each side's curve, and the content is read where `source` places the parameters, from the texels the square covers.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let texel_center = vec2<f32>(coord) + 0.5;
	if any(texel_center < vec2<f32>(parameters.hull[0], parameters.hull[1])) || any(texel_center > vec2<f32>(parameters.hull[2], parameters.hull[3])) {
		return vec4<f32>(0.);
	}

	let columns = parameters.cells[0];
	let rows = parameters.cells[1];
	let cell = vec2<f32>(1. / f32(columns), 1. / f32(rows));

	var found = false;
	var found_turned = false;
	var found_st = vec2<f32>(0.);
	for (var index = 0u; index < columns * rows; index++) {
		let bounds = textureLoad(bounds_texture, vec2<i32>(i32(index), 0), 0);
		if any(texel_center < bounds.xy) || any(texel_center > bounds.zw) {
			continue;
		}

		let start = vec2<f32>(f32(index % columns), f32(index / columns)) * cell;
		var st = start + cell / 2.;
		var converged = false;
		var turned = false;
		for (var iteration = 0u; iteration < WARP_SOLVE_STEPS; iteration++) {
			let at = patch_at(st);
			let residual = at.point - texel_center;
			let determinant = at.along_s.x * at.along_t.y - at.along_s.y * at.along_t.x;
			if abs(determinant) <= 1e-6 * length(at.along_s) * length(at.along_t) {
				break;
			}
			turned = determinant * parameters.orientation < 0.;
			let change = vec2<f32>(residual.x * at.along_t.y - residual.y * at.along_t.x, at.along_s.x * residual.y - at.along_s.y * residual.x) / determinant;
			st = clamp(st - change, start - cell, start + 2. * cell);
			if length(residual) < 1e-3 {
				converged = true;
				break;
			}
		}
		let slack = cell * 1e-3;
		let within_cell = all(st >= start - slack) && all(st <= start + cell + slack) && all(st >= vec2<f32>(0.)) && all(st <= vec2<f32>(1.));
		if !converged {
			converged = length(patch_at(st).point - texel_center) < 0.01;
		}
		if converged && within_cell && (!found || turned || !found_turned) {
			found = true;
			found_turned = turned;
			found_st = clamp(st, vec2<f32>(0.), vec2<f32>(1.));
		}
	}

	// Each side's curve the texel lies within a texel of fades it, or past them it shows the content at the nearest point of the nearest side, faded by how far past it lies
	var coverage = 1.;
	var read = found_st;
	if found {
		for (var axis = 0u; axis < 2u; axis++) {
			let side = 2u * axis + select(0u, 1u, found_st[axis] > 0.5);
			let distance = side_distance(side, found_st[1u - axis], texel_center).x;
			if distance < 1e29 {
				coverage *= side_coverage(max(distance, 0.));
			}
		}
	} else {
		var nearest = -1e30;
		for (var side = 0u; side < 4u; side++) {
			let axis = side / 2u;
			let result = side_distance(side, 0.5, texel_center);
			if result.x < 1e29 && result.x > nearest {
				nearest = result.x;
				read = vec2<f32>(0.);
				read[axis] = f32(side % 2u);
				read[1u - axis] = result.y;
			}
		}
		if nearest <= -1. || nearest < -1e29 {
			return vec4<f32>(0.);
		}
		coverage = side_coverage(min(nearest, 0.));
	}

	let frame = frame_of(parameters.texels_to_local, parameters.local_to_texels, parameters.half_size);
	let half_texel = vec2<f32>(parameters.half_texel[0], parameters.half_texel[1]);
	let texel_extent = vec2<f32>(parameters.texel_extent[0], parameters.texel_extent[1]);
	let source = affine(parameters.source) * vec3<f32>(read, 1.);
	let color = sample_bilinear_on_side(frame, source, texel_extent, half_texel, true).color;
	return held_at_opaque(color) * coverage;
}
