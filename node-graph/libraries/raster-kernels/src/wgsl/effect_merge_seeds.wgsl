// The nearest seeds found among these texels (input 0) where they lie within `trust` texels, so they're found among what these texels hold,
// and otherwise the distance to the edge found among coarser texels (input 1, as `SeedDistance` gives it, sampled over these), scaled by `scale` into these texels.
// The distance is carried as a seed at the texel itself whose edge lies that far off, in the layout jump flooding keeps.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let local = input_0_load(coord);
	if local.z > 0.5 && seed_edge_distance(local) <= parameters.trust {
		return local;
	}

	let coarse = input_1_load(coord);
	if coarse.g < 0.5 {
		return local;
	}
	return vec4<f32>(0., 0., 1., coarse.r * parameters.scale + 0.5);
}
