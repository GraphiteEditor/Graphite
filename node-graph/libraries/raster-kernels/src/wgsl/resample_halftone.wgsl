// Each texel's white ground inked by the dots of the cells around it on each channel's screen, from the table of dots (input 1), keeping the content's (input 0) alpha, matching `halftoned`.
// The dots' radii on the texel's side of the frame's edge ink it, each by its share of the texel found from subsamples that ramp across its edge, so where dots overlap their shares multiply.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let frame = frame_of(parameters.texels_to_local, parameters.local_to_texels, parameters.half_size);
	let alpha = input_0_load(coord).a;
	let local = transform_point(frame.texels_to_local, vec2<f32>(coord) + 0.5);
	let side = select(1, 0, within_frame(frame, local));
	let origin = vec2<f32>(parameters.origin[0], parameters.origin[1]);

	// Subsamples ramp across a dot's edge so its share of the texel changes smoothly with its radius, and dots farther than the texel reaches have none
	let subsample_step = mat2x2<f32>(frame.texels_to_local[0], frame.texels_to_local[1]) * (1. / f32(HALFTONE_SUBSAMPLES));
	let texel_corner = local - mat2x2<f32>(frame.texels_to_local[0], frame.texels_to_local[1]) * vec2<f32>(0.5);
	let subsample_width = (length(subsample_step[0]) + length(subsample_step[1])) / 2.;
	let texel_reach = (length(frame.texels_to_local[0]) + length(frame.texels_to_local[1])) / 2.;
	let reach = i32(parameters.neighborhood);
	let rows = i32(parameters.count[1]);
	let count = vec2<i32>(i32(parameters.count[0]), rows);

	var white = vec3<f32>(1.);
	for (var channel = 0u; channel < 3u; channel++) {
		let nearest = lattice_cell_at(channel, local - origin);
		let first = vec2<f32>(f32(parameters.first[2u * channel]), f32(parameters.first[2u * channel + 1u]));
		for (var down = -reach; down <= reach; down++) {
			for (var across = -reach; across <= reach; across++) {
				let index = vec2<i32>(nearest - first) + vec2<i32>(across, down);
				if any(index < vec2<i32>(0)) || any(index >= count) {
					continue;
				}
				let entry = input_1_load(vec2<i32>(index.x, index.y + i32(channel) * rows));
				let center = entry.xy;
				let radius = entry[2 + side];
				if radius <= 0. || distance(center, local) >= radius + texel_reach {
					continue;
				}

				// A dot smaller than a subsample covers no more of it than its own area, so it fades away as it shrinks
				let most = PI * radius * radius / (subsample_width * subsample_width);
				var covered = 0.;
				for (var y = 0u; y < HALFTONE_SUBSAMPLES; y++) {
					for (var x = 0u; x < HALFTONE_SUBSAMPLES; x++) {
						let point = texel_corner + subsample_step * vec2<f32>(f32(x) + 0.5, f32(y) + 0.5);
						covered += min(clamp((radius - distance(center, point)) / subsample_width + 0.5, 0., 1.), most);
					}
				}
				white[channel] *= 1. - covered / f32(HALFTONE_SUBSAMPLES * HALFTONE_SUBSAMPLES);
			}
		}
	}
	return vec4<f32>(white * alpha, alpha);
}
