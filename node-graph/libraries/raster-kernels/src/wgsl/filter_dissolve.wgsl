// How much of a texel Dissolve shows: the share of its samples passing the `opacity`, deviating from it less by the `deviation_scale`,
// and the threshold level from 0 to 254 its coverage must pass
fn dissolve_field(coord: vec2<i32>) -> vec2<f32> {
	let parameters = params();
	let counts = sample_counts();
	var shown = 0.;
	for (var row = 0u; row < counts.y; row++) {
		for (var column = 0u; column < counts.x; column++) {
			shown += select(0., 1., field_values(coord, sample_offset(column, row), parameters.seed).x < parameters.opacity);
		}
	}

	let opacity = parameters.opacity;
	let share = clamp(opacity + (shown / f32(counts.x * counts.y) - opacity) * parameters.deviation_scale, 0., 1.);
	let threshold = floor(field_values(coord, vec2<f32>(0.), parameters.seed).y * 255.);
	return vec2<f32>(share, threshold);
}

// The content (input 0) shown fully opaque by the share where its coverage is at least one 8-bit level above the threshold, and hidden elsewhere
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let color = input_0_load(coord);
	if color.a <= 0. {
		return vec4<f32>(0.);
	}
	let field = dissolve_field(coord);
	let shown = select(0., field.x, color.a * 255. > field.y + 0.5);
	return vec4<f32>(color.rgb / color.a * shown, shown);
}
