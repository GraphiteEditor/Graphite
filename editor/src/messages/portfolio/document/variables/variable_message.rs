use crate::messages::prelude::*;
use graph_craft::document::value::TaggedValue;
use variable_types::{PaletteEntry, PaletteId, VariableEntry, VariableId, parse_color_palette::ParsedPalette};

#[impl_message(Message, DocumentMessage, Variable)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum VariableMessage {
	#[child]
	Palette(PaletteMessage),

	AddVariable {
		id: VariableId,
		entry: VariableEntry,
	},
	SetVariableValue {
		id: VariableId,
		value: TaggedValue,
	},
	SetVariableName {
		id: VariableId,
		name: Option<String>,
	},
	SetVariablePosition {
		id: VariableId,
		position: Option<u64>,
	},
	RemoveVariable {
		id: VariableId,
	},

	AddPalette {
		id: PaletteId,
		entry: PaletteEntry,
	},
	SetPaletteName {
		id: PaletteId,
		name: Option<String>,
	},
	SetPaletteDescription {
		id: PaletteId,
		description: Option<String>,
	},
	SetPaletteColumns {
		id: PaletteId,
		columns: Option<u64>,
	},
	SetPalettePosition {
		id: PaletteId,
		position: Option<u64>,
	},
	RemovePalette {
		id: PaletteId,
	},

	LoadPalette {
		palette: ParsedPalette,
	},
}
