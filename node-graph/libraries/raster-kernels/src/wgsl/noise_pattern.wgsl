fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let noise = parameters.noise;
	let state = fnl_state(
		noise.seed,
		noise.frequency,
		noise.noise_type,
		noise.rotation_type_3d,
		noise.fractal_type,
		noise.octaves,
		noise.lacunarity,
		noise.gain,
		noise.weighted_strength,
		noise.ping_pong_strength,
		noise.cellular_distance_func,
		noise.cellular_return_type,
		noise.cellular_jitter_mod,
		noise.domain_warp_type,
		noise.domain_warp_amp,
	);

	var x = f32(coord.x) * parameters.texel[0] + parameters.corner[0];
	var y = f32(coord.y) * parameters.texel[1] + parameters.corner[1];
	if parameters.domain_warp {
		fnlDomainWarp2D(state, &x, &y);
	}

	// The value from 0 to 1 is the gray at that gamma-encoded level, so 0.5 shows as middle gray, clamped as the CPU encodes it, which takes NaN as 0
	let value = (fnlGetNoise2D(state, x, y) + 1.) * 0.5;
	let level = select(0., min(value, 1.), value >= 0.);
	return vec4<f32>(srgb_to_linear(vec3<f32>(level)), 1.);
}
