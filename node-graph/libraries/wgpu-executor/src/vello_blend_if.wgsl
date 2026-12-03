// Blend If's passes, appended to the effect passes: ranges of each channel's levels that a pixel shows within, matching `graphic_types::blend_if`

// How near a cutoff a channel may lie and still count as reaching it, matching `CUTOFF_TOLERANCE`
const BLEND_IF_CUTOFF_TOLERANCE: f32 = 1. / 1024.;

// Each channel's nearest of 256 levels, with halves rounding up, matching `channel_level`
fn blend_if_levels(color: vec3<f32>) -> vec3<u32> {
	return vec3<u32>(floor(clamp(color, vec3<f32>(0.), vec3<f32>(1.)) * 255. + 0.5));
}

// One side of a range, rising across the span between its falloff and range ends (or falling, if not `rising`), or cutting off sharply where they meet
fn blend_if_side(value: f32, falloff: f32, range: f32, rising: bool) -> f32 {
	let low = min(falloff, range);
	let high = max(falloff, range);
	if high - low > BLEND_IF_CUTOFF_TOLERANCE {
		return clamp(select(high - value, value - low, rising) / (high - low), 0., 1.);
	}
	return select(f32(value <= high + BLEND_IF_CUTOFF_TOLERANCE), f32(value >= low - BLEND_IF_CUTOFF_TOLERANCE), rising);
}

// How strongly a range of (falloff start, range start, range end, falloff end) shows a channel's value
fn blend_if_range(value: f32, edges: vec4<f32>) -> f32 {
	return blend_if_side(value, edges.x, edges.y, true) * blend_if_side(value, edges.w, edges.z, false);
}

// How strongly the ranges in the first four taps (gray, red, green, and blue) show a premultiplied pixel, by its straight color
fn blend_if_weight(pixel: vec4<f32>) -> f32 {
	var color = vec3<f32>(0.);
	if pixel.a > 0. {
		color = pixel.rgb / pixel.a;
	}
	// The gray in whole numbers, rounding halves up, matching `gray_level`
	let levels = blend_if_levels(color);
	let channels = vec3<f32>(levels) / 255.;
	let gray = f32((30u * levels.r + 59u * levels.g + 11u * levels.b + 50u) / 100u) / 255.;

	let gray_weight = blend_if_range(gray, parameters.taps[0]);
	let red_weight = blend_if_range(channels.r, parameters.taps[1]);
	let green_weight = blend_if_range(channels.g, parameters.taps[2]);
	let blue_weight = blend_if_range(channels.b, parameters.taps[3]);
	return gray_weight * red_weight * green_weight * blue_weight;
}

// How strongly the ranges in the taps show each pixel of the content (`source`), by its own colors
@fragment
fn blend_if_content_weight(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	return vec4<f32>(blend_if_weight(textureLoad(source, vec2<i32>(position.xy), 0)));
}

// How strongly the ranges in the taps show each pixel by what lies beneath it, sampled from the scene's backdrop (`source`) where it lands as `sample_backdrop` places it.
// With `values.z` 1 it multiplies the weight so far in `secondary`, and with `values.w` 1 it eases to full where nothing lies beneath, matching `underlying_weight`.
@fragment
fn blend_if_underlying_weight(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let point = backdrop_point(position.xy);
	let backdrop = textureSampleLevel(source, linear_sampler, point / vec2<f32>(textureDimensions(source)), 0.);

	var weight = blend_if_weight(backdrop);
	if parameters.values.z > 0.5 {
		weight *= textureLoad(secondary, vec2<i32>(position.xy), 0).r;
	}
	if parameters.values.w > 0.5 {
		weight = 1. - backdrop.a * (1. - weight);
	}
	return vec4<f32>(weight);
}

// An image (`source`) faded by the weight in `secondary`
@fragment
fn blend_if_fade(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let pixel = vec2<i32>(position.xy);
	return textureLoad(source, pixel, 0) * textureLoad(secondary, pixel, 0).r;
}
