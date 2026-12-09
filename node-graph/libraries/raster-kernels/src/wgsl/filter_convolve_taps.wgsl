// The weighted sum of the opaque colors (input 0) read the `taps` shifts away between the texels around them, each weighted by its z, raised by the `offset` and clamped,
// read beyond the edges as nothing or with `beyond` at or above 0 as the gray of that level. A pass after others (`accumulate`) adds to their sum (input 1), and only the `last` clamps it.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let center = vec2<f32>(coord);

	var sum = vec3<f32>(parameters.offset);
	if parameters.accumulate {
		sum = input_1_load(coord).rgb;
	}
	for (var index = 0u; index < parameters.count; index++) {
		let shift = tap(index);
		sum += filter_color_between(center + shift.xy, parameters.beyond) * shift.z;
	}

	if parameters.last {
		return vec4<f32>(clamp(sum, vec3<f32>(0.), vec3<f32>(1.)), 1.);
	}
	return vec4<f32>(sum, 1.);
}
