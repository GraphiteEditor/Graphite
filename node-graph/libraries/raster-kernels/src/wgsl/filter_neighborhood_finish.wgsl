// The extremes (input 0) back as premultiplied colors, mixed toward those of the next whole radius (input 1) by the `fraction`
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let near = premultiplied_extremes(input_0_load(coord), parameters.maximum);
	let far = premultiplied_extremes(input_1_load(coord), parameters.maximum);
	return mix(near, far, parameters.fraction);
}
