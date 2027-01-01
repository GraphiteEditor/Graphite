use std::time::Duration;

pub const MULTICLICK_TIMEOUT: Duration = Duration::from_millis(500);
pub const MULTICLICK_ALLOWED_TRAVEL: usize = 4;

// The logical pixels that browsers scroll per line of a mouse wheel.
// On Windows, a notch is the number of lines in the user's settings, by default 3. On Linux, it's one line.
#[cfg(target_os = "windows")]
pub const SCROLL_LINE_HEIGHT: f64 = 100. / 3.;
#[cfg(target_os = "macos")]
pub const SCROLL_LINE_HEIGHT: f64 = 40.;
#[cfg(target_os = "linux")]
pub const SCROLL_LINE_HEIGHT: f64 = 120.;
pub const SCROLL_LINE_WIDTH: f64 = SCROLL_LINE_HEIGHT;

/// How many times further than the distance a touchpad reports the content scrolls.
/// Wayland reports short distances, which feel sluggish as they are.
#[cfg(target_os = "linux")]
pub const TOUCHPAD_SCROLL_SPEED: f64 = 3.;
#[cfg(not(target_os = "linux"))]
pub const TOUCHPAD_SCROLL_SPEED: f64 = 1.;

/// The scroll distance that browsers report for a pinch, times the change in the natural logarithm of its scale.
pub const PINCH_ZOOM_SPEED: f64 = 100.;
