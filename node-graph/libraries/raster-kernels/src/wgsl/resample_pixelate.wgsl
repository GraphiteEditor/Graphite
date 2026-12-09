// Each texel of the content (input 0) filled with the average of the cell holding it on its side of the frame's edge, from the table of averages (input 1), matching `pixelate_cells`.
// A texel of a cell the table misses or that holds none keeps its own color.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let frame = frame_of(parameters.texels_to_local, parameters.local_to_texels, parameters.half_size);
	let own = input_0_load(coord);
	let local = transform_point(frame.texels_to_local, vec2<f32>(coord) + 0.5);

	let corner = vec2<f32>(parameters.corner[0], parameters.corner[1]);
	let nudge = vec2<f32>(parameters.nudge[0], parameters.nudge[1]);
	let cell = floor((local + nudge - corner) / parameters.cell_size);
	let index = cell - vec2<f32>(f32(parameters.first[0]), f32(parameters.first[1]));
	let count = vec2<f32>(f32(parameters.count[0]), f32(parameters.count[1]));
	if any(index < vec2<f32>(0.)) || any(index >= count) {
		return own;
	}

	let row = i32(index.y) + select(i32(parameters.count[1]), 0, within_frame(frame, local));
	let average = input_1_load(vec2<i32>(i32(index.x), row));
	return select(average, own, average.a < 0.);
}
