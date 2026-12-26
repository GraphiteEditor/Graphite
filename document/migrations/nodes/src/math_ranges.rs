//! Puts square brackets around the ranges of math expressions saved from when they were written without them, like `a..b`.

use migration_core::{Inputs, Node, NodeInput, encode, literal_of};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variant holding an expression.
#[derive(Serialize, Deserialize)]
pub(crate) enum Tagged {
	String(String),
}

/// Rewrites the expression stored in a node's input, unless it's wired.
pub(crate) fn rewrite_input(node: &Node, inputs: &mut Inputs, slot: u32, rewrite: fn(&str) -> Option<String>) {
	if let Some(input) = node.inputs().get(slot as usize).map(|slot| &slot.input)
		&& let NodeInput::Value { exposed, .. } = input
		&& let Some(Tagged::String(expression)) = literal_of::<Tagged>(input)
		&& let Some(rewritten) = rewrite(&expression)
	{
		let value = encode(&Tagged::String(rewritten));
		inputs.set(slot, NodeInput::Value { value, exposed: *exposed });
	}
}

/// The stretch of an expression directly within one pair of delimiters, or outside them all.
#[derive(Default)]
struct Group {
	/// The opening delimiter and its position, except outside them all.
	opener: Option<(usize, char)>,
	/// Whether the opener follows a name, so its parentheses may be a call's.
	called: bool,
	/// Where the operand being read starts, after the opener or the last token binding looser than a range.
	start: usize,
	/// Whether the operand is only part of what the delimiters hold.
	divided: bool,
	/// Where the operand's `..` is, if it's a range.
	dots: Option<usize>,
}

impl Group {
	/// Encloses the operand ending at `end` if it's a range, as edits that each replace a length of the source at a position. `None` if
	/// the range lacks an end.
	fn enclose(&self, source: &str, end: usize, edits: &mut Vec<(usize, usize, char)>) -> Option<()> {
		let Some(dots) = self.dots else { return Some(()) };
		let (from, to) = (source[self.start..dots].trim_start(), source[dots + 2..end].trim_end());
		if from.is_empty() || to.is_empty() {
			return None;
		}

		match self.opener {
			// A matrix literal could never hold a range, so this is either already bracketed or an error it's left as
			Some((_, '[')) => {}
			// Parentheses holding only the range give way to its brackets
			Some((opener, '(')) if !self.called && !self.divided => edits.extend([(opener, 1, '['), (end, 1, ']')]),
			_ => edits.extend([(dots - from.len(), 0, '['), (dots + 2 + to.len(), 0, ']')]),
		}
		Some(())
	}
}

/// The expression with every range in square brackets, or `None` if none lacks them or the expression can't be read. A range binds
/// looser than arithmetic and tighter than comparisons, so `1 + 1..2 == R` becomes `[1 + 1..2] == R`.
pub fn bracket_ranges(source: &str) -> Option<String> {
	const OPERATORS: [char; 6] = ['≠', '≤', '≥', '∧', '∨', '¬'];
	let in_name = |character: char| character.is_alphanumeric() || matches!(character, '_' | '\\') || !(character.is_ascii() || character.is_whitespace() || OPERATORS.contains(&character));

	let mut groups = vec![Group::default()];
	let mut edits = Vec::new();
	let (mut after_name, mut after_operand) = (false, false);
	let mut position = 0;

	while let Some(character) = source[position..].chars().next() {
		let rest = &source[position..];
		let mut length = character.len_utf8();
		let group = groups.last_mut()?;
		let mut divides = false;
		let mut ends = (false, false);

		match character {
			// Neither whitespace nor `!`, a factorial after an operand or a not before one, changes what comes before the next token
			_ if character.is_whitespace() => ends = (after_name, after_operand),
			'!' if !rest.starts_with("!=") => ends = (after_name, after_operand),
			')' | ']' | '}' | '|' if character != '|' || (after_operand && matches!(group.opener, Some((_, '|')))) => {
				if !matches!((group.opener?.1, character), ('(', ')') | ('[', ']') | ('{', '}') | ('|', '|')) {
					return None;
				}
				group.enclose(source, position, &mut edits)?;
				groups.pop();
				ends = (false, true);
			}
			'|' if after_operand && rest.starts_with("||") => (divides, length) = (true, 2),
			'(' | '[' | '{' | '|' => groups.push(Group {
				opener: Some((position, character)),
				called: after_name,
				start: position + length,
				..Default::default()
			}),
			'.' if rest.starts_with("..") => {
				if group.dots.replace(position).is_some() || rest.starts_with("...") {
					return None;
				}
				length = 2;
			}
			'!' => (divides, length) = (true, 2),
			',' | ';' | '<' | '>' | '=' | '&' | '≠' | '≤' | '≥' | '∧' | '∨' => divides = true,
			_ if character.is_ascii_digit() || character == '.' => ends = (false, true),
			_ if in_name(character) => {
				let name = &rest[..rest.find(|character| !in_name(character)).unwrap_or(rest.len())];
				length = name.len();
				divides = matches!(name, "if" | "otherwise" | "where");
				ends = (!divides, !divides);
			}
			_ => {}
		}

		if divides && let Some(group) = groups.last_mut() {
			group.divided = true;
			group.enclose(source, position, &mut edits)?;
			(group.start, group.dots) = (position + length, None);
		}
		(after_name, after_operand) = ends;
		position += length;
	}

	let [whole] = groups.as_slice() else { return None };
	whole.enclose(source, source.len(), &mut edits)?;
	if edits.is_empty() {
		return None;
	}

	// A bracket goes before a parenthesis replaced at the same position, which its range begins with
	edits.sort_unstable();
	let mut result = String::with_capacity(source.len() + edits.len());
	let mut copied = 0;
	for (position, replaced, bracket) in edits {
		result.push_str(&source[copied..position]);
		result.push(bracket);
		copied = position + replaced;
	}
	result.push_str(&source[copied..]);
	Some(result)
}

/// An L-System's axiom or rules with every range in square brackets, or `None` if none lacks them. Outside parentheses, a `.` is a symbol
/// and a `[` starts a branch, so only the math within them is read, whose ranges a number can only come from inside a call or group.
pub fn bracket_ranges_in_rules(source: &str) -> Option<String> {
	let mut result = String::with_capacity(source.len());

	for line in source.split_inclusive('\n') {
		let commented = line.trim_start().starts_with("//");
		let mut opened = 0;
		let mut depth = 0;
		let mut copied = 0;

		for (position, delimiter) in line.match_indices(['(', ')']).filter(|_| !commented) {
			if delimiter == "(" {
				if depth == 0 {
					opened = position + 1;
				}
				depth += 1;
				continue;
			}

			depth -= 1;
			if depth == 0
				&& let Some(rewritten) = bracket_ranges(&line[opened..position])
			{
				result.push_str(&line[copied..opened]);
				result.push_str(&rewritten);
				copied = position;
			}
		}
		result.push_str(&line[copied..]);
	}

	(result != source).then_some(result)
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;
	use migration_core::{NodeMigration, literal};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	/// Checks that a migration rewrites a node's inputs from the old ones to the new, and its history to match.
	pub(crate) fn check_rewrite(migration: &dyn NodeMigration, old: [&str; 3], new: [&str; 3]) {
		let text = |text: &str| literal(Tagged::String(text.to_string()));
		let contract = SourceContract::new(3, |random, _| literal(Tagged::String(["F(clamp(x, 0..1))", "F((0..2) x)", "x"][random.below(3)].to_string())));
		check_commutation(migration, &contract);
		check_undo(migration, &contract);

		let mut fixture = Fixture::new(migration);
		let node = fixture.add(migration.source(), old.map(text).to_vec());
		let migrated = fixture.migrate(migration).unwrap();
		assert_eq!(fixture.declaration_of(&migrated, node), Some(migration.target()));
		assert_eq!(fixture.inputs(&migrated, node), new.map(text));
	}

	#[test]
	fn ranges_gain_brackets_and_keep_their_meaning() {
		for (old, new) in [
			("0..1", "[0..1]"),
			(" 1 + 1 .. 2 ", " [1 + 1 .. 2] "),
			("(0..10) t", "[0..10] t"),
			("(2..4)^-1 (3)", "[2..4]^-1 (3)"),
			("clamp(x, 0..1)", "clamp(x, [0..1])"),
			("remap(x, 0..(i + j), -1.5.. .5i)", "remap(x, [0..(i + j)], [-1.5.. .5i])"),
			("((0..(i + j)) + 5i) (i + j)", "([0..(i + j)] + 5i) (i + j)"),
			("within(p, rotation(pi/2) (0..1i))", "within(p, rotation(pi/2) [0..1i])"),
			("I(0..1) t", "I([0..1]) t"),
			("0..clamp(x, 1..(2..3) t) == R", "[0..clamp(x, [1..[2..3] t])] == R"),
			("(0..1) 5..3!", "[[0..1] 5..3!]"),
			("I != 0..1 || x", "I != [0..1] || x"),
			("within(|a||b|, 0..||a| - b|)", "within(|a||b|, [0..||a| - b|])"),
			("within(x, 0..|a < b|)", "within(x, [0..|a < b|])"),
			("{0..1 if x > 0, (1..2) otherwise} t", "{[0..1] if x > 0, [1..2] otherwise} t"),
			("R t where R = 0..ω, t = 1", "R t where R = [0..ω], t = 1"),
			("(R t where R = 0..1)", "(R t where R = [0..1])"),
			("[clamp(x, 0..1); 2]", "[clamp(x, [0..1]); 2]"),
		] {
			assert_eq!(bracket_ranges(old).unwrap_or_default(), new, "`{old}`");
			assert_eq!(bracket_ranges(new), None, "`{new}` is already bracketed");
		}
	}

	#[test]
	fn what_cannot_be_read_is_left_alone() {
		// A range in a matrix literal, chained, missing an end, or in unmatched delimiters was always an error
		for source in [
			"",
			"2x",
			"[0..1]",
			"[0..1; 2..3]",
			"[0..1, 2]",
			"a..b..c",
			"0..",
			"0...5",
			"clamp(x, ..1)",
			"(0..1",
			"clamp(x, 0..1]",
			"0..1)",
		] {
			assert_eq!(bracket_ranges(source), None, "`{source}`");
		}
	}

	#[test]
	fn rules_are_read_only_within_parentheses() {
		let old = "// F(clamp(1, 0..1))\nF..F(x) : within(x, 0..1) = F(clamp(x, 0..2))[+..F] : (0..1) 0.5\n";
		let new = "// F(clamp(1, 0..1))\nF..F(x) : within(x, [0..1]) = F(clamp(x, [0..2]))[+..F] : ([0..1]) 0.5\n";
		assert_eq!(bracket_ranges_in_rules(old).as_deref(), Some(new));
		assert_eq!(bracket_ranges_in_rules(new), None);
	}
}
