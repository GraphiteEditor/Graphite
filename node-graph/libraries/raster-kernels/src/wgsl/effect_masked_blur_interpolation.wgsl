// The level below a masked radius blur's luminance (input 0, in alpha) and the share of the level above, looked up in the `blends` table by the luminance's 8-bit code,
// matching `masked_radius_blur_interpolation`
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let code = clamp(i32(round(input_0_load(coord).a * 255.)), 0, 255);
	return textureLoad(blends_texture, vec2<i32>(code, 0), 0);
}
