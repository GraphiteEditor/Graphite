// The passes that resample an item's content from elsewhere than nearby, like blurs along lines and arcs.
// They join the effect passes' module, sharing its parameters and inputs, and read their frame from the start of the tap array (see `frame_parameters`).

// The source's texel, or transparency past its edges
fn texel_or_transparent(texel: vec2<i32>) -> vec4<f32> {
	let size = vec2<i32>(textureDimensions(source));
	if any(texel < vec2<i32>(0)) || any(texel >= size) {
		return vec4<f32>(0.);
	}
	return textureLoad(source, texel, 0);
}

// The source at a point in texels, interpolated between the four texel centers around it, with transparency past the edges, matching the CPU's `sample_bilinear`
fn sample_bilinear(point: vec2<f32>) -> vec4<f32> {
	let position = point - 0.5;
	let base = floor(position);
	let fraction = position - base;
	let texel = vec2<i32>(base);

	let top = mix(texel_or_transparent(texel), texel_or_transparent(texel + vec2<i32>(1, 0)), fraction.x);
	let bottom = mix(texel_or_transparent(texel + vec2<i32>(0, 1)), texel_or_transparent(texel + vec2<i32>(1, 1)), fraction.x);
	return mix(top, bottom, fraction.y);
}

// The Keys cubic convolution kernel with a = -0.75, matching the CPU's `keys_cubic`
fn keys_cubic(value: f32) -> f32 {
	let a = -0.75;
	let x = abs(value);
	if x < 1. {
		return (a + 2.) * x * x * x - (a + 3.) * x * x + 1.;
	}
	if x < 2. {
		return a * x * x * x - 5. * a * x * x + 8. * a * x - 4. * a;
	}
	return 0.;
}

// Premultiplied channels clipped to what they can hold: alpha from 0 to 1, and color from 0 to the alpha
fn clipped(color: vec4<f32>) -> vec4<f32> {
	let alpha = clamp(color.a, 0., 1.);
	return vec4<f32>(clamp(color.rgb, vec3<f32>(0.), vec3<f32>(alpha)), alpha);
}

// A motion blur's passes measure texels along the major axis (x) and across it (y), which are the texture's y and x when `values.z` is 1.
// The line moves `values.x` across the minor axis per texel along the major axis, less the fraction `values.y` that measures it from the content's origin, matching the CPU's `MotionBlurShear`.
fn motion_axes(position: vec2<f32>) -> vec2<i32> {
	let texel = vec2<i32>(position);
	if parameters.values.z > 0.5 {
		return vec2<i32>(texel.y, texel.x);
	}
	return texel;
}

fn motion_load(major: i32, minor: i32) -> vec4<f32> {
	if parameters.values.z > 0.5 {
		return texel_or_transparent(vec2<i32>(minor, major));
	}
	return texel_or_transparent(vec2<i32>(major, minor));
}

// How far the shear moves the column (or row) at `major`, as whole texels (x) and the fraction left over (y)
fn motion_shift(major: i32) -> vec2<f32> {
	let shift = parameters.values.x * (f32(major) + 0.5) - parameters.values.y;
	let whole = floor(shift);
	return vec2<f32>(whole, shift - whole);
}

// Moves each column across the minor axis by the fraction of its shift
@fragment
fn motion_shear(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let axes = motion_axes(position.xy);
	let fraction = motion_shift(axes.x).y;

	var sum = vec4<f32>(0.);
	for (var offset = -1; offset <= 2; offset++) {
		sum += motion_load(axes.x, axes.y + offset) * keys_cubic(f32(offset) - fraction);
	}
	return clipped(sum);
}

// Averages the sheared texels along the line, in a box spanning `taps[0].x` to `taps[0].y` texels along the major axis, sampled `taps[0].z` apart
@fragment
fn motion_box(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let axes = motion_axes(position.xy);
	let span = parameters.taps[0].xy;
	let stride = parameters.taps[0].z;
	let whole = motion_shift(axes.x).x;

	let first = i32(floor((span.x + stride / 2.) / stride));
	let last = i32(ceil((span.y - stride / 2.) / stride));
	var sum = vec4<f32>(0.);
	var total = 0.;
	for (var index = first; index <= last; index++) {
		let offset = f32(index) * stride;
		let weight = min(span.y, offset + stride / 2.) - max(span.x, offset - stride / 2.);
		if weight > 0. {
			let major = axes.x + i32(offset);
			sum += motion_load(major, axes.y + i32(motion_shift(major).x - whole)) * weight;
			total += weight;
		}
	}
	return sum / max(total, 1e-6);
}

// Moves each column back by the fraction of its shift
@fragment
fn motion_unshear(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let axes = motion_axes(position.xy);
	let fraction = motion_shift(axes.x).y;

	var sum = vec4<f32>(0.);
	for (var offset = -2; offset <= 1; offset++) {
		sum += motion_load(axes.x, axes.y + offset) * keys_cubic(f32(offset) + fraction);
	}
	return clipped(sum);
}

// The frame of an effect relative to the content's extent, which `taps[0..4]` hold
struct Frame {
	// The map from texels into the frame's local space, measured in the effect space's units from its center
	texels_to_local: mat3x2<f32>,
	// The map from the frame's local space into texels
	local_to_texels: mat3x2<f32>,
	// Half the lengths of the frame's sides, in the effect space
	half_size: vec2<f32>,
}

fn frame_parameters() -> Frame {
	let taps = parameters.taps;
	return Frame(
		mat3x2<f32>(taps[0].xy, taps[0].zw, taps[1].xy),
		mat3x2<f32>(taps[1].zw, taps[2].xy, taps[2].zw),
		taps[3].xy,
	);
}

fn transform_point(transform: mat3x2<f32>, point: vec2<f32>) -> vec2<f32> {
	return transform * vec3<f32>(point, 1.);
}

// A radial blur around or through its center, spanning `values.x` (a spin's angle, or a zoom's share of the distance to the center),
// spinning with `values.y` 0 or zooming with 1, at up to `values.z` texels per unit of its circle's space along an arc, matching the CPU's `radial_blurred`.
// `taps[0..3]` hold the maps from texels into its circle's space, measured from the center, and back.
@fragment
fn radial_blur(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let taps = parameters.taps;
	let texels_to_center = mat3x2<f32>(taps[0].xy, taps[0].zw, taps[1].xy);
	let center_to_texels = mat3x2<f32>(taps[1].zw, taps[2].xy, taps[2].zw);
	let offset = transform_point(texels_to_center, position.xy);
	let extent = parameters.values.x;
	let spin = parameters.values.y < 0.5;
	let samples_along = length(offset) * extent * parameters.values.z * RADIAL_SAMPLES_PER_TEXEL;
	let count = u32(clamp(ceil(samples_along) + 1., 1., f32(MAX_RADIAL_SAMPLES)));

	var sum = vec4<f32>(0.);
	for (var index = 0u; index < count; index++) {
		// In the middle of an equal share of the arc or line, which runs from -0.5 to 0.5 and centers on the point
		let along = (f32(index) + 0.5) / f32(count) - 0.5;

		var point = offset * (1. - extent * along);
		if spin {
			let turn = vec2<f32>(cos(extent * along), sin(extent * along));
			point = vec2<f32>(turn.x * offset.x - turn.y * offset.y, turn.y * offset.x + turn.x * offset.y);
		}
		sum += sample_bilinear(transform_point(center_to_texels, point));
	}
	return sum / f32(count);
}

// Matching `RADIAL_SAMPLES_PER_PIXEL` and `MAX_RADIAL_SAMPLES`
const RADIAL_SAMPLES_PER_TEXEL: f32 = 2.;
const MAX_RADIAL_SAMPLES: u32 = 512u;

const PI: f32 = 3.14159265358979;

fn rotated(point: vec2<f32>, angle: f32) -> vec2<f32> {
	let turn = vec2<f32>(cos(angle), sin(angle));
	return vec2<f32>(turn.x * point.x - turn.y * point.y, turn.y * point.x + turn.x * point.y);
}

// Spherize's bend of a distance from 0 to 1 by its `amount`, matching the CPU's `spherize_bend`
fn spherize_bend(distance: f32, amount: f32) -> f32 {
	if amount >= 0. {
		return distance + amount * ((2. / PI) * asin(distance) - distance);
	}
	return distance - amount * (sin(PI / 2. * distance) - distance);
}

// Where a warp within the frame reads the point at `local` from (`values.x` 0 for Twirl, 1 Pinch, 2 Spherize, 3 Polar Coordinates, with its settings in `values.yz`), matching the CPU's `FrameWarp::source`
fn frame_warp_source(local: vec2<f32>, half: vec2<f32>) -> vec2<f32> {
	let kind = u32(parameters.values.x);
	let setting = parameters.values.y;
	let normalized = local / half;

	switch kind {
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
			// Its mode in `values.z` is 0 for a sphere and 1 for a cylinder
			if u32(parameters.values.z) == 0u {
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

// Matching `NEGLIGIBLE_COVERAGE` and `UNTOUCHED_COVERAGE`
const NEGLIGIBLE_COVERAGE: f32 = 1. / 65536.;
const UNTOUCHED_COVERAGE: f32 = 1. / 256.;

// How much of a texel centered at `local` the frame covers along each axis, ramping from 1 at `half_texel` within a side to 0 at `half_texel` past it, matching the CPU's `frame_coverage`
fn frame_coverage(local: vec2<f32>, half: vec2<f32>, half_texel: vec2<f32>) -> vec2<f32> {
	return clamp(0.5 + (half - abs(local)) / (2. * half_texel), vec2<f32>(0.), vec2<f32>(1.));
}

// Matching `CLIPPED_CORNERS`
const CLIPPED_CORNERS: i32 = 8;

// How much of the texel at `texel` (its corner) the frame covers, which reaches `texel_extent` along its sides: the share of its area left after clipping it by each of the frame's sides, matching the CPU's `pixel_area_within`
fn texel_area_within(frame: Frame, texel: vec2<f32>, texel_extent: vec2<f32>) -> f32 {
	let center = transform_point(frame.texels_to_local, texel + 0.5);
	let half = frame.half_size;

	// Wholly within the frame, or wholly past one of its sides
	if all(abs(center) + texel_extent <= half) {
		return 1.;
	}
	if any(abs(center) - texel_extent >= half) {
		return 0.;
	}

	// The texel's corners relative to its center, clipped by one side after another, each replacing the corners past it with where the edges cross it
	var corners = array<vec2<f32>, CLIPPED_CORNERS>(vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, -0.5), vec2<f32>(0.5, 0.5), vec2<f32>(-0.5, 0.5), vec2<f32>(0.), vec2<f32>(0.), vec2<f32>(0.), vec2<f32>(0.));
	var count = 4;
	for (var side = 0; side < 4; side++) {
		// How far past the side a corner lies, beyond the positive or negative end of the local axis it bounds (x for the first two sides, y for the others)
		let sign = select(1., -1., side % 2 == 1);
		let along_y = side >= 2;
		let row = select(vec2<f32>(frame.texels_to_local[0].x, frame.texels_to_local[1].x), vec2<f32>(frame.texels_to_local[0].y, frame.texels_to_local[1].y), along_y);
		let direction = row * sign;
		let offset = select(sign * center.x - half.x, sign * center.y - half.y, along_y);

		var clipped = array<vec2<f32>, CLIPPED_CORNERS>();
		var clipped_count = 0;
		var previous = corners[count - 1];
		for (var index = 0; index < count; index++) {
			let current = corners[index];
			let previous_past = dot(direction, previous) + offset;
			let current_past = dot(direction, current) + offset;
			if (previous_past > 0.) != (current_past > 0.) && clipped_count < CLIPPED_CORNERS {
				clipped[clipped_count] = mix(previous, current, previous_past / (previous_past - current_past));
				clipped_count++;
			}
			if current_past <= 0. && clipped_count < CLIPPED_CORNERS {
				clipped[clipped_count] = current;
				clipped_count++;
			}
			previous = current;
		}

		if clipped_count == 0 {
			return 0.;
		}
		corners = clipped;
		count = clipped_count;
	}

	// The area of what's left, by the shoelace formula
	var twice_area = 0.;
	for (var index = 0; index < count; index++) {
		let next = corners[(index + 1) % count];
		twice_area += corners[index].x * next.y - corners[index].y * next.x;
	}
	return min(abs(twice_area) / 2., 1.);
}

// The source at a point in texels interpolated as `sample_bilinear` does, with each of the four texels weighted by the share of it the frame covers (see `texel_area_within`), so none the frame misses is read, matching the CPU's `sample_bilinear_within`.
// Where the frame covers none of them, the nearest it covers among the 16 around stands in, the first of those equally near.
fn sample_bilinear_within(frame: Frame, point: vec2<f32>, texel_extent: vec2<f32>) -> vec4<f32> {
	let position = point - 0.5;
	let base = floor(position);
	let fraction = position - base;

	// The four texels around, then only if the frame covers none of them the 16 around, taking turns through one call so the shader compiles quickly
	var sum = vec4<f32>(0.);
	var total = 0.;
	var nearest = vec4<f32>(0.);
	var nearest_distance = -1.;
	for (var index = 0; index < 20; index++) {
		if index == 4 && total > 0. {
			break;
		}

		let bilinear = index < 4;
		let around = index - 4;
		let offset = select(vec2<f32>(f32(around % 4 - 1), f32(around / 4 - 1)), vec2<f32>(f32(index % 2), f32(index / 2)), bilinear);
		let texel = base + offset;
		let distance_squared = dot(texel + 0.5 - point, texel + 0.5 - point);
		if !bilinear && nearest_distance >= 0. && distance_squared >= nearest_distance {
			continue;
		}

		let area = texel_area_within(frame, texel, texel_extent);
		if bilinear {
			let weights = mix(1. - fraction, fraction, offset);
			let weight = weights.x * weights.y * area;
			if weight > 0. {
				sum += texel_or_transparent(vec2<i32>(texel)) * weight;
				total += weight;
			}
		} else if area > 0. {
			nearest = texel_or_transparent(vec2<i32>(texel));
			nearest_distance = distance_squared;
		}
	}
	if total > 0. {
		return sum / total;
	}
	return nearest;
}

// A warp relative to the frame, matching the CPU's `frame_warped`. Twirl, Pinch, and Spherize carry every texel, leaving what lies past their ellipse or band as it is.
// Polar Coordinates reads only the texels the frame covers wholly (see `sample_bilinear_on_side`, a texel reaching `taps[4].zw` along its sides and half of one `taps[4].xy`) and clears what lies outside it, fading those its edge cuts through by how much it covers.
@fragment
fn frame_warp(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let frame = frame_parameters();
	let original = textureLoad(source, vec2<i32>(position.xy), 0);
	let local = transform_point(frame.texels_to_local, position.xy);
	let half = frame.half_size;
	if u32(parameters.values.x) != 3u {
		let point = frame_warp_source(local, half);
		if all(point == local) {
			return original;
		}
		return sample_bilinear(transform_point(frame.local_to_texels, point));
	}

	let half_texel = parameters.taps[4].xy;
	let covered = frame_coverage(local, half, half_texel);
	let coverage = covered.x * covered.y;
	if coverage < NEGLIGIBLE_COVERAGE {
		return vec4<f32>(0.);
	}

	// The reads lie a texel's extent in from the frame's sides, which a turned texel reaches farther along than half a texel
	let point = frame_warp_source(clamp(local, -half, half), half);
	let texel_extent = parameters.taps[4].zw;
	let inset = min(texel_extent, half);
	let low = -half + inset;
	let high = half - inset;
	let near = clamp(point, low, high);
	var far = near;
	var toward_far = 0.;

	// Wrapping meets the frame's left and right sides at the seam straight up from the center, so it reads across them, matching the CPU's `wrapped_across_sides`
	let wrap = parameters.values.y < 0.5;
	if wrap && point.x > high.x {
		far.x = low.x;
		toward_far = (point.x - high.x) / (2. * inset.x);
	} else if wrap && point.x < low.x {
		far.x = high.x;
		toward_far = (low.x - point.x) / (2. * inset.x);
	}

	// The reads on either side of the seam, taking turns through one call so the shader compiles quickly
	var read = vec4<f32>(0.);
	for (var side = 0; side < 2; side++) {
		let weight = select(1. - toward_far, toward_far, side == 1);
		if weight > 0. {
			read += sample_bilinear_on_side(frame, transform_point(frame.local_to_texels, select(near, far, side == 1)), texel_extent, half_texel, true).color * weight;
		}
	}

	// Only wrapping's rim fades, where its source passes the bottom side, matching the CPU
	let fade = select(1., clamp(0.5 + (half.y - point.y) / (2. * half_texel.y), 0., 1.), wrap);
	return held_at_opaque(read) * fade * coverage;
}

// Where a texel outside a frame (`half` its size) reads from a `point` in its local space, kept out of the frame: a point within a texel's `extent` of it moves out past its nearest side, that far beyond, matching the CPU's `pushed_out_of_frame`
fn pushed_out_of_frame(point: vec2<f32>, half: vec2<f32>, extent: vec2<f32>) -> vec2<f32> {
	let gap = half + extent - abs(point);
	if any(gap <= vec2<f32>(0.)) {
		return point;
	}
	let past = select(vec2<f32>(1.), vec2<f32>(-1.), point < vec2<f32>(0.)) * (half + extent);
	if gap.x < gap.y {
		return vec2<f32>(past.x, point.y);
	}
	return vec2<f32>(point.x, past.y);
}

// Whether the frame covers wholly (if `within`) or not at all the texel at `texel`, which reaches `texel_extent` along its sides
fn texel_on_side(frame: Frame, texel: vec2<f32>, texel_extent: vec2<f32>, within: bool) -> bool {
	let covered = frame_coverage(transform_point(frame.texels_to_local, texel + 0.5), frame.half_size, texel_extent);
	let coverage = covered.x * covered.y;
	let untouched = coverage < UNTOUCHED_COVERAGE;
	return select(untouched, coverage > 1. - UNTOUCHED_COVERAGE, within);
}

// Whether the frame touches the texel at `texel` (its corner), which it does unless an axis of either separates them: the frame's, along which the texel reaches `texel_extent`, or the texel's, along which the frame spans its bounding box
fn frame_touches_texel(frame: Frame, texel: vec2<f32>, texel_extent: vec2<f32>) -> bool {
	let along_frame = frame_coverage(transform_point(frame.texels_to_local, texel + 0.5), frame.half_size, texel_extent);
	let box_reach = abs(frame.local_to_texels[0]) * frame.half_size.x + abs(frame.local_to_texels[1]) * frame.half_size.y;
	let along_texels = frame_coverage(texel + 0.5 - frame.local_to_texels[2], box_reach, vec2<f32>(0.5));
	return all(min(along_frame, along_texels) >= vec2<f32>(UNTOUCHED_COVERAGE));
}

// A read kept on one side of the frame's edge, and the share of what lies past the frame beside it to take back out of it (see `sample_bilinear_on_side`)
struct SideRead {
	color: vec4<f32>,
	beside_share: f32,
}

// The source at a point in texels interpolated as `sample_bilinear` does, but only between the texels on one side of the frame's edge (see `texel_on_side`), matching the CPU's `sample_bilinear_on_side`.
// The texels the edge cuts through hold the content's own edge, so they're left out. Where all four are, as at a corner, the nearest texel on that side stands in.
// Content too thin to cover any texel wholly is instead unmixed from what lies past the frame beside it in the texels the frame touches, which the caller takes out by the share this gives.
fn sample_bilinear_on_side(frame: Frame, point: vec2<f32>, texel_extent: vec2<f32>, half_texel: vec2<f32>, within: bool) -> SideRead {
	let position = point - 0.5;
	let base = floor(position);
	let fraction = position - base;

	var sum = vec4<f32>(0.);
	var total = 0.;
	// The texels the frame touches, with its coverage of each (`half_texel` half of one along its sides), for content too thin to cover any wholly
	var bilinear_sum = vec4<f32>(0.);
	var covered = 0.;
	var touched = 0.;
	for (var corner = 0; corner < 4; corner++) {
		let offset = vec2<f32>(f32(corner % 2), f32(corner / 2));
		let weights = mix(1. - fraction, fraction, offset);
		let weight = weights.x * weights.y;
		let texel = base + offset;
		let color = texel_or_transparent(vec2<i32>(texel));
		if weight > 0. && texel_on_side(frame, texel, texel_extent, within) {
			sum += color * weight;
			total += weight;
		}

		if frame_touches_texel(frame, texel, texel_extent) {
			let coverage = frame_coverage(transform_point(frame.texels_to_local, texel + 0.5), frame.half_size, half_texel);
			bilinear_sum += color * weight;
			covered += coverage.x * coverage.y * weight;
			touched += weight;
		}
	}
	if total > 0. {
		return SideRead(sum / total, 0.);
	}

	// The nearest texel on the side among the 16 around the point, the first of those equally near
	var nearest = vec4<f32>(0.);
	var nearest_distance = -1.;
	for (var y = -1; y <= 2; y++) {
		for (var x = -1; x <= 2; x++) {
			let texel = base + vec2<f32>(f32(x), f32(y));
			let distance_squared = dot(texel + 0.5 - point, texel + 0.5 - point);
			if texel_on_side(frame, texel, texel_extent, within) && (nearest_distance < 0. || distance_squared < nearest_distance) {
				nearest = texel_or_transparent(vec2<i32>(texel));
				nearest_distance = distance_squared;
			}
		}
	}
	if nearest_distance >= 0. {
		return SideRead(nearest, 0.);
	}
	if !within || covered <= 0. {
		return SideRead(vec4<f32>(0.), 0.);
	}

	// Each texel the frame touches mixes the content with what lies beside it by its coverage, so that mix is undone
	return SideRead(bilinear_sum / covered, (touched - covered) / covered);
}

// Premultiplied channels kept from going negative, scaled down to opaque past it, and with the color held within the alpha, matching the CPU's `held_at_opaque`
fn held_at_opaque(color: vec4<f32>) -> vec4<f32> {
	let kept = max(color, vec4<f32>(0.));
	let scaled = kept / max(kept.a, 1.);
	return min(scaled, vec4<f32>(scaled.a));
}

// Matching `DISPLACEMENT_NEUTRAL_LEVEL`
const DISPLACEMENT_NEUTRAL_LEVEL: f32 = 128.;

// A wave's undulation at `cycles` into it, from -1 to 1, for its type (0 sine, 1 triangle, 2 square), matching the CPU's `wave_shape`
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

// How far a procedural field moves the point `local` (in the frame's local space, with each phase at the frame's center), matching the CPU's `DisplacementField::displacer`:
// for `values.w` 1, a ripple with `values.x` the amplitude of each of its waves in `taps[5..9]`, and for 2, a wave with its settings in `taps[5..7]`, its seed in `tap_count`, and its generators' phases two to a tap from `taps[7]`
fn field_displacement(local: vec2<f32>) -> vec2<f32> {
	var moved = vec2<f32>(0.);
	if u32(parameters.values.w) == 1u {
		for (var wave = 0; wave < 4; wave++) {
			let settings = parameters.taps[5 + wave];
			moved += settings.xy * cos(2. * PI * fract(dot(settings.xy, local) * settings.z + settings.w));
		}
		return moved * parameters.values.x;
	}

	let ranges = parameters.taps[5];
	let settings = parameters.taps[6];
	let seed = parameters.tap_count;
	for (var generator = 0u; generator < u32(settings.z); generator++) {
		let fractions = pcg3d(vec3<u32>(seed, generator, 0u));
		let wavelength = ranges.x + (ranges.y - ranges.x) * hash_fraction(fractions.x);
		let amplitude = ranges.z + (ranges.w - ranges.z) * hash_fraction(fractions.y);
		if wavelength == 0. {
			continue;
		}
		let pair = parameters.taps[7u + generator / 2u];
		let phases = select(pair.xy, pair.zw, generator % 2u == 1u);

		let wave_type = u32(settings.w);
		moved += vec2<f32>(wave_shape(wave_type, local.y / wavelength + phases.x), wave_shape(wave_type, local.x / wavelength + phases.y)) * amplitude;
	}
	return moved * settings.xy;
}

// How many levels past the neutral one a displacement map's premultiplied texel lies, by the luminance a mask reads, seen over the neutral level where it's translucent, matching the CPU's `displacement_amount`
fn displacement_map_levels(map: vec4<f32>) -> f32 {
	let luminance = clamp(dot(map.rgb, MASK_LUMINANCE_WEIGHTS), 0., 1.);
	return luminance * 255. + DISPLACEMENT_NEUTRAL_LEVEL * (1. - map.a) - DISPLACEMENT_NEUTRAL_LEVEL;
}

// How far a displacement moves the texel at `texel`, at `local` in the frame's local space: for `values.w` 0, by the displacement map there in `secondary`, and a second in `content` if `taps[5].z` is 1,
// each level past the neutral one moving the source `values.xy` and `taps[5].xy` units of the frame's local space, or else by a procedural field
fn displacement_at(texel: vec2<i32>, local: vec2<f32>) -> vec2<f32> {
	if u32(parameters.values.w) == 0u {
		var moved = displacement_map_levels(textureLoad(secondary, texel, 0)) * parameters.values.xy;
		if parameters.taps[5].z > 0.5 {
			moved += displacement_map_levels(textureLoad(content, texel, 0)) * parameters.taps[5].xy;
		}
		return moved;
	}
	return field_displacement(local);
}

// Moves each texel by a displacement, reading past the frame by the edge mode `values.z` (0 pad, 1 reflect, 2 repeat, 3 clear, a texel reaching `taps[4].zw` along the frame's sides and half of one `taps[4].xy`), matching the CPU's `displaced`.
// The modes that keep the content within the frame keep what lies outside it there too, moved by the same displacement, and mix the texels the frame's edge cuts through by how much of them it covers.
@fragment
fn displace(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let frame = frame_parameters();
	let texel = vec2<i32>(position.xy);
	let local = transform_point(frame.texels_to_local, position.xy);
	let half = frame.half_size;
	let half_texel = parameters.taps[4].xy;
	let mode = u32(parameters.values.z);
	if mode == 3u {
		return sample_bilinear(transform_point(frame.local_to_texels, local + displacement_at(texel, local)));
	}

	let covered = frame_coverage(local, half, half_texel);
	let coverage = covered.x * covered.y;
	var read = vec4<f32>(0.);
	var beside_share = 0.;
	if coverage >= NEGLIGIBLE_COVERAGE {
		// The reads kept within the frame lie a texel's extent in from its sides, which a turned texel reaches farther along than half a texel
		let within = clamp(local, -half, half);
		let point = within + displacement_at(texel, within);
		let inset = min(parameters.taps[4].zw, half);
		let low = -half + inset;
		let high = half - inset;
		var near = clamp(point, low, high);
		var far = near;
		var toward_far = vec2<f32>(0.);
		if mode == 1u {
			// Folded back and forth across the frame, which repeats over twice its size, matching the CPU's `source_within_frame`
			let period = 4. * half;
			near = clamp(half - abs(point + half - floor((point + half) / period) * period - 2. * half), low, high);
			far = near;
		}
		if mode == 2u {
			// Within a texel's extent of a side, a wrapped source mixes the texels just inside it with those just inside the opposite side, matching the CPU's `wrapped_across_sides`
			let wrapped = point + half - floor((point + half) / (2. * half)) * (2. * half) - half;
			let above = wrapped > high;
			let below = wrapped < low;
			near = select(select(wrapped, low, below), high, above);
			far = select(select(wrapped, high, below), low, above);
			toward_far = select(select(vec2<f32>(0.), (low - wrapped) / (2. * inset), below), (wrapped - high) / (2. * inset), above);
		}

		// Up to four reads mixed across the sides, taking turns through one call so the shader compiles quickly
		for (var corner = 0; corner < 4; corner++) {
			let toward = vec2<f32>(f32(corner % 2), f32(corner / 2));
			let weights = mix(1. - toward_far, toward_far, toward);
			let weight = weights.x * weights.y;
			if weight > 0. {
				let side_read = sample_bilinear_on_side(frame, transform_point(frame.local_to_texels, mix(near, far, toward)), parameters.taps[4].zw, half_texel, true);
				read += side_read.color * weight;
				beside_share += side_read.beside_share * weight;
			}
		}
	}

	// What lies past the frame, read after the reads within, as those of content too thin to cover any texel wholly take it back out
	var outside = vec4<f32>(0.);
	if coverage < 1. || beside_share > 0. {
		let pushed = pushed_out_of_frame(local + displacement_at(texel, local), half, parameters.taps[4].zw);
		outside = sample_bilinear_on_side(frame, transform_point(frame.local_to_texels, pushed), parameters.taps[4].zw, half_texel, false).color;
	}
	if coverage < NEGLIGIBLE_COVERAGE {
		return outside;
	}

	read = held_at_opaque(read - outside * beside_share);
	return mix(outside, read, coverage);
}
