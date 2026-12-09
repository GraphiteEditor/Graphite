// The coverage of the area outside the footprint of the content (input 0), with its edge falling within the texels bordering it by their alpha relative to the largest beside them,
// matching `feather_parts`. The footprint is where the alpha exceeds `footprint_alpha`.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let footprint_alpha = params().footprint_alpha;
	let size = input_0_size();
	let alpha = input_0_load(coord).a;
	if alpha <= footprint_alpha {
		return vec4<f32>(1.);
	}

	var borders_absence = false;
	var largest = alpha;
	for (var neighbor_y = -1; neighbor_y <= 1; neighbor_y++) {
		for (var neighbor_x = -1; neighbor_x <= 1; neighbor_x++) {
			let neighbor = coord + vec2<i32>(neighbor_x, neighbor_y);
			if any(neighbor < vec2<i32>(0)) || any(neighbor >= size) {
				continue;
			}
			let neighbor_alpha = input_0_load(neighbor).a;
			borders_absence = borders_absence || neighbor_alpha <= footprint_alpha;
			largest = max(largest, neighbor_alpha);
		}
	}
	return vec4<f32>(select(0., 1. - min(alpha / largest, 1.), borders_absence));
}
