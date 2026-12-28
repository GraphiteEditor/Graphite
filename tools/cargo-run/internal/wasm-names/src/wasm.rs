const MAGIC_AND_VERSION: usize = 8;
const CUSTOM_SECTION: u8 = 0;
const FUNCTION_NAMES: u8 = 1;

/// The Wasm file with each function name in its name section replaced by `rename`, or `None` if it has no valid name section. O(file size).
pub fn rename_functions(wasm: &[u8], rename: impl Fn(&str) -> String) -> Option<Vec<u8>> {
	let mut output = wasm.get(..MAGIC_AND_VERSION)?.to_vec();
	let mut reader = Reader(&wasm[MAGIC_AND_VERSION..]);
	let mut renamed = false;

	while !reader.0.is_empty() {
		let id = reader.byte()?;
		let content = reader.sized()?;

		let mut custom = Reader(content);
		if id == CUSTOM_SECTION && custom.sized()? == b"name" {
			let mut section = Vec::new();
			write_sized(&mut section, b"name");
			section.extend(rename_in_name_section(custom, &rename)?);

			output.push(id);
			write_sized(&mut output, &section);
			renamed = true;
		} else {
			output.push(id);
			write_sized(&mut output, content);
		}
	}

	renamed.then_some(output)
}

fn rename_in_name_section(mut subsections: Reader, rename: &impl Fn(&str) -> String) -> Option<Vec<u8>> {
	let mut output = Vec::new();

	while !subsections.0.is_empty() {
		let id = subsections.byte()?;
		let content = subsections.sized()?;
		output.push(id);

		if id != FUNCTION_NAMES {
			write_sized(&mut output, content);
			continue;
		}

		let mut names = Reader(content);
		let count = names.number()?;
		let mut renamed = Vec::new();
		write_number(&mut renamed, count);
		for _ in 0..count {
			write_number(&mut renamed, names.number()?);
			let name = std::str::from_utf8(names.sized()?).ok()?;
			write_sized(&mut renamed, rename(name).as_bytes());
		}
		if !names.0.is_empty() {
			return None;
		}
		write_sized(&mut output, &renamed);
	}

	Some(output)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
	fn byte(&mut self) -> Option<u8> {
		let (&byte, rest) = self.0.split_first()?;
		self.0 = rest;
		Some(byte)
	}

	/// An unsigned LEB128 number, as Wasm stores every size and index.
	fn number(&mut self) -> Option<u32> {
		let mut number = 0_u64;
		for shift in (0..35).step_by(7) {
			let byte = self.byte()?;
			number |= u64::from(byte & 0x7f) << shift;
			if byte & 0x80 == 0 {
				return number.try_into().ok();
			}
		}
		None
	}

	/// Bytes preceded by how many there are.
	fn sized(&mut self) -> Option<&'a [u8]> {
		let size = self.number()? as usize;
		let (content, rest) = self.0.split_at_checked(size)?;
		self.0 = rest;
		Some(content)
	}
}

fn write_number(output: &mut Vec<u8>, mut number: u32) {
	while number >= 0x80 {
		output.push(number as u8 | 0x80);
		number >>= 7;
	}
	output.push(number as u8);
}

fn write_sized(output: &mut Vec<u8>, content: &[u8]) {
	write_number(output, content.len() as u32);
	output.extend(content);
}

#[cfg(test)]
mod tests {
	use super::*;

	const HEADER: &[u8] = b"\0asm\x01\0\0\0";

	fn section(id: u8, content: &[u8]) -> Vec<u8> {
		let mut section = vec![id];
		write_sized(&mut section, content);
		section
	}

	fn wasm_naming(functions: &[(u32, &str)]) -> Vec<u8> {
		let mut names = Vec::new();
		write_number(&mut names, functions.len() as u32);
		for (index, name) in functions {
			write_number(&mut names, *index);
			write_sized(&mut names, name.as_bytes());
		}

		let module_name = section(0, b"\x06module");
		let name_section = [b"\x04name".as_slice(), &module_name, &section(FUNCTION_NAMES, &names)].concat();
		[HEADER, &section(1, b"types"), &section(CUSTOM_SECTION, &name_section), &section(CUSTOM_SECTION, b"\x05other!")].concat()
	}

	#[test]
	fn only_the_function_names_change() {
		let long = "x".repeat(300);
		let original = wasm_naming(&[(0, "a"), (200, &long)]);
		let renamed = rename_functions(&original, |name| format!("{}{}", &name[..1], name.len())).unwrap();

		assert_eq!(renamed, wasm_naming(&[(0, "a1"), (200, "x300")]));
	}

	#[test]
	fn a_file_without_valid_names_is_refused() {
		let named = wasm_naming(&[(0, "a")]);
		assert!(rename_functions(&[HEADER, &section(1, b"types")].concat(), str::to_string).is_none());
		assert!(rename_functions(&named[..named.len() - 3], str::to_string).is_none());

		// One name is listed but followed by a stray byte
		let name_section = [b"\x04name".as_slice(), &section(FUNCTION_NAMES, b"\x01\x00\x01a!")].concat();
		assert!(rename_functions(&[HEADER, &section(CUSTOM_SECTION, &name_section)].concat(), str::to_string).is_none());
	}
}
