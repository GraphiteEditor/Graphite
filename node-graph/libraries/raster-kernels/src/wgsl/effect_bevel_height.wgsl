// A bevel's height from 0 to 1, shaped by the style over a slope `size` texels wide, from the nearest seeds inside (input 0) and outside (input 1)
fn kernel(coord: vec2<i32>) -> vec4<f32> {
	let parameters = params();
	let to_inside = input_0_load(coord);
	let to_outside = input_1_load(coord);
	let size = parameters.size;

	// Positive inside the silhouette and negative outside it, by the distance to the edge each side's seeds place within their texels
	let far = 4. * size + 4.;
	var signed_distance: f32;
	if to_inside.z < 0.5 {
		signed_distance = -far;
	} else if to_outside.z < 0.5 {
		signed_distance = far;
	} else {
		signed_distance = max(seed_edge_distance(to_outside), 0.) - max(seed_edge_distance(to_inside), 0.);
	}

	var progress: f32;
	switch parameters.style {
		case 0u: {
			progress = signed_distance / size;
		}
		case 1u: {
			progress = (signed_distance + size) / size;
		}
		case 2u: {
			progress = (signed_distance + size / 2.) / size;
		}
		default: {
			progress = abs(signed_distance) / (size / 2.);
		}
	}
	let height = clamp(progress, 0., 1.);
	return vec4<f32>(height * height * (3. - 2. * height));
}
