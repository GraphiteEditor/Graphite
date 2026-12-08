// Places a tinted piece (input 1, premultiplied) within the share of each texel the content at full strength (input 2) covers, over the image (input 0),
// mixed with the image's own colors by the blend mode in gamma. Where the image is fainter than the share, as a faded fill leaves it, the piece shows as it is.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let image = input_0_load(coord);
	let tinted = input_1_load(coord);
	let share = input_2_load(coord).a;
	let strength = tinted.a;
	let alpha = image.a;
	if strength <= 0. {
		return image;
	}

	let color = tinted.rgb / strength;
	var blended = vec3<f32>(0.);
	if alpha > 0. {
		blended = blend_gamma(image.rgb / alpha, color, params().blend_mode) * alpha;
	}

	let plain = max(share - alpha, 0.);
	let rgb = (1. - strength) * image.rgb + strength * (plain * color + blended);
	return vec4<f32>(rgb, alpha + strength * plain);
}
