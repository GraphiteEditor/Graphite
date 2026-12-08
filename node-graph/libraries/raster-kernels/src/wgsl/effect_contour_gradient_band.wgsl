// A band's coverage (input 0) of a contour gradient, at each texel's place across the outline from its nearest seeds inside the content (input 1, measuring how far out it lies)
// and outside it (input 2, how far in), matching the CPU's `contour_gradient_position`: rounded to the gradient's 256 samples of straight colors, then faded by the `opacity`
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let coverage = input_0_load(coord).a;
	if coverage <= 0. {
		return vec4<f32>(0.);
	}

	// Each texel's center lies half a texel short of its distance from the edge, inside or out
	let to_inside = input_1_load(coord);
	let to_outside = input_2_load(coord);
	var outward = 0.;
	if to_inside.z > 0.5 {
		outward = max(seed_edge_distance(to_inside), 0.);
	}
	var inward = 0.;
	if to_outside.z > 0.5 {
		inward = max(seed_edge_distance(to_outside), 0.);
	}
	let place = floor(clamp((parameters.start - (outward - inward)) / parameters.span, 0., 1.) * 255. + 0.5) / 255.;

	let color = gradient(place);
	let alpha = color.a * parameters.opacity * coverage;
	return vec4<f32>(color.rgb * alpha, alpha);
}
