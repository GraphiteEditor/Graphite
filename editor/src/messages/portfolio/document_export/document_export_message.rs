use super::utility_types::ExportConfig;
use crate::messages::prelude::*;
use graph_craft::document::value::RenderOutput;
use std::path::PathBuf;

#[impl_message(Message, PortfolioMessage, DocumentExport)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum DocumentExportMessage {
	/// Exports the active document as it is now, whatever is edited before the export finishes.
	Submit {
		config: ExportConfig,
	},
	/// The render an export asked for, or a description of why it failed.
	FrameRendered {
		id: u64,
		output: Result<Box<RenderOutput>, String>,
	},
	/// The contents of the current frame's file.
	FrameEncoded {
		id: u64,
		content: Result<Vec<u8>, String>,
	},
	/// The new folder for an export's frames, or `None` if the user backed out of picking where to make it.
	FolderCreated {
		id: u64,
		result: Result<Option<PathBuf>, String>,
	},
	FrameWriteFailed {
		id: u64,
		error: String,
	},
	/// Ends an export, keeping the frames rendered so far.
	StopEarly {
		id: u64,
	},
	DocumentClosed {
		document_id: DocumentId,
	},
}
