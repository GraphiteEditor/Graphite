// Charts each pixel of a stroke's area along its paths as `PathChart` does on the CPU, from the pieces its tile lists in path order,
// and paints it with a gradient's ramp read at its position, as `ChartedGradient` does on the CPU.
// The data texture holds, in order: each tile's first entry and entry count, the entries (piece indices, four to a texel),
// the pieces (three texels each), the contours (two texels each), the dash intervals, and the ramp's samples (two texels each).

struct Parameters {
	// The affine transform from a pixel's position in the target to the chart's space: its linear part's columns, then its translation
	pixel_to_chart: vec4<f32>,
	pixel_to_chart_translation: vec2<f32>,
	width: f32,
	cap_reach: f32,
	drawn_half_width: f32,
	side_sign: f32,
	round_caps: u32,
	tiles_across: u32,
	pieces_start: u32,
	contours_start: u32,
	ramp_start: u32,
	ramp_length: u32,
	spread: u32,
	// Whether the ramp runs across the stroke (v) rather than along its paths (u)
	across: u32,
	_padding_0: u32,
	_padding_1: u32,
}

@group(0) @binding(0) var<uniform> parameters: Parameters;
@group(0) @binding(1) var data: texture_2d<f32>;

// Match `DATA_ROW_LENGTH` and `TILE_SIZE` in `vello_path_chart.rs`
const DATA_ROW_LENGTH: u32 = 1024u;
const TILE_SIZE: u32 = 16u;

const EXTENDS_BACKWARD: u32 = 1u;
const EXTENDS_FORWARD: u32 = 2u;
// The join kind, in the flags' next two bits
const JOIN_NONE: u32 = 0u;
const JOIN_ROUND: u32 = 1u;
const JOIN_BEVEL: u32 = 3u;

const SPREAD_REFLECT: u32 = 1u;
const SPREAD_REPEAT: u32 = 2u;

const FAR: f32 = 3.4e38;

struct Piece {
	start: vec2<f32>,
	end: vec2<f32>,
	arc_start: f32,
	arc_span: f32,
	contour: u32,
	flags: u32,
	next_direction: vec2<f32>,
	incoming_direction: vec2<f32>,
}

struct Contour {
	length: f32,
	band_start: f32,
	closed: bool,
	first_interval: u32,
	// 0 where the stroke draws all of a closed contour
	interval_count: u32,
}

struct Charted {
	found: bool,
	coordinates: vec2<f32>,
}

// One triangle that covers the whole target
@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(corner * 2. - 1., 0., 1.);
}

fn texel(index: u32) -> vec4<f32> {
	return textureLoad(data, vec2<i32>(i32(index % DATA_ROW_LENGTH), i32(index / DATA_ROW_LENGTH)), 0);
}

fn load_piece(index: u32) -> Piece {
	let first = texel(parameters.pieces_start + 3u * index);
	let second = texel(parameters.pieces_start + 3u * index + 1u);
	let third = texel(parameters.pieces_start + 3u * index + 2u);
	return Piece(first.xy, first.zw, second.x, second.y, u32(second.z), u32(second.w), third.xy, third.zw);
}

fn load_contour(index: u32) -> Contour {
	let first = texel(parameters.contours_start + 2u * index);
	let second = texel(parameters.contours_start + 2u * index + 1u);
	return Contour(first.x, first.y, first.z != 0., u32(second.x), u32(second.y));
}

// The piece the entry at this index lists
fn entry_piece(entry: u32) -> u32 {
	return u32(texel(entry / 4u)[entry % 4u]);
}

fn right_normal(direction: vec2<f32>) -> vec2<f32> {
	return parameters.side_sign * vec2<f32>(-direction.y, direction.x);
}

fn coordinates(contour: Contour, arc: f32, across: f32) -> vec2<f32> {
	return vec2<f32>(arc / contour.length, (across - contour.band_start) / parameters.width);
}

fn in_band(contour: Contour, across: f32) -> bool {
	return contour.band_start <= across && across <= contour.band_start + parameters.width;
}

// How far `arc` lies past the nearest of the contour's sorted, disjoint drawn intervals, or 0 within one. O(log intervals).
fn distance_past_intervals(contour: Contour, arc: f32) -> f32 {
	var low = 0u;
	var high = contour.interval_count;
	while low < high {
		let middle = (low + high) / 2u;
		if texel(contour.first_interval + middle).x <= arc {
			low = middle + 1u;
		} else {
			high = middle;
		}
	}

	var distance = FAR;
	if low > 0u {
		distance = max(arc - texel(contour.first_interval + low - 1u).y, 0.);
	}
	if low < contour.interval_count {
		distance = min(distance, texel(contour.first_interval + low).x - arc);
	}
	return distance;
}

// How far `arc` lies past the nearest end of what the stroke draws, where a closed contour's dashes continue across its start point
fn distance_past_drawn(contour: Contour, arc: f32) -> f32 {
	if contour.interval_count == 0u {
		return 0.;
	}

	let distance = distance_past_intervals(contour, arc);
	if !contour.closed {
		return distance;
	}
	return min(distance, min(distance_past_intervals(contour, arc - contour.length), distance_past_intervals(contour, arc + contour.length)));
}

// Whether the stroke draws at `arc` along the contour and `across` from its path, counting the caps past the ends of what it draws
fn draws(contour: Contour, arc: f32, across: f32) -> bool {
	let past = distance_past_drawn(contour, arc);
	if past <= 0. {
		return true;
	}
	if parameters.round_caps != 0u {
		return past * past + across * across <= parameters.cap_reach * parameters.cap_reach;
	}
	return past <= parameters.cap_reach;
}

// The body of the stroke around the piece, extended past an open contour's ends through its caps
fn body_coordinates(piece: Piece, contour: Contour, point: vec2<f32>) -> Charted {
	let chord = piece.end - piece.start;
	let offset = point - piece.start;
	let along = dot(offset, chord) / dot(chord, chord);
	let before_start = along < 0. && (piece.flags & EXTENDS_BACKWARD) == 0u;
	let past_end = along > 1. && (piece.flags & EXTENDS_FORWARD) == 0u;
	if before_start || past_end {
		return Charted(false, vec2<f32>(0.));
	}

	let across = dot(offset, right_normal(normalize(chord)));
	let arc = piece.arc_start + along * piece.arc_span;
	if !in_band(contour, across) || !draws(contour, arc, across) {
		return Charted(false, vec2<f32>(0.));
	}
	return Charted(true, coordinates(contour, arc, across));
}

// The wedge on the outer side of the corner at the piece's end, which takes the corner's arc length
fn join_coordinates(piece: Piece, contour: Contour, point: vec2<f32>) -> Charted {
	let kind = (piece.flags >> 2u) & 3u;
	let incoming = piece.incoming_direction;
	let outgoing = piece.next_direction;
	let offset = point - piece.end;
	if kind == JOIN_NONE || dot(offset, incoming) <= 0. || dot(offset, outgoing) >= 0. {
		return Charted(false, vec2<f32>(0.));
	}

	// The outer side is opposite the turn, except at a full reversal, where both sides are outer
	let across_incoming = dot(offset, right_normal(incoming));
	let across_outgoing = dot(offset, right_normal(outgoing));
	let turn = dot(outgoing, right_normal(incoming));
	var outer_side = 1.;
	if turn != 0. {
		outer_side = -sign(turn);
	} else if across_incoming < 0. {
		outer_side = -1.;
	}

	// A miter or bevel measures the larger distance from the two pieces' lines
	var distance = length(offset);
	if kind != JOIN_ROUND {
		distance = max(outer_side * across_incoming, outer_side * across_outgoing);
	}
	let across = outer_side * distance;

	// The bevel's line passes through both outer edges
	if kind == JOIN_BEVEL {
		let outer_normals = outer_side * (right_normal(incoming) + right_normal(outgoing));
		if dot(offset, outer_normals) >= parameters.drawn_half_width * (1. + dot(incoming, outgoing)) {
			return Charted(false, vec2<f32>(0.));
		}
	}

	let arc = piece.arc_start + piece.arc_span;
	if !in_band(contour, across) || !draws(contour, arc, across) {
		return Charted(false, vec2<f32>(0.));
	}
	return Charted(true, coordinates(contour, arc, across));
}

// The coordinates of `point` from the latest listed piece that draws over it, or else from the nearest listed piece. O(listed pieces).
fn chart_at(point: vec2<f32>, first_entry: u32, entry_count: u32) -> Charted {
	var charted = Charted(false, vec2<f32>(0.));
	for (var entry = first_entry; entry < first_entry + entry_count; entry++) {
		let piece = load_piece(entry_piece(entry));
		// A piece too short for single precision has no direction to chart by
		if all(piece.start == piece.end) {
			continue;
		}
		let contour = load_contour(piece.contour);

		let body = body_coordinates(piece, contour, point);
		if body.found {
			charted = body;
		}
		let join = join_coordinates(piece, contour, point);
		if join.found {
			charted = join;
		}
	}
	if charted.found || entry_count == 0u {
		return charted;
	}

	// Antialiased fringes no piece draws over take the nearest piece, measured across its line, with ties going to the later piece
	var nearest_distance_squared = FAR;
	var nearest_entry = first_entry;
	var nearest_along = 0.;
	for (var entry = first_entry; entry < first_entry + entry_count; entry++) {
		let piece = load_piece(entry_piece(entry));
		if all(piece.start == piece.end) {
			continue;
		}
		let chord = piece.end - piece.start;
		let along = clamp(dot(point - piece.start, chord) / dot(chord, chord), 0., 1.);
		let gap = point - (piece.start + chord * along);
		let distance_squared = dot(gap, gap);
		if distance_squared <= nearest_distance_squared {
			nearest_distance_squared = distance_squared;
			nearest_entry = entry;
			nearest_along = along;
		}
	}

	let piece = load_piece(entry_piece(nearest_entry));
	let across = dot(point - piece.start, right_normal(normalize(piece.end - piece.start)));
	return Charted(true, coordinates(load_contour(piece.contour), piece.arc_start + nearest_along * piece.arc_span, across));
}

// The chart coordinates at the center of the pixel at `pixel`, from the pieces its tile lists
fn chart_pixel(pixel: vec2<f32>) -> Charted {
	let tile = vec2<u32>(pixel) / TILE_SIZE;
	let header = texel(tile.y * parameters.tiles_across + tile.x);
	let point = parameters.pixel_to_chart.xy * pixel.x + parameters.pixel_to_chart.zw * pixel.y + parameters.pixel_to_chart_translation;
	return chart_at(point, u32(header.x), u32(header.y));
}

// The position along the ramp at chart coordinates (u, v), as `ChartedGradient::gradient_position` gives it
fn gradient_position(coordinates: vec2<f32>) -> f32 {
	return select(coordinates.x, coordinates.y, parameters.across != 0u);
}

fn ramp_sample_color(index: u32) -> vec4<f32> {
	return texel(parameters.ramp_start + 2u * index);
}

fn ramp_sample_position(index: u32) -> f32 {
	return texel(parameters.ramp_start + 2u * index + 1u).x;
}

// The ramp's gamma-encoded color in straight alpha at `position`, folded onto the ramp by the spread, where the later of samples sharing a position takes over there
fn ramp_color(unfolded: f32) -> vec4<f32> {
	var position = unfolded;
	if parameters.spread == SPREAD_REFLECT {
		let cycle = position - 2. * floor(position / 2.);
		position = select(cycle, 2. - cycle, cycle > 1.);
	} else if parameters.spread == SPREAD_REPEAT {
		position = position - floor(position);
	}

	// The count of samples at or before the position
	var low = 0u;
	var high = parameters.ramp_length;
	while low < high {
		let middle = (low + high) / 2u;
		if ramp_sample_position(middle) <= position {
			low = middle + 1u;
		} else {
			high = middle;
		}
	}

	if low == 0u {
		return ramp_sample_color(0u);
	}
	if low >= parameters.ramp_length {
		return ramp_sample_color(parameters.ramp_length - 1u);
	}
	let start = ramp_sample_position(low - 1u);
	let end = ramp_sample_position(low);
	return mix(ramp_sample_color(low - 1u), ramp_sample_color(low), (position - start) / (end - start));
}

// The gradient's premultiplied color at each pixel
@fragment
fn paint(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let charted = chart_pixel(position.xy);
	if !charted.found {
		return vec4<f32>(0.);
	}
	let color = ramp_color(gradient_position(charted.coordinates));
	return vec4<f32>(color.rgb * color.a, color.a);
}

// The chart coordinates at each pixel, with 1 in blue where any piece charts it, for comparing with the CPU's chart
@fragment
fn chart(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let charted = chart_pixel(position.xy);
	return vec4<f32>(charted.coordinates, select(0., 1., charted.found), 1.);
}
