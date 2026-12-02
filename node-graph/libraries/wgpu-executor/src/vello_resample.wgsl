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

fn within_frame(frame: Frame, local: vec2<f32>) -> bool {
	return all(abs(local) <= frame.half_size);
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

// How many levels past the neutral one a displacement map's premultiplied texel lies, by the luminance an SVG luminance mask reads, seen over the neutral level where it's translucent, matching the CPU's `displacement_amount`
fn displacement_map_levels(map: vec4<f32>) -> f32 {
	let luminance = clamp(dot(map.rgb, SVG_LUMINANCE_WEIGHTS), 0., 1.);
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

// The most texels a pixelation tests one by one for one of its cells or dots, matching `MAX_AVERAGED_PIXELS`
const MAX_AVERAGED_TEXELS: f32 = 65536.;

// How many texels from the texture's origin a pixelation's averaging scans at most along each axis, matching `MAX_AVERAGED_PIXEL_COORDINATE`
const MAX_AVERAGED_TEXEL_COORDINATE: f32 = 16777216.;

// How many rows past the texture's top and bottom an average counts one by one, matching `MAX_COUNTED_ROWS`
const MAX_COUNTED_ROWS: i32 = 4096;

// How many columns past the ends of a run, found from bounds in the frame's local space, its test may still accept, matching the CPU's `RUN_SLACK`
const RUN_SLACK: i32 = 2;

// How far the bounds a run is found from grow, in texels along the frame's sides, matching the CPU's `RUN_BOUNDS_SLACK`
const RUN_BOUNDS_SLACK: f32 = 1. / 8.;

// Matching `HALFTONE_SNAP_NUDGE` and `HALFTONE_RADIUS_ITERATIONS`
const HALFTONE_SNAP_NUDGE: f32 = 1. / 1024.;
const HALFTONE_RADIUS_ITERATIONS: i32 = 20;

// Pixelate's cells `size` across along the frame's sides, with its last cells `last`, the nudge toward its far corner `nudge`, and `cut` 1 where its near side cuts a cell.
// They're placed from the `boundary` nearest the frame's near corner, where the cell numbered `boundary_cell` starts, so those near the frame stay at its scale however wide they are.
struct PixelateGrid {
	size: f32,
	last: vec2<f32>,
	nudge: vec2<f32>,
	boundary: vec2<f32>,
	boundary_cell: vec2<f32>,
	cut: vec2<f32>,
}

// Pixelate's grid from `values.x`, `taps[5]`, `taps[7]`, and `taps[8].xy`, as the CPU's `PixelateCells::boundary_near_frame` and `PixelateCells::cuts_near_cells` place it
fn pixelate_grid() -> PixelateGrid {
	return PixelateGrid(parameters.values.x, parameters.taps[5].xy, parameters.taps[5].zw, parameters.taps[7].xy, parameters.taps[7].zw, parameters.taps[8].xy);
}

// The column and row of the Pixelate cell holding a point in the frame's local space, nudged toward the frame's far corner, matching the CPU's `PixelateCells::cell_at`.
// Within the frame they count from 0 at its near corner to its last, holding its sides, before it down from -1, and past its far sides on from one past its last.
fn pixelate_cell_at(frame: Frame, grid: PixelateGrid, local: vec2<f32>) -> vec2<f32> {
	let half = frame.half_size;
	let cell = floor((local - grid.boundary + grid.nudge) / grid.size) + grid.boundary_cell;
	let within = clamp(cell, vec2<f32>(0.), grid.last);

	// Where the frame's near side cuts a cell, its part before the side is a cell of its own
	let before = min(cell - grid.cut, vec2<f32>(-1.));
	return select(select(within, max(cell, grid.last) + 1., local > half), before, local < -half);
}

// Where in the frame's local space the cell numbered `index` would start, uncut by the frame's sides
fn pixelate_edge(grid: PixelateGrid, index: vec2<f32>) -> vec2<f32> {
	return grid.boundary + (index - grid.boundary_cell) * grid.size;
}

// Which texels a region's average counts, by their position in the frame's local space nudged by `nudge` toward the frame's far corner: for `kind` 0, those in the Pixelate cell `cell`
// (with `last` the frame's last cells), and for 1 and 2, those in the square `size` across at `origin`, within the frame for 1 and past it for 2.
// The texels the frame's edge cuts through (each reaching `texel_extent` along its sides) hold the content's own edge.
struct RegionTest {
	origin: vec2<f32>,
	size: f32,
	cell: vec2<f32>,
	last: vec2<f32>,
	kind: u32,
	texel_extent: vec2<f32>,
	nudge: vec2<f32>,
}

// Whether a region holds the texel centered at `local` (nudged by `test.nudge` toward the frame's far corner): for `kind` 0, the Pixelate cell `cell`, and for 1 and 2, the square `size` across at `origin`
fn region_holds(frame: Frame, test: RegionTest, local: vec2<f32>) -> bool {
	if test.kind == 0u {
		return all(pixelate_cell_at(frame, pixelate_grid(), local) == test.cell);
	}
	let from_origin = local - test.origin + test.nudge;
	return all(from_origin >= vec2<f32>(0.)) && all(from_origin < vec2<f32>(test.size));
}

// Whether a region's average counts the texels past the frame, as those of the Pixelate cells past its sides and of `kind` 2 do
fn region_past_frame(test: RegionTest) -> bool {
	if test.kind == 0u {
		return any(test.cell < vec2<f32>(0.)) || any(test.cell > test.last);
	}
	return test.kind == 2u;
}

// How a region's average counts the texel centered at `local`: 2 for one on its side of the frame's edge (within the frame, covered wholly by it, or past it, not at all),
// 1 for one within the frame that its edge cuts through, counted only by a region without any of the former, and 0 for the rest
fn region_counts(frame: Frame, test: RegionTest, local: vec2<f32>) -> u32 {
	if !region_holds(frame, test, local) {
		return 0u;
	}

	let covered = frame_coverage(local, frame.half_size, test.texel_extent);
	let coverage = covered.x * covered.y;
	if region_past_frame(test) {
		return select(0u, 2u, coverage < UNTOUCHED_COVERAGE);
	}
	if coverage > 1. - UNTOUCHED_COVERAGE {
		return 2u;
	}
	return select(0u, 1u, within_frame(frame, local));
}

// The runs of a row's texels an average follows: those `region_counts` counts wholly, those the region holds, those the frame's edge touches, and those the region holds within the frame
const RUN_COUNTED_WHOLLY: u32 = 0u;
const RUN_IN_REGION: u32 = 1u;
const RUN_TOUCHED: u32 = 2u;
const RUN_IN_REGION_WITHIN_FRAME: u32 = 3u;

// Whether the texel at column `x` of row `y` lies in the `kind` of run above
fn in_run(frame: Frame, test: RegionTest, x: i32, y: i32, kind: u32) -> bool {
	let local = transform_point(frame.texels_to_local, vec2<f32>(f32(x), f32(y)) + 0.5);
	if kind == RUN_COUNTED_WHOLLY {
		return region_counts(frame, test, local) == 2u;
	}
	if kind == RUN_TOUCHED {
		let covered = frame_coverage(local, frame.half_size, test.texel_extent);
		return covered.x * covered.y >= UNTOUCHED_COVERAGE;
	}
	return region_holds(frame, test, local) && (kind == RUN_IN_REGION || within_frame(frame, local));
}

// Beyond any column an average scans, so a range of columns between these holds none
const EMPTY_COLUMNS: vec2<f32> = vec2<f32>(2. * MAX_AVERAGED_TEXEL_COORDINATE, -2. * MAX_AVERAGED_TEXEL_COORDINATE);

// The `columns` (as reals) narrowed to those at which a row of texels, with centers at `start` plus each column times `step` along one axis of the frame's local space, lies from `low` to `high` along it
fn columns_within_axis(columns: vec2<f32>, start: f32, step: f32, low: f32, high: f32) -> vec2<f32> {
	if low > high || (step == 0. && (start < low || start > high)) {
		return EMPTY_COLUMNS;
	}
	if step == 0. {
		return columns;
	}
	let a = (low - start) / step;
	let b = (high - start) / step;
	return vec2<f32>(max(columns.x, min(a, b)), min(columns.y, max(a, b)));
}

// The columns, as reals, at which a row of texels with centers at `start` plus each column times `step` in the frame's local space lies in the rectangle from `low` to `high` there, matching the CPU's `columns_within`
fn columns_within(start: vec2<f32>, step: vec2<f32>, low: vec2<f32>, high: vec2<f32>) -> vec2<f32> {
	let columns = columns_within_axis(-EMPTY_COLUMNS, start.x, step.x, low.x, high.x);
	return columns_within_axis(columns, start.y, step.y, low.y, high.y);
}

// The columns at which a row of texels lies within bounds grown by the slack, and whether it's `marginal`, lying within them only by that slack, matching the CPU's `average_by_rows`
struct RowEstimate {
	columns: vec2<f32>,
	marginal: bool,
}

// The `RowEstimate` of a row of texels with centers at `start` plus each column times `step` in the frame's local space, for the rectangle from `low` to `high` there
fn row_estimate(start: vec2<f32>, step: vec2<f32>, low: vec2<f32>, high: vec2<f32>, slack: vec2<f32>) -> RowEstimate {
	let shrunk = columns_within(start, step, low + slack, high - slack);
	return RowEstimate(columns_within(start, step, low - slack, high + slack), shrunk.x > shrunk.y);
}

// The first and last columns from `bounds.x` to `bounds.y` of row `y` in the `kind` of run, which lie within `RUN_SLACK` of the `estimate`'s ends, or a first past the last where none do,
// matching the CPU's `settled_run`. A marginal row holds a run reaching an end of the estimate if any, so only the columns near its ends are searched.
fn settled_run(frame: Frame, test: RegionTest, y: i32, estimate: RowEstimate, bounds: vec2<i32>, kind: u32) -> vec2<i32> {
	let reach = vec2<f32>(f32(bounds.x - RUN_SLACK), f32(bounds.y + RUN_SLACK));
	let search_start = max(i32(clamp(ceil(estimate.columns.x), reach.x, reach.y)) - RUN_SLACK, bounds.x);
	let search_end = min(i32(clamp(floor(estimate.columns.y), reach.x, reach.y)) + RUN_SLACK, bounds.y);

	// Found within the estimate, then followed past it where rounding left the run's ends farther out
	var first = search_start;
	loop {
		if first > search_end || in_run(frame, test, first, y, kind) {
			break;
		}
		first += 1;
		if estimate.marginal && first == search_start + 2 * RUN_SLACK + 1 {
			first = max(first, search_end - 2 * RUN_SLACK);
		}
	}
	if first > search_end {
		return vec2<i32>(1, 0);
	}
	var last = search_end;
	loop {
		if last <= first || in_run(frame, test, last, y, kind) {
			break;
		}
		last -= 1;
	}
	loop {
		if first <= bounds.x || !in_run(frame, test, first - 1, y, kind) {
			break;
		}
		first -= 1;
	}
	loop {
		if last >= bounds.y || !in_run(frame, test, last + 1, y, kind) {
			break;
		}
		last += 1;
	}
	return vec2<i32>(first, last);
}

// Each texel the sum of itself and the texel `values.x` before it along its row of `content`, so passes doubling that leave each texel the sum of its row up to it
@fragment
fn row_sums(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let texel = vec2<i32>(position.xy);
	let reach = i32(parameters.values.x);
	var sum = textureLoad(content, texel, 0);
	if texel.x >= reach {
		sum += textureLoad(content, texel - vec2<i32>(reach, 0), 0);
	}
	return sum;
}

// The sum of the source's texels from column `run.x` to `run.y` of row `y`, from their running sums along each row in `content`, with those past the texture's edges transparent
fn run_sum(y: i32, run: vec2<i32>) -> vec4<f32> {
	let size = vec2<i32>(textureDimensions(content));
	let first = max(run.x, 0);
	let last = min(run.y, size.x - 1);
	if y < 0 || y >= size.y || first > last {
		return vec4<f32>(0.);
	}
	var sum = textureLoad(content, vec2<i32>(last, y), 0);
	if first > 0 {
		sum -= textureLoad(content, vec2<i32>(first - 1, y), 0);
	}
	return sum;
}

// The `index`th row an average counts of those from `rows.x` to `rows.y`, and how many rows it stands for, matching the CPU's `averaged_rows`:
// rows above a texture `height` tall in groups of `group`, then its own rows, then rows below in groups, each group standing in by its middle row
fn averaged_row(index: i32, rows: vec2<i32>, height: i32, group: i32) -> vec2<i32> {
	let before = vec2<i32>(rows.x, min(rows.y, -1));
	let groups_before = (max(before.y - before.x + 1, 0) + group - 1) / group;
	let within = vec2<i32>(max(rows.x, 0), min(rows.y, height - 1));
	let rows_within = max(within.y - within.x + 1, 0);
	if index >= groups_before && index < groups_before + rows_within {
		return vec2<i32>(within.x + index - groups_before, 1);
	}

	var grouped = before;
	var group_index = index;
	if index >= groups_before {
		grouped = vec2<i32>(max(rows.x, height), rows.y);
		group_index = index - groups_before - rows_within;
	}
	let top = grouped.x + group_index * group;
	let count = min(group, grouped.y - top + 1);
	return vec2<i32>(top + (count - 1) / 2, count);
}

// The average `region_average` takes over a region spanning too many texels to test one by one, from `start` to `end`, from the running sums along each row in `content`, matching the CPU's `average_by_rows`.
// Each row's run of the texels it counts is found from the bounds of the region (from `low` to `high` in the frame's local space) and of the frame along it, settled by the test at its ends.
fn region_average_by_rows(frame: Frame, low: vec2<f32>, high: vec2<f32>, test: RegionTest, start: vec2<i32>, end: vec2<i32>) -> vec4<f32> {
	let height = i32(textureDimensions(source).y);
	let past_rows = max(min(end.y, -1) - start.y + 1, 0) + max(end.y - max(start.y, height) + 1, 0);
	let group = max((past_rows + MAX_COUNTED_ROWS - 1) / MAX_COUNTED_ROWS, 1);
	let row_count = averaged_row_count(vec2<i32>(start.y, end.y), height, group);
	let columns = vec2<i32>(start.x, end.x);
	let step = frame.texels_to_local[0];

	// The slack, in the local space, that each row's estimate grows and shrinks its bounds by
	let slack = RUN_BOUNDS_SLACK / vec2<f32>(length(frame.local_to_texels[0]), length(frame.local_to_texels[1]));

	// Bounds in the local space of where the texels the frame's edge cuts through end on its inner and outer sides, then of the frame
	let cut = test.texel_extent * (1. - 2. * UNTOUCHED_COVERAGE);
	let wholly_covered = frame.half_size - cut;
	let touched = frame.half_size + cut;
	let framed = frame.half_size;
	let past = region_past_frame(test);

	// Each row's run within the frame, or its runs past the frame on each side of what the frame's edge touches
	var sum = vec4<f32>(0.);
	var count = 0.;
	for (var index = 0; index < row_count; index++) {
		let row = averaged_row(index, vec2<i32>(start.y, end.y), height, group);
		let row_start = transform_point(frame.texels_to_local, vec2<f32>(0.5, f32(row.x) + 0.5));
		var first_run = vec2<i32>(1, 0);
		var second_run = vec2<i32>(1, 0);
		if !past {
			let estimate = row_estimate(row_start, step, max(low, -wholly_covered), min(high, wholly_covered), slack);
			first_run = settled_run(frame, test, row.x, estimate, columns, RUN_COUNTED_WHOLLY);
		} else {
			let run = settled_run(frame, test, row.x, row_estimate(row_start, step, low, high, slack), columns, RUN_IN_REGION);
			if run.x <= run.y {
				let touched_run = settled_run(frame, test, row.x, row_estimate(row_start, step, -touched, touched, slack), run, RUN_TOUCHED);
				first_run = run;
				if touched_run.x <= touched_run.y {
					first_run = vec2<i32>(run.x, touched_run.x - 1);
					second_run = vec2<i32>(touched_run.y + 1, run.y);
				}
			}
		}

		if first_run.x <= first_run.y {
			count += f32(first_run.y - first_run.x + 1) * f32(row.y);
			sum += run_sum(row.x, first_run);
		}
		if second_run.x <= second_run.y {
			count += f32(second_run.y - second_run.x + 1) * f32(row.y);
			sum += run_sum(row.x, second_run);
		}
	}
	if count > 0. {
		return sum / max(count, sum.a);
	}
	if past {
		return vec4<f32>(-1.);
	}

	// Without any texels the frame covers wholly, those its edge cuts through, each for the share it covers
	var cut_sum = vec4<f32>(0.);
	var cut_shares = 0.;
	for (var index = 0; index < row_count; index++) {
		let row = averaged_row(index, vec2<i32>(start.y, end.y), height, group);
		let row_start = transform_point(frame.texels_to_local, vec2<f32>(0.5, f32(row.x) + 0.5));
		let run = settled_run(frame, test, row.x, row_estimate(row_start, step, max(low, -framed), min(high, framed), slack), columns, RUN_IN_REGION_WITHIN_FRAME);
		for (var x = run.x; x <= run.y; x++) {
			let covered = frame_coverage(transform_point(frame.texels_to_local, vec2<f32>(f32(x), f32(row.x)) + 0.5), frame.half_size, test.texel_extent);
			cut_shares += covered.x * covered.y * f32(row.y);
			cut_sum += texel_or_transparent(vec2<i32>(x, row.x));
		}
	}
	if cut_shares > 0. {
		return cut_sum / max(cut_shares, cut_sum.a);
	}
	return vec4<f32>(-1.);
}

// How many rows `averaged_row` gives for the rows from `rows.x` to `rows.y` around a texture `height` tall, past which they're in groups of `group`
fn averaged_row_count(rows: vec2<i32>, height: i32, group: i32) -> i32 {
	let before = max(min(rows.y, -1) - rows.x + 1, 0);
	let after = max(rows.y - max(rows.x, height) + 1, 0);
	let within = max(min(rows.y, height - 1) - max(rows.x, 0) + 1, 0);
	return (before + group - 1) / group + within + (after + group - 1) / group;
}

// The average of the source's texels in the rectangle `size` across at `corner` in the frame's local space that `test` counts, with those past the texture's edges transparent, or -1 without any,
// matching the CPU's `average_on_side`. Those the frame's edge cuts through count for the share of each it covers.
// A region spanning too many texels to test one by one sums each row's run of them, where `taps[15].x` says `content` holds the running sums along each row.
fn region_average(frame: Frame, corner: vec2<f32>, size: vec2<f32>, test: RegionTest) -> vec4<f32> {
	let region = rectangle_to_texels(frame, corner, size);
	let corner_a = transform_point(region, vec2<f32>(0., 0.));
	let corner_b = transform_point(region, vec2<f32>(1., 0.));
	let corner_c = transform_point(region, vec2<f32>(0., 1.));
	let corner_d = transform_point(region, vec2<f32>(1., 1.));
	let low = min(min(corner_a, corner_b), min(corner_c, corner_d));
	let high = max(max(corner_a, corner_b), max(corner_c, corner_d));
	// A texel more around each side, since a texel center on the region's edge can round either way, and the test decides, within the window the scan keeps to
	let start = max(ceil(low - 0.5) - 1., vec2<f32>(-MAX_AVERAGED_TEXEL_COORDINATE));
	let end = min(floor(high - 0.5) + 1., vec2<f32>(MAX_AVERAGED_TEXEL_COORDINATE));
	if any(start > end) {
		return vec4<f32>(-1.);
	}
	let span = end - start + 1.;
	if span.x * span.y > MAX_AVERAGED_TEXELS && parameters.taps[15].x > 0. {
		return region_average_by_rows(frame, corner, corner + size, test, vec2<i32>(start), vec2<i32>(end));
	}

	// The texels on the region's side of the frame's edge, then those within the frame that its edge cuts through, added a row at a time so single precision doesn't drift
	var sum = vec4<f32>(0.);
	var count = 0.;
	var cut_sum = vec4<f32>(0.);
	var cut_shares = 0.;
	for (var y = i32(start.y); y <= i32(end.y); y++) {
		var row_sum = vec4<f32>(0.);
		var row_cut_sum = vec4<f32>(0.);
		for (var x = i32(start.x); x <= i32(end.x); x++) {
			let local = transform_point(frame.texels_to_local, vec2<f32>(f32(x), f32(y)) + 0.5);
			let counts = region_counts(frame, test, local);
			if counts == 2u {
				row_sum += texel_or_transparent(vec2<i32>(x, y));
				count += 1.;
			} else if counts == 1u {
				let covered = frame_coverage(local, frame.half_size, test.texel_extent);
				row_cut_sum += texel_or_transparent(vec2<i32>(x, y));
				cut_shares += covered.x * covered.y;
			}
		}
		sum += row_sum;
		cut_sum += row_cut_sum;
	}

	// Over the summed shares, or the summed alpha where that's more, matching the CPU's `region_average`
	if count > 0. {
		return sum / max(count, sum.a);
	}
	if cut_shares > 0. {
		return cut_sum / max(cut_shares, cut_sum.a);
	}
	return vec4<f32>(-1.);
}

// The placement in texels of the unit square on the rectangle `size` across at `corner` in the frame's local space
fn rectangle_to_texels(frame: Frame, corner: vec2<f32>, size: vec2<f32>) -> mat3x2<f32> {
	return frame.local_to_texels * mat3x3<f32>(vec3<f32>(size.x, 0., 0.), vec3<f32>(0., size.y, 0.), vec3<f32>(corner, 1.));
}

// The texel of a pixelation's table holding its `entry`th value, with the values in order along rows `width` texels across
fn table_texel(entry: u32, width: u32) -> vec2<i32> {
	return vec2<i32>(vec2<u32>(entry % width, entry / width));
}

// Each texel the average of a cell of Pixelate's grid (or -1 without any of its texels sampled), matching the CPU's `pixelated`.
// The table holds `taps[6].x` cells across and `taps[6].y` down from the cell `values.yz`, a row after another along rows `taps[6].z` texels across.
// The cells the frame's sides cut end or start at those sides, matching the CPU's `PixelateCells::to_pixels`.
@fragment
fn pixelate_cells(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let frame = frame_parameters();
	let grid = pixelate_grid();
	let count = vec2<u32>(parameters.taps[6].xy);
	let entry = u32(position.y) * u32(parameters.taps[6].z) + u32(position.x);
	if entry >= count.x * count.y {
		return vec4<f32>(-1.);
	}
	let cell = parameters.values.yz + vec2<f32>(vec2<u32>(entry % count.x, entry / count.x));

	// The uncut cell whose span the cell takes, clipped to its side of the frame, in the frame's local space so a cell far wider than the frame keeps its sides' place
	let half = frame.half_size;
	let before = cell < vec2<f32>(0.);
	let past = cell > grid.last;
	let uncut = select(select(cell, cell - 1., past), cell + grid.cut, before);
	let start = pixelate_edge(grid, uncut);
	let end = pixelate_edge(grid, uncut + 1.);
	let low = select(select(max(start, -half), max(start, half), past), start, before);
	let high = select(select(min(end, half), end, past), min(end, -half), before);
	return region_average(frame, low, high - low, RegionTest(low, grid.size, cell, grid.last, 0u, parameters.taps[4].zw, grid.nudge));
}

// The average of the Pixelate cell holding a point in the frame's local space, from the table in `secondary` laid out as `pixelate_cells` says, or `original` where no texel of the cell was sampled
fn pixelate_average(frame: Frame, local: vec2<f32>, original: vec4<f32>) -> vec4<f32> {
	let cell = pixelate_cell_at(frame, pixelate_grid(), local) - parameters.values.yz;
	let count = vec2<u32>(parameters.taps[6].xy);
	if any(cell < vec2<f32>(0.)) || any(cell >= vec2<f32>(count)) {
		return original;
	}
	let index = vec2<u32>(cell);
	let average = textureLoad(secondary, table_texel(index.y * count.x + index.x, u32(parameters.taps[6].z)), 0);
	return select(average, original, average.a < 0.);
}

// Matching `f64::next_up` closely enough for a point mirrored out past the frame's side to land past it
const PAST_SIDE: f32 = 1.0000005;

// A point in the local space of a frame (`half` its size) mirrored across the sides it lies within `half_texel` inside of, matching the CPU's `mirrored_outside`
fn mirrored_outside(local: vec2<f32>, half: vec2<f32>, half_texel: vec2<f32>) -> vec2<f32> {
	if any(abs(local) > half) {
		return local;
	}
	let mirrored = max(2. * half - abs(local), half * PAST_SIDE) * select(vec2<f32>(1.), vec2<f32>(-1.), local < vec2<f32>(0.));
	return select(local, mirrored, abs(local) > half - half_texel);
}

// Each texel takes its Pixelate cell's average, keeping its own color where no texel of the cell was sampled (split between the frame's sides by the share of it the frame covers).
// Texels the frame's edge cuts through (`taps[4].xy` half a texel along its sides) mix the cells on its two sides by how much of them it covers.
@fragment
fn pixelate(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let frame = frame_parameters();
	let original = textureLoad(source, vec2<i32>(position.xy), 0);
	let local = transform_point(frame.texels_to_local, position.xy);
	let half_texel = parameters.taps[4].xy;
	let covered = frame_coverage(local, frame.half_size, half_texel);
	let coverage = covered.x * covered.y;

	var outside = vec4<f32>(0.);
	if coverage < 1. {
		// Without a texel of its cell sampled, what's left of the texel's color beyond its share within the frame, matching the CPU's `pixelated`
		var own_past = original;
		if coverage >= NEGLIGIBLE_COVERAGE {
			own_past = original * (1. - coverage / max(coverage, original.a)) / (1. - coverage);
		}
		outside = pixelate_average(frame, mirrored_outside(local, frame.half_size, half_texel), own_past);
	}
	if coverage < NEGLIGIBLE_COVERAGE {
		return outside;
	}
	let inside = pixelate_average(frame, clamp(local, -frame.half_size, frame.half_size), original / max(coverage, original.a));
	if coverage >= 1. {
		return inside;
	}
	return mix(outside, inside, coverage);
}

// How many subsamples across and down a halftone takes in each texel, matching `HALFTONE_SUBSAMPLES`
const HALFTONE_SUBSAMPLES: i32 = 4;

// A halftone channel's screen: its turn (xy) and its table's first cell (zw) in `taps[4 + channel]`, with the lattice's side in `values.x`.
// Its whole units count from a reference unit, which lies at `taps[16].xy` in the frame's local space, and its lattice cells from a reference cell, whose point lies `taps[17 + channel].xy` from that unit.
fn halftone_turn(channel: i32) -> vec2<f32> {
	return parameters.taps[4 + channel].xy;
}

fn halftone_first(channel: i32) -> vec2<f32> {
	return parameters.taps[4 + channel].zw;
}

fn halftone_reference_unit() -> vec2<f32> {
	return parameters.taps[16].xy;
}

// Whether a whole unit, counted from the reference one, lies before the content's origin, which `taps[16].zw` holds as such a count
fn halftone_before_origin(unit: vec2<f32>) -> vec2<bool> {
	return unit < parameters.taps[16].zw;
}

// The point of a halftone lattice cell from the reference unit before snapping, matching the CPU's `HalftoneScreen::lattice_point`
fn halftone_lattice_point(channel: i32, cell: vec2<f32>) -> vec2<f32> {
	let turn = halftone_turn(channel);
	let along = cell * parameters.values.x;
	return parameters.taps[17 + channel].xy + vec2<f32>(along.x * turn.x - along.y * turn.y, along.x * turn.y + along.y * turn.x);
}

// The coordinates along a halftone lattice's axes, in cells, of a point from the reference unit, matching the CPU's `HalftoneScreen::lattice_coordinates`
fn halftone_lattice_coordinates(channel: i32, from_unit: vec2<f32>) -> vec2<f32> {
	let turn = halftone_turn(channel);
	let point = from_unit - parameters.taps[17 + channel].xy;
	let along = vec2<f32>(point.x * turn.x + point.y * turn.y, -point.x * turn.y + point.y * turn.x);
	return along / parameters.values.x;
}

// Whether a halftone's table holds a cell for each whole unit, standing for the dots snapping to it (`taps[15].y` 1), matching the CPU's `HalftoneScreen::snaps_together`
fn halftone_snaps_together() -> bool {
	return parameters.taps[15].y > 0.5;
}

// The cell of a halftone's table nearest a point in the frame's local space, its whole unit or its lattice cell, matching the CPU's `HalftoneScreen::table_cell_at`
fn halftone_table_cell_at(channel: i32, local: vec2<f32>) -> vec2<f32> {
	let from_unit = local - halftone_reference_unit();
	if halftone_snaps_together() {
		return floor(from_unit + 0.5);
	}
	return round(halftone_lattice_coordinates(channel, from_unit));
}

// Matching `SNAP_FRACTIONS_PER_UNIT`
const SNAP_FRACTIONS_PER_UNIT: f32 = 4294967296.;

// The two 32-bit integers a tap holds as 16-bit halves, the upper half first
fn tap_integers(tap: vec4<f32>) -> vec2<u32> {
	return (vec2<u32>(tap.xz) << vec2<u32>(16u)) | vec2<u32>(tap.yw);
}

// How far past a whole unit a halftone lattice cell lies along each axis, in 32-bit fixed point that wraps around at each unit, matching the CPU's `HalftoneScreen::snap_fractions_at`.
// The reference cell's is in `taps[8 + 2 * channel]` and each step's along the lattice's first axis in the tap after it.
fn halftone_snap_fractions(channel: i32, cell: vec2<f32>) -> vec2<u32> {
	let first = tap_integers(parameters.taps[8 + 2 * channel]);
	let step = tap_integers(parameters.taps[9 + 2 * channel]);
	let steps = vec2<u32>(vec2<i32>(cell));
	return first + steps.x * step + steps.y * vec2<u32>(0u - step.y, step.x);
}

// The whole unit that a halftone lattice `cell`'s dot sits on, the nearest or a unit farther out where that's before the content's origin, matching the CPU's `HalftoneScreen::dot_center`.
// Its fractions decide which in integer math, since single precision places a dot far from the reference unit too coarsely to tell a tie's sides apart.
fn halftone_snapped_unit(channel: i32, cell: vec2<f32>) -> vec2<f32> {
	let lattice = halftone_lattice_point(channel, cell);
	let fractions = halftone_snap_fractions(channel, cell);
	let whole = round(lattice + HALFTONE_SNAP_NUDGE - vec2<f32>(fractions) / SNAP_FRACTIONS_PER_UNIT);
	let past_half = select(vec2<f32>(0.), vec2<f32>(1.), fractions >= vec2<u32>(0x80000000u));
	return whole + past_half - select(vec2<f32>(0.), vec2<f32>(1.), halftone_before_origin(whole));
}

// The first (xy) and last (zw) lattice cells that a channel's dots snapping to the whole `unit` may lie among, matching the CPU's `HalftoneScreen::dots_snapping_to`
fn halftone_cells_snapping_to(channel: i32, unit: vec2<f32>) -> vec4<i32> {
	// The points snapping to a unit lie within half a unit of it, or before the origin, from a half to one and a half units nearer it
	let low = unit + select(vec2<f32>(-0.5), vec2<f32>(0.5), halftone_before_origin(unit)) - HALFTONE_SNAP_NUDGE;
	let corners = array<vec2<f32>, 4>(
		halftone_lattice_coordinates(channel, low),
		halftone_lattice_coordinates(channel, low + vec2<f32>(1., 0.)),
		halftone_lattice_coordinates(channel, low + vec2<f32>(0., 1.)),
		halftone_lattice_coordinates(channel, low + vec2<f32>(1.)),
	);
	let first = vec2<i32>(floor(min(min(corners[0], corners[1]), min(corners[2], corners[3])))) - 1;
	let last = vec2<i32>(ceil(max(max(corners[0], corners[1]), max(corners[2], corners[3])))) + 1;
	return vec4<i32>(first, last);
}

// The angle from a disc's center between the middle of a side of its cell (`half` its side away) and where its edge crosses that side, for a `radius` reaching past the side but not the cell's corners.
// It's `acos(half / radius)` by the arc sine's series of half the angle, exact to single precision, which a GPU's own arc cosine needn't come close to.
fn disc_side_angle(radius: f32, half: f32) -> f32 {
	let sine = sqrt((radius - half) / (2. * radius));
	let squared = sine * sine;
	let series = 1. / 6. + squared * (3. / 40. + squared * (5. / 112. + squared * (35. / 1152. + squared * (63. / 2816. + squared * (231. / 13312. + squared * (143. / 10240.))))));
	return 2. * sine * (1. + squared * series);
}

// The area of a disc clipped to the square cell it's centered in, matching the CPU's `disc_in_cell_area`
fn disc_in_cell_area(radius: f32, side: f32) -> f32 {
	let half = side / 2.;
	if radius <= half {
		return PI * radius * radius;
	}
	if radius >= half * sqrt(2.) {
		return side * side;
	}
	let segment = radius * radius * disc_side_angle(radius, half) - half * sqrt(radius * radius - half * half);
	return PI * radius * radius - 4. * segment;
}

// The radius of a dot covering the `ink` share of its cell, matching the CPU's `halftone_dot_radius`
fn halftone_dot_radius(ink: f32, side: f32) -> f32 {
	let largest = side / 2. * sqrt(2.);
	if ink <= 0. {
		return 0.;
	}
	if ink >= 1. {
		return largest;
	}
	var low = 0.;
	var high = largest;
	for (var iteration = 0; iteration < HALFTONE_RADIUS_ITERATIONS; iteration++) {
		let middle = (low + high) / 2.;
		if disc_in_cell_area(middle, side) < ink * side * side {
			low = middle;
		} else {
			high = middle;
		}
	}
	return (low + high) / 2.;
}

// How dark a halftone channel is over white within the square `size` across at `corner` in the frame's local space (nudged by `taps[14].xy`), within the frame for `kind` 1 and past it for 2
fn halftone_over_white(frame: Frame, channel: i32, corner: vec2<f32>, size: f32, kind: u32) -> f32 {
	let test = RegionTest(corner, size, vec2<f32>(0.), vec2<f32>(0.), kind, parameters.taps[7].zw, parameters.taps[14].xy);
	let average = region_average(frame, corner, vec2<f32>(size), test);
	if average.a < 0. {
		return 1.;
	}
	return average[channel] + 1. - average.a;
}

// The entry of a halftone's table holding a channel's dot of lattice `cell` (counted from `halftone_first`), with each channel's dots `values.z` cells across and `taps[14].z` down, a row after another
fn halftone_entry(channel: i32, cell: vec2<i32>) -> u32 {
	return (u32(channel) * u32(parameters.taps[14].z) + u32(cell.y)) * u32(parameters.values.z) + u32(cell.x);
}

// Each texel one cell of a channel's table of dots, along rows `taps[14].w` texels across in the order `halftone_entry` gives, matching the CPU's `halftoned`.
// It holds the dot's center offset from its lattice point, or for a whole unit the dots snap to together, how many do (xy), then its radii within the frame (z) and past it (w) as shares of the lattice's side.
@fragment
fn halftone_dots(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let frame = frame_parameters();
	let columns = u32(parameters.values.z);
	let channel_dots = columns * u32(parameters.taps[14].z);
	let entry = u32(position.y) * u32(parameters.taps[14].w) + u32(position.x);
	if entry >= 3u * channel_dots {
		return vec4<f32>(0.);
	}
	let channel = i32(entry / channel_dots);
	let cell = halftone_first(channel) + vec2<f32>(vec2<u32>(entry % channel_dots % columns, entry % channel_dots / columns));
	let side = parameters.values.x;
	let radius = side / sqrt(2.);

	// A lattice cell's dot sits on the whole unit it snaps to, and a whole unit stands for the lattice cells snapping to it, found in one loop since FXC inlines each call
	let snaps_together = halftone_snaps_together();
	var cells = vec4<i32>(vec2<i32>(cell), vec2<i32>(cell));
	if snaps_together {
		cells = halftone_cells_snapping_to(channel, cell);
	}
	var snapped = vec2<f32>(0.);
	var stacked = 0.;
	for (var row = cells.y; row <= cells.w; row++) {
		for (var column = cells.x; column <= cells.z; column++) {
			snapped = halftone_snapped_unit(channel, vec2<f32>(f32(column), f32(row)));
			stacked += select(0., 1., all(snapped == cell));
		}
	}

	var center = snapped + halftone_reference_unit();
	var held = snapped - halftone_lattice_point(channel, cell);
	if snaps_together {
		if stacked < 0.5 {
			return vec4<f32>(0.);
		}
		center = cell + halftone_reference_unit();
		held = vec2<f32>(stacked, 0.);
	}

	// How dark its channel is over white within the square around its center, on each side of the frame's edge
	let square_corner = center - radius;
	let within = halftone_over_white(frame, channel, square_corner, 2. * radius, 1u);
	let past = halftone_over_white(frame, channel, square_corner, 2. * radius, 2u);
	return vec4<f32>(held, halftone_dot_radius(1. - within, side) / side, halftone_dot_radius(1. - past, side) / side);
}

// Each texel printed as the tone a halftone's dots average to, each channel over white and kept at its alpha, matching the CPU's `halftone_tone`
@fragment
fn halftone_tone(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let pixel = textureLoad(source, vec2<i32>(position.xy), 0);
	return vec4<f32>((pixel.rgb + 1. - pixel.a) * pixel.a, pixel.a);
}

// Each texel printed as a white ground with each channel's dots of ink from `content`, keeping its alpha, matching the CPU's `halftoned`.
// Texels within the frame take the dots' radii within it, and others those past it, with those the frame's edge cuts through (`taps[7].xy` half a texel along its sides) mixed by how much of them it covers.
@fragment
fn halftone(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let frame = frame_parameters();
	let pixel = textureLoad(source, vec2<i32>(position.xy), 0);
	let local = transform_point(frame.texels_to_local, position.xy);
	let covered = frame_coverage(local, frame.half_size, parameters.taps[7].xy);
	let coverage = covered.x * covered.y;

	var outside = vec3<f32>(1.);
	if coverage < 1. {
		outside = halftone_white(frame, local, 1);
	}
	if coverage < NEGLIGIBLE_COVERAGE {
		return vec4<f32>(outside * pixel.a, pixel.a);
	}
	let inside = halftone_white(frame, clamp(local, -frame.half_size, frame.half_size), 0);
	if coverage >= 1. {
		return vec4<f32>(inside * pixel.a, pixel.a);
	}
	return vec4<f32>(mix(outside, inside, coverage) * pixel.a, pixel.a);
}

// A halftone's white ground at a point in the frame's local space, inked by each channel's dots from `content` within `values.w` cells of the nearest, with their radii within the frame (`side` 0) or past it (1)
fn halftone_white(frame: Frame, local: vec2<f32>, side: i32) -> vec3<f32> {
	let columns = i32(parameters.values.z);
	let rows = i32(parameters.taps[14].z);
	let reach = i32(parameters.values.w);
	let lattice_side = parameters.values.x;
	let texel_to_local = mat2x2<f32>(frame.texels_to_local[0], frame.texels_to_local[1]);
	let step = texel_to_local * (1. / f32(HALFTONE_SUBSAMPLES));
	let texel_corner = local - texel_to_local * vec2<f32>(0.5);
	let subsample_width = (length(step[0]) + length(step[1])) / 2.;
	let texel_reach = (length(texel_to_local[0]) + length(texel_to_local[1])) / 2.;

	// Each dot of the cells around darkens the white ground by its share of the texel, so where dots overlap their shares multiply
	var white = vec3<f32>(1.);
	let snaps_together = halftone_snaps_together();
	for (var channel = 0; channel < 3; channel++) {
		let middle = halftone_table_cell_at(channel, local);
		for (var row = -reach; row <= reach; row++) {
			for (var column = -reach; column <= reach; column++) {
				let cell = middle + vec2<f32>(f32(column), f32(row));
				let index = vec2<i32>(cell - halftone_first(channel));
				if any(index < vec2<i32>(0)) || index.x >= columns || index.y >= rows {
					continue;
				}
				let found = textureLoad(content, table_texel(halftone_entry(channel, index), u32(parameters.taps[14].w)), 0);
				var center = halftone_lattice_point(channel, cell) + found.xy + halftone_reference_unit();
				var stacked = 1.;
				if snaps_together {
					center = cell + halftone_reference_unit();
					stacked = found.x;
				}
				let radius = select(found.z, found.w, side == 1) * lattice_side;
				if radius <= 0. || stacked < 0.5 || distance(center, local) >= radius + texel_reach {
					continue;
				}

				// A dot smaller than a subsample covers no more of it than its own area, matching the CPU
				let most = PI * radius * radius / (subsample_width * subsample_width);
				var inked = 0.;
				for (var down = 0; down < HALFTONE_SUBSAMPLES; down++) {
					for (var across = 0; across < HALFTONE_SUBSAMPLES; across++) {
						let point = texel_corner + step * vec2<f32>(f32(across) + 0.5, f32(down) + 0.5);
						inked += min(clamp((radius - distance(center, point)) / subsample_width + 0.5, 0., 1.), most);
					}
				}
				// Dots snapping to one unit together each multiply the white ground by the same share, avoiding undefined `log2(0)`
				let shade = 1. - inked / f32(HALFTONE_SUBSAMPLES * HALFTONE_SUBSAMPLES);
				let stacked_shade = select(exp2(stacked * log2(shade)), 0., shade <= 0.);
				white[channel] *= select(shade, stacked_shade, snaps_together);
			}
		}
	}
	return white;
}
