use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::{AnyThread, msg_send, sel};
use objc2_app_kit::{NSBitmapImageRep, NSDeviceRGBColorSpace, NSImage, NSMenu, NSMenuItem};
use objc2_foundation::NSSize;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;
use std::cell::RefCell;
use std::collections::HashMap;

use crate::wrapper::messages::MenuItem as WrapperMenuItem;

const ICON_SIZE: u32 = 16;
const DISPLAY_SCALES: [u32; 2] = [1, 2];

/// The `NSMenuItemImageVisibilityVisible` constant from the macOS 27 SDK.
const IMAGE_VISIBILITY_VISIBLE: isize = 1;

/// Draws the menu items' icons as they're first needed and keeps them, since the menus are rebuilt often.
pub(super) struct MenuIcons {
	images: RefCell<HashMap<String, Option<Retained<NSImage>>>>,
	/// Takes the place of an icon so the labels of items without one line up with the rest of their menu.
	spacer: Option<Retained<NSImage>>,
}

impl MenuIcons {
	pub(super) fn new() -> Self {
		Self {
			images: RefCell::default(),
			spacer: draw_image(None),
		}
	}

	pub(super) fn apply(&self, menu: &NSMenu, entries: &[WrapperMenuItem]) {
		let rows = entries
			.iter()
			.filter_map(|entry| match entry {
				WrapperMenuItem::Action { text, icon, .. } => Some((text, self.image(icon.as_deref()), None)),
				WrapperMenuItem::SubMenu { text, icon, items, .. } => Some((text, self.image(icon.as_deref()), Some(items))),
				WrapperMenuItem::Checkbox { text, .. } => Some((text, None, None)),
				WrapperMenuItem::Separator => None,
			})
			.collect::<Vec<_>>();
		let has_icons = rows.iter().any(|(_, image, _)| image.is_some());

		for item in menu.itemArray().iter() {
			// Found by title because macOS adds items of its own to some menus.
			// NOTICE: muda removes `&` from the titles of actions and submenus, so a label containing one would match nothing here and lose its icon, along with those of any submenu.
			let title = item.title().to_string();
			let Some((_, image, children)) = rows.iter().find(|(text, ..)| **text == title) else { continue };

			if has_icons && let Some(image) = image.as_ref().or(self.spacer.as_ref()) {
				set_image(&item, image);
			}
			if let Some(children) = children
				&& let Some(submenu) = item.submenu()
			{
				self.apply(&submenu, children);
			}
		}
	}

	fn image(&self, name: Option<&str>) -> Option<Retained<NSImage>> {
		let name = name?;
		if let Some(image) = self.images.borrow().get(name) {
			return image.clone();
		}

		let image = graph_ui_icons::svg(name).and_then(|svg| {
			let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
				.inspect_err(|error| tracing::error!("Failed to parse the menu icon {name}: {error}"))
				.ok()?;
			draw_image(Some(&tree))
		});
		self.images.borrow_mut().insert(name.to_string(), image.clone());
		image
	}
}

fn set_image(item: &NSMenuItem, image: &NSImage) {
	item.setImage(Some(image));

	// macOS 27 and later may hide the images of menu items, depending on the SDK the app is built with, unless told otherwise
	if item.respondsToSelector(sel!(setPreferredImageVisibility:)) {
		// SAFETY: The item has this method, which takes an `NSInteger` enum and returns nothing
		let _: () = unsafe { msg_send![item, setPreferredImageVisibility: IMAGE_VISIBILITY_VISIBLE] };
	}
}

/// Draws an icon centered at its own size, or a blank image if there is none.
fn draw_image(icon: Option<&usvg::Tree>) -> Option<Retained<NSImage>> {
	let point_size = NSSize::new(f64::from(ICON_SIZE), f64::from(ICON_SIZE));
	let image = NSImage::initWithSize(NSImage::alloc(), point_size);

	for display_scale in DISPLAY_SCALES {
		let mut pixmap = Pixmap::new(ICON_SIZE * display_scale, ICON_SIZE * display_scale)?;
		if let Some(icon) = icon {
			let margin = |length: f32| (ICON_SIZE as f32 - length) / 2.;
			let transform = Transform::from_translate(margin(icon.size().width()), margin(icon.size().height())).post_scale(display_scale as f32, display_scale as f32);
			resvg::render(icon, transform, &mut pixmap.as_mut());

			// Template images are meant to hold only black and transparency, but some icons have a color of their own
			pixmap.data_mut().as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[..3].fill(0));
		}

		let bitmap = bitmap_from_pixmap(&pixmap)?;
		bitmap.setSize(point_size);
		image.addRepresentation(&bitmap);
	}

	// Has macOS color the icon like the menu's text, including when it's highlighted, disabled, or in dark mode
	image.setTemplate(true);

	Some(image)
}

fn bitmap_from_pixmap(pixmap: &Pixmap) -> Option<Retained<NSBitmapImageRep>> {
	let (width, height) = (pixmap.width() as isize, pixmap.height() as isize);

	// SAFETY: The planes are allowed to be null, which has the bitmap allocate its own pixels
	let bitmap = unsafe {
		NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
			NSBitmapImageRep::alloc(),
			std::ptr::null_mut(),
			width,
			height,
			8,
			4,
			true,
			false,
			NSDeviceRGBColorSpace,
			width * 4,
			32,
		)
	}?;

	let pixels = bitmap.bitmapData();
	if pixels.is_null() {
		return None;
	}

	// SAFETY: The bitmap was allocated above with the pixmap's dimensions and its four bytes per pixel, without padding between rows
	unsafe { std::ptr::copy_nonoverlapping(pixmap.data().as_ptr(), pixels, pixmap.data().len()) };

	Some(bitmap)
}
