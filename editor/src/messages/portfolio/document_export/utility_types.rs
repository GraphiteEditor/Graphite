use crate::messages::frontend::utility_types::{ExportBounds, FileType};
use graphene_std::application_io::TimingInformation;
use std::time::Duration;

#[derive(Default, Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExportConfig {
	pub name: String,
	pub file_type: FileType,
	pub scale_factor: f64,
	/// How many of the document's pixels span an inch of paper, for a file type with pages.
	pub page_resolution: Option<f64>,
	pub bounds: ExportBounds,
	/// Exports text as the outlines of its glyphs, rather than as text that stays editable with its fonts embedded.
	pub text_as_outlines: bool,
	pub frames: ExportFrames,
	pub artboard_name: Option<String>,
	pub artboard_count: usize,
}

/// The evenly spaced moments of the animation to export, each as its own file.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExportFrames {
	/// In seconds from the start of the animation.
	start_time: f64,
	frame_rate: f64,
	count: u32,
}

impl Default for ExportFrames {
	fn default() -> Self {
		Self::still(0.)
	}
}

impl ExportFrames {
	/// The one frame at this moment, in seconds from the start of the animation.
	pub fn still(time: f64) -> Self {
		Self {
			start_time: time,
			frame_rate: 1.,
			count: 1,
		}
	}

	/// The frames shown over a duration in seconds, rounded to a whole number of them. Playing them in a loop repeats no frame, since the one at the very end is left out.
	pub fn sequence(start_time: f64, duration: f64, frame_rate: f64) -> Self {
		let count = ((duration * frame_rate).round() as u32).max(1);
		if count == 1 {
			return Self::still(start_time);
		}
		Self { start_time, frame_rate, count }
	}

	pub fn count(&self) -> u32 {
		self.count
	}

	pub fn time(&self, frame: u32) -> f64 {
		self.start_time + frame as f64 / self.frame_rate
	}

	pub fn last_time(&self) -> f64 {
		self.time(self.count - 1)
	}

	pub fn timing(&self, frame: u32) -> TimingInformation {
		// A time past what a duration can hold is the longest one rather than an error
		let animation_time = Duration::try_from_secs_f64(self.time(frame).max(0.)).unwrap_or(Duration::MAX);

		// The real time, in milliseconds, runs alongside the animation from zero so exporting again gives the same result
		TimingInformation {
			time: animation_time.as_secs_f64() * 1000.,
			animation_time,
		}
	}

	/// The end of the file name for a frame, numbered from zero and padded so the files sort in order.
	pub fn file_number(&self, frame: u32) -> String {
		let digits = (self.count - 1).max(1).ilog10() as usize + 1;
		format!("{frame:0digits$}")
	}
}

/// How far along an export of several frames is.
pub struct ExportProgress {
	pub id: u64,
	/// The name of the exported artwork.
	pub name: String,
	pub label: String,
	/// From 0 to 1.
	pub fraction: f64,
}
