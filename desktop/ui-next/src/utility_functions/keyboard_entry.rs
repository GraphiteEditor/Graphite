use graphite_desktop_ui_types::Modifiers;
use graphite_editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
use winit::keyboard::{Key, KeyCode, NamedKey};

const US_SYMBOLS: [(KeyCode, [char; 2]); 21] = [
	(KeyCode::Digit0, ['0', ')']),
	(KeyCode::Digit1, ['1', '!']),
	(KeyCode::Digit2, ['2', '@']),
	(KeyCode::Digit3, ['3', '#']),
	(KeyCode::Digit4, ['4', '$']),
	(KeyCode::Digit5, ['5', '%']),
	(KeyCode::Digit6, ['6', '^']),
	(KeyCode::Digit7, ['7', '&']),
	(KeyCode::Digit8, ['8', '*']),
	(KeyCode::Digit9, ['9', '(']),
	(KeyCode::Backquote, ['`', '~']),
	(KeyCode::Backslash, ['\\', '|']),
	(KeyCode::BracketLeft, ['[', '{']),
	(KeyCode::BracketRight, [']', '}']),
	(KeyCode::Comma, [',', '<']),
	(KeyCode::Equal, ['=', '+']),
	(KeyCode::Minus, ['-', '_']),
	(KeyCode::Period, ['.', '>']),
	(KeyCode::Quote, ['\'', '"']),
	(KeyCode::Semicolon, [';', ':']),
	(KeyCode::Slash, ['/', '?']),
];

pub(crate) fn modifier_keys(modifiers: &Modifiers) -> ModifierKeys {
	let mut keys = ModifierKeys::empty();
	keys.set(ModifierKeys::SHIFT, modifiers.shift);
	keys.set(ModifierKeys::ALT, modifiers.alt);
	keys.set(ModifierKeys::CONTROL, modifiers.control);
	keys.set(ModifierKeys::META_OR_COMMAND, modifiers.meta);
	keys
}

pub(crate) fn localized_scan_code(code: KeyCode, key: &Key) -> String {
	let name = code.to_string();
	if code == KeyCode::AltRight {
		return if *key == NamedKey::Alt { name } else { "AltGraph".into() };
	}
	let Key::Character(text) = key else { return name };
	let mut characters = text.chars();
	let (Some(character), None) = (characters.next(), characters.next()) else { return name };
	if name.strip_prefix("Key").is_some_and(|letter| letter.len() == 1) {
		let mut upper = character.to_uppercase();
		return match (upper.next(), upper.next()) {
			(Some(letter @ 'A'..='Z'), None) => format!("Key{letter}"),
			_ => name,
		};
	}
	let writing_system = US_SYMBOLS.iter().any(|(us, _)| *us == code) || matches!(code, KeyCode::IntlBackslash | KeyCode::IntlRo | KeyCode::IntlYen);
	if !writing_system || name.starts_with("Digit") || character.is_ascii_alphanumeric() {
		return name;
	}
	US_SYMBOLS.iter().find(|(_, symbols)| symbols.contains(&character)).map_or(name, |(us, _)| us.to_string())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn scan_code(code: KeyCode, character: &str) -> String {
		localized_scan_code(code, &Key::Character(character.into()))
	}

	#[test]
	fn writing_system_keys_take_the_layouts_character() {
		assert_eq!(scan_code(KeyCode::KeyY, "z"), "KeyZ");
		assert_eq!(scan_code(KeyCode::KeyQ, "A"), "KeyA");
		assert_eq!(scan_code(KeyCode::KeyA, "ф"), "KeyA");
		assert_eq!(scan_code(KeyCode::Slash, "-"), "Minus");
		assert_eq!(scan_code(KeyCode::Slash, "!"), "Digit1");
		assert_eq!(scan_code(KeyCode::Digit1, "&"), "Digit1");
	}

	#[test]
	fn other_keys_keep_their_code() {
		assert_eq!(localized_scan_code(KeyCode::AltRight, &Key::Named(NamedKey::AltGraph)), "AltGraph");
		assert_eq!(localized_scan_code(KeyCode::AltRight, &Key::Named(NamedKey::Alt)), "AltRight");
		assert_eq!(localized_scan_code(KeyCode::Enter, &Key::Named(NamedKey::Enter)), "Enter");
		assert_eq!(scan_code(KeyCode::NumpadDecimal, ","), "NumpadDecimal");
	}
}
