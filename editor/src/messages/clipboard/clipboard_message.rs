use crate::messages::portfolio::ingest::utility_types::{ApplicationDataItem, ApplicationDataLayer, ApplicationDataVector, DataTransfer};
use crate::messages::prelude::*;

#[impl_message(Message, Clipboard)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum ClipboardMessage {
	Cut,
	Copy,
	Paste,
	/// Pastes into the focused text field, which only takes the clipboard's text.
	PasteText,
	/// The frontend's answer to a cut or copy: the text selected, an empty string in a text field with none selected, which leaves nothing to do,
	/// or `None` outside of text, where it acts on the document.
	ReadSelection {
		content: Option<String>,
		cut: bool,
	},
	Write {
		content: DataTransfer,
	},

	CopyLayers,
	CutLayers,
	WriteItems {
		items: Vec<ApplicationDataItem>,
	},
	Rendered {
		id: u64,
		svg: Option<String>,
	},
	Loaded {
		id: u64,
		content: DataTransfer,
	},
	PasteItems {
		items: Vec<ApplicationDataItem>,
	},
	PasteLayers {
		entries: Vec<ApplicationDataLayer>,
	},
	PasteVectors {
		paths: Vec<ApplicationDataVector>,
	},
}
