// Places the shadows and glows (input 1) beneath the image (input 0), each already knocked out by the content as far as it hides them
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let image = input_0_load(coord);
	let beneath = input_1_load(coord);
	return image + beneath * (1. - image.a);
}
