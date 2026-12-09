// For PSD interop, each channel of the colors matted over white (input 0) darkened by the length of its Sobel gradient, read beyond the edges as white.
// Each of the first `count` of the `taps` lies its xy texels away and weighs z across and w down.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let center = vec2<f32>(coord);

	var across = vec3<f32>(0.);
	var down = vec3<f32>(0.);
	for (var index = 0u; index < parameters.count; index++) {
		let shift = tap(index);
		let color = filter_color_between(center + shift.xy, 1.);
		across += color * shift.z;
		down += color * shift.w;
	}
	return vec4<f32>(clamp(1. - sqrt(across * across + down * down), vec3<f32>(0.), vec3<f32>(1.)), 1.);
}
