// The cell of the grid of `cell_size` with a corner at `corner` (in the frame's local space) holding a point there, nudged by `nudge` toward the frame's far corner, matching `pixelate_cells`
fn pixelate_cell_at(local: vec2<f32>) -> vec2<f32> {
	let parameters = params();
	let corner = vec2<f32>(parameters.corner[0], parameters.corner[1]);
	let nudge = vec2<f32>(parameters.nudge[0], parameters.nudge[1]);
	return floor((local + nudge - corner) / parameters.cell_size);
}

// The average of the content (input 0) within each of the table's cells, `count` across and down from `first`, those within the frame in the first half of its rows and those past it in the second.
// A cell holding no texels gives a negative alpha, for the texels to keep their own colors.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let frame = frame_of(parameters.texels_to_local, parameters.local_to_texels, parameters.half_size);
	let rows = i32(parameters.count[1]);
	let within = coord.y < rows;
	let cell = vec2<f32>(f32(parameters.first[0] + coord.x), f32(parameters.first[1] + coord.y % rows));

	let corner = vec2<f32>(parameters.corner[0], parameters.corner[1]);
	let start = corner + cell * parameters.cell_size;
	let span = texel_span(frame, start, start + parameters.cell_size);

	var sum = vec4<f32>(0.);
	var counted = 0.;
	for (var y = span.first.y; y <= span.last.y; y += span.stride) {
		for (var x = span.first.x; x <= span.last.x; x += span.stride) {
			let local = transform_point(frame.texels_to_local, vec2<f32>(f32(x), f32(y)) + 0.5);
			if all(pixelate_cell_at(local) == cell) && within_frame(frame, local) == within {
				sum += input_0_load(vec2<i32>(x, y));
				counted += 1.;
			}
		}
	}
	if counted <= 0. {
		return vec4<f32>(0., 0., 0., -1.);
	}
	return sum / counted;
}
