use super::utility_types::{Guide, GuideFocus, GuideId};
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::prelude::*;

#[impl_message(Message, DocumentMessage, Guide)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum GuideMessage {
	/// Stores the guide where it is given, adding it if it's new, as one step in the history.
	Place {
		guide: Guide,
	},
	/// Deletes the guide as one step in the history.
	Delete {
		id: GuideId,
	},
	DeleteAll,
	/// Notes which guide the pointer is working with, so it's drawn in full and, while dragged, where it would land.
	SetFocus {
		focus: Option<GuideFocus>,
	},
	/// Sets the color the guides are drawn in, given as CSS hex.
	SetColor {
		color: String,
	},
	ToggleVisibility,
	ToggleLocked,
	Overlays {
		context: OverlayContext,
	},
}
