use crate::event::{AppEvent, AppEventScheduler};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use winit::monitor::MonitorHandle;

const DEFAULT_FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);
const MAX_FRAME_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Clone, Copy)]
pub(crate) struct FrameTick {
	pub(crate) time: Instant,
	pub(crate) interval: Duration,
}

trait NativeFrameClock {
	fn new(ticks: Weak<FrameTicks>) -> Self;
	fn follow(&mut self, _monitor: &MonitorHandle) {}
	fn set_paused(&mut self, _paused: bool) {}
}

#[cfg(not(target_os = "windows"))]
mod timer;

#[cfg(target_os = "macos")]
mod display_link;

#[cfg(target_os = "windows")]
mod dwm;

#[cfg(target_os = "linux")]
type NativeFrameClockImpl = timer::TimerFrameClock;
#[cfg(target_os = "macos")]
type NativeFrameClockImpl = display_link::DisplayLinkFrameClock;
#[cfg(target_os = "windows")]
type NativeFrameClockImpl = dwm::DwmFrameClock;

pub(crate) struct FrameClock {
	ticks: Arc<FrameTicks>,
	monitor: Option<MonitorHandle>,
	paused: bool,
	native: NativeFrameClockImpl,
}

impl FrameClock {
	pub(crate) fn new(app_event_scheduler: AppEventScheduler) -> Self {
		let ticks = Arc::new(FrameTicks {
			latest: Mutex::new(None),
			app_event_scheduler,
		});
		let native = NativeFrameClockImpl::new(Arc::downgrade(&ticks));
		Self {
			ticks,
			monitor: None,
			paused: false,
			native,
		}
	}

	pub(crate) fn follow(&mut self, monitor: Option<MonitorHandle>) {
		if monitor == self.monitor {
			return;
		}
		if let Some(monitor) = &monitor {
			self.native.follow(monitor);
		}
		self.monitor = monitor;
	}

	pub(crate) fn set_paused(&mut self, paused: bool) {
		if paused == self.paused {
			return;
		}
		self.native.set_paused(paused);
		self.paused = paused;
	}

	pub(crate) fn take_tick(&self) -> Option<FrameTick> {
		self.ticks.latest.lock().ok()?.take()
	}
}

struct FrameTicks {
	latest: Mutex<Option<FrameTick>>,
	app_event_scheduler: AppEventScheduler,
}

impl FrameTicks {
	fn send(&self, tick: FrameTick) {
		let announced = self.latest.lock().is_ok_and(|mut latest| latest.replace(tick).is_some());
		if !announced {
			self.app_event_scheduler.schedule(AppEvent::BeginFrame);
		}
	}
}

fn plausible_frame_interval(interval: Duration) -> Option<Duration> {
	(!interval.is_zero() && interval <= MAX_FRAME_INTERVAL).then_some(interval)
}
