// A motion blur's passes measure texels along the major axis (x) and across it (y), which are the texture's y and x if `vertical`.
// The line moves `slope` across the minor axis per texel along the major axis, less the fraction `phase` that measures it from the content's origin, matching `MotionBlurShear`.
fn motion_axes(coord: vec2<i32>) -> vec2<i32> {
	if params().vertical {
		return vec2<i32>(coord.y, coord.x);
	}
	return coord;
}

fn motion_load(major: i32, minor: i32) -> vec4<f32> {
	if params().vertical {
		return texel_or_transparent(vec2<i32>(minor, major));
	}
	return texel_or_transparent(vec2<i32>(major, minor));
}

// How far the shear moves the column (or row) at `major`, as whole texels (x) and the fraction left over (y)
fn motion_shift(major: i32) -> vec2<f32> {
	let parameters = params();
	let shift = parameters.slope * (f32(major) + 0.5) - parameters.phase;
	let whole = floor(shift);
	return vec2<f32>(whole, shift - whole);
}

// The `stage` 0 moves each column across the minor axis by the fraction of its shift, 1 averages the sheared texels along the line in a box spanning `box_start` to `box_end` texels
// along the major axis, sampled `stride` apart, and 2 moves each column back by the fraction of its shift
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let axes = motion_axes(coord);

	if parameters.stage == 1u {
		let whole = motion_shift(axes.x).x;
		let stride = parameters.stride;
		let first = i32(floor((parameters.box_start + stride / 2.) / stride));
		let last = i32(ceil((parameters.box_end - stride / 2.) / stride));
		var sum = vec4<f32>(0.);
		var total = 0.;
		for (var index = first; index <= last; index++) {
			let offset = f32(index) * stride;
			let weight = min(parameters.box_end, offset + stride / 2.) - max(parameters.box_start, offset - stride / 2.);
			if weight > 0. {
				let major = axes.x + i32(offset);
				sum += motion_load(major, axes.y + i32(motion_shift(major).x - whole)) * weight;
				total += weight;
			}
		}
		return sum / max(total, 1e-6);
	}

	let fraction = motion_shift(axes.x).y;
	var sum = vec4<f32>(0.);
	if parameters.stage == 0u {
		for (var offset = -1; offset <= 2; offset++) {
			sum += motion_load(axes.x, axes.y + offset) * keys_cubic(f32(offset) - fraction);
		}
	} else {
		for (var offset = -2; offset <= 1; offset++) {
			sum += motion_load(axes.x, axes.y + offset) * keys_cubic(f32(offset) + fraction);
		}
	}
	return clipped(sum);
}
