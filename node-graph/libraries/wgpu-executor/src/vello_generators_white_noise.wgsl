// The start of the noise shader's noise state, laid out the same way in every backend's shading language as a struct of its own
struct NoiseState {
	seed: i32,
}

struct Parameters {
	corner: vec2<f32>,
	texel: vec2<f32>,
	_domain_warp: u32,
	@align(16) noise: NoiseState,
}

@group(0) @binding(0) var<uniform> parameters: Parameters;

// A random value for each square of one unit, matching the CPU's
@fragment
fn generate(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let point = parameters.corner + position.xy * parameters.texel;

	let cell = vec2<i32>(floor(point));
	let value = hash_fraction(pcg3d(vec3<u32>(bitcast<vec2<u32>>(cell), bitcast<u32>(parameters.noise.seed))).x);

	return vec4<f32>(vec3<f32>(gray_level(value)), 1.);
}
