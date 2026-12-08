// A band's coverage (input 0) of a straight-alpha linear-light paint (input 1), premultiplied gamma-encoded as the passes work with
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let paint = input_1_load(coord);
	let alpha = paint.a * input_0_load(coord).a;
	return vec4<f32>(linear_to_srgb(paint.rgb) * alpha, alpha);
}
