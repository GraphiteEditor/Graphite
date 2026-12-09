// The helpers the filters share for reading their taps and the opaque colors they work on

// The tap at `index` of the `taps` table: its shift in texels (xy) and its weights (zw)
fn tap(index: u32) -> vec4<f32> {
	return textureLoad(taps_texture, vec2<i32>(i32(index), 0), 0);
}

// A texel of the colors (input 0) a filter reads, with an alpha of 1 where there's one, or beyond the edges nothing, or with `beyond` at or above 0 the opaque gray of that level
fn filter_color_at(pixel: vec2<i32>, beyond: f32) -> vec4<f32> {
	if any(pixel < vec2<i32>(0)) || any(pixel >= input_0_size()) {
		return select(vec4<f32>(0.), vec4<f32>(vec3<f32>(beyond), 1.), beyond >= 0.);
	}
	return input_0_load(pixel);
}

// The texels (input 0) at a position in texels from the first texel's center, interpolated between the four around it, read beyond the edges as `filter_color_at` reads them
fn filter_texel_between(position: vec2<f32>, beyond: f32) -> vec4<f32> {
	let whole = floor(position);
	let fraction = position - whole;
	let pixel = vec2<i32>(whole);

	let top = mix(filter_color_at(pixel, beyond), filter_color_at(pixel + vec2<i32>(1, 0), beyond), fraction.x);
	let bottom = mix(filter_color_at(pixel + vec2<i32>(0, 1), beyond), filter_color_at(pixel + vec2<i32>(1, 1), beyond), fraction.x);
	return mix(top, bottom, fraction.y);
}

// The colors at a position in texels from the first texel's center, interpolated between those of the four texels around it with a color
fn filter_color_between(position: vec2<f32>, beyond: f32) -> vec3<f32> {
	let between = filter_texel_between(position, beyond);
	return select(vec3<f32>(0.), between.rgb / between.a, between.a > 0.);
}
