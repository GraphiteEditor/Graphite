//! Nodes that only moved to a new identifier, or changed version with stored nodes staying as they are.

use migration_core::rename;

// Version 2 reads back the GPU's render through a scope input after the others, which the compiler appends to stored nodes lacking it
rename!("vectorize_nodes::VectorizeNode"@1 => @2);
