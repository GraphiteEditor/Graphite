// The helpers the passes resampling the content from elsewhere than nearby share, like blurs along lines and arcs

// The input's texel, or transparency past its edges
fn texel_or_transparent(texel: vec2<i32>) -> vec4<f32> {
	if any(texel < vec2<i32>(0)) || any(texel >= input_0_size()) {
		return vec4<f32>(0.);
	}
	return input_0_load(texel);
}

// The input at a point in texels, interpolated between the four texel centers around it, with transparency past the edges
fn sample_bilinear(point: vec2<f32>) -> vec4<f32> {
	let position = point - 0.5;
	let base = floor(position);
	let fraction = position - base;
	let texel = vec2<i32>(base);

	let top = mix(texel_or_transparent(texel), texel_or_transparent(texel + vec2<i32>(1, 0)), fraction.x);
	let bottom = mix(texel_or_transparent(texel + vec2<i32>(0, 1)), texel_or_transparent(texel + vec2<i32>(1, 1)), fraction.x);
	return mix(top, bottom, fraction.y);
}

// The Keys cubic convolution kernel with a = -0.75, which PSD's shears interpolate with
fn keys_cubic(value: f32) -> f32 {
	let a = -0.75;
	let x = abs(value);
	if x < 1. {
		return (a + 2.) * x * x * x - (a + 3.) * x * x + 1.;
	}
	if x < 2. {
		return a * x * x * x - 5. * a * x * x + 8. * a * x - 4. * a;
	}
	return 0.;
}

// Premultiplied channels clipped to what they can hold: alpha from 0 to 1, and color from 0 to the alpha
fn clipped(color: vec4<f32>) -> vec4<f32> {
	let alpha = clamp(color.a, 0., 1.);
	return vec4<f32>(clamp(color.rgb, vec3<f32>(0.), vec3<f32>(alpha)), alpha);
}
