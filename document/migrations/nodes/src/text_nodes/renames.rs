//! Nodes that only moved to a new identifier, or changed version with stored nodes staying as they are.

use migration_core::rename;

// The value nodes dropped 'Value' from their names
rename!("text_nodes::StringValueNode"@1 => "text_nodes::StringNode"@2);
