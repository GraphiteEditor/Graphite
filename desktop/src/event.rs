use crate::ui::Cursor;
use crate::wrapper::Texture;
use crate::wrapper::messages::{DataTransfer, DesktopWrapperMessage};

pub(crate) enum AppEvent {
	/// A UI frame, and the frame slot it answers if any.
	UiUpdate(wgpu::Texture, Option<u64>),
	/// The UI had nothing new to draw, answering this frame slot if any.
	UiIdle(Option<u64>),
	CursorChange(Cursor),
	UiInitialized,
	DesktopWrapperMessage(DesktopWrapperMessage),
	/// The node runtime's result for one run, and the frame slot the run answers if any.
	ViewportTexture(Option<Texture>, Option<u64>),
	/// The swapchain can take another frame without blocking.
	FrameSlot,
	ClipboardRead,
	ClipboardWrite(DataTransfer),
	Exit,
	UiCrashed,
	OpenFiles(Vec<std::path::PathBuf>),
	#[cfg(target_os = "macos")]
	MenuEvent {
		id: String,
	},
}

#[derive(Clone)]
pub(crate) struct AppEventScheduler {
	pub(crate) proxy: winit::event_loop::EventLoopProxy,
	pub(crate) sender: std::sync::mpsc::Sender<AppEvent>,
}

impl AppEventScheduler {
	pub(crate) fn schedule(&self, event: AppEvent) {
		let _ = self.sender.send(event);
		self.proxy.wake_up();
	}
}

pub(crate) trait CreateAppEventSchedulerEventLoopExt {
	fn create_app_event_scheduler(&self, sender: std::sync::mpsc::Sender<AppEvent>) -> AppEventScheduler;
}

impl CreateAppEventSchedulerEventLoopExt for winit::event_loop::EventLoop {
	fn create_app_event_scheduler(&self, sender: std::sync::mpsc::Sender<AppEvent>) -> AppEventScheduler {
		AppEventScheduler { proxy: self.create_proxy(), sender }
	}
}
