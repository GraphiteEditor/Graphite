use crate::math_ranges::{bracket_ranges_in_rules, rewrite_input};
use migration_core::{Inputs, Node, migration};

const AXIOM: u32 = 0;
const RULES: u32 = 1;

/// Ranges in the math of the axiom and rules are now written in square brackets, like `[0..1]`.
#[migration("text_nodes::l_system::LSystemNode"@1 => @2)]
pub fn l_system_v1(node: &Node, inputs: &mut Inputs) {
	rewrite_input(node, inputs, AXIOM, bracket_ranges_in_rules);
	rewrite_input(node, inputs, RULES, bracket_ranges_in_rules);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::math_ranges::tests::check_rewrite;

	#[test]
	fn the_axiom_and_rules_gain_brackets() {
		check_rewrite(
			&LSystemV1,
			["F(clamp(2, 0..1))", "F..F(x) = F(clamp(x, 0..1))", "F(0..1)"],
			["F(clamp(2, [0..1]))", "F..F(x) = F(clamp(x, [0..1]))", "F(0..1)"],
		);
	}
}
