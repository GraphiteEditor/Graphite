// For PSD interop, how many standard deviations Gaussian noise reaches, matching `GAUSSIAN_NOISE_LIMIT`
const GAUSSIAN_NOISE_LIMIT: f32 = 3.5;

// The offsets Speckle gives a texel's colors: its noise averaged over its samples (Gaussian if `gaussian`), the same for every color if `monochromatic`,
// scaled by the `amount` and kept within the `extent` either way
fn noise_offsets(coord: vec2<i32>) -> vec3<f32> {
	let parameters = params();
	let counts = sample_counts();
	var sum = vec3<f32>(0.);
	for (var row = 0u; row < counts.y; row++) {
		for (var column = 0u; column < counts.x; column++) {
			let offset = sample_offset(column, row);
			let offsets = field_values(coord, offset, parameters.offsets_seed);

			// The Box-Muller transform of two uniform values into one with a normal distribution
			if parameters.gaussian {
				let angles = field_values(coord, offset, parameters.angles_seed);
				sum += clamp(sqrt(-2. * log(offsets)) * cos(6.2831855 * angles), vec3<f32>(-GAUSSIAN_NOISE_LIMIT), vec3<f32>(GAUSSIAN_NOISE_LIMIT));
			} else {
				sum += 2. * offsets - 1.;
			}
		}
	}

	var noise = sum / f32(counts.x * counts.y);
	if parameters.monochromatic {
		noise = vec3<f32>(noise.x);
	}
	return clamp(noise * parameters.amount, vec3<f32>(-parameters.extent), vec3<f32>(parameters.extent));
}

// Each straight gamma-encoded color of the image (input 0) offset by noise and clamped, with the coverage kept
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let color = input_0_load(coord);
	if color.a <= 0. {
		return vec4<f32>(0.);
	}
	let noisy = clamp(color.rgb / color.a + noise_offsets(coord), vec3<f32>(0.), vec3<f32>(1.));
	return vec4<f32>(noisy * color.a, color.a);
}
