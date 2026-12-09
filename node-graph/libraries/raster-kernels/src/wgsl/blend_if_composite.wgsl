// How strongly a Blend If side's ranges show a straight gamma-encoded color, its channels read at their nearest of 256 levels and the gray worked out from them in whole numbers,
// matching the CPU's `ChannelRanges::weight`, with each channel's weight at each level looked up from the side's table
fn levels_of(color: vec3<f32>) -> vec4<f32> {
	let levels = floor(clamp(color, vec3<f32>(0.), vec3<f32>(1.)) * 255. + 0.5);
	let gray = floor((levels.r * 30. + levels.g * 59. + levels.b * 11. + 50.) / 100.);
	return vec4<f32>(gray, levels);
}

// The position along a table of 256 entries that its stepped lookup reads the entry of a level at
fn level_position(level: f32) -> f32 {
	return (level + 0.5) / 255.;
}

fn content_weight(color: vec3<f32>) -> f32 {
	let levels = levels_of(color);
	let gray = content_weights_stepped(level_position(levels.x)).x;
	let red = content_weights_stepped(level_position(levels.y)).y;
	let green = content_weights_stepped(level_position(levels.z)).z;
	let blue = content_weights_stepped(level_position(levels.w)).w;
	return gray * red * green * blue;
}

fn underlying_weight(color: vec3<f32>) -> f32 {
	let levels = levels_of(color);
	let gray = underlying_weights_stepped(level_position(levels.x)).x;
	let red = underlying_weights_stepped(level_position(levels.y)).y;
	let green = underlying_weights_stepped(level_position(levels.z)).z;
	let blue = underlying_weights_stepped(level_position(levels.w)).w;
	return gray * red * green * blue;
}

// The content (input 0) composited over what lies beneath it (input 1), both straight and linear, as what the content then draws normally over it.
// The content shows where its own colors fall within the content ranges, and where those of what lies beneath fall within the underlying ranges, easing to full where nothing lies beneath.
// It blends by the mode as a layer does (see `effect_blend_onto_backdrop.wgsl`), shown as strongly as a `strength` moving it toward the mode's neutral color leaves it.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let content = input_0_load(coord);
	let backdrop = input_1_load(coord);
	if content.a <= 0. {
		return vec4<f32>(0.);
	}

	let paint = clamp(linear_to_srgb(content.rgb), vec3<f32>(0.), vec3<f32>(1.));
	var beneath = vec3<f32>(0.);
	if backdrop.a > 0. {
		beneath = clamp(linear_to_srgb(backdrop.rgb), vec3<f32>(0.), vec3<f32>(1.));
	}
	let visible = content_weight(paint) * (1. - backdrop.a * (1. - underlying_weight(beneath)));

	let strength = params().strength;
	let blended = blend_gamma_at_strength(beneath, paint, params().blend_mode, strength);
	let shown = content.a * visible * layer_fill_shown(backdrop.a, strength);
	if shown <= 0. {
		return vec4<f32>(0.);
	}
	let mixed = (1. - backdrop.a) * paint + backdrop.a * blended;
	return vec4<f32>(srgb_to_linear(mixed), shown);
}
