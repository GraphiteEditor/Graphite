@group(0) @binding(BINDING) var TABLE_texture: texture_2d<f32>;

fn TABLE_load(index: u32) -> vec4<f32> {
	let width = textureDimensions(TABLE_texture).x;
	return textureLoad(TABLE_texture, vec2<i32>(i32(index % width), i32(index / width)), 0);
}
