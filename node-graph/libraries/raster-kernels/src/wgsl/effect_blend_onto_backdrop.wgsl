// A premultiplied layer (input 0) blended by the mode onto what lies beneath it (input 1), as what the layer then draws normally over it:
// its color mixed toward the blend as far as what lies beneath covers it, shown as strongly as a `strength` moving it toward the mode's neutral color leaves it
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let layer = input_0_load(coord);
	let backdrop = input_1_at(coord);
	if layer.a <= 0. {
		return vec4<f32>(0.);
	}

	let paint = clamp(layer.rgb / layer.a, vec3<f32>(0.), vec3<f32>(1.));
	var beneath = vec3<f32>(0.);
	if backdrop.a > 0. {
		beneath = clamp(backdrop.rgb / backdrop.a, vec3<f32>(0.), vec3<f32>(1.));
	}
	let strength = params().strength;
	let blended = blend_gamma_at_strength(beneath, paint, params().blend_mode, strength);

	let shown = layer.a * layer_fill_shown(backdrop.a, strength);
	return vec4<f32>(shown * ((1. - backdrop.a) * paint + backdrop.a * blended), shown);
}
