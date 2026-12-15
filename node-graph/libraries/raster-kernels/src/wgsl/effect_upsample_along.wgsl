// The input sampled where the output pixel's center lies, by a cubic B-spline along its x axis, smoothing what a motion blur smeared along it,
// and linearly along its y axis, keeping sharp what lies across the line, which texels lined up with the output's take as they are.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let texel = input_0_texel(coord);
	let base = floor(texel);
	let t = texel - base;
	let s = 1. - t.x;
	let weights = array<f32, 4>(s * s * s / 6., (4. - 6. * t.x * t.x + 3. * t.x * t.x * t.x) / 6., (4. - 6. * s * s + 3. * s * s * s) / 6., t.x * t.x * t.x / 6.);

	var rows = array<vec4<f32>, 2>(vec4<f32>(0.), vec4<f32>(0.));
	for (var y = 0; y < 2; y++) {
		for (var x = 0; x < 4; x++) {
			rows[y] += input_0_load(vec2<i32>(base) + vec2<i32>(x - 1, y)) * weights[x];
		}
	}
	return mix(rows[0], rows[1], t.y);
}
