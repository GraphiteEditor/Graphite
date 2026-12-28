//! Nodes that only moved to a new identifier, or changed version with stored nodes staying as they are.

use migration_core::rename;

// Version 2 is where old Mix nodes join the lineage, and stored Mix Colors nodes already have its layout
rename!("raster_nodes::blending_nodes::MixColorsNode"@1 => @2);

// 'Image to Channels' became 'Into Channels', taking and giving graphics, whose stored input and channel outputs keep their places
rename!("raster_nodes::adjustments::ImageToChannelsNode"@1 => "raster_nodes::channels::IntoChannelsNode"@2);

// 'Channels to Image' became 'From Channels', taking and giving graphics, whose stored inputs and output keep their places
rename!("raster_nodes::std_nodes::ChannelsToImageNode"@1 => "raster_nodes::channels::FromChannelsNode"@2);

// 'Median Filter' became an effect taking any graphic, whose stored image and radius keep their places
rename!("raster_nodes::filter::MedianFilterNode"@1 => @2);
// 'Median Filter' became 'Median'
rename!("raster_nodes::filter::MedianFilterNode"@2 => "raster_nodes::filter::MedianNode"@3);

// Version 2 only renames the `Raster<CPU>` type to `Image`, so stored nodes keep their layout
rename!("raster_nodes::dehaze::DehazeNode"@1 => @2);
rename!("raster_nodes::image_color_palette::ImageColorPaletteNode"@1 => @2);
rename!("raster_nodes::std_nodes::ImageNode"@1 => @2);

// 'As Raster' became 'As Image' with the type it asserts, whose stored value keeps its place
rename!("raster_nodes::std_nodes::AsRasterNode"@1 => "raster_nodes::std_nodes::AsImageNode"@2);
