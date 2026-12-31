use winit::event_loop::ActiveEventLoop;
use winit::icon::{Icon, RgbaIcon};
use winit::platform::wayland::ActiveEventLoopExtWayland;
use winit::platform::wayland::WindowAttributesWayland;
use winit::platform::x11::WindowAttributesX11;
use winit::window::{Window, WindowAttributes};

use crate::consts::APP_NAME;
use crate::desktop_entry::app_id;
use crate::event::AppEventScheduler;

pub(super) struct NativeWindowImpl {
	wayland: bool,
}

impl super::NativeWindow for NativeWindowImpl {
	fn configure(attributes: WindowAttributes, event_loop: &dyn ActiveEventLoop) -> WindowAttributes {
		// Portable builds can run without the desktop entry or icon theme installed
		let attributes = attributes.with_window_icon(app_icon());

		if event_loop.is_wayland() {
			let wayland_attributes = WindowAttributesWayland::default().with_name(app_id(), "").with_prefer_csd(true);
			attributes.with_platform_attributes(Box::new(wayland_attributes))
		} else {
			let x11_attributes = WindowAttributesX11::default().with_name(app_id(), APP_NAME);
			attributes.with_platform_attributes(Box::new(x11_attributes))
		}
	}

	fn new(window: &dyn Window, _app_event_scheduler: AppEventScheduler) -> Self {
		let wayland = window.cast_ref::<winit::platform::wayland::Window>().is_some();
		NativeWindowImpl { wayland }
	}

	fn paces_redraws(&self) -> bool {
		self.wayland
	}
}

fn app_icon() -> Option<Icon> {
	let image = image::load_from_memory(include_bytes!("../../../branding/app-icons/graphite-256.png"))
		.inspect_err(|error| tracing::error!("Failed to decode the app icon: {error}"))
		.ok()?
		.into_rgba8();
	let (width, height) = image.dimensions();

	RgbaIcon::new(image.into_raw(), width, height)
		.inspect_err(|error| tracing::error!("Failed to create the window icon: {error}"))
		.ok()
		.map(Icon::from)
}
