// Hides what lies beneath (input 0) behind the content at full strength (input 1), where the `fill` fades the content showing over it.
// The faded content shows what's beneath through 1 - fill × alpha of it, of which only 1 - alpha may show this.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let alpha = input_1_load(coord).a;
	let shown = (1. - alpha) / max(1. - params().fill * alpha, 1e-6);
	return input_0_load(coord) * shown;
}
