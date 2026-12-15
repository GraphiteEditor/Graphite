// The input's texel lying under the output pixel, for an input placed a whole number of texels off the output at the same scale
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	return input_0_load(vec2<i32>(round(input_0_texel(coord))));
}
