/// How many levels of generics a name keeps, not counting `WRAPPERS`.
const GENERICS_DEPTH: usize = 1;

/// Types that say little by themselves, so their generics are kept as if the wrapper weren't there.
const WRAPPERS: [&str; 14] = ["List", "Item", "Bundle", "Option", "Result", "Arc", "Rc", "Box", "Vec", "Cow", "Poll", "Pin", "Mutex", "RefCell"];

#[derive(Clone, Copy, PartialEq)]
enum Bracket {
	/// Generics that count toward the depth.
	Generics,
	WrapperGenerics,
	/// Around a type followed by its function, like `<Type as Trait>::function`.
	QualifiedPath,
}

/// Decodes a mangled Rust symbol, leaving out its hashes, deeply nested generics, and the modules of the types in its generics. O(length * nesting depth).
pub fn readable_name(symbol: &str) -> String {
	let name = demangled(symbol);

	let mut readable = String::new();
	let mut brackets = Vec::new();
	// How many brackets were open where the generics being left out began
	let mut hidden_since = None;

	let mut rest = name.as_str();
	while let Some(character) = rest.chars().next() {
		let ends_arrow = name[..name.len() - rest.len()].ends_with('-');

		match character {
			'<' => {
				let bracket = opening_bracket(&readable);
				let generics = brackets.iter().filter(|&&bracket| bracket == Bracket::Generics).count();
				if hidden_since.is_none() {
					readable.push('<');
					if bracket == Bracket::Generics && generics == GENERICS_DEPTH {
						readable.push('…');
						hidden_since = Some(brackets.len());
					}
				}
				brackets.push(bracket);
			}
			'>' if !ends_arrow => {
				brackets.pop();
				if hidden_since.is_none_or(|since| since == brackets.len()) {
					readable.push('>');
					hidden_since = None;
				}
			}
			_ if hidden_since.is_some() => {}
			_ => {
				let in_generics = brackets.iter().any(|&bracket| bracket != Bracket::QualifiedPath);
				let starts_path = !readable.ends_with(|previous: char| previous.is_alphanumeric() || previous == '_' || previous == ':');
				if in_generics && starts_path {
					rest = without_modules(rest);
				}
				let Some(character) = rest.chars().next() else { break };
				readable.push(character);
				rest = &rest[character.len_utf8()..];
				continue;
			}
		}

		rest = &rest[character.len_utf8()..];
	}

	readable
}

fn demangled(symbol: &str) -> String {
	// `wasm-opt` numbers the functions that share a symbol, like `symbol_12`
	let unnumbered = symbol.trim_end_matches(|c: char| c.is_ascii_digit()).strip_suffix('_').unwrap_or(symbol);

	let demangled = rustc_demangle::try_demangle(symbol).or_else(|_| rustc_demangle::try_demangle(unnumbered));
	demangled.map_or_else(|_| symbol.to_string(), |name| format!("{name:#}"))
}

fn opening_bracket(before: &str) -> Bracket {
	let before = before.strip_suffix("::").unwrap_or(before);
	let name_start = before
		.rfind(|c: char| !c.is_alphanumeric() && c != '_')
		.map_or(0, |index| index + before[index..].chars().next().map_or(0, char::len_utf8));

	match &before[name_start..] {
		"" => Bracket::QualifiedPath,
		name if WRAPPERS.contains(&name) => Bracket::WrapperGenerics,
		_ => Bracket::Generics,
	}
}

/// The `path` from its type's name on, if it leads to a type.
fn without_modules(path: &str) -> &str {
	let mut rest = path;
	loop {
		let segment_end = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
		if rest.starts_with(char::is_uppercase) {
			return rest;
		}
		match rest[segment_end..].strip_prefix("::") {
			Some(next) if segment_end > 0 => rest = next,
			_ => return path,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::readable_name;

	#[test]
	fn mangled_symbols_are_decoded_without_their_hashes() {
		assert_eq!(readable_name("_RNvNtCs1234_7mycrate3foo3bar"), "mycrate::foo::bar");
		assert_eq!(readable_name("_ZN7mycrate3foo17h0123456789abcdefE"), "mycrate::foo");
		assert_eq!(readable_name("__wbindgen_malloc"), "__wbindgen_malloc");
	}

	#[test]
	fn numbered_symbols_are_decoded_without_their_number() {
		assert_eq!(readable_name("_RNvNtCs1234_7mycrate3foo3bar_647"), "mycrate::foo::bar");
		assert_eq!(readable_name("_RNvCs1234_7mycrate6bar_12"), "mycrate::bar_12");
		assert_eq!(readable_name("memcpy_2"), "memcpy_2");
	}

	#[test]
	fn nested_generics_are_left_out() {
		assert_eq!(readable_name("map::Map<iter::Iter<map::Inner<u8>>, u32>::next"), "map::Map<Iter<…>, u32>::next");
		assert_eq!(readable_name("sort::<usize, cmp::By<cmp::Key<u8>>>"), "sort::<usize, By<…>>");
	}

	#[test]
	fn wrappers_dont_hide_what_they_hold() {
		let name = "<core_types::registry::DynAnyNode<core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>>, core_types::list::List<graphic_types::graphic::Graphic>, vectorize_nodes::VectorizeNode<core_types::registry::DowncastBothNode<u8, u8>>> as core_types::Node<dyn core::any::Any>>::eval";
		let readable = "<core_types::registry::DynAnyNode<Option<Arc<OwnedContextImpl>>, List<Graphic>, VectorizeNode<…>> as core_types::Node<dyn Any>>::eval";
		assert_eq!(readable_name(name), readable);
	}

	#[test]
	fn the_brackets_of_a_qualified_path_hide_nothing() {
		let name = "<<<editor::Preferences as serde::Deserialize>::deserialize::__Visitor as serde::Visitor>::visit_enum::__Visitor as serde::de::Visitor>::visit_u8::<rmp::Error>";
		let readable = "<<<editor::Preferences as serde::Deserialize>::deserialize::__Visitor as serde::Visitor>::visit_enum::__Visitor as serde::de::Visitor>::visit_u8::<Error>";
		assert_eq!(readable_name(name), readable);
	}

	#[test]
	fn an_arrow_closes_no_bracket() {
		assert_eq!(readable_name("call::<fn(u8) -> a::Out, a::B<a::C<fn() -> u8>>>::run"), "call::<fn(u8) -> Out, B<…>>::run");
	}
}
