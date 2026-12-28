use std::cmp::Ordering;

const MAX_EXPONENT: i64 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Decimal {
	units: Units,
	places: i64,
	exponent: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DigitPart {
	#[default]
	Mantissa,
	Exponent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Digit {
	pub part: DigitPart,
	pub place: i64,
}

impl Digit {
	fn mantissa(place: i64) -> Self {
		Self { part: DigitPart::Mantissa, place }
	}
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Units {
	negative: bool,
	digits: Vec<u8>,
}

impl Units {
	fn new(negative: bool, digits: Vec<u8>) -> Self {
		let leading_zeros = digits.iter().take_while(|digit| **digit == 0).count();
		let digits = digits[leading_zeros..].to_vec();
		Self {
			negative: negative && !digits.is_empty(),
			digits,
		}
	}

	fn from_count(count: i64) -> Self {
		let digits = count.unsigned_abs().to_string().bytes().map(|digit| digit - b'0').collect();
		Self::new(count < 0, digits)
	}

	fn is_zero(&self) -> bool {
		self.digits.is_empty()
	}

	fn magnitude_text(&self) -> String {
		if self.is_zero() {
			return "0".to_string();
		}
		self.digits.iter().map(|digit| char::from(b'0' + digit)).collect()
	}

	fn times_power_of_ten(&self, power: i64) -> Self {
		let mut digits = self.digits.clone();
		if !self.is_zero() {
			digits.resize(digits.len() + power.max(0) as usize, 0);
		}
		Self { negative: self.negative, digits }
	}

	fn compare_magnitude(&self, other: &Self) -> Ordering {
		self.digits.len().cmp(&other.digits.len()).then_with(|| self.digits.cmp(&other.digits))
	}

	fn compare(&self, other: &Self) -> Ordering {
		match (self.negative, other.negative) {
			(false, true) => Ordering::Greater,
			(true, false) => Ordering::Less,
			(false, false) => self.compare_magnitude(other),
			(true, true) => other.compare_magnitude(self),
		}
	}

	fn plus(&self, other: &Self) -> Self {
		if self.negative == other.negative {
			return Self::new(self.negative, add_magnitudes(&self.digits, &other.digits));
		}
		match self.compare_magnitude(other) {
			Ordering::Less => Self::new(other.negative, subtract_magnitudes(&other.digits, &self.digits)),
			_ => Self::new(self.negative, subtract_magnitudes(&self.digits, &other.digits)),
		}
	}
}

fn add_magnitudes(left: &[u8], right: &[u8]) -> Vec<u8> {
	let mut sum = Vec::with_capacity(left.len().max(right.len()) + 1);
	let mut carry = 0;
	let mut left = left.iter().rev();
	let mut right = right.iter().rev();
	loop {
		let (first, second) = (left.next(), right.next());
		if first.is_none() && second.is_none() && carry == 0 {
			break;
		}
		let total = first.copied().unwrap_or(0) + second.copied().unwrap_or(0) + carry;
		sum.push(total % 10);
		carry = total / 10;
	}
	sum.reverse();
	sum
}

fn subtract_magnitudes(left: &[u8], right: &[u8]) -> Vec<u8> {
	let mut difference = Vec::with_capacity(left.len());
	let mut borrow = 0;
	let mut right = right.iter().rev();
	for digit in left.iter().rev() {
		let taken = right.next().copied().unwrap_or(0) + borrow;
		borrow = u8::from(*digit < taken);
		difference.push(digit + borrow * 10 - taken);
	}
	difference.reverse();
	difference
}

pub(crate) fn parse_decimal(text: &str) -> Option<Decimal> {
	let text = text.trim();
	let (negative, rest) = match text.as_bytes().first() {
		Some(b'-') => (true, &text[1..]),
		Some(b'+') => (false, &text[1..]),
		_ => (false, text),
	};

	let (mantissa, written_exponent) = match rest.find(['e', 'E']) {
		Some(at) => (&rest[..at], Some(&rest[at + 1..])),
		None => (rest, None),
	};
	let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
	if whole.is_empty() && fraction.is_empty() {
		return None;
	}
	if !whole.bytes().chain(fraction.bytes()).all(|byte| byte.is_ascii_digit()) {
		return None;
	}

	let exponent = match written_exponent {
		Some(written) => Some(written.parse::<i64>().ok().filter(|exponent| (-MAX_EXPONENT..=MAX_EXPONENT).contains(exponent))?),
		None => None,
	};

	let digits = whole.bytes().chain(fraction.bytes()).map(|byte| byte - b'0').collect();
	Some(Decimal {
		units: Units::new(negative, digits),
		places: fraction.len() as i64,
		exponent,
	})
}

pub(crate) fn format_decimal(decimal: &Decimal) -> String {
	let magnitude = decimal.units.magnitude_text();
	let places = decimal.places as usize;
	let digits = format!("{magnitude:0>width$}", width = places + 1);
	let (whole, fraction) = digits.split_at(digits.len() - places);
	let sign = if decimal.units.negative { "-" } else { "" };
	let point = if places > 0 { "." } else { "" };
	let exponent = decimal.exponent.map_or(String::new(), |exponent| format!("e{exponent}"));
	format!("{sign}{whole}{point}{fraction}{exponent}")
}

pub(crate) fn step_digit(decimal: &Decimal, digit: Digit, count: i64) -> Decimal {
	if digit.part == DigitPart::Exponent {
		let Some(exponent) = decimal.exponent else { return decimal.clone() };
		return Decimal {
			exponent: Some(exponent + count * 10_i64.pow(digit.place.max(0) as u32)),
			..decimal.clone()
		};
	}

	let extended = extended_to(decimal, digit.place);
	let step = Units::from_count(count).times_power_of_ten(digit.place - lowest_place(&extended));
	normalized(Decimal {
		units: extended.units.plus(&step),
		..extended
	})
}

pub(crate) fn round_decimal(decimal: &Decimal, place: i64) -> Decimal {
	let dropped = place - lowest_place(decimal);
	if dropped <= 0 {
		return decimal.clone();
	}

	let half = Units::new(false, vec![5]).times_power_of_ten(dropped - 1);
	let magnitude = Units::new(false, decimal.units.digits.clone()).plus(&half);
	let kept = magnitude.digits.len().saturating_sub(dropped as usize);
	let rounded = Units::new(decimal.units.negative, magnitude.digits[..kept].to_vec());

	let places = (decimal.places - dropped).max(0);
	normalized(Decimal {
		units: rounded.times_power_of_ten(dropped - (decimal.places - places)),
		places,
		exponent: decimal.exponent,
	})
}

pub(crate) fn compare_decimal(a: &Decimal, b: &Decimal) -> Ordering {
	let lowest = lowest_place(a).min(lowest_place(b));
	let left = a.units.times_power_of_ten(lowest_place(a) - lowest);
	let right = b.units.times_power_of_ten(lowest_place(b) - lowest);
	left.compare(&right)
}

pub(crate) fn default_digit(decimal: &Decimal) -> Digit {
	let offset = decimal.exponent.unwrap_or(0);
	let places = decimal.places;
	if decimal.units.is_zero() {
		return Digit::mantissa(offset - places);
	}

	if places == 0 {
		let trailing_zeros = decimal.units.digits.iter().rev().take_while(|digit| **digit == 0).count() as i64;
		return Digit::mantissa(offset + trailing_zeros);
	}

	let leading = decimal.units.digits.len() as i64 - 1 - places;
	Digit::mantissa(offset + (leading - 2).max(-places))
}

pub(crate) fn clamped_digit(text: &str, digit: Digit) -> Digit {
	let Some(decimal) = parse_decimal(text) else { return digit };
	if digit_index(text, digit).is_some() {
		return digit;
	}

	written_digits(text)
		.into_iter()
		.filter(|candidate| candidate.part == digit.part)
		.min_by_key(|candidate| (candidate.place - digit.place).abs())
		.unwrap_or_else(|| default_digit(&decimal))
}

pub(crate) fn written_digits(text: &str) -> Vec<Digit> {
	(0..text.len()).filter_map(|index| digit_at(text, index)).collect()
}

pub(crate) fn digit_at(text: &str, index: usize) -> Option<Digit> {
	let decimal = parse_decimal(text)?;
	if !text.as_bytes().get(index)?.is_ascii_digit() {
		return None;
	}

	let (mantissa_end, point) = layout(text);
	if index > mantissa_end {
		return Some(Digit {
			part: DigitPart::Exponent,
			place: (text.len() - 1 - index) as i64,
		});
	}
	let index = index as i64;
	let point = point as i64;
	Some(Digit::mantissa(decimal.exponent.unwrap_or(0) + if index < point { point - index - 1 } else { point - index }))
}

pub(crate) fn digit_index(text: &str, digit: Digit) -> Option<usize> {
	let decimal = parse_decimal(text)?;

	let (mantissa_end, point) = layout(text);
	let index = match digit.part {
		DigitPart::Exponent => text.len() as i64 - 1 - digit.place,
		DigitPart::Mantissa => {
			let relative = digit.place - decimal.exponent.unwrap_or(0);
			if relative >= 0 { point as i64 - relative - 1 } else { point as i64 - relative }
		}
	};
	let index = usize::try_from(index).ok()?;

	let in_part = if digit.part == DigitPart::Mantissa { index < mantissa_end } else { index > mantissa_end };
	(in_part && text.as_bytes().get(index)?.is_ascii_digit()).then_some(index)
}

fn layout(text: &str) -> (usize, usize) {
	let mantissa_end = text.find(['e', 'E']).unwrap_or(text.len());
	let point = match text.find('.') {
		Some(point) if point <= mantissa_end => point,
		_ => mantissa_end,
	};
	(mantissa_end, point)
}

fn lowest_place(decimal: &Decimal) -> i64 {
	decimal.exponent.unwrap_or(0) - decimal.places
}

fn extended_to(decimal: &Decimal, place: i64) -> Decimal {
	let extra = lowest_place(decimal) - place;
	if extra <= 0 {
		return decimal.clone();
	}

	Decimal {
		units: decimal.units.times_power_of_ten(extra),
		places: decimal.places + extra,
		exponent: decimal.exponent,
	}
}

fn normalized(decimal: Decimal) -> Decimal {
	let Some(exponent) = decimal.exponent else { return decimal };
	if decimal.units.is_zero() {
		return decimal;
	}

	let shift = decimal.units.digits.len() as i64 - 1 - decimal.places;
	Decimal {
		places: decimal.places + shift,
		exponent: Some(exponent + shift),
		..decimal
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn parse(text: &str) -> Decimal {
		parse_decimal(text).unwrap()
	}

	#[test]
	fn parses_only_numbers() {
		for text in ["", ".", "e5", "1e", "1.2.3", "abc", "1e99999", "1e-9223372036854775808", "--1"] {
			assert_eq!(parse_decimal(text), None, "{text}");
		}
		for (text, written) in [
			("1", "1"),
			(".5", "0.5"),
			("5.", "5"),
			("+2.50", "2.50"),
			("-0.0", "0.0"),
			("1E3", "1e3"),
			("1.5e-3", "1.5e-3"),
			(" 7 ", "7"),
		] {
			assert_eq!(format_decimal(&parse(text)), written, "{text}");
		}
	}

	#[test]
	fn steps_digits() {
		for (text, digit, count, stepped) in [
			("-2.50", Digit::mantissa(-2), 1, "-2.49"),
			("9.99", Digit::mantissa(-2), 1, "10.00"),
			("1", Digit::mantissa(-2), 1, "1.01"),
			("0.5", Digit::mantissa(0), -1, "-0.5"),
			("100", Digit::mantissa(2), -1, "0"),
			("9.99e-8", Digit::mantissa(-10), 1, "1.000e-7"),
			("1.5e3", Digit { part: DigitPart::Exponent, place: 0 }, 2, "1.5e5"),
			("123456789012345678901234567890123456789012", Digit::mantissa(0), 1, "123456789012345678901234567890123456789013"),
		] {
			assert_eq!(format_decimal(&step_digit(&parse(text), digit, count)), stepped, "{text}");
		}
	}

	#[test]
	fn rounds_at_places() {
		for (text, place, rounded) in [("2.55", -1, "2.6"), ("-2.55", -1, "-2.6"), ("149", 2, "100"), ("1.5", 0, "2"), ("9.96", -1, "10.0"), ("2.5", -1, "2.5")] {
			assert_eq!(format_decimal(&round_decimal(&parse(text), place)), rounded, "{text}");
		}
	}

	#[test]
	fn compares_by_value() {
		assert_eq!(compare_decimal(&parse("1e3"), &parse("1000.0")), Ordering::Equal);
		assert_eq!(compare_decimal(&parse("-1"), &parse("0.5")), Ordering::Less);
		assert_eq!(compare_decimal(&parse("-1"), &parse("-2")), Ordering::Greater);
		assert_eq!(compare_decimal(&parse("1e-3"), &parse("0")), Ordering::Greater);
	}

	#[test]
	fn finds_digits() {
		assert_eq!(digit_at("-2.50", 1), Some(Digit::mantissa(0)));
		assert_eq!(digit_at("-2.50", 2), None);
		assert_eq!(digit_at("-2.50", 3), Some(Digit::mantissa(-1)));
		assert_eq!(digit_at("1.5e-3", 5), Some(Digit { part: DigitPart::Exponent, place: 0 }));
		assert_eq!(digit_at("1.5e3", 0), Some(Digit::mantissa(3)));
		assert_eq!(digit_index("-2.50", Digit::mantissa(-2)), Some(4));
		assert_eq!(digit_index("-2.50", Digit::mantissa(1)), None);
		assert_eq!(digit_index("1.5e3", Digit::mantissa(2)), Some(2));
		assert_eq!(digit_index("1.5e3", Digit { part: DigitPart::Exponent, place: 0 }), Some(4));
	}

	#[test]
	fn defaults_and_clamps_digits() {
		assert_eq!(default_digit(&parse("1200")), Digit::mantissa(2));
		assert_eq!(default_digit(&parse("3.14159")), Digit::mantissa(-2));
		assert_eq!(default_digit(&parse("0.5")), Digit::mantissa(-1));
		assert_eq!(default_digit(&parse("0")), Digit::mantissa(0));
		assert_eq!(clamped_digit("2.50", Digit::mantissa(-5)), Digit::mantissa(-2));
		assert_eq!(clamped_digit("2.50", Digit::mantissa(4)), Digit::mantissa(0));
		assert_eq!(clamped_digit("2.50", Digit { part: DigitPart::Exponent, place: 0 }), Digit::mantissa(-2));
	}
}
