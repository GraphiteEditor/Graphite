// The fill's filtered straight colors (input 0) at the coverage of the full-strength content's filtered result (input 1) scaled by each texel's share of it (input 2),
// so a filter sharpening the coverage fades the fill's result rather than its input
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let filled = input_0_load(coord);
	let full = input_1_load(coord);
	let alpha = full.a * input_2_load(coord).a;

	var colors = vec3<f32>(0.);
	if filled.a > 0. {
		colors = filled.rgb / filled.a;
	} else if full.a > 0. {
		colors = full.rgb / full.a;
	}
	return vec4<f32>(colors * alpha, alpha);
}
