pub(super) fn units(text: &str) -> usize {
	text.chars().map(char::len_utf16).sum()
}

pub(super) fn byte_at(text: &str, unit: usize) -> usize {
	let mut count = 0;
	for (byte, character) in text.char_indices() {
		if count + character.len_utf16() > unit {
			return byte;
		}
		count += character.len_utf16();
	}
	text.len()
}

pub(super) fn slice(text: &str, from: usize, to: usize) -> &str {
	&text[byte_at(text, from)..byte_at(text, to.max(from))]
}

pub(super) fn char_index(text: &str, unit: usize) -> usize {
	text[..byte_at(text, unit)].chars().count()
}

pub(super) fn unit_of_char(text: &str, index: usize) -> usize {
	text.chars().take(index).map(char::len_utf16).sum()
}

pub(super) fn char_at(text: &str, unit: usize) -> Option<char> {
	text.get(byte_at(text, unit)..)?.chars().next()
}

pub(super) fn line_edge(text: &str, caret: usize, backward: bool) -> usize {
	let byte = byte_at(text, caret);
	if backward {
		text[..byte].rfind('\n').map_or(0, |newline| units(&text[..=newline]))
	} else {
		text[byte..].find('\n').map_or(units(text), |newline| units(&text[..byte + newline]))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn indices_count_utf16_code_units() {
		let text = "𝑥+π";
		assert_eq!(units(text), 4);
		assert_eq!(byte_at(text, 2), 4);
		assert_eq!(byte_at(text, 1), 0, "the middle of a pair is the start of its character");
		assert_eq!(slice(text, 2, 4), "+π");
		assert_eq!(char_index(text, 3), 2);
		assert_eq!(unit_of_char(text, 2), 3);
		assert_eq!(char_at(text, 2), Some('+'));
		assert_eq!(char_at(text, 4), None);
	}

	#[test]
	fn line_edges_count_utf16_code_units() {
		let text = "𝑥\nab\nc";
		assert_eq!((line_edge(text, 4, true), line_edge(text, 4, false)), (3, 5));
		assert_eq!((line_edge(text, 2, true), line_edge(text, 2, false)), (0, 2));
		assert_eq!((line_edge(text, 7, true), line_edge(text, 7, false)), (6, 7));
	}
}
