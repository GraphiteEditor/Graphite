// A premultiplied layer (input 0) blended by the mode onto the layers below it (input 1), its color mixing toward the blend of both as far as they cover it
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let source = input_0_load(coord);
	let backdrop = input_1_load(coord);
	if source.a <= 0. {
		return backdrop;
	}

	let source_color = clamp(source.rgb / source.a, vec3<f32>(0.), vec3<f32>(1.));
	var backdrop_color = vec3<f32>(0.);
	if backdrop.a > 0. {
		backdrop_color = clamp(backdrop.rgb / backdrop.a, vec3<f32>(0.), vec3<f32>(1.));
	}
	let blended = blend_gamma(backdrop_color, source_color, params().blend_mode);
	let mixed = (1. - backdrop.a) * source_color + backdrop.a * blended;
	return vec4<f32>(source.a * mixed + (1. - source.a) * backdrop.rgb, source.a + backdrop.a * (1. - source.a));
}
