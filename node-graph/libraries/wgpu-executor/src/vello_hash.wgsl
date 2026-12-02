// PCG3D from Jarzynski and Olano's "Hash Functions for GPU Rendering", which spreads every input bit across the result, matching the CPU's `pcg3d`
fn pcg3d(input: vec3<u32>) -> vec3<u32> {
	var v = input * 1664525u + 1013904223u;
	v.x += v.y * v.z;
	v.y += v.z * v.x;
	v.z += v.x * v.y;
	v ^= v >> vec3<u32>(16u);
	v.x += v.y * v.z;
	v.y += v.z * v.x;
	v.z += v.x * v.y;
	return v;
}

// A hash's top 24 bits as a fraction from 0 to 1, which an f32 holds exactly, matching the CPU's `hash_fraction`
fn hash_fraction(hash: u32) -> f32 {
	return f32(hash >> 8u) / 16777216.;
}
