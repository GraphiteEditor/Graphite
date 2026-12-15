// A motion blur's passes measure texels along the major axis (x) and across it (y), which are the texture's y and x if `vertical`.
// The line moves `slope` across the minor axis per texel along the major axis, less the fraction `phase` that measures it from the content's origin, matching `MotionBlurShear`.
fn motion_axes(coord: vec2<i32>) -> vec2<i32> {
	if params().vertical {
		return vec2<i32>(coord.y, coord.x);
	}
	return coord;
}

// The texel at `major` and `minor` along the axes
fn motion_texel(major: i32, minor: i32) -> vec2<i32> {
	if params().vertical {
		return vec2<i32>(minor, major);
	}
	return vec2<i32>(major, minor);
}

fn motion_load(major: i32, minor: i32) -> vec4<f32> {
	return texel_or_transparent(motion_texel(major, minor));
}

// How far the shear moves the column (or row) at `major`, as whole texels (x) and the fraction left over (y)
fn motion_shift(major: i32) -> vec2<f32> {
	let parameters = params();
	let shift = parameters.slope * (f32(major) + 0.5) - parameters.phase;
	let whole = floor(shift);
	return vec2<f32>(whole, shift - whole);
}

// A weighted sum of samples along the line and the total of their weights
struct BoxSum {
	sum: vec4<f32>,
	total: f32,
}

// The box's samples `first` to `last` along the line through the texel at `axes`, sampled `stride` apart, each weighted by how much of the box from `box_start` to `box_end` it covers,
// added to the `running` sum
fn motion_box(axes: vec2<i32>, whole: f32, first: i32, last: i32, running: BoxSum) -> BoxSum {
	let parameters = params();
	let stride = parameters.stride;
	var result = running;
	for (var index = first; index <= last; index++) {
		let offset = f32(index) * stride;
		let weight = min(parameters.box_end, offset + stride / 2.) - max(parameters.box_start, offset - stride / 2.);
		if weight > 0. {
			let major = axes.x + i32(offset);
			result.sum += motion_load(major, axes.y + i32(motion_shift(major).x - whole)) * weight;
			result.total += weight;
		}
	}
	return result;
}
