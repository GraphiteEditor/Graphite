// The helpers of unsharp masking and high passes

// The blurred visibilities between which unsharp masking eases from comparing a texel against its own color to the visible colors' average, matching `AVERAGE_VISIBILITY_RAMP`
const AVERAGE_VISIBILITY_RAMP: vec2<f32> = vec2<f32>(8. / 255., 24. / 255.);

// For PSD interop, the middle gray a high pass centers its differences on, matching `HIGH_PASS_GRAY`
const HIGH_PASS_GRAY: f32 = 128. / 255.;

// For PSD interop, the Sobel gradient lengths between which Edges Only ramps from no change to the whole of it, matching `EDGE_GAIN_RAMP`
const EDGE_GAIN_RAMP: vec2<f32> = vec2<f32>(0.25, 1.);

// The average of the visible colors a texel's own straight color is compared against, from the blur of them made opaque among the rest left out (`blurred`),
// easing into its own color where too little of the blur lands on visible colors to know their average
fn visible_average(own: vec3<f32>, blurred: vec4<f32>) -> vec3<f32> {
	let weight = clamp((blurred.a - AVERAGE_VISIBILITY_RAMP.x) / (AVERAGE_VISIBILITY_RAMP.y - AVERAGE_VISIBILITY_RAMP.x), 0., 1.);
	return select(own, own + (blurred.rgb / blurred.a - own) * weight, weight > 0.);
}
