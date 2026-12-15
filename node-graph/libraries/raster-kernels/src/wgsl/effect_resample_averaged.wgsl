// The input averaged across the span an output pixel covers along its x axis, `step_x`, `step_y` input texels long, from `count` samples evenly along it,
// each bilinear between the input's texels, so pixels spanning many texels along that axis take the box of them rather than one point.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let center = input_0_texel(coord);
	let step = vec2<f32>(parameters.step_x, parameters.step_y);
	let count = max(parameters.count, 1u);

	var sum = vec4<f32>(0.);
	for (var index = 0u; index < count; index++) {
		let texel = center + step * ((f32(index) + 0.5) / f32(count) - 0.5);
		let base = floor(texel);
		let t = texel - base;
		let corner = vec2<i32>(base);
		let top = mix(input_0_load(corner), input_0_load(corner + vec2<i32>(1, 0)), t.x);
		let bottom = mix(input_0_load(corner + vec2<i32>(0, 1)), input_0_load(corner + vec2<i32>(1, 1)), t.x);
		sum += mix(top, bottom, t.y);
	}
	return sum / f32(count);
}
