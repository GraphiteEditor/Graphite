//! Nodes that only moved to a new identifier, or changed version with stored nodes staying as they are.

use migration_core::rename;

rename!("math_nodes::MathFxNode"@1 => "math_nodes::MathFunctionNode"@2);

// The value nodes dropped 'Value' from their names
rename!("math_nodes::BoolValueNode"@1 => "math_nodes::BoolNode"@2);
rename!("math_nodes::NumberValueNode"@1 => "math_nodes::NumberNode"@2);
rename!("math_nodes::PercentageValueNode"@1 => "math_nodes::PercentageNode"@2);
rename!("math_nodes::Vec2ValueNode"@1 => "math_nodes::Vec2Node"@2);
rename!("math_nodes::ColorValueNode"@1 => "math_nodes::ColorNode"@2);
rename!("math_nodes::GradientValueNode"@1 => "math_nodes::GradientNode"@2);
