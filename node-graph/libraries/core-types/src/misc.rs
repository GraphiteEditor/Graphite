// TODO(TrueDoctor): Replace this with the more idiomatic approach instead of using `trait Clampable`.

/// A trait for types that can be clamped within a min/max range defined by f64.
pub trait Clampable: Sized {
	/// Clamps the value to be no less than `min`.
	fn clamp_hard_min(self, min: f64) -> Self;
	/// Clamps the value to be no more than `max`.
	fn clamp_hard_max(self, max: f64) -> Self;
}

// Implement for common numeric types
macro_rules! impl_clampable_float {
	($($ty:ty),*) => {
		$(
			impl Clampable for $ty {
				#[inline(always)]
				fn clamp_hard_min(self, min: f64) -> Self {
					self.max(min as $ty)
				}
				#[inline(always)]
				fn clamp_hard_max(self, max: f64) -> Self {
					self.min(max as $ty)
				}
			}
		)*
	};
}
impl_clampable_float!(f32, f64);

macro_rules! impl_clampable_int {
	($($ty:ty),*) => {
		$(
			impl Clampable for $ty {
				#[inline(always)]
				fn clamp_hard_min(self, min: f64) -> Self {
					// Using try_from to handle potential range issues safely, though min should ideally be valid.
					// Consider using a different approach if f64 precision vs integer range is a concern.
					<$ty>::try_from(min.ceil() as i64).ok().map_or(self, |min_val| self.max(min_val))
				}
				#[inline(always)]
				fn clamp_hard_max(self, max: f64) -> Self {
					<$ty>::try_from(max.floor() as i64).ok().map_or(self, |max_val| self.min(max_val))
				}
			}
		)*
	};
}
// Add relevant integer types (adjust as needed)
impl_clampable_int!(u32, u64, i32, i64);

// Implement for DVec2 (component-wise clamping)
use glam::DVec2;
impl Clampable for DVec2 {
	#[inline(always)]
	fn clamp_hard_min(self, min: f64) -> Self {
		self.max(DVec2::splat(min))
	}
	#[inline(always)]
	fn clamp_hard_max(self, max: f64) -> Self {
		self.min(DVec2::splat(max))
	}
}

// Implement for ranked wires (element-wise clamping across the frame)
use crate::list::{Item, List};
impl<T: Clampable> Clampable for Item<T> {
	fn clamp_hard_min(self, min: f64) -> Self {
		let (element, attributes) = self.into_parts();
		Item::from_parts(element.clamp_hard_min(min), attributes)
	}
	fn clamp_hard_max(self, max: f64) -> Self {
		let (element, attributes) = self.into_parts();
		Item::from_parts(element.clamp_hard_max(max), attributes)
	}
}
impl<T: Clampable + Clone> Clampable for List<T> {
	fn clamp_hard_min(self, min: f64) -> Self {
		self.into_iter().map(|item| item.clamp_hard_min(min)).collect()
	}
	fn clamp_hard_max(self, max: f64) -> Self {
		self.into_iter().map(|item| item.clamp_hard_max(max)).collect()
	}
}

/// Parses JSON where NaN or infinity was saved as `null`, which serde_json rejects as a float, by replacing each rejected `null` with `0.0` until it parses.
#[cfg(feature = "serde")]
pub fn deserialize_replacing_null_floats_with_zero<T: serde::de::DeserializeOwned>(serialized_content: &str) -> serde_json::Result<T> {
	let mut content = std::borrow::Cow::Borrowed(serialized_content);

	// O(n) reparse per replaced `null`, which only happens for content that would otherwise fail to load
	loop {
		let error = match serde_json::from_str(&content) {
			Ok(value) => return Ok(value),
			Err(error) => error,
		};

		// serde_json reports the position just past the `null` it read in place of a float
		if !error.to_string().starts_with("invalid type: null, expected f") {
			return Err(error);
		}
		let Some(preceding_lines) = error.line().checked_sub(1) else { return Err(error) };
		let line_start = content.split_inclusive('\n').take(preceding_lines).map(str::len).sum::<usize>();
		let null_end = line_start + error.column();
		let Some(null_start) = null_end.checked_sub("null".len()).filter(|&start| content.get(start..null_end) == Some("null")) else {
			return Err(error);
		};

		log::warn!("Loading a `null` in place of a number as 0 (line {}, column {})", error.line(), error.column());
		content.to_mut().replace_range(null_start..null_end, "0.0");
	}
}

/// Like [`deserialize_replacing_null_floats_with_zero`], for an already parsed value, which carries no error positions until it's reparsed from text.
/// A value stored in several shapes tries each with this in turn, since trying them together (as an untagged enum does) reports no position either.
#[cfg(feature = "serde")]
pub fn deserialize_value_replacing_null_floats_with_zero<T: serde::de::DeserializeOwned>(value: &serde_json::Value) -> serde_json::Result<T> {
	T::deserialize(value).or_else(|_| deserialize_replacing_null_floats_with_zero(&value.to_string()))
}

#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
struct LegacyTable<T> {
	#[serde(alias = "instances", alias = "instance")]
	element: Vec<T>,
}

// TODO: Eventually remove this document upgrade code
pub fn migrate_to_color<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<crate::color::Color, D::Error> {
	use crate::color::Color;
	use serde::Deserialize;
	use serde::de::Error;

	#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
	#[cfg_attr(feature = "serde", serde(untagged))]
	enum ColorFormat {
		OptionalColor(Option<Color>),
		List(LegacyTable<Color>),
	}

	let value = serde_json::Value::deserialize(deserializer)?;
	let format = ColorFormat::deserialize(&value).or_else(|error| {
		deserialize_value_replacing_null_floats_with_zero(&value)
			.map(ColorFormat::OptionalColor)
			.or_else(|_| deserialize_value_replacing_null_floats_with_zero(&value).map(ColorFormat::List))
			.map_err(|_| error)
	});

	Ok(match format.map_err(D::Error::custom)? {
		ColorFormat::OptionalColor(color) => color.unwrap_or(Color::TRANSPARENT),
		ColorFormat::List(list) => list.element.into_iter().next().unwrap_or(Color::TRANSPARENT),
	})
}

// TODO: Eventually remove this document upgrade code
pub fn migrate_to_numbers<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<f64>, D::Error> {
	use serde::Deserialize;
	use serde::de::Error;

	#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
	#[cfg_attr(feature = "serde", serde(untagged))]
	enum NumbersFormat {
		Array(Vec<f64>),
		List(LegacyTable<f64>),
		/// The removed `Footprint` value, stored only by 'Rasterize', for its upgrade to split back into its transform's six numbers then its resolution's two.
		Footprint {
			transform: [Option<f64>; 6],
			resolution: [f64; 2],
		},
	}

	let value = serde_json::Value::deserialize(deserializer)?;
	let format = NumbersFormat::deserialize(&value).or_else(|error| {
		deserialize_value_replacing_null_floats_with_zero(&value)
			.map(NumbersFormat::Array)
			.or_else(|_| deserialize_value_replacing_null_floats_with_zero(&value).map(NumbersFormat::List))
			.map_err(|_| error)
	});

	Ok(match format.map_err(D::Error::custom)? {
		NumbersFormat::Array(values) => values,
		NumbersFormat::List(list) => list.element,
		// A `null` saved in place of a NaN or infinite number loads as 0, like elsewhere
		NumbersFormat::Footprint { transform, resolution } => transform.into_iter().map(Option::unwrap_or_default).chain(resolution).collect(),
	})
}

// TODO: Eventually remove this document upgrade code
/// Reads an integer stored by the retired unsigned variants, whose upper range reached past [`i64::MAX`] and saturates there.
pub fn migrate_to_i64<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
	use serde::Deserialize;

	#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
	#[cfg_attr(feature = "serde", serde(untagged))]
	enum IntegerFormat {
		Signed(i64),
		Unsigned(u64),
	}

	Ok(match IntegerFormat::deserialize(deserializer)? {
		IntegerFormat::Signed(value) => value,
		IntegerFormat::Unsigned(value) => i64::try_from(value).unwrap_or(i64::MAX),
	})
}

/// Parses a number from text, reading infinity as `∞` (optionally signed) as well as the `inf` and `infinity` spellings.
pub fn parse_f64(text: &str) -> Option<f64> {
	let (negative, unsigned) = match text.strip_prefix('-') {
		Some(rest) => (true, rest),
		None => (false, text.strip_prefix('+').unwrap_or(text)),
	};
	if unsigned == "∞" {
		return Some(if negative { f64::NEG_INFINITY } else { f64::INFINITY });
	}

	text.parse().ok()
}

/// Writes a number as text, spelling infinity `∞` as the math expression language does rather than Rust's `inf`.
pub fn format_f64(value: f64) -> String {
	if value.is_infinite() {
		return if value < 0. { "-∞" } else { "∞" }.to_string();
	}
	value.to_string()
}

/// Parses a comma or space separated list of numbers, skipping any pieces that fail to parse.
pub fn parse_f64_list(text: &str) -> Vec<f64> {
	text.split([',', ' ']).filter(|piece| !piece.is_empty()).filter_map(parse_f64).collect()
}

/// Parse a CSS color string (named color, hex, `rgb(...)`, `hsl(...)`, etc.) into a linear-light [`Color`] using the `color` crate's CSS Color 4 parser.
/// Tries the input as-is first (catches CSS named colors like `red`, `rgb(...)`, and well-formed hex like `#abcdef`), then falls back to treating the input as bare hex with length-based expansion to a CSS-parseable form:
/// - 1 char `f` → `#fff` (CSS 3-char shorthand)
/// - 2 char `ab` → `#ababab` (repeated to 6 chars)
/// - 4 char `abcd` → `#00abcd` (left-padded with `00`)
/// - 5 char `abcde` → `#0abcde` (left-padded with `0`)
/// - 3, 6, 8 char inputs are passed through with a `#` prefix.
pub fn parse_css_color(input: &str) -> Option<crate::Color> {
	let trimmed = input.trim();

	let parsed = color::parse_color(trimmed).ok().or_else(|| {
		let bare = trimmed.strip_prefix('#').unwrap_or(trimmed);
		if bare.is_empty() || !bare.chars().all(|c| c.is_ascii_hexdigit()) {
			return None;
		}
		let expanded = match bare.len() {
			1 => bare.repeat(3),
			2 => bare.repeat(3),
			4 => format!("00{bare}"),
			5 => format!("0{bare}"),
			_ => bare.to_string(),
		};
		let candidate = format!("#{expanded}");
		// Avoid retrying the exact same string we just failed to parse.
		(candidate != trimmed).then(|| color::parse_color(&candidate).ok()).flatten()
	})?;

	let srgb: color::AlphaColor<color::Srgb> = parsed.to_alpha_color();
	let [red, green, blue, alpha] = srgb.components;
	// Reject out-of-gamut values that `color::parse_color` accepts for newer CSS syntax (e.g., `rgb(300 -50 200)`).
	let in_gamut = alpha <= 1. && ![red, green, blue, alpha].iter().any(|c| c.is_sign_negative() || !c.is_finite());
	in_gamut.then(|| crate::Color::from_gamma_srgb_channels(red, green, blue, alpha))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parse_f64_reads_every_infinity_spelling() {
		for text in ["∞", "+∞", "inf", "infinity"] {
			assert_eq!(parse_f64(text), Some(f64::INFINITY), "`{text}`");
		}
		for text in ["-∞", "-inf", "-infinity"] {
			assert_eq!(parse_f64(text), Some(f64::NEG_INFINITY), "`{text}`");
		}
		assert_eq!(parse_f64("-2.5"), Some(-2.5));
		assert_eq!(parse_f64("∞∞"), None);
	}

	#[test]
	fn format_f64_spells_infinity_as_the_symbol_and_round_trips() {
		assert_eq!(format_f64(f64::INFINITY), "∞");
		assert_eq!(format_f64(f64::NEG_INFINITY), "-∞");
		assert_eq!(format_f64(2.5), "2.5");
		for value in [f64::INFINITY, f64::NEG_INFINITY, 2.5, -0.1] {
			assert_eq!(parse_f64(&format_f64(value)), Some(value));
		}
	}
}
