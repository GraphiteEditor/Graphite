#![allow(deprecated)]

use super::timer::TimerFrameClock;
use super::{DEFAULT_FRAME_INTERVAL, FrameTick, FrameTicks, NativeFrameClock, plausible_frame_interval};
use objc2_core_foundation::CFRetained;
use objc2_core_video::{CVDisplayLink, CVOptionFlags, CVReturn, CVTimeStamp, kCVReturnError, kCVReturnSuccess};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Weak;
use std::time::{Duration, Instant};
use winit::monitor::MonitorHandle;

pub(super) enum DisplayLinkFrameClock {
	DisplayLink(DisplayLink),
	Timer(TimerFrameClock),
}

impl NativeFrameClock for DisplayLinkFrameClock {
	fn new(ticks: Weak<FrameTicks>) -> Self {
		match DisplayLink::start(ticks.clone()) {
			Ok(display_link) => Self::DisplayLink(display_link),
			Err(code) => {
				tracing::error!("Failed to start a display link (CVReturn {code}), ticking frames on a timer instead");
				Self::Timer(TimerFrameClock::new(ticks))
			}
		}
	}

	fn follow(&mut self, monitor: &MonitorHandle) {
		match self {
			Self::DisplayLink(display_link) => display_link.follow(monitor),
			Self::Timer(timer) => timer.follow(monitor),
		}
	}
}

pub(super) struct DisplayLink {
	link: CFRetained<CVDisplayLink>,
	ticks: NonNull<Weak<FrameTicks>>,
}

impl DisplayLink {
	fn start(ticks: Weak<FrameTicks>) -> Result<Self, CVReturn> {
		let mut link = std::ptr::null_mut();
		cv_result(unsafe { CVDisplayLink::create_with_active_cg_displays(NonNull::from(&mut link)) })?;
		let link = NonNull::new(link).ok_or(kCVReturnError)?;
		let display_link = Self {
			link: unsafe { CFRetained::from_raw(link) },
			ticks: NonNull::from(Box::leak(Box::new(ticks))),
		};
		cv_result(unsafe { display_link.link.set_output_callback(Some(output), display_link.ticks.as_ptr().cast()) })?;
		cv_result(display_link.link.start())?;
		Ok(display_link)
	}

	fn follow(&self, monitor: &MonitorHandle) {
		let code = self.link.set_current_cg_display(monitor.native_id() as u32);
		if code != kCVReturnSuccess {
			tracing::error!("Failed to move the display link to the window's display (CVReturn {code})");
		}
	}
}

impl Drop for DisplayLink {
	fn drop(&mut self) {
		self.link.stop();
		drop(unsafe { Box::from_raw(self.ticks.as_ptr()) });
	}
}

unsafe extern "C-unwind" fn output(
	link: NonNull<CVDisplayLink>,
	_now: NonNull<CVTimeStamp>,
	_output_time: NonNull<CVTimeStamp>,
	_flags_in: CVOptionFlags,
	_flags_out: NonNull<CVOptionFlags>,
	ticks: *mut c_void,
) -> CVReturn {
	let ticks = unsafe { &*ticks.cast::<Weak<FrameTicks>>() };
	if let Some(ticks) = ticks.upgrade() {
		let interval = refresh_period(unsafe { link.as_ref() }).unwrap_or(DEFAULT_FRAME_INTERVAL);
		ticks.send(FrameTick { time: Instant::now(), interval });
	}
	kCVReturnSuccess
}

fn refresh_period(link: &CVDisplayLink) -> Option<Duration> {
	let period = link.nominal_output_video_refresh_period();
	let value = u64::try_from(period.timeValue).ok()?;
	let scale = u32::try_from(period.timeScale).ok().filter(|scale| *scale > 0)?;
	plausible_frame_interval(Duration::from_secs(value) / scale)
}

fn cv_result(code: CVReturn) -> Result<(), CVReturn> {
	if code == kCVReturnSuccess { Ok(()) } else { Err(code) }
}
