// The mode's blend of straight gamma-encoded `backdrop` and `source` colors, as layers blend.
// The modes that mix the channels together take linear colors, as `apply_blend_mode` does, while the rest blend each gamma-encoded channel.
fn blend_gamma(backdrop: vec3<f32>, source: vec3<f32>, blend_mode: i32) -> vec3<f32> {
	switch blend_mode {
		case BLEND_MODE_DARKER_COLOR, BLEND_MODE_LIGHTER_COLOR, BLEND_MODE_HUE, BLEND_MODE_SATURATION, BLEND_MODE_COLOR, BLEND_MODE_LUMINOSITY: {
			let blended = apply_blend_mode(vec4<f32>(srgb_to_linear(source), 1.), vec4<f32>(srgb_to_linear(backdrop), 1.), blend_mode);
			return clamp(linear_to_srgb(blended.rgb), vec3<f32>(0.), vec3<f32>(1.));
		}
		default: {
			return apply_blend_mode(vec4<f32>(source, 1.), vec4<f32>(backdrop, 1.), blend_mode).rgb;
		}
	}
}
