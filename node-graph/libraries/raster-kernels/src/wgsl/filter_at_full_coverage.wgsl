// The fill's straight colors (input 0) at the full-strength content's coverage (input 1), or where the fill left none, that content's own, matching `at_full_coverage`
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let filled = input_0_load(coord);
	let full = input_1_load(coord);

	var colors = vec3<f32>(0.);
	if filled.a > 0. {
		colors = filled.rgb / filled.a;
	} else if full.a > 0. {
		colors = full.rgb / full.a;
	}
	return vec4<f32>(colors * full.a, full.a);
}
