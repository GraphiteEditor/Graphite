use crate::{PaletteEntry, VariableEntry, parse_color_palette::ParsedPalette};
use core_types::color::SRGBA8;
use graph_craft::document::value::TaggedValue;

#[derive(Debug, thiserror::Error)]
pub enum GPLParseError {
	#[error("invalid format: {0}")]
	InvalidFormat(&'static str),
	#[error("not utf8: {0}")]
	InvalidUTF8(core::str::Utf8Error),
	#[error("invalid number of columns: {0}")]
	InvalidColumns(core::num::ParseIntError),
	#[error("missing {0} color channel on line {1}")]
	MissingChannel(&'static str, usize),
	#[error("{0} color channel on line {1} invalid: {2}")]
	InvalidChannel(&'static str, usize, core::num::ParseIntError),
}

/// Parse based on https://developer.gimp.org/core/standards/gpl/
pub fn parse_gpl_palette(palette_name: Option<String>, content: &[u8]) -> Result<ParsedPalette, GPLParseError> {
	use GPLParseError::*;
	if content.is_empty() || content.len() < 12 {
		return Err(InvalidFormat("too short"));
	}

	// Strip UTF8 BOM if present
	let content = content.trim_prefix(&[0xEF, 0xBB, 0xBF]);

	// As UTF-8
	let content = str::from_utf8(content).map_err(InvalidUTF8)?;

	let mut lines = content.lines().enumerate().map(|(index, line)| (index + 1, line.trim())).peekable();

	if !lines.next().is_some_and(|(_, line)| line == "GIMP Palette") {
		return Err(InvalidFormat("missing \"GIMP Palette\" identifier"));
	}

	let name = if let Some((_, line)) = lines.next_if(|(_, line)| line.starts_with("Name: ")) {
		Some(line.trim_prefix("Name: ").trim().to_string())
	} else {
		palette_name
	};

	let columns = if let Some((_, line)) = lines.next_if(|(_, line)| line.starts_with("Columns: ")) {
		Some(line.trim_prefix("Columns: ").trim().parse::<u64>().map_err(InvalidColumns)?)
	} else {
		None
	};

	let mut entries = Vec::with_capacity(lines.size_hint().0);

	for (line_number, line) in lines {
		if line.is_empty() || line.starts_with("#") {
			continue;
		}

		let mut current_remainder = line;
		// If the name has several spaces in e.g. `a   b` we should preserve that (nicer with str_split_remainder).
		let mut next = || {
			while !current_remainder.is_empty() {
				let (current, rest) = current_remainder.split_once(char::is_whitespace).unwrap_or((current_remainder, ""));
				current_remainder = rest;
				if !current.is_empty() {
					return Some(current);
				}
			}
			None
		};

		let red: u8 = next().ok_or(MissingChannel("red", line_number))?.parse().map_err(|e| InvalidChannel("red", line_number, e))?;
		let green: u8 = next().ok_or(MissingChannel("green", line_number))?.parse().map_err(|e| InvalidChannel("green", line_number, e))?;
		let blue: u8 = next().ok_or(MissingChannel("blue", line_number))?.parse().map_err(|e| InvalidChannel("blue", line_number, e))?;
		let name = current_remainder.trim().to_string();

		entries.push(VariableEntry {
			value: TaggedValue::Color(SRGBA8::new_opaque(red, green, blue).into()),
			name: (!name.is_empty()).then_some(name),
			position: Some(entries.len() as _),
			palette: None,
		});
	}

	let description = None;
	let position = None;
	let palette = PaletteEntry { name, description, columns, position };
	return Ok(ParsedPalette { palette, entries });
}

#[cfg(test)]
mod test_parse_color_palette {
	use super::*;

	#[test]
	fn parse_gpl_1() {
		let content = "GIMP Palette\n255  0   0 red  roses\n100 149 237\n\n# comment\n\n";
		let palette = parse_gpl_palette(None, content.as_bytes()).unwrap();
		assert_eq!(
			palette,
			ParsedPalette {
				palette: PaletteEntry::default(),
				entries: vec![
					VariableEntry {
						value: TaggedValue::Color(SRGBA8::new_opaque(255, 0, 0).into()),
						name: Some("red  roses".to_string()),
						position: Some(0),
						..Default::default()
					},
					VariableEntry {
						value: TaggedValue::Color(SRGBA8::new_opaque(100, 149, 237).into()),
						position: Some(1),
						..Default::default()
					}
				]
			}
		)
	}

	#[test]
	fn parse_gpl_2() {
		let content = "GIMP Palette\nName: palette  name\nColumns: 21\n255  0   0 red  roses\n100 149\t237\n\n# comment\n\n";
		let palette = parse_gpl_palette(None, content.as_bytes()).unwrap();
		assert_eq!(
			palette,
			ParsedPalette {
				palette: PaletteEntry {
					name: Some("palette  name".to_string()),
					columns: Some(21),
					..Default::default()
				},
				entries: vec![
					VariableEntry {
						value: TaggedValue::Color(SRGBA8::new_opaque(255, 0, 0).into()),
						name: Some("red  roses".to_string()),
						position: Some(0),
						palette: None
					},
					VariableEntry {
						value: TaggedValue::Color(SRGBA8::new_opaque(100, 149, 237).into()),
						position: Some(1),
						name: None,
						palette: None
					}
				]
			}
		)
	}
}
