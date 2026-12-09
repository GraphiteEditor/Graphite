// Each texel's share of the full-strength content's coverage (input 1) that the faded fill (input 0) left
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let filled = input_0_load(coord).a;
	let full = input_1_load(coord).a;
	return vec4<f32>(select(0., min(filled / full, 1.), full > 0.));
}
