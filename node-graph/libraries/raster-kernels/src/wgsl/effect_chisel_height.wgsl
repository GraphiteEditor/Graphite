// A chiseled bevel's height plus a half, from 0 at the foot of its slopes to 1 on their top, matching the CPU's `bevel_height`, from the nearest seeds
// outside the content (input 0, measuring how far in each texel lies) and inside it (input 1, measuring how far out). Each distance is from the texel's center
// to the middle of the nearest texel across the edge. The slope rises from 0 at the first texel outside, held from `low` to `high` and spanning twice `reach`.
// A soft chisel measures across the edge without the half texel each side keeps flat.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let to_outside = input_0_load(coord);
	let to_inside = input_1_load(coord);

	var inward = parameters.high + 1.;
	if to_outside.z > 0.5 {
		inward = seed_edge_distance(to_outside) + 0.5;
	}
	var outward = -parameters.low + 1.;
	if to_inside.z > 0.5 {
		outward = seed_edge_distance(to_inside) + 0.5;
	}

	var rise = max(inward - 0.5, 0.) - max(outward - 0.5, 0.) + 0.5;
	if parameters.soft {
		rise = inward - outward;
	}
	return vec4<f32>(clamp(rise, parameters.low, parameters.high) / (2. * parameters.reach) + 0.5);
}
