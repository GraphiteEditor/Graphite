// Each dot of the three screens in the table, `count` across and down from each screen's `first` cell, a screen's rows after another's: its center in the frame's local space,
// and its radii within the frame and past it, from how dark its channel of the content (input 0) is over white within the square around its center on that side of the frame's edge, matching `halftoned`
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let frame = frame_of(parameters.texels_to_local, parameters.local_to_texels, parameters.half_size);
	let rows = i32(parameters.count[1]);
	let channel = u32(coord.y / rows);
	let cell = vec2<f32>(f32(parameters.first[2u * channel] + coord.x), f32(parameters.first[2u * channel + 1u] + coord.y % rows));

	let origin = vec2<f32>(parameters.origin[0], parameters.origin[1]);
	let center = dot_center(channel, cell) + origin;
	let radius = parameters.side / sqrt(2.);
	let nudge = vec2<f32>(parameters.nudge[0], parameters.nudge[1]);
	let span = texel_span(frame, center - radius, center + radius);

	var sums = array<vec4<f32>, 2>(vec4<f32>(0.), vec4<f32>(0.));
	var counted = array<f32, 2>(0., 0.);
	for (var y = span.first.y; y <= span.last.y; y += span.stride) {
		for (var x = span.first.x; x <= span.last.x; x += span.stride) {
			let local = transform_point(frame.texels_to_local, vec2<f32>(f32(x), f32(y)) + 0.5);
			let offset = local - center + nudge;
			if all(offset >= vec2<f32>(-radius)) && all(offset < vec2<f32>(radius)) {
				let side = select(1, 0, within_frame(frame, local));
				sums[side] += input_0_load(vec2<i32>(x, y));
				counted[side] += 1.;
			}
		}
	}

	var radii = vec2<f32>(0.);
	for (var side = 0; side < 2; side++) {
		var over_white = 1.;
		if counted[side] > 0. {
			let average = sums[side] / counted[side];
			over_white = average[channel] + 1. - average.a;
		}
		radii[side] = halftone_dot_radius(1. - over_white, parameters.side);
	}
	return vec4<f32>(center, radii);
}
