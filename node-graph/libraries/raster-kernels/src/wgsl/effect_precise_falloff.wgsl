// A precise glow's strength from each texel's nearest seed (input 0), falling in a straight line through half strength at the grown edge `grow` texels out,
// to nothing `unit` texels past the `size`, matching `precise_falloff`. The distance is measured from the texel's center to the middle of the nearest covered texel.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let nearest = input_0_load(coord);
	if nearest.z < 0.5 {
		return vec4<f32>(0.);
	}
	let distance = max(seed_edge_distance(nearest) + 0.5, 0.);
	return vec4<f32>(clamp(0.5 - 0.5 * (distance - parameters.grow) / (parameters.size - parameters.grow + parameters.unit), 0., 1.));
}
