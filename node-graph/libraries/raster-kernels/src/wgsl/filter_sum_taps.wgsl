// The texels (input 0) read the `taps` shifts away between those around them, each weighted by its z, with none beyond the edges.
// A pass after others (`accumulate`) adds to their sum (input 1), and the `last` clamps it.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let center = vec2<f32>(coord);

	var sum = vec4<f32>(0.);
	if parameters.accumulate {
		sum = input_1_load(coord);
	}
	for (var index = 0u; index < parameters.count; index++) {
		let shift = tap(index);
		sum += filter_texel_between(center + shift.xy, -1.) * shift.z;
	}

	if parameters.last {
		return clamp(sum, vec4<f32>(0.), vec4<f32>(1.));
	}
	return sum;
}
