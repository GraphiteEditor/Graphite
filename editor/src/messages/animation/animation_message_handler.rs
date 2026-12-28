use std::time::Duration;

use crate::messages::prelude::*;

use super::TimingInformation;

#[derive(PartialEq, Clone, Default, Debug, serde::Serialize, serde::Deserialize)]
pub enum AnimationTimeMode {
	#[default]
	TimeBased,
	FrameBased,
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
enum AnimationState {
	#[default]
	Stopped,
	Playing {
		start: f64,
	},
	Paused {
		start: f64,
		pause_time: f64,
	},
}

/// The animation playback of one document, so playing one document leaves the others as they were.
#[derive(Default, Debug, Clone, Copy, PartialEq)]
struct Playback {
	/// Used to re-send the UI on the next frame after playback starts
	live_preview_recently_zero: bool,
	frame_index: f64,
	animation_state: AnimationState,
}

impl Playback {
	fn animation_start(&self, timestamp: f64) -> f64 {
		match self.animation_state {
			AnimationState::Stopped => timestamp,
			AnimationState::Playing { start } => start,
			AnimationState::Paused { start, pause_time } => start + timestamp - pause_time,
		}
	}

	fn is_playing(&self) -> bool {
		matches!(self.animation_state, AnimationState::Playing { .. })
	}
}

#[derive(ExtractField)]
pub struct AnimationMessageContext<'a> {
	pub portfolio: &'a PortfolioMessageHandler,
}

#[derive(Default, Debug, Clone, PartialEq, ExtractField)]
pub struct AnimationMessageHandler {
	timestamp: f64,
	fps: f64,
	animation_time_mode: AnimationTimeMode,
	/// The playback of each document that has been played or restarted, while every other document is stopped at its start.
	playbacks: HashMap<DocumentId, Playback>,
}
impl AnimationMessageHandler {
	pub(crate) fn timing_information(&self, document_id: Option<DocumentId>) -> TimingInformation {
		let playback = self.playback(document_id);

		let animation_time = self.timestamp - playback.animation_start(self.timestamp);
		let animation_time = match self.animation_time_mode {
			AnimationTimeMode::TimeBased => Duration::from_millis(animation_time as u64),
			AnimationTimeMode::FrameBased => Duration::from_secs((playback.frame_index / self.fps) as u64),
		};
		TimingInformation { time: self.timestamp, animation_time }
	}

	pub fn is_playing(&self, document_id: Option<DocumentId>) -> bool {
		self.playback(document_id).is_playing()
	}

	fn playback(&self, document_id: Option<DocumentId>) -> Playback {
		document_id.and_then(|document_id| self.playbacks.get(&document_id)).copied().unwrap_or_default()
	}

	/// The active document's playback, made if it has none yet, or `None` while the document is still loading behind the last one's controls.
	fn active_playback_mut(&mut self, portfolio: &PortfolioMessageHandler) -> Option<&mut Playback> {
		let document_id = portfolio.active_document_id.filter(|id| portfolio.documents.contains_key(id))?;

		// Forget the playback of documents that have since closed
		let open_documents: HashSet<_> = portfolio.document_ids().collect();
		self.playbacks.retain(|id, _| open_documents.contains(id));

		Some(self.playbacks.entry(document_id).or_default())
	}
}

#[message_handler_data]
impl MessageHandler<AnimationMessage, AnimationMessageContext<'_>> for AnimationMessageHandler {
	fn process_message(&mut self, message: AnimationMessage, responses: &mut VecDeque<Message>, context: AnimationMessageContext) {
		let AnimationMessageContext { portfolio } = context;
		let timestamp = self.timestamp;

		match message {
			AnimationMessage::ToggleLivePreview => match self.playback(portfolio.active_document_id).animation_state {
				AnimationState::Stopped => responses.add(AnimationMessage::EnableLivePreview),
				AnimationState::Playing { .. } => responses.add(AnimationMessage::DisableLivePreview),
				AnimationState::Paused { .. } => responses.add(AnimationMessage::EnableLivePreview),
			},
			AnimationMessage::EnableLivePreview => {
				if let Some(playback) = self.active_playback_mut(portfolio) {
					playback.animation_state = AnimationState::Playing {
						start: playback.animation_start(timestamp),
					};
				}

				// Update the restart and pause/play buttons
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
			}
			AnimationMessage::DisableLivePreview => {
				if let Some(playback) = self.active_playback_mut(portfolio)
					&& let AnimationState::Playing { start } = playback.animation_state
				{
					playback.animation_state = AnimationState::Paused { start, pause_time: timestamp };
				}

				// Update the restart and pause/play buttons
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
			}
			AnimationMessage::SetFrameIndex { frame } => {
				if let Some(playback) = self.active_playback_mut(portfolio) {
					playback.frame_index = frame;
				}

				responses.add(PortfolioMessage::SubmitActiveGraphRender);
				// Update the restart and pause/play buttons
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
			}
			AnimationMessage::SetTime { time } => {
				self.timestamp = time;
				responses.add(AnimationMessage::UpdateTime);
			}
			AnimationMessage::IncrementFrameCounter => {
				let active_playback = portfolio.active_document_id.and_then(|document_id| self.playbacks.get_mut(&document_id));
				if let Some(playback) = active_playback
					&& playback.is_playing()
				{
					playback.frame_index += 1.;
					responses.add(AnimationMessage::UpdateTime);
				}
			}
			AnimationMessage::UpdateTime => {
				let active_playback = portfolio.active_document_id.and_then(|document_id| self.playbacks.get_mut(&document_id));
				if let Some(playback) = active_playback
					&& playback.is_playing()
				{
					responses.add(PortfolioMessage::SubmitActiveGraphRender);
					if playback.live_preview_recently_zero {
						// Update the restart and pause/play buttons
						responses.add(PortfolioMessage::UpdateDocumentWidgets);
						playback.live_preview_recently_zero = false;
					}
				}
			}
			AnimationMessage::RestartAnimation => {
				if let Some(playback) = self.active_playback_mut(portfolio) {
					playback.frame_index = 0.;
					playback.animation_state = match playback.animation_state {
						AnimationState::Playing { .. } => AnimationState::Playing { start: timestamp },
						_ => AnimationState::Stopped,
					};
					playback.live_preview_recently_zero = true;
				}

				responses.add(PortfolioMessage::SubmitActiveGraphRender);
				// Update the restart and pause/play buttons
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
			}
			AnimationMessage::SetAnimationTimeMode { animation_time_mode } => {
				self.animation_time_mode = animation_time_mode;
			}
		}
	}

	advertise_actions!(AnimationMessageDiscriminant;
		ToggleLivePreview,
		SetFrameIndex,
		RestartAnimation,
	);
}
