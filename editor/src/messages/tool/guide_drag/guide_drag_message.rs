use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::rulers::RulerPart;
use crate::messages::prelude::*;

#[impl_message(Message, ToolMessage, GuideDrag)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum GuideDragMessage {
	/// Starts a drag from the part of the rulers a left press just landed on: a new guide out of a ruler, or the zero coordinate of the rulers out of their corner.
	RulerPressed {
		part: RulerPart,
	},
	/// Notes whether the pointer is over the square where the rulers meet, where the zero coordinate of the rulers is shown.
	RulerCornerHovered {
		hovered: bool,
	},
	/// Picks up the guide under the pointer.
	PointerDown,
	PointerMove,
	/// Lets go of what's being dragged. A guide let go over the ruler running along it is deleted.
	PointerUp,
	/// Puts what's being dragged back where it was.
	Abort,
	/// Deletes the guide being dragged.
	DeleteDragged,
	/// Finds again what a press would pick up, after the pointer moved or a key changed. A drag follows the pointer through its own mapped moves instead.
	Hover,
	/// Finds again what a press would pick up, or where what's being dragged lands, after the view, the tool, or the guides changed.
	Refresh,
	Overlays {
		context: OverlayContext,
	},
}
