// The straight colors of the image (input 0) made opaque where the full-strength content (input 1) covers them at least `least_alpha` and the rest left out,
// so dividing their blur by its alpha averages the visible colors alone
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let color = input_0_load(coord);
	let visible = color.a > 0. && input_1_load(coord).a >= params().least_alpha;
	return select(vec4<f32>(0.), vec4<f32>(color.rgb / color.a, 1.), visible);
}
