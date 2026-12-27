// Recolors the artwork beneath an overlay's marks so the marks show over any color

@group(0) @binding(0) var artwork: texture_2d<f32>;
@group(0) @binding(1) var pins: texture_2d<f32>;
@group(0) @binding(2) var marks: texture_2d<f32>;

const HALF_RANGE: f32 = 128. / 255.;

// How much of each channel's square goes into the square of the perceived brightness
const BRIGHTNESS_WEIGHTS: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// The least difference in perceived brightness between a mark and what's beneath it, for which every color has room on one side
const MIN_BRIGHTNESS_DIFFERENCE: f32 = 0.45;

struct VertexOutput {
	@builtin(position) position: vec4<f32>,
	// How far across and down the target it is, from 0 to 1
	@location(0) part: vec2<f32>,
}

// One triangle that covers the whole target
@vertex
fn vertex(@builtin(vertex_index) index: u32) -> VertexOutput {
	let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return VertexOutput(vec4<f32>(corner * 2. - 1., 0., 1.), vec2<f32>(corner.x, 1. - corner.y));
}

// Each channel's inverse, moved to half the range from the channel where it lies nearer, since the inverse of a middle value barely differs from it
fn contrasting(color: vec3<f32>) -> vec3<f32> {
	let inverse = 1. - color;
	let lighter = max(inverse, color + HALF_RANGE);
	let darker = min(inverse, color - HALF_RANGE);
	let mark = select(lighter, darker, color >= vec3<f32>(0.5));

	// Channels inverted in opposite directions can leave a color about as bright as it was, so it's then brought closer to white or black
	let brightness = sqrt(dot(BRIGHTNESS_WEIGHTS, color * color));
	let mark_brightness = sqrt(dot(BRIGHTNESS_WEIGHTS, mark * mark));
	if brightness >= 0.5 {
		return mark * min(1., (brightness - MIN_BRIGHTNESS_DIFFERENCE) / max(mark_brightness, 1e-4));
	}

	let needed = brightness + MIN_BRIGHTNESS_DIFFERENCE;
	if mark_brightness >= needed {
		return mark;
	}

	// The part of the way to white, as the root of the quadratic for the square of the brightness along it
	let to_white = 1. - mark;
	let a = dot(BRIGHTNESS_WEIGHTS, to_white * to_white);
	let b = dot(BRIGHTNESS_WEIGHTS, mark * to_white);
	let c = mark_brightness * mark_brightness - needed * needed;
	return mark + to_white * clamp((sqrt(max(b * b - a * c, 0.)) - b) / max(a, 1e-6), 0., 1.);
}

// The color with straight alpha drawn over another
fn over(color: vec4<f32>, under: vec4<f32>) -> vec4<f32> {
	let alpha = color.a + under.a * (1. - color.a);
	if alpha <= 0. {
		return vec4<f32>(0.);
	}
	return vec4<f32>((color.rgb * color.a + under.rgb * under.a * (1. - color.a)) / alpha, alpha);
}

// The artwork with straight alpha, drawn over by the pins and then by the marks in the colors contrasting with both
@fragment
fn recolor_beneath_marks(input: VertexOutput) -> @location(0) vec4<f32> {
	let artwork_beneath = textureLoad(artwork, min(vec2<i32>(input.position.xy), vec2<i32>(textureDimensions(artwork)) - 1), 0);

	// These may be drawn for a viewport of another size than the target's, as after a resize
	let pin = textureLoad(pins, vec2<i32>(input.part * vec2<f32>(textureDimensions(pins))), 0);
	let coverage = textureLoad(marks, vec2<i32>(input.part * vec2<f32>(textureDimensions(marks))), 0).a;
	let beneath = over(pin, artwork_beneath);

	// A mark over nothing is white, as the inverse of black
	let mark = mix(vec3<f32>(1.), contrasting(beneath.rgb), beneath.a);
	return over(vec4<f32>(mark, coverage), beneath);
}
