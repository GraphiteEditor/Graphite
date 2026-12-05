//! Nodes that only moved to a new identifier, or changed version with stored nodes staying as they are.

use migration_core::rename;

// Version 2 is where old Mix nodes join the lineage, and stored Mix Colors nodes already have its layout
rename!("raster_nodes::blending_nodes::MixColorsNode"@1 => @2);

// Version 2 reads back the GPU's render through scope and source ID inputs after the parameters, which the compiler appends to stored nodes lacking them
rename!("raster_nodes::adjustments::ImageToChannelsNode"@1 => @2);
rename!("raster_nodes::dehaze::DehazeNode"@1 => @2);
rename!("raster_nodes::filter::MedianFilterNode"@1 => @2);
rename!("raster_nodes::image_color_palette::ImageColorPaletteNode"@1 => @2);
rename!("raster_nodes::std_nodes::ChannelsToImageNode"@1 => @2);
rename!("raster_nodes::std_nodes::ExtendImageToBoundsNode"@1 => @2);
