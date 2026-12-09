// The counts of two channels of the image (input 0: red and green for `pair` 0, blue and alpha for 1) in `scale` steps from 0 to 1, up to 16, as low digits of running sums
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let color = input_0_load(coord);
	let channels = select(color.rg, color.ba, parameters.pair != 0u);
	let counts = round(clamp(channels, vec2<f32>(0.), vec2<f32>(16.)) * parameters.scale);
	return vec4<f32>(counts.x, 0., counts.y, 0.);
}
