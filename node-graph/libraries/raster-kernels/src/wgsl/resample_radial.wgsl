// Matching `RADIAL_SAMPLES_PER_PIXEL` and `MAX_RADIAL_SAMPLES`
const RADIAL_SAMPLES_PER_TEXEL: f32 = 2.;
const MAX_RADIAL_SAMPLES: u32 = 512u;

// A radial blur around or through its center, spanning `extent` (a spin's angle, or a zoom's share of the distance to the center), spinning unless it's a `zoom`,
// at up to `texels_per_length` texels per unit of its circle's space along an arc, matching `RadialBlur::sample`.
// The `to_circle` map carries texel positions into its circle's space measured from the center, and `from_circle` carries them back.
// A `count` other than 0 takes that many samples everywhere instead, as the pass taking a long blur's samples from a shorter one's does.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let to_circle = mat3x2<f32>(vec2<f32>(parameters.to_circle[0], parameters.to_circle[1]), vec2<f32>(parameters.to_circle[2], parameters.to_circle[3]), vec2<f32>(parameters.to_circle[4], parameters.to_circle[5]));
	let from_circle = mat3x2<f32>(
		vec2<f32>(parameters.from_circle[0], parameters.from_circle[1]),
		vec2<f32>(parameters.from_circle[2], parameters.from_circle[3]),
		vec2<f32>(parameters.from_circle[4], parameters.from_circle[5]),
	);
	let offset = to_circle * vec3<f32>(vec2<f32>(coord) + 0.5, 1.);
	let extent = parameters.extent;
	let samples_along = length(offset) * extent * parameters.texels_per_length * RADIAL_SAMPLES_PER_TEXEL;
	let count = select(u32(clamp(ceil(samples_along) + 1., 1., f32(MAX_RADIAL_SAMPLES))), parameters.count, parameters.count > 0u);

	var sum = vec4<f32>(0.);
	for (var index = 0u; index < count; index++) {
		// In the middle of an equal share of the arc or line, which runs from -0.5 to 0.5 and centers on the point
		let along = (f32(index) + 0.5) / f32(count) - 0.5;

		var point = offset * (1. - extent * along);
		if !parameters.zoom {
			let turn = vec2<f32>(cos(extent * along), sin(extent * along));
			point = vec2<f32>(turn.x * offset.x - turn.y * offset.y, turn.y * offset.x + turn.x * offset.y);
		}
		sum += sample_bilinear(from_circle * vec3<f32>(point, 1.));
	}
	return sum / f32(count);
}
