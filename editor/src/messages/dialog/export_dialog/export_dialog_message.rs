use crate::messages::frontend::utility_types::{ExportBounds, FileType};
use crate::messages::prelude::*;

#[impl_message(Message, DialogMessage, ExportDialog)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum ExportDialogMessage {
	FileType { file_type: FileType },
	ScaleFactor { factor: f64 },
	PageResolution { pixels_per_inch: f64 },
	RasterResolution { pixels_per_inch: f64 },
	ExportBounds { bounds: ExportBounds },
	TextAsOutlines { outlines: bool },
	StartTime { seconds: f64 },
	Duration { seconds: f64 },
	FrameRate { frames_per_second: f64 },
	ToggleAdvanced,

	Submit,
}
