//! Access paths in JavaScript's accessor syntax, like `.fonts[0].name`, shared by the nodes that read nested values (JSON, attributes).

/// A parsed segment of an access path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathSegment {
	/// Access a key, e.g. `.name` or `["my key"]`.
	Key(String),
	/// Access an element by index, e.g. `[0]` or `[-1]`.
	Index(i32),
	/// Access every element, e.g. `[]`.
	IterateAll,
}

/// Parses an access path like `users[0].name` or `.["my key"][].value` into segments.
/// Returns `None` on syntax errors.
pub fn parse_path(path: &str) -> Option<Vec<PathSegment>> {
	let mut segments = Vec::new();
	let mut chars = path.chars().peekable();

	// Skip optional leading dot
	if chars.peek() == Some(&'.') {
		chars.next();

		if chars.peek() == Some(&'.') {
			return None;
		}
	}

	while chars.peek().is_some() {
		if chars.peek() == Some(&'[') {
			chars.next(); // consume '['

			if chars.peek() == Some(&']') {
				// Empty brackets: iterate all
				chars.next();
				segments.push(PathSegment::IterateAll);
			} else if matches!(chars.peek(), Some(&'"') | Some(&'\'')) {
				// Quoted key: ["my key"] or ['my key']
				let closing_quote = chars.next().unwrap(); // consume opening quote
				let mut key = String::new();
				while let Some(&c) = chars.peek() {
					if c == closing_quote {
						chars.next(); // consume closing quote
						break;
					}
					if c == '\\' {
						chars.next();
						match chars.next() {
							Some('"') => key.push('"'),
							Some('\'') => key.push('\''),
							Some('\\') => key.push('\\'),
							Some('/') => key.push('/'),
							Some('b') => key.push('\x08'),
							Some('f') => key.push('\x0C'),
							Some('n') => key.push('\n'),
							Some('r') => key.push('\r'),
							Some('t') => key.push('\t'),
							Some('u') => {
								// Decode a 4-hex-digit Unicode escape sequence, only consuming verified hex digits
								let mut hex_digits = [0_u8; 4];
								let mut count = 0;
								for digit in &mut hex_digits {
									match chars.peek() {
										Some(c) if c.is_ascii_hexdigit() => {
											*digit = chars.next().unwrap() as u8;
											count += 1;
										}
										_ => break,
									}
								}

								let hex = &hex_digits[..count];
								if count == 4
									&& let Ok(hex_str) = core::str::from_utf8(hex)
									&& let Ok(code_point) = u32::from_str_radix(hex_str, 16)
									&& let Some(byte) = char::from_u32(code_point)
								{
									key.push(byte);
								} else {
									key.push('\\');
									key.push('u');
									for &byte in hex {
										key.push(byte as char);
									}
								}
							}
							Some(other) => {
								key.push('\\');
								key.push(other);
							}
							None => key.push('\\'),
						}
					} else {
						key.push(c);
						chars.next();
					}
				}
				// Require the closing ']'
				if chars.peek() == Some(&']') {
					chars.next();
				} else {
					return None;
				}
				segments.push(PathSegment::Key(key));
			} else {
				// Numeric index: [0] or [-1], which must be closed
				let mut num_str = String::new();
				let mut closed = false;
				while let Some(&c) = chars.peek() {
					chars.next();
					if c == ']' {
						closed = true;
						break;
					}
					num_str.push(c);
				}
				if !closed {
					return None;
				}
				if let Ok(index) = num_str.trim().parse::<i32>() {
					segments.push(PathSegment::Index(index));
				} else {
					return None;
				}
			}
		} else if chars.peek() == Some(&'.') {
			// Dot separator before next key
			chars.next();

			if chars.peek() == Some(&'.') || chars.peek().is_none() {
				return None;
			}
		} else {
			// Bare key: read until dot or bracket
			let mut key = String::new();
			while let Some(&c) = chars.peek() {
				if c == '.' || c == '[' {
					break;
				}
				key.push(c);
				chars.next();
			}
			if !key.is_empty() {
				segments.push(PathSegment::Key(key));
			}
		}
	}

	Some(segments)
}

#[cfg(test)]
mod test {
	use super::*;

	#[test]
	fn parses_keys_indices_and_iteration() {
		let path = parse_path(r#".fonts[0]["my key"][-1][]"#);
		let expected = [
			PathSegment::Key("fonts".into()),
			PathSegment::Index(0),
			PathSegment::Key("my key".into()),
			PathSegment::Index(-1),
			PathSegment::IterateAll,
		];
		assert_eq!(path.as_deref(), Some(expected.as_slice()));
	}

	#[test]
	fn rejects_unclosed_brackets() {
		assert_eq!(parse_path("[0"), None);
		assert_eq!(parse_path("weights[-1"), None);
		assert_eq!(parse_path(r#"["key""#), None);
	}
}
