// Filtered opaque colors (input 0) given the coverage of the image (input 1): as premultiplied colors, or with `gray` at or above 0, lifted off the gray of that level they were filtered over
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let colors = input_0_load(coord).rgb;
	let alpha = input_1_load(coord).a;

	let gray = params().gray;
	if gray < 0. {
		return vec4<f32>(colors * alpha, alpha);
	}
	return vec4<f32>(clamp(colors - gray * (1. - alpha), vec3<f32>(0.), vec3<f32>(alpha)), alpha);
}
