//! Nodes that only moved to a new identifier, or changed version with stored nodes staying as they are.

use migration_core::rename;

// Version 2 only renames the `Raster<CPU>` type to `Image`, so stored nodes keep their layout
rename!("vectorize_nodes::VectorizeNode"@1 => @2);
