//! Nodes that only moved to a new identifier, or changed version with stored nodes staying as they are.

use migration_core::rename;

// Version 2 is where old String Map nodes join the lineage, and stored Map nodes already have its layout
rename!("graphic_nodes::graphic::MapNode"@1 => @2);

// 'String Map' became 'Map', whose list and steps inputs keep their places
rename!("text_nodes::StringMapNode"@1 => "graphic_nodes::graphic::MapNode"@2);
