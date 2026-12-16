// The coarse blurred input interpolated by a Catmull-Rom spline where the output pixel's center lies, with the weights of the desktop frame resampler's
// (see https://gist.github.com/TheRealMJP/c83b8c0f46b63f3a88a5986f4fa982b1). Unlike bilinear filtering, its slope changes continuously across the coarse texels
// rather than stepping at each, so what's lit by the slope, like a bevel softened by this blur, stays smooth instead of showing them.
// Its texels are loaded rather than filtered by the hardware, which would interpolate between them at too coarse a fraction for the slope to stay smooth.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let texel = (vec2<f32>(coord) + 0.5) / parameters.scale - 0.5;
	let nearest = floor(texel);
	let t = texel - nearest;

	let weights = array<vec2<f32>, 4>(
		t * (-0.5 + t * (1. - 0.5 * t)),
		1. + t * t * (-2.5 + 1.5 * t),
		t * (0.5 + t * (2. - 1.5 * t)),
		t * t * (-0.5 + 0.5 * t),
	);

	var sum = vec4<f32>(0.);
	for (var y = 0; y < 4; y++) {
		for (var x = 0; x < 4; x++) {
			sum += input_0_load(vec2<i32>(nearest) + vec2<i32>(x - 1, y - 1)) * (weights[x].x * weights[y].y);
		}
	}

	// The blur has smoothed the texels across far more than the spline spans, but a faint overshoot past their range is kept from turning negative or its opacity overfull
	return blur_unpremultiply(vec4<f32>(max(sum.rgb, vec3<f32>(0.)), clamp(sum.a, 0., 1.)), parameters.space);
}
