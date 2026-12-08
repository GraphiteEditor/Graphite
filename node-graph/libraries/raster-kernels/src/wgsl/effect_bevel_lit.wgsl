// A texel of a bevel's surface (input 0, its height plus a half), held at the edges of the image
fn bevel_surface_at(coord: vec2<i32>) -> f32 {
	let last = input_0_size() - vec2<i32>(1);
	return input_0_load(clamp(coord, vec2<i32>(0), last)).a;
}

// How much brighter than flat ground the light lights a bevel's surface rising `rise` texels for each unit of its height, negative where darker, matching the CPU's `bevel_shading`.
// Its slope is the difference across a texel's neighbors averaged over the three rows or columns they span.
// With `amount` 1 or 2, it's instead the highlight or shadow that makes, matching `bevel_lighting`.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let light = vec3<f32>(parameters.light_x, parameters.light_y, parameters.light_z);

	var across = 0.;
	var down = 0.;
	for (var neighbor_y = -1; neighbor_y <= 1; neighbor_y++) {
		for (var neighbor_x = -1; neighbor_x <= 1; neighbor_x++) {
			if neighbor_x != 0 || neighbor_y != 0 {
				let surface = bevel_surface_at(coord + vec2<i32>(neighbor_x, neighbor_y));
				across += f32(neighbor_x) * surface;
				down += f32(neighbor_y) * surface;
			}
		}
	}
	let gradient = vec2<f32>(across, down) * parameters.rise / 6.;
	let brighter = clamp(dot(normalize(vec3<f32>(-gradient, 1.)), light), 0., 1.) - light.z;

	switch parameters.amount {
		case 1u: {
			return vec4<f32>(select(0., clamp(brighter / (1. - light.z), 0., 1.), light.z < 1.));
		}
		case 2u: {
			return vec4<f32>(select(0., clamp(-brighter / light.z, 0., 1.), light.z > 0.));
		}
		default: {
			return vec4<f32>(brighter);
		}
	}
}
