//! Nodes that only moved to a new identifier, or changed version with stored nodes staying as they are.

use migration_core::rename;

// Version 2 only renames the `Raster<GPU>` type to `Brushwork`, so stored nodes keep their layout
rename!("brush_nodes::basic_brush::BasicBrushNode"@1 => @2);
