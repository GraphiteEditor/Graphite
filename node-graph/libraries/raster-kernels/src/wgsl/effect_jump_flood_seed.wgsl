// Jump flooding keeps each texel's offset to the nearest seed found so far (xy), whether one is found (z), and how much of that seed lies outside what it seeds (w).
// The seeds are the texels the content's silhouette covers at all, or leaves uncovered at all if `inward`, so an antialiased edge is placed within its texel by its coverage.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let alpha = clamp(input_0_load(coord).a, 0., 1.);
	let covered = select(alpha, 1. - alpha, params().inward);
	return vec4<f32>(0., 0., select(0., 1., covered > 0.), 1. - covered);
}
