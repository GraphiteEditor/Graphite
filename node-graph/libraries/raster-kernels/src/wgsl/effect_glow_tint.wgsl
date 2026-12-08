// A gradient glow's premultiplied gamma-encoded color from its strength after range and contour (input 0) and before them (input 1), matching `GlowFill::color_at`:
// the gradient's straight color and alpha at one less the strength, its alpha held under the raw strength over the fade if it `fades`, then faded by its `opacity`
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let strength = input_0_load(coord).a;
	let raw = input_1_load(coord).a;
	let color = gradient(1. - strength);

	var limit = 1.;
	if parameters.fades {
		limit = clamp(raw / parameters.fade, 0., 1.);
	}
	let alpha = clamp(color.a, 0., limit) * parameters.opacity;
	return vec4<f32>(color.rgb * alpha, alpha);
}
