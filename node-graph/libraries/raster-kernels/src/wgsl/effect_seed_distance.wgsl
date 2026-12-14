// Each texel's distance to the edge of its nearest seed (input 0) in red, and whether it found one in green, as fields sampled smoothly between texels.
// A texel that found none lies far off, so sampling between it and one that did doesn't place an edge between them.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let nearest = input_0_load(coord);
	if nearest.z < 0.5 {
		return vec4<f32>(30000., 0., 0., 0.);
	}
	return vec4<f32>(seed_edge_distance(nearest), 1., 0., 0.);
}
