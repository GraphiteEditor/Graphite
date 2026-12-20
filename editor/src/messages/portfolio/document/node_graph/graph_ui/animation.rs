use super::*;
use crate::messages::prelude::{BroadcastMessage, EventMessage, NodeGraphMessage};
use graph_ui::animation::{Animation, GROW_DURATION, Glided};
use graph_ui::highlights::ConnectorKey;

impl GraphUiState {
	pub fn glide(&mut self, moves: impl IntoIterator<Item = (Glided, DVec2)>, responses: &mut VecDeque<Message>) {
		for (row, moved) in moves {
			let from = moved + self.glides.offset(row, self.time);
			match Animation::glide(from, self.time) {
				Some(glide) => self.glides.rows.insert(row, glide),
				None => self.glides.rows.remove(&row),
			};
		}
		self.follow_animations(responses);
	}

	pub fn reveal(&mut self, open: bool, time: f64, responses: &mut VecDeque<Message>) {
		self.reveal.update(open, time);
		self.follow_animations(responses);
	}

	pub fn take_reveal(&mut self, responses: &mut VecDeque<Message>) -> GraphReveal {
		let reveal = std::mem::take(&mut self.reveal);
		self.follow_animations(responses);
		reveal
	}

	pub fn continue_reveal(&mut self, reveal: GraphReveal, responses: &mut VecDeque<Message>) {
		self.reveal = reveal;
		self.follow_animations(responses);
	}

	pub fn stop_animations(&mut self, responses: &mut VecDeque<Message>) {
		if !self.glides.rows.is_empty() {
			self.glides.rows.clear();
			responses.add(PortfolioMessage::UpdateGraphUi { part: GraphUiPart::All });
		}
		if !self.highlights.grows.is_empty() {
			self.highlights.grows.clear();
			responses.add(PortfolioMessage::SubmitActiveGraphRender);
		}
		self.follow_animations(responses);
	}

	pub fn animation_tick(&mut self, graph_open: bool, responses: &mut VecDeque<Message>) {
		if !self.animating {
			responses.add(animation_frames(false));
			return;
		}
		if !graph_open && self.reveal.animation().is_none() {
			self.stop_animations(responses);
			return;
		}

		let time = self.time;
		self.reveal.update(graph_open, time);
		self.highlights.grows.retain(|_, grow| !ended(grow, time));
		if !self.glides.rows.is_empty() && self.glides.rows.values().all(|glide| ended(glide, time)) {
			self.glides.rows.clear();
			responses.add(PortfolioMessage::UpdateGraphUi { part: GraphUiPart::All });
		}
		self.follow_animations(responses);
		responses.add(PortfolioMessage::SubmitActiveGraphRender);
	}

	pub(super) fn start_grows(&self, highlights: &mut Highlights) {
		let keys: BTreeSet<ConnectorKey> = self.highlights.connectors().chain(highlights.connectors()).collect();
		for key in keys {
			let grows = highlights.connector(key).is_grown();
			if self.highlights.connector(key).is_grown() == grows {
				continue;
			}
			let (from, to) = (self.highlights.grown(key, self.time), if grows { 1. } else { 0. });
			let grow = Animation {
				from,
				to,
				start: self.time,
				end: self.time + GROW_DURATION * (to - from).abs(),
			};
			highlights.grows.insert(key, grow);
		}
	}

	pub(super) fn follow_animations(&mut self, responses: &mut VecDeque<Message>) {
		let animating = !self.glides.rows.is_empty() || !self.highlights.grows.is_empty() || self.reveal.animation().is_some();
		if self.animating == animating {
			return;
		}
		self.animating = animating;
		responses.add(animation_frames(animating));
	}
}

fn animation_frames(subscribed: bool) -> BroadcastMessage {
	let (on, send) = (EventMessage::AnimationFrame, Box::new(NodeGraphMessage::AnimationTick.into()));
	match subscribed {
		true => BroadcastMessage::SubscribeEvent { on, send },
		false => BroadcastMessage::UnsubscribeEvent { on, send },
	}
}

fn ended<T>(animation: &Animation<T>, time: f64) -> bool {
	time >= animation.end || time < animation.start
}
