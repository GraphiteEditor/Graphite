// The colors and coverage a neighborhood maximum (if `maximum`) or minimum works on, from the image (input 0):
// the straight colors of covered texels for the maximum, black elsewhere, or for the minimum the colors matted over white
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let color = input_0_load(coord);
	if params().maximum {
		return select(vec4<f32>(0.), vec4<f32>(color.rgb / color.a, color.a), color.a > 0.);
	}
	return vec4<f32>(color.rgb + 1. - color.a, color.a);
}
