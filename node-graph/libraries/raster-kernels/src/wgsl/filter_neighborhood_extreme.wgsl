// The extremes (input 0) over `distance` texels each way along the axis, read one by one
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let step = neighborhood_step(parameters.vertical);

	var extremes = input_0_load(coord);
	for (var offset = 1; offset <= parameters.distance; offset++) {
		extremes = neighborhood_extremes(extremes, neighborhood_texel(coord - step * offset, parameters.maximum), parameters.maximum);
		extremes = neighborhood_extremes(extremes, neighborhood_texel(coord + step * offset, parameters.maximum), parameters.maximum);
	}
	return extremes;
}
