// PCG3D from Jarzynski and Olano's "Hash Functions for GPU Rendering", matching the CPU's `pcg3d`
fn grain_pcg3d(input: vec3<u32>) -> vec3<u32> {
	var v = input * 1664525u + 1013904223u;
	v.x += v.y * v.z;
	v.y += v.z * v.x;
	v.z += v.x * v.y;
	v ^= v >> vec3<u32>(16u);
	v.x += v.y * v.z;
	v.y += v.z * v.x;
	v.z += v.x * v.y;
	return v;
}

// The grain from -1 to 1 at the cell under the point `offset` texels from the middle of the texel at `coord`, matching the CPU's `FieldSampling` and `field_values`
fn grain_at(coord: vec2<i32>, offset: vec2<f32>) -> f32 {
	let parameters = params();
	let axes = mat2x2<f32>(vec2<f32>(parameters.axis_x_x, parameters.axis_x_y), vec2<f32>(parameters.axis_y_x, parameters.axis_y_y));
	let position = vec2<f32>(coord) + 0.5 + offset;
	let cell = vec2<i32>(parameters.origin_cell_x, parameters.origin_cell_y) + vec2<i32>(floor(vec2<f32>(parameters.origin_fraction_x, parameters.origin_fraction_y) + axes * position));
	let hash = grain_pcg3d(vec3<u32>(bitcast<vec2<u32>>(cell), parameters.seed)).x;
	let value = (f32(hash >> 9u) + 0.5) / 8388608.;
	return 2. * value - 1.;
}

// The mean of an `alpha` offset by `noise` times a grain uniform from -1 to 1, held from 0 to `limit`, matching the CPU's `expected_grained_alpha`
fn expected_grained_alpha(alpha: f32, noise: f32, limit: f32) -> f32 {
	if noise <= 0. || alpha + noise <= 0. || alpha - limit >= noise {
		return clamp(alpha, 0., limit);
	}
	let below = max(noise - alpha, 0.);
	let above = max(alpha - limit + noise, 0.);
	return alpha + below * (below / (4. * noise)) - above * (above / (4. * noise));
}

// The straight gamma-encoded color at the grain `grain`, moved toward the gradient's start by the jitter for a gradient
fn grained_color(strength: f32, clean: vec3<f32>, grain: f32) -> vec3<f32> {
	let parameters = params();
	if parameters.is_gradient && parameters.jitter != 0. {
		return gradient(clamp(1. - strength - parameters.jitter * grain, 0., 1.)).rgb;
	}
	return clean;
}

// A glow roughened by grain, premultiplied gamma-encoded, from its strength after range and contour (input 0) and before them (input 1), matching the CPU's `GlowFill::grained_color_at`:
// each sample of the grain across the texel adds the noise times itself to the alpha before it's held under the fade (if it `fades`), and moves a gradient's color the jitter times itself.
// The grain reaches only texels no farther than `reach` from the content's edge by their nearest seeds outside it (input 2) if `limited`.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let strength = input_0_load(coord).a;
	let raw = input_1_load(coord).a;

	var limit = 1.;
	if parameters.fades {
		limit = clamp(raw / parameters.fade, 0., 1.);
	}

	var clean = parameters.color.rgb;
	var alpha = strength;
	var opacity = parameters.color.a;
	if parameters.is_gradient {
		let color = gradient(1. - strength);
		clean = color.rgb;
		alpha = color.a;
		opacity = parameters.opacity;
	}

	var reaches = true;
	if parameters.limited {
		let nearest = input_2_load(coord);
		reaches = nearest.z > 0.5 && seed_edge_distance(nearest) + 0.5 <= parameters.reach;
	}
	if !reaches {
		let held = clamp(alpha, 0., limit) * opacity;
		return vec4<f32>(clean * held, held);
	}

	// The sums over the texel's samples of each one's alpha, and of its color weighted by that
	let counts = vec2<u32>(parameters.count_x, parameters.count_y);
	var alphas = 0.;
	var colors = vec3<f32>(0.);
	for (var row = 0u; row < counts.y; row++) {
		for (var column = 0u; column < counts.x; column++) {
			let offset = ((vec2<f32>(f32(column), f32(row)) + 0.5) / vec2<f32>(counts) - 0.5) * vec2<f32>(parameters.spread_x, parameters.spread_y);
			let grain = grain_at(coord, offset);
			let sample_alpha = clamp(alpha + parameters.noise * grain, 0., limit);
			colors += grained_color(strength, clean, grain) * sample_alpha;
			alphas += sample_alpha;
		}
	}
	let count = f32(counts.x * counts.y);
	let deviation_scale = parameters.deviation_scale;

	let expected = expected_grained_alpha(alpha, parameters.noise, limit);
	let pixel_alpha = clamp(expected + (alphas / count - expected) * deviation_scale, 0., limit);

	// For a texel spanning more grain than it samples, a jittered color expected over evenly spread grain is mixed in by its share of the texel's alpha
	var weight = alphas / count * deviation_scale;
	var weighted = colors / count * deviation_scale;
	if parameters.is_gradient && parameters.jitter != 0. && deviation_scale < 1. {
		var expected_alphas = 0.;
		var expected_colors = vec3<f32>(0.);
		for (var index = 0; index < 32; index++) {
			let grain = 2. * (f32(index) + 0.5) / 32. - 1.;
			let sample_alpha = clamp(alpha + parameters.noise * grain, 0., limit);
			expected_colors += grained_color(strength, clean, grain) * sample_alpha;
			expected_alphas += sample_alpha;
		}
		if expected_alphas > 0. {
			let expected_weight = expected * (1. - deviation_scale);
			weight += expected_weight;
			weighted += expected_colors / expected_alphas * expected_weight;
		}
	}

	var rgb = clean;
	if weight > 0. {
		rgb = weighted / weight;
	}
	let shown = pixel_alpha * opacity;
	return vec4<f32>(rgb * shown, shown);
}
