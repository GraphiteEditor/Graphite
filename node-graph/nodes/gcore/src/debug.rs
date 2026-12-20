use core_types::Ctx;
use core_types::list::Item;
use glam::{DAffine2, DVec2};

/// Meant for debugging purposes, not general use. Logs the input value to the console and passes it through unchanged.
#[node_macro::node(category("Data: I/O"), keywords("Log to Console"), icon("NodeDebugLog"))]
fn debug_log<T: std::fmt::Debug>(
	_: impl Ctx,
	/// The value to print, which may be a bool, number, integer, vec2, transform, or string. It's logged each time the node runs, to the browser's developer console in the web app.
	#[implementations(bool, f64, i64, DVec2, DAffine2, String)]
	value: Item<T>,
) -> Item<T> {
	// KEEP THIS `debug!()` - It acts as the output for the debug node itself
	log::debug!("{value:#?}");
	value
}
