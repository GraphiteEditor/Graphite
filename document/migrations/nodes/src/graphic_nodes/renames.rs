//! Nodes that only moved to a new identifier, or changed version with stored nodes staying as they are.

use migration_core::rename;

// Version 2 is where old String Map nodes join the lineage, and stored Map nodes already have its layout
rename!("graphic_nodes::graphic::MapNode"@1 => @2);

// 'String Map' became 'Map', whose list and steps inputs keep their places
rename!("text_nodes::StringMapNode"@1 => "graphic_nodes::graphic::MapNode"@2);

// 'Flatten Raster' became 'Flatten Image' with the type it gives, whose stored input keeps its place
rename!("graphic_nodes::graphic::FlattenRasterNode"@1 => "graphic_nodes::graphic::FlattenImageNode"@2);

// 'Into Group' and 'Flatten Graphic' became 'Group' and 'Ungroup'
rename!("graphic_nodes::graphic::IntoGroupNode"@1 => "graphic_nodes::graphic::GroupNode"@2);
rename!("graphic_nodes::graphic::FlattenGraphicNode"@1 => "graphic_nodes::graphic::UngroupNode"@2);
