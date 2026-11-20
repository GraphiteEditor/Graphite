use super::animation_message_handler::{AnimationSettings, AnimationTimeMode, PlaybackEnd, PlaybackState};
use crate::messages::prelude::*;

#[impl_message(Message, Animation)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum AnimationMessage {
	/// Take on the timing and playback state kept by the document becoming active.
	LoadSettings {
		settings: AnimationSettings,
		playback_state: PlaybackState,
	},
	ToggleLivePreview,
	EnableLivePreview,
	DisableLivePreview,
	RestartAnimation,
	SetFrameIndex {
		frame: f64,
	},
	SetTime {
		time: f64,
	},
	UpdateTime,
	IncrementFrameCounter,
	SetAnimationTimeMode {
		animation_time_mode: AnimationTimeMode,
	},

	/// Move the playhead to a time in seconds, continuing playback from there if it's playing.
	SetPlayheadTime {
		time: f64,
		/// Whether it may go outside the range, as it always can while playback continues past the end.
		allow_outside_range: bool,
	},
	/// Hold playback still, as while the playhead is dragged, without showing it as paused, including playback started before it's released.
	HoldPlayback,
	/// Carry on held playback from wherever the playhead was left.
	ReleasePlayback,
	/// Move the playhead by a number of frames (negative for backward), pausing playback.
	StepFrames {
		frames: i32,
	},
	/// Move the playhead to the end of the animation's range, pausing playback: its last frame, or the moment it ends when time moves continuously.
	JumpToEnd,
	SetFrameRate {
		frame_rate: f64,
	},
	/// Set the start of the animation's range, in seconds.
	SetStartTime {
		start_time: f64,
	},
	/// Set the end of the animation's range, in seconds, where its last frame ends.
	SetEndTime {
		end_time: f64,
	},
	SetPlaybackEnd {
		playback_end: PlaybackEnd,
	},
	/// Set whether editing a parameter that isn't yet animated starts animating it, with a keyframe at the playhead.
	SetAutokey {
		autokey: bool,
	},
}
