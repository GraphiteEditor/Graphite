use crate::math_ranges::{bracket_ranges, rewrite_input};
use migration_core::{Inputs, Node, migration};

const EXPRESSION: u32 = 1;

/// Ranges are now written in square brackets, like `[0..1]`.
#[migration("math_nodes::MathFormulaNode"@2 => @3)]
pub fn math_formula_v2(node: &Node, inputs: &mut Inputs) {
	rewrite_input(node, inputs, EXPRESSION, bracket_ranges);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::math_ranges::tests::check_rewrite;

	#[test]
	fn the_expression_gains_brackets() {
		check_rewrite(&MathFormulaV2, ["0..1", "clamp(a, 0..b)", "0..1"], ["0..1", "clamp(a, [0..b])", "0..1"]);
	}
}
