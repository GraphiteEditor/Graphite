// What the unsharp mask compares the image (input 0) against for Edges Only: its straight colors moved toward their neighbors' visible average (input 1) by the share their edge gains (input 2) give,
// made opaque so the unsharp mask reads them as the whole average. For the `coverage`, it's the coverage moved toward its neighbors' average instead.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let image = input_0_load(coord);
	let neighbors = input_1_load(coord);
	let gains = input_2_load(coord);

	if params().coverage {
		return vec4<f32>(0., 0., 0., image.a + (neighbors.a - image.a) * gains.a);
	}
	if image.a <= 0. {
		return vec4<f32>(0.);
	}
	let own = image.rgb / image.a;
	return vec4<f32>(own + (visible_average(own, neighbors) - own) * gains.rgb, 1.);
}
