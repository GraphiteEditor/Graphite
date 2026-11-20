use crate::messages::prelude::*;

use super::TimingInformation;

pub const DEFAULT_FRAME_RATE: f64 = 30.;
pub const DEFAULT_END_TIME: f64 = 3.;

#[derive(PartialEq, Clone, Copy, Default, Debug, serde::Serialize, serde::Deserialize)]
pub enum AnimationTimeMode {
	/// The playhead moves continuously, so playback renders a new moment of the animation on every display refresh.
	TimeBased,
	/// The playhead lands only on whole frames, so playback shows each frame of the animation's frame rate.
	#[default]
	FrameBased,
}

/// The animation's timing that each document keeps for itself: its frame rate, its range, and whether its time moves by whole frames.
#[derive(PartialEq, Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AnimationSettings {
	pub frame_rate: f64,
	/// The start of the animation's range, in seconds, where its first frame begins.
	pub start_time: f64,
	/// The end of the animation's range, in seconds, where its last frame ends.
	pub end_time: f64,
	pub time_mode: AnimationTimeMode,
}

impl Default for AnimationSettings {
	fn default() -> Self {
		Self {
			frame_rate: DEFAULT_FRAME_RATE,
			start_time: 0.,
			end_time: DEFAULT_END_TIME,
			time_mode: AnimationTimeMode::default(),
		}
	}
}

/// What playback does upon reaching the end of the animation's range.
#[derive(PartialEq, Eq, Clone, Copy, Default, Debug, serde::Serialize, serde::Deserialize)]
pub enum PlaybackEnd {
	/// Pause on the frame that ends the range.
	#[default]
	Stop,
	/// Play from the start of the range again.
	Loop,
	/// Keep playing past the end of the range.
	Continue,
}

/// The playhead and playback options that each document keeps for itself, like its view, so changing them doesn't call for saving it.
#[derive(PartialEq, Clone, Copy, Default, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PlaybackState {
	/// The playhead's time, in seconds.
	pub playhead: f64,
	pub playback_end: PlaybackEnd,
	pub autokey: bool,
}

#[derive(Default, Debug, Clone, PartialEq)]
enum AnimationState {
	#[default]
	Stopped,
	/// Playing since the real time `start_timestamp` (in milliseconds), when the playhead was at `start_time` (in seconds).
	Playing {
		start_timestamp: f64,
		start_time: f64,
	},
	/// Playing, but held still at the playhead until released.
	Held,
	Paused,
}

#[derive(Debug, Clone, PartialEq, ExtractField)]
pub struct AnimationMessageHandler {
	/// Used to re-send the UI on the next frame after playback starts
	live_preview_recently_zero: bool,
	/// The real time of the latest animation frame, in milliseconds.
	timestamp: f64,
	/// Where the playhead rests while not playing, in seconds.
	playhead: f64,
	/// Whether the playhead is held, as while it's dragged, which keeps playback still (even if started meanwhile) until released.
	playhead_held: bool,
	animation_state: AnimationState,
	frame_rate: f64,
	/// The start of the animation's range, in seconds, where playback begins again while looping.
	start_time: f64,
	/// The end of the animation's range, in seconds, where its last frame ends, after which playback does as `playback_end` says.
	end_time: f64,
	playback_end: PlaybackEnd,
	autokey: bool,
	animation_time_mode: AnimationTimeMode,
}

impl Default for AnimationMessageHandler {
	fn default() -> Self {
		Self {
			live_preview_recently_zero: false,
			timestamp: 0.,
			playhead: 0.,
			playhead_held: false,
			animation_state: AnimationState::Stopped,
			frame_rate: DEFAULT_FRAME_RATE,
			start_time: 0.,
			end_time: DEFAULT_END_TIME,
			playback_end: PlaybackEnd::default(),
			autokey: false,
			animation_time_mode: AnimationTimeMode::default(),
		}
	}
}

impl AnimationMessageHandler {
	pub(crate) fn timing_information(&self) -> TimingInformation {
		TimingInformation {
			time: self.timestamp,
			animation_time: self.animation_time(),
		}
	}

	/// The time in seconds at which the animation is currently evaluated, landing on whole frames if timing by frames.
	pub fn animation_time(&self) -> f64 {
		let time = self.continuous_time();

		match self.animation_time_mode {
			AnimationTimeMode::TimeBased => time,
			AnimationTimeMode::FrameBased => {
				// A time so far along that its frame number overflows is used as it is
				let frame_time = (time * self.frame_rate + 1e-6).floor() / self.frame_rate;
				if frame_time.is_finite() { frame_time } else { time }
			}
		}
	}

	/// The playhead's time in seconds, between whole frames if it's partway through one.
	fn continuous_time(&self) -> f64 {
		let Some((start_time, time)) = self.playing_time() else { return self.playhead };

		// Playback that stops at the end of the range never shows a moment past where it pauses, even in the time before it pauses there
		if self.stops_at_end(start_time) { time.min(self.final_time()) } else { time }
	}

	/// While playing, where playback began and where it has since reached, both in seconds.
	fn playing_time(&self) -> Option<(f64, f64)> {
		match self.animation_state {
			AnimationState::Playing { start_timestamp, start_time } => Some((start_time, start_time + (self.timestamp - start_timestamp) / 1000.)),
			AnimationState::Stopped | AnimationState::Held | AnimationState::Paused => None,
		}
	}

	/// Whether playback begun at the given time pauses upon reaching the end of the range.
	fn stops_at_end(&self, start_time: f64) -> bool {
		self.playback_end == PlaybackEnd::Stop && start_time <= self.final_time() + 1e-9
	}

	/// Whether playback is running, or only held still until it carries on.
	pub fn is_playing(&self) -> bool {
		matches!(self.animation_state, AnimationState::Playing { .. } | AnimationState::Held)
	}

	pub fn frame_rate(&self) -> f64 {
		self.frame_rate
	}

	pub fn start_time(&self) -> f64 {
		self.start_time
	}

	pub fn end_time(&self) -> f64 {
		self.end_time
	}

	/// When the last frame of the animation's range begins, in seconds.
	fn last_frame_time(&self) -> f64 {
		self.end_time - 1. / self.frame_rate
	}

	/// The latest time in the range the playhead can rest at, in seconds: where its last frame begins when timing by frames, or the moment the range ends when time moves continuously.
	pub fn final_time(&self) -> f64 {
		match self.animation_time_mode {
			AnimationTimeMode::FrameBased => self.last_frame_time(),
			AnimationTimeMode::TimeBased => self.end_time,
		}
	}

	/// Whether the time lies outside the animation's range, which lasts until the end of its last frame.
	fn outside_range(&self, time: f64) -> bool {
		time < self.start_time - 1e-9 || time >= self.end_time
	}

	/// How long playback takes to play through the range once.
	fn loop_duration(&self) -> f64 {
		self.end_time - self.start_time
	}

	pub fn playback_end(&self) -> PlaybackEnd {
		self.playback_end
	}

	pub fn autokey(&self) -> bool {
		self.autokey
	}

	pub fn animation_time_mode(&self) -> AnimationTimeMode {
		self.animation_time_mode
	}

	pub fn settings(&self) -> AnimationSettings {
		AnimationSettings {
			frame_rate: self.frame_rate,
			start_time: self.start_time,
			end_time: self.end_time,
			time_mode: self.animation_time_mode,
		}
	}

	pub fn playback_state(&self) -> PlaybackState {
		PlaybackState {
			playhead: self.continuous_time(),
			playback_end: self.playback_end,
			autokey: self.autokey,
		}
	}

	/// Puts the playhead at the given time, carrying on from there if playing.
	/// It's kept within the range unless playback continues past the range's end, when it's free to go anywhere (even before 0).
	fn move_playhead(&mut self, time: f64) {
		let time = match self.playback_end {
			PlaybackEnd::Continue => time,
			PlaybackEnd::Stop | PlaybackEnd::Loop => time.max(self.start_time).min(self.final_time()),
		};

		self.place_playhead(time);
	}

	/// Puts the playhead at the given time, even outside the range, carrying on from there if playing.
	/// It stays where it is if the time isn't finite.
	fn place_playhead(&mut self, time: f64) {
		if !time.is_finite() {
			return;
		}

		match self.animation_state {
			// Playback that stops at the end of the range pauses if put past it
			AnimationState::Playing { .. } if self.playback_end == PlaybackEnd::Stop && !self.stops_at_end(time) => {
				self.playhead = time;
				self.animation_state = AnimationState::Paused;
			}
			AnimationState::Playing { .. } => {
				self.animation_state = AnimationState::Playing {
					start_timestamp: self.timestamp,
					start_time: time,
				}
			}
			AnimationState::Held => self.playhead = time,
			AnimationState::Stopped | AnimationState::Paused => {
				self.playhead = time;
				self.animation_state = AnimationState::Paused;
			}
		}
	}

	/// Where playback from the given time begins: the start of the range if playing from outside a looping range, or from the end of one that stops there.
	fn playback_start_time(&self, time: f64) -> f64 {
		let restart = match self.playback_end {
			PlaybackEnd::Stop => time >= self.final_time() - 1e-9,
			PlaybackEnd::Loop => self.outside_range(time),
			PlaybackEnd::Continue => false,
		};
		if restart { self.start_time } else { time }
	}

	fn pause(&mut self) {
		if self.is_playing() {
			self.playhead = self.continuous_time();
			self.animation_state = AnimationState::Paused;
		}
	}

	/// Re-render the document and update every display of the playhead and playback controls.
	fn playhead_changed(responses: &mut VecDeque<Message>) {
		responses.add(PortfolioMessage::SubmitActiveGraphRender);
		responses.add(PortfolioMessage::UpdateDocumentWidgets);
		responses.add(TimelineMessage::PlaybackChanged);
	}
}

#[message_handler_data]
impl MessageHandler<AnimationMessage, ()> for AnimationMessageHandler {
	fn process_message(&mut self, message: AnimationMessage, responses: &mut VecDeque<Message>, _: ()) {
		// The active document keeps what changes here, except what it gave on becoming active and the moments of ongoing playback
		let settings_before = self.settings();
		let playback_state_before = self.playback_state();
		let playing_before = self.is_playing();
		let loading_settings = matches!(message, AnimationMessage::LoadSettings { .. });
		let passing_time = matches!(message, AnimationMessage::SetTime { .. } | AnimationMessage::UpdateTime);

		match message {
			AnimationMessage::LoadSettings { settings, playback_state } => {
				let valid_frame_rate = settings.frame_rate.is_finite() && settings.frame_rate > 0.;
				self.frame_rate = if valid_frame_rate { settings.frame_rate } else { DEFAULT_FRAME_RATE };
				self.start_time = settings.start_time.max(0.);
				self.end_time = settings.end_time.max(self.start_time + 1. / self.frame_rate);
				self.animation_time_mode = settings.time_mode;

				// Playback carries on from the document's own playhead, or starts over from where pressing Play would
				self.playback_end = playback_state.playback_end;
				self.autokey = playback_state.autokey;
				let playhead = if playback_state.playhead.is_finite() { playback_state.playhead } else { self.start_time };
				self.place_playhead(if self.is_playing() { self.playback_start_time(playhead) } else { playhead });

				Self::playhead_changed(responses);
			}
			AnimationMessage::ToggleLivePreview => match self.animation_state {
				AnimationState::Stopped | AnimationState::Paused => responses.add(AnimationMessage::EnableLivePreview),
				AnimationState::Playing { .. } | AnimationState::Held => responses.add(AnimationMessage::DisableLivePreview),
			},
			AnimationMessage::EnableLivePreview => {
				// Playback started while the playhead is held waits there until it's released
				if self.playhead_held {
					self.animation_state = AnimationState::Held;

					Self::playhead_changed(responses);
					return;
				}

				self.animation_state = AnimationState::Playing {
					start_timestamp: self.timestamp,
					start_time: self.playback_start_time(self.playhead),
				};

				Self::playhead_changed(responses);
			}
			AnimationMessage::DisableLivePreview => {
				if !self.is_playing() {
					return;
				}

				self.pause();

				Self::playhead_changed(responses);
			}
			AnimationMessage::SetFrameIndex { frame } => {
				if !frame.is_finite() {
					return;
				}
				self.move_playhead(frame / self.frame_rate);

				Self::playhead_changed(responses);
			}
			AnimationMessage::SetTime { time } => {
				self.timestamp = time;
				responses.add(AnimationMessage::UpdateTime);
			}
			AnimationMessage::IncrementFrameCounter => {}
			AnimationMessage::UpdateTime => {
				let Some((start_time, time)) = self.playing_time() else { return };

				// Wrap back to the start once the range's last frame has played, or pause upon reaching the end of the range
				let duration = self.loop_duration();
				match self.playback_end {
					PlaybackEnd::Loop if time >= self.start_time + duration => {
						self.animation_state = AnimationState::Playing {
							start_timestamp: self.timestamp,
							start_time: self.start_time + (time - self.start_time).rem_euclid(duration),
						};
					}
					PlaybackEnd::Stop if self.stops_at_end(start_time) && time >= self.final_time() => {
						self.playhead = self.final_time();
						self.animation_state = AnimationState::Paused;
					}
					_ => {}
				}

				responses.add(PortfolioMessage::SubmitActiveGraphRender);
				responses.add(TimelineMessage::PlaybackChanged);
				if self.live_preview_recently_zero || !self.is_playing() {
					// Update the restart and pause/play buttons
					responses.add(PortfolioMessage::UpdateDocumentWidgets);
					self.live_preview_recently_zero = false;
				}
			}
			AnimationMessage::RestartAnimation => {
				self.move_playhead(self.start_time);
				if !self.is_playing() {
					self.animation_state = AnimationState::Stopped;
				}
				self.live_preview_recently_zero = true;

				Self::playhead_changed(responses);
			}
			AnimationMessage::SetAnimationTimeMode { animation_time_mode } => {
				self.animation_time_mode = animation_time_mode;

				Self::playhead_changed(responses);
			}
			AnimationMessage::SetPlayheadTime { time, allow_outside_range } => {
				if !time.is_finite() {
					return;
				}
				if allow_outside_range {
					self.place_playhead(time);
				} else {
					self.move_playhead(time);
				}

				Self::playhead_changed(responses);
			}
			AnimationMessage::HoldPlayback => {
				self.playhead_held = true;
				if let AnimationState::Playing { .. } = self.animation_state {
					self.playhead = self.continuous_time();
					self.animation_state = AnimationState::Held;
				}
			}
			AnimationMessage::ReleasePlayback => {
				self.playhead_held = false;
				if self.animation_state != AnimationState::Held {
					return;
				}

				// Playback carries on from the playhead, unless it was left at the end of a range that playback stops at
				self.animation_state = if self.playback_end == PlaybackEnd::Stop && self.playhead >= self.final_time() - 1e-9 {
					AnimationState::Paused
				} else {
					// As when playback begins, a looping range starts over when playing from outside it
					let start_time = if self.playback_end == PlaybackEnd::Loop && self.outside_range(self.playhead) {
						self.start_time
					} else {
						self.playhead
					};
					AnimationState::Playing {
						start_timestamp: self.timestamp,
						start_time,
					}
				};

				Self::playhead_changed(responses);
			}
			AnimationMessage::StepFrames { frames } => {
				self.pause();

				let frame = (self.playhead * self.frame_rate + 1e-6).floor() + frames as f64;
				self.move_playhead(frame / self.frame_rate);

				Self::playhead_changed(responses);
			}
			AnimationMessage::JumpToEnd => {
				self.pause();

				self.move_playhead(self.final_time());

				Self::playhead_changed(responses);
			}
			AnimationMessage::SetFrameRate { frame_rate } => {
				if !frame_rate.is_finite() || frame_rate <= 0. {
					return;
				}
				self.frame_rate = frame_rate;

				// The range's ends stay on frame edges at the new rate
				let nearest_frame_edge = |time: f64| (time * frame_rate).round() / frame_rate;
				self.start_time = nearest_frame_edge(self.start_time);
				self.end_time = nearest_frame_edge(self.end_time).max(self.start_time + 1. / self.frame_rate);

				Self::playhead_changed(responses);
			}
			// The range keeps at least one frame
			AnimationMessage::SetStartTime { start_time } => {
				if !start_time.is_finite() {
					return;
				}
				self.start_time = start_time.clamp(0., self.last_frame_time().max(0.));

				responses.add(TimelineMessage::PlaybackChanged);
			}
			AnimationMessage::SetEndTime { end_time } => {
				if !end_time.is_finite() {
					return;
				}
				self.end_time = end_time.max(self.start_time + 1. / self.frame_rate);

				responses.add(TimelineMessage::PlaybackChanged);
			}
			AnimationMessage::SetPlaybackEnd { playback_end } => {
				self.playback_end = playback_end;

				responses.add(TimelineMessage::PlaybackChanged);
			}
			AnimationMessage::SetAutokey { autokey } => {
				self.autokey = autokey;

				responses.add(TimelineMessage::PlaybackChanged);
			}
		}

		let settings = self.settings();
		if !loading_settings && settings != settings_before {
			responses.add(DocumentMessage::SetAnimationSettings { settings });
		}

		let playback_state = self.playback_state();
		let stopped_playing = playing_before && !self.is_playing();
		if !loading_settings && !(passing_time && self.is_playing()) && (playback_state != playback_state_before || stopped_playing) {
			responses.add(DocumentMessage::SetPlaybackState { playback_state });
		}
	}

	advertise_actions!(AnimationMessageDiscriminant;
		ToggleLivePreview,
		SetFrameIndex,
		RestartAnimation,
		StepFrames,
		JumpToEnd,
	);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::test_utils::test_prelude::EditorTestUtils;

	/// The handler playing from the start of the default range, of frames 0 through 89 at 30 frames per second, which ends as given.
	fn playing(playback_end: PlaybackEnd) -> AnimationMessageHandler {
		let mut handler = AnimationMessageHandler::default();
		handler.process_message(AnimationMessage::SetPlaybackEnd { playback_end }, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::EnableLivePreview, &mut VecDeque::new(), ());
		handler
	}

	/// Advances playback to the given number of milliseconds since it began, returning the frame then shown.
	fn frame_at(handler: &mut AnimationMessageHandler, milliseconds: f64) -> f64 {
		handler.process_message(AnimationMessage::SetTime { time: milliseconds }, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::UpdateTime, &mut VecDeque::new(), ());
		(handler.animation_time() * handler.frame_rate()).round()
	}

	#[test]
	fn loop_plays_the_last_frame_before_wrapping() {
		let mut handler = playing(PlaybackEnd::Loop);
		assert_eq!(frame_at(&mut handler, 2990.), 89.);
		assert_eq!(frame_at(&mut handler, 3010.), 0.);
	}

	#[test]
	fn stop_pauses_on_the_last_frame() {
		let mut handler = playing(PlaybackEnd::Stop);
		assert_eq!(frame_at(&mut handler, 3050.), 89.);
		assert!(!handler.is_playing());
	}

	#[test]
	fn held_playback_waits_at_the_playhead_then_carries_on_from_there() {
		let mut handler = playing(PlaybackEnd::Loop);
		frame_at(&mut handler, 500.);

		handler.process_message(AnimationMessage::HoldPlayback, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::SetPlayheadTime { time: 1., allow_outside_range: false }, &mut VecDeque::new(), ());
		assert_eq!(frame_at(&mut handler, 1500.), 30.);
		assert!(handler.is_playing());

		handler.process_message(AnimationMessage::ReleasePlayback, &mut VecDeque::new(), ());
		assert_eq!(frame_at(&mut handler, 2000.), 45.);
	}

	#[test]
	fn playback_started_while_the_playhead_is_held_waits_for_its_release() {
		let mut handler = AnimationMessageHandler::default();
		handler.process_message(AnimationMessage::HoldPlayback, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::SetPlayheadTime { time: 1., allow_outside_range: false }, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::EnableLivePreview, &mut VecDeque::new(), ());
		assert_eq!(frame_at(&mut handler, 500.), 30.);
		assert!(handler.is_playing());

		handler.process_message(AnimationMessage::ReleasePlayback, &mut VecDeque::new(), ());
		assert_eq!(frame_at(&mut handler, 1000.), 45.);
	}

	#[test]
	fn jump_to_end_lands_on_the_last_frame() {
		let mut handler = AnimationMessageHandler::default();
		handler.process_message(AnimationMessage::JumpToEnd, &mut VecDeque::new(), ());
		assert_eq!((handler.animation_time() * handler.frame_rate()).round(), 89.);
	}

	#[test]
	fn jump_to_end_lands_on_the_end_of_the_range_when_timing_in_seconds() {
		let mut handler = AnimationMessageHandler::default();
		let animation_time_mode = AnimationTimeMode::TimeBased;
		handler.process_message(AnimationMessage::SetAnimationTimeMode { animation_time_mode }, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::JumpToEnd, &mut VecDeque::new(), ());
		assert_eq!(handler.animation_time(), DEFAULT_END_TIME);
	}

	#[test]
	fn the_playhead_stays_in_the_range_unless_playback_continues_past_it() {
		let step_back = |playback_end: PlaybackEnd| {
			let mut handler = AnimationMessageHandler::default();
			handler.process_message(AnimationMessage::SetPlaybackEnd { playback_end }, &mut VecDeque::new(), ());
			handler.process_message(AnimationMessage::StepFrames { frames: -2 }, &mut VecDeque::new(), ());
			(handler.animation_time() * handler.frame_rate()).round()
		};
		assert_eq!(step_back(PlaybackEnd::Stop), 0.);
		assert_eq!(step_back(PlaybackEnd::Loop), 0.);
		assert_eq!(step_back(PlaybackEnd::Continue), -2.);
	}

	#[test]
	fn the_playhead_goes_outside_the_range_only_where_allowed() {
		let move_past_end = |allow_outside_range: bool| {
			let mut handler = AnimationMessageHandler::default();
			handler.process_message(AnimationMessage::SetPlayheadTime { time: 4., allow_outside_range }, &mut VecDeque::new(), ());
			(handler.animation_time() * handler.frame_rate()).round()
		};
		assert_eq!(move_past_end(false), 89.);
		assert_eq!(move_past_end(true), 120.);
	}

	#[test]
	fn held_playback_released_outside_a_looping_range_starts_it_over() {
		let mut handler = playing(PlaybackEnd::Loop);
		handler.process_message(AnimationMessage::HoldPlayback, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::SetPlayheadTime { time: 4., allow_outside_range: true }, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::ReleasePlayback, &mut VecDeque::new(), ());
		assert_eq!(frame_at(&mut handler, 500.), 15.);
	}

	#[test]
	fn range_keeps_at_least_one_frame() {
		let mut handler = AnimationMessageHandler::default();
		handler.process_message(AnimationMessage::SetEndTime { end_time: 0. }, &mut VecDeque::new(), ());
		assert_eq!(((handler.end_time() - handler.start_time()) * handler.frame_rate()).round(), 1.);
	}

	#[test]
	fn stop_pauses_on_the_only_frame_of_a_one_frame_range() {
		let mut handler = AnimationMessageHandler::default();
		handler.process_message(AnimationMessage::SetEndTime { end_time: 0. }, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::EnableLivePreview, &mut VecDeque::new(), ());
		assert_eq!(frame_at(&mut handler, 1000.), 0.);
		assert!(!handler.is_playing());
	}

	#[test]
	fn jump_to_end_lands_on_the_last_frame_after_the_frame_rate_changes() {
		// The range of frames 0 and 1 at 30 frames per second becomes the same frames at 24
		let mut handler = AnimationMessageHandler::default();
		handler.process_message(AnimationMessage::SetEndTime { end_time: 2. / 30. }, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::SetFrameRate { frame_rate: 24. }, &mut VecDeque::new(), ());
		assert_eq!((handler.end_time() * handler.frame_rate()).round(), 2.);

		handler.process_message(AnimationMessage::JumpToEnd, &mut VecDeque::new(), ());
		assert_eq!((handler.animation_time() * handler.frame_rate()).round(), 1.);
	}

	#[test]
	fn the_render_takes_the_time_the_editor_evaluates_at() {
		let mut handler = AnimationMessageHandler::default();
		handler.process_message(AnimationMessage::SetPlaybackEnd { playback_end: PlaybackEnd::Continue }, &mut VecDeque::new(), ());
		for time in [1. / 30., -1., 1e20] {
			handler.process_message(AnimationMessage::SetPlayheadTime { time, allow_outside_range: true }, &mut VecDeque::new(), ());
			assert_eq!(handler.timing_information().animation_time, handler.animation_time());
		}
	}

	#[test]
	fn switching_back_to_a_document_puts_the_playhead_where_it_was_outside_the_range() {
		let mut handler = AnimationMessageHandler::default();
		let playback_state = PlaybackState { playhead: 4., ..Default::default() };
		handler.process_message(
			AnimationMessage::LoadSettings {
				settings: AnimationSettings::default(),
				playback_state,
			},
			&mut VecDeque::new(),
			(),
		);
		assert_eq!((handler.animation_time() * handler.frame_rate()).round(), 120.);
	}

	#[test]
	fn switching_to_a_document_past_the_end_of_a_range_that_stops_plays_it_from_the_start() {
		let mut handler = playing(PlaybackEnd::Stop);
		frame_at(&mut handler, 500.);

		let playback_state = PlaybackState { playhead: 4., ..Default::default() };
		let settings = AnimationSettings::default();
		handler.process_message(AnimationMessage::LoadSettings { settings, playback_state }, &mut VecDeque::new(), ());
		assert_eq!(frame_at(&mut handler, 1000.), 15.);

		assert_eq!(frame_at(&mut handler, 5000.), 89.);
		assert!(!handler.is_playing());
	}

	#[test]
	fn switching_to_a_document_past_the_end_of_a_range_that_stops_while_held_plays_it_from_the_start_once_released() {
		let mut handler = playing(PlaybackEnd::Stop);
		frame_at(&mut handler, 500.);
		handler.process_message(AnimationMessage::HoldPlayback, &mut VecDeque::new(), ());

		let playback_state = PlaybackState { playhead: 4., ..Default::default() };
		let settings = AnimationSettings::default();
		handler.process_message(AnimationMessage::LoadSettings { settings, playback_state }, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::ReleasePlayback, &mut VecDeque::new(), ());
		assert!(handler.is_playing());
		assert_eq!(frame_at(&mut handler, 1000.), 15.);
	}

	#[test]
	fn putting_the_playhead_past_the_end_of_a_range_that_stops_pauses_playback_there() {
		let mut handler = playing(PlaybackEnd::Stop);
		frame_at(&mut handler, 500.);

		handler.process_message(AnimationMessage::SetPlayheadTime { time: 4., allow_outside_range: true }, &mut VecDeque::new(), ());
		assert!(!handler.is_playing());
		assert_eq!(frame_at(&mut handler, 1000.), 120.);
	}

	#[test]
	fn resuming_a_loop_partway_through_its_last_frame_plays_the_rest_of_it() {
		let mut handler = playing(PlaybackEnd::Loop);
		frame_at(&mut handler, 2980.);
		handler.process_message(AnimationMessage::DisableLivePreview, &mut VecDeque::new(), ());

		handler.process_message(AnimationMessage::EnableLivePreview, &mut VecDeque::new(), ());
		assert_eq!(frame_at(&mut handler, 2990.), 89.);
		assert_eq!(frame_at(&mut handler, 3010.), 0.);
	}

	#[test]
	fn the_playhead_stays_finite() {
		let mut handler = AnimationMessageHandler::default();
		handler.process_message(AnimationMessage::SetPlaybackEnd { playback_end: PlaybackEnd::Continue }, &mut VecDeque::new(), ());
		handler.process_message(AnimationMessage::SetFrameIndex { frame: f64::INFINITY }, &mut VecDeque::new(), ());
		assert_eq!(handler.animation_time(), 0.);

		// A playhead so far along that its frame number overflows is evaluated where it is
		let playback_state = PlaybackState {
			playhead: 1e307,
			..Default::default()
		};
		let settings = AnimationSettings::default();
		handler.process_message(AnimationMessage::LoadSettings { settings, playback_state }, &mut VecDeque::new(), ());
		assert_eq!(handler.animation_time(), 1e307);
	}

	/// The timing that `choose_settings` chooses: 24 frames per second, a range of frames 12 through 47, and time that moves continuously.
	const CHOSEN_SETTINGS: AnimationSettings = AnimationSettings {
		frame_rate: 24.,
		start_time: 0.5,
		end_time: 2.,
		time_mode: AnimationTimeMode::TimeBased,
	};

	async fn choose_settings(editor: &mut EditorTestUtils) {
		editor.handle_message(AnimationMessage::SetFrameRate { frame_rate: 24. }).await;
		editor.handle_message(AnimationMessage::SetEndTime { end_time: 2. }).await;
		editor.handle_message(AnimationMessage::SetStartTime { start_time: 0.5 }).await;
		editor
			.handle_message(AnimationMessage::SetAnimationTimeMode {
				animation_time_mode: AnimationTimeMode::TimeBased,
			})
			.await;
	}

	#[tokio::test]
	async fn a_document_saves_the_timing_chosen_while_it_is_active() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		choose_settings(&mut editor).await;
		assert_eq!(editor.active_document().animation_settings, CHOSEN_SETTINGS);
		assert!(!editor.active_document().is_auto_saved());

		let reopened = DocumentMessageHandler::deserialize_document(&editor.active_document().serialize_document()).unwrap();
		assert_eq!(reopened.animation_settings, CHOSEN_SETTINGS);
	}

	#[tokio::test]
	async fn each_document_takes_on_its_own_timing_when_it_becomes_active() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let first = editor.portfolio_message_handler().active_document_id().unwrap();
		choose_settings(&mut editor).await;

		// A new document starts from the default timing, rather than that of the document active before it
		editor.new_document().await;
		editor.handle_message(AnimationMessage::SetEndTime { end_time: 1. }).await;
		assert_eq!(editor.active_document().animation_settings, AnimationSettings { end_time: 1., ..Default::default() });

		// Returning to the first document brings back its timing, which a further change carries on from
		editor.handle_message(PortfolioMessage::SelectDocument { document_id: first }).await;
		editor.handle_message(AnimationMessage::SetEndTime { end_time: 1.5 }).await;
		assert_eq!(editor.active_document().animation_settings, AnimationSettings { end_time: 1.5, ..CHOSEN_SETTINGS });
	}

	#[tokio::test]
	async fn each_document_keeps_its_own_playhead_and_playback_options() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let first = editor.portfolio_message_handler().active_document_id().unwrap();
		editor.handle_message(AnimationMessage::SetPlaybackEnd { playback_end: PlaybackEnd::Loop }).await;
		editor.handle_message(AnimationMessage::SetAutokey { autokey: true }).await;
		editor.handle_message(AnimationMessage::SetPlayheadTime { time: 1., allow_outside_range: false }).await;

		let chosen = PlaybackState {
			playhead: 1.,
			playback_end: PlaybackEnd::Loop,
			autokey: true,
		};
		assert_eq!(editor.active_document().playback_state, chosen);
		let reopened = DocumentMessageHandler::deserialize_document(&editor.active_document().serialize_document()).unwrap();
		assert_eq!(reopened.playback_state, chosen);

		// A new document starts from the playhead at 0, stepping forward from there
		editor.new_document().await;
		editor.handle_message(AnimationMessage::StepFrames { frames: 1 }).await;
		assert_eq!(
			editor.active_document().playback_state,
			PlaybackState {
				playhead: 1. / 30.,
				..Default::default()
			}
		);

		// Returning to the first document brings back its playhead and options, which a further step carries on from
		editor.handle_message(PortfolioMessage::SelectDocument { document_id: first }).await;
		editor.handle_message(AnimationMessage::StepFrames { frames: 1 }).await;
		assert_eq!(editor.active_document().playback_state, PlaybackState { playhead: 31. / 30., ..chosen });
	}

	#[tokio::test]
	async fn a_document_keeps_where_playback_reached_through_reselecting_and_pausing_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let document_id = editor.portfolio_message_handler().active_document_id().unwrap();

		// Play for one second, then select the document again while it's already active
		editor.handle_message(AnimationMessage::SetTime { time: 0. }).await;
		editor.handle_message(AnimationMessage::EnableLivePreview).await;
		editor.handle_message(AnimationMessage::SetTime { time: 1000. }).await;
		editor.handle_message(PortfolioMessage::SelectDocument { document_id }).await;

		editor.handle_message(AnimationMessage::DisableLivePreview).await;
		assert_eq!(editor.active_document().playback_state.playhead, 1.);
	}
}
