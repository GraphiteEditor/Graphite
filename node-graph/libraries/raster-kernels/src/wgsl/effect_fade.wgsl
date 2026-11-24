// Premultiplied channels faded by `amount`
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	return input_0_load(coord) * params().amount;
}
