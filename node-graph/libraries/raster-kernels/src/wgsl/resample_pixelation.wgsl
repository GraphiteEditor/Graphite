// The helpers of the pixelations, which average the content over the cells of a grid or the squares of halftone dots, matching `MAX_AVERAGED_PIXELS`

const MAX_AVERAGED_TEXELS: f32 = 65536.;

// The bounds in texels, clamped to the input, of the parallelogram the frame's local space places from `start` to `end` there
struct TexelSpan {
	first: vec2<i32>,
	last: vec2<i32>,
	stride: i32,
}

fn texel_span(frame: Frame, start: vec2<f32>, end: vec2<f32>) -> TexelSpan {
	let corners = array<vec2<f32>, 4>(
		transform_point(frame.local_to_texels, start),
		transform_point(frame.local_to_texels, vec2<f32>(end.x, start.y)),
		transform_point(frame.local_to_texels, vec2<f32>(start.x, end.y)),
		transform_point(frame.local_to_texels, end),
	);
	let low = min(min(corners[0], corners[1]), min(corners[2], corners[3]));
	let high = max(max(corners[0], corners[1]), max(corners[2], corners[3]));
	let first = max(vec2<i32>(floor(low)), vec2<i32>(0));
	let last = min(vec2<i32>(ceil(high)), input_0_size() - 1);

	// Past the most texels it averages, it samples them evenly spread
	let extent = vec2<f32>(max(last - first + 1, vec2<i32>(0)));
	let stride = max(i32(ceil(sqrt(extent.x * extent.y / MAX_AVERAGED_TEXELS))), 1);
	return TexelSpan(first, last, stride);
}

// Whether the texel centered at `local` lies within the frame, which keeps the averages of the cells and dots it cuts on its side of its edge
fn within_frame(frame: Frame, local: vec2<f32>) -> bool {
	return all(abs(local) <= frame.half_size);
}
