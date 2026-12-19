//! Dragging guides out of the rulers and around the canvas, and the zero coordinate of the rulers out of the corner where they meet, whichever tool is active.

mod guide_drag_message;
pub mod guide_drag_message_handler;

#[doc(inline)]
pub use guide_drag_message::{GuideDragMessage, GuideDragMessageDiscriminant};
#[doc(inline)]
pub use guide_drag_message_handler::{GuideDragMessageContext, GuideDragMessageHandler};
