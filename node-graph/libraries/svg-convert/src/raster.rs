use core_types::ATTR_TRANSFORM;
use core_types::list::{Item, List};
use glam::{DAffine2, DVec2};
use graphic_types::Graphic;
use graphic_types::raster_types::{Image, PixelGrid};

pub fn raster_item(encoded: &[u8], size: usvg::Size) -> Option<Item<Graphic>> {
	let pixels = PixelGrid::from_encoded(encoded).ok()?;
	let pixels_size = DVec2::new(pixels.width.into(), pixels.height.into());
	let transform = PixelGrid::upright_placement(DVec2::new(size.width().into(), size.height().into()), pixels_size);

	let mut raster = Item::new_from_element(Image::new(pixels));
	if transform != DAffine2::IDENTITY {
		raster.set_attribute(ATTR_TRANSFORM, transform);
	}
	Some(Item::new_from_element(Graphic::ImageList(List::new_from_item(raster))))
}
