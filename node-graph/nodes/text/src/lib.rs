pub mod fallback;
mod font;
pub mod json;
pub mod l_system;
mod path_builder;
pub mod regex;
mod text_context;
mod to_path;

use convert_case::{Boundary, Converter, Pattern};
use core_types::Ctx;
use core_types::graphene_hash::CacheHash;
use core_types::list::{Item, List};
use core_types::math::float_noise::round_away_float_noise;
use core_types::misc::{format_f64, parse_f64};
use dyn_any::DynAny;
use glam::DVec2;
use rand::{RngExt, SeedableRng};
use unicode_segmentation::UnicodeSegmentation;

// Re-export for convenience
pub use core_types as gcore;
pub use fallback::FALLBACK_FONT_RESOURCE;
pub use font::*;
pub use text_context::{TextContext, TextToVectorError, for_each_styled_glyph_run};
pub use to_path::*;
pub use vector_types;

/// Alignment of lines of type within a text block.
#[repr(C)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[widget(Radio)]
pub enum TextAlign {
	#[default]
	#[icon("TextAlignLeft")]
	#[cfg_attr(feature = "serde", serde(alias = "Left"))]
	AlignLeft,
	#[icon("TextAlignCenter")]
	#[cfg_attr(feature = "serde", serde(alias = "Center"))]
	AlignCenter,
	#[icon("TextAlignRight")]
	#[cfg_attr(feature = "serde", serde(alias = "Right"))]
	AlignRight,
	#[icon("TextJustifyLeft")]
	JustifyLeft,
	#[icon("TextJustifyCenter")]
	JustifyCenter,
	#[icon("TextJustifyRight")]
	JustifyRight,
	#[icon("TextJustifyAll")]
	JustifyAll,
}

impl From<TextAlign> for parley::Alignment {
	fn from(val: TextAlign) -> Self {
		match val {
			TextAlign::AlignLeft => parley::Alignment::Left,
			TextAlign::AlignCenter => parley::Alignment::Center,
			TextAlign::AlignRight => parley::Alignment::Right,
			_ => parley::Alignment::Justify,
		}
	}
}

impl TextAlign {
	/// What `parley::Alignment` to apply as a post-correction to the last line of a paragraph, or `None` if parley's default already handles it.
	///
	/// `JustifyLeft` returns `None` because parley already left-aligns the last line of a `Justify` layout. The other justify modes need
	/// the last line shifted (`Center`/`Right`) or its inter-word spaces redistributed (`Justify` / `JustifyAll`).
	pub fn last_line_correction(self) -> Option<parley::Alignment> {
		match self {
			Self::JustifyCenter => Some(parley::Alignment::Center),
			Self::JustifyRight => Some(parley::Alignment::Right),
			Self::JustifyAll => Some(parley::Alignment::Justify),
			_ => None,
		}
	}

	/// CSS `(text-align, text-align-last)` values approximating this alignment for the `contenteditable` text overlay.
	pub fn css(self) -> (&'static str, &'static str) {
		match self {
			Self::AlignLeft => ("left", "auto"),
			Self::AlignCenter => ("center", "auto"),
			Self::AlignRight => ("right", "auto"),
			Self::JustifyLeft => ("justify", "auto"),
			Self::JustifyCenter => ("justify", "center"),
			Self::JustifyRight => ("justify", "right"),
			Self::JustifyAll => ("justify", "justify"),
		}
	}
}

#[derive(PartialEq, Clone, Copy, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TypesettingConfig {
	pub font_size: f64,
	pub line_height_ratio: f64,
	pub letter_spacing: f64,
	pub letter_tilt: f64,
	pub max_width: Option<f64>,
	pub max_height: Option<f64>,
	pub align: TextAlign,
}

impl Default for TypesettingConfig {
	fn default() -> Self {
		Self {
			font_size: 24.,
			line_height_ratio: 1.2,
			letter_spacing: 0.,
			letter_tilt: 0.,
			max_width: None,
			max_height: None,
			align: TextAlign::default(),
		}
	}
}

/// The size of a text item's laid-out box in its own space, set by its typography attributes, which `attribute` reads wherever they live.
/// Falls back to an em square while its font isn't registered yet.
pub fn text_item_size<'a>(text: &str, attribute: impl Fn(&str) -> Option<&'a dyn std::any::Any>) -> DVec2 {
	let number = |key: &str| attribute(key).and_then(|value| value.downcast_ref::<f64>()).copied();

	let font = attribute(core_types::ATTR_FONT)
		.and_then(|value| value.downcast_ref::<graphene_resource::Resource>())
		.filter(|font| !font.is_empty())
		.cloned()
		.unwrap_or_else(|| FALLBACK_FONT_RESOURCE.clone());
	let font_size = number(core_types::ATTR_FONT_SIZE).unwrap_or(core_types::consts::DEFAULT_FONT_SIZE);
	let max_width = number(core_types::ATTR_MAX_WIDTH).filter(|width| *width > 0.);
	let max_height = number(core_types::ATTR_MAX_HEIGHT).filter(|height| *height > 0.);

	let typesetting = TypesettingConfig {
		font_size,
		line_height_ratio: number(core_types::ATTR_LINE_HEIGHT).unwrap_or(1.2),
		letter_spacing: number(core_types::ATTR_LETTER_SPACING).unwrap_or(0.),
		letter_tilt: 0.,
		max_width,
		max_height,
		align: attribute(core_types::ATTR_TEXT_ALIGN).and_then(|value| value.downcast_ref::<TextAlign>()).copied().unwrap_or_default(),
	};

	TextContext::with_thread_local(|context| {
		context.layout_text(text, &font, typesetting).map(|layout| {
			let width = max_width.unwrap_or_else(|| layout.full_width() as f64);
			let height = max_height.unwrap_or_else(|| layout.height() as f64);
			DVec2::new(width, height)
		})
	})
	.unwrap_or(DVec2::splat(font_size))
}

/// Converts escape sequence representations (`\n`, `\r`, `\t`, `\0`, `\\`) into their corresponding control characters.
/// Unrecognized escape sequences (e.g. `\x`) are preserved as-is.
fn unescape_string(input: String) -> String {
	let mut result = String::with_capacity(input.len());
	let mut chars = input.chars();

	while let Some(c) = chars.next() {
		if c == '\\' {
			match chars.next() {
				Some('n') => result.push('\n'),
				Some('r') => result.push('\r'),
				Some('t') => result.push('\t'),
				Some('0') => result.push('\0'),
				Some('\\') => result.push('\\'),
				Some(unrecognized) => result.extend(['\\', unrecognized]),
				None => result.push('\\'),
			}
		} else {
			result.push(c);
		}
	}

	result
}

/// Converts control characters (newline, carriage return, tab, null, backslash) back into their escape sequence representations.
fn escape_string(input: String) -> String {
	let mut result = String::with_capacity(input.len());

	for c in input.chars() {
		match c {
			'\n' => result.push_str("\\n"),
			'\r' => result.push_str("\\r"),
			'\t' => result.push_str("\\t"),
			'\0' => result.push_str("\\0"),
			'\\' => result.push_str("\\\\"),
			other => result.push(other),
		}
	}

	result
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, CacheHash, dyn_any::DynAny, node_macro::ChoiceType, serde::Serialize, serde::Deserialize)]
#[widget(Dropdown)]
pub enum StringCapitalization {
	/// *"on the origin of species"* — Converts all letters to lower case.
	#[default]
	#[label("lower case")]
	LowerCase,
	/// *"ON THE ORIGIN OF SPECIES"* — Converts all letters to upper case.
	#[label("UPPER CASE")]
	UpperCase,
	#[menu_separator]
	/// *"On The Origin Of Species"* — Converts the first letter of every word to upper case.
	#[label("Capital Case")]
	CapitalCase,
	/// *"On the Origin of Species"* — Converts the first letter of significant words to upper case.
	#[label("Headline Case")]
	HeadlineCase,
	/// *"On the origin of species"* — Converts the first letter of every word to lower case, except the initial word which is made upper case.
	#[label("Sentence case")]
	SentenceCase,
	/// *"on The Origin Of Species"* — Converts the first letter of every word to upper case, except the initial word which is made lower case.
	#[label("camel Case")]
	CamelCase,
}

/// Constructs a string value which may be set to any plain text.
#[node_macro::node(category("Value", 2, 1), keywords("String Value", "Text Value"), icon("NodeString"), version(2))]
fn string(
	_: impl Ctx,
	_primary: (),
	/// The text to output, which may span multiple lines. It's used exactly as typed, so a sequence like `\n` stays as those two characters rather than becoming a line break.
	#[multiline]
	string: Item<String>,
) -> Item<String> {
	string
}

/// Denomination used to measure a quantity of text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, CacheHash, dyn_any::DynAny, node_macro::ChoiceType, serde::Serialize, serde::Deserialize)]
#[widget(Dropdown)]
pub enum TextDenomination {
	/// Text measured character-by-character.
	Characters,
	/// Text measured word-by-word.
	#[default]
	Words,
	/// Text measured sentence-by-sentence.
	Sentences,
	/// Text measured paragraph-by-paragraph.
	Paragraphs,
}

impl From<TextDenomination> for ipsum::Unit {
	fn from(unit: TextDenomination) -> Self {
		match unit {
			TextDenomination::Characters => ipsum::Unit::Characters,
			TextDenomination::Words => ipsum::Unit::Words,
			TextDenomination::Sentences => ipsum::Unit::Sentences,
			TextDenomination::Paragraphs => ipsum::Unit::Paragraphs,
		}
	}
}

/// Generates *Lorem Ipsum* placeholder text of a desired length. The classic "Lorem ipsum dolor sit amet…" intro may be included up to its full four-sentence (or one-paragraph) length, or used in part or not at all, after which the randomized Latin-like text continues producing paragraphs until the requested length is reached.
#[node_macro::node(category("Text", "String", 5, 1), keywords("Placeholder Text", "Dummy Text", "Temporary Text"), icon("NodeLoremIpsum"))]
fn lorem_ipsum(
	_: impl Ctx,
	_primary: (),
	/// Total length of generated text in the chosen denomination (characters, words, sentences, or paragraphs), including the classic "Lorem ipsum dolor sit amet…" intro. A length in characters is never exceeded but may fall a few characters short, since words are never cut.
	#[default(50)]
	#[hard(0..)]
	length: Item<i64>,
	/// How the desired quantity of generated text is counted.
	length_in: Item<TextDenomination>,
	/// Length of the classic "Lorem ipsum dolor sit amet…" intro to include at the start of the generated text. Disable by setting this to 0.
	#[default(8)]
	#[hard(0..)]
	#[name("\"Lorem…\" Intro")]
	lorem_intro: Item<i64>,
	/// How the desired quantity of classic intro text is counted for inclusion at the start.
	///
	/// If one paragraph is chosen, the full intro is included and the randomized continuation begins on the next paragraph; otherwise the continuation may follow in the same paragraph.
	#[name("\"Lorem…\" Intro In")]
	lorem_intro_in: Item<TextDenomination>,
	/// Seed to determine unique variations on the randomized text generated after the optional classic intro.
	#[hard(0..)]
	seed: Item<i64>,
) -> Item<String> {
	let mut rng = rand::rngs::StdRng::seed_from_u64(*seed.element() as u64);
	let rng = |n| rng.random_range(0..n);

	let text = ipsum::generate(
		usize::try_from(*lorem_intro.element()).unwrap_or(usize::MAX),
		(*lorem_intro_in.element()).into(),
		*length.element() as usize,
		(*length_in.element()).into(),
		rng,
	);

	Item::new_from_element(text)
}

/// Type-asserts a value to be a string.
#[node_macro::node(category("Value", "Type Assertion", 2, 3), keywords("To String", "Cast to String", "Convert to String"), icon("NodeAsString"))]
fn as_string(
	_: impl Ctx,
	/// The text to pass along as a `String`, pinning down the type of a wire whose type is still undecided, such as from a generic node.
	value: Item<String>,
) -> Item<String> {
	value
}

/// Joins two strings together.
#[node_macro::node(
	category("Text", "String", 3, 3),
	keywords("Join Strings", "Combine Strings", "Join Text", "Combine Text", "Concatenate Text"),
	icon("NodeStringConcatenate")
)]
fn string_concatenate(
	_: impl Ctx,
	/// The text that comes first. Nothing is inserted between it and the second, so include a space or line break at the end of this or the start of the second if needed.
	#[implementations(String)]
	first: Item<String>,
	/// The text appended directly after the first.
	#[multiline]
	second: Item<String>,
) -> Item<String> {
	let mut first = first;
	first.element_mut().push_str(second.element());
	first
}

/// Replaces all occurrences of "From" with "To" in the input string.
#[node_macro::node(
	category("Text", "String", 2, 2),
	keywords("Substitute", "Find and Replace", "Substitute String", "Substitute Text", "Text Replace"),
	icon("NodeStringReplace")
)]
fn string_replace(
	_: impl Ctx,
	/// The text to search through. Matching is case-sensitive and finds exact text only; use **Regex Replace** for patterns.
	string: Item<String>,
	/// The exact text to find. Leaving it empty inserts the "To" text between every character and at both ends.
	#[multiline]
	from: Item<String>,
	/// The text put in place of each match. Leave it empty to delete the matches.
	#[multiline]
	to: Item<String>,
) -> Item<String> {
	let mut string = string;
	let result = string.element().replace(from.element().as_str(), to.element());

	*string.element_mut() = result;
	string
}

/// Extracts a substring from the input string, starting at "Start" and ending before "End".
///
/// Negative indices count from the end of the string. If the index of "Start" equals or exceeds "End", the result is an empty string.
#[node_macro::node(
	category("Text", "String", 1, 3),
	keywords(
		"Text Fragment",
		"Substring",
		"Text Slice",
		"Part of String",
		"Part of Text",
		"Piece of String",
		"Piece of Text",
		"Portion of String",
		"Portion of Text",
		"Crop String",
		"Crop Text"
	),
	icon("NodeStringSlice")
)]
fn string_slice(
	_: impl Ctx,
	/// The text to take part of. Positions count characters as they appear, so an emoji or accented letter counts as one.
	string: Item<String>,
	/// The position of the first character to keep, counting from 0. Negative values count back from the end, so -3 keeps the last three characters.
	start: Item<i64>,
	/// The position just past the last character to keep. Zero or negative values count back from the end, so the default of 0 keeps everything through the last character.
	end: Item<i64>,
) -> Item<String> {
	let mut string = string;
	let (start, end) = (*start.element(), *end.element());

	let total_graphemes = string.element().graphemes(true).count() as i64;

	let start = if start < 0 { (total_graphemes + start).max(0) } else { start.min(total_graphemes) } as usize;
	let end = if end <= 0 { (total_graphemes + end).max(0) } else { end.min(total_graphemes) } as usize;

	let result = if start >= end {
		String::new()
	} else {
		string.element().graphemes(true).skip(start).take(end - start).collect()
	};

	*string.element_mut() = result;
	string
}

/// Clips the string to a maximum character length, optionally appending a suffix (like "…") when truncation occurs. Strings already within the limit are not modified.
#[node_macro::node(category("Text", "String", 1, 4), keywords("Ellipsis", "Text Truncate"), icon("NodeStringTruncate"))]
fn string_truncate(
	_: impl Ctx,
	/// The string to truncate.
	string: Item<String>,
	/// The maximum number of characters allowed, including the suffix if one is appended.
	#[default(80)]
	#[hard(0..)]
	length: Item<i64>,
	/// A suffix appended to indicate truncation occurred, unless empty. Its length counts towards the character budget.
	#[default("…")]
	suffix: Item<String>,
) -> Item<String> {
	let mut string = string;
	let max_length = usize::try_from(*length.element()).unwrap_or(usize::MAX);
	let grapheme_count = string.element().graphemes(true).count();

	if grapheme_count <= max_length {
		return string;
	}

	let suffix: String = suffix.element().graphemes(true).take(max_length).collect();
	let keep = max_length - suffix.graphemes(true).count();

	let mut truncated: String = string.element().graphemes(true).take(keep).collect();
	truncated.push_str(&suffix);

	*string.element_mut() = truncated;
	string
}

/// Formats a number as a string with control over decimal places, decimal separator, and thousands grouping.
#[node_macro::node(
	category("Numeric", "Number", 1, 2),
	keywords("Value to String", "To Fixed", "Decimal Places", "Number to String", "Number to Text", "Value to Text"),
	icon("NodeFormatNumber"),
	inspector("format_number_inspector")
)]
fn format_number(
	_: impl Ctx,
	/// The number to format as a string.
	number: Item<f64>,
	/// The amount of digits after the decimal point. The value is rounded to fit. Set to 0 to show only whole numbers.
	#[default(2)]
	#[hard(0..)]
	decimal_places: Item<i64>,
	/// The character(s) used as the decimal point.
	#[default(".")]
	decimal_separator: Item<String>,
	/// Always show the exact number of decimal places, even if they are trailing zeros.
	#[default(true)]
	fixed_decimals: Item<bool>,
	/// Whether to group digits with a thousands separator.
	use_thousands_separator: Item<bool>,
	/// The character(s) inserted between digit groups.
	#[default(",")]
	thousands_separator: Item<String>,
	/// Don't group 4-digit numbers with a thousands separator (only start grouping at 10,000 and above).
	#[name("Start at 10,000")]
	start_at_10000: Item<bool>,
) -> Item<String> {
	let (number, attributes) = number.into_parts();
	let number = round_away_float_noise(number);
	if !number.is_finite() {
		return Item::from_parts(format_f64(number), attributes);
	}
	let (decimal_places, fixed_decimals, use_thousands_separator, start_at_10000) =
		(*decimal_places.element(), *fixed_decimals.element(), *use_thousands_separator.element(), *start_at_10000.element());
	let decimal_separator = decimal_separator.element().clone();
	let thousands_separator = thousands_separator.element().clone();

	// Find the maximum meaningful decimal precision by detecting where float noise begins.
	// This works correctly whether the value originated as f32 or f64, since we find the
	// shortest decimal representation that round-trips back to the same f64 value.
	let requested_places = decimal_places as usize;
	let max_places = {
		let whole_digits = if number == 0. { 1 } else { (number.abs().log10().floor() as usize).saturating_add(1) };
		let upper_bound = 17_usize.saturating_sub(whole_digits);
		let mut meaningful = upper_bound;
		for p in 0..=upper_bound {
			let s = format!("{number:.p$}");
			if s.parse::<f64>() == Ok(number) {
				meaningful = p;
				break;
			}
		}
		meaningful
	};
	let places = requested_places.min(max_places);
	let formatted = format!("{number:.places$}");

	// If the user requested more decimal places than the float can represent, pad with zeros, which only fixed decimals keep
	let extra_zeros = if fixed_decimals { requested_places.saturating_sub(places) } else { 0 };

	// Split into sign, whole, and decimal parts
	let (sign, unsigned) = if let Some(rest) = formatted.strip_prefix('-') { ("-", rest) } else { ("", formatted.as_str()) };

	let (whole_string, decimal_string) = match unsigned.split_once('.') {
		Some((w, d)) => {
			let padded = format!("{d}{}", "0".repeat(extra_zeros));
			(w.to_string(), Some(padded))
		}
		None => (unsigned.to_string(), None),
	};

	// Apply thousands grouping to the whole number part
	let grouped_whole = if use_thousands_separator && !thousands_separator.is_empty() {
		let skip = start_at_10000 && whole_string.len() <= 4;
		if skip {
			whole_string.clone()
		} else {
			let mut result = String::new();
			for (i, ch) in whole_string.chars().rev().enumerate() {
				if i > 0 && i % 3 == 0 {
					result.push_str(&thousands_separator.chars().rev().collect::<String>());
				}
				result.push(ch);
			}
			result.chars().rev().collect()
		}
	} else {
		whole_string
	};

	// Build the final string
	let result = match decimal_string {
		None if fixed_decimals && requested_places > 0 => {
			let zeros = "0".repeat(requested_places);
			format!("{sign}{grouped_whole}{decimal_separator}{zeros}")
		}
		None => format!("{sign}{grouped_whole}"),
		Some(decimal_string) if fixed_decimals => format!("{sign}{grouped_whole}{decimal_separator}{decimal_string}"),
		Some(decimal_string) => {
			let trimmed = decimal_string.trim_end_matches('0');
			if trimmed.is_empty() {
				format!("{sign}{grouped_whole}")
			} else {
				format!("{sign}{grouped_whole}{decimal_separator}{trimmed}")
			}
		}
	};

	Item::from_parts(result, attributes)
}

/// Parses a string into a number. Falls back to the chosen value if the string is not a valid number.
#[node_macro::node(category("Numeric", "Number", 1, 1), keywords("String to Value", "Parse Number"), icon("NodeStringToNumber"), name("String to Number"))]
fn string_to_number(
	_: impl Ctx,
	/// The string containing a number. Surrounding whitespace is ignored, a decimal point (.) may be included, sign prefixes (+/-) are respected, scientific notation (e.g. "1e-3") is supported, and infinity may be written "inf", "infinity", or "∞".
	string: Item<String>,
	/// The value of the result if the string cannot be parsed as a valid number.
	fallback: Item<f64>,
) -> Item<f64> {
	let (string, attributes) = string.into_parts();

	Item::from_parts(parse_f64(string.trim()).unwrap_or(*fallback.element()), attributes)
}

/// Parses a string like `"3, 4.5"` into a Vec2, using a comma and/or whitespace as separators. Falls back to the chosen value if the string is not a valid pair of numbers.
#[node_macro::node(category("Numeric", "Vec2", 1, 1), keywords("Parse Vec2"), icon("NodeStringToVec2"), name("String to Vec2"))]
fn string_to_vec2(
	_: impl Ctx,
	/// The string containing two numbers separated by a comma or whitespace, like `"3, 4.5"`, optionally wrapped in `(`parentheses`)` or `[`square brackets`]`. Each number follows the same rules as the "String to Number" node.
	string: Item<String>,
	/// The value of the result if the string cannot be parsed as a valid Vec2.
	fallback: Item<DVec2>,
) -> Item<DVec2> {
	let (string, attributes) = string.into_parts();

	let trimmed = string.trim();
	let unwrapped = (trimmed.strip_prefix('(').and_then(|inner| inner.strip_suffix(')')))
		.or_else(|| trimmed.strip_prefix('[').and_then(|inner| inner.strip_suffix(']')))
		.unwrap_or(trimmed);

	// Exactly two numbers, so a longer list is not quietly truncated into a pair
	let mut numbers = unwrapped.split(|c: char| c == ',' || c.is_whitespace()).filter(|piece| !piece.is_empty()).map(parse_f64);
	let parsed = match (numbers.next(), numbers.next(), numbers.next()) {
		(Some(Some(x)), Some(Some(y)), None) => DVec2::new(x, y),
		_ => *fallback.element(),
	};

	Item::from_parts(parsed, attributes)
}

/// Removes leading and/or trailing whitespace from a string. Common whitespace characters include spaces, tabs, and newlines.
#[node_macro::node(category("Text", "String", 1, 2), keywords("Strip Whitespace", "Strip String", "Strip Text", "Text Trim"), icon("NodeStringTrim"))]
fn string_trim(
	_: impl Ctx,
	/// The string that may contain leading and trailing whitespace that should be removed.
	string: Item<String>,
	/// Whether the start of the string should have its whitespace removed.
	#[default(true)]
	start: Item<bool>,
	/// Whether the end of the string should have its whitespace removed.
	#[default(true)]
	end: Item<bool>,
) -> Item<String> {
	let mut string = string;
	let (start, end) = (*start.element(), *end.element());

	let result = match (start, end) {
		(true, true) => string.element().trim().to_string(),
		(true, false) => string.element().trim_start().to_string(),
		(false, true) => string.element().trim_end().to_string(),
		(false, false) => return string,
	};

	*string.element_mut() = result;
	string
}

/// Converts between literal escape sequences and their corresponding control characters within a string.
///
/// Unescape: `\n` (newline), `\r` (carriage return), `\t` (tab), `\0` (null), and `\\` (backslash) are converted into the actual special characters.
/// Escape: the actual special characters are converted back into their escape sequence representations.
#[node_macro::node(category("Text", "String", 2, 3), keywords("Special Characters", "Text Escape", "Escape Sequence"), icon("NodeStringEscape"))]
fn string_escape(
	_: impl Ctx,
	/// The string that contains either literal escape sequences or control characters to be converted to the opposite representation.
	string: Item<String>,
	/// Convert the control characters back into their escape sequence representations.
	#[default(true)]
	unescape: Item<bool>,
) -> Item<String> {
	let mut string = string;
	let input = std::mem::take(string.element_mut());

	let result = if *unescape.element() { unescape_string(input) } else { escape_string(input) };

	*string.element_mut() = result;
	string
}

/// Reverses the sequence of characters making up the string so it reads back-to-front. ("Backwards text" becomes "txet sdrawkcaB".)
#[node_macro::node(
	category("Text", "String", 1, 1),
	keywords("Text Reverse", "Reverse Characters", "Reverse Letters", "Back to Front"),
	icon("NodeStringReverse")
)]
fn string_reverse(
	_: impl Ctx,
	/// The string to be reversed.
	string: Item<String>,
) -> Item<String> {
	let mut string = string;
	let result: String = string.element().graphemes(true).rev().collect();

	*string.element_mut() = result;
	string
}

/// A text result longer than a string can hold.
#[derive(Debug, thiserror::Error)]
pub enum TextTooLongError {
	#[error("Repeating the string {0} times would be too long")]
	Repeat(i64),
}

/// Repeats the string a given number of times, optionally with a separator between each repetition.
#[node_macro::node(category("Text", "String", 1, 6), keywords("Text Repeat"), icon("NodeStringRepeat"))]
fn string_repeat(
	_: impl Ctx,
	/// The string to be repeated.
	string: Item<String>,
	/// The number of times the string should appear in the output.
	#[default(2)]
	#[hard(1..)]
	count: Item<i64>,
	/// The string placed between each repetition.
	#[default("\\n")]
	separator: Item<String>,
	/// Whether to convert escape sequences found in the separator into their corresponding characters:
	/// `\n` (newline), `\r` (carriage return), `\t` (tab), `\0` (null), and `\\` (backslash).
	#[default(true)]
	separator_escaping: Item<bool>,
) -> Result<Item<String>, TextTooLongError> {
	let mut string = string;
	let separator = separator.element().clone();
	let separator = if *separator_escaping.element() { unescape_string(separator) } else { separator };

	if string.element().is_empty() && separator.is_empty() {
		return Ok(string);
	}

	let too_long = || TextTooLongError::Repeat(*count.element());
	let count = usize::try_from(*count.element()).map_err(|_| too_long())?;
	let capacity = (string.element().len() + separator.len()).checked_mul(count).ok_or_else(too_long)?;

	let mut result = String::new();
	result.try_reserve_exact(capacity).map_err(|_| too_long())?;
	for i in 0..count {
		if i > 0 {
			result.push_str(&separator);
		}
		result.push_str(string.element());
	}

	*string.element_mut() = result;
	Ok(string)
}

/// Pads the string to a target length by filling with the given repeated substring. If the string already meets or exceeds the target length, it is returned unchanged.
#[node_macro::node(
	category("Text", "String", 1, 5),
	keywords(
		"Leading Zeros",
		"Left Pad",
		"Right Pad",
		"Line Up Text",
		"Line Up String",
		"Line Up Characters",
		"Line Up Letters",
		"Pad Text",
		"Pad Characters",
		"Pad Letters",
		"Extend String to Length",
		"Extend Text to Length"
	),
	icon("NodeStringPad")
)]
fn string_pad(
	_: impl Ctx,
	/// The string to be padded to a target length.
	string: Item<String>,
	/// The target character length after padding. When "Up To" is set, this length concerns only the portion before (or after) that substring.
	#[default(10)]
	#[hard(0..)]
	length: Item<i64>,
	/// The repeated substring used to fill the remaining space. A multi-charcter substring may end partway through its final repetition.
	#[default("#")]
	padding: Item<String>,
	/// Pad only the length of the string encountered before the start of the first (or after the end of the last) occurrence of this substring, if given and present (otherwise the full string is considered).
	///
	/// For example, this can pad numbers with leading zeros to align them before the decimal point.
	up_to: Item<String>,
	/// Pad at the end of the string instead of the start.
	from_end: Item<bool>,
) -> Item<String> {
	let mut string = string;
	let target_length = *length.element() as usize;
	let padding = padding.element().clone();
	let up_to = up_to.element().clone();
	let from_end = *from_end.element();

	if padding.is_empty() {
		return string;
	}

	// Split the string at the "up to" substring if provided, and only pad that portion
	if !up_to.is_empty()
		&& let Some(position) = if from_end { string.element().rfind(&*up_to) } else { string.element().find(&*up_to) }
	{
		let (before, after) = string.element().split_at(position);

		if from_end {
			// Pad the portion after the substring
			let after_substring = &after[up_to.len()..];
			let current_length = after_substring.graphemes(true).count();
			if current_length >= target_length {
				return string;
			}
			let pad_length = target_length - current_length;
			let padding: String = padding.graphemes(true).cycle().take(pad_length).collect();
			let result = format!("{before}{up_to}{after_substring}{padding}");

			*string.element_mut() = result;
			return string;
		} else {
			// Pad the portion before the substring
			let current_length = before.graphemes(true).count();
			if current_length >= target_length {
				return string;
			}
			let pad_length = target_length - current_length;
			let padding: String = padding.graphemes(true).cycle().take(pad_length).collect();
			let result = format!("{padding}{before}{after}");

			*string.element_mut() = result;
			return string;
		}
	}

	let current_length = string.element().graphemes(true).count();
	if current_length >= target_length {
		return string;
	}

	let pad_length = target_length - current_length;
	let padding: String = padding.graphemes(true).cycle().take(pad_length).collect();

	let result = if from_end { string.element().clone() + &padding } else { padding + string.element() };

	*string.element_mut() = result;
	string
}

/// Checks whether the string contains the given substring. Optionally restricts the match to only the start and/or end of the string.
#[node_macro::node(
	category("Text", "String", 4, 1),
	keywords(
		"Match String",
		"String Includes",
		"String Starts With",
		"String Ends With",
		"Text Contains",
		"Match Text",
		"Text Includes",
		"Text Starts With",
		"Text Ends With"
	),
	icon("NodeStringContains")
)]
fn string_contains(
	_: impl Ctx,
	/// The string to search within.
	string: Item<String>,
	/// The substring to search for.
	substring: Item<String>,
	/// Only match if the substring appears at the start of the string.
	at_start: Item<bool>,
	/// Only match if the substring appears at the end of the string.
	at_end: Item<bool>,
) -> Item<bool> {
	let (string, attributes) = string.into_parts();
	let substring = substring.element().as_str();
	let (at_start, at_end) = (*at_start.element(), *at_end.element());

	let result = match (at_start, at_end) {
		(true, true) => string.starts_with(substring) && string.ends_with(substring),
		(true, false) => string.starts_with(substring),
		(false, true) => string.ends_with(substring),
		(false, false) => string.contains(substring),
	};

	Item::from_parts(result, attributes)
}

/// Similar to the **String Contains** node, this searches within the input string for the first (or last) occurrence of a substring and returns the index of where that begins, or -1 if not found.
#[node_macro::node(
	category("Text", "String", 4, 4),
	keywords(
		"String Index Of",
		"Text Index Of",
		"Position Within Text",
		"Substring Within Text",
		"Position Within String",
		"Substring Within String",
		"Character Index",
		"Letter Index"
	),
	icon("NodeStringFindIndex")
)]
fn string_find_index(
	_: impl Ctx,
	/// The string to search within.
	string: Item<String>,
	/// The substring to search for.
	substring: Item<String>,
	/// Find the start index of the last occurrence instead of the first.
	from_end: Item<bool>,
) -> Item<f64> {
	let (string, attributes) = string.into_parts();
	let substring = substring.element().as_str();
	let from_end = *from_end.element();

	if substring.is_empty() {
		let result = if from_end { string.graphemes(true).count() as f64 } else { 0. };
		return Item::from_parts(result, attributes);
	}

	let result = if from_end {
		// Search backwards by finding all byte-level matches and taking the last one
		string
			.rmatch_indices(substring)
			.next()
			.map_or(-1., |(byte_index, _)| string[..byte_index].graphemes(true).count() as f64)
	} else {
		string
			.match_indices(substring)
			.next()
			.map_or(-1., |(byte_index, _)| string[..byte_index].graphemes(true).count() as f64)
	};

	Item::from_parts(result, attributes)
}

/// Counts the number of occurrences of a substring within the string.
#[node_macro::node(
	category("Text", "String", 4, 2),
	keywords(
		"Count Occurrences",
		"Number of Substrings",
		"Count Substrings",
		"Text Occurrences",
		"Count Within String",
		"Count Within Text",
		"Times String Occurs",
		"Times Text Occurs"
	),
	icon("NodeStringOccurrences")
)]
fn string_occurrences(
	_: impl Ctx,
	/// The string to search within.
	string: Item<String>,
	/// The substring to count occurrences of.
	substring: Item<String>,
	/// Whether to count overlapping occurrences, using the substring as a sliding window.
	///
	/// For example, "aa" occurs twice in "aaaa" without overlapping but three times with overlapping.
	overlapping: Item<bool>,
) -> Item<f64> {
	let (string, attributes) = string.into_parts();
	let substring = substring.element().as_str();

	if substring.is_empty() {
		return Item::from_parts(0., attributes);
	}

	// NON-OVERLAPPING: Simple linear scan.
	// O(n), where n = string length
	if !*overlapping.element() {
		return Item::from_parts(string.matches(substring).count() as f64, attributes);
	}

	// OVERLAPPING: KMP (Knuth-Morris-Pratt) algorithm.
	// O(n + m), where n = string length, m = substring length

	let pattern: Vec<char> = substring.chars().collect();
	let text: Vec<char> = string.chars().collect();

	// Build the KMP failure function:
	// For each position in the pattern, the length of the longest proper prefix that is also a suffix.
	// This lets us skip ahead on mismatches instead of restarting from scratch.
	let mut failure = vec![0_usize; pattern.len()];
	let mut k = 0;
	for i in 1..pattern.len() {
		while k > 0 && pattern[k] != pattern[i] {
			k = failure[k - 1];
		}

		if pattern[k] == pattern[i] {
			k += 1;
		}

		failure[i] = k;
	}

	// Scan the text, advancing the pattern cursor without ever backtracking in the text
	let mut count: usize = 0;
	let mut pattern_cursor = 0;
	for &text_char in &text {
		while pattern_cursor > 0 && pattern[pattern_cursor] != text_char {
			pattern_cursor = failure[pattern_cursor - 1];
		}

		if pattern[pattern_cursor] == text_char {
			pattern_cursor += 1;
		}

		if pattern_cursor == pattern.len() {
			count += 1;

			// Reset using failure function to allow overlapping matches
			pattern_cursor = failure[pattern_cursor - 1];
		}
	}

	Item::from_parts(count as f64, attributes)
}

/// Converts a string's capitalization style to another of the common upper and lower case patterns, optionally joining words with a chosen separator.
#[node_macro::node(
	category("Text", "String", 2, 1),
	keywords(
		"Set String Case",
		"Title Case",
		"Uppercase",
		"Lowercase",
		"Camel Case",
		"Snake Case",
		"Kebab Case",
		"Sentence Case",
		"Headline Case",
		"Text Capitalization",
		"Text Case"
	),
	icon("NodeStringCapitalization"),
	inspector("string_capitalization_inspector")
)]
fn string_capitalization(
	_: impl Ctx,
	/// The string to have its letter capitalization converted.
	string: Item<String>,
	/// The capitalization style to apply.
	capitalization: Item<StringCapitalization>,
	/// Whether to split the string into words and reconnect with the chosen joiner. When disabled, the existing word structure separators are preserved.
	use_joiner: Item<bool>,
	/// The string placed between each word.
	joiner: Item<String>,
) -> Item<String> {
	let mut string = string;
	let capitalization = *capitalization.element();
	let use_joiner = *use_joiner.element();
	let joiner = joiner.element().clone();
	let input = std::mem::take(string.element_mut());

	// When the joiner is enabled, apply word-level casing and optionally reconnect words with the selected joiner
	let result = if use_joiner {
		match capitalization {
			// Simple case mappings that preserve the string's existing structure
			StringCapitalization::LowerCase => input.to_lowercase(),
			StringCapitalization::UpperCase => input.to_uppercase(),

			// Word-aware capitalizations: split into nonempty words, then rejoin with the joiner
			StringCapitalization::CapitalCase => Converter::new().set_patterns(&[Pattern::RemoveEmpty, Pattern::Capital]).set_delimiter(joiner).convert(&input),
			StringCapitalization::HeadlineCase => {
				// First split into words with convert_case so word boundaries like "AlphaNumeric" are detected consistently with other modes,
				// then apply the titlecase crate for smart capitalization (lowercasing short words like "of", "the", etc.),
				// then rejoin with the custom joiner without mangling the capitalization
				let spaced = Converter::new().set_patterns(&[Pattern::RemoveEmpty, Pattern::Capital]).set_delimiter(" ").convert(input);
				let headline = titlecase::titlecase(&spaced);
				Converter::new()
					.set_boundaries(&[Boundary::Space])
					.set_pattern(Pattern::RemoveEmpty)
					.set_delimiter(joiner)
					.convert(headline)
			}
			StringCapitalization::SentenceCase => Converter::new().set_patterns(&[Pattern::RemoveEmpty, Pattern::Sentence]).set_delimiter(joiner).convert(input),
			StringCapitalization::CamelCase => Converter::new().set_patterns(&[Pattern::RemoveEmpty, Pattern::Camel]).set_delimiter(joiner).convert(input),
		}
	}
	// When the joiner is disabled, apply only character-level casing while preserving the string's existing structure
	else {
		match capitalization {
			StringCapitalization::LowerCase => input.to_lowercase(),
			StringCapitalization::UpperCase => input.to_uppercase(),
			StringCapitalization::CapitalCase => {
				let mut capitalize_next = true;
				input.chars().fold(String::with_capacity(input.len()), |mut result, c| {
					if c.is_whitespace() || c == '_' || c == '-' {
						capitalize_next = true;
						result.push(c);
					} else if capitalize_next {
						capitalize_next = false;
						result.extend(c.to_uppercase());
					} else {
						result.push(c);
					}
					result
				})
			}
			StringCapitalization::HeadlineCase => titlecase::titlecase(&input),
			StringCapitalization::SentenceCase => {
				let mut chars = input.chars();
				match chars.next() {
					Some(first) => first.to_uppercase().to_string() + &chars.as_str().to_lowercase(),
					None => String::new(),
				}
			}
			StringCapitalization::CamelCase => {
				let mut capitalize_next = false;
				input.chars().fold(String::with_capacity(input.len()), |mut result, c| {
					if c.is_whitespace() || c == '_' || c == '-' {
						capitalize_next = true;
						result.push(c);
					} else if capitalize_next {
						capitalize_next = false;
						result.extend(c.to_uppercase());
					} else {
						result.extend(c.to_lowercase());
					}
					result
				})
			}
		}
	};

	*string.element_mut() = result;
	string
}

// TODO: Return i64 instead of f64 once automatic type conversion is implemented for nodes with generic type inputs, so an integer output doesn't wall this count off from the generic math nodes.
// TODO: (Currently automatic type conversion only works for concrete types, via the Graphene preprocessor and not the full Graphene type system.)
/// Counts the number of characters in a string.
#[node_macro::node(
	category("Text", "String", 4, 3),
	keywords("Character Count", "Letter Count", "Number of Characters", "Number of Letters", "Text Length"),
	icon("NodeStringLength")
)]
fn string_length(
	_: impl Ctx,
	/// The text to count. Each character as it appears counts as one, even an emoji or accented letter made of several code points, and spaces and line breaks count too.
	string: Item<String>,
) -> Item<f64> {
	let (string, attributes) = string.into_parts();

	Item::from_parts(string.graphemes(true).count() as f64, attributes)
}

/// Splits a string into a list of substrings based on the specified delimiter. This is the inverse of the **String Join** node.
///
/// For example, splitting "a, b, c" with delimiter ", " produces `["a", "b", "c"]`.
#[node_macro::node(
	category("Text", "String", 3, 1),
	keywords("Text Split", "Explode String", "Explode Text", "Chop String", "Chop Text"),
	icon("NodeStringSplit")
)]
fn string_split(
	_: impl Ctx,
	/// The string to split into substrings.
	string: Item<String>,
	/// The character(s) that separate the substrings. These are not included in the outputs.
	#[default("\\n")]
	delimiter: Item<String>,
	/// Whether to convert escape sequences found in the delimiter into their corresponding characters:
	/// `\n` (newline), `\r` (carriage return), `\t` (tab), `\0` (null), and `\\` (backslash).
	#[default(true)]
	delimiter_escaping: Item<bool>,
) -> List<String> {
	let delimiter = delimiter.element().clone();
	let delimiter = if *delimiter_escaping.element() { unescape_string(delimiter) } else { delimiter };

	string.element().split(&delimiter).map(str::to_string).map(Item::new_from_element).collect()
}

/// Joins a list of strings together with a separator between each pair. This is the inverse of the **String Split** node.
///
/// For example, joining `["a", "b", "c"]` with separator ", " produces "a, b, c".
#[node_macro::node(category("Text", "String", 3, 2), keywords("Fuse Strings", "Fuse Text", "Text Join"), icon("NodeStringJoin"), footprint_invariant)]
fn string_join(
	_: impl Ctx,
	/// The list of strings to join together.
	strings: List<String>,
	/// The text placed between each pair of strings.
	#[default(", ")]
	separator: Item<String>,
	/// Whether to convert escape sequences found in the separator into their corresponding characters:
	/// `\n` (newline), `\r` (carriage return), `\t` (tab), `\0` (null), and `\\` (backslash).
	#[default(true)]
	separator_escaping: Item<bool>,
) -> Item<String> {
	let (separator, separator_escaping) = (separator.into_element(), separator_escaping.into_element());
	let separator = if separator_escaping { unescape_string(separator) } else { separator };

	let joined = strings.iter_element_values().map(|s| s.as_str()).collect::<Vec<_>>().join(&separator);

	Item::new_from_element(joined)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn string_to_vec2_accepts_pairs_and_falls_back_otherwise() {
		let fallback = DVec2::new(-1., -1.);
		let parse = |text: &str| string_to_vec2((), Item::new_from_element(text.to_string()), Item::new_from_element(fallback)).into_element();

		for text in ["3, 4.5", "3 4.5", " 3,4.5 ", "(3, 4.5)", "[3, 4.5]", "3e0,\t4.5"] {
			assert_eq!(parse(text), DVec2::new(3., 4.5), "{text:?} should parse");
		}

		for text in ["", "3", "3, 4, 5", "3, four", "(3, 4.5]"] {
			assert_eq!(parse(text), fallback, "{text:?} should fall back");
		}
	}

	#[test]
	fn string_capitalization_test() {
		use StringCapitalization::*;
		fn run(string: &str, capitalization: StringCapitalization, joiner: Option<&str>) -> String {
			string_capitalization(
				(),
				Item::new_from_element(string.to_string()),
				Item::new_from_element(capitalization),
				Item::new_from_element(joiner.is_some()),
				Item::new_from_element(joiner.map_or_default(|s| s.to_string())),
			)
			.into_element()
		}

		let sample_str = "Alice wAs_BeGinning to_getVery TIRED";

		assert_eq!(run(sample_str, LowerCase, None), "alice was_beginning to_getvery tired");
		assert_eq!(run(sample_str, UpperCase, None), "ALICE WAS_BEGINNING TO_GETVERY TIRED");
		assert_eq!(run(sample_str, CapitalCase, None), "Alice WAs_BeGinning To_GetVery TIRED");
		assert_eq!(run(sample_str, HeadlineCase, None), "Alice wAs_BeGinning to_getVery TIRED");
		assert_eq!(run(sample_str, SentenceCase, None), "Alice was_beginning to_getvery tired");
		assert_eq!(run(sample_str, CamelCase, None), "alice Was_Beginning To_Getvery Tired");

		assert_eq!(run(sample_str, LowerCase, Some(":")), "alice was_beginning to_getvery tired");
		assert_eq!(run(sample_str, UpperCase, Some(":")), "ALICE WAS_BEGINNING TO_GETVERY TIRED");
		assert_eq!(run(sample_str, CapitalCase, Some(":")), "Alice:W:As:Be:Ginning:To:Get:Very:Tired");
		assert_eq!(run(sample_str, HeadlineCase, Some(":")), "Alice:W:as:Be:Ginning:to:Get:Very:Tired");
		assert_eq!(run(sample_str, SentenceCase, Some(":")), "Alice:w:as:be:ginning:to:get:very:tired");
		assert_eq!(run(sample_str, CamelCase, Some(":")), "alice:W:As:Be:Ginning:To:Get:Very:Tired");

		// Repeated, leading, and trailing separators must not add extra joiners or shift which word is cased as the first
		assert_eq!(run("  Chapter I - Down the Rabbit-Hole ", CapitalCase, Some("_")), "Chapter_I_Down_The_Rabbit_Hole");
		assert_eq!(run("  Chapter I - Down the Rabbit-Hole ", HeadlineCase, Some("-")), "Chapter-I-Down-the-Rabbit-Hole");
		assert_eq!(run("  leading words", SentenceCase, Some(" ")), "Leading words");
		assert_eq!(run("__init__", CamelCase, Some("")), "init");
		assert_eq!(run(" ", CapitalCase, Some("_")), "");
	}

	#[test]
	fn format_number_pads_many_decimal_places_and_leaves_nan_alone() {
		let format = |number: f64, decimal_places: i64, fixed_decimals: bool| {
			format_number(
				(),
				Item::new_from_element(number),
				Item::new_from_element(decimal_places),
				Item::new_from_element(".".to_string()),
				Item::new_from_element(fixed_decimals),
				Item::new_from_element(false),
				Item::new_from_element(",".to_string()),
				Item::new_from_element(false),
			)
			.into_element()
		};
		assert_eq!(format(1.5, 70_000, true).len(), "1.".len() + 70_000);
		assert_eq!(format(1.5, 70_000, false), "1.5");
		assert_eq!(format(f64::NAN, 2, true), "NaN");
	}

	#[test]
	fn string_repeat_refuses_results_too_long_to_hold() {
		let repeat = |string: &str, count: i64, separator: &str| {
			string_repeat(
				(),
				Item::new_from_element(string.to_string()),
				Item::new_from_element(count),
				Item::new_from_element(separator.to_string()),
				Item::new_from_element(false),
			)
			.map(Item::into_element)
		};
		assert_eq!(repeat("ab", 3, ", ").unwrap(), "ab, ab, ab");
		assert!(repeat("ab", i64::MAX, "").is_err());
		assert!(repeat("", i64::MAX, ",,").is_err());
		assert_eq!(repeat("", i64::MAX, "").unwrap(), "");
	}
}
