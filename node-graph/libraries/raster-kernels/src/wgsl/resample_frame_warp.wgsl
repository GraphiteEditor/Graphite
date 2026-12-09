// Spherize's bend of a distance from 0 to 1 by its `amount`, matching `spherize_bend`
fn spherize_bend(distance: f32, amount: f32) -> f32 {
	if amount >= 0. {
		return distance + amount * ((2. / PI) * asin(distance) - distance);
	}
	return distance - amount * (sin(PI / 2. * distance) - distance);
}

// Where a warp within the frame reads the point at `local` from (`kind` 0 for Twirl, 1 Pinch, 2 Spherize, 3 Polar Coordinates, with its settings in `setting` and `mode`), matching `FrameWarp::source`
fn frame_warp_source(local: vec2<f32>, half: vec2<f32>) -> vec2<f32> {
	let parameters = params();
	let setting = parameters.setting;
	let normalized = local / half;

	switch parameters.kind {
		case 0u: {
			let distance = length(normalized);
			if distance >= 1. {
				return local;
			}
			let falloff = 1. - distance;
			return rotated(normalized, -setting * falloff * falloff) * half;
		}
		case 1u: {
			let distance_squared = dot(normalized, normalized);
			if distance_squared >= 1. {
				return local;
			}
			let falloff = 1. - distance_squared;
			return local * (1. + setting * falloff * falloff);
		}
		case 2u: {
			// Its `mode` is 0 for a sphere and 1 for a cylinder
			if parameters.mode < 0.5 {
				let distance = length(normalized);
				if distance >= 1. || distance <= 0. {
					return local;
				}
				return local * (spherize_bend(distance, setting) / distance);
			}
			if abs(normalized.x) >= 1. {
				return local;
			}
			return vec2<f32>(sign(normalized.x) * spherize_bend(abs(normalized.x), setting) * half.x, local.y);
		}
		default: {
			if setting < 0.5 {
				let angle = select(atan2(normalized.x, normalized.y), 0., all(normalized == vec2<f32>(0.)));
				return vec2<f32>(angle / PI, length(normalized) * 2. - 1.) * half;
			}
			let angle = normalized.x * PI;
			let distance = (normalized.y + 1.) / 2.;
			return vec2<f32>(sin(angle), cos(angle)) * distance * half;
		}
	}
}

// A warp relative to the frame, matching `FrameWarp`. Twirl, Pinch, and Spherize carry every texel, leaving what lies past their ellipse or band as it is.
// Polar Coordinates reads only the texels the frame covers wholly (see `sample_bilinear_on_side`, a texel reaching `texel_extent` along its sides and half of one `half_texel`) and clears what lies outside it, fading those its edge cuts through by how much it covers.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let frame = frame_of(parameters.texels_to_local, parameters.local_to_texels, parameters.half_size);
	let position = vec2<f32>(coord) + 0.5;
	let local = transform_point(frame.texels_to_local, position);
	let half = frame.half_size;
	if parameters.kind != 3u {
		let point = frame_warp_source(local, half);
		if all(point == local) {
			return texel_or_transparent(coord);
		}
		return sample_bilinear(transform_point(frame.local_to_texels, point));
	}

	let half_texel = vec2<f32>(parameters.half_texel[0], parameters.half_texel[1]);
	let covered = frame_coverage(local, half, half_texel);
	let coverage = covered.x * covered.y;
	if coverage < NEGLIGIBLE_COVERAGE {
		return vec4<f32>(0.);
	}

	// The reads lie a texel's extent in from the frame's sides, which a turned texel reaches farther along than half a texel
	let point = frame_warp_source(clamp(local, -half, half), half);
	let texel_extent = vec2<f32>(parameters.texel_extent[0], parameters.texel_extent[1]);
	let inset = min(texel_extent, half);
	let low = -half + inset;
	let high = half - inset;
	let near = clamp(point, low, high);
	var far = near;
	var toward_far = 0.;

	// Wrapping meets the frame's left and right sides at the seam straight up from the center, so it reads across them
	let wrap = parameters.setting < 0.5;
	if wrap && point.x > high.x {
		far.x = low.x;
		toward_far = (point.x - high.x) / (2. * inset.x);
	} else if wrap && point.x < low.x {
		far.x = high.x;
		toward_far = (low.x - point.x) / (2. * inset.x);
	}

	var read = vec4<f32>(0.);
	for (var side = 0; side < 2; side++) {
		let weight = select(1. - toward_far, toward_far, side == 1);
		if weight > 0. {
			read += sample_bilinear_on_side(frame, transform_point(frame.local_to_texels, select(near, far, side == 1)), texel_extent, half_texel, true).color * weight;
		}
	}

	// Only wrapping's rim fades, where its source passes the bottom side
	let fade = select(1., clamp(0.5 + (half.y - point.y) / (2. * half_texel.y), 0., 1.), wrap);
	return held_at_opaque(read) * fade * coverage;
}
