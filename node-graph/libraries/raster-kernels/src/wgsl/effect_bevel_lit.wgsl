// The height plus a half (input 0) at `offset` from `coord` toward its right and lower neighbors, interpolated between them and holding the edge texels beyond the edges,
// matching the CPU's `sample_between`
fn bevel_height_between(coord: vec2<i32>, offset: vec2<f32>) -> f32 {
	let last = input_0_size() - vec2<i32>(1);
	let top = mix(input_0_load(clamp(coord, vec2<i32>(0), last)).a, input_0_load(clamp(coord + vec2<i32>(1, 0), vec2<i32>(0), last)).a, offset.x);
	let bottom = mix(input_0_load(clamp(coord + vec2<i32>(0, 1), vec2<i32>(0), last)).a, input_0_load(clamp(coord + vec2<i32>(1, 1), vec2<i32>(0), last)).a, offset.x);
	return mix(top, bottom, offset.y);
}

// The texture's gray (input 1, straight linear) at `offset` from `coord`, from its premultiplied gamma-encoded channels as `texture_gray` takes them
fn bevel_texture_between(coord: vec2<i32>, offset: vec2<f32>) -> f32 {
	let last = input_1_size() - vec2<i32>(1);
	var gray = array<f32, 4>();
	let deltas = array<vec2<i32>, 4>(vec2<i32>(0, 0), vec2<i32>(1, 0), vec2<i32>(0, 1), vec2<i32>(1, 1));
	for (var index = 0; index < 4; index++) {
		let texel = input_1_load(clamp(coord + deltas[index], vec2<i32>(0), last));
		let channels = linear_to_srgb(texel.rgb) * texel.a;
		gray[index] = dot(channels, vec3<f32>(0.299, 0.587, 0.114));
	}
	return mix(mix(gray[0], gray[1], offset.x), mix(gray[2], gray[3], offset.x), offset.y);
}

// A bevel's surface in units of its span at `offset` from `coord`, from its height reshaped by the slope contour if it `reshapes`, then sunk by the texture's gray.
// Matches the CPU's `bevel_shading`. The contour spans the `range` down from an inner bevel's top (`style` 0), up from an outer bevel's foot (1), or an emboss's whole slope (2),
// continued past its ends along `start_slope` and `end_slope`.
fn bevel_surface_at(coord: vec2<i32>, offset: vec2<f32>) -> f32 {
	let parameters = params();
	let height = bevel_height_between(coord, offset);
	var surface = height;

	if parameters.reshapes {
		var input = height;
		if parameters.style == 0u {
			input = 1. - (1. - height) / parameters.range;
		} else if parameters.style == 1u {
			input = height / parameters.range;
		}

		if input < 0. {
			surface = slope_contour(0.).a + parameters.start_slope * input;
		} else if input > 1. {
			surface = slope_contour(1.).a + parameters.end_slope * (input - 1.);
		} else {
			surface = slope_contour(input).a;
		}
	}

	if parameters.texture_depth == 0. {
		return surface;
	}
	return surface - parameters.texture_depth * bevel_texture_between(coord, offset);
}

// How much brighter than flat ground the light lights a bevel's surface rising `rise` texels for each unit of its height, negative where darker, matching the CPU's `bevel_shading`.
// Its slope is the difference across a texel's neighbors averaged over the three rows or columns they span, and if `antialiased`, nine samples toward the right and lower neighbors are averaged.
// With `amount` 1 or 2, it's instead the highlight or shadow that makes, matching `bevel_lighting`.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let light = vec3<f32>(parameters.light_x, parameters.light_y, parameters.light_z);
	let samples = select(1, 3, parameters.antialiased);

	var total = 0.;
	for (var sample_y = 0; sample_y < samples; sample_y++) {
		for (var sample_x = 0; sample_x < samples; sample_x++) {
			let offset = vec2<f32>(f32(sample_x), f32(sample_y)) / 3.;

			var across = 0.;
			var down = 0.;
			for (var neighbor_y = -1; neighbor_y <= 1; neighbor_y++) {
				for (var neighbor_x = -1; neighbor_x <= 1; neighbor_x++) {
					if neighbor_x != 0 || neighbor_y != 0 {
						let surface = bevel_surface_at(coord + vec2<i32>(neighbor_x, neighbor_y), offset);
						across += f32(neighbor_x) * surface;
						down += f32(neighbor_y) * surface;
					}
				}
			}

			let gradient = vec2<f32>(across, down) * parameters.rise / 6.;
			total += clamp(dot(normalize(vec3<f32>(-gradient, 1.)), light), 0., 1.);
		}
	}
	let brighter = total / f32(samples * samples) - light.z;

	switch parameters.amount {
		case 1u: {
			return vec4<f32>(bevel_amount_of(brighter, light.z, false));
		}
		case 2u: {
			return vec4<f32>(bevel_amount_of(brighter, light.z, true));
		}
		default: {
			return vec4<f32>(brighter);
		}
	}
}
