// A long box along the line (as stage 1 of `MotionBlurPass` averages it) from the sheared texels (input 0) and the averages of runs of `run` of them along the line (input 1, as stage 3 gives them):
// its samples `covered` onward, `runs` runs of them, are read as those averages, and only the rest, at its ends, one by one
fn run_load(major: i32, minor: i32) -> vec4<f32> {
	let texel = motion_texel(major, minor);
	if any(texel < vec2<i32>(0)) || any(texel >= input_1_size()) {
		return vec4<f32>(0.);
	}
	return input_1_load(texel);
}

fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let axes = motion_axes(coord);
	let whole = motion_shift(axes.x).x;
	let stride = parameters.stride;
	let first = i32(floor((parameters.box_start + stride / 2.) / stride));
	let last = i32(ceil((parameters.box_end - stride / 2.) / stride));
	let covered_end = parameters.covered + i32(parameters.run * parameters.runs);

	var box = motion_box(axes, whole, first, parameters.covered - 1, BoxSum(vec4<f32>(0.), 0.));
	box = motion_box(axes, whole, covered_end, last, box);

	// Each run's samples lie wholly within the box, so each weighs a whole stride
	let run_weight = stride * f32(parameters.run);
	for (var index = 0u; index < parameters.runs; index++) {
		let major = axes.x + i32(f32(parameters.covered + i32(index * parameters.run)) * stride);
		box.sum += run_load(major, axes.y + i32(motion_shift(major).x - whole)) * run_weight;
		box.total += run_weight;
	}
	return box.sum / max(box.total, 1e-6);
}
