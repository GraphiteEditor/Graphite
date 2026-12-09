// A masked box blur's running sums count each channel as a low digit below this and a high digit counting how many of it the sum holds, as `effect_variable_box.wgsl` reads them
const RUNNING_SUM_DIGIT: f32 = 1048576.;

// Adds to each texel's running sums (input 0) those ending each block of `block` texels before it along the axis, x unless `vertical`, within a block 16 times as long,
// so passes of blocks 1, 16, 256, and so on long sum whole rows or columns
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let axis = select(vec2<i32>(1, 0), vec2<i32>(0, 1), parameters.vertical);
	let block = parameters.block;
	let within = dot(coord, axis) % (16 * block);

	var sums = input_0_load(coord);
	for (var before = 0; before < within / block; before++) {
		sums += input_0_load(coord + axis * ((before + 1) * block - 1 - within));
	}

	// Each low digit's overflow carries into its high digit
	let carries = floor(sums.xz / RUNNING_SUM_DIGIT);
	return vec4<f32>(sums.x - carries.x * RUNNING_SUM_DIGIT, sums.y + carries.x, sums.z - carries.y * RUNNING_SUM_DIGIT, sums.w + carries.y);
}
