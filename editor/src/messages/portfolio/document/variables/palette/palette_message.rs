use crate::messages::prelude::*;
use variable_types::PaletteId;

#[impl_message(Message, VariableMessage, Palette)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum PaletteMessage {
	ActivePaletteChanged { id: PaletteId },
	Refresh,
}
