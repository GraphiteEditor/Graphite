// The input sampled by a cubic B-spline where the output pixel's center lies, smooth across its texels so contours drawn through it later stay smooth
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let texel = input_0_texel(coord);
	let base = floor(texel);
	let t = texel - base;
	let s = 1. - t;
	let weights = array<vec2<f32>, 4>(s * s * s / 6., (4. - 6. * t * t + 3. * t * t * t) / 6., (4. - 6. * s * s + 3. * s * s * s) / 6., t * t * t / 6.);

	var sum = vec4<f32>(0.);
	for (var y = 0; y < 4; y++) {
		for (var x = 0; x < 4; x++) {
			sum += input_0_load(vec2<i32>(base) + vec2<i32>(x - 1, y - 1)) * (weights[x].x * weights[y].y);
		}
	}
	return sum;
}
