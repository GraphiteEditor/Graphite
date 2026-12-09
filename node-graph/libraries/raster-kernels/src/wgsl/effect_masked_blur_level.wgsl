// Adds a masked radius blur's level `level` (input 0), weighed by its share of each texel's interpolation (input 1), to the sum so far (input 2) if it `accumulates`
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let interpolation = input_1_load(coord);
	let level = f32(parameters.level);

	var weight = 0.;
	if abs(interpolation.r - level) < 0.5 {
		weight = 1. - interpolation.g;
	} else if abs(interpolation.r + 1. - level) < 0.5 {
		weight = interpolation.g;
	}

	var sum = vec4<f32>(0.);
	if parameters.accumulates {
		sum = input_2_load(coord);
	}
	return sum + input_0_load(coord) * weight;
}
