use super::{DEFAULT_FRAME_INTERVAL, FrameTick, FrameTicks, NativeFrameClock, plausible_frame_interval};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};
use winit::monitor::MonitorHandle;

pub(super) struct TimerFrameClock {
	interval_nanos: Arc<AtomicU64>,
}

impl NativeFrameClock for TimerFrameClock {
	fn new(ticks: Weak<FrameTicks>) -> Self {
		let interval_nanos = Arc::new(AtomicU64::new(DEFAULT_FRAME_INTERVAL.as_nanos() as u64));
		let thread_interval_nanos = interval_nanos.clone();
		let spawned = thread::Builder::new().name("graphite-frame-clock".to_string()).spawn(move || {
			let mut time = Instant::now();
			loop {
				let interval = Duration::from_nanos(thread_interval_nanos.load(Ordering::Relaxed));
				time = (time + interval).max(Instant::now());
				thread::sleep(time.saturating_duration_since(Instant::now()));
				let Some(ticks) = ticks.upgrade() else { return };
				ticks.send(FrameTick { time, interval });
			}
		});
		if let Err(error) = spawned {
			tracing::error!("Failed to spawn the frame clock thread: {error}");
		}
		Self { interval_nanos }
	}

	fn follow(&mut self, monitor: &MonitorHandle) {
		let interval = monitor
			.current_video_mode()
			.and_then(|mode| mode.refresh_rate_millihertz())
			.and_then(|millihertz| plausible_frame_interval(Duration::from_secs(1000) / millihertz.get()))
			.unwrap_or(DEFAULT_FRAME_INTERVAL);
		self.interval_nanos.store(interval.as_nanos() as u64, Ordering::Relaxed);
	}
}
