// An image (input 0) shown as much as a mask's feathered coverage (input 1) mapped along the density's line, matching `mask_density_line`
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let shown = clamp(parameters.slope * input_1_load(coord).a + parameters.intercept, 0., 1.);
	return input_0_load(coord) * shown;
}
