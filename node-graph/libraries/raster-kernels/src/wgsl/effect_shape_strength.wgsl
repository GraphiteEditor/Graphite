// A shadow or glow's strength, strengthened to reach full at the fraction `range` of it, then reshaped by the contour if it `reshapes`, matching `shape_strength`
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let strength = clamp(input_0_load(coord).a / parameters.range, 0., 1.);
	if !parameters.reshapes {
		return vec4<f32>(strength);
	}
	return vec4<f32>(clamp(contour(strength).a, 0., 1.));
}
