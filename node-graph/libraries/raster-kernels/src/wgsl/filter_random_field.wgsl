// The random fields the random field filters draw from, one value per cell of the effect space, which fixes them to the content, matching the CPU's `FieldSampling` and `field_values`

// PCG3D from Jarzynski and Olano's "Hash Functions for GPU Rendering", matching the CPU's `pcg3d`
fn field_pcg3d(input: vec3<u32>) -> vec3<u32> {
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

// Values strictly between 0 and 1 from the top 23 bits of each hash, which an f32 holds exactly with the half added, matching the CPU's `unit_interval`
fn unit_interval(hash: vec3<u32>) -> vec3<f32> {
	return (vec3<f32>(hash >> vec3<u32>(9u)) + 0.5) / 8388608.;
}

// The three values the field of the `seed` holds at the cell under the point `offset` texels from the middle of the texel at `coord`
fn field_values(coord: vec2<i32>, offset: vec2<f32>, seed: u32) -> vec3<f32> {
	let sampling = params().sampling;
	let axes = mat2x2<f32>(vec2<f32>(sampling.axis_x_x, sampling.axis_x_y), vec2<f32>(sampling.axis_y_x, sampling.axis_y_y));
	let position = vec2<f32>(coord) + 0.5 + offset;
	let cell = vec2<i32>(sampling.origin_cell_x, sampling.origin_cell_y) + vec2<i32>(floor(vec2<f32>(sampling.origin_fraction_x, sampling.origin_fraction_y) + axes * position));
	return unit_interval(field_pcg3d(vec3<u32>(bitcast<vec2<u32>>(cell), seed)));
}

// How many samples a texel takes along each axis
fn sample_counts() -> vec2<u32> {
	let sampling = params().sampling;
	return vec2<u32>(sampling.count_x, sampling.count_y);
}

// The offset in texels of a texel's sample in `column` and `row`, spread as far as the sampling's spreads from the first to the last
fn sample_offset(column: u32, row: u32) -> vec2<f32> {
	let sampling = params().sampling;
	let counts = vec2<f32>(sample_counts());
	return ((vec2<f32>(f32(column), f32(row)) + 0.5) / counts - 0.5) * vec2<f32>(sampling.spread_x, sampling.spread_y);
}
