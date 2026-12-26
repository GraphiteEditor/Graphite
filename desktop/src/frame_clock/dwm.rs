use super::{DEFAULT_FRAME_INTERVAL, FrameTick, FrameTicks, NativeFrameClock, plausible_frame_interval};
use std::sync::Weak;
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo};

const MIN_COMPOSITION_WAIT: Duration = Duration::from_millis(1);

pub(super) struct DwmFrameClock;

impl NativeFrameClock for DwmFrameClock {
	fn new(ticks: Weak<FrameTicks>) -> Self {
		let spawned = thread::Builder::new().name("graphite-frame-clock".to_string()).spawn(move || {
			loop {
				let interval = composition_interval().unwrap_or(DEFAULT_FRAME_INTERVAL);
				let wait_start = Instant::now();
				if unsafe { DwmFlush() }.is_err() || wait_start.elapsed() < MIN_COMPOSITION_WAIT {
					thread::sleep(interval);
				}
				let Some(ticks) = ticks.upgrade() else { return };
				ticks.send(FrameTick { time: Instant::now(), interval });
			}
		});
		if let Err(error) = spawned {
			tracing::error!("Failed to spawn the frame clock thread: {error}");
		}
		Self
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
