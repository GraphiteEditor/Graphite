use crate::{PaletteEntry, PaletteId, VariableEntry};

mod gpl;
mod kpl;

pub use gpl::{GPLParseError, parse_gpl_palette};
pub use kpl::{KPLParseError, is_kpl_file, parse_kpl_palette};

#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ParsedPalette {
	palette: PaletteEntry,
	entries: Vec<VariableEntry>,
}

impl ParsedPalette {
	/// The palette is not fully resolved until given an id and a position
	pub fn inner(self, palette_id: PaletteId, palette_position: u64) -> (PaletteEntry, Vec<VariableEntry>) {
		let Self { mut palette, mut entries } = self;
		palette.position = Some(palette_position);
		for entry in &mut entries {
			entry.palette = Some(palette_id);
		}
		(palette, entries)
	}
}
