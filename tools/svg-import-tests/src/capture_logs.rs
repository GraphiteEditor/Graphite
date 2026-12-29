thread_local! {
	static CAPTURED_ERRORS: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

/// Whilst the logger is capturing logs, it will send messages sent on the thread to a thread local store. Otherwise they are sent to stderr.
pub fn setup_logger() -> Result<(), log::SetLoggerError> {
	static LOGGER: CaptureLogger = CaptureLogger;
	log::set_max_level(log::LevelFilter::Info);
	log::set_logger(&LOGGER)
}

#[must_use]
pub struct Capture;

pub fn start_capture() -> Capture {
	CAPTURED_ERRORS.set(Some(Vec::new()));
	Capture
}

impl Capture {
	pub fn end(self) -> Option<Vec<String>> {
		CAPTURED_ERRORS.take()
	}
}

#[derive(Default)]
struct CaptureLogger;

impl log::Log for CaptureLogger {
	fn enabled(&self, _metadata: &log::Metadata) -> bool {
		true
	}
	fn log(&self, record: &log::Record) {
		let line = record.line().unwrap_or_default();
		let module = record.module_path().unwrap_or("unknown module");
		let file = record.file().unwrap_or("unknown file");
		CAPTURED_ERRORS.with_borrow_mut(|captured| {
			if let Some(captured) = captured {
				captured.push(format!("[{}] {}:{}: {}", record.level(), module, line, record.args()));
			} else {
				eprintln!("[{}] {}:{}: {}", record.level(), file, line, record.args())
			}
		})
	}
	fn flush(&self) {}
}
