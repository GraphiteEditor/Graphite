use crate::{PaletteEntry, VariableEntry, parse_color_palette::ParsedPalette};
use core_types::Color;
use graph_craft::document::value::TaggedValue;
use std::{collections::HashMap, io::Read, path::PathBuf};
use zip::ZipArchive;

const FILE_COUNT_LIMIT: usize = 100;
const DECOMRESSED_SIZE_BYTES_LIMIT: u64 = 1024 * 1024;

const MIMETYPE_FILE_NAME: &str = "mimetype";
const MIMETYPE_FILE_CONTENTS: &str = "application/x-krita-palette";

#[derive(Debug, thiserror::Error)]
pub enum KPLParseError {
	#[error("too many files in zip, got {0} but the limit is {1}")]
	TooManyFiles(usize, usize),
	#[error("could not decompress zip")]
	Decompress(#[source] zip::result::ZipError),
	#[error("could not load {0} file from zip")]
	LoadFileIndex(usize, #[source] zip::result::ZipError),
	#[error("{0} file is too big, got {1} bytes but the limit is {2} bytes")]
	FileTooBig(PathBuf, u64, u64),
	#[error("could not read decompressed {0} file from zip")]
	DecompressFile(PathBuf, #[source] std::io::Error),
	#[error("{0} file from zip")]
	MissingFile(PathBuf),
	#[error("Invalid UTF8 in {0} file from zip")]
	InvalidUTF8(PathBuf, #[source] std::string::FromUtf8Error),
	#[error("mimetype file contains {0} but expected {1}")]
	CheckMimetype(String, &'static str),
	#[error("could not parse {0} file from zip")]
	ParseXML(&'static str, #[source] roxmltree::Error),
	#[error("invalid number of columns")]
	InvalidColumns(#[source] core::num::ParseIntError),
	#[error("unexpected XML element {0}, wanted {1}")]
	UnexpectedXMLElement(String, &'static str),
	#[error("color {0} missing channel {1}")]
	MissingChannel(String, &'static str),
	#[error("color {0} channel {1} has non numberic value {2}")]
	InvalidChannel(String, &'static str, String, #[source] core::num::ParseFloatError),
	#[error("color {0} channel {1} has out of range value {2}")]
	OutOfRangeChannel(String, &'static str, String),
	#[error("color {0} has no known color information from elements: {1:?}")]
	NoKnownColorSpace(String, Vec<String>),
}

fn zip_to_files(content: &[u8]) -> Result<HashMap<PathBuf, Vec<u8>>, KPLParseError> {
	let reader = std::io::Cursor::new(content);
	let mut zip = ZipArchive::new(reader).map_err(KPLParseError::Decompress)?;

	let mut result = HashMap::new();

	if zip.len() > FILE_COUNT_LIMIT {
		return Err(KPLParseError::TooManyFiles(zip.len(), FILE_COUNT_LIMIT));
	}

	for file_number in 0..zip.len() {
		let mut file = zip.by_index(file_number).map_err(|error| KPLParseError::LoadFileIndex(file_number, error))?;
		if !file.is_file() {
			continue;
		}
		let Some(path) = file.enclosed_name() else { continue };
		if file.size() > DECOMRESSED_SIZE_BYTES_LIMIT {
			return Err(KPLParseError::FileTooBig(path, file.size(), DECOMRESSED_SIZE_BYTES_LIMIT));
		}
		let mut buffer = Vec::with_capacity(file.size() as _);
		file.read_to_end(&mut buffer).map_err(|error| KPLParseError::DecompressFile(path.clone(), error))?;
		result.insert(path, buffer);
	}

	Ok(result)
}

fn take_text_file(files: &mut HashMap<PathBuf, Vec<u8>>, name: PathBuf) -> Result<String, KPLParseError> {
	let content = files.get_mut(&name).ok_or_else(|| KPLParseError::MissingFile(name.clone()))?;
	String::from_utf8(std::mem::take(content)).map_err(|error| KPLParseError::InvalidUTF8(name, error))
}

fn read_attribute<'a, 'input: 'a>(node: &roxmltree::Node<'a, 'input>, name: &str) -> Option<&'a str> {
	node.attribute(name).filter(|attribute| !attribute.is_empty())
}

/// Parse based on https://docs.krita.org/sl/untranslatable_pages/kpl_defintion.html
pub fn parse_kpl_palette(palette_name: Option<String>, content: &[u8]) -> Result<ParsedPalette, KPLParseError> {
	use KPLParseError::*;

	let mut files = zip_to_files(content)?;

	let mimetype = take_text_file(&mut files, PathBuf::from(MIMETYPE_FILE_NAME))?;
	if mimetype != MIMETYPE_FILE_CONTENTS {
		return Err(CheckMimetype(mimetype.clone(), MIMETYPE_FILE_CONTENTS));
	}

	let colorset_file = take_text_file(&mut files, PathBuf::from("colorset.xml"))?;
	let colorset_xml = roxmltree::Document::parse(&colorset_file).map_err(|error| ParseXML("colorset.xml", error))?;

	let colorset_element = colorset_xml.root_element();
	if colorset_element.tag_name().name() != "ColorSet" {
		return Err(UnexpectedXMLElement(colorset_element.tag_name().name().to_string(), "ColorSet"));
	}
	let palette = PaletteEntry {
		name: read_attribute(&colorset_element, "name").map(str::to_string).or(palette_name),
		description: read_attribute(&colorset_element, "description").map(str::to_string),
		columns: read_attribute(&colorset_element, "columns").map(|columns| columns.parse::<u64>().map_err(InvalidColumns)).transpose()?,
		position: None,
	};

	let mut entries = Vec::new();
	for color_set_entry in colorset_element.descendants().filter(|element| element.tag_name().name() == "ColorSetEntry") {
		let _bitdepth = read_attribute(&color_set_entry, "bitdepth");
		let mut entry = VariableEntry {
			value: TaggedValue::None,
			name: color_set_entry.attribute("name").map(str::to_string),
			position: None,
			palette: None,
		};
		let color_name = read_attribute(&color_set_entry, "name").unwrap_or("unnamed color");

		for child in color_set_entry.children() {
			let decode_channel = |channel: &'static str| {
				let text = read_attribute(&child, channel).ok_or_else(|| MissingChannel(color_name.to_string(), channel))?;
				let numeric = text.parse::<f32>().map_err(|error| InvalidChannel(color_name.to_string(), channel, text.to_string(), error))?;
				if numeric.is_finite() && !numeric.is_sign_negative() {
					Ok(numeric)
				} else {
					Err(OutOfRangeChannel(color_name.to_string(), channel, text.to_string()))
				}
			};
			match child.tag_name().name() {
				// Attempt to preserve ordering
				"Position" => {
					let row = read_attribute(&child, "row").and_then(|row| row.parse::<u64>().ok()).unwrap_or_default();
					let column = read_attribute(&child, "column").and_then(|column| column.parse::<u64>().ok()).unwrap_or_default();
					entry.position = Some(row * palette.columns.unwrap_or(100) + column)
				}
				"RGB" => {
					entry.value = TaggedValue::Color(Color::from_rgbf32_unchecked(decode_channel("r")?, decode_channel("g")?, decode_channel("b")?));
				}
				"sRGB" => {
					entry.value = TaggedValue::Color(Color::from_gamma_srgb_channels(decode_channel("r")?, decode_channel("g")?, decode_channel("b")?, 1.));
				}
				"Gray" => {
					entry.value = TaggedValue::Color(Color::from_luminance(decode_channel("g")?));
				}
				// TODO: support XYZ, CMYK, Lab
				_ => {}
			}
		}

		if matches!(&entry.value, TaggedValue::None) {
			let available = color_set_entry.children().map(|child| child.tag_name().name().to_string()).collect();
			return Err(NoKnownColorSpace(color_name.to_string(), available));
		}

		entries.push(entry)
	}

	entries.sort_by_key(|entry| entry.position);

	return Ok(ParsedPalette { palette, entries });
}

pub fn is_kpl_file(content: &[u8]) -> bool {
	let reader = std::io::Cursor::new(content);
	let Ok(mut zip) = ZipArchive::new(reader) else { return false };
	let Ok(manifest) = zip.by_name(MIMETYPE_FILE_NAME) else { return false };
	if manifest.size() != MIMETYPE_FILE_CONTENTS.bytes().len() as u64 {
		return false;
	}
	let Ok(manifest_content) = std::io::read_to_string(manifest) else { return false };
	manifest_content == MIMETYPE_FILE_CONTENTS
}

#[cfg(test)]
mod test_parse_color_palette {
	use super::*;

	#[test]
	fn parse_kpl_sample() {
		let content = include_bytes!("graphite_test_palette.kpl");
		assert!(is_kpl_file(content));
		let parsed = parse_kpl_palette(None, content).unwrap();
		assert_eq!(
			parsed,
			ParsedPalette {
				palette: PaletteEntry {
					name: Some("Graphite Test Palette".to_string()),
					description: None,
					columns: Some(3),
					position: None
				},
				entries: vec![
					VariableEntry {
						value: TaggedValue::Color(Color::RED),
						name: Some("Red".to_string()),
						position: Some(0),
						palette: None
					},
					VariableEntry {
						value: TaggedValue::Color(Color::GREEN),
						name: Some("Green".to_string()),
						position: Some(1),
						palette: None
					},
					VariableEntry {
						value: TaggedValue::Color(Color::BLUE),
						name: Some("Blue".to_string()),
						position: Some(2),
						palette: None
					},
					VariableEntry {
						value: TaggedValue::Color(Color::YELLOW),
						name: Some("Yellow".to_string()),
						position: Some(3),
						palette: None
					}
				]
			}
		);
	}
}
