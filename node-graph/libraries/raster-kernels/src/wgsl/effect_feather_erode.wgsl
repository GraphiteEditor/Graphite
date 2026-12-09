// How much the footprint eroded by `erosion` texels covers each texel, from its nearest seed outside the footprint (input 0) and the coverage of the area outside it (input 1),
// relative to its own coverage of the footprint, so a feather of nothing keeps the content as it is. The distance runs to the outside plus half a texel, as `feather_parts` measures it.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let nearest = input_0_load(coord);
	let coverage = 1. - input_1_load(coord).a;
	if nearest.z < 0.5 {
		return vec4<f32>(1.);
	}

	let to_outside = seed_edge_distance(nearest) + 0.5;
	let eroded = clamp(to_outside - params().erosion, 0., 1.);
	return vec4<f32>(select(eroded, min(eroded / coverage, 1.), coverage > 0.));
}
