// A bevel's highlight, or if `shadow` its shadow, from how much brighter than a flat surface's brightness `light_z` it's lit (input 0), matching the CPU's `bevel_shading`.
// If `glossy`, the gloss contour reshapes how lit it is first, averaged over nine samples toward the right and lower neighbors if `antialiased`.
// If `fades`, it reaches no more than the height above the foot (input 1, the height plus a half) divided by the `fade`, fading out across the slopes' foot.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let light_z = parameters.light_z;
	var brighter = input_0_load(coord).a;
	if parameters.glossy {
		let last = input_0_size() - vec2<i32>(1);
		let samples = select(1, 3, parameters.antialiased);
		var total = 0.;
		for (var sample_y = 0; sample_y < samples; sample_y++) {
			for (var sample_x = 0; sample_x < samples; sample_x++) {
				let offset = vec2<f32>(f32(sample_x), f32(sample_y)) / 3.;
				let top = mix(input_0_load(clamp(coord, vec2<i32>(0), last)).a, input_0_load(clamp(coord + vec2<i32>(1, 0), vec2<i32>(0), last)).a, offset.x);
				let bottom = mix(input_0_load(clamp(coord + vec2<i32>(0, 1), vec2<i32>(0), last)).a, input_0_load(clamp(coord + vec2<i32>(1, 1), vec2<i32>(0), last)).a, offset.x);
				total += clamp(gloss_contour(mix(top, bottom, offset.y) + light_z).a, 0., 1.);
			}
		}
		brighter = total / f32(samples * samples) - light_z;
	}

	var amount = bevel_amount_of(brighter, light_z, parameters.shadow);
	if parameters.fades {
		amount = min(amount, input_1_load(coord).a / parameters.fade);
	}
	return vec4<f32>(amount);
}
