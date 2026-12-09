// The extremes (input 0) widened by `distance` texels each way along the axis, from the two windows that far to either side, which span the wider one if `distance` is at most their reach.
// One past an edge reads the window at the edge instead, which lies within the wider one and also reaches beyond the edge.
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let last = input_0_size() - 1;
	let shift = neighborhood_step(parameters.vertical) * parameters.distance;

	let before = input_0_load(clamp(coord - shift, vec2<i32>(0), last));
	let after = input_0_load(clamp(coord + shift, vec2<i32>(0), last));
	return neighborhood_extremes(before, after, parameters.maximum);
}
