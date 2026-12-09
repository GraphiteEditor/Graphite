// The mode's blend of straight gamma-encoded `backdrop` and `source` colors, as layers blend.
// The component modes take linear colors, as `apply_blend_mode` does, which it encodes again to blend, while the rest blend the gamma-encoded channels, Darker Color and Lighter Color comparing their luma.
fn blend_gamma(backdrop: vec3<f32>, source: vec3<f32>, blend_mode: i32) -> vec3<f32> {
	switch blend_mode {
		case BLEND_MODE_HUE, BLEND_MODE_SATURATION, BLEND_MODE_COLOR, BLEND_MODE_LUMINOSITY: {
			let blended = apply_blend_mode(vec4<f32>(srgb_to_linear(source), 1.), vec4<f32>(srgb_to_linear(backdrop), 1.), blend_mode);
			return clamp(linear_to_srgb(blended.rgb), vec3<f32>(0.), vec3<f32>(1.));
		}
		default: {
			return apply_blend_mode(vec4<f32>(source, 1.), vec4<f32>(backdrop, 1.), blend_mode).rgb;
		}
	}
}

// Like `blend_gamma`, with the `source` at `strength` (from 0 to 1) moved toward the mode's neutral color where its strength does that, matching the CPU's `apply_blend_mode_at_strength`
fn blend_gamma_at_strength(backdrop: vec3<f32>, source: vec3<f32>, blend_mode: i32, strength: f32) -> vec3<f32> {
	switch blend_mode {
		// Color Dodge and Linear Dodge move toward black
		case BLEND_MODE_COLOR_DODGE, BLEND_MODE_LINEAR_DODGE: {
			return blend_gamma(backdrop, strength * source, blend_mode);
		}
		// Color Burn and Linear Burn move toward white
		case BLEND_MODE_COLOR_BURN, BLEND_MODE_LINEAR_BURN: {
			return blend_gamma(backdrop, 1. - strength * (1. - source), blend_mode);
		}
		// Vivid Light and Linear Light move toward middle gray
		case BLEND_MODE_VIVID_LIGHT, BLEND_MODE_LINEAR_LIGHT: {
			return blend_gamma(backdrop, 0.5 + strength * (source - 0.5), blend_mode);
		}
		// Hard Mix steepens its ramp with the strength instead
		case BLEND_MODE_HARD_MIX: {
			let mixed = vec3<f32>(
				blend_hard_mix_at_strength(backdrop.r, source.r, strength),
				blend_hard_mix_at_strength(backdrop.g, source.g, strength),
				blend_hard_mix_at_strength(backdrop.b, source.b, strength),
			);
			return clamp(mixed, vec3<f32>(0.), vec3<f32>(1.));
		}
		default: {
			return blend_gamma(backdrop, source, blend_mode);
		}
	}
}

// How strongly a layer whose fill `strength` moves it toward neutral shows over a backdrop of `backdrop_alpha`, matching the CPU's `layer_fill_shown`
fn layer_fill_shown(backdrop_alpha: f32, strength: f32) -> f32 {
	let weighted = (1. - backdrop_alpha) + backdrop_alpha * strength;
	if weighted <= 0. {
		return 0.;
	}
	return min(strength / weighted, 1.);
}
