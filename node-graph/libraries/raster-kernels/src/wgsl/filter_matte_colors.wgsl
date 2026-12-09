// The content (input 0) composited over an opaque gray of level `gray`, which a matted filter reads
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let color = input_0_load(coord);
	return vec4<f32>(color.rgb + params().gray * (1. - color.a), 1.);
}
