mod common;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "windows")]
mod windows;

fn main() {
	#[cfg(target_os = "linux")]
	linux::main().unwrap();
	#[cfg(target_os = "macos")]
	mac::main().unwrap();
	#[cfg(target_os = "windows")]
	windows::main().unwrap();
}
