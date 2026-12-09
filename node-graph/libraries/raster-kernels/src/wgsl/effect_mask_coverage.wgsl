// How much a mask graphic (input 0, straight linear) shows the content, from its premultiplied gamma-encoded channels weighted by the mode's `weights`, matching `mask_coverage`
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let mask = input_0_load(coord);
	let channels = vec4<f32>(linear_to_srgb(mask.rgb) * mask.a, mask.a);
	let weights = params().weights;
	return vec4<f32>(clamp(dot(channels, vec4<f32>(weights[0], weights[1], weights[2], weights[3])), 0., 1.));
}
