// Matching `HALFTONE_SNAP_NUDGE`, `HALFTONE_RADIUS_ITERATIONS`, and `HALFTONE_SUBSAMPLES`
const HALFTONE_SNAP_NUDGE: f32 = 1. / 1024.;
const HALFTONE_RADIUS_ITERATIONS: i32 = 20;
const HALFTONE_SUBSAMPLES: u32 = 4u;

// The cosine and sine of the turn of `channel`'s screen
fn screen_turn(channel: u32) -> vec2<f32> {
	let turns = params().turns;
	return vec2<f32>(turns[2u * channel], turns[2u * channel + 1u]);
}

// Where the lattice point of `cell` of `channel`'s screen lies from the content's origin, matching `HalftoneScreen::lattice_point`
fn lattice_point(channel: u32, cell: vec2<f32>) -> vec2<f32> {
	let parameters = params();
	let along = parameters.side * (cell + parameters.phase);
	let turn = screen_turn(channel);
	return vec2<f32>(parameters.offset[0], parameters.offset[1]) + vec2<f32>(along.x * turn.x - along.y * turn.y, along.x * turn.y + along.y * turn.x);
}

// The lattice cell of `channel`'s screen nearest a point from the content's origin, matching `HalftoneScreen::cell_at`
fn lattice_cell_at(channel: u32, point: vec2<f32>) -> vec2<f32> {
	let parameters = params();
	let from_offset = point - vec2<f32>(parameters.offset[0], parameters.offset[1]);
	let turn = screen_turn(channel);
	let along = vec2<f32>(from_offset.x * turn.x + from_offset.y * turn.y, -from_offset.x * turn.y + from_offset.y * turn.x);
	return round(along / parameters.side - parameters.phase);
}

// The center of the dot of `cell`, from the content's origin, on the nearest whole unit (a unit farther out where that's negative), matching `HalftoneScreen::dot_center`
fn dot_center(channel: u32, cell: vec2<f32>) -> vec2<f32> {
	let nudged = lattice_point(channel, cell) + HALFTONE_SNAP_NUDGE;
	let whole = floor(nudged);
	let past_half = select(vec2<f32>(0.), vec2<f32>(1.), nudged - whole >= vec2<f32>(0.5));
	return whole + past_half - select(vec2<f32>(0.), vec2<f32>(1.), whole < vec2<f32>(0.));
}

// The area of a disc of `radius` clipped to the square cell `side` across that it's centered in, matching `disc_in_cell_area`
fn disc_in_cell_area(radius: f32, side: f32) -> f32 {
	let half = side / 2.;
	if radius <= half {
		return PI * radius * radius;
	}
	if radius >= half * sqrt(2.) {
		return side * side;
	}
	let segment = radius * radius * acos(half / radius) - half * sqrt(radius * radius - half * half);
	return PI * radius * radius - 4. * segment;
}

// The radius of a dot covering the `ink` share of the square cell `side` across that clips it, matching `halftone_dot_radius`
fn halftone_dot_radius(ink: f32, side: f32) -> f32 {
	let largest = side / 2. * sqrt(2.);
	if ink <= 0. {
		return 0.;
	}
	if ink >= 1. {
		return largest;
	}
	let target_area = ink * side * side;
	var low = 0.;
	var high = largest;
	for (var iteration = 0; iteration < HALFTONE_RADIUS_ITERATIONS; iteration++) {
		let middle = (low + high) / 2.;
		if disc_in_cell_area(middle, side) < target_area {
			low = middle;
		} else {
			high = middle;
		}
	}
	return (low + high) / 2.;
}
