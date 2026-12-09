// Premultiplied linear-light channels as premultiplied gamma-encoded ones
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let color = input_0_load(coord);
	if color.a <= 0. {
		return vec4<f32>(0.);
	}
	return vec4<f32>(linear_to_srgb(max(color.rgb / color.a, vec3<f32>(0.))) * color.a, color.a);
}
