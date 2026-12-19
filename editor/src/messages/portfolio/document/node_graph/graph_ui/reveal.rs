use graph_ui::animation::{Animation, Curve, REVEAL_DURATION};

#[derive(Clone, Copy, Debug, Default)]
pub struct GraphReveal {
	open: bool,
	animation: Option<Animation<f64>>,
}

impl GraphReveal {
	pub fn update(&mut self, open: bool, time: f64) {
		if self.open != open {
			let to = if open { 1. } else { 0. };
			let from = self.animation.map_or(1. - to, |animation| animation.at(time, Curve::Ease));
			self.animation = (from != to).then_some(Animation {
				from,
				to,
				start: time,
				end: time + REVEAL_DURATION * (to - from).abs(),
			});
			self.open = open;
		} else if self.animation.is_some_and(|animation| time >= animation.end) {
			self.animation = None;
		}
	}

	pub fn animation(&self) -> Option<Animation<f64>> {
		self.animation
	}
}
