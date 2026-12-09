// The passes of a neighborhood minimum or maximum, which spread the darkest or lightest colors of the squares around each texel

// The colors' extreme of two texels (the `maximum` or otherwise the minimum), and the opposite extreme of their coverages
fn neighborhood_extremes(first: vec4<f32>, second: vec4<f32>, maximum: bool) -> vec4<f32> {
	if maximum {
		return vec4<f32>(max(first.rgb, second.rgb), min(first.a, second.a));
	}
	return vec4<f32>(min(first.rgb, second.rgb), max(first.a, second.a));
}

// A texel of what a neighborhood works on (input 0), or beyond the edges, the colors at their identity and no coverage
fn neighborhood_texel(pixel: vec2<i32>, maximum: bool) -> vec4<f32> {
	if any(pixel < vec2<i32>(0)) || any(pixel >= input_0_size()) {
		return vec4<f32>(vec3<f32>(select(1., 0., maximum)), 0.);
	}
	return input_0_load(pixel);
}

// The step of one texel along the pass's axis, x unless `vertical`
fn neighborhood_step(vertical: bool) -> vec2<i32> {
	return select(vec2<i32>(1, 0), vec2<i32>(0, 1), vertical);
}

// The extremes of a maximum (if `maximum`) or minimum back as premultiplied colors, the minimum's lifted back off white within the grown coverage
fn premultiplied_extremes(extremes: vec4<f32>, maximum: bool) -> vec4<f32> {
	if maximum {
		return vec4<f32>(extremes.rgb * extremes.a, extremes.a);
	}
	return vec4<f32>(clamp(extremes.rgb - (1. - extremes.a), vec3<f32>(0.), vec3<f32>(extremes.a)), extremes.a);
}
