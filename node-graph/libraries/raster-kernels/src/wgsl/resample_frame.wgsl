// The helpers of the passes acting relative to a frame of reference, like a warp's square or the content's extent, matching `EffectFrame`

const PI: f32 = 3.14159265358979;

// Matching `NEGLIGIBLE_COVERAGE` and `UNTOUCHED_COVERAGE`
const NEGLIGIBLE_COVERAGE: f32 = 1. / 65536.;
const UNTOUCHED_COVERAGE: f32 = 1. / 256.;

struct Frame {
	// The map from texels into the frame's local space, measured in the effect space's units from its center
	texels_to_local: mat3x2<f32>,
	// The map from the frame's local space into texels
	local_to_texels: mat3x2<f32>,
	// Half the lengths of the frame's sides, in the effect space
	half_size: vec2<f32>,
}

fn affine(columns: array<f32, 6>) -> mat3x2<f32> {
	return mat3x2<f32>(vec2<f32>(columns[0], columns[1]), vec2<f32>(columns[2], columns[3]), vec2<f32>(columns[4], columns[5]));
}

fn frame_of(texels_to_local: array<f32, 6>, local_to_texels: array<f32, 6>, half_size: array<f32, 2>) -> Frame {
	return Frame(affine(texels_to_local), affine(local_to_texels), vec2<f32>(half_size[0], half_size[1]));
}

fn transform_point(transform: mat3x2<f32>, point: vec2<f32>) -> vec2<f32> {
	return transform * vec3<f32>(point, 1.);
}

fn rotated(point: vec2<f32>, angle: f32) -> vec2<f32> {
	let turn = vec2<f32>(cos(angle), sin(angle));
	return vec2<f32>(turn.x * point.x - turn.y * point.y, turn.y * point.x + turn.x * point.y);
}

// How much of a texel centered at `local` the frame covers along each axis, ramping from 1 at `half_texel` within a side to 0 at `half_texel` past it
fn frame_coverage(local: vec2<f32>, half: vec2<f32>, half_texel: vec2<f32>) -> vec2<f32> {
	return clamp(0.5 + (half - abs(local)) / (2. * half_texel), vec2<f32>(0.), vec2<f32>(1.));
}

// Where a texel outside a frame (`half` its size) reads from a `point` in its local space, kept out of the frame: a point within a texel's `extent` of it moves out past its nearest side, that far beyond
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

// The input at a point in texels interpolated as `sample_bilinear` does, but only between the texels on one side of the frame's edge (see `texel_on_side`).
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

// Premultiplied channels kept from going negative, scaled down to opaque past it, and with the color held within the alpha
fn held_at_opaque(color: vec4<f32>) -> vec4<f32> {
	let kept = max(color, vec4<f32>(0.));
	let scaled = kept / max(kept.a, 1.);
	return min(scaled, vec4<f32>(scaled.a));
}
