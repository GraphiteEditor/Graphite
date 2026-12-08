// A bevel's highlight, or if `shadow` its shadow, from how much brighter than a flat surface's brightness `light_z` it's lit, matching `bevel_lighting`
fn bevel_amount_of(brighter: f32, light_z: f32, shadow: bool) -> f32 {
	if shadow {
		return select(0., clamp(-brighter / light_z, 0., 1.), light_z > 0.);
	}
	return select(0., clamp(brighter / (1. - light_z), 0., 1.), light_z < 1.);
}
