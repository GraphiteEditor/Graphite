use super::{DEFAULT_FRAME_INTERVAL, FrameTick, FrameTicks, NativeFrameClock, plausible_frame_interval};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo};

const MIN_COMPOSITION_WAIT: Duration = Duration::from_millis(1);

pub(super) struct DwmFrameClock {
	paused: Arc<AtomicBool>,
	thread: Option<Thread>,
}

impl NativeFrameClock for DwmFrameClock {
	fn new(ticks: Weak<FrameTicks>) -> Self {
		let paused = Arc::new(AtomicBool::new(false));
		let thread_paused = paused.clone();
		let spawned = thread::Builder::new().name("graphite-frame-clock".to_string()).spawn(move || {
			loop {
				while thread_paused.load(Ordering::Acquire) {
					thread::park();
				}

				let interval = composition_interval().unwrap_or(DEFAULT_FRAME_INTERVAL);
				let wait_start = Instant::now();
				if unsafe { DwmFlush() }.is_err() || wait_start.elapsed() < MIN_COMPOSITION_WAIT {
					thread::sleep(interval);
				}
				let Some(ticks) = ticks.upgrade() else { return };
				ticks.send(FrameTick { time: Instant::now(), interval });
			}
		});
		let thread = spawned
			.inspect_err(|error| tracing::error!("Failed to spawn the frame clock thread: {error}"))
			.ok()
			.map(|handle| handle.thread().clone());
		Self { paused, thread }
	}

	fn set_paused(&mut self, paused: bool) {
		self.paused.store(paused, Ordering::Release);
		if !paused && let Some(thread) = &self.thread {
			thread.unpark();
		}
	}
}

fn composition_interval() -> Option<Duration> {
	let mut timing_info = DWM_TIMING_INFO {
		cbSize: size_of::<DWM_TIMING_INFO>() as u32,
		..Default::default()
	};
	unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing_info) }.ok()?;
	let refresh_rate = timing_info.rateRefresh;
	let (numerator, denominator) = (refresh_rate.uiNumerator, refresh_rate.uiDenominator);
	if numerator == 0 {
		return None;
	}
	plausible_frame_interval(Duration::from_secs(denominator.into()) / numerator)
}
