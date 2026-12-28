#![doc = include_str!("../README.md")]

// `macro_use` puts the log macros (`error!`, `warn!`, `debug!`, `info!` and `trace!`) in scope for the crate
#[macro_use]
extern crate log;

#[cfg(not(feature = "native"))]
mod data_transfer;
pub mod editor_commands;
pub mod editor_wrapper;
pub mod helpers;
#[cfg(not(feature = "native"))]
mod intercept_frontend_message;
pub mod native_communication;
mod wasm_value;

#[cfg(any(feature = "native", not(target_family = "wasm")))]
pub use editor_commands::EditorCommand;

#[cfg(feature = "editor")]
use crate::helpers::wrapper;
#[cfg(feature = "editor")]
use editor::messages::frontend::utility_types::RenderStatus;
#[cfg(feature = "editor")]
use editor::messages::prelude::*;
use std::panic;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use wasm_bindgen::prelude::*;

// Set up the persistent editor backend state
pub static EDITOR_HAS_CRASHED: AtomicBool = AtomicBool::new(false);
static PANIC_TRAP_PENDING: AtomicBool = AtomicBool::new(false);
pub static FRONTEND_READY: AtomicBool = AtomicBool::new(false);
pub static LOGGER: WasmLog = WasmLog;
#[cfg(not(feature = "native"))]
pub static NODE_RUNTIME: spin::Mutex<Option<editor::node_graph_executor::NodeRuntime>> = spin::Mutex::new(None);

thread_local! {
	#[cfg(not(feature = "native"))]
	pub static EDITOR: Mutex<Option<editor::application::Editor>> = const { Mutex::new(None) };
	#[cfg(not(feature = "native"))]
	pub static MESSAGE_BUFFER: std::cell::RefCell<Vec<Message>> = const { std::cell::RefCell::new(Vec::new()) };
	pub static EDITOR_WRAPPER: Mutex<Option<editor_wrapper::EditorWrapper>> = const { Mutex::new(None) };
	pub static PANIC_DIALOG_MESSAGE_CALLBACK: std::cell::RefCell<Option<js_sys::Function>> = const { std::cell::RefCell::new(None) };
}

/// Initialize the backend
#[wasm_bindgen(start)]
pub fn init_graphite() {
	// Set up the panic hook
	panic::set_hook(Box::new(panic_hook));

	// Set up the logger with a default level of debug
	log::set_logger(&LOGGER).expect("Failed to set logger");
	log::set_max_level(log::LevelFilter::Debug);
}

/// When a panic occurs, notify the user and log the error to the JS console before the backend dies
pub fn panic_hook(info: &panic::PanicHookInfo) {
	PANIC_TRAP_PENDING.store(true, Ordering::SeqCst);
	let info = info.to_string();

	// Node graph panics can only originate here when the node graph runs inside this wasm module
	#[cfg(feature = "editor")]
	if recover_stopped_graph(&info) {
		return;
	}

	EDITOR_HAS_CRASHED.store(true, Ordering::SeqCst);

	log::error!("{info}");

	// Prefer using the raw JS callback to avoid mutex lock contention inside the panic hook.
	if let Err(info) = send_panic_dialog_via_callback(info) {
		send_panic_dialog_deferred(info);
	}
}

/// If a graph was running when it was stopped, let the editor continue without its result. Returns whether that was the case.
#[cfg(feature = "editor")]
fn recover_stopped_graph(reason: &str) -> bool {
	if !editor::node_graph_executor::stopped_while_running() {
		return false;
	}

	log::error!("Node graph evaluation stopped: {reason}");

	// The node runtime's lock isn't released when the graph is stopped
	#[cfg(not(feature = "native"))]
	if NODE_RUNTIME.try_lock().is_none() {
		unsafe { NODE_RUNTIME.force_unlock() };
	}

	wrapper(|wrapper| wrapper.send_frontend_message_to_js(FrontendMessage::UpdateRenderStatus { status: RenderStatus::Panic }));
	true
}

/// Report an error caught by the frontend that may have stopped a running graph without a panic or a trap, as overflowing the call stack does.
/// Returns whether it did.
#[wasm_bindgen(js_name = reportUncaughtError)]
pub fn report_uncaught_error(reason: String) -> bool {
	#[cfg(feature = "editor")]
	return recover_stopped_graph(&reason);

	#[cfg(not(feature = "editor"))]
	{
		drop(reason);
		false
	}
}

/// Report a Wasm trap caught by the frontend. Returns whether the frontend should show the crash dialog, which is not the
/// case for the trap that ends a panic or once the editor has crashed.
#[wasm_bindgen(js_name = reportTrap)]
pub fn report_trap() -> bool {
	if PANIC_TRAP_PENDING.swap(false, Ordering::SeqCst) {
		return false;
	}

	// The whole editor is taken to have crashed even if a graph was running, since running out of memory would only happen again
	#[cfg(feature = "editor")]
	let _ = editor::node_graph_executor::stopped_while_running();

	!EDITOR_HAS_CRASHED.swap(true, Ordering::SeqCst)
}

fn send_panic_dialog_via_callback(panic_info: String) -> Result<(), String> {
	let message = PanicDialogMessage::DisplayDialogPanic { panic_info: panic_info.clone() };
	let Ok(message_data) = serde_wasm_bindgen::to_value(&message) else {
		log::error!("Failed to serialize crash dialog panic message");
		return Err(panic_info);
	};

	PANIC_DIALOG_MESSAGE_CALLBACK.with(|callback| {
		let callback_ref = callback.borrow();
		let Some(callback) = callback_ref.as_ref() else {
			return Err(panic_info);
		};

		if let Err(error) = callback.call2(&JsValue::null(), &JsValue::from("DisplayDialogPanic"), &message_data) {
			log::error!("Failed to send crash dialog panic message to JS: {error:?}");
			return Err(panic_info);
		}

		Ok(())
	})
}

#[cfg(not(feature = "native"))]
fn send_panic_dialog_deferred(panic_info: String) {
	let callback = Closure::once_into_js(move || {
		if send_panic_dialog_via_callback(panic_info).is_err() {
			log::error!("Failed to send crash dialog after panic because the editor wrapper is unavailable");
		}
	});

	let Some(window) = web_sys::window() else {
		log::error!("Failed to schedule crash dialog after panic because no window exists");
		return;
	};

	if window.set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), 0).is_err() {
		log::error!("Failed to schedule crash dialog after panic with setTimeout");
	}
}

#[cfg(feature = "native")]
fn send_panic_dialog_deferred(_panic_info: String) {
	// Native builds do not use `setTimeout`, so just log the failure in the caller's context.
}

/// Logging to the JS console
#[wasm_bindgen]
extern "C" {
	#[wasm_bindgen(js_namespace = console)]
	fn log(msg: &str, format: &str);
	#[wasm_bindgen(js_namespace = console)]
	fn info(msg: &str, format: &str);
	#[wasm_bindgen(js_namespace = console)]
	fn warn(msg: &str, format: &str);
	#[wasm_bindgen(js_namespace = console)]
	fn error(msg: &str, format: &str);
	#[wasm_bindgen(js_namespace = console)]
	fn trace(msg: &str, format: &str);
}

#[derive(Default)]
pub struct WasmLog;

impl log::Log for WasmLog {
	#[inline]
	fn enabled(&self, metadata: &log::Metadata) -> bool {
		// Dependencies that log routine rendering details at the debug level are capped so they don't flood the console
		let crate_name = metadata.target().split("::").next().unwrap_or_default();
		if ["vello", "wgpu", "naga"].iter().any(|prefix| crate_name.starts_with(prefix)) {
			return metadata.level() <= log::Level::Info;
		}

		metadata.level() <= log::max_level()
	}

	fn log(&self, record: &log::Record) {
		if !self.enabled(record.metadata()) {
			return;
		}

		let (log, name, color): (fn(&str, &str), &str, &str) = match record.level() {
			log::Level::Trace => (log, "trace", "color:plum"),
			log::Level::Debug => (log, "debug", "color:cyan"),
			log::Level::Warn => (warn, "warn", "color:goldenrod"),
			log::Level::Info => (info, "info", "color:mediumseagreen"),
			log::Level::Error => (error, "error", "color:red"),
		};

		// The %c is replaced by the message color
		if record.level() == log::Level::Info {
			// We don't print the file name and line number for info-level logs because it's used for printing the message system logs
			log(&format!("%c{}\t{}", name, record.args()), color);
		} else {
			let file = record.file().unwrap_or_else(|| record.target());
			let line = record.line().map_or_else(|| "[Unknown]".to_string(), |line| line.to_string());
			let args = record.args();

			log(&format!("%c{name}\t{file}:{line}\n{args}"), color);
		}
	}

	fn flush(&self) {}
}

#[cfg(feature = "editor")]
use editor::messages::prelude::FrontendMessage as PanicDialogMessage;

#[cfg(not(feature = "editor"))]
use PanicDialogMessageCopy as PanicDialogMessage;

#[cfg(any(not(feature = "editor"), test))]
#[derive(serde::Serialize)]
enum PanicDialogMessageCopy {
	DisplayDialogPanic {
		#[serde(rename = "panicInfo")]
		panic_info: String,
	},
}

#[cfg(all(test, feature = "editor"))]
mod tests {
	use super::*;

	#[test]
	fn panic_dialog_copy_matches_editor_shape() {
		let copy = serde_json::to_value(PanicDialogMessageCopy::DisplayDialogPanic { panic_info: "info".into() }).unwrap();
		let real = serde_json::to_value(FrontendMessage::DisplayDialogPanic { panic_info: "info".into() }).unwrap();
		assert_eq!(copy, real);
	}
}
