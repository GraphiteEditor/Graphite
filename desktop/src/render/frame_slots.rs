//! Watches the DX12 swapchain's frame latency waitable object on its own thread, so the event loop learns when the swapchain can take a frame without ever blocking on it.

use crate::event::{AppEvent, AppEventScheduler};

/// Whether presents are paced by frame slots, which needs wgpu to leave the waiting on the swapchain to [`FrameSlotWaiter`].
pub(crate) fn slot_pacing_enabled() -> bool {
	cfg!(windows)
}

/// Sends one [`AppEvent::FrameSlot`] when the swapchain next frees a frame slot after each [`FrameSlotWaiter::arm`].
pub(crate) struct FrameSlotWaiter {
	#[cfg(windows)]
	inner: windows_waiter::Waiter,
}

impl FrameSlotWaiter {
	#[cfg(windows)]
	pub(crate) fn spawn(scheduler: AppEventScheduler) -> Option<Self> {
		Some(Self {
			inner: windows_waiter::Waiter::spawn(scheduler)?,
		})
	}

	#[cfg(not(windows))]
	pub(crate) fn spawn(_scheduler: AppEventScheduler) -> Option<Self> {
		None
	}

	/// Watches a new waitable object. Takes the swapchain's own handle and duplicates it, since the swapchain closes its copy when reconfigured.
	pub(crate) fn set_waitable(&self, _waitable: *mut std::ffi::c_void) {
		#[cfg(windows)]
		self.inner.set_waitable(_waitable);
	}

	/// Asks for an event once the swapchain can take another frame, called after each present.
	pub(crate) fn arm(&self) {
		#[cfg(windows)]
		self.inner.arm();
	}
}

#[cfg(windows)]
mod windows_waiter {
	use super::{AppEvent, AppEventScheduler};
	use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
	use windows::Win32::Foundation::{CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_FAILED, WAIT_OBJECT_0};
	use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess, INFINITE, SetEvent, WaitForMultipleObjects};
	use windows::core::PCWSTR;

	/// A handle whose ownership moves to the waiter thread.
	struct SendHandle(HANDLE);
	// SAFETY: Kernel object handles are usable from any thread
	unsafe impl Send for SendHandle {}

	enum Command {
		Arm,
		Waitable(SendHandle),
	}

	pub(super) struct Waiter {
		commands: Sender<Command>,
		/// Auto-reset event that interrupts the waiter thread's wait so it reads new commands.
		wake: HANDLE,
	}

	impl Waiter {
		pub(super) fn spawn(scheduler: AppEventScheduler) -> Option<Self> {
			let wake = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.ok()?;
			let (commands, receiver) = channel();
			let thread_wake = SendHandle(wake);
			std::thread::Builder::new()
				.name("graphite-frame-slots".to_string())
				.spawn(move || run(receiver, thread_wake, scheduler))
				.ok()?;
			Some(Self { commands, wake })
		}

		pub(super) fn set_waitable(&self, waitable: *mut std::ffi::c_void) {
			let mut duplicate = HANDLE::default();
			let process = unsafe { GetCurrentProcess() };
			if let Err(error) = unsafe { DuplicateHandle(process, HANDLE(waitable), process, &mut duplicate, 0, false, DUPLICATE_SAME_ACCESS) } {
				tracing::error!("Failed to duplicate the swapchain's frame latency waitable object: {error}");
				return;
			}
			self.send(Command::Waitable(SendHandle(duplicate)));
		}

		pub(super) fn arm(&self) {
			self.send(Command::Arm);
		}

		fn send(&self, command: Command) {
			let _ = self.commands.send(command);
			unsafe {
				let _ = SetEvent(self.wake);
			}
		}
	}

	impl Drop for Waiter {
		fn drop(&mut self) {
			// The thread sees the closed channel once woken, then closes the event itself
			unsafe {
				let _ = SetEvent(self.wake);
			}
		}
	}

	fn run(commands: Receiver<Command>, wake: SendHandle, scheduler: AppEventScheduler) {
		let wake = wake.0;
		let mut waitable: Option<HANDLE> = None;
		let mut armed = false;

		loop {
			loop {
				match commands.try_recv() {
					Ok(Command::Arm) => armed = true,
					Ok(Command::Waitable(SendHandle(handle))) => {
						if let Some(previous) = waitable.replace(handle) {
							unsafe {
								let _ = CloseHandle(previous);
							}
						}
					}
					Err(TryRecvError::Empty) => break,
					Err(TryRecvError::Disconnected) => {
						unsafe {
							if let Some(handle) = waitable {
								let _ = CloseHandle(handle);
							}
							let _ = CloseHandle(wake);
						}
						return;
					}
				}
			}

			// Wait for the swapchain only while armed, otherwise just for the next command
			let watched = armed.then_some(waitable).flatten();
			let handles: Vec<HANDLE> = watched.into_iter().chain(std::iter::once(wake)).collect();
			let result = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };

			if watched.is_some() && result == WAIT_OBJECT_0 {
				armed = false;
				scheduler.schedule(AppEvent::FrameSlot);
			} else if result == WAIT_FAILED {
				std::thread::sleep(std::time::Duration::from_millis(5));
			}
		}
	}
}
