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
