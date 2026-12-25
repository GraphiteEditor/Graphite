//! Keeps a touchpad scroll coasting after the fingers lift, on platforms that leave this to each app.

use glam::DVec2;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How quickly the speed of a coasting scroll decays, per second.
const FRICTION: f64 = 3.7;
/// The further speed it loses, in pixels per second, which brings it to a stop instead of an endless crawl.
const DRAG: f64 = 172.;
/// Faster scrolls slow down over the same time as one at this speed, in pixels per second.
const MAX_COASTING_SPEED: f64 = 20_946.;
/// How far back from the moment the fingers lift their speed is measured.
const MEASURED_TIME: Duration = Duration::from_millis(200);
/// The most positions their speed is measured from, so that it follows a sudden flick.
const MEASURED_POSITIONS: usize = 4;

#[derive(Default)]
pub(super) enum Momentum {
	#[default]
	Resting,
	/// Fingers are scrolling, passing through these positions.
	Following { positions: VecDeque<(Instant, DVec2)> },
	/// The fingers have lifted.
	Coasting { coast: Coast, updated: Instant },
}

impl Momentum {
	pub(super) fn fingers_moved(&mut self, distance: DVec2, now: Instant) {
		if !matches!(self, Self::Following { .. }) {
			*self = Self::Following { positions: VecDeque::new() };
		}
		let Self::Following { positions } = self else { return };

		let position = positions.back().map_or(DVec2::ZERO, |(_, position)| *position) + distance;
		positions.push_back((now, position));
		forget_old_positions(positions, now);
	}

	/// Starts coasting at the speed the fingers had. Each axis may report this separately, so only the first report counts.
	pub(super) fn fingers_lifted(&mut self, now: Instant) {
		let Self::Following { positions } = self else { return };
		forget_old_positions(positions, now);

		*self = match Coast::new(velocity(positions)) {
			Some(coast) => Self::Coasting { coast, updated: now },
			None => Self::Resting,
		};
	}

	pub(super) fn stop(&mut self) {
		*self = Self::Resting;
	}

	#[cfg(test)]
	fn is_coasting(&self) -> bool {
		matches!(self, Self::Coasting { .. })
	}

	/// The distance coasted since the last call, if it's still coasting.
	pub(super) fn advance(&mut self, now: Instant) -> Option<DVec2> {
		let Self::Coasting { coast, updated } = self else { return None };
		let distance = coast.advance(now.saturating_duration_since(*updated).as_secs_f64());
		*updated = now;

		if coast.speed <= 0. {
			self.stop();
		}
		Some(distance)
	}
}

fn forget_old_positions(positions: &mut VecDeque<(Instant, DVec2)>, now: Instant) {
	while positions.len() > MEASURED_POSITIONS || positions.front().is_some_and(|(at, _)| now.saturating_duration_since(*at) > MEASURED_TIME) {
		positions.pop_front();
	}
}

/// The slope of the line that best fits the positions over time, by least squares.
fn velocity(positions: &VecDeque<(Instant, DVec2)>) -> DVec2 {
	let Some(&(start, _)) = positions.front() else { return DVec2::ZERO };
	let samples = positions.iter().map(|(at, position)| (at.saturating_duration_since(start).as_secs_f64(), *position));

	let count = positions.len() as f64;
	let (time_sum, position_sum) = samples.clone().fold((0., DVec2::ZERO), |(times, sum), (time, position)| (times + time, sum + position));
	let (mean_time, mean_position) = (time_sum / count, position_sum / count);

	let (covariance, variance) = samples.fold((DVec2::ZERO, 0.), |(covariance, variance), (time, position)| {
		let from_mean = time - mean_time;
		(covariance + from_mean * (position - mean_position), variance + from_mean * from_mean)
	});
	if variance > 0. { covariance / variance } else { DVec2::ZERO }
}

/// A scroll slowing down so that `speed' = -FRICTION * (speed + DRAG)`.
pub(super) struct Coast {
	/// How far each axis moves relative to the faster one, which `speed` belongs to.
	direction: DVec2,
	speed: f64,
}

impl Coast {
	fn new(velocity: DVec2) -> Option<Self> {
		let speed = velocity.abs().max_element().min(MAX_COASTING_SPEED);
		(speed > 0.).then(|| Self { direction: velocity / speed, speed })
	}

	/// Solves for the motion exactly, so it doesn't depend on the frame rate.
	fn advance(&mut self, seconds: f64) -> DVec2 {
		let until_stopped = ((self.speed + DRAG) / DRAG).ln() / FRICTION;
		if seconds >= until_stopped {
			let distance = self.speed / FRICTION - DRAG * until_stopped;
			self.speed = 0.;
			return self.direction * distance;
		}

		let speed = (self.speed + DRAG) * (-FRICTION * seconds).exp() - DRAG;
		let distance = (self.speed - speed) / FRICTION - DRAG * seconds;
		self.speed = speed;
		self.direction * distance
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const FRAME: Duration = Duration::from_millis(10);

	fn flick(distance_per_frame: DVec2) -> (Momentum, Instant) {
		let mut momentum = Momentum::default();
		let mut now = Instant::now();
		for _ in 0..10 {
			now += FRAME;
			momentum.fingers_moved(distance_per_frame, now);
		}
		momentum.fingers_lifted(now);
		(momentum, now)
	}

	fn coast_to_rest(momentum: &mut Momentum, mut now: Instant, frame: Duration) -> (DVec2, Duration) {
		let start = now;
		let mut distance = DVec2::ZERO;
		while momentum.is_coasting() {
			now += frame;
			distance += momentum.advance(now).unwrap();
		}
		(distance, now - start)
	}

	#[test]
	fn a_scroll_carries_on_at_the_speed_of_the_fingers() {
		let (mut momentum, now) = flick(DVec2::new(0., 10.));
		let distance = momentum.advance(now + Duration::from_millis(1)).unwrap();
		assert!((distance - DVec2::new(0., 1.)).length() < 0.01, "about 1000 pixels per second: {distance}");
	}

	#[test]
	fn the_distance_is_the_same_at_any_frame_rate() {
		let (mut fast, now) = flick(DVec2::new(-5., 10.));
		let (mut slow, slow_now) = flick(DVec2::new(-5., 10.));
		let (smooth, _) = coast_to_rest(&mut fast, now, Duration::from_millis(4));
		let (coarse, _) = coast_to_rest(&mut slow, slow_now, Duration::from_millis(50));

		assert!((smooth - coarse).length() < 1e-6);
		assert!((smooth.x + smooth.y / 2.).abs() < 1e-6, "it keeps its direction");
	}

	#[test]
	fn even_the_fastest_scroll_stops_in_under_a_second_and_a_half() {
		let (mut momentum, now) = flick(DVec2::new(0., 1000.));
		let (_, duration) = coast_to_rest(&mut momentum, now, FRAME);
		assert!((1250..=1350).contains(&duration.as_millis()), "{duration:?}");
	}

	#[test]
	fn a_flick_at_the_end_of_a_slow_scroll_sets_the_speed() {
		let mut momentum = Momentum::default();
		let mut now = Instant::now();
		for distance in [1., 1., 1., 1., 1., 20., 20., 20.] {
			now += FRAME;
			momentum.fingers_moved(DVec2::new(0., distance), now);
		}
		momentum.fingers_lifted(now);

		let distance = momentum.advance(now + Duration::from_millis(1)).unwrap();
		assert!((distance.y - 2.).abs() < 0.02, "about 2000 pixels per second: {distance}");
	}

	#[test]
	fn fingers_that_rest_before_lifting_leave_no_momentum() {
		let mut momentum = Momentum::default();
		let now = Instant::now();
		momentum.fingers_moved(DVec2::new(0., 50.), now);
		momentum.fingers_moved(DVec2::new(0., 50.), now + FRAME);
		momentum.fingers_lifted(now + Duration::from_millis(300));
		assert!(!momentum.is_coasting());
	}

	#[test]
	fn lifting_reported_once_more_for_the_other_axis_changes_nothing() {
		let (mut momentum, now) = flick(DVec2::new(3., 10.));
		momentum.fingers_lifted(now + FRAME);
		assert!(momentum.is_coasting());
	}

	#[test]
	fn fingers_landing_again_take_over() {
		let (mut momentum, now) = flick(DVec2::new(0., 10.));
		momentum.fingers_moved(DVec2::new(0., -1.), now + FRAME);
		assert!(!momentum.is_coasting());
	}
}
