use graph_ui::animation::{Animation, Curve, REVEAL_DURATION};

/// The longest the fade waits for its first frame, in milliseconds, so that artwork which is slow to render can't hold back the graph.
const FIRST_FRAME_TIMEOUT: f64 = 250.;

#[derive(Clone, Copy, Debug, Default)]
pub struct GraphReveal {
	open: bool,
	animation: Option<Animation<f64>>,
	/// When the fade began to wait for its first frame, which takes longer to draw than the rest. The fade would otherwise be well underway once it shows.
	waiting_since: Option<f64>,
}

impl GraphReveal {
	pub fn update(&mut self, open: bool, time: f64) {
		if self.open != open {
			let to = if open { 1. } else { 0. };
			let underway = self.animation.filter(|_| self.waiting_since.is_none());
			let from = underway.map_or(1. - to, |animation| animation.at(time, Curve::Ease));
			let reversed_before_it_showed = self.waiting_since.is_some();

			self.open = open;
			self.waiting_since = None;
			self.animation = (from != to && !reversed_before_it_showed).then_some(Animation {
				from,
				to,
				start: f64::INFINITY,
				end: f64::INFINITY,
			});

			match underway {
				Some(_) => self.begin(time),
				None => self.waiting_since = self.animation.map(|_| time),
			}
		} else if self.waiting_since.is_some_and(|since| time - since >= FIRST_FRAME_TIMEOUT) {
			self.waiting_since = None;
			self.begin(time);
		} else if self.animation.is_some_and(|animation| time >= animation.end) {
			self.animation = None;
		}
	}

	/// When the fade began to wait for its first frame, if it's still waiting, to be handed to `start` once that's drawn.
	pub fn waiting_since(&self) -> Option<f64> {
		self.waiting_since
	}

	/// Waits anew, for a first frame that's now drawn of another document.
	pub fn restart_waiting(&mut self, time: f64) {
		self.waiting_since = self.waiting_since.map(|_| time);
	}

	/// Starts the fade now that its first frame has been drawn, unless that was the frame of an earlier one.
	pub fn start(&mut self, waiting_since: f64, time: f64) {
		if self.waiting_since == Some(waiting_since) {
			self.waiting_since = None;
			self.begin(time);
		}
	}

	fn begin(&mut self, time: f64) {
		if let Some(animation) = &mut self.animation {
			animation.start = time;
			animation.end = time + REVEAL_DURATION * (animation.to - animation.from).abs();
		}
	}

	pub fn animation(&self) -> Option<Animation<f64>> {
		self.animation
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn opacity(reveal: &GraphReveal, time: f64) -> Option<f64> {
		reveal.animation().map(|animation| animation.at(time, Curve::Ease))
	}

	#[test]
	fn the_fade_lasts_its_full_duration_from_its_first_frame() {
		let mut reveal = GraphReveal::default();
		reveal.update(true, 1000.);
		reveal.update(true, 1080.);
		assert_eq!(opacity(&reveal, 1080.), Some(0.));

		reveal.start(1000., 1100.);
		assert_eq!(opacity(&reveal, 1100.), Some(0.));
		assert!(opacity(&reveal, 1200.).is_some_and(|opacity| opacity > 0.5 && opacity < 1.));
		reveal.update(true, 1300.);
		assert!(reveal.animation().is_none());
	}

	#[test]
	fn a_first_frame_that_takes_too_long_is_not_waited_for() {
		let mut reveal = GraphReveal::default();
		reveal.update(true, 1000.);
		reveal.update(true, 1250.);
		assert!(opacity(&reveal, 1300.).is_some_and(|opacity| opacity > 0.));
	}

	#[test]
	fn a_fade_reversed_midway_turns_back_at_once() {
		let mut reveal = GraphReveal::default();
		reveal.update(true, 1000.);
		reveal.start(1000., 1000.);
		let halfway = opacity(&reveal, 1050.).unwrap();

		reveal.update(false, 1050.);
		assert!(reveal.waiting_since().is_none());
		assert_eq!(opacity(&reveal, 1050.), Some(halfway));
		assert!(opacity(&reveal, 1060.).unwrap() < halfway);
	}

	#[test]
	fn closing_before_anything_showed_leaves_nothing_to_fade() {
		let mut reveal = GraphReveal::default();
		reveal.update(true, 1000.);
		reveal.update(false, 1020.);
		assert!(reveal.animation().is_none());
	}

	#[test]
	fn the_first_frame_of_an_earlier_fade_does_not_start_this_one() {
		let mut reveal = GraphReveal::default();
		reveal.update(true, 1000.);
		reveal.update(false, 1020.);
		reveal.update(true, 1040.);

		reveal.start(1000., 1060.);
		assert_eq!(opacity(&reveal, 1100.), Some(0.));
		reveal.start(1040., 1100.);
		assert!(opacity(&reveal, 1150.).is_some_and(|opacity| opacity > 0.));
	}
}
