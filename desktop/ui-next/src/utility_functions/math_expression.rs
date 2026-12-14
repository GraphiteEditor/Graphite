#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MathStyle {
	Italic,
	Bold,
}

struct Alphabet {
	style: MathStyle,
	first: u32,
	last: u32,
	glyphs: u32,
}

const ALPHABETS: [Alphabet; 8] = [
	Alphabet {
		style: MathStyle::Italic,
		first: 0x41,
		last: 0x5a,
		glyphs: 0x1d434,
	},
	Alphabet {
		style: MathStyle::Italic,
		first: 0x61,
		last: 0x7a,
		glyphs: 0x1d44e,
	},
	Alphabet {
		style: MathStyle::Italic,
		first: 0x391,
		last: 0x3a9,
		glyphs: 0x1d6e2,
	},
	Alphabet {
		style: MathStyle::Italic,
		first: 0x3b1,
		last: 0x3c9,
		glyphs: 0x1d6fc,
	},
	Alphabet {
		style: MathStyle::Bold,
		first: 0x41,
		last: 0x5a,
		glyphs: 0x1d400,
	},
	Alphabet {
		style: MathStyle::Bold,
		first: 0x61,
		last: 0x7a,
		glyphs: 0x1d41a,
	},
	Alphabet {
		style: MathStyle::Bold,
		first: 0x391,
		last: 0x3a9,
		glyphs: 0x1d6a8,
	},
	Alphabet {
		style: MathStyle::Bold,
		first: 0x3b1,
		last: 0x3c9,
		glyphs: 0x1d6c2,
	},
];
const ITALIC_H: char = '\u{210e}';
const UNASSIGNED_CAPITAL: u32 = 0x3a2;
const CAPITAL_THETA_SYMBOL: char = 'ϴ';

const OPERATOR_GLYPHS: [(char, char); 3] = [('-', '−'), ('*', '⋅'), ('/', '∕')];

const PASTED_SPELLINGS: [(char, &str); 6] = [('×', "*"), ('·', "*"), ('÷', "/"), ('²', "^2"), ('³', "^3"), ('\r', "")];

pub(crate) fn math_glyph(character: char, style: MathStyle) -> char {
	if style == MathStyle::Italic && character == 'h' {
		return ITALIC_H;
	}

	let letter = if character == CAPITAL_THETA_SYMBOL { UNASSIGNED_CAPITAL } else { character as u32 };
	ALPHABETS
		.iter()
		.find(|alphabet| alphabet.style == style && (alphabet.first..=alphabet.last).contains(&letter))
		.and_then(|alphabet| char::from_u32(alphabet.glyphs + letter - alphabet.first))
		.unwrap_or(character)
}

pub(crate) fn operator_glyph(character: char) -> char {
	OPERATOR_GLYPHS.iter().find(|(operator, _)| *operator == character).map_or(character, |(_, glyph)| *glyph)
}

fn from_math_glyph(character: char) -> char {
	if character == ITALIC_H {
		return 'h';
	}
	if let Some((operator, _)) = OPERATOR_GLYPHS.iter().find(|(_, glyph)| *glyph == character) {
		return *operator;
	}

	let code = character as u32;
	let Some(alphabet) = ALPHABETS.iter().find(|alphabet| (alphabet.glyphs..=alphabet.glyphs + alphabet.last - alphabet.first).contains(&code)) else {
		return character;
	};
	let letter = alphabet.first + code - alphabet.glyphs;
	if letter == UNASSIGNED_CAPITAL {
		CAPITAL_THETA_SYMBOL
	} else {
		char::from_u32(letter).unwrap_or(character)
	}
}

pub(crate) fn from_math_glyphs(display: &str) -> String {
	let mut typed = String::with_capacity(display.len());
	for character in display.chars() {
		match PASTED_SPELLINGS.iter().find(|(symbol, _)| *symbol == character) {
			Some((_, spelling)) => typed.push_str(spelling),
			None => typed.push(from_math_glyph(character)),
		}
	}
	typed
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn letters_take_their_math_alphabet_glyphs() {
		assert_eq!(math_glyph('x', MathStyle::Italic), '𝑥');
		assert_eq!(math_glyph('A', MathStyle::Italic), '𝐴');
		assert_eq!(math_glyph('h', MathStyle::Italic), 'ℎ', "the italic h is Planck's constant");
		assert_eq!(math_glyph('h', MathStyle::Bold), '𝐡');
		assert_eq!(math_glyph('M', MathStyle::Bold), '𝐌');
		assert_eq!(math_glyph('θ', MathStyle::Italic), '𝜃');
		assert_eq!(math_glyph('Ω', MathStyle::Bold), '𝛀');
		assert_eq!(math_glyph('ϴ', MathStyle::Italic), '𝛳', "the capital theta symbol fills the unassigned capital's slot");
		assert_eq!(math_glyph('ϴ', MathStyle::Bold), '𝚹');

		assert_eq!(math_glyph('π', MathStyle::Italic), '𝜋');
		assert_eq!(math_glyph('\u{3a2}', MathStyle::Italic), '𝛳', "the unassigned capital's own slot is the theta symbol's");

		for character in ['1', '+', '_', ' ', 'é', 'ϵ', '∞'] {
			assert_eq!(math_glyph(character, MathStyle::Italic), character);
			assert_eq!(math_glyph(character, MathStyle::Bold), character);
		}
	}

	#[test]
	fn operators_take_their_typeset_glyphs() {
		assert_eq!(operator_glyph('-'), '−');
		assert_eq!(operator_glyph('*'), '⋅');
		assert_eq!(operator_glyph('/'), '∕');
		assert_eq!(operator_glyph('+'), '+');
		assert_eq!(operator_glyph('^'), '^');
	}

	#[test]
	fn glyphs_read_back_as_what_was_typed() {
		let typed = "x^2 - 3*y/h + sin(θ) * ϴ + A";
		let display: String = typed
			.chars()
			.map(|character| match character {
				'x' | 'y' | 'h' | 'θ' | 'ϴ' => math_glyph(character, MathStyle::Italic),
				'A' => math_glyph(character, MathStyle::Bold),
				_ => operator_glyph(character),
			})
			.collect();
		assert_ne!(display, typed);
		assert_eq!(from_math_glyphs(&display), typed);

		for alphabet in &ALPHABETS {
			for letter in alphabet.first..=alphabet.last {
				let typed = if letter == UNASSIGNED_CAPITAL { CAPITAL_THETA_SYMBOL } else { char::from_u32(letter).unwrap() };
				let glyph = math_glyph(typed, alphabet.style);
				assert_eq!(from_math_glyphs(&glyph.to_string()), typed.to_string(), "{glyph}");
			}
		}
	}

	#[test]
	fn pasted_symbols_read_as_what_is_typed_for_them() {
		assert_eq!(from_math_glyphs("2×3·4÷5"), "2*3*4/5");
		assert_eq!(from_math_glyphs("x²+y³"), "x^2+y^3");
		assert_eq!(from_math_glyphs("1\r\n2"), "1\n2");
		assert_eq!(from_math_glyphs("π + é"), "π + é");
		assert_eq!(from_math_glyphs(""), "");
	}
}
