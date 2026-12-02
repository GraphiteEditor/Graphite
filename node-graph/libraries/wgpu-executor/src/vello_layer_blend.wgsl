// The pass blending a layer by a mode that reads what lies beneath, appended to the effect passes, matching the CPU's `blend_layer_pixel`

// A paint at `strength` blended by the mode, moved toward the mode's neutral color where its strength does that, matching `apply_blend_mode_at_strength`
fn blend_gamma_at_strength(backdrop: vec3<f32>, paint: vec3<f32>, mode: u32, strength: f32) -> vec3<f32> {
	// Hard Mix steepens its ramp with the strength instead
	if mode == 17u {
		let mixed = vec3<f32>(hard_mix(backdrop.r, paint.r, strength), hard_mix(backdrop.g, paint.g, strength), hard_mix(backdrop.b, paint.b, strength));
		return clamp(mixed, vec3<f32>(0.), vec3<f32>(1.));
	}

	// Color Dodge and Linear Dodge move toward black, Color Burn and Linear Burn toward white, and Vivid Light and Linear Light toward middle gray
	var moved = paint;
	if mode == 8u || mode == 9u {
		moved = strength * paint;
	} else if mode == 3u || mode == 4u {
		moved = 1. - strength * (1. - paint);
	} else if mode == 14u || mode == 15u {
		moved = 0.5 + strength * (paint - 0.5);
	}
	return blend_gamma(backdrop, moved, mode);
}

// How strongly a layer whose fill `strength` moves it toward neutral shows over a backdrop of `backdrop_alpha`, matching the CPU's `layer_fill_shown`
fn layer_fill_shown(backdrop_alpha: f32, strength: f32) -> f32 {
	return min(strength / max((1. - backdrop_alpha) + backdrop_alpha * strength, 1e-6), 1.);
}

// A layer's image (`secondary`) blended by the mode in `values.z` onto what lies beneath it, sampled from the scene's backdrop (`source`) where each pixel lands as `sample_backdrop` places it.
// It's what the layer then draws normally: its color mixed toward the blend as far as the backdrop covers it, shown as strongly as a fill `values.w` moving it toward neutral leaves it.
@fragment
fn blend_onto_backdrop(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let layer = textureLoad(secondary, vec2<i32>(position.xy), 0);
	let backdrop = textureSampleLevel(source, linear_sampler, backdrop_point(position.xy) / vec2<f32>(textureDimensions(source)), 0.);
	if layer.a <= 0. {
		return vec4<f32>(0.);
	}

	let paint = clamp(layer.rgb / layer.a, vec3<f32>(0.), vec3<f32>(1.));
	var beneath = vec3<f32>(0.);
	if backdrop.a > 0. {
		beneath = clamp(backdrop.rgb / backdrop.a, vec3<f32>(0.), vec3<f32>(1.));
	}
	let strength = parameters.values.w;
	let blended = blend_gamma_at_strength(beneath, paint, u32(parameters.values.z), strength);

	let shown = layer.a * layer_fill_shown(backdrop.a, strength);
	return vec4<f32>(shown * ((1. - backdrop.a) * paint + backdrop.a * blended), shown);
}
