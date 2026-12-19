use crate::messages::prelude::*;

#[impl_message(Message, BroadcastMessage, TriggerEvent)]
#[derive(PartialEq, Eq, Clone, Debug, serde::Serialize, serde::Deserialize, Hash)]
pub enum EventMessage {
	/// Triggered by requestAnimationFrame in JS
	AnimationFrame,
	/// The pointer moved or was pressed, or a key went down or up, which can change what a press would land on
	InputChanged,
	CanvasTransformed,
	ToolAbort,
	SelectionChanged,
	/// The document graph's nodes or wires changed, so state derived from the selection's chains may be stale
	GraphChanged,
	WorkingColorChanged,
}
