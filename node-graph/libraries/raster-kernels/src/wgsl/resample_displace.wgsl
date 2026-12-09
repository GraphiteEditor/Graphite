// Matching `DISPLACEMENT_NEUTRAL_LEVEL` and `SVG_LUMINANCE_WEIGHTS`
const DISPLACEMENT_NEUTRAL_LEVEL: f32 = 128.;
const SVG_LUMINANCE_WEIGHTS: vec3<f32> = vec3<f32>(0.2125, 0.7154, 0.0721);

// A wave's undulation at `cycles` into it, from -1 to 1, for its type (0 sine, 1 triangle, 2 square), matching `wave_shape`
fn wave_shape(wave_type: u32, cycles: f32) -> f32 {
	let phase = fract(cycles);
	if wave_type == 0u {
		return sin(2. * PI * phase);
	}
	if wave_type == 1u {
		return 1. - 4. * abs(fract(phase + 0.25) - 0.5);
	}
	return select(-1., 1., phase < 0.5);
}

// How far a procedural field moves the point `local` (in the frame's local space, with each phase at the frame's center), matching `DisplacementField::displacer`:
// for `field` 1, a ripple with `strength` the amplitude of each of its waves in `waves` (each its direction, frequency, and phase), and for 2, a wave scaled by `scale`,
// with each of its generators' wavelength, amplitude, and phases across and down in `waves`
fn field_displacement(local: vec2<f32>) -> vec2<f32> {
	let parameters = params();
	var moved = vec2<f32>(0.);
	if parameters.field == 1u {
		for (var wave = 0u; wave < parameters.count; wave++) {
			let settings = textureLoad(waves_texture, vec2<i32>(i32(wave), 0), 0);
			moved += settings.xy * cos(2. * PI * fract(dot(settings.xy, local) * settings.z + settings.w));
		}
		return moved * parameters.strength;
	}

	for (var generator = 0u; generator < parameters.count; generator++) {
		let settings = textureLoad(waves_texture, vec2<i32>(i32(generator), 0), 0);
		let wavelength = settings.x;
		if wavelength == 0. {
			continue;
		}
		moved += vec2<f32>(wave_shape(parameters.wave_type, local.y / wavelength + settings.z), wave_shape(parameters.wave_type, local.x / wavelength + settings.w)) * settings.y;
	}
	return moved * vec2<f32>(parameters.scale[0], parameters.scale[1]);
}

// How many levels past the neutral one a displacement map's texel (straight linear, as the paints are drawn) lies, by the luminance an SVG luminance mask reads of its premultiplied gamma-encoded channels,
// seen over the neutral level where it's translucent, matching `displacement_amount`
fn displacement_map_levels(map: vec4<f32>) -> f32 {
	let channels = linear_to_srgb(max(map.rgb, vec3<f32>(0.))) * map.a;
	let luminance = clamp(dot(channels, SVG_LUMINANCE_WEIGHTS), 0., 1.);
	return luminance * 255. + DISPLACEMENT_NEUTRAL_LEVEL * (1. - map.a) - DISPLACEMENT_NEUTRAL_LEVEL;
}

// How far a displacement moves the texel at `texel`, at `local` in the frame's local space: for `field` 0, by the displacement map there (input 1), and a second (input 2) if `maps` is 2,
// each level past the neutral one moving the source `first` and `second` units of the frame's local space, or else by a procedural field
fn displacement_at(texel: vec2<i32>, local: vec2<f32>) -> vec2<f32> {
	let parameters = params();
	if parameters.field == 0u {
		var moved = displacement_map_levels(input_1_load(texel)) * vec2<f32>(parameters.first[0], parameters.first[1]);
		if parameters.maps == 2u {
			moved += displacement_map_levels(input_2_load(texel)) * vec2<f32>(parameters.second[0], parameters.second[1]);
		}
		return moved;
	}
	return field_displacement(local);
}

// Moves each texel by a displacement, reading past the frame by the edge mode `edge_mode` (0 pad, 1 reflect, 2 repeat, 3 clear, a texel reaching `texel_extent` along the frame's sides and half of one `half_texel`), matching `DisplacementField` and `source_within_frame`.
// The modes that keep the content within the frame keep what lies outside it there too, moved by the same displacement, and mix the texels the frame's edge cuts through by how much of them it covers.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let frame = frame_of(parameters.texels_to_local, parameters.local_to_texels, parameters.half_size);
	let position = vec2<f32>(coord) + 0.5;
	let local = transform_point(frame.texels_to_local, position);
	let half = frame.half_size;
	let half_texel = vec2<f32>(parameters.half_texel[0], parameters.half_texel[1]);
	let texel_extent = vec2<f32>(parameters.texel_extent[0], parameters.texel_extent[1]);
	let mode = parameters.edge_mode;
	if mode == 3u {
		return sample_bilinear(transform_point(frame.local_to_texels, local + displacement_at(coord, local)));
	}

	let covered = frame_coverage(local, half, half_texel);
	let coverage = covered.x * covered.y;
	var read = vec4<f32>(0.);
	var beside_share = 0.;
	if coverage >= NEGLIGIBLE_COVERAGE {
		// The reads kept within the frame lie a texel's extent in from its sides, which a turned texel reaches farther along than half a texel
		let within = clamp(local, -half, half);
		let point = within + displacement_at(coord, within);
		let inset = min(texel_extent, half);
		let low = -half + inset;
		let high = half - inset;
		var near = clamp(point, low, high);
		var far = near;
		var toward_far = vec2<f32>(0.);
		if mode == 1u {
			// Folded back and forth across the frame, which repeats over twice its size
			let period = 4. * half;
			near = clamp(half - abs(point + half - floor((point + half) / period) * period - 2. * half), low, high);
			far = near;
		}
		if mode == 2u {
			// Within a texel's extent of a side, a wrapped source mixes the texels just inside it with those just inside the opposite side
			let wrapped = point + half - floor((point + half) / (2. * half)) * (2. * half) - half;
			let above = wrapped > high;
			let below = wrapped < low;
			near = select(select(wrapped, low, below), high, above);
			far = select(select(wrapped, high, below), low, above);
			toward_far = select(select(vec2<f32>(0.), (low - wrapped) / (2. * inset), below), (wrapped - high) / (2. * inset), above);
		}

		// Up to four reads mixed across the sides
		for (var corner = 0; corner < 4; corner++) {
			let toward = vec2<f32>(f32(corner % 2), f32(corner / 2));
			let weights = mix(1. - toward_far, toward_far, toward);
			let weight = weights.x * weights.y;
			if weight > 0. {
				let side_read = sample_bilinear_on_side(frame, transform_point(frame.local_to_texels, mix(near, far, toward)), texel_extent, half_texel, true);
				read += side_read.color * weight;
				beside_share += side_read.beside_share * weight;
			}
		}
	}

	// What lies past the frame, read after the reads within, as those of content too thin to cover any texel wholly take it back out
	var outside = vec4<f32>(0.);
	if coverage < 1. || beside_share > 0. {
		let pushed = pushed_out_of_frame(local + displacement_at(coord, local), half, texel_extent);
		outside = sample_bilinear_on_side(frame, transform_point(frame.local_to_texels, pushed), texel_extent, half_texel, false).color;
	}
	if coverage < NEGLIGIBLE_COVERAGE {
		return outside;
	}

	read = held_at_opaque(read - outside * beside_share);
	return mix(outside, read, coverage);
}
