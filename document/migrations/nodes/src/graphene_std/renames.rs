//! Nodes that only moved to a new identifier, or changed version with stored nodes staying as they are.

use migration_core::rename;

// Versions 2 and 3 only rename the `Raster<CPU>` type to `Image`, so stored nodes keep their layout
rename!("graphene_std::platform_application_io::ImageToBytesNode"@1 => @2);
rename!("graphene_std::platform_application_io::BytesToImageNode"@1 => @2);
rename!("graphene_std::platform_application_io::RasterizeNode"@2 => @3);

// Version 4 only renames the Transform input to Extent
rename!("graphene_std::platform_application_io::RasterizeNode"@3 => @4);
