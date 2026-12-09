// The tone a color halftone's dots average to, each channel of the content (input 0) over white and kept at its alpha, for dots too close together to print
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let color = input_0_load(coord);
	return vec4<f32>((color.rgb + 1. - color.a) * color.a, color.a);
}
