// The `stage` 0 moves each column across the minor axis by the fraction of its shift, 1 averages the sheared texels along the line in a box spanning `box_start` to `box_end` texels
// along the major axis, sampled `stride` apart, 2 moves each column back by the fraction of its shift, and 3 averages the `run` texels sampled `stride` apart along the line from each texel,
// which a long box takes in place of its own samples (see `MotionBlurRuns`)
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let axes = motion_axes(coord);

	if parameters.stage == 1u {
		let stride = parameters.stride;
		let first = i32(floor((parameters.box_start + stride / 2.) / stride));
		let last = i32(ceil((parameters.box_end - stride / 2.) / stride));
		let box = motion_box(axes, motion_shift(axes.x).x, first, last, BoxSum(vec4<f32>(0.), 0.));
		return box.sum / max(box.total, 1e-6);
	}

	if parameters.stage == 3u {
		let whole = motion_shift(axes.x).x;
		var sum = vec4<f32>(0.);
		for (var index = 0u; index < parameters.run; index++) {
			let major = axes.x + i32(f32(index) * parameters.stride);
			sum += motion_load(major, axes.y + i32(motion_shift(major).x - whole));
		}
		return sum / f32(max(parameters.run, 1u));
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
