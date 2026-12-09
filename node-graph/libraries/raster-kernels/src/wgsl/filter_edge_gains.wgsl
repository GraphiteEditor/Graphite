// The image's coverage (input 1) at a position in texels from the first texel's center, interpolated between the four texels around it, with none beyond the edges
fn coverage_between(position: vec2<f32>) -> f32 {
	let whole = floor(position);
	let fraction = position - whole;
	let size = input_1_size();

	var corners = array<f32, 4>(0., 0., 0., 0.);
	for (var corner = 0; corner < 4; corner++) {
		let at = vec2<i32>(whole) + vec2<i32>(corner % 2, corner / 2);
		if all(at >= vec2<i32>(0)) && all(at < size) {
			corners[corner] = input_1_load(at).a;
		}
	}
	return mix(mix(corners[0], corners[1], fraction.x), mix(corners[2], corners[3], fraction.x), fraction.y);
}

// For PSD interop, the share of its change Edges Only makes in each channel, by the length of the channel's Sobel gradient, read on the continued colors (input 0) and the image's coverage (input 1).
// Each of the first `count` of the `taps` lies its xy texels away and weighs z across and w down.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let center = vec2<f32>(coord);

	var across = vec4<f32>(0.);
	var down = vec4<f32>(0.);
	for (var index = 0u; index < parameters.count; index++) {
		let shift = tap(index);
		let value = vec4<f32>(filter_color_between(center + shift.xy, -1.), coverage_between(center + shift.xy));
		across += value * shift.z;
		down += value * shift.w;
	}

	let gradient = sqrt(across * across + down * down);
	return clamp((gradient - EDGE_GAIN_RAMP.x) / (EDGE_GAIN_RAMP.y - EDGE_GAIN_RAMP.x), vec4<f32>(0.), vec4<f32>(1.));
}
