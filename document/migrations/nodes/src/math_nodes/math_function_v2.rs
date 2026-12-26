use crate::math_ranges::{bracket_ranges, rewrite_input};
use migration_core::{Inputs, Node, migration};

const EXPRESSION: u32 = 1;

/// Ranges are now written in square brackets, like `[0..1]`.
#[migration("math_nodes::MathFunctionNode"@2 => @3)]
pub fn math_function_v2(node: &Node, inputs: &mut Inputs) {
	rewrite_input(node, inputs, EXPRESSION, bracket_ranges);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::math_ranges::tests::check_rewrite;

	#[test]
	fn the_expression_gains_brackets() {
		check_rewrite(&MathFunctionV2, ["0..1", "clamp(x, 0..1)", "0..1"], ["0..1", "clamp(x, [0..1])", "0..1"]);
	}
}
