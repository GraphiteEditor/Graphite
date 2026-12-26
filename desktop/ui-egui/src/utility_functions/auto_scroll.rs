use egui::{Pos2, Rect};

const EDGE_ZONE_PIXELS: f32 = 25.;
const MAX_OVEREXTENSION_PIXELS: f32 = 50.;
const SPEED_PER_PIXEL_OF_REACH: f32 = 10.;
const AIM_BOW_FRACTION: f32 = 0.1;
const AIM_SOFTNESS_PIXELS: f32 = 12.;

pub(crate) fn speed_while_aiming_at(start: Pos2, pointer: Pos2, target: Rect) -> f32 {
	let corners = [target.left_top(), target.right_top(), target.left_bottom(), target.right_bottom()];

	let toward_center = (target.center() - start).angle();
	let angle_from_start = |point: Pos2| {
		let angle = (point - start).angle() - toward_center;
		angle.sin().atan2(angle.cos())
	};
	let corner_angles = corners.map(angle_from_start);
	let pointer_angle = angle_from_start(pointer);

	let min_angle = corner_angles.into_iter().fold(f32::INFINITY, f32::min);
	let max_angle = corner_angles.into_iter().fold(f32::NEG_INFINITY, f32::max);
	let side_angle = if pointer_angle - max_angle > min_angle - pointer_angle { max_angle } else { min_angle };
	let side_corner = corners[corner_angles.iter().position(|angle| *angle == side_angle).unwrap_or(0)];
	let angle_outside = (min_angle - pointer_angle).max(pointer_angle - max_angle);

	let pointer_distance = (pointer - start).length();
	let side_length = (side_corner - start).length();
	let along_side = pointer_distance * angle_outside.cos() / side_length;
	let bow = if along_side > 0. && along_side < 1. {
		4. * AIM_BOW_FRACTION * side_length * along_side * (1. - along_side)
	} else {
		0.
	};
	let distance_outside = pointer_distance * angle_outside.min(std::f32::consts::FRAC_PI_2).sin() - bow;

	let beside_aim = smoothstep(0., AIM_SOFTNESS_PIXELS, distance_outside);
	let beyond_target = smoothstep(target.max.y, target.max.y + AIM_SOFTNESS_PIXELS, pointer.y);
	beside_aim.max(beyond_target)
}

fn smoothstep(from: f32, to: f32, value: f32) -> f32 {
	let t = ((value - from) / (to - from)).clamp(0., 1.);
	t * t * (3. - 2. * t)
}

#[derive(Clone, Default)]
pub(crate) struct AutoScroller {
	container: Option<Rect>,
	pointer: Pos2,
	speed: f32,
	previous_timestamp: Option<f64>,
	unscrolled: f32,
}

impl AutoScroller {
	pub(crate) fn update(&mut self, container: Rect, pointer: Pos2, speed: f32) {
		self.container = Some(container);
		self.pointer = pointer;
		self.speed = speed;
	}

	pub(crate) fn stop(&mut self) {
		*self = Self::default();
	}

	pub(crate) fn running(&self) -> bool {
		self.container.is_some()
	}

	pub(crate) fn frame(&mut self, timestamp: f64) -> f32 {
		let Some(container) = self.container else { return 0. };

		let reach_into_top = container.min.y + EDGE_ZONE_PIXELS - self.pointer.y;
		let reach_into_bottom = self.pointer.y - (container.max.y - EDGE_ZONE_PIXELS);
		let max_reach = EDGE_ZONE_PIXELS + MAX_OVEREXTENSION_PIXELS;
		let beside_container = self.pointer.x >= container.min.x && self.pointer.x <= container.max.x;
		let mut velocity = 0.;
		if beside_container && reach_into_top > 0. {
			velocity = -reach_into_top.min(max_reach) * self.speed;
		} else if beside_container && reach_into_bottom > 0. {
			velocity = reach_into_bottom.min(max_reach) * self.speed;
		}

		if velocity == 0. {
			self.stop();
			return 0.;
		}

		let seconds = self.previous_timestamp.map_or(0., |previous| (timestamp - previous) as f32);
		self.previous_timestamp = Some(timestamp);
		self.unscrolled += velocity * SPEED_PER_PIXEL_OF_REACH * seconds;

		let whole = self.unscrolled.trunc();
		self.unscrolled -= whole;
		whole
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::pos2;

	#[test]
	fn heading_for_the_target_holds_the_scroll_back() {
		let (start, target) = (pos2(0., 0.), Rect::from_min_max(pos2(100., -50.), pos2(200., 50.)));
		assert_eq!(speed_while_aiming_at(start, pos2(50., 0.), target), 0., "toward its center");
		assert_eq!(speed_while_aiming_at(start, pos2(50., 30.), target), 0., "past the straight side, within its bow");
		assert_eq!(speed_while_aiming_at(start, pos2(50., 100.), target), 1., "well beside it");
		assert_eq!(speed_while_aiming_at(start, pos2(-50., 0.), target), 1., "away from it");
	}

	#[test]
	fn the_scroll_carries_over_what_falls_short_of_a_whole_pixel() {
		let container = Rect::from_min_max(pos2(0., 0.), pos2(100., 200.));
		let mut scroller = AutoScroller::default();
		scroller.update(container, pos2(50., 190.), 1.);
		assert_eq!(scroller.frame(0.), 0., "the first frame starts the clock");
		assert_eq!(scroller.frame(0.1), 15.);
		assert_eq!(scroller.frame(0.105), 0.);
		assert_eq!(scroller.frame(0.11), 1.);
		scroller.update(container, pos2(150., 190.), 1.);
		assert_eq!(scroller.frame(0.2), 0., "off to its side");
		assert!(!scroller.running());
	}
}
