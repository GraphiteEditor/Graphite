use crate::consts::{APP_CRASH_LOG_FILE_NAME, APP_PREVIOUS_CRASH_LOG_FILE_NAME};
use crate::dirs::app_data_dir;
use std::backtrace::Backtrace;
use std::fs::OpenOptions;
use std::io::Write;

/// Panics the app recovers from are logged too, and can repeat with every frame.
const MAX_LOG_SIZE: u64 = 64 * 1024;

/// Sets aside what the previous session logged and logs this session's panics.
pub(crate) fn start() {
	let log_path = app_data_dir().join(APP_CRASH_LOG_FILE_NAME);
	let previous_log_path = app_data_dir().join(APP_PREVIOUS_CRASH_LOG_FILE_NAME);

	let _ = std::fs::remove_file(&previous_log_path);
	let _ = std::fs::rename(&log_path, &previous_log_path);

	let print_panic = std::panic::take_hook();
	std::panic::set_hook(Box::new(move |info| {
		print_panic(info);

		let logged = std::fs::metadata(&log_path).map_or(0, |metadata| metadata.len());
		if logged >= MAX_LOG_SIZE {
			return;
		}
		if let Ok(mut log) = OpenOptions::new().create(true).append(true).open(&log_path) {
			let thread = std::thread::current();
			let _ = write!(log, "Thread \"{}\": {info}\n{}\n", thread.name().unwrap_or("unnamed"), Backtrace::force_capture());
		}
	}));
}

pub(crate) fn read_previous() -> Option<String> {
	std::fs::read_to_string(app_data_dir().join(APP_PREVIOUS_CRASH_LOG_FILE_NAME)).ok()
}
