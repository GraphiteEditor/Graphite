// Each texel's straight color as the filters read it, with an alpha of 1 where there is one: its own if the full-strength content (input 1) covers it at least `least_alpha`,
// otherwise that of the first such texel among the `taps` (their shifts in texels), or failing that its own if it has any coverage. A pass after others (`accumulate`) keeps the color
// they found (input 2), and only the `last` falls back to the texel's own. The image is input 0.
fn visible_color_at(pixel: vec2<i32>, least_alpha: f32) -> vec4<f32> {
	if any(pixel < vec2<i32>(0)) || any(pixel >= input_0_size()) {
		return vec4<f32>(0.);
	}
	let color = input_0_load(pixel);
	let visible = color.a > 0. && input_1_load(pixel).a >= least_alpha;
	return select(vec4<f32>(0.), vec4<f32>(color.rgb / color.a, 1.), visible);
}

fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	if parameters.accumulate {
		let found = input_2_load(coord);
		if found.a > 0.5 {
			return found;
		}
	}

	for (var index = 0u; index < parameters.count; index++) {
		let color = visible_color_at(coord + vec2<i32>(round(tap(index).xy)), parameters.least_alpha);
		if color.a > 0.5 {
			return color;
		}
	}

	let own = input_0_load(coord);
	if parameters.last && own.a > 0. {
		return vec4<f32>(own.rgb / own.a, 1.);
	}
	return vec4<f32>(0.);
}
