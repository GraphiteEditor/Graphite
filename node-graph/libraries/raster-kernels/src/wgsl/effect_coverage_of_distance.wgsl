// The coverage of shapes from the distance to their edge (input 0, as `SeedDistance` gives it, sampled over these texels from coarser ones), scaled by `scale` into these texels,
// antialiased across one of them
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let field = input_0_load(coord);
	if field.g < 0.5 {
		return vec4<f32>(0.);
	}
	return vec4<f32>(clamp(0.5 - field.r * params().scale, 0., 1.));
}
