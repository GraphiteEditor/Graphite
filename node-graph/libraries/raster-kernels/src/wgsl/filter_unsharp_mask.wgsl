// For PSD interop, unsharp masking's change to values lying `difference` above the blur around them, by the `amount` and `threshold`, matching `unsharp_change`
fn unsharp_change(difference: vec4<f32>, amount: f32, threshold: f32) -> vec4<f32> {
	return sign(difference) * max(amount * abs(difference) - threshold, vec4<f32>(0.));
}

// Sharpens the straight colors and coverage of the image (input 0) against the blur of its visible colors (input 1) and of its coverage (input 2).
// For a `high_pass`, it's instead the colors' difference from their blur around middle gray, with the coverage kept.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let image = input_0_load(coord);
	if image.a <= 0. {
		return vec4<f32>(0.);
	}
	let own = vec4<f32>(image.rgb / image.a, image.a);

	let average = visible_average(own.rgb, input_1_load(coord));
	let difference = own - vec4<f32>(average, input_2_load(coord).a);

	var sharpened = clamp(own + unsharp_change(difference, parameters.amount, parameters.threshold), vec4<f32>(0.), vec4<f32>(1.));
	if parameters.high_pass {
		sharpened = vec4<f32>(clamp(difference.rgb + HIGH_PASS_GRAY, vec3<f32>(0.), vec3<f32>(1.)), image.a);
	}
	return vec4<f32>(sharpened.rgb * sharpened.a, sharpened.a);
}
