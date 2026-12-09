// A masked box blur's running sums (a summed-area table) count each channel in whole steps, as a low digit below this and a high digit counting how many of it the sum holds.
// f32 holds whole numbers below 2^24 exactly, so adding 16 low digits, or 4 high digits below 2^22, stays exact at any image size.
const RUNNING_SUM_DIGIT: f32 = 1048576.;

// The running sums (input 2) over the texels above and left of a corner between texels, none along the top and left edges
fn running_sums_at(corner: vec2<i32>) -> vec4<f32> {
	if any(corner <= vec2<i32>(0)) {
		return vec4<f32>(0.);
	}
	return input_2_load(corner - vec2<i32>(1));
}

// The two channels' counts over the texels from `start` up to `end`, within the image, exact until each one's digits join
fn counts_within(start: vec2<i32>, end: vec2<i32>) -> vec2<f32> {
	let outer = running_sums_at(end) + running_sums_at(start);
	let digits = outer - (running_sums_at(vec2<i32>(start.x, end.y)) + running_sums_at(vec2<i32>(end.x, start.y)));
	return digits.yw * RUNNING_SUM_DIGIT + digits.xz;
}

// Along one axis of `size` texels, the start and end of the span that `part` 0 (before the image), 1 (within it), or 2 (after it) takes of the texels from `start` up to `end`,
// and how many times it counts them, repeating the first texel before the image and the last after it
fn continued_span(part: i32, start: i32, end: i32, size: i32) -> vec3<i32> {
	let inner_start = clamp(start, 0, size);
	let inner_end = clamp(end, 0, size);
	if part == 0 {
		return vec3<i32>(0, 1, inner_start - start);
	}
	if part == 2 {
		return vec3<i32>(size - 1, size, end - inner_end);
	}
	return vec3<i32>(inner_start, inner_end, 1);
}

// The two channels' counts over the texels from `start` up to `end`, with those past the edges repeating the nearest edge texel
fn counts_continued(start: vec2<i32>, end: vec2<i32>) -> vec2<f32> {
	let size = input_2_size();

	var counts = vec2<f32>(0.);
	for (var row = 0; row < 3; row++) {
		for (var column = 0; column < 3; column++) {
			let columns = continued_span(column, start.x, end.x, size.x);
			let rows = continued_span(row, start.y, end.y, size.y);
			if columns.z <= 0 || rows.z <= 0 {
				continue;
			}
			counts += f32(columns.z) * f32(rows.z) * counts_within(vec2<i32>(columns.x, rows.x), vec2<i32>(columns.y, rows.y));
		}
	}
	return counts;
}

// Box blurs two channels of each texel by its own half width, the fraction of the `radius` in texels its map's luminance (input 1) gives, matching the CPU's `variable_box_blur` on master.
// The first pass (`pair` 0) blurs red and green, and the second blue and alpha, taking red and green from the first (input 0), encoding to gamma if `linear`.
// The running sums (input 2) count in `scale` steps, and texels of no luminance keep their color (input 0).
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let luminance = input_1_load(coord).a;
	if luminance <= 0. {
		return input_0_load(coord);
	}

	// A fractional half width mixes the boxes of the whole half widths either side by that fraction along each axis
	let half_width = luminance * vec2<f32>(parameters.radius_x, parameters.radius_y);
	let whole = floor(half_width);
	let fraction = half_width - whole;
	var counts = vec2<f32>(0.);
	for (var corner = 0; corner < 4; corner++) {
		let wider = vec2<i32>(corner & 1, corner >> 1u);
		let weights = mix(1. - fraction, fraction, vec2<f32>(wider));
		if weights.x * weights.y <= 0. {
			continue;
		}

		let reach = vec2<i32>(whole) + wider;
		counts += weights.x * weights.y * counts_continued(coord - reach, coord + reach + vec2<i32>(1));
	}
	let average = counts / ((2. * half_width.x + 1.) * (2. * half_width.y + 1.) * parameters.scale);

	if parameters.pair == 0u {
		return vec4<f32>(average, 0., 0.);
	}
	let color = vec4<f32>(input_0_load(coord).rg, average);
	if !parameters.linear {
		return color;
	}
	if color.a <= 0. {
		return vec4<f32>(0.);
	}
	return vec4<f32>(linear_to_srgb(max(color.rgb / color.a, vec3<f32>(0.))) * color.a, color.a);
}
